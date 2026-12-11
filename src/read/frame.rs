//! A small typed table for travel diary inputs, with pandas-like type
//! inference when read from csv.
use crate::error::{PamError, Result};
use crate::text::float_str;
use crate::value::Value;
use indexmap::IndexMap;
use std::cmp::Ordering;

const NA_VALUES: [&str; 17] = [
    "", "#N/A", "#N/A N/A", "#NA", "-1.#IND", "-1.#QNAN", "-NaN", "-nan", "1.#IND", "1.#QNAN", "<NA>", "N/A", "NA",
    "NULL", "NaN", "None", "n/a",
];

fn is_na(s: &str) -> bool {
    NA_VALUES.contains(&s) || s == "nan" || s == "null"
}

/// A table of named columns of [`Value`]s.
#[derive(Debug, Clone, Default)]
pub struct Frame {
    /// The columns by name. Every column has the same length.
    pub columns: IndexMap<String, Vec<Value>>,
    len: usize,
}

/// Canonical string for a value used as an identifier or mapping key
/// (integral floats and ints compare equal).
pub fn key_str(v: &Value) -> String {
    match v {
        Value::Float(f) if f.fract() == 0.0 && f.is_finite() => format!("{}", *f as i64),
        Value::Float(f) => float_str(*f),
        other => other.to_text(),
    }
}

/// True for values pandas treats as missing.
pub fn is_missing(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Float(f) => f.is_nan(),
        _ => false,
    }
}

/// Ordering used by pandas groupby/sort on a column.
pub fn cmp_values(a: &Value, b: &Value) -> Ordering {
    match (a.as_num(), b.as_num()) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        _ => key_str(a).cmp(&key_str(b)),
    }
}

trait AsNum {
    fn as_num(&self) -> Option<f64>;
}
impl AsNum for Value {
    fn as_num(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            Value::Bool(b) => Some(*b as i64 as f64),
            _ => None,
        }
    }
}

/// Infer a column from raw csv strings, as `pandas.read_csv` does.
fn infer_column(raw: &[String]) -> Vec<Value> {
    let any_na = raw.iter().any(|s| is_na(s));
    let present: Vec<&String> = raw.iter().filter(|s| !is_na(s)).collect();
    if present.is_empty() {
        return raw.iter().map(|_| Value::Float(f64::NAN)).collect();
    }
    let parse_int = |s: &str| -> Option<i64> {
        let t = s.trim();
        if t.is_empty() || t.contains(['.', 'e', 'E']) {
            return None;
        }
        t.parse::<i64>().ok()
    };
    let parse_float = |s: &str| -> Option<f64> {
        let t = s.trim();
        if t.is_empty() || t.chars().any(|c| c.is_alphabetic() && !matches!(c, 'e' | 'E')) {
            return match t {
                "inf" | "Inf" | "+inf" => Some(f64::INFINITY),
                "-inf" | "-Inf" => Some(f64::NEG_INFINITY),
                _ => None,
            };
        }
        t.parse::<f64>().ok()
    };
    if present.iter().all(|s| parse_int(s).is_some()) {
        if !any_na {
            return raw.iter().map(|s| Value::Int(parse_int(s).unwrap())).collect();
        }
        return raw
            .iter()
            .map(|s| if is_na(s) { Value::Float(f64::NAN) } else { Value::Float(parse_int(s).unwrap() as f64) })
            .collect();
    }
    if present.iter().all(|s| parse_float(s).is_some()) {
        return raw
            .iter()
            .map(|s| if is_na(s) { Value::Float(f64::NAN) } else { Value::Float(parse_float(s).unwrap()) })
            .collect();
    }
    let as_bool = |s: &str| match s {
        "True" | "TRUE" | "true" => Some(true),
        "False" | "FALSE" | "false" => Some(false),
        _ => None,
    };
    if !any_na && present.iter().all(|s| as_bool(s).is_some()) {
        return raw.iter().map(|s| Value::Bool(as_bool(s).unwrap())).collect();
    }
    raw.iter().map(|s| if is_na(s) { Value::Float(f64::NAN) } else { Value::Str(s.clone()) }).collect()
}

/// Re-infer the type of a derived column (ints with missing become floats).
fn normalise_column(mut col: Vec<Value>) -> Vec<Value> {
    let any_missing = col.iter().any(is_missing);
    let all_numeric = col.iter().all(|v| is_missing(v) || matches!(v, Value::Int(_) | Value::Float(_)));
    if any_missing && all_numeric && col.iter().any(|v| !is_missing(v)) {
        for v in col.iter_mut() {
            *v = match v {
                Value::Int(i) => Value::Float(*i as f64),
                Value::Float(f) => Value::Float(*f),
                _ => Value::Float(f64::NAN),
            };
        }
    } else if any_missing {
        for v in col.iter_mut() {
            if is_missing(v) {
                *v = Value::Float(f64::NAN);
            }
        }
    }
    col
}

