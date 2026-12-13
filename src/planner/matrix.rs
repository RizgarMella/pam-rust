//! Ways of holding a matrix in less memory than a value for every row and column.
//!
//! Two forms, for two kinds of matrix. Both answer the same questions as a
//! matrix held in full (a value, a row, a column) and both can be changed a
//! value at a time. Neither knows what the rows and columns stand for.
//!
//! # Hierarchical: a matrix that varies smoothly between places
//!
//! Where rows and columns are places, two rows that are close together see
//! the far-away columns almost alike. [`Hierarchical`] uses that. The rows
//! are grouped by where they are, again and again, into a tree of groups, and
//! so are the columns. The block of the matrix between a group of rows and a
//! group of columns that are well apart is then held as the product of two
//! thin matrices (a low-rank block), which takes a few values for each row
//! and column of the block and not a value for each pair. Blocks between
//! groups that are near each other are split further, down to small blocks,
//! which are held low rank where that is smaller and in full where it is not.
//!
//! It is an approximation with a stated limit: every value read back is
//! within the tolerance of the value given. A tolerance of zero holds every
//! value exactly, and saves little. The limit is checked for each block
//! against the values given, after rounding to the 32-bit numbers the block
//! is held in, and a block that cannot meet it in less memory is held in
//! full. So a matrix with no structure (noise) is held correctly, and takes
//! about what it takes in full.
//!
//! A low-rank block is built by cross approximation with full pivoting: the
//! largest remaining error picks a row and a column of the block, their
//! product is taken out, and this is repeated until no value is off by more
//! than the tolerance.
//!
//! # Coded: a matrix with few different values
//!
//! A matrix of steps or of yes and no has a short list of values. [`Coded`]
//! holds the list and, for each row and column, the position in the list in
//! 1, 2, 4, 8 or 16 bits. It is exact.
use crate::error::{PamError, Result};
use crate::planner::bytes;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Write};
use std::sync::Arc;

/// Where a row or a column is: x and y, in any unit that is the same for all.
pub type Point = [f64; 2];

/// Settings of a [`Hierarchical`] matrix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HierarchicalOptions {
    /// The most any value read back may differ from the value given, in the units of the
    /// matrix. Zero holds every value exactly.
    pub tolerance: f64,
    /// The most rows or columns in a group that is not split further.
    pub leaf: usize,
    /// How far apart two groups have to be to count as well apart: the gap between them is
    /// at least the size of the smaller group divided by this.
    pub separation: f64,
}

impl HierarchicalOptions {
    /// The usual settings with this tolerance.
    pub fn within(tolerance: f64) -> HierarchicalOptions {
        HierarchicalOptions { tolerance, leaf: 64, separation: 1.0 }
    }
}

/// What a [`Hierarchical`] matrix holds, for reports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HierarchicalSummary {
    /// The tolerance it was built with.
    pub tolerance: f64,
    /// The number of blocks.
    pub blocks: usize,
    /// How many of them are low rank.
    pub low_rank_blocks: usize,
    /// The highest rank of a low-rank block.
    pub highest_rank: usize,
    /// The share of the matrix's values that are in low-rank blocks.
    pub low_rank_share: f64,
    /// The bytes held.
    pub bytes: usize,
    /// Values changed since it was built, held apart from the blocks.
    pub changed_values: usize,
}

/// A group of rows or of columns: a run of positions in the tree's order, and the box
/// their points lie in.
#[derive(Debug, Clone)]
struct Node {
    start: usize,
    end: usize,
    low: Point,
    high: Point,
    kids: Option<(usize, usize)>,
}

/// Rows or columns grouped by where they are.
#[derive(Debug, Clone)]
struct Tree {
    /// The index at each position of the tree's order.
    order: Vec<u32>,
    /// The position of each index.
    place: Vec<u32>,
    /// The leaf each position is in.
    leaf_of: Vec<u32>,
    leaves: usize,
    nodes: Vec<Node>,
}

impl Tree {
    fn new(points: &[Point], leaf: usize) -> Tree {
        let mut order: Vec<u32> = (0..points.len() as u32).collect();
        let mut nodes = Vec::new();
        Tree::split(points, &mut order, 0, points.len(), leaf.max(1), &mut nodes);
        let mut place = vec![0u32; points.len()];
        for (position, index) in order.iter().enumerate() {
            place[*index as usize] = position as u32;
        }
        let mut leaf_of = vec![0u32; points.len()];
        let mut leaves = 0;
        for node in &nodes {
            if node.kids.is_none() {
                for slot in &mut leaf_of[node.start..node.end] {
                    *slot = leaves as u32;
                }
                leaves += 1;
            }
        }
        Tree { order, place, leaf_of, leaves, nodes }
    }

    /// Split the positions from `start` to `end` in two along the longer side of their box,
    /// until a group has no more than `leaf`. Returns the node.
    fn split(
        points: &[Point],
        order: &mut [u32],
        start: usize,
        end: usize,
        leaf: usize,
        nodes: &mut Vec<Node>,
    ) -> usize {
        let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for index in &order[start..end] {
            let point = points[*index as usize];
            for axis in 0..2 {
                low[axis] = low[axis].min(point[axis]);
                high[axis] = high[axis].max(point[axis]);
            }
        }
        let node = nodes.len();
        nodes.push(Node { start, end, low, high, kids: None });
        if end - start > leaf {
            let axis = if high[0] - low[0] >= high[1] - low[1] { 0 } else { 1 };
            order[start..end]
                .sort_by(|a, b| points[*a as usize][axis].total_cmp(&points[*b as usize][axis]).then(a.cmp(b)));
            let half = start + (end - start) / 2;
            let left = Tree::split(points, order, start, half, leaf, nodes);
            let right = Tree::split(points, order, half, end, leaf, nodes);
            nodes[node].kids = Some((left, right));
        }
        node
    }
}

