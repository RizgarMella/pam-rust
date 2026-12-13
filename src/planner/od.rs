//! Origin-destination data (skims, probabilities, availability) by mode.
//!
//! # How it is held
//!
//! The data is one matrix for each measure and mode. A matrix is held in the
//! form it is given in, which is one of four, or it is not held:
//!
//! - **in full** ([`OD::set_matrix`]): one value for each origin and
//!   destination. A travel time is like this.
//! - **by destination** ([`OD::set_by_destination`]): one value for each
//!   destination, which is the value from every origin. A total by
//!   destination or a price at a destination is like this. It takes one row,
//!   not a row for each origin.
//! - **hierarchical** ([`OD::set_hierarchical`]): for a matrix that varies
//!   smoothly between places, such as a travel time. It is given in full with
//!   where each zone is and a tolerance, and held in less memory with every
//!   value within the tolerance of the one given. See
//!   [`matrix`](crate::planner::matrix).
//! - **coded** ([`OD::set_coded`]): for a matrix with few different values,
//!   such as a yes or no or a number of steps. It is exact, and takes a few
//!   bits for each origin and destination.
//! - **not held**: a dataset made with [`OD::unfilled`] holds nothing until
//!   it is given, so a model can be given only the measures it uses.
//!   [`OD::require`] says which are missing, and the choice model checks its
//!   formulas against what is held before it starts.
//!
//! The form is the caller's statement of what the measure is. It is never
//! worked out from the values: a matrix given in full is held in full even
//! if it is all zeros today, and a matrix is hierarchical or coded only
//! because it was given that way. [`OD::stored_bytes`], [`OD::stored_values`]
//! and [`OD::dense_values`] report the memory taken.
//!
//! Whatever the form, a matrix is read the same way: a value ([`OD::at`]), the
//! values from one origin ([`OD::row`]) or to one destination
//! ([`OD::column`]). In the hierarchical and coded forms a row is worked out
//! when it is asked for, so [`OD::row`] gives the values held where it can
//! and a new list where it cannot.
//!
//! A copy of a dataset shares its matrices with the original until one of
//! them is written to, so handing a dataset to a model does not double it.
//!
//! # Kept in a file
//!
//! [`OD::save`] writes a dataset as it is held and [`OD::load`] reads it
//! back: the same names, every matrix in the form it was given in, and the
//! same values to the last bit. Nothing is built again on reading, so data
//! that takes minutes to prepare (a hierarchical matrix is worked out from
//! the matrix in full) is prepared once and then read in about the time it
//! takes to read the bytes. A file carries a line of text, given when it is
//! saved, to say what it was made from; [`OD::built_from`] reads that line
//! alone, so that a run can check a file is the one it expects before using
//! it.
use crate::error::{PamError, Result};
use crate::planner::bytes;
use crate::planner::matrix::{Coded, Hierarchical, HierarchicalOptions, HierarchicalSummary, Point};
use std::borrow::Cow;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::Arc;

/// The first bytes of a file written by [`OD::save`]; the last is the version of the layout.
const FILE_MARK: &[u8; 8] = b"pam-od\0\x01";

/// Labels of the four OD dimensions.
#[derive(Debug, Clone, PartialEq)]
pub struct Labels {
    /// The measures held, such as `time`, `distance` or `od_probs`.
    pub vars: Vec<String>,
    /// Origin zone names.
    pub origin_zones: Vec<String>,
    /// Destination zone names.
    pub destination_zones: Vec<String>,
    /// Mode names.
    pub mode: Vec<String>,
}

/// One matrix of an [`OD`]: a measure by a mode.
#[derive(Debug, Clone)]
enum Plane {
    /// Not given.
    NotHeld,
    /// One value for each origin and destination, origins first.
    Full(Arc<Vec<f64>>),
    /// One value for each destination, the same from every origin.
    ByDestination(Arc<Vec<f64>>),
    /// A tree of blocks, each low rank or in full, within a tolerance.
    Hierarchical(Arc<Hierarchical>),
    /// A short list of values and a position in it for each origin and destination.
    Coded(Arc<Coded>),
}

/// How one matrix of an [`OD`] is held; see [`OD::form`] and the [module](self).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Not given: reading it is an error.
    NotHeld,
    /// In full: one value for each origin and destination.
    Full,
    /// By destination: one value for each destination, the same from every origin.
    ByDestination,
    /// Hierarchical: in less memory, every value within a tolerance of the one given.
    Hierarchical,
    /// Coded: a short list of values and a position in it for each origin and destination.
    Coded,
}

/// Holds origin-destination matrices for a number of variables and modes,
/// read as a 4D array ordered `(variable, origin, destination, mode)`. Each
/// matrix is held in the form it was given in; see the [module](self).
#[derive(Debug, Clone)]
pub struct OD {
    /// One matrix for each measure and mode, measures first.
    planes: Vec<Plane>,
    /// Names along each of the four dimensions.
    pub labels: Labels,
}

/// A single OD matrix for a variable and mode (`matrix[origin][destination]`).
#[derive(Debug, Clone)]
pub struct ODMatrix {
    /// The measure, such as `time`.
    pub var: String,
    /// The mode the matrix is for.
    pub mode: String,
    /// Origin zone names (rows).
    pub origin_zones: Vec<String>,
    /// Destination zone names (columns).
    pub destination_zones: Vec<String>,
    /// Values by origin (rows) and destination (columns).
    pub matrix: Vec<Vec<f64>>,
}

