//! A population in memory as three tables of columns: people, activities
//! and legs.
//!
//! This is how a program in Python reads and changes a population without
//! it ever becoming Python objects. A rule of the program's own (which
//! school a pupil goes to, which modes count as one) is written there, on
//! arrays, and this crate needs no method for it.
//!
//! A row is a position in population order: households in their order,
//! their people in order, and each person's activities, or legs, in order.
//! The households are held as objects or as columns (`pam::core::Households`):
//! the tables are the same either way.
//! Columns are read for a range of rows, so that a large population can be
//! worked through a part at a time, and written for a range or for chosen
//! rows.
//!
//! A column crosses as one of three kinds, each `(kind, data, categories)`:
//!
//! | Kind | `data` | `categories` |
//! | --- | --- | --- |
//! | `"float64"` | bytes of 64 bit floats; missing is NaN | None |
//! | `"int64"` | bytes of 64 bit whole numbers | None |
//! | `"codes"` | bytes of 32 bit whole numbers, each a position in `categories`; missing is -1 | the texts |
//!
//! Text (a zone, an activity type, a mode) is always codes, so a column of
//! three million zone names is twelve megabytes and a short list.
use crate::err;
use crate::model::{float_bytes, invalid};
use pam::core::{Household, Households};
use pam::error::PamError;
use pam::value::Value;
use pam::{Location, Point};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyTuple};
use std::collections::HashMap;

const PEOPLE: &[&str] =
    &["household", "hid", "pid", "home_zone", "home_x", "home_y", "first_activity", "activities", "first_leg", "legs"];
const ACTIVITIES: &[&str] = &["person", "position", "type", "zone", "x", "y", "start", "end"];
const LEGS: &[&str] = &[
    "person",
    "position",
    "mode",
    "purpose",
    "from_zone",
    "to_zone",
    "from_x",
    "from_y",
    "to_x",
    "to_y",
    "start",
    "end",
];
const ATTRIBUTE: &str = "attribute:";

/// Texts as codes, in the order they are first met.
#[derive(Default)]
struct Coder {
    codes: Vec<i32>,
    position: HashMap<String, i32>,
    categories: Vec<String>,
}

impl Coder {
    fn push(&mut self, text: Option<&str>) {
        let code = match text {
            None => -1,
            Some(text) => match self.position.get(text) {
                Some(code) => *code,
                None => {
                    let code = self.categories.len() as i32;
                    self.position.insert(text.to_string(), code);
                    self.categories.push(text.to_string());
                    code
                }
            },
        };
        self.codes.push(code);
    }
}

/// A column being read.
enum Reading {
    Floats(Vec<f64>),
    Whole(Vec<i64>),
    Codes(Coder),
    /// An attribute: numbers if every value is a number, true, false or missing, else texts.
    Attribute(Vec<Value>),
}

impl Reading {
    fn float(&mut self, v: Option<f64>) {
        if let Reading::Floats(values) = self {
            values.push(v.unwrap_or(f64::NAN));
        }
    }
    fn whole(&mut self, v: usize) {
        if let Reading::Whole(values) = self {
            values.push(v as i64);
        }
    }
    fn text(&mut self, v: Option<&str>) {
        if let Reading::Codes(coder) = self {
            coder.push(v);
        }
    }
    fn finish(self, py: Python<'_>) -> PyResult<Py<PyTuple>> {
        let none = py.None();
        let out = match self {
            Reading::Floats(values) => ("float64", float_bytes(py, &values), none),
            Reading::Whole(values) => ("int64", whole_bytes(py, &values), none),
            Reading::Codes(coder) => {
                ("codes", code_bytes(py, &coder.codes), coder.categories.into_pyobject(py)?.into_any().unbind())
            }
            Reading::Attribute(values) => {
                let numbers =
                    values.iter().all(|v| matches!(v, Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_)));
                if numbers {
                    let floats: Vec<f64> = values
                        .iter()
                        .map(|v| match v {
                            Value::Bool(b) => *b as u8 as f64,
                            Value::Int(i) => *i as f64,
                            Value::Float(f) => *f,
                            _ => f64::NAN,
                        })
                        .collect();
                    ("float64", float_bytes(py, &floats), none)
                } else {
                    let mut coder = Coder::default();
                    for v in &values {
                        match v {
                            Value::Null => coder.push(None),
                            Value::Str(s) => coder.push(Some(s.as_str())),
                            other => coder.push(Some(&other.to_text())),
                        }
                    }
                    ("codes", code_bytes(py, &coder.codes), coder.categories.into_pyobject(py)?.into_any().unbind())
                }
            }
        };
        Ok(out.into_pyobject(py)?.unbind())
    }
}