/// Whether two groups are well apart: the gap between their boxes against the size of the
/// smaller box.
fn well_apart(a: &Node, b: &Node, separation: f64) -> bool {
    let mut gap = 0.0;
    for axis in 0..2 {
        let between = (a.low[axis] - b.high[axis]).max(b.low[axis] - a.high[axis]).max(0.0);
        gap += between * between;
    }
    let size = |n: &Node| ((n.high[0] - n.low[0]).powi(2) + (n.high[1] - n.low[1]).powi(2)).sqrt();
    let smaller = size(a).min(size(b));
    gap > 0.0 && smaller <= separation * gap.sqrt()
}

/// The values of a block.
#[derive(Debug, Clone)]
enum Held {
    /// A value for each row and column, rows first.
    Full32(Vec<f32>),
    /// As `Full32`, for values that 32 bits do not hold within the tolerance.
    Full64(Vec<f64>),
    /// `left` (rows by rank, rows first) times `right` (rank by columns, ranks first).
    Low32 { rank: usize, left: Vec<f32>, right: Vec<f32> },
    /// As `Low32`, for factors that 32 bits do not hold within the tolerance.
    Low64 { rank: usize, left: Vec<f64>, right: Vec<f64> },
}

/// One block: rows and columns as runs of positions in the trees' orders.
#[derive(Debug, Clone)]
struct Block {
    rows: (usize, usize),
    columns: (usize, usize),
    held: Held,
}

impl Block {
    fn width(&self) -> usize {
        self.columns.1 - self.columns.0
    }
    fn height(&self) -> usize {
        self.rows.1 - self.rows.0
    }
    fn bytes(&self) -> usize {
        match &self.held {
            Held::Full32(v) => v.len() * 4,
            Held::Full64(v) => v.len() * 8,
            Held::Low32 { left, right, .. } => (left.len() + right.len()) * 4,
            Held::Low64 { left, right, .. } => (left.len() + right.len()) * 8,
        }
    }
    fn rank(&self) -> Option<usize> {
        match &self.held {
            Held::Low32 { rank, .. } | Held::Low64 { rank, .. } => Some(*rank),
            _ => None,
        }
    }
    fn at(&self, row: usize, column: usize) -> f64 {
        let width = self.width();
        match &self.held {
            Held::Full32(v) => f64::from(v[row * width + column]),
            Held::Full64(v) => v[row * width + column],
            Held::Low32 { rank, left, right } => {
                (0..*rank).map(|k| f64::from(left[row * rank + k]) * f64::from(right[k * width + column])).sum()
            }
            Held::Low64 { rank, left, right } => {
                (0..*rank).map(|k| left[row * rank + k] * right[k * width + column]).sum()
            }
        }
    }
    /// One row of the block into `out`, which is as long as the block is wide.
    fn read_row(&self, row: usize, out: &mut [f64]) {
        let width = self.width();
        match &self.held {
            Held::Full32(v) => {
                for (o, x) in out.iter_mut().zip(&v[row * width..(row + 1) * width]) {
                    *o = f64::from(*x);
                }
            }
            Held::Full64(v) => out.copy_from_slice(&v[row * width..(row + 1) * width]),
            Held::Low32 { rank, left, right } => {
                out.fill(0.0);
                for k in 0..*rank {
                    let factor = f64::from(left[row * rank + k]);
                    for (o, x) in out.iter_mut().zip(&right[k * width..(k + 1) * width]) {
                        *o += factor * f64::from(*x);
                    }
                }
            }
            Held::Low64 { rank, left, right } => {
                out.fill(0.0);
                for k in 0..*rank {
                    let factor = left[row * rank + k];
                    for (o, x) in out.iter_mut().zip(&right[k * width..(k + 1) * width]) {
                        *o += factor * *x;
                    }
                }
            }
        }
    }
    /// One column of the block into `out`, which is as long as the block is high.
    fn read_column(&self, column: usize, out: &mut [f64]) {
        for (row, o) in out.iter_mut().enumerate() {
            *o = self.at(row, column);
        }
    }
    /// The largest difference between the block and `values` (rows first).
    fn worst(&self, values: &[f64]) -> f64 {
        let (height, width) = (self.height(), self.width());
        let mut row = vec![0.0; width];
        let mut worst = 0.0f64;
        for r in 0..height {
            self.read_row(r, &mut row);
            for (got, given) in row.iter().zip(&values[r * width..(r + 1) * width]) {
                worst = worst.max((got - given).abs());
            }
        }
        worst
    }
}

/// Two thin matrices whose product is within `tolerance` of `values` (rows first) at every
/// value, by cross approximation with full pivoting; `None` if that takes a rank of more
/// than `limit`, or a value is not a number. Returns the rank, the left matrix (rows by
/// rank) and the right (rank by columns).
fn cross(
    values: &[f64],
    height: usize,
    width: usize,
    tolerance: f64,
    limit: usize,
) -> Option<(usize, Vec<f64>, Vec<f64>)> {
    if values.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let mut left_columns: Vec<Vec<f64>> = Vec::new();
    let mut right_rows: Vec<Vec<f64>> = Vec::new();
    let mut residual = values.to_vec();
    loop {
        let (mut at, mut largest) = (0, 0.0f64);
        for (i, v) in residual.iter().enumerate() {
            if v.abs() > largest {
                largest = v.abs();
                at = i;
            }
        }
        if largest <= tolerance {
            break;
        }
        if left_columns.len() >= limit {
            return None;
        }
        let (row, column, pivot) = (at / width, at % width, residual[at]);
        let left: Vec<f64> = (0..height).map(|r| residual[r * width + column] / pivot).collect();
        let right: Vec<f64> = residual[row * width..(row + 1) * width].to_vec();
        for (r, factor) in left.iter().enumerate() {
            if *factor != 0.0 {
                for (x, v) in residual[r * width..(r + 1) * width].iter_mut().zip(&right) {
                    *x -= factor * v;
                }
            }
        }
        left_columns.push(left);
        right_rows.push(right);
    }
    let rank = left_columns.len();
    let mut left = vec![0.0; height * rank];
    for (k, column) in left_columns.iter().enumerate() {
        for (r, v) in column.iter().enumerate() {
            left[r * rank + k] = *v;
        }
    }
    Some((rank, left, right_rows.concat()))
}

