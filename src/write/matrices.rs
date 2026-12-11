//! Origin-destination matrix writer.
use crate::core::Population;
use crate::error::{PamError, Result};
use crate::time::Time;
use indexmap::IndexMap;
use std::collections::BTreeMap;
use std::path::Path;

/// How to segment OD matrices (a single filter can be applied each time).
#[derive(Debug, Clone)]
pub enum OdFilter {
    /// One matrix per mode.
    Mode,
    /// One matrix per trip purpose.
    Purpose,
    /// One matrix per value of the given person attribute.
    PersonAttribute(String),
    /// One matrix per `(start, end)` period, in minutes.
    TimeMinutes(Vec<(i64, i64)>),
}

struct LegRow {
    /// Legs without a zone at either end stay in the list: they still
    /// decide which matrices are written, but count in none of them.
    origin: Option<String>,
    destination: Option<String>,
    purpose: Option<String>,
    mode: Option<String>,
    start_time: Time,
    attribute: Option<String>,
}

/// Sort keys numerically when they are all integers, else as strings.
fn sorted_keys(keys: Vec<String>) -> Vec<String> {
    let mut keys = keys;
    if keys.iter().all(|k| k.parse::<i64>().is_ok()) {
        keys.sort_by_key(|k| k.parse::<i64>().unwrap());
    } else {
        keys.sort();
    }
    keys.dedup();
    keys
}

fn matrix_csv(rows: &[&LegRow]) -> String {
    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for r in rows {
        if let (Some(origin), Some(destination)) = (&r.origin, &r.destination) {
            *counts.entry((origin.clone(), destination.clone())).or_insert(0) += 1;
        }
    }
    let origins = sorted_keys(counts.keys().map(|k| k.0.clone()).collect());
    let destinations = sorted_keys(counts.keys().map(|k| k.1.clone()).collect());
    let mut w = csv::WriterBuilder::new().terminator(csv::Terminator::Any(b'\n')).from_writer(Vec::new());
    let mut header = vec!["Origin".to_string()];
    header.extend(destinations.iter().cloned());
    let _ = w.write_record(&header);
    for o in &origins {
        let mut rec = vec![o.clone()];
        for d in &destinations {
            rec.push(counts.get(&(o.clone(), d.clone())).copied().unwrap_or(0).to_string());
        }
        let _ = w.write_record(&rec);
    }
    String::from_utf8_lossy(&w.into_inner().unwrap_or_default()).to_string()
}

/// Write a population's legs to tabular OD matrices (unweighted leg counts).
///
/// Always writes `total_od.csv`; with a filter, one further matrix per
/// mode, purpose, person attribute value or time period.
pub fn write_od_matrices(population: &Population, path: &str, filter: Option<&OdFilter>) -> Result<()> {
    std::fs::create_dir_all(path)?;
    let attribute_key = match filter {
        Some(OdFilter::PersonAttribute(k)) => Some(k.as_str()),
        _ => None,
    };
    let mut legs: Vec<LegRow> = Vec::new();
    for (_, _, person) in population.people() {
        for leg in person.legs() {
            legs.push(LegRow {
                origin: leg.start_location.area.map(|a| a.to_string()),
                destination: leg.end_location.area.map(|a| a.to_string()),
                purpose: leg.purp.map(|p| p.to_string()),
                mode: leg.mode.map(|m| m.to_string()),
                start_time: leg.start_time,
                attribute: attribute_key.and_then(|k| person.attributes.get(k)).and_then(|v| match v {
                    crate::value::Value::Null => None,
                    crate::value::Value::Float(f) if f.is_nan() => None,
                    other => Some(other.to_text()),
                }),
            });
        }
    }
    let all: Vec<&LegRow> = legs.iter().collect();
    let dir = Path::new(path);
    std::fs::write(dir.join("total_od.csv"), matrix_csv(&all))?;

    let grouped = |key: &dyn Fn(&LegRow) -> Option<String>| -> Result<()> {
        let mut groups: IndexMap<String, Vec<&LegRow>> = IndexMap::new();
        for r in &legs {
            if let Some(k) = key(r) {
                groups.entry(k).or_default().push(r);
            }
        }
        let mut keys: Vec<String> = groups.keys().cloned().collect();
        keys.sort();
        for k in keys {
            std::fs::write(dir.join(format!("{k}_od.csv")), matrix_csv(&groups[&k]))?;
        }
        Ok(())
    };
    match filter {
        None => {}
        Some(OdFilter::Mode) => grouped(&|r| r.mode.clone())?,
        Some(OdFilter::Purpose) => grouped(&|r| r.purpose.clone())?,
        Some(OdFilter::PersonAttribute(_)) => grouped(&|r| r.attribute.clone())?,
        Some(OdFilter::TimeMinutes(periods)) => {
            for (start, end) in periods {
                if end < start {
                    return Err(PamError::InvalidValue(format!("Invalid time period ({start}, {end})")));
                }
                let (s, e) = (Time::from_minutes(*start), Time::from_minutes(*end));
                let rows: Vec<&LegRow> = legs.iter().filter(|r| r.start_time >= s && r.start_time < e).collect();
                std::fs::write(dir.join(format!("time_{start}_to_{end}_od.csv")), matrix_csv(&rows))?;
            }
        }
    }
    Ok(())
}
