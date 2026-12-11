//! A minimal table type for tabular outputs, formatted as pandas would.
use crate::error::Result;
use crate::text::float_str;
use crate::time::Time;
use crate::value::{Num, Value};
use indexmap::IndexMap;
use std::path::Path;

/// One value in an output table.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    /// Missing: written as an empty field.
    Null,
    /// True or false, written `True` or `False`.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// A decimal number, written with the fewest digits that read back exactly.
    Float(f64),
    /// Text.
    Str(String),
    /// A date and time, written as `1900-01-01 08:00:00`.
    DateTime(Time),
}

impl Cell {
    /// A cell from an attribute value.
    pub fn from_value(v: &Value) -> Cell {
        match v {
            Value::Null => Cell::Null,
            Value::Bool(b) => Cell::Bool(*b),
            Value::Int(i) => Cell::Int(*i),
            Value::Float(f) if f.is_nan() => Cell::Null,
            Value::Float(f) => Cell::Float(*f),
            Value::Str(s) => Cell::Str(s.clone()),
            Value::Map(_) => Cell::Str(v.to_text()),
        }
    }
    /// A cell from a weight, missing if there is none.
    pub fn from_num(n: Option<Num>) -> Cell {
        match n {
            None => Cell::Null,
            Some(Num::Int(i)) => Cell::Int(i),
            Some(Num::Float(f)) if f.is_nan() => Cell::Null,
            Some(Num::Float(f)) => Cell::Float(f),
        }
    }
    /// A text cell, missing if there is no text.
    pub fn opt_str(s: Option<&str>) -> Cell {
        match s {
            Some(s) => Cell::Str(s.to_string()),
            None => Cell::Null,
        }
    }
    /// A whole number cell, missing if there is no number.
    pub fn opt_int(i: Option<impl Into<i64>>) -> Cell {
        match i {
            Some(i) => Cell::Int(i.into()),
            None => Cell::Null,
        }
    }
    /// True for a missing value.
    pub fn is_null(&self) -> bool {
        matches!(self, Cell::Null)
    }
}

impl From<&str> for Cell {
    fn from(s: &str) -> Self {
        Cell::Str(s.to_string())
    }
}
impl From<String> for Cell {
    fn from(s: String) -> Self {
        Cell::Str(s)
    }
}
impl From<i64> for Cell {
    fn from(i: i64) -> Self {
        Cell::Int(i)
    }
}
impl From<f64> for Cell {
    fn from(f: f64) -> Self {
        Cell::Float(f)
    }
}
impl From<Time> for Cell {
    fn from(t: Time) -> Self {
        Cell::DateTime(t)
    }
}

/// A record: column name to cell, in insertion order.
pub type Record = IndexMap<String, Cell>;

/// Column oriented table built from records (missing cells are null).
#[derive(Debug, Clone, Default)]
pub struct Table {
    /// Column names, in order.
    pub columns: Vec<String>,
    /// Rows, each with one cell per column.
    pub rows: Vec<Vec<Cell>>,
}

impl Table {
    /// An empty table with the given columns.
    pub fn new(columns: &[&str]) -> Table {
        Table { columns: columns.iter().map(|s| s.to_string()).collect(), rows: Vec::new() }
    }

    /// Build from records; columns are the union of keys in first seen order.
    pub fn from_records(records: &[Record]) -> Table {
        let mut columns: IndexMap<String, usize> = IndexMap::new();
        for r in records {
            for k in r.keys() {
                let n = columns.len();
                columns.entry(k.clone()).or_insert(n);
            }
        }
        let mut rows = Vec::with_capacity(records.len());
        for r in records {
            let mut row = vec![Cell::Null; columns.len()];
            for (k, v) in r {
                row[columns[k]] = v.clone();
            }
            rows.push(row);
        }
        Table { columns: columns.into_keys().collect(), rows }
    }