/// The block of `values` held in the least memory that keeps every value within the
/// tolerance; `None` if it is not smaller low rank than in full.
fn low_rank(values: &[f64], rows: (usize, usize), columns: (usize, usize), tolerance: f64) -> Option<Block> {
    let (height, width) = (rows.1 - rows.0, columns.1 - columns.0);
    // a rank of r takes r values for each row and each column: no use at or above this
    let limit = (height * width).div_ceil(height + width).saturating_sub(1);
    let (rank, left, right) = cross(values, height, width, tolerance, limit)?;
    let single = Block {
        rows,
        columns,
        held: Held::Low32 {
            rank,
            left: left.iter().map(|v| *v as f32).collect(),
            right: right.iter().map(|v| *v as f32).collect(),
        },
    };
    if single.worst(values) <= tolerance {
        return Some(single);
    }
    let double = Block { rows, columns, held: Held::Low64 { rank, left, right } };
    // in 64 bits the factors take twice the room: still has to be smaller than the block in full
    (2 * rank * (height + width) < height * width && double.worst(values) <= tolerance).then_some(double)
}

/// The block of `values` in full: in 32 bits where that keeps every value within the tolerance.
fn in_full(values: Vec<f64>, rows: (usize, usize), columns: (usize, usize), tolerance: f64) -> Block {
    let fits = values.iter().all(|v| (f64::from(*v as f32) - v).abs() <= tolerance);
    let held = if fits { Held::Full32(values.iter().map(|v| *v as f32).collect()) } else { Held::Full64(values) };
    Block { rows, columns, held }
}

/// For each leaf of the rows, its blocks in the order of their columns; and for each leaf
/// of the columns, its blocks in the order of their rows.
fn blocks_of_leaves(rows: &Tree, columns: &Tree, blocks: &[Block]) -> (Vec<Vec<u32>>, Vec<Vec<u32>>) {
    let mut of_row_leaf = vec![Vec::new(); rows.leaves];
    let mut of_column_leaf = vec![Vec::new(); columns.leaves];
    for (index, block) in blocks.iter().enumerate() {
        let (first, last) = (rows.leaf_of[block.rows.0], rows.leaf_of[block.rows.1 - 1]);
        for leaf in first..=last {
            of_row_leaf[leaf as usize].push(index as u32);
        }
        let (first, last) = (columns.leaf_of[block.columns.0], columns.leaf_of[block.columns.1 - 1]);
        for leaf in first..=last {
            of_column_leaf[leaf as usize].push(index as u32);
        }
    }
    for list in &mut of_row_leaf {
        list.sort_by_key(|b| blocks[*b as usize].columns.0);
    }
    for list in &mut of_column_leaf {
        list.sort_by_key(|b| blocks[*b as usize].rows.0);
    }
    (of_row_leaf, of_column_leaf)
}

fn put_tree<W: Write>(w: &mut W, tree: &Tree) -> io::Result<()> {
    bytes::put_u32s(w, &tree.order)?;
    bytes::put_u32s(w, &tree.place)?;
    bytes::put_u32s(w, &tree.leaf_of)?;
    bytes::put_len(w, tree.leaves)?;
    bytes::put_len(w, tree.nodes.len())?;
    for node in &tree.nodes {
        bytes::put_len(w, node.start)?;
        bytes::put_len(w, node.end)?;
        for value in node.low.iter().chain(&node.high) {
            bytes::put_f64(w, *value)?;
        }
        // a node's two parts as their positions and one, and zero for none
        let (first, second) = node.kids.map_or((0, 0), |(a, b)| (a + 1, b + 1));
        bytes::put_len(w, first)?;
        bytes::put_len(w, second)?;
    }
    Ok(())
}

fn get_tree<R: Read>(r: &mut R) -> io::Result<Tree> {
    let unfit = || bytes::bad("the grouping of a hierarchical matrix does not fit together");
    let order = bytes::get_u32s(r)?;
    let place = bytes::get_u32s(r)?;
    let leaf_of = bytes::get_u32s(r)?;
    let leaves = bytes::get_len(r)?;
    let count = bytes::get_len(r)?;
    let size = order.len();
    if place.len() != size || leaf_of.len() != size || leaf_of.iter().any(|leaf| *leaf as usize >= leaves) {
        return Err(unfit());
    }
    let mut nodes = Vec::new();
    for _ in 0..count {
        let start = bytes::get_len(r)?;
        let end = bytes::get_len(r)?;
        let low = [bytes::get_f64(r)?, bytes::get_f64(r)?];
        let high = [bytes::get_f64(r)?, bytes::get_f64(r)?];
        let first = bytes::get_len(r)?;
        let second = bytes::get_len(r)?;
        if start > end || end > size || first > count || second > count || (first == 0) != (second == 0) {
            return Err(unfit());
        }
        let kids = if first == 0 { None } else { Some((first - 1, second - 1)) };
        nodes.push(Node { start, end, low, high, kids });
    }
    Ok(Tree { order, place, leaf_of, leaves, nodes })
}

/// A matrix held as a tree of blocks, each low rank or in full; see the [module](self).
#[derive(Debug, Clone)]
pub struct Hierarchical {
    rows: Tree,
    columns: Tree,
    blocks: Arc<Vec<Block>>,
    /// For each leaf of the rows, its blocks in the order of their columns.
    of_row_leaf: Arc<Vec<Vec<u32>>>,
    /// For each leaf of the columns, its blocks in the order of their rows.
    of_column_leaf: Arc<Vec<Vec<u32>>>,
    tolerance: f64,
    /// Whole columns given one value since the matrix was built.
    changed_columns: HashMap<u32, f64>,
    /// Single values given since the matrix was built, by row and column.
    changed: BTreeMap<(u32, u32), f64>,
}