fn whole_bytes(py: Python<'_>, values: &[i64]) -> Py<PyBytes> {
    let mut out = Vec::with_capacity(values.len() * 8);
    for v in values {
        out.extend_from_slice(&v.to_ne_bytes());
    }
    PyBytes::new(py, &out).unbind()
}

fn code_bytes(py: Python<'_>, values: &[i32]) -> Py<PyBytes> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for v in values {
        out.extend_from_slice(&v.to_ne_bytes());
    }
    PyBytes::new(py, &out).unbind()
}

fn known(table: &str) -> PyResult<&'static [&'static str]> {
    match table {
        "people" => Ok(PEOPLE),
        "activities" => Ok(ACTIVITIES),
        "legs" => Ok(LEGS),
        other => Err(invalid(format!("there is no table '{other}': the tables are people, activities and legs"))),
    }
}

fn reading(table: &str, name: &str) -> PyResult<Reading> {
    let columns = known(table)?;
    if table == "people" && name.starts_with(ATTRIBUTE) {
        return Ok(Reading::Attribute(Vec::new()));
    }
    if !columns.contains(&name) {
        let extra = if table == "people" { ", and attribute:<name> for any attribute" } else { "" };
        return Err(invalid(format!("the {table} table has no column '{name}': it has {}{extra}", columns.join(", "))));
    }
    Ok(match name {
        "household" | "first_activity" | "activities" | "first_leg" | "legs" | "person" | "position" => {
            Reading::Whole(Vec::new())
        }
        "hid" | "pid" | "home_zone" | "type" | "zone" | "mode" | "purpose" | "from_zone" | "to_zone" => {
            Reading::Codes(Coder::default())
        }
        _ => Reading::Floats(Vec::new()),
    })
}

fn area(location: &Location) -> Option<&str> {
    location.area.as_ref().map(|s| s.as_str())
}

/// The number of rows of each table.
pub fn sizes(population: &dyn Households) -> (usize, usize, usize) {
    let (mut people, mut activities, mut legs) = (0, 0, 0);
    for position in 0..population.count() {
        if let Some(shape) = population.shape(position) {
            people += shape.0;
            activities += shape.1;
            legs += shape.2;
        }
    }
    (people, activities, legs)
}

