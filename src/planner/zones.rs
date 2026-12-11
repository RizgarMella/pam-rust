//! Zone (destination attraction) data.
use crate::error::{PamError, Result};
use crate::read::frame::{Frame, key_str};
use indexmap::IndexMap;

/// Numeric zone data: one row per zone, one named column per variable.
#[derive(Debug, Clone, Default)]
pub struct Zones {
    /// Zone names, one per row.
    pub index: Vec<String>,
    /// Columns of zone data by name, each with one value per zone.
    pub data: IndexMap<String, Vec<f64>>,
}

impl Zones {
    /// Zone data from zone names and columns. Fails if a column's length does not match the number
    /// of zones.
    pub fn new(index: Vec<String>, data: IndexMap<String, Vec<f64>>) -> Result<Zones> {
        if data.values().any(|c| c.len() != index.len()) {
            return Err(PamError::InvalidValue("Zone data columns must match the zone index length".into()));
        }
        Ok(Zones { index, data })
    }
    /// Read from csv; `index_col` names the zone id column.
    pub fn read_csv(path: &str, index_col: &str) -> Result<Zones> {
        let frame = Frame::read_csv(path)?;
        let index: Vec<String> = frame.col(index_col)?.iter().map(key_str).collect();
        let mut data = IndexMap::new();
        for (name, col) in &frame.columns {
            if name == index_col {
                continue;
            }
            if let Some(values) = col.iter().map(|v| v.as_f64()).collect::<Option<Vec<f64>>>() {
                data.insert(name.clone(), values);
            }
        }
        Zones::new(index, data)
    }
    /// A column by name.
    pub fn get(&self, name: &str) -> Result<&Vec<f64>> {
        self.data.get(name).ok_or_else(|| PamError::NotFound(format!("'{name}'")))
    }
    /// Rows re-ordered to the given zone order.
    pub fn loc(&self, zones: &[String]) -> Result<Zones> {
        let pos: Vec<usize> = zones
            .iter()
            .map(|z| self.index.iter().position(|i| i == z).ok_or_else(|| PamError::NotFound(format!("'{z}'"))))
            .collect::<Result<_>>()?;
        let data = self.data.iter().map(|(k, c)| (k.clone(), pos.iter().map(|p| c[*p]).collect())).collect();
        Ok(Zones { index: zones.to_vec(), data })
    }
}