impl Hierarchical {
    /// Build from `values` (a value for each row and column, rows first) and where each row
    /// and each column is.
    pub fn build(
        values: &[f64],
        row_points: &[Point],
        column_points: &[Point],
        options: HierarchicalOptions,
    ) -> Result<Hierarchical> {
        let (height, width) = (row_points.len(), column_points.len());
        if values.len() != height * width {
            return Err(PamError::InvalidValue(format!(
                "A matrix of {height} rows by {width} columns has {} values, not {}",
                height * width,
                values.len()
            )));
        }
        if options.tolerance.is_nan() || options.tolerance < 0.0 {
            return Err(PamError::InvalidValue("The tolerance of a hierarchical matrix is zero or more".into()));
        }
        if row_points.iter().chain(column_points).any(|p| !p[0].is_finite() || !p[1].is_finite()) {
            return Err(PamError::InvalidValue("Every row and column of a hierarchical matrix needs a point".into()));
        }
        let rows = Tree::new(row_points, options.leaf);
        let columns = Tree::new(column_points, options.leaf);
        let mut pairs = Vec::new();
        if height > 0 && width > 0 {
            pair(&rows, &columns, 0, 0, options.separation, &mut pairs);
        }
        let found: Vec<Vec<Block>> = pairs
            .par_iter()
            .map(|(t, s)| {
                let mut out = Vec::new();
                hold(values, width, &rows, &columns, *t, *s, options.tolerance, &mut out);
                out
            })
            .collect();
        let blocks: Vec<Block> = found.into_iter().flatten().collect();
        let (of_row_leaf, of_column_leaf) = blocks_of_leaves(&rows, &columns, &blocks);
        Ok(Hierarchical {
            rows,
            columns,
            blocks: Arc::new(blocks),
            of_row_leaf: Arc::new(of_row_leaf),
            of_column_leaf: Arc::new(of_column_leaf),
            tolerance: options.tolerance,
            changed_columns: HashMap::new(),
            changed: BTreeMap::new(),
        })
    }
    /// Write the matrix as it is held, to be read by [`Hierarchical::read`]. It is not
    /// built again when read, so reading takes about the time of reading the bytes.
    pub fn write<W: Write>(&self, w: &mut W) -> io::Result<()> {
        put_tree(w, &self.rows)?;
        put_tree(w, &self.columns)?;
        bytes::put_f64(w, self.tolerance)?;
        bytes::put_len(w, self.blocks.len())?;
        for block in self.blocks.iter() {
            for edge in [block.rows.0, block.rows.1, block.columns.0, block.columns.1] {
                bytes::put_len(w, edge)?;
            }
            match &block.held {
                Held::Full32(values) => {
                    bytes::put_u8(w, 0)?;
                    bytes::put_f32s(w, values)?;
                }
                Held::Full64(values) => {
                    bytes::put_u8(w, 1)?;
                    bytes::put_f64s(w, values)?;
                }
                Held::Low32 { rank, left, right } => {
                    bytes::put_u8(w, 2)?;
                    bytes::put_len(w, *rank)?;
                    bytes::put_f32s(w, left)?;
                    bytes::put_f32s(w, right)?;
                }
                Held::Low64 { rank, left, right } => {
                    bytes::put_u8(w, 3)?;
                    bytes::put_len(w, *rank)?;
                    bytes::put_f64s(w, left)?;
                    bytes::put_f64s(w, right)?;
                }
            }
        }
        // in the order of the columns, so that the same matrix is the same bytes
        let mut columns: Vec<(u32, f64)> = self.changed_columns.iter().map(|(at, value)| (*at, *value)).collect();
        columns.sort_by_key(|(at, _)| *at);
        bytes::put_len(w, columns.len())?;
        for (column, value) in columns {
            bytes::put_len(w, column as usize)?;
            bytes::put_f64(w, value)?;
        }
        bytes::put_len(w, self.changed.len())?;
        for ((row, column), value) in &self.changed {
            bytes::put_len(w, *row as usize)?;
            bytes::put_len(w, *column as usize)?;
            bytes::put_f64(w, *value)?;
        }
        Ok(())
    }
    /// Read a matrix written by [`Hierarchical::write`]. What does not fit together (a file
    /// cut short, or not one of these) is an error.
    pub fn read<R: Read>(r: &mut R) -> io::Result<Hierarchical> {
        let unfit = || bytes::bad("the blocks of a hierarchical matrix do not fit together");
        let rows = get_tree(r)?;
        let columns = get_tree(r)?;
        let tolerance = bytes::get_f64(r)?;
        let (height, width) = (rows.order.len(), columns.order.len());
        let count = bytes::get_len(r)?;
        let mut blocks = Vec::new();
        for _ in 0..count {
            let mut edges = [0usize; 4];
            for edge in &mut edges {
                *edge = bytes::get_len(r)?;
            }
            let [top, bottom, left_edge, right_edge] = edges;
            if top >= bottom || bottom > height || left_edge >= right_edge || right_edge > width {
                return Err(unfit());
            }
            let (tall, wide) = (bottom - top, right_edge - left_edge);
            let held = match bytes::get_u8(r)? {
                0 => Held::Full32(bytes::get_f32s(r)?),
                1 => Held::Full64(bytes::get_f64s(r)?),
                2 => {
                    let rank = bytes::get_len(r)?;
                    let left = bytes::get_f32s(r)?;
                    let right = bytes::get_f32s(r)?;
                    Held::Low32 { rank, left, right }
                }
                3 => {
                    let rank = bytes::get_len(r)?;
                    let left = bytes::get_f64s(r)?;
                    let right = bytes::get_f64s(r)?;
                    Held::Low64 { rank, left, right }
                }
                _ => return Err(unfit()),
            };
            let fits = match &held {
                Held::Full32(values) => values.len() == tall * wide,
                Held::Full64(values) => values.len() == tall * wide,
                Held::Low32 { rank, left, right } => {
                    tall.checked_mul(*rank) == Some(left.len()) && wide.checked_mul(*rank) == Some(right.len())
                }
                Held::Low64 { rank, left, right } => {
                    tall.checked_mul(*rank) == Some(left.len()) && wide.checked_mul(*rank) == Some(right.len())
                }
            };
            if !fits {
                return Err(unfit());
            }
            blocks.push(Block { rows: (top, bottom), columns: (left_edge, right_edge), held });
        }
        let within = |r: &mut R, size: usize| -> io::Result<u32> {
            let at = bytes::get_len(r)?;
            if at >= size { Err(unfit()) } else { Ok(at as u32) }
        };
        let mut changed_columns = HashMap::new();
        for _ in 0..bytes::get_len(r)? {
            let column = within(r, width)?;
            changed_columns.insert(column, bytes::get_f64(r)?);
        }
        let mut changed = BTreeMap::new();
        for _ in 0..bytes::get_len(r)? {
            let row = within(r, height)?;
            let column = within(r, width)?;
            changed.insert((row, column), bytes::get_f64(r)?);
        }
        let (of_row_leaf, of_column_leaf) = blocks_of_leaves(&rows, &columns, &blocks);
        Ok(Hierarchical {
            rows,
            columns,
            blocks: Arc::new(blocks),
            of_row_leaf: Arc::new(of_row_leaf),
            of_column_leaf: Arc::new(of_column_leaf),
            tolerance,
            changed_columns,
            changed,
        })
    }
    /// The number of rows.
    pub fn height(&self) -> usize {
        self.rows.order.len()
    }
    /// The number of columns.
    pub fn width(&self) -> usize {
        self.columns.order.len()
    }
    /// The block that holds a row and a column, given as positions in the trees' orders.
    fn block(&self, row: usize, column: usize) -> &Block {
        let list = &self.of_row_leaf[self.rows.leaf_of[row] as usize];
        let after = list.partition_point(|b| self.blocks[*b as usize].columns.0 <= column);
        &self.blocks[list[after - 1] as usize]
    }
    /// One value.
    ///
    /// # Panics
    ///
    /// If the row or the column is out of range.
    pub fn at(&self, row: usize, column: usize) -> f64 {
        if let Some(value) = self.changed.get(&(row as u32, column as u32)) {
            return *value;
        }
        if let Some(value) = self.changed_columns.get(&(column as u32)) {
            return *value;
        }
        let (r, c) = (self.rows.place[row] as usize, self.columns.place[column] as usize);
        let block = self.block(r, c);
        block.at(r - block.rows.0, c - block.columns.0)
    }
    /// One row into `out`, which has a place for each column.
    ///
    /// # Panics
    ///
    /// If the row is out of range or `out` is not as long as the matrix is wide.
    pub fn read_row(&self, row: usize, out: &mut [f64]) {
        assert_eq!(out.len(), self.width(), "a row has a value for each column");
        let r = self.rows.place[row] as usize;
        let mut ordered = vec![0.0; self.width()];
        for index in &self.of_row_leaf[self.rows.leaf_of[r] as usize] {
            let block = &self.blocks[*index as usize];
            block.read_row(r - block.rows.0, &mut ordered[block.columns.0..block.columns.1]);
        }
        for (position, value) in ordered.iter().enumerate() {
            out[self.columns.order[position] as usize] = *value;
        }
        for (column, value) in &self.changed_columns {
            out[*column as usize] = *value;
        }
        for ((_, column), value) in self.changed.range((row as u32, 0)..=(row as u32, u32::MAX)) {
            out[*column as usize] = *value;
        }
    }
    /// One column into `out`, which has a place for each row.
    ///
    /// # Panics
    ///
    /// If the column is out of range or `out` is not as long as the matrix is high.
    pub fn read_column(&self, column: usize, out: &mut [f64]) {
        assert_eq!(out.len(), self.height(), "a column has a value for each row");
        if let Some(value) = self.changed_columns.get(&(column as u32)) {
            out.fill(*value);
        } else {
            let c = self.columns.place[column] as usize;
            let mut ordered = vec![0.0; self.height()];
            for index in &self.of_column_leaf[self.columns.leaf_of[c] as usize] {
                let block = &self.blocks[*index as usize];
                block.read_column(c - block.columns.0, &mut ordered[block.rows.0..block.rows.1]);
            }
            for (position, value) in ordered.iter().enumerate() {
                out[self.rows.order[position] as usize] = *value;
            }
        }
        for ((row, at), value) in &self.changed {
            if *at as usize == column {
                out[*row as usize] = *value;
            }
        }
    }
    /// Give one value. It is held exactly, apart from the blocks, so this is for a few
    /// values: a matrix that is changed throughout is better given again.
    pub fn set(&mut self, row: usize, column: usize, value: f64) -> Result<()> {
        if row >= self.height() || column >= self.width() {
            return Err(PamError::OutOfRange(format!("There is no row {row} by column {column} in the matrix")));
        }
        self.changed.insert((row as u32, column as u32), value);
        Ok(())
    }
    /// Give every row of one column the same value. It is held exactly.
    pub fn set_column(&mut self, column: usize, value: f64) -> Result<()> {
        if column >= self.width() {
            return Err(PamError::OutOfRange(format!("There is no column {column} in the matrix")));
        }
        self.changed.retain(|(_, at), _| *at as usize != column);
        self.changed_columns.insert(column as u32, value);
        Ok(())
    }
    /// The bytes held: the blocks, the orders of the rows and columns, and changed values.
    pub fn bytes(&self) -> usize {
        let blocks: usize = self.blocks.iter().map(Block::bytes).sum();
        let lists: usize = self.of_row_leaf.iter().chain(self.of_column_leaf.iter()).map(|l| l.len() * 4).sum();
        let trees = (self.height() + self.width()) * 12 + (self.rows.nodes.len() + self.columns.nodes.len()) * 64;
        blocks + self.blocks.len() * 48 + lists + trees + self.changed_columns.len() * 16 + self.changed.len() * 24
    }
    /// What is held, for reports.
    pub fn summary(&self) -> HierarchicalSummary {
        let low: Vec<&Block> = self.blocks.iter().filter(|b| b.rank().is_some()).collect();
        let values: usize = low.iter().map(|b| b.height() * b.width()).sum();
        let all = (self.height() * self.width()).max(1);
        HierarchicalSummary {
            tolerance: self.tolerance,
            blocks: self.blocks.len(),
            low_rank_blocks: low.len(),
            highest_rank: low.iter().filter_map(|b| b.rank()).max().unwrap_or(0),
            low_rank_share: values as f64 / all as f64,
            bytes: self.bytes(),
            changed_values: self.changed.len() + self.changed_columns.len() * self.height(),
        }
    }
}