impl Frame {
    /// An empty table.
    pub fn new() -> Frame {
        Frame::default()
    }
    /// A table from named columns, which must all be the same length.
    pub fn from_columns(columns: IndexMap<String, Vec<Value>>) -> Result<Frame> {
        let len = columns.values().next().map(|c| c.len()).unwrap_or(0);
        if columns.values().any(|c| c.len() != len) {
            return Err(PamError::InvalidValue("All columns must be the same length".into()));
        }
        Ok(Frame { columns, len })
    }
    /// Read a csv file with a header row.
    pub fn read_csv(path: &str) -> Result<Frame> {
        let mut rdr = csv::ReaderBuilder::new()
            .flexible(true)
            .from_path(path)
            .map_err(|e| PamError::Io(format!("{path}: {e}")))?;
        let headers: Vec<String> = rdr.headers()?.iter().map(|s| s.to_string()).collect();
        let mut raw: Vec<Vec<String>> = vec![Vec::new(); headers.len()];
        for rec in rdr.records() {
            let rec = rec?;
            for (i, col) in raw.iter_mut().enumerate() {
                col.push(rec.get(i).unwrap_or("").to_string());
            }
        }
        let len = raw.first().map(|c| c.len()).unwrap_or(0);
        let mut columns = IndexMap::new();
        for (h, col) in headers.into_iter().zip(raw) {
            columns.insert(h, infer_column(&col));
        }
        Ok(Frame { columns, len })
    }
    /// The number of rows.
    pub fn len(&self) -> usize {
        self.len
    }
    /// True if there are no rows.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// Whether there is a column of this name.
    pub fn has(&self, col: &str) -> bool {
        self.columns.contains_key(col)
    }
    /// A column by name, or an error naming the missing column.
    pub fn col(&self, col: &str) -> Result<&Vec<Value>> {
        self.columns.get(col).ok_or_else(|| PamError::NotFound(format!("'{col}'")))
    }
    /// One value, or `None` if the column or row does not exist.
    pub fn get(&self, col: &str, row: usize) -> Option<&Value> {
        self.columns.get(col).map(|c| &c[row])
    }
    /// Add a column, or replace the one of the same name.
    pub fn set_col(&mut self, name: &str, values: Vec<Value>) {
        if self.columns.is_empty() {
            self.len = values.len();
        }
        self.columns.insert(name.to_string(), normalise_column(values));
    }
    /// Add a column holding the same value in every row.
    pub fn set_const(&mut self, name: &str, value: Value) {
        self.columns.insert(name.to_string(), vec![value; self.len]);
    }
    /// Remove a column, if present.
    pub fn drop(&mut self, name: &str) {
        self.columns.shift_remove(name);
    }
    /// `dict(zip(frame[key], frame[value]))`: later rows win.
    pub fn mapping(&self, key: &str, value: &str) -> Result<IndexMap<String, Value>> {
        let mut m = IndexMap::new();
        for (k, v) in self.col(key)?.iter().zip(self.col(value)?) {
            m.insert(key_str(k), v.clone());
        }
        Ok(m)
    }
    /// `frame[name] = frame[on].map(mapping)`.
    pub fn map_into(&mut self, name: &str, on: &str, mapping: &IndexMap<String, Value>) -> Result<()> {
        let col: Vec<Value> =
            self.col(on)?.iter().map(|k| mapping.get(&key_str(k)).cloned().unwrap_or(Value::Float(f64::NAN))).collect();
        self.set_col(name, col);
        Ok(())
    }
    /// Keep only the given rows.
    pub fn take(&self, rows: &[usize]) -> Frame {
        let mut columns = IndexMap::new();
        for (k, c) in &self.columns {
            columns.insert(k.clone(), rows.iter().map(|r| c[*r].clone()).collect());
        }
        Frame { columns, len: rows.len() }
    }
    /// Row indices grouped by the given key columns, groups sorted by key
    /// (rows with a missing key are dropped), as `pandas.groupby`.
    pub fn groupby(&self, keys: &[&str]) -> Result<Vec<(Vec<Value>, Vec<usize>)>> {
        let cols: Vec<&Vec<Value>> = keys.iter().map(|k| self.col(k)).collect::<Result<_>>()?;
        let mut groups: IndexMap<Vec<String>, (Vec<Value>, Vec<usize>)> = IndexMap::new();
        for row in 0..self.len {
            let vals: Vec<Value> = cols.iter().map(|c| c[row].clone()).collect();
            if vals.iter().any(is_missing) {
                continue;
            }
            let k: Vec<String> = vals.iter().map(key_str).collect();
            groups.entry(k).or_insert_with(|| (vals, Vec::new())).1.push(row);
        }
        let mut out: Vec<(Vec<Value>, Vec<usize>)> = groups.into_values().collect();
        out.sort_by(|a, b| {
            for (x, y) in a.0.iter().zip(&b.0) {
                let o = cmp_values(x, y);
                if o != Ordering::Equal {
                    return o;
                }
            }
            Ordering::Equal
        });
        Ok(out)
    }
}