    /// Add a row.
    pub fn push(&mut self, row: Vec<Cell>) {
        debug_assert_eq!(row.len(), self.columns.len());
        self.rows.push(row);
    }
    /// Number of rows.
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    /// True if there are no rows.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    /// Position of a column by name.
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c == name)
    }
    /// The cells of a column by name.
    pub fn column(&self, name: &str) -> Option<Vec<&Cell>> {
        self.column_index(name).map(|i| self.rows.iter().map(|r| &r[i]).collect())
    }
    /// Remove a column by name.
    pub fn drop_column(&mut self, name: &str) {
        if let Some(i) = self.column_index(name) {
            self.columns.remove(i);
            for r in &mut self.rows {
                r.remove(i);
            }
        }
    }

    /// Format every cell of a column as pandas `to_csv` would.
    fn format_column(&self, col: usize) -> Vec<String> {
        let mut has_null = false;
        let (mut ints, mut floats, mut strs, mut bools, mut dts) = (0, 0, 0, 0, 0);
        for r in &self.rows {
            match &r[col] {
                Cell::Null => has_null = true,
                Cell::Int(_) => ints += 1,
                Cell::Float(_) => floats += 1,
                Cell::Str(_) => strs += 1,
                Cell::Bool(_) => bools += 1,
                Cell::DateTime(_) => dts += 1,
            }
        }
        let numeric_only = strs == 0 && bools == 0 && dts == 0 && (ints + floats) > 0;
        // an integer column with missing values (or any floats) becomes float
        let as_float = numeric_only && (floats > 0 || has_null);
        let dates_only = dts > 0
            && self.rows.iter().all(|r| match &r[col] {
                Cell::DateTime(t) => t.is_midnight(),
                _ => true,
            });
        let any_micros = self.rows.iter().any(|r| matches!(&r[col], Cell::DateTime(t) if t.microsecond() != 0));
        self.rows
            .iter()
            .map(|r| match &r[col] {
                Cell::Null => String::new(),
                Cell::Bool(true) => "True".to_string(),
                Cell::Bool(false) => "False".to_string(),
                Cell::Int(i) => {
                    if as_float {
                        float_str(*i as f64)
                    } else {
                        i.to_string()
                    }
                }
                Cell::Float(f) => float_str(*f),
                Cell::Str(s) => s.clone(),
                Cell::DateTime(t) => {
                    if dates_only && strs == 0 {
                        t.date_str()
                    } else if any_micros {
                        format!(
                            "{} {:02}:{:02}:{:02}.{:06}",
                            t.date_str(),
                            t.hour(),
                            t.minute(),
                            t.second(),
                            t.microsecond()
                        )
                    } else {
                        format!("{} {:02}:{:02}:{:02}", t.date_str(), t.hour(), t.minute(), t.second())
                    }
                }
            })
            .collect()
    }

    /// Render as CSV text.
    ///
    /// * `index = None`: no index column (pandas `index=False`).
    /// * `index = Some("")`: a 0..n range index with an empty header.
    /// * `index = Some(name)`: that column is moved first, as the index.
    pub fn to_csv_string(&self, index: Option<&str>) -> Result<String> {
        let mut order: Vec<usize> = (0..self.columns.len()).collect();
        let mut range_index = false;
        if let Some(name) = index {
            match self.column_index(name) {
                Some(i) if !name.is_empty() => {
                    order.retain(|c| *c != i);
                    order.insert(0, i);
                }
                _ => range_index = true,
            }
        }
        let formatted: Vec<Vec<String>> = order.iter().map(|c| self.format_column(*c)).collect();
        let mut w = csv::WriterBuilder::new().terminator(csv::Terminator::Any(b'\n')).from_writer(Vec::new());
        let mut header: Vec<String> = Vec::new();
        if range_index {
            header.push(String::new());
        }
        header.extend(order.iter().map(|c| self.columns[*c].clone()));
        // a header of one empty name is written by pandas as a quoted empty field
        let lone_empty_header = header.len() == 1 && header[0].is_empty();
        if !lone_empty_header {
            w.write_record(&header)?;
        }
        for i in 0..self.rows.len() {
            let mut rec: Vec<String> = Vec::with_capacity(header.len());
            if range_index {
                rec.push(i.to_string());
            }
            for col in &formatted {
                rec.push(col[i].clone());
            }
            w.write_record(&rec)?;
        }
        let bytes = w.into_inner().map_err(|e| crate::error::PamError::Io(e.to_string()))?;
        let body = String::from_utf8_lossy(&bytes).to_string();
        Ok(if lone_empty_header { format!("\"\"\n{body}") } else { body })
    }

    /// Write as csv; see [`Table::to_csv_string`] for the meaning of `index`.
    pub fn to_csv(&self, path: impl AsRef<Path>, index: Option<&str>) -> Result<()> {
        std::fs::write(path, self.to_csv_string(index)?)?;
        Ok(())
    }

    /// Records orientated JSON (pandas `to_json(orient="records")`).
    pub fn to_json_records(&self) -> String {
        let rows: Vec<serde_json::Value> = self
            .rows
            .iter()
            .map(|r| {
                let mut m = serde_json::Map::new();
                for (c, v) in self.columns.iter().zip(r) {
                    let j = match v {
                        Cell::Null => serde_json::Value::Null,
                        Cell::Bool(b) => serde_json::Value::Bool(*b),
                        Cell::Int(i) => serde_json::json!(i),
                        Cell::Float(f) => serde_json::json!(f),
                        Cell::Str(s) => serde_json::Value::String(s.clone()),
                        Cell::DateTime(t) => serde_json::Value::String(t.datetime_str()),
                    };
                    m.insert(c.clone(), j);
                }
                serde_json::Value::Object(m)
            })
            .collect();
        serde_json::Value::Array(rows).to_string()
    }
}