/// The pairs of groups to hold a block for: every pair that is well apart, and every pair
/// of leaves that is not. Together they cover each row and column once.
fn pair(rows: &Tree, columns: &Tree, t: usize, s: usize, separation: f64, out: &mut Vec<(usize, usize)>) {
    let (a, b) = (&rows.nodes[t], &columns.nodes[s]);
    if well_apart(a, b, separation) {
        out.push((t, s));
        return;
    }
    match (a.kids, b.kids) {
        (None, None) => out.push((t, s)),
        (None, Some((left, right))) => {
            pair(rows, columns, t, left, separation, out);
            pair(rows, columns, t, right, separation, out);
        }
        (Some((left, right)), None) => {
            pair(rows, columns, left, s, separation, out);
            pair(rows, columns, right, s, separation, out);
        }
        (Some((left, right)), Some((first, second))) => {
            for child in [left, right] {
                pair(rows, columns, child, first, separation, out);
                pair(rows, columns, child, second, separation, out);
            }
        }
    }
}

/// Hold the block between two groups: low rank if that is smaller; if not, the blocks
/// between their halves, down to the leaves, where it is held in full.
#[allow(clippy::too_many_arguments)]
fn hold(
    values: &[f64],
    width: usize,
    rows: &Tree,
    columns: &Tree,
    t: usize,
    s: usize,
    tolerance: f64,
    out: &mut Vec<Block>,
) {
    let (a, b) = (&rows.nodes[t], &columns.nodes[s]);
    let mut block = Vec::with_capacity((a.end - a.start) * (b.end - b.start));
    for row in &rows.order[a.start..a.end] {
        let from = *row as usize * width;
        for column in &columns.order[b.start..b.end] {
            block.push(values[from + *column as usize]);
        }
    }
    if let Some(found) = low_rank(&block, (a.start, a.end), (b.start, b.end), tolerance) {
        out.push(found);
        return;
    }
    match (a.kids, b.kids) {
        (None, None) => out.push(in_full(block, (a.start, a.end), (b.start, b.end), tolerance)),
        (None, Some((left, right))) => {
            drop(block);
            hold(values, width, rows, columns, t, left, tolerance, out);
            hold(values, width, rows, columns, t, right, tolerance, out);
        }
        (Some((left, right)), None) => {
            drop(block);
            hold(values, width, rows, columns, left, s, tolerance, out);
            hold(values, width, rows, columns, right, s, tolerance, out);
        }
        (Some((left, right)), Some((first, second))) => {
            drop(block);
            for child in [left, right] {
                hold(values, width, rows, columns, child, first, tolerance, out);
                hold(values, width, rows, columns, child, second, tolerance, out);
            }
        }
    }
}

