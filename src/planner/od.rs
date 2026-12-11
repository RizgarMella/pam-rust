//! Origin-destination data (skims, probabilities, availability) by mode.
use crate::error::{PamError, Result};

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

/// Holds origin-destination matrices for a number of variables and modes,
/// as a 4D array ordered `(variable, origin, destination, mode)`.
#[derive(Debug, Clone)]
pub struct OD {
    /// The values, ordered by measure, origin, destination and mode.
    pub data: Vec<f64>,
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
    /// OD data from values and labels. Fails if the number of values does not match the labels.
    pub fn new(data: Vec<f64>, labels: Labels) -> Result<OD> {
        let expected =
            labels.vars.len() * labels.origin_zones.len() * labels.destination_zones.len() * labels.mode.len();
        if data.len() != expected {
            return Err(PamError::InvalidValue(
                "The number of labels should match the number of elements in each dimension of the OD dataset".into(),
            ));
        }
        Ok(OD { data, labels })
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
    /// A single value by positions.
    #[inline]
    pub fn at(&self, v: usize, o: usize, d: usize, m: usize) -> f64 {
        let s = self.shape();
        self.data[((v * s[1] + o) * s[2] + d) * s[3] + m]
    }
    /// A single value by labels.
    pub fn get(&self, var: &str, origin: &str, destination: &str, mode: &str) -> Result<f64> {
        Ok(self.at(
            self.var_index(var)?,
            self.origin_index(origin)?,
            self.destination_index(destination)?,
            self.mode_index(mode)?,
        ))
    }
    /// Values to all destinations: `od[var, origin, :, mode]`.
    pub fn from_origin(&self, var: &str, origin: &str, mode: &str) -> Result<Vec<f64>> {
        let (v, o, m) = (self.var_index(var)?, self.origin_index(origin)?, self.mode_index(mode)?);
        Ok((0..self.shape()[2]).map(|d| self.at(v, o, d, m)).collect())
    }
    /// Values from all origins: `od[var, :, destination, mode]`.
    pub fn to_destination(&self, var: &str, destination: &str, mode: &str) -> Result<Vec<f64>> {
        let (v, d, m) = (self.var_index(var)?, self.destination_index(destination)?, self.mode_index(mode)?);
        Ok((0..self.shape()[1]).map(|o| self.at(v, o, d, m)).collect())
    }
    /// Values to all destinations by all modes: `od[var, origin]`, row-major
    /// `(destination, mode)`.
    pub fn from_origin_all_modes(&self, var: &str, origin: &str) -> Result<Vec<f64>> {
        let (v, o) = (self.var_index(var)?, self.origin_index(origin)?);
        let s = self.shape();
        let mut out = Vec::with_capacity(s[2] * s[3]);
        for d in 0..s[2] {
            for m in 0..s[3] {
                out.push(self.at(v, o, d, m));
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
        let nm = labels.mode.len();
        let mut data = vec![0.0; labels.vars.len() * no * nd * nm];
        for mat in matrices {
            let v = labels.vars.iter().position(|x| *x == mat.var).unwrap();
            let m = labels.mode.iter().position(|x| *x == mat.mode).unwrap();
            for o in 0..no {
                for d in 0..nd {
                    data[((v * no + o) * nd + d) * nm + m] = mat.matrix[o][d];
                }
            }
        }
        OD::new(data, labels)
    }
}