impl OD {
    /// OD data from values ordered by measure, origin, destination and mode, and labels:
    /// every matrix held in full. Fails if the number of values does not match the labels.
    pub fn new(data: Vec<f64>, labels: Labels) -> Result<OD> {
        let (nv, no, nd, nm) =
            (labels.vars.len(), labels.origin_zones.len(), labels.destination_zones.len(), labels.mode.len());
        if data.len() != nv * no * nd * nm {
            return Err(PamError::InvalidValue(
                "The number of labels should match the number of elements in each dimension of the OD dataset".into(),
            ));
        }
        let mut od = OD::unfilled(labels);
        for v in 0..nv {
            for m in 0..nm {
                let mut plane = Vec::with_capacity(no * nd);
                for o in 0..no {
                    for d in 0..nd {
                        plane.push(data[((v * no + o) * nd + d) * nm + m]);
                    }
                }
                od.set_matrix(v, m, plane)?;
            }
        }
        Ok(od)
    }
    /// OD data for the labels with no matrix held, to be given a matrix at a time with
    /// [`OD::set_matrix`] or [`OD::set_by_destination`]. What is never given takes no memory.
    pub fn unfilled(labels: Labels) -> OD {
        let planes = vec![Plane::NotHeld; labels.vars.len() * labels.mode.len()];
        OD { planes, labels }
    }
    /// Sizes of the four dimensions: measures, origins, destinations and modes.
    pub fn shape(&self) -> [usize; 4] {
        [
            self.labels.vars.len(),
            self.labels.origin_zones.len(),
            self.labels.destination_zones.len(),
            self.labels.mode.len(),
        ]
    }
    fn pos(labels: &[String], value: &str) -> Result<usize> {
        labels
            .iter()
            .position(|l| l == value)
            .ok_or_else(|| PamError::OutOfRange(format!("Invalid slice value {value}")))
    }
    /// Position of a measure.
    pub fn var_index(&self, v: &str) -> Result<usize> {
        Self::pos(&self.labels.vars, v)
    }
    /// Position of an origin zone.
    pub fn origin_index(&self, v: &str) -> Result<usize> {
        Self::pos(&self.labels.origin_zones, v)
    }
    /// Position of a destination zone.
    pub fn destination_index(&self, v: &str) -> Result<usize> {
        Self::pos(&self.labels.destination_zones, v)
    }
    /// Position of a mode.
    pub fn mode_index(&self, v: &str) -> Result<usize> {
        Self::pos(&self.labels.mode, v)
    }
    fn plane_index(&self, v: usize, m: usize) -> Result<usize> {
        let s = self.shape();
        if v >= s[0] || m >= s[3] {
            return Err(PamError::OutOfRange(format!("There is no measure {v} by mode {m} in the OD dataset")));
        }
        Ok(v * s[3] + m)
    }
    fn not_held(&self, v: usize, m: usize) -> PamError {
        PamError::NotFound(format!(
            "'{}' by '{}' is named in the OD dataset but has not been given",
            self.labels.vars[v], self.labels.mode[m]
        ))
    }
    /// A single value by positions.
    ///
    /// # Panics
    ///
    /// If the matrix is not held or a position is out of range. [`OD::require`] checks a
    /// dataset before it is read this way.
    #[inline]
    pub fn at(&self, v: usize, o: usize, d: usize, m: usize) -> f64 {
        let nd = self.labels.destination_zones.len();
        match &self.planes[v * self.labels.mode.len() + m] {
            Plane::Full(values) => values[o * nd..(o + 1) * nd][d],
            Plane::ByDestination(values) => {
                assert!(o < self.labels.origin_zones.len(), "origin out of range");
                values[d]
            }
            Plane::Hierarchical(matrix) => matrix.at(o, d),
            Plane::Coded(matrix) => matrix.at(o, d),
            Plane::NotHeld => panic!("{}", self.not_held(v, m)),
        }
    }
    /// The values of one measure by one mode from one origin to every destination, by
    /// positions. A matrix held in full or by destination is not copied; in the other forms
    /// the row is worked out.
    ///
    /// # Panics
    ///
    /// As [`OD::at`].
    #[inline]
    pub fn row(&self, v: usize, o: usize, m: usize) -> Cow<'_, [f64]> {
        let nd = self.labels.destination_zones.len();
        match &self.planes[v * self.labels.mode.len() + m] {
            Plane::Full(values) => Cow::Borrowed(&values[o * nd..(o + 1) * nd]),
            Plane::ByDestination(values) => {
                assert!(o < self.labels.origin_zones.len(), "origin out of range");
                Cow::Borrowed(values.as_slice())
            }
            Plane::Hierarchical(matrix) => {
                let mut out = vec![0.0; nd];
                matrix.read_row(o, &mut out);
                Cow::Owned(out)
            }
            Plane::Coded(matrix) => {
                let mut out = vec![0.0; nd];
                matrix.read_row(o, &mut out);
                Cow::Owned(out)
            }
            Plane::NotHeld => panic!("{}", self.not_held(v, m)),
        }
    }
    /// The values of one measure by one mode from every origin to one destination, by
    /// positions.
    ///
    /// # Panics
    ///
    /// As [`OD::at`].
    pub fn column(&self, v: usize, d: usize, m: usize) -> Vec<f64> {
        let (no, nd) = (self.labels.origin_zones.len(), self.labels.destination_zones.len());
        match &self.planes[v * self.labels.mode.len() + m] {
            Plane::Full(values) => {
                assert!(d < nd, "destination out of range");
                (0..no).map(|o| values[o * nd + d]).collect()
            }
            Plane::ByDestination(values) => vec![values[d]; no],
            Plane::Hierarchical(matrix) => {
                let mut out = vec![0.0; no];
                matrix.read_column(d, &mut out);
                out
            }
            Plane::Coded(matrix) => {
                let mut out = vec![0.0; no];
                matrix.read_column(d, &mut out);
                out
            }
            Plane::NotHeld => panic!("{}", self.not_held(v, m)),
        }
    }
    /// Whether one measure by one mode is held, and in which form.
    pub fn form(&self, v: usize, m: usize) -> Result<Form> {
        Ok(match &self.planes[self.plane_index(v, m)?] {
            Plane::NotHeld => Form::NotHeld,
            Plane::Full(_) => Form::Full,
            Plane::ByDestination(_) => Form::ByDestination,
            Plane::Hierarchical(_) => Form::Hierarchical,
            Plane::Coded(_) => Form::Coded,
        })
    }
    fn held(&self, v: usize, m: usize) -> Result<()> {
        match self.form(v, m)? {
            Form::NotHeld => Err(self.not_held(v, m)),
            _ => Ok(()),
        }
    }
    /// Check that the named measures are held for every mode. The error names every measure
    /// and mode that is missing, and any name that is not a measure of the dataset.
    pub fn require<S: AsRef<str>>(&self, measures: &[S]) -> Result<()> {
        let mut missing = Vec::new();
        for name in measures {
            match self.labels.vars.iter().position(|v| v == name.as_ref()) {
                None => missing.push(format!("'{}' (not a measure of the dataset)", name.as_ref())),
                Some(v) => {
                    for (m, mode) in self.labels.mode.iter().enumerate() {
                        if matches!(self.planes[v * self.labels.mode.len() + m], Plane::NotHeld) {
                            missing.push(format!("'{}' by '{mode}'", name.as_ref()));
                        }
                    }
                }
            }
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(PamError::NotFound(format!("The OD dataset has not been given: {}", missing.join(", "))))
        }
    }
    /// Check that every measure is held for every mode.
    pub fn require_all(&self) -> Result<()> {
        self.require(&self.labels.vars)
    }
    /// A single value by labels.
    pub fn get(&self, var: &str, origin: &str, destination: &str, mode: &str) -> Result<f64> {
        let (v, o, d, m) = (
            self.var_index(var)?,
            self.origin_index(origin)?,
            self.destination_index(destination)?,
            self.mode_index(mode)?,
        );
        self.held(v, m)?;
        Ok(self.at(v, o, d, m))
    }
    /// Values to all destinations: `od[var, origin, :, mode]`.
    pub fn from_origin(&self, var: &str, origin: &str, mode: &str) -> Result<Vec<f64>> {
        let (v, o, m) = (self.var_index(var)?, self.origin_index(origin)?, self.mode_index(mode)?);
        self.held(v, m)?;
        Ok(self.row(v, o, m).into_owned())
    }
    /// Values from all origins: `od[var, :, destination, mode]`.
    pub fn to_destination(&self, var: &str, destination: &str, mode: &str) -> Result<Vec<f64>> {
        let (v, d, m) = (self.var_index(var)?, self.destination_index(destination)?, self.mode_index(mode)?);
        self.held(v, m)?;
        Ok(self.column(v, d, m))
    }
    /// Values to all destinations by all modes: `od[var, origin]`, row-major
    /// `(destination, mode)`.
    pub fn from_origin_all_modes(&self, var: &str, origin: &str) -> Result<Vec<f64>> {
        let (v, o) = (self.var_index(var)?, self.origin_index(origin)?);
        let s = self.shape();
        for m in 0..s[3] {
            self.held(v, m)?;
        }
        let mut out = Vec::with_capacity(s[2] * s[3]);
        for d in 0..s[2] {
            for m in 0..s[3] {
                out.push(self.at(v, o, d, m));
            }
        }
        Ok(out)
    }

    /// A copy of one measure by one mode as origins by destinations, origins first, whichever
    /// form it is held in.
    pub fn matrix(&self, v: usize, m: usize) -> Result<Vec<f64>> {
        let no = self.labels.origin_zones.len();
        match &self.planes[self.plane_index(v, m)?] {
            Plane::Full(values) => Ok(values.as_ref().clone()),
            Plane::ByDestination(values) => {
                let mut out = Vec::with_capacity(no * values.len());
                for _ in 0..no {
                    out.extend_from_slice(values);
                }
                Ok(out)
            }
            Plane::Hierarchical(_) | Plane::Coded(_) => {
                let mut out = Vec::with_capacity(no * self.labels.destination_zones.len());
                for o in 0..no {
                    out.extend_from_slice(&self.row(v, o, m));
                }
                Ok(out)
            }
            Plane::NotHeld => Err(self.not_held(v, m)),
        }
    }
    /// The values by destination of a measure by a mode held by destination; an error if it
    /// is held in another form or not held.
    pub fn by_destination(&self, v: usize, m: usize) -> Result<&[f64]> {
        match &self.planes[self.plane_index(v, m)?] {
            Plane::ByDestination(values) => Ok(values.as_slice()),
            Plane::NotHeld => Err(self.not_held(v, m)),
            _ => Err(PamError::WrongKind(format!(
                "'{}' by '{}' is not held by destination",
                self.labels.vars[v], self.labels.mode[m]
            ))),
        }
    }
    fn full_size(&self, values: usize) -> Result<()> {
        let expected = self.labels.origin_zones.len() * self.labels.destination_zones.len();
        if values != expected {
            return Err(PamError::InvalidValue(format!(
                "A matrix of the OD dataset has {expected} values (origins by destinations), not {values}"
            )));
        }
        Ok(())
    }
    /// Give one measure by one mode to be held hierarchically: a value for each origin and
    /// destination, origins first, where each origin and each destination is, and the
    /// tolerance and other settings. Every value read back is within the tolerance of the
    /// value given; see [`matrix`](crate::planner::matrix). The values given are not kept.
    pub fn set_hierarchical(
        &mut self,
        v: usize,
        m: usize,
        values: &[f64],
        origin_points: &[Point],
        destination_points: &[Point],
        options: HierarchicalOptions,
    ) -> Result<()> {
        let index = self.plane_index(v, m)?;
        self.full_size(values.len())?;
        if origin_points.len() != self.labels.origin_zones.len()
            || destination_points.len() != self.labels.destination_zones.len()
        {
            return Err(PamError::InvalidValue(
                "A hierarchical matrix needs a point for each origin and each destination".into(),
            ));
        }
        let matrix = Hierarchical::build(values, origin_points, destination_points, options)?;
        self.planes[index] = Plane::Hierarchical(Arc::new(matrix));
        Ok(())
    }
    /// What a measure by a mode held hierarchically holds; an error if it is held in another
    /// form or not held.
    pub fn hierarchical_summary(&self, v: usize, m: usize) -> Result<HierarchicalSummary> {
        match &self.planes[self.plane_index(v, m)?] {
            Plane::Hierarchical(matrix) => Ok(matrix.summary()),
            Plane::NotHeld => Err(self.not_held(v, m)),
            _ => Err(PamError::WrongKind(format!(
                "'{}' by '{}' is not held hierarchically",
                self.labels.vars[v], self.labels.mode[m]
            ))),
        }
    }
    /// Give one measure by one mode to be held coded: a value for each origin and
    /// destination, origins first, of which no more than [`Coded::MOST_VALUES`] are
    /// different. It is exact.
    pub fn set_coded(&mut self, v: usize, m: usize, values: &[f64]) -> Result<()> {
        let index = self.plane_index(v, m)?;
        self.full_size(values.len())?;
        let matrix = Coded::build(values, self.labels.origin_zones.len(), self.labels.destination_zones.len())?;
        self.planes[index] = Plane::Coded(Arc::new(matrix));
        Ok(())
    }
    /// Give one measure by one mode in full: a value for each origin and destination, origins
    /// first. It is held in full whatever its values are.
    pub fn set_matrix(&mut self, v: usize, m: usize, values: Vec<f64>) -> Result<()> {
        let index = self.plane_index(v, m)?;
        self.full_size(values.len())?;
        self.planes[index] = Plane::Full(Arc::new(values));
        Ok(())
    }
    /// Give one measure by one mode by destination: a value for each destination, which is
    /// the value from every origin.
    pub fn set_by_destination(&mut self, v: usize, m: usize, values: Vec<f64>) -> Result<()> {
        let index = self.plane_index(v, m)?;
        if values.len() != self.labels.destination_zones.len() {
            return Err(PamError::InvalidValue(format!(
                "A measure by destination has {} values (destinations), not {}",
                self.labels.destination_zones.len(),
                values.len()
            )));
        }
        self.planes[index] = Plane::ByDestination(Arc::new(values));
        Ok(())
    }
    /// Stop holding one measure by one mode.
    pub fn unset(&mut self, v: usize, m: usize) -> Result<()> {
        let index = self.plane_index(v, m)?;
        self.planes[index] = Plane::NotHeld;
        Ok(())
    }
    /// Set a single value of a matrix held in full, hierarchically or coded. A measure held
    /// by destination has no value for one origin alone: use [`OD::set_destination`], or
    /// give it in full. In a hierarchical matrix the value is held exactly, apart from the
    /// rest, which suits a few values and not a change throughout.
    pub fn set(&mut self, v: usize, o: usize, d: usize, m: usize, value: f64) -> Result<()> {
        let index = self.plane_index(v, m)?;
        let (no, nd) = (self.labels.origin_zones.len(), self.labels.destination_zones.len());
        if o >= no || d >= nd {
            return Err(PamError::OutOfRange(format!("There is no origin {o} to destination {d} in the OD dataset")));
        }
        match &mut self.planes[index] {
            Plane::Full(values) => {
                Arc::make_mut(values)[o * nd + d] = value;
                Ok(())
            }
            Plane::Hierarchical(matrix) => Arc::make_mut(matrix).set(o, d, value),
            Plane::Coded(matrix) => Arc::make_mut(matrix).set(o, d, value),
            Plane::ByDestination(_) => Err(PamError::WrongKind(format!(
                "'{}' by '{}' is held by destination, so one origin cannot be given a value of its own",
                self.labels.vars[v], self.labels.mode[m]
            ))),
            Plane::NotHeld => Err(self.not_held(v, m)),
        }
    }
    /// Set the value of one destination from every origin, in any form.
    pub fn set_destination(&mut self, v: usize, d: usize, m: usize, value: f64) -> Result<()> {
        let index = self.plane_index(v, m)?;
        let (no, nd) = (self.labels.origin_zones.len(), self.labels.destination_zones.len());
        if d >= nd {
            return Err(PamError::OutOfRange(format!("There is no destination {d} in the OD dataset")));
        }
        match &mut self.planes[index] {
            Plane::Full(values) => {
                let values = Arc::make_mut(values);
                for o in 0..no {
                    values[o * nd + d] = value;
                }
                Ok(())
            }
            Plane::ByDestination(values) => {
                Arc::make_mut(values)[d] = value;
                Ok(())
            }
            Plane::Hierarchical(matrix) => Arc::make_mut(matrix).set_column(d, value),
            Plane::Coded(matrix) => Arc::make_mut(matrix).set_column(d, value),
            Plane::NotHeld => Err(self.not_held(v, m)),
        }
    }
    /// Write the dataset as it is held to a file, with a line of text to say what it was
    /// made from (the inputs, their dates, the settings: whatever a later run should be
    /// able to check). See [the module](self#kept-in-a-file).
    pub fn save(&self, path: impl AsRef<Path>, built_from: &str) -> Result<()> {
        let path = path.as_ref();
        let failed = |e: io::Error| PamError::Io(format!("{}: {e}", path.display()));
        let mut w = BufWriter::new(File::create(path).map_err(failed)?);
        self.write(&mut w, built_from).and_then(|_| w.flush()).map_err(failed)
    }
    fn write<W: Write>(&self, w: &mut W, built_from: &str) -> io::Result<()> {
        w.write_all(FILE_MARK)?;
        bytes::put_text(w, built_from)?;
        let labels = &self.labels;
        for names in [&labels.vars, &labels.origin_zones, &labels.destination_zones, &labels.mode] {
            bytes::put_len(w, names.len())?;
            for name in names {
                bytes::put_text(w, name)?;
            }
        }
        for plane in &self.planes {
            match plane {
                Plane::NotHeld => bytes::put_u8(w, 0)?,
                Plane::Full(values) => {
                    bytes::put_u8(w, 1)?;
                    bytes::put_f64s(w, values)?;
                }
                Plane::ByDestination(values) => {
                    bytes::put_u8(w, 2)?;
                    bytes::put_f64s(w, values)?;
                }
                Plane::Hierarchical(matrix) => {
                    bytes::put_u8(w, 3)?;
                    matrix.write(w)?;
                }
                Plane::Coded(matrix) => {
                    bytes::put_u8(w, 4)?;
                    matrix.write(w)?;
                }
            }
        }
        Ok(())
    }
    /// The start of a file written by [`OD::save`]: the line of text and the names.
    fn read_start<R: Read>(r: &mut R) -> io::Result<(String, Labels)> {
        let mut mark = [0u8; 8];
        r.read_exact(&mut mark)?;
        if mark[..7] != FILE_MARK[..7] {
            return Err(bytes::bad("this is not a file of travel data written by pam"));
        }
        if mark[7] != FILE_MARK[7] {
            return Err(bytes::bad("this file of travel data was written by a later version of pam"));
        }
        let built_from = bytes::get_text(r)?;
        let mut names = Vec::new();
        for _ in 0..4 {
            let mut list = Vec::new();
            for _ in 0..bytes::get_len(r)? {
                list.push(bytes::get_text(r)?);
            }
            names.push(list);
        }
        let mode = names.pop().unwrap_or_default();
        let destination_zones = names.pop().unwrap_or_default();
        let origin_zones = names.pop().unwrap_or_default();
        let vars = names.pop().unwrap_or_default();
        Ok((built_from, Labels { vars, origin_zones, destination_zones, mode }))
    }
    fn read<R: Read>(r: &mut R) -> io::Result<(OD, String)> {
        let unfit = || bytes::bad("a matrix is not the size of the names it is for");
        let (built_from, labels) = OD::read_start(r)?;
        let (no, nd) = (labels.origin_zones.len(), labels.destination_zones.len());
        let mut planes = Vec::new();
        for _ in 0..labels.vars.len() * labels.mode.len() {
            planes.push(match bytes::get_u8(r)? {
                0 => Plane::NotHeld,
                1 => {
                    let values = bytes::get_f64s(r)?;
                    if values.len() != no * nd {
                        return Err(unfit());
                    }
                    Plane::Full(Arc::new(values))
                }
                2 => {
                    let values = bytes::get_f64s(r)?;
                    if values.len() != nd {
                        return Err(unfit());
                    }
                    Plane::ByDestination(Arc::new(values))
                }
                3 => {
                    let matrix = Hierarchical::read(r)?;
                    if (matrix.height(), matrix.width()) != (no, nd) {
                        return Err(unfit());
                    }
                    Plane::Hierarchical(Arc::new(matrix))
                }
                4 => {
                    let matrix = Coded::read(r)?;
                    if (matrix.height(), matrix.width()) != (no, nd) {
                        return Err(unfit());
                    }
                    Plane::Coded(Arc::new(matrix))
                }
                _ => return Err(bytes::bad("a matrix is in a form this version of pam does not know")),
            });
        }
        Ok((OD { planes, labels }, built_from))
    }
    /// Read a dataset written by [`OD::save`], and the line of text it was saved with.
    pub fn load(path: impl AsRef<Path>) -> Result<(OD, String)> {
        let path = path.as_ref();
        let failed = |e: io::Error| PamError::Io(format!("{}: {e}", path.display()));
        OD::read(&mut BufReader::new(File::open(path).map_err(failed)?)).map_err(failed)
    }
    /// The line of text a file written by [`OD::save`] was saved with, without reading
    /// the data.
    pub fn built_from(path: impl AsRef<Path>) -> Result<String> {
        let path = path.as_ref();
        let failed = |e: io::Error| PamError::Io(format!("{}: {e}", path.display()));
        let start = OD::read_start(&mut BufReader::new(File::open(path).map_err(failed)?)).map_err(failed)?;
        Ok(start.0)
    }
    /// The bytes held by the matrices: 8 for each value of a matrix held in full or by
    /// destination, and what a hierarchical or coded matrix takes.
    pub fn stored_bytes(&self) -> usize {
        self.planes
            .iter()
            .map(|plane| match plane {
                Plane::Full(values) | Plane::ByDestination(values) => values.len() * 8,
                Plane::Hierarchical(matrix) => matrix.bytes(),
                Plane::Coded(matrix) => matrix.bytes(),
                Plane::NotHeld => 0,
            })
            .sum()
    }
    /// The memory held, counted in 64 bit values: origins by destinations for each matrix
    /// held in full, destinations for each held by destination, and the bytes of a
    /// hierarchical or coded matrix divided by 8, rounded up.
    pub fn stored_values(&self) -> usize {
        self.planes
            .iter()
            .map(|plane| match plane {
                Plane::Full(values) | Plane::ByDestination(values) => values.len(),
                Plane::Hierarchical(matrix) => matrix.bytes().div_ceil(8),
                Plane::Coded(matrix) => matrix.bytes().div_ceil(8),
                Plane::NotHeld => 0,
            })
            .sum()
    }
    /// The number of values the dataset would take with every matrix in full: measures by
    /// origins by destinations by modes.
    pub fn dense_values(&self) -> usize {
        self.shape().iter().product()
    }
    /// A copy of all the data as one array ordered by measure, origin, destination and mode.
    /// Every matrix has to be held.
    pub fn to_dense(&self) -> Result<Vec<f64>> {
        self.require_all()?;
        let s = self.shape();
        let mut out = Vec::with_capacity(self.dense_values());
        for v in 0..s[0] {
            for o in 0..s[1] {
                for d in 0..s[2] {
                    for m in 0..s[3] {
                        out.push(self.at(v, o, d, m));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Build from individual matrices; every variable needs a matrix for every mode.
    pub fn from_matrices(matrices: &[ODMatrix]) -> Result<OD> {
        let first = matrices.first().ok_or_else(|| PamError::InvalidValue("No matrices provided".into()))?;
        let mut vars: Vec<String> = Vec::new();
        let mut modes: Vec<String> = Vec::new();
        for m in matrices {
            if !vars.contains(&m.var) {
                vars.push(m.var.clone());
            }
            if !modes.contains(&m.mode) {
                modes.push(m.mode.clone());
            }
        }
        let labels = Labels {
            vars,
            origin_zones: first.origin_zones.clone(),
            destination_zones: first.destination_zones.clone(),
            mode: modes,
        };
        let (no, nd) = (labels.origin_zones.len(), labels.destination_zones.len());
        let mut seen: Vec<(String, String)> = Vec::new();
        for m in matrices {
            if m.origin_zones != labels.origin_zones || m.destination_zones != labels.destination_zones {
                return Err(PamError::InvalidValue("Please check zone labels".into()));
            }
            if m.matrix.len() != no || m.matrix.iter().any(|r| r.len() != nd) {
                return Err(PamError::InvalidValue("Please check matrix dimensions".into()));
            }
            let key = (m.var.clone(), m.mode.clone());
            if seen.contains(&key) {
                return Err(PamError::InvalidValue("No duplicate keys are allowed".into()));
            }
            seen.push(key);
        }
        for v in &labels.vars {
            for m in &labels.mode {
                if !seen.contains(&(v.clone(), m.clone())) {
                    return Err(PamError::InvalidValue(format!(
                        "Combination ('{v}', '{m}') missing from the input matrices"
                    )));
                }
            }
        }
        let mut od = OD::unfilled(labels);
        for mat in matrices {
            let v = od.labels.vars.iter().position(|x| *x == mat.var).unwrap();
            let m = od.labels.mode.iter().position(|x| *x == mat.mode).unwrap();
            let mut plane = Vec::with_capacity(no * nd);
            for row in &mat.matrix {
                plane.extend_from_slice(row);
            }
            od.set_matrix(v, m, plane)?;
        }
        Ok(od)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(no: usize, nd: usize) -> Labels {
        Labels {
            vars: vec!["time".into(), "total".into()],
            origin_zones: (0..no).map(|i| format!("o{i}")).collect(),
            destination_zones: (0..nd).map(|i| format!("d{i}")).collect(),
            mode: vec!["car".into(), "bus".into()],
        }
    }

    #[test]
    fn a_dense_array_is_held_in_full_whatever_its_values() {
        // `total` is all zeros: it is still held in full, because it was given in full
        let l = labels(3, 4);
        let mut data = Vec::new();
        for v in 0..2 {
            for o in 0..3 {
                for d in 0..4 {
                    for m in 0..2 {
                        data.push(if v == 0 { (o * 10 + d) as f64 + m as f64 * 0.5 } else { 0.0 });
                    }
                }
            }
        }
        let od = OD::new(data.clone(), l).unwrap();
        assert_eq!(od.to_dense().unwrap(), data);
        assert_eq!((od.form(0, 0).unwrap(), od.form(1, 1).unwrap()), (Form::Full, Form::Full));
        assert_eq!(od.stored_values(), od.dense_values());
        assert_eq!(od.from_origin("time", "o1", "car").unwrap(), vec![10.0, 11.0, 12.0, 13.0]);
        assert_eq!(od.to_destination("time", "d1", "bus").unwrap(), vec![1.5, 11.5, 21.5]);
    }

    #[test]
    fn a_measure_by_destination_takes_one_row_and_reads_from_every_origin() {
        let mut od = OD::unfilled(labels(3, 4));
        assert_eq!(od.stored_values(), 0);
        od.set_matrix(0, 0, (0..12).map(f64::from).collect()).unwrap();
        od.set_by_destination(1, 0, vec![5.0, 6.0, 7.0, 8.0]).unwrap();
        assert_eq!(od.stored_values(), 12 + 4);
        assert_eq!(od.dense_values(), 48);
        assert_eq!(od.form(1, 0).unwrap(), Form::ByDestination);
        assert_eq!((od.at(1, 0, 2, 0), od.at(1, 2, 2, 0)), (7.0, 7.0));
        assert_eq!(od.matrix(1, 0).unwrap().len(), 12);
        assert_eq!(od.by_destination(1, 0).unwrap(), &[5.0, 6.0, 7.0, 8.0]);
        assert!(od.by_destination(0, 0).is_err());
        // one destination from every origin: allowed in both forms
        od.set_destination(1, 3, 0, 0.5).unwrap();
        od.set_destination(0, 0, 0, -1.0).unwrap();
        assert_eq!((od.at(1, 1, 3, 0), od.at(0, 0, 0, 0), od.at(0, 2, 0, 0)), (0.5, -1.0, -1.0));
        // one origin alone: only for a matrix held in full
        od.set(0, 1, 1, 0, 99.0).unwrap();
        assert_eq!(od.at(0, 1, 1, 0), 99.0);
        assert!(od.set(1, 1, 1, 0, 99.0).is_err());
        assert!(od.set_matrix(0, 0, vec![0.0; 5]).is_err());
        assert!(od.set_by_destination(9, 0, vec![0.0; 4]).is_err());
    }

    #[test]
    fn what_was_not_given_is_named_and_not_read_as_zero() {
        let mut od = OD::unfilled(labels(2, 2));
        od.set_matrix(0, 0, vec![1.0, 2.0, 3.0, 4.0]).unwrap();
        od.set_matrix(0, 1, vec![1.0, 2.0, 3.0, 4.0]).unwrap();
        od.set_by_destination(1, 0, vec![1.0, 2.0]).unwrap();
        assert!(od.require(&["time"]).is_ok());
        let missing = od.require(&["time", "total", "fare"]).unwrap_err().to_string();
        assert!(missing.contains("'total' by 'bus'") && missing.contains("'fare'") && !missing.contains("'time'"));
        assert!(od.get("total", "o0", "d0", "bus").is_err());
        assert!(od.from_origin_all_modes("total", "o0").is_err());
        assert!(od.to_dense().is_err());
        od.unset(0, 1).unwrap();
        assert_eq!(od.form(0, 1).unwrap(), Form::NotHeld);
    }

    #[test]
    fn hierarchical_and_coded_matrices_read_as_any_other() {
        let (no, nd) = (150, 140);
        let place = |i: usize, shift: f64| [(i % 13) as f64 * 3.0 + shift, (i / 13) as f64 * 2.0];
        let origins: Vec<[f64; 2]> = (0..no).map(|i| place(i, 0.0)).collect();
        let destinations: Vec<[f64; 2]> = (0..nd).map(|i| place(i, 0.5)).collect();
        let mut time = Vec::new();
        let mut near = Vec::new();
        for a in &origins {
            for b in &destinations {
                let distance = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
                time.push(3.0 + 1.5 * distance);
                near.push(if distance <= 10.0 { 1.0 } else { 0.0 });
            }
        }
        let mut od = OD::unfilled(labels(no, nd));
        od.set_matrix(0, 0, time.clone()).unwrap();
        od.set_hierarchical(0, 1, &time, &origins, &destinations, HierarchicalOptions::within(1e-3)).unwrap();
        od.set_coded(1, 0, &near).unwrap();
        assert_eq!((od.form(0, 1).unwrap(), od.form(1, 0).unwrap()), (Form::Hierarchical, Form::Coded));
        assert!(od.stored_bytes() < 2 * no * nd * 8);
        assert!(od.hierarchical_summary(0, 1).unwrap().bytes > 0 && od.hierarchical_summary(0, 0).is_err());
        // the same answers as the matrix in full, within the tolerance; the coded one exactly
        for o in [0, 7, no - 1] {
            let (full, held) = (od.row(0, o, 0), od.row(0, o, 1));
            assert!(full.iter().zip(held.iter()).all(|(a, b)| (a - b).abs() <= 1e-3));
            assert_eq!(od.row(1, o, 0).as_ref(), &near[o * nd..(o + 1) * nd]);
        }
        for d in [0, 5, nd - 1] {
            let (full, held) = (od.column(0, d, 0), od.column(0, d, 1));
            assert!(full.iter().zip(&held).all(|(a, b)| (a - b).abs() <= 1e-3));
            assert_eq!(od.to_destination("time", &format!("d{d}"), "bus").unwrap(), held);
            assert_eq!(od.column(1, d, 0), (0..no).map(|o| near[o * nd + d]).collect::<Vec<f64>>());
        }
        assert!((od.get("time", "o3", "d9", "bus").unwrap() - time[3 * nd + 9]).abs() <= 1e-3);
        let whole = od.matrix(0, 1).unwrap();
        assert!(whole.iter().zip(&time).all(|(a, b)| (a - b).abs() <= 1e-3));
        assert_eq!(od.matrix(1, 0).unwrap(), near);
        // values given later, and a copy made before them
        let copy = od.clone();
        od.set(0, 2, 3, 1, 99.0).unwrap();
        od.set_destination(0, 4, 1, -1.0).unwrap();
        od.set(1, 2, 3, 0, 5.0).unwrap();
        od.set_destination(1, 4, 0, 6.0).unwrap();
        assert_eq!((od.at(0, 2, 3, 1), od.at(0, 9, 4, 1)), (99.0, -1.0));
        assert_eq!((od.at(1, 2, 3, 0), od.at(1, 9, 4, 0)), (5.0, 6.0));
        assert!((copy.at(0, 2, 3, 1) - time[2 * nd + 3]).abs() <= 1e-3 && copy.at(1, 2, 3, 0) == near[2 * nd + 3]);
        assert!(od.by_destination(0, 1).is_err() && od.by_destination(1, 0).is_err());
        // refused: the wrong number of values or points, and too many different values
        let loose = HierarchicalOptions::within(1.0);
        assert!(od.set_hierarchical(0, 1, &time[1..], &origins, &destinations, loose).is_err());
        assert!(od.set_hierarchical(0, 1, &time, &origins[1..], &destinations, loose).is_err());
        assert!(od.set_coded(1, 0, &near[1..]).is_err());
    }

    #[test]
    fn a_dataset_saved_is_the_same_when_loaded() {
        let (no, nd) = (150, 140);
        let place = |i: usize, shift: f64| [(i % 13) as f64 * 3.0 + shift, (i / 13) as f64 * 2.0];
        let origins: Vec<[f64; 2]> = (0..no).map(|i| place(i, 0.0)).collect();
        let destinations: Vec<[f64; 2]> = (0..nd).map(|i| place(i, 0.5)).collect();
        let mut time = Vec::new();
        let mut near = Vec::new();
        for a in &origins {
            for b in &destinations {
                let distance = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
                time.push(3.0 + 1.5 * distance);
                near.push(if distance <= 10.0 { 1.0 } else { 0.0 });
            }
        }
        // every form, one matrix not given, and values changed after the matrices were built
        let mut od = OD::unfilled(labels(no, nd));
        od.set_matrix(0, 0, time.clone()).unwrap();
        od.set_hierarchical(0, 1, &time, &origins, &destinations, HierarchicalOptions::within(1e-3)).unwrap();
        od.set_coded(1, 0, &near).unwrap();
        od.set(0, 2, 3, 1, 99.0).unwrap();
        od.set_destination(0, 4, 1, -1.0).unwrap();
        od.set(1, 2, 3, 0, 5.0).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("travel.pamod");
        od.save(&path, "skims of 2026, within 0.001").unwrap();
        assert_eq!(OD::built_from(&path).unwrap(), "skims of 2026, within 0.001");
        let (loaded, built_from) = OD::load(&path).unwrap();
        assert_eq!(built_from, "skims of 2026, within 0.001");
        assert_eq!(loaded.labels, od.labels);
        assert_eq!(loaded.stored_bytes(), od.stored_bytes());
        for (v, m) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            assert_eq!(loaded.form(v, m).unwrap(), od.form(v, m).unwrap());
            if od.form(v, m).unwrap() != Form::NotHeld {
                assert_eq!(loaded.matrix(v, m).unwrap(), od.matrix(v, m).unwrap());
                assert_eq!(loaded.column(v, 4, m), od.column(v, 4, m));
            }
        }
        assert_eq!((loaded.at(0, 2, 3, 1), loaded.at(0, 9, 4, 1), loaded.at(1, 2, 3, 0)), (99.0, -1.0, 5.0));
        // one held by destination, and saved again: the same bytes
        let mut small = OD::unfilled(labels(2, 3));
        small.set_by_destination(1, 1, vec![1.0, 2.0, 3.0]).unwrap();
        let (first, second) = (folder.path().join("a.pamod"), folder.path().join("b.pamod"));
        small.save(&first, "").unwrap();
        let (again, _) = OD::load(&first).unwrap();
        assert_eq!(again.by_destination(1, 1).unwrap(), &[1.0, 2.0, 3.0]);
        again.save(&second, "").unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), std::fs::read(&second).unwrap());
        // refused: a file cut short, a file that is something else, and no file
        let bytes = std::fs::read(&path).unwrap();
        for cut in [4, 40, bytes.len() / 2, bytes.len() - 1] {
            std::fs::write(&second, &bytes[..cut]).unwrap();
            assert!(OD::load(&second).is_err(), "cut at {cut}");
        }
        std::fs::write(&second, b"not travel data at all").unwrap();
        assert!(matches!(OD::load(&second), Err(PamError::Io(m)) if m.contains("not a file of travel data")));
        assert!(OD::load(folder.path().join("missing.pamod")).is_err());
    }

    #[test]
    fn a_copy_shares_until_it_is_written_to() {
        let mut od = OD::unfilled(labels(2, 2));
        od.set_matrix(0, 0, vec![1.0, 2.0, 3.0, 4.0]).unwrap();
        let mut copy = od.clone();
        copy.set(0, 0, 0, 0, 9.0).unwrap();
        assert_eq!((od.at(0, 0, 0, 0), copy.at(0, 0, 0, 0)), (1.0, 9.0));
    }
}
