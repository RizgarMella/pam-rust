//! A population as Parquet tables, for analysis in DuckDB, pandas, polars,
//! R or Spark without loading it all.
//!
//! Four files are written to a folder:
//!
//! | File | One row for each | Columns |
//! | --- | --- | --- |
//! | `households.parquet` | household | `hid`, `freq`, `people`, `attributes` |
//! | `people.parquet` | person | `pid`, `hid`, `freq`, `attributes` |
//! | `activities.parquet` | activity | `pid`, `hid`, `freq`, `seq`, `activity`, `zone`, `link`, `x`, `y`, `start_s`, `end_s`, `duration_s` |
//! | `legs.parquet` | leg | `pid`, `hid`, `freq`, `seq`, `mode`, `purpose`, `origin_activity`, `destination_activity`, `origin_zone`, `destination_zone`, `start_s`, `end_s`, `duration_s`, `distance_m` |
//!
//! Times are whole seconds from the start of the modelled day (a time after
//! midnight on the second day is more than 86400). `freq` is the weight.
//! `attributes` holds a household's or person's attributes as JSON text,
//! because they differ from one population to the next; most tools can pull
//! fields out of it (`attributes->>'age'` in DuckDB).
//!
//! Rows are written in groups of 50,000 as the population streams through,
//! so memory does not grow with the population.
use crate::activity::PlanComponent;
use crate::core::Household;
use crate::error::{PamError, Result};
use crate::formats::HouseholdSink;
use crate::value::{Num, Value};
use parquet::basic::{Compression, LogicalType, Repetition, Type as Physical};
use parquet::data_type::{ByteArray, ByteArrayType, DoubleType, Int64Type};
use parquet::file::properties::WriterProperties;
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::types::Type;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Rows held before a group is written.
const ROW_GROUP: usize = 50_000;

fn pq(e: parquet::errors::ParquetError) -> PamError {
    PamError::Io(format!("parquet: {e}"))
}

/// A column of one table, filling up until the next row group is written.
enum Column {
    Text(Vec<Option<String>>),
    Whole(Vec<Option<i64>>),
    Decimal(Vec<Option<f64>>),
}

/// One Parquet file being written.
struct TableWriter {
    path: PathBuf,
    partial: PathBuf,
    writer: Option<SerializedFileWriter<std::fs::File>>,
    columns: Vec<Column>,
    rows: usize,
}

impl TableWriter {
    /// Start a table. `columns` gives each column's name and kind: `s` for
    /// text, `i` for whole numbers, `f` for decimals.
    fn create(folder: &Path, name: &str, columns: &[(&str, char)]) -> Result<TableWriter> {
        let mut fields = Vec::new();
        let mut buffers = Vec::new();
        for (column, kind) in columns {
            let (physical, logical, buffer) = match kind {
                's' => (Physical::BYTE_ARRAY, Some(LogicalType::String), Column::Text(Vec::new())),
                'i' => (Physical::INT64, None, Column::Whole(Vec::new())),
                _ => (Physical::DOUBLE, None, Column::Decimal(Vec::new())),
            };
            fields.push(Arc::new(
                Type::primitive_type_builder(column, physical)
                    .with_repetition(Repetition::OPTIONAL)
                    .with_logical_type(logical)
                    .build()
                    .map_err(pq)?,
            ));
            buffers.push(buffer);
        }
        let schema = Arc::new(Type::group_type_builder("schema").with_fields(fields).build().map_err(pq)?);
        let properties = Arc::new(WriterProperties::builder().set_compression(Compression::SNAPPY).build());
        let path = folder.join(name);
        // written under another name and moved into place when complete
        let partial = folder.join(format!(".{name}.partial-{}", std::process::id()));
        let file = std::fs::File::create(&partial).map_err(|e| PamError::Io(format!("{}: {e}", partial.display())))?;
        let writer = SerializedFileWriter::new(file, schema, properties).map_err(pq)?;
        Ok(TableWriter { path, partial, writer: Some(writer), columns: buffers, rows: 0 })
    }