/// Columns of a table for the rows from `start` up to `stop`.
pub fn read(
    py: Python<'_>,
    population: &dyn Households,
    table: &str,
    names: Vec<String>,
    start: usize,
    stop: Option<usize>,
) -> PyResult<Py<PyDict>> {
    let mut columns: Vec<(String, Reading)> = Vec::new();
    for name in names {
        let r = reading(table, &name)?;
        columns.push((name, r));
    }
    let stop = stop.unwrap_or(usize::MAX);
    let wanted = |row: usize| row >= start && row < stop;
    let (mut person_row, mut activity_row, mut leg_row) = (0usize, 0usize, 0usize);
    for household_row in 0..population.count() {
        let Some((n_people, n_activities, n_legs)) = population.shape(household_row) else { break };
        // a household with no row among those wanted is passed over without being looked at
        let (first_row, rows) = match table {
            "people" => (person_row, n_people),
            "activities" => (activity_row, n_activities),
            _ => (leg_row, n_legs),
        };
        if first_row >= stop {
            break;
        }
        if first_row + rows <= start {
            person_row += n_people;
            activity_row += n_activities;
            leg_row += n_legs;
            continue;
        }
        let Some(household) = population.at(household_row) else { break };
        for (pid, person) in &household.people {
            let n_activities = person.activities().count();
            let n_legs = person.legs().count();
            match table {
                "people" => {
                    if wanted(person_row) {
                        let home = person.home();
                        for (name, column) in columns.iter_mut() {
                            match name.as_str() {
                                "household" => column.whole(household_row),
                                "hid" => column.text(Some(household.hid.as_str())),
                                "pid" => column.text(Some(pid.as_str())),
                                "home_zone" => column.text(area(&home)),
                                "home_x" => column.float(home.loc.as_ref().map(|p| p.x)),
                                "home_y" => column.float(home.loc.as_ref().map(|p| p.y)),
                                "first_activity" => column.whole(activity_row),
                                "activities" => column.whole(n_activities),
                                "first_leg" => column.whole(leg_row),
                                "legs" => column.whole(n_legs),
                                attribute => {
                                    if let Reading::Attribute(values) = column {
                                        let key = &attribute[ATTRIBUTE.len()..];
                                        values.push(person.attributes.get(key).cloned().unwrap_or(Value::Null));
                                    }
                                }
                            }
                        }
                    }
                }
                "activities" => {
                    for (position, a) in person.activities().enumerate() {
                        if !wanted(activity_row + position) {
                            continue;
                        }
                        for (name, column) in columns.iter_mut() {
                            match name.as_str() {
                                "person" => column.whole(person_row),
                                "position" => column.whole(position),
                                "type" => column.text(a.act.as_ref().map(|s| s.as_str())),
                                "zone" => column.text(area(&a.location)),
                                "x" => column.float(a.location.loc.as_ref().map(|p| p.x)),
                                "y" => column.float(a.location.loc.as_ref().map(|p| p.y)),
                                "start" => column.float(Some(a.start_time.since_start().total_seconds())),
                                _ => column.float(Some(a.end_time.since_start().total_seconds())),
                            }
                        }
                    }
                }
                _ => {
                    for (position, l) in person.legs().enumerate() {
                        if !wanted(leg_row + position) {
                            continue;
                        }
                        for (name, column) in columns.iter_mut() {
                            match name.as_str() {
                                "person" => column.whole(person_row),
                                "position" => column.whole(position),
                                "mode" => column.text(l.mode.as_ref().map(|s| s.as_str())),
                                "purpose" => column.text(l.purp.as_ref().map(|s| s.as_str())),
                                "from_zone" => column.text(area(&l.start_location)),
                                "to_zone" => column.text(area(&l.end_location)),
                                "from_x" => column.float(l.start_location.loc.as_ref().map(|p| p.x)),
                                "from_y" => column.float(l.start_location.loc.as_ref().map(|p| p.y)),
                                "to_x" => column.float(l.end_location.loc.as_ref().map(|p| p.x)),
                                "to_y" => column.float(l.end_location.loc.as_ref().map(|p| p.y)),
                                "start" => column.float(Some(l.start_time.since_start().total_seconds())),
                                _ => column.float(Some(l.end_time.since_start().total_seconds())),
                            }
                        }
                    }
                }
            }
            person_row += 1;
            activity_row += n_activities;
            leg_row += n_legs;
        }
    }
    let out = PyDict::new(py);
    for (name, column) in columns {
        out.set_item(name, column.finish(py)?)?;
    }
    Ok(out.unbind())
}

/// A column to be written.
enum Writing {
    Floats(Vec<f64>),
    Codes(Vec<i32>, Vec<String>),
}

impl Writing {
    fn len(&self) -> usize {
        match self {
            Writing::Floats(v) => v.len(),
            Writing::Codes(v, _) => v.len(),
        }
    }
    fn float(&self, i: usize, name: &str) -> PyResult<f64> {
        match self {
            Writing::Floats(v) => Ok(v[i]),
            Writing::Codes(..) => Err(invalid(format!("column '{name}' is numbers: give bytes of 64 bit floats"))),
        }
    }
    fn text(&self, i: usize, name: &str) -> PyResult<Option<&str>> {
        match self {
            Writing::Codes(codes, categories) => match codes[i] {
                code if code < 0 => Ok(None),
                code => categories
                    .get(code as usize)
                    .map(|s| Some(s.as_str()))
                    .ok_or_else(|| invalid(format!("column '{name}': code {code} is past the end of its categories"))),
            },
            Writing::Floats(_) => {
                Err(invalid(format!("column '{name}' is text: give (bytes of 32 bit codes, list of categories)")))
            }
        }
    }
}