/// A matrix with few different values: the list of values and, for each row and column,
/// its position in the list in 1, 2, 4, 8 or 16 bits. Exact. See the [module](self).
#[derive(Debug, Clone)]
pub struct Coded {
    height: usize,
    width: usize,
    /// The different values, in the order they were first met.
    values: Vec<f64>,
    /// Bits for each position: 1, 2, 4, 8 or 16.
    bits: usize,
    words: Vec<u64>,
}

impl Coded {
    /// The most different values a coded matrix can hold.
    pub const MOST_VALUES: usize = 1 << 16;

    /// Build from a value for each row and column, rows first. Fails if there are more than
    /// [`Coded::MOST_VALUES`] different values.
    pub fn build(values: &[f64], height: usize, width: usize) -> Result<Coded> {
        if values.len() != height * width {
            return Err(PamError::InvalidValue(format!(
                "A matrix of {height} rows by {width} columns has {} values, not {}",
                height * width,
                values.len()
            )));
        }
        let mut list: Vec<f64> = Vec::new();
        let mut known: HashMap<u64, u32> = HashMap::new();
        let mut codes: Vec<u32> = Vec::with_capacity(values.len());
        for value in values {
            let next = list.len() as u32;
            let code = *known.entry(value.to_bits()).or_insert(next);
            if code == next {
                if list.len() == Coded::MOST_VALUES {
                    return Err(PamError::InvalidValue(format!(
                        "The matrix has more than {} different values, so it cannot be held coded",
                        Coded::MOST_VALUES
                    )));
                }
                list.push(*value);
            }
            codes.push(code);
        }
        let mut coded = Coded { height, width, values: list, bits: 1, words: Vec::new() };
        coded.bits = Coded::bits_for(coded.values.len());
        coded.words = vec![0u64; (codes.len() * coded.bits).div_ceil(64)];
        for (position, code) in codes.iter().enumerate() {
            coded.put(position, *code);
        }
        Ok(coded)
    }
    /// The fewest bits (of 1, 2, 4, 8 and 16) that tell this many values apart.
    fn bits_for(values: usize) -> usize {
        [1usize, 2, 4, 8, 16].into_iter().find(|bits| values <= 1 << bits).unwrap_or(16)
    }
    fn code(&self, position: usize) -> u32 {
        let at = position * self.bits;
        ((self.words[at / 64] >> (at % 64)) & ((1u64 << self.bits) - 1)) as u32
    }
    fn put(&mut self, position: usize, code: u32) {
        let at = position * self.bits;
        let mask = ((1u64 << self.bits) - 1) << (at % 64);
        self.words[at / 64] = (self.words[at / 64] & !mask) | (u64::from(code) << (at % 64));
    }
    /// Write the matrix as it is held, to be read by [`Coded::read`].
    pub fn write<W: Write>(&self, w: &mut W) -> io::Result<()> {
        bytes::put_len(w, self.height)?;
        bytes::put_len(w, self.width)?;
        bytes::put_len(w, self.bits)?;
        bytes::put_f64s(w, &self.values)?;
        bytes::put_u64s(w, &self.words)
    }
    /// Read a matrix written by [`Coded::write`]. What does not fit together (a file cut
    /// short, or not one of these) is an error.
    pub fn read<R: Read>(r: &mut R) -> io::Result<Coded> {
        let unfit = || bytes::bad("a coded matrix does not fit together");
        let height = bytes::get_len(r)?;
        let width = bytes::get_len(r)?;
        let bits = bytes::get_len(r)?;
        let values = bytes::get_f64s(r)?;
        let words = bytes::get_u64s(r)?;
        if ![1, 2, 4, 8, 16].contains(&bits) || values.len() > 1 << bits {
            return Err(unfit());
        }
        let places = height.checked_mul(width).ok_or_else(unfit)?;
        let needed = places.checked_mul(bits).ok_or_else(unfit)?;
        if words.len() != needed.div_ceil(64) {
            return Err(unfit());
        }
        let coded = Coded { height, width, values, bits, words };
        if coded.values.len() < 1 << bits && (0..places).any(|place| coded.code(place) as usize >= coded.values.len()) {
            return Err(unfit());
        }
        Ok(coded)
    }
    /// The number of rows.
    pub fn height(&self) -> usize {
        self.height
    }
    /// The number of columns.
    pub fn width(&self) -> usize {
        self.width
    }
    /// The different values held, in the order they were first met.
    pub fn values(&self) -> &[f64] {
        &self.values
    }
    /// One value.
    ///
    /// # Panics
    ///
    /// If the row or the column is out of range.
    pub fn at(&self, row: usize, column: usize) -> f64 {
        assert!(row < self.height && column < self.width, "row or column out of range");
        self.values[self.code(row * self.width + column) as usize]
    }
    /// One row into `out`, which has a place for each column.
    pub fn read_row(&self, row: usize, out: &mut [f64]) {
        assert_eq!(out.len(), self.width, "a row has a value for each column");
        for (column, o) in out.iter_mut().enumerate() {
            *o = self.at(row, column);
        }
    }
    /// One column into `out`, which has a place for each row.
    pub fn read_column(&self, column: usize, out: &mut [f64]) {
        assert_eq!(out.len(), self.height, "a column has a value for each row");
        for (row, o) in out.iter_mut().enumerate() {
            *o = self.at(row, column);
        }
    }
    /// The position of a value in the list, adding it if it is new; the positions take
    /// more bits when the list outgrows them.
    fn code_of(&mut self, value: f64) -> Result<u32> {
        if let Some(found) = self.values.iter().position(|v| v.to_bits() == value.to_bits()) {
            return Ok(found as u32);
        }
        if self.values.len() == Coded::MOST_VALUES {
            return Err(PamError::InvalidValue(format!(
                "A coded matrix holds at most {} different values",
                Coded::MOST_VALUES
            )));
        }
        self.values.push(value);
        let bits = Coded::bits_for(self.values.len());
        if bits != self.bits {
            let count = self.height * self.width;
            let codes: Vec<u32> = (0..count).map(|position| self.code(position)).collect();
            self.bits = bits;
            self.words = vec![0u64; (count * bits).div_ceil(64)];
            for (position, code) in codes.iter().enumerate() {
                self.put(position, *code);
            }
        }
        Ok(self.values.len() as u32 - 1)
    }
    /// Give one value.
    pub fn set(&mut self, row: usize, column: usize, value: f64) -> Result<()> {
        if row >= self.height || column >= self.width {
            return Err(PamError::OutOfRange(format!("There is no row {row} by column {column} in the matrix")));
        }
        let code = self.code_of(value)?;
        self.put(row * self.width + column, code);
        Ok(())
    }
    /// Give every row of one column the same value.
    pub fn set_column(&mut self, column: usize, value: f64) -> Result<()> {
        if column >= self.width {
            return Err(PamError::OutOfRange(format!("There is no column {column} in the matrix")));
        }
        let code = self.code_of(value)?;
        for row in 0..self.height {
            self.put(row * self.width + column, code);
        }
        Ok(())
    }
    /// The bytes held.
    pub fn bytes(&self) -> usize {
        self.words.len() * 8 + self.values.len() * 8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers from 0 to 1 that are the same on every run.
    struct Numbers(u64);
    impl Numbers {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    fn points(count: usize, seed: u64) -> Vec<Point> {
        let mut numbers = Numbers(seed);
        (0..count).map(|_| [numbers.next() * 100.0, numbers.next() * 60.0]).collect()
    }

    /// A matrix that varies smoothly with distance, with a step in it.
    fn smooth(rows: &[Point], columns: &[Point]) -> Vec<f64> {
        let mut out = Vec::new();
        for a in rows {
            for b in columns {
                let distance = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
                out.push(2.0 + distance * 1.3 + if b[0] > 50.0 { 4.0 } else { 0.0 });
            }
        }
        out
    }

    fn worst(matrix: &Hierarchical, values: &[f64]) -> f64 {
        let (height, width) = (matrix.height(), matrix.width());
        let mut worst = 0.0f64;
        let (mut row, mut column) = (vec![0.0; width], vec![0.0; height]);
        for r in 0..height {
            matrix.read_row(r, &mut row);
            for c in 0..width {
                worst = worst.max((row[c] - values[r * width + c]).abs());
                worst = worst.max((matrix.at(r, c) - values[r * width + c]).abs());
            }
        }
        for c in 0..width {
            matrix.read_column(c, &mut column);
            for r in 0..height {
                worst = worst.max((column[r] - values[r * width + c]).abs());
            }
        }
        worst
    }

    #[test]
    fn a_smooth_matrix_is_held_small_and_within_the_tolerance() {
        let (rows, columns) = (points(700, 1), points(640, 2));
        let values = smooth(&rows, &columns);
        let mut options = HierarchicalOptions::within(0.01);
        options.leaf = 32;
        let matrix = Hierarchical::build(&values, &rows, &columns, options).unwrap();
        assert!(worst(&matrix, &values) <= 0.01);
        let summary = matrix.summary();
        assert!(summary.low_rank_blocks > 0 && summary.highest_rank > 0);
        assert!(summary.bytes * 5 < values.len() * 16, "{summary:?}");
        // a looser tolerance takes less
        let loose =
            Hierarchical::build(&values, &rows, &columns, HierarchicalOptions { tolerance: 1.0, ..options }).unwrap();
        assert!(worst(&loose, &values) <= 1.0);
        assert!(loose.bytes() < matrix.bytes());
    }

    #[test]
    fn a_matrix_with_no_structure_is_still_within_the_tolerance() {
        let (rows, columns) = (points(150, 3), points(170, 4));
        let mut numbers = Numbers(5);
        let values: Vec<f64> = (0..150 * 170).map(|_| numbers.next() * 1000.0).collect();
        let matrix = Hierarchical::build(&values, &rows, &columns, HierarchicalOptions::within(1e-9)).unwrap();
        assert!(worst(&matrix, &values) <= 1e-9);
        // a tolerance of zero is exact
        let exact = Hierarchical::build(&values, &rows, &columns, HierarchicalOptions::within(0.0)).unwrap();
        assert_eq!(worst(&exact, &values), 0.0);
    }

    #[test]
    fn values_given_later_are_held_exactly() {
        let (rows, columns) = (points(90, 6), points(80, 7));
        let mut values = smooth(&rows, &columns);
        let mut matrix = Hierarchical::build(&values, &rows, &columns, HierarchicalOptions::within(0.05)).unwrap();
        let copy = matrix.clone();
        matrix.set(3, 5, -7.5).unwrap();
        matrix.set_column(11, 0.25).unwrap();
        matrix.set(4, 11, 9.0).unwrap();
        matrix.set_column(5, 1.5).unwrap(); // takes the place of the single value given in column 5
        values[4 * 80 + 11] = 9.0;
        for r in 0..90 {
            values[r * 80 + 5] = 1.5;
            if r != 4 {
                values[r * 80 + 11] = 0.25;
            }
        }
        assert!(worst(&matrix, &values) <= 0.05);
        assert_eq!((matrix.at(4, 11), matrix.at(3, 5), matrix.at(0, 11)), (9.0, 1.5, 0.25));
        // the copy made before is as it was
        assert!((copy.at(3, 5) - smooth(&rows, &columns)[3 * 80 + 5]).abs() <= 0.05);
        assert!(matrix.set(90, 0, 1.0).is_err() && matrix.set_column(80, 1.0).is_err());
        assert!(Hierarchical::build(&values[1..], &rows, &columns, HierarchicalOptions::within(0.1)).is_err());
        assert!(Hierarchical::build(&values, &rows, &columns, HierarchicalOptions::within(-1.0)).is_err());
    }

    #[test]
    fn an_empty_and_a_single_value_matrix() {
        let none = Hierarchical::build(&[], &[], &[], HierarchicalOptions::within(0.0)).unwrap();
        assert_eq!((none.height(), none.width(), none.summary().blocks), (0, 0, 0));
        let one = Hierarchical::build(&[4.5], &[[0.0, 0.0]], &[[1.0, 1.0]], HierarchicalOptions::within(0.0)).unwrap();
        assert_eq!(one.at(0, 0), 4.5);
    }

    #[test]
    fn a_coded_matrix_is_exact_and_takes_bits() {
        let values: Vec<f64> = (0..30 * 40).map(|i| if i % 7 == 0 { 1.0 } else { 0.0 }).collect();
        let mut coded = Coded::build(&values, 30, 40).unwrap();
        assert_eq!(coded.values(), &[1.0, 0.0]);
        assert_eq!(coded.bytes(), (30usize * 40).div_ceil(64) * 8 + 16);
        let (mut row, mut column) = (vec![0.0; 40], vec![0.0; 30]);
        coded.read_row(2, &mut row);
        assert_eq!(row, values[80..120]);
        coded.read_column(7, &mut column);
        assert_eq!(column, (0..30).map(|r| values[r * 40 + 7]).collect::<Vec<f64>>());
        // new values make the positions wider, and everything is still where it was
        coded.set(0, 1, 2.5).unwrap();
        coded.set_column(3, -1.0).unwrap();
        for extra in 0..20 {
            coded.set(1, extra, 10.0 + extra as f64).unwrap();
        }
        assert_eq!(
            (coded.at(0, 0), coded.at(0, 1), coded.at(9, 3), coded.at(1, 19), coded.at(2, 0)),
            (1.0, 2.5, -1.0, 29.0, 0.0)
        );
        assert_eq!(coded.values().len(), 24);
        assert!(coded.set(30, 0, 1.0).is_err() && coded.set_column(40, 1.0).is_err());
        // not a number is a value like any other
        coded.set(5, 5, f64::NAN).unwrap();
        assert!(coded.at(5, 5).is_nan());
    }

    #[test]
    fn a_matrix_with_too_many_values_is_not_coded() {
        let values: Vec<f64> = (0..257 * 256).map(f64::from).collect();
        assert!(Coded::build(&values, 257, 256).is_err());
        assert!(Coded::build(&values[..256 * 256], 256, 256).is_ok());
        assert!(Coded::build(&values, 2, 2).is_err());
    }
}