    fn text(&mut self, column: usize, value: Option<&str>) {
        if let Column::Text(values) = &mut self.columns[column] {
            values.push(value.map(|v| v.to_string()));
        }
    }
    fn whole(&mut self, column: usize, value: Option<i64>) {
        if let Column::Whole(values) = &mut self.columns[column] {
            values.push(value);
        }
    }
    fn decimal(&mut self, column: usize, value: Option<f64>) {
        if let Column::Decimal(values) = &mut self.columns[column] {
            values.push(value.filter(|v| !v.is_nan()));
        }
    }

    /// Call after filling every column for a row.
    fn end_row(&mut self) -> Result<()> {
        self.rows += 1;
        if self.rows >= ROW_GROUP { self.write_group() } else { Ok(()) }
    }

    fn write_group(&mut self) -> Result<()> {
        if self.rows == 0 {
            return Ok(());
        }
        let writer = self.writer.as_mut().ok_or_else(|| PamError::Io("the table is already finished".into()))?;
        let mut group = writer.next_row_group().map_err(pq)?;
        for column in self.columns.iter_mut() {
            let mut out =
                group.next_column().map_err(pq)?.ok_or_else(|| PamError::Io("parquet: column missing".into()))?;
            // parquet takes the values that are present, and a level per row saying whether it has one
            match column {
                Column::Text(values) => {
                    let levels: Vec<i16> = values.iter().map(|v| v.is_some() as i16).collect();
                    let present: Vec<ByteArray> =
                        values.drain(..).flatten().map(|v| ByteArray::from(v.into_bytes())).collect();
                    out.typed::<ByteArrayType>().write_batch(&present, Some(&levels), None).map_err(pq)?;
                }
                Column::Whole(values) => {
                    let levels: Vec<i16> = values.iter().map(|v| v.is_some() as i16).collect();
                    let present: Vec<i64> = values.drain(..).flatten().collect();
                    out.typed::<Int64Type>().write_batch(&present, Some(&levels), None).map_err(pq)?;
                }
                Column::Decimal(values) => {
                    let levels: Vec<i16> = values.iter().map(|v| v.is_some() as i16).collect();
                    let present: Vec<f64> = values.drain(..).flatten().collect();
                    out.typed::<DoubleType>().write_batch(&present, Some(&levels), None).map_err(pq)?;
                }
            }
            out.close().map_err(pq)?;
        }
        group.close().map_err(pq)?;
        self.rows = 0;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.write_group()?;
        if let Some(writer) = self.writer.take() {
            writer.close().map_err(pq)?;
            std::fs::rename(&self.partial, &self.path)?;
        }
        Ok(())
    }
}

/// An unfinished table is removed rather than left looking complete.
impl Drop for TableWriter {
    fn drop(&mut self) {
        if self.writer.take().is_some() {
            let _ = std::fs::remove_file(&self.partial);
        }
    }
}

/// Writes a population to a folder of Parquet tables as it streams through.
pub struct ParquetSink {
    households: TableWriter,
    people: TableWriter,
    activities: TableWriter,
    legs: TableWriter,
}

fn weight(freq: Option<Num>) -> Option<f64> {
    freq.map(|f| f.as_f64())
}

/// Attributes as JSON text, in their own order.
fn attributes_json<'a, K: std::fmt::Display>(attributes: impl Iterator<Item = (K, &'a Value)>) -> String {
    fn json(value: &Value) -> serde_json::Value {
        match value {
            Value::Null => serde_json::Value::Null,
            Value::Bool(b) => serde_json::json!(b),
            Value::Int(i) => serde_json::json!(i),
            Value::Float(f) if f.is_finite() => serde_json::json!(f),
            Value::Float(_) => serde_json::Value::Null,
            Value::Str(s) => serde_json::json!(s),
            Value::Map(m) => {
                serde_json::Value::Object(m.iter().map(|(k, v)| (k.clone(), serde_json::json!(v))).collect())
            }
        }
    }
    serde_json::Value::Object(attributes.map(|(k, v)| (k.to_string(), json(v))).collect()).to_string()
}

