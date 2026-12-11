//! Origin-destination data (skims, probabilities, availability) by mode.
//!
//! # How it is held
//!
//! The data is one matrix for each measure and mode. A matrix is held in the
//! form it is given in, which is one of two, or it is not held:
//!
//! - **in full** ([`OD::set_matrix`]): one value for each origin and
//!   destination. A travel time is like this.
//! - **by destination** ([`OD::set_by_destination`]): one value for each
//!   destination, which is the value from every origin. A total by
//!   destination or a price at a destination is like this. It takes one row,
//!   not a row for each origin.
//! - **not held**: a dataset made with [`OD::unfilled`] holds nothing until
//!   it is given, so a model can be given only the measures it uses.
//!   [`OD::require`] says which are missing, and the choice model checks its
//!   formulas against what is held before it starts.
//!
//! The form is the caller's statement of what the measure is. It is never
//! worked out from the values: a matrix given in full is held in full even
//! if it is all zeros today, so the memory a dataset takes depends on what
//! was declared and its size, and not on what the numbers happen to be.
//! [`OD::stored_values`] and [`OD::dense_values`] report it.
//!
//! A copy of a dataset shares its matrices with the original until one of
//! them is written to, so handing a dataset to a model does not double it.
use crate::error::{PamError, Result};
use std::sync::Arc;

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
        self.row(v, o, m)[d]
    }
    /// The values of one measure by one mode from one origin to every destination, by
    /// positions. Nothing is copied.
    ///
    /// # Panics
    ///
    /// As [`OD::at`].
    #[inline]
    pub fn row(&self, v: usize, o: usize, m: usize) -> &[f64] {
        let nd = self.labels.destination_zones.len();
        match &self.planes[v * self.labels.mode.len() + m] {
            Plane::Full(values) => &values[o * nd..(o + 1) * nd],
            Plane::ByDestination(values) => {
                assert!(o < self.labels.origin_zones.len(), "origin out of range");
                values.as_slice()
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
        Ok(self.row(v, o, m).to_vec())
    }
    /// Values from all origins: `od[var, :, destination, mode]`.
    pub fn to_destination(&self, var: &str, destination: &str, mode: &str) -> Result<Vec<f64>> {
        let (v, d, m) = (self.var_index(var)?, self.destination_index(destination)?, self.mode_index(mode)?);
        self.held(v, m)?;
        Ok((0..self.shape()[1]).map(|o| self.at(v, o, d, m)).collect())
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
            Plane::NotHeld => Err(self.not_held(v, m)),
        }
    }
    /// The values by destination of a measure by a mode held by destination; an error if it
    /// is held in full or not held.
    pub fn by_destination(&self, v: usize, m: usize) -> Result<&[f64]> {
        match &self.planes[self.plane_index(v, m)?] {
            Plane::ByDestination(values) => Ok(values.as_slice()),
            Plane::Full(_) => Err(PamError::WrongKind(format!(
                "'{}' by '{}' is held in full, not by destination",
                self.labels.vars[v], self.labels.mode[m]
            ))),
            Plane::NotHeld => Err(self.not_held(v, m)),
        }
    }
    /// Give one measure by one mode in full: a value for each origin and destination, origins
    /// first. It is held in full whatever its values are.
    pub fn set_matrix(&mut self, v: usize, m: usize, values: Vec<f64>) -> Result<()> {
        let index = self.plane_index(v, m)?;
        let expected = self.labels.origin_zones.len() * self.labels.destination_zones.len();
        if values.len() != expected {
            return Err(PamError::InvalidValue(format!(
                "A matrix of the OD dataset has {expected} values (origins by destinations), not {}",
                values.len()
            )));
        }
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
    /// Set a single value of a matrix held in full. A measure held by destination has no
    /// value for one origin alone: use [`OD::set_destination`], or give it in full.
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
            Plane::ByDestination(_) => Err(PamError::WrongKind(format!(
                "'{}' by '{}' is held by destination, so one origin cannot be given a value of its own",
                self.labels.vars[v], self.labels.mode[m]
            ))),
            Plane::NotHeld => Err(self.not_held(v, m)),
        }
    }
    /// Set the value of one destination from every origin, in either form.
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
            Plane::NotHeld => Err(self.not_held(v, m)),
        }
    }
    /// The number of values held: origins by destinations for each matrix held in full, and
    /// destinations for each held by destination.
    pub fn stored_values(&self) -> usize {
        self.planes
            .iter()
            .map(|plane| match plane {
                Plane::Full(values) | Plane::ByDestination(values) => values.len(),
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
    fn a_copy_shares_until_it_is_written_to() {
        let mut od = OD::unfilled(labels(2, 2));
        od.set_matrix(0, 0, vec![1.0, 2.0, 3.0, 4.0]).unwrap();
        let mut copy = od.clone();
        copy.set(0, 0, 0, 0, 9.0).unwrap();
        assert_eq!((od.at(0, 0, 0, 0), copy.at(0, 0, 0, 0)), (1.0, 9.0));
    }
}