fn writing(name: &str, value: &Bound<'_, PyAny>) -> PyResult<Writing> {
    if let Ok(data) = value.extract::<&[u8]>() {
        if !data.len().is_multiple_of(8) {
            return Err(invalid(format!("column '{name}': bytes of 64 bit floats come in eights")));
        }
        return Ok(Writing::Floats(data.as_chunks::<8>().0.iter().map(|c| f64::from_ne_bytes(*c)).collect()));
    }
    let (data, categories): (Vec<u8>, Vec<String>) = value.extract().map_err(|_| {
        invalid(format!(
            "column '{name}': give bytes of 64 bit floats, or (bytes of 32 bit codes, list of categories) for text"
        ))
    })?;
    if !data.len().is_multiple_of(4) {
        return Err(invalid(format!("column '{name}': bytes of 32 bit codes come in fours")));
    }
    Ok(Writing::Codes(data.as_chunks::<4>().0.iter().map(|c| i32::from_ne_bytes(*c)).collect(), categories))
}

fn zone(text: Option<&str>) -> Option<pam::Sym> {
    text.map(pam::Sym::from)
}

/// The column of this name among those being written, if it is.
fn other<'a>(columns: &'a [(String, Writing)], name: &str) -> Option<&'a Writing> {
    columns.iter().find(|(n, _)| n == name).map(|(_, c)| c)
}

/// Write the first coordinate of a point, with the second if that is being written too.
fn first(location: &mut Location, columns: &[(String, Writing)], i: usize, x: f64, second: &str) -> PyResult<()> {
    let y = other(columns, second).map(|c| c.float(i, second)).transpose()?;
    coordinate(location, Some(x), y);
    Ok(())
}

/// Write the second coordinate of a point, unless it went in with the first.
fn second(location: &mut Location, columns: &[(String, Writing)], y: f64, first: &str) {
    if other(columns, first).is_none() {
        coordinate(location, None, Some(y));
    }
}

/// Coordinates of a point: one not given is kept, and a point with either missing is no point.
fn coordinate(location: &mut Location, x: Option<f64>, y: Option<f64>) {
    let (old_x, old_y) = location.loc.as_ref().map(|p| (p.x, p.y)).unwrap_or((f64::NAN, f64::NAN));
    let (x, y) = (x.unwrap_or(old_x), y.unwrap_or(old_y));
    location.loc = if x.is_nan() || y.is_nan() { None } else { Some(Point::new(x, y)) };
}

/// Write columns of a table. `rows` are the rows the values are for; without it they are for
/// the rows from `start` on. Returns the number of rows written.
pub fn write(
    population: &mut dyn Households,
    table: &str,
    values: &Bound<'_, PyDict>,
    rows: Option<&[u8]>,
    start: usize,
) -> PyResult<usize> {
    let writable: &[&str] = match table {
        "people" => &["home_zone", "home_x", "home_y"],
        "activities" => &["type", "zone", "x", "y"],
        "legs" => &["mode", "purpose", "from_zone", "to_zone", "from_x", "from_y", "to_x", "to_y"],
        _ => known(table)?,
    };
    let mut columns: Vec<(String, Writing)> = Vec::new();
    for (name, value) in values.iter() {
        let name: String = name.extract()?;
        if !(writable.contains(&name.as_str()) || (table == "people" && name.starts_with(ATTRIBUTE))) {
            let extra = if table == "people" { ", and attribute:<name>" } else { "" };
            return Err(invalid(format!(
                "column '{name}' of the {table} table cannot be written: {}{extra} can",
                writable.join(", ")
            )));
        }
        let column = writing(&name, &value)?;
        columns.push((name, column));
    }
    let Some(n) = columns.first().map(|(_, c)| c.len()) else { return Ok(0) };
    if columns.iter().any(|(_, c)| c.len() != n) {
        return Err(invalid("the columns to write must be the same length"));
    }
    // where in the given values each row of the table is
    let chosen: Option<HashMap<usize, usize>> = match rows {
        None => None,
        Some(data) => {
            if data.len() != n * 8 {
                return Err(invalid(format!("rows: {n} 64 bit whole numbers are needed, one for each value")));
            }
            Some(
                data.as_chunks::<8>().0.iter().enumerate().map(|(i, c)| (i64::from_ne_bytes(*c) as usize, i)).collect(),
            )
        }
    };
    let at = |row: usize| -> Option<usize> {
        match &chosen {
            Some(chosen) => chosen.get(&row).copied(),
            None => (row >= start && row - start < n).then_some(row.wrapping_sub(start)),
        }
    };
    // the rows the values are for lie from `low` up to `high`: a household with no row there is not looked at
    let (low, high) = match &chosen {
        Some(chosen) => {
            let low = chosen.keys().copied().min().unwrap_or(0);
            (low, chosen.keys().copied().max().map_or(0, |row| row.saturating_add(1)))
        }
        None => (start, start.saturating_add(n)),
    };
    let (mut person_row, mut activity_row, mut leg_row) = (0usize, 0usize, 0usize);
    let mut written = 0usize;
    for position in 0..population.count() {
        let Some((n_people, n_activities, n_legs)) = population.shape(position) else { break };
        let (first_row, rows) = match table {
            "people" => (person_row, n_people),
            "activities" => (activity_row, n_activities),
            _ => (leg_row, n_legs),
        };
        if first_row >= high {
            break;
        }
        if first_row + rows > low {
            // what goes wrong in the writing is kept, to be raised as it is
            let mut failed: Option<PyErr> = None;
            let mut change = |household: &mut Household| -> pam::Result<()> {
                match write_household(household, table, &columns, &at, first_row) {
                    Ok(count) => written += count,
                    Err(e) => {
                        failed = Some(e);
                        return Err(PamError::InvalidValue("a column could not be written".into()));
                    }
                }
                Ok(())
            };
            let changed = population.change(position, &mut change);
            if let Some(e) = failed {
                return Err(e);
            }
            changed.map_err(err)?;
        }
        person_row += n_people;
        activity_row += n_activities;
        leg_row += n_legs;
    }
    Ok(written)
}

