//! Locations of activities and trip ends.
use crate::sym::Sym;
use crate::text::float_str;

/// A coordinate pair (assumed to be on a projected grid, in metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// East-west coordinate (metres in a projected system, or longitude).
    pub x: f64,
    /// North-south coordinate (metres in a projected system, or latitude).
    pub y: f64,
}

impl Point {
    /// A point at `(x, y)`.
    pub fn new(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    /// The centre of an S2 cell as a longitude (`x`) and latitude (`y`) in
    /// degrees. Accepts the 64 bit id of a cell of any level.
    pub fn from_s2_cell(id: u64) -> Point {
        const POS_TO_IJ: [[u64; 4]; 4] = [[0, 1, 3, 2], [0, 2, 3, 1], [3, 2, 0, 1], [3, 1, 0, 2]];
        const POS_TO_ORIENTATION: [usize; 4] = [1, 0, 0, 3];
        let face = id >> 61;
        let mut orientation = (face & 1) as usize;
        let (mut i, mut j) = (0u64, 0u64);
        for level in 0..30 {
            let pos = ((id >> (2 * (29 - level) + 1)) & 3) as usize;
            let ij = POS_TO_IJ[orientation][pos];
            i = (i << 1) | (ij >> 1);
            j = (j << 1) | (ij & 1);
            orientation ^= POS_TO_ORIENTATION[pos];
        }
        let delta = if id & 1 == 1 {
            1
        } else if (i ^ (id >> 2)) & 1 != 0 {
            2
        } else {
            0
        };
        let st_to_uv = |s: f64| {
            if s >= 0.5 { (1.0 / 3.0) * (4.0 * s * s - 1.0) } else { (1.0 / 3.0) * (1.0 - 4.0 * (1.0 - s) * (1.0 - s)) }
        };
        let scale = 0.5 / (1u64 << 30) as f64;
        let u = st_to_uv(scale * (2 * i + delta) as f64);
        let v = st_to_uv(scale * (2 * j + delta) as f64);
        let (x, y, z) = match face {
            0 => (1.0, u, v),
            1 => (-u, 1.0, v),
            2 => (-u, -v, 1.0),
            3 => (-1.0, -v, -u),
            4 => (v, -1.0, -u),
            _ => (v, u, -1.0),
        };
        Point { x: y.atan2(x).to_degrees(), y: z.atan2((x * x + y * y).sqrt()).to_degrees() }
    }
    /// Euclidean distance to another point.
    pub fn distance(&self, other: &Point) -> f64 {
        ((self.x - other.x).powi(2) + (self.y - other.y).powi(2)).powf(0.5)
    }
    /// WKT representation as produced by shapely (`POINT (x y)`).
    pub fn wkt(&self) -> String {
        format!("POINT ({} {})", wkt_num(self.x), wkt_num(self.y))
    }
    /// The point as a `geo` crate point.
    pub fn to_geo(&self) -> geo::Point<f64> {
        geo::Point::new(self.x, self.y)
    }
}

fn wkt_num(x: f64) -> String {
    let s = float_str(x);
    s.strip_suffix(".0").map(|t| t.to_string()).unwrap_or(s)
}

impl From<geo::Point<f64>> for Point {
    fn from(p: geo::Point<f64>) -> Self {
        Point::new(p.x(), p.y())
    }
}

/// A location described at up to three levels of detail: an exact point
/// (`loc`), a network link id (`link`) and a zone (`area`).
#[derive(Debug, Clone, Default)]
pub struct Location {
    /// A point location.
    pub loc: Option<Point>,
    /// The id of a network link.
    pub link: Option<Sym>,
    /// The name of a zone.
    pub area: Option<Sym>,
}

impl Location {
    /// A location from any of a point, a link and a zone.
    pub fn new(loc: Option<Point>, link: Option<Sym>, area: Option<Sym>) -> Location {
        Location { loc, link, area }
    }
    /// A location known only by its zone.
    pub fn from_area(area: impl Into<Sym>) -> Location {
        Location { loc: None, link: None, area: Some(area.into()) }
    }
    /// A location known only by its point.
    pub fn from_loc(loc: Point) -> Location {
        Location { loc: Some(loc), link: None, area: None }
    }
    /// The x coordinate, if there is a point.
    pub fn x(&self) -> Option<f64> {
        self.loc.map(|p| p.x)
    }
    /// The y coordinate, if there is a point.
    pub fn y(&self) -> Option<f64> {
        self.loc.map(|p| p.y)
    }
    /// True if any level of detail is set.
    pub fn exists(&self) -> bool {
        self.area.as_deref().is_some_and(|a| !a.is_empty())
            || self.link.as_deref().is_some_and(|a| !a.is_empty())
            || self.loc.is_some()
    }
    /// String form of the most detailed level available (`Location.min`).
    pub fn min_str(&self) -> Option<String> {
        if let Some(p) = &self.loc {
            return Some(p.wkt());
        }
        if let Some(l) = &self.link {
            return Some(l.to_string());
        }
        self.area.map(|a| a.to_string())
    }
    /// String form of the least detailed level available (`Location.max`).
    pub fn max_str(&self) -> Option<String> {
        if let Some(a) = &self.area {
            return Some(a.to_string());
        }
        if let Some(l) = &self.link {
            return Some(l.to_string());
        }
        self.loc.map(|p| p.wkt())
    }
    /// True if the location is in the named zone.
    pub fn matches_area(&self, area: &str) -> bool {
        self.area.as_deref() == Some(area)
    }
    /// Compare at the most detailed level both locations share. Returns
    /// `None` when the two have no level in common .
    pub fn try_eq(&self, other: &Location) -> Option<bool> {
        if let (Some(a), Some(b)) = (&self.loc, &other.loc) {
            return Some(a == b);
        }
        if let (Some(a), Some(b)) = (&self.link, &other.link) {
            return Some(a == b);
        }
        if let (Some(a), Some(b)) = (&self.area, &other.area) {
            return Some(a == b);
        }
        None
    }
}

impl PartialEq for Location {
    fn eq(&self, other: &Location) -> bool {
        self.try_eq(other).unwrap_or(false)
    }
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.min_str() {
            Some(s) => f.write_str(&s),
            None => f.write_str("None"),
        }
    }
}