impl ParquetSink {
    /// Start writing tables into `folder` (created if need be).
    pub fn create(folder: &str) -> Result<ParquetSink> {
        std::fs::create_dir_all(folder).map_err(|e| PamError::Io(format!("{folder}: {e}")))?;
        let folder = Path::new(folder);
        Ok(ParquetSink {
            households: TableWriter::create(
                folder,
                "households.parquet",
                &[("hid", 's'), ("freq", 'f'), ("people", 'i'), ("attributes", 's')],
            )?,
            people: TableWriter::create(
                folder,
                "people.parquet",
                &[("pid", 's'), ("hid", 's'), ("freq", 'f'), ("attributes", 's')],
            )?,
            activities: TableWriter::create(
                folder,
                "activities.parquet",
                &[
                    ("pid", 's'),
                    ("hid", 's'),
                    ("freq", 'f'),
                    ("seq", 'i'),
                    ("activity", 's'),
                    ("zone", 's'),
                    ("link", 's'),
                    ("x", 'f'),
                    ("y", 'f'),
                    ("start_s", 'i'),
                    ("end_s", 'i'),
                    ("duration_s", 'i'),
                ],
            )?,
            legs: TableWriter::create(
                folder,
                "legs.parquet",
                &[
                    ("pid", 's'),
                    ("hid", 's'),
                    ("freq", 'f'),
                    ("seq", 'i'),
                    ("mode", 's'),
                    ("purpose", 's'),
                    ("origin_activity", 's'),
                    ("destination_activity", 's'),
                    ("origin_zone", 's'),
                    ("destination_zone", 's'),
                    ("start_s", 'i'),
                    ("end_s", 'i'),
                    ("duration_s", 'i'),
                    ("distance_m", 'f'),
                ],
            )?,
        })
    }
}

impl HouseholdSink for ParquetSink {
    fn add(&mut self, household: Household) -> Result<()> {
        let hid = household.hid.as_str();
        let t = &mut self.households;
        t.text(0, Some(hid));
        t.decimal(1, weight(household.freq()));
        t.whole(2, Some(household.people.len() as i64));
        t.text(3, Some(&attributes_json(household.attributes.iter())));
        t.end_row()?;
        for (pid, person) in &household.people {
            let freq = weight(person.freq());
            let t = &mut self.people;
            t.text(0, Some(pid));
            t.text(1, Some(hid));
            t.decimal(2, freq);
            t.text(3, Some(&attributes_json(person.attributes.iter())));
            t.end_row()?;
            let day = &person.plan.day;
            for (position, component) in day.iter().enumerate() {
                // times are held in microseconds from the start of the day
                let seconds = |time: crate::time::Time| Some(time.0.div_euclid(crate::time::MICROS));
                match component {
                    PlanComponent::Activity(activity) => {
                        let t = &mut self.activities;
                        t.text(0, Some(pid));
                        t.text(1, Some(hid));
                        t.decimal(2, weight(activity.freq).or(freq));
                        t.whole(3, activity.seq.map(|s| s as i64));
                        t.text(4, activity.act.as_deref());
                        t.text(5, activity.location.area.as_deref());
                        t.text(6, activity.location.link.as_deref());
                        t.decimal(7, activity.location.loc.map(|p| p.x));
                        t.decimal(8, activity.location.loc.map(|p| p.y));
                        t.whole(9, seconds(activity.start_time));
                        t.whole(10, seconds(activity.end_time));
                        t.whole(11, Some(activity.duration().0.div_euclid(crate::time::MICROS)));
                        t.end_row()?;
                    }
                    PlanComponent::Leg(leg) => {
                        let before = if position > 0 { day.get(position - 1) } else { None };
                        let t = &mut self.legs;
                        t.text(0, Some(pid));
                        t.text(1, Some(hid));
                        t.decimal(2, weight(leg.freq).or(freq));
                        t.whole(3, leg.seq.map(|s| s as i64));
                        t.text(4, leg.mode.as_deref());
                        t.text(5, leg.purp.as_deref());
                        t.text(6, before.map(|c| c.act()));
                        t.text(7, day.get(position + 1).map(|c| c.act()));
                        t.text(8, leg.start_location.area.as_deref());
                        t.text(9, leg.end_location.area.as_deref());
                        t.whole(10, seconds(leg.start_time));
                        t.whole(11, seconds(leg.end_time));
                        t.whole(12, Some(leg.duration().0.div_euclid(crate::time::MICROS)));
                        t.decimal(13, leg.distance());
                        t.end_row()?;
                    }
                }
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.households.finish()?;
        self.people.finish()?;
        self.activities.finish()?;
        self.legs.finish()
    }
}