/// Write the values for the rows of one household, whose first row of the table is `row`,
/// and return how many were written. `to_write` are the columns of values, and `at` gives
/// where among the values a row's are.
fn write_household(
    household: &mut Household,
    table: &str,
    to_write: &[(String, Writing)],
    at: &dyn Fn(usize) -> Option<usize>,
    mut row: usize,
) -> PyResult<usize> {
    let mut written = 0usize;
    for person in household.people.values_mut() {
        match table {
            "people" => {
                if let Some(i) = at(row) {
                    written += 1;
                    for (name, column) in to_write {
                        match name.as_str() {
                            "home_zone" => person.home_location.area = zone(column.text(i, name)?),
                            "home_x" => {
                                first(&mut person.home_location, to_write, i, column.float(i, name)?, "home_y")?
                            }
                            "home_y" => second(&mut person.home_location, to_write, column.float(i, name)?, "home_x"),
                            attribute => {
                                let key = &attribute[ATTRIBUTE.len()..];
                                let value = match column {
                                    Writing::Floats(v) if v[i].is_nan() => Value::Null,
                                    Writing::Floats(v) => Value::Float(v[i]),
                                    Writing::Codes(..) => match column.text(i, name)? {
                                        Some(text) => Value::Str(text.to_string()),
                                        None => Value::Null,
                                    },
                                };
                                person.attributes.insert(key, value);
                            }
                        }
                    }
                }
                row += 1;
            }
            "activities" => {
                for a in person.activities_mut() {
                    if let Some(i) = at(row) {
                        written += 1;
                        for (name, column) in to_write {
                            match name.as_str() {
                                "type" => a.act = zone(column.text(i, name)?),
                                "zone" => a.location.area = zone(column.text(i, name)?),
                                "x" => first(&mut a.location, to_write, i, column.float(i, name)?, "y")?,
                                _ => second(&mut a.location, to_write, column.float(i, name)?, "x"),
                            }
                        }
                    }
                    row += 1;
                }
            }
            _ => {
                for l in person.legs_mut() {
                    if let Some(i) = at(row) {
                        written += 1;
                        for (name, column) in to_write {
                            match name.as_str() {
                                "mode" => l.mode = zone(column.text(i, name)?),
                                "purpose" => l.purp = zone(column.text(i, name)?),
                                "from_zone" => l.start_location.area = zone(column.text(i, name)?),
                                "to_zone" => l.end_location.area = zone(column.text(i, name)?),
                                "from_x" => {
                                    first(&mut l.start_location, to_write, i, column.float(i, name)?, "from_y")?
                                }
                                "from_y" => second(&mut l.start_location, to_write, column.float(i, name)?, "from_x"),
                                "to_x" => first(&mut l.end_location, to_write, i, column.float(i, name)?, "to_y")?,
                                _ => second(&mut l.end_location, to_write, column.float(i, name)?, "to_x"),
                            }
                        }
                    }
                    row += 1;
                }
            }
        }
    }
    Ok(written)
}
