//! One way in and one way out for every population format.
//!
//! A population can be kept as MATSim plans xml, as travel diary csv tables,
//! or in this crate's own lossless save format. [`open`] gives a
//! [`HouseholdSource`] for any of them and [`create`] a [`HouseholdSink`],
//! so anything written against households (see [`crate::pipeline`]) works
//! with every format, and any format converts to any other.
//!
//! | Format | Read from | Written to | In memory at once |
//! | --- | --- | --- | --- |
//! | MATSim plans | `.xml`, `.xml.gz` | `.xml`, `.xml.gz` | one household |
//! | Saved population | `.jsonl`, `.jsonl.gz` | `.jsonl`, `.jsonl.gz` | one household |
//! | Travel diary | a trips `.csv` (with optional person and household tables) | a folder of csv tables | the whole population |
//! | Parquet tables | (not read) | a folder named `*.parquet` | 50,000 rows |
//!
//! Diaries are tables in which a household's rows can be anywhere, so they
//! are read and written whole. A diary that places trips only by zone can be
//! saved or written back as tables, but MATSim plans need a point or a link
//! for every activity: give the trips `start_loc` and `end_loc` columns, or
//! sample locations first (see [`crate::samplers`]).
use crate::core::{Household, Population};
use crate::error::{PamError, Result};
use crate::pipeline::{HouseholdSource, SourceOptions};
use crate::read::ReadMatsimOptions;
use crate::read::diary::{DiaryOptions, load_travel_diary_from_paths};
use crate::store::PopulationWriter;
use crate::write::Writer;
use crate::write::diary::to_csv;

/// A way of keeping a population in files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// MATSim population xml.
    Matsim,
    /// This crate's lossless save format (one household per line of JSON).
    Saved,
    /// Travel diary tables in csv.
    Diary,
    /// A folder of Parquet tables for analysis (output only; needs the `parquet` feature).
    Parquet,
}

impl Format {
    /// The format a path is taken to be, from its name: `.xml` is MATSim,
    /// `.jsonl` a saved population, `.csv` (or, for output, a name with no
    /// extension, meaning a folder) a diary. A trailing `.gz` is ignored.
    pub fn of_path(path: &str) -> Result<Format> {
        let name = path.strip_suffix(".gz").unwrap_or(path).to_lowercase();
        let extension = std::path::Path::new(&name).extension().and_then(|e| e.to_str());
        match extension {
            Some("xml") => Ok(Format::Matsim),
            Some("jsonl") | Some("json") => Ok(Format::Saved),
            Some("csv") | None => Ok(Format::Diary),
            Some("parquet") => Ok(Format::Parquet),
            Some(other) => Err(PamError::InvalidInput(format!(
                "Cannot tell the population format of '{path}' from '.{other}': expected .xml, .jsonl or .csv (or, for output, a folder name for csv tables or a name ending .parquet for Parquet tables)."
            ))),
        }
    }
}

/// The extra tables and options of a travel diary input.
#[derive(Debug, Clone, Default)]
pub struct DiaryInput {
    /// Path of the person attributes table, if there is one.
    pub persons: Option<String>,
    /// Path of the household attributes table, if there is one.
    pub households: Option<String>,
    /// How the trips are turned into plans.
    pub options: DiaryOptions,
}

/// Open a population in any format as a source of households.
///
/// `matsim` and `settings` apply to MATSim input, `diary` to diary input.
pub fn open(
    path: &str,
    matsim: &ReadMatsimOptions,
    settings: &SourceOptions,
    diary: &DiaryInput,
) -> Result<HouseholdSource> {
    match Format::of_path(path)? {
        Format::Matsim => HouseholdSource::open(&[path.to_string()], matsim, settings),
        Format::Saved => Ok(HouseholdSource::saved(path)),
        Format::Parquet => Err(PamError::InvalidInput(format!(
            "{path}: Parquet tables are written for analysis and cannot be read back as a population; keep a .jsonl or .xml copy for that."
        ))),
        Format::Diary => {
            // use point locations where the trips table has them
            let mut options = diary.options.clone();
            let header = std::fs::read_to_string(path).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
            let columns: Vec<&str> = header.lines().next().unwrap_or("").split(',').map(|c| c.trim()).collect();
            options.include_loc |= columns.contains(&"start_loc") && columns.contains(&"end_loc");
            let population =
                load_travel_diary_from_paths(path, diary.persons.as_deref(), diary.households.as_deref(), &options)?;
            Ok(HouseholdSource::from_population(population))
        }
    }
}

/// Somewhere households are written, one at a time.
pub trait HouseholdSink {
    /// Write one household.
    fn add(&mut self, household: Household) -> Result<()>;
    /// Complete the output. Until this succeeds the output is not usable.
    fn finish(&mut self) -> Result<()>;
}

/// How a population is written.
#[derive(Debug, Clone, Default)]
pub struct SinkOptions {
    /// The person attribute the household id is written to in MATSim plans.
    pub household_key: Option<String>,
    /// A comment for the top of a MATSim plans file.
    pub comment: Option<String>,
    /// Also write unselected plans to MATSim plans.
    pub keep_non_selected: bool,
}

/// Start writing a population in the format its path implies.
pub fn create(path: &str, options: &SinkOptions) -> Result<Box<dyn HouseholdSink>> {
    Ok(match Format::of_path(path)? {
        Format::Matsim => Box::new(Writer::new(
            path,
            options.household_key.as_deref(),
            options.comment.as_deref(),
            options.keep_non_selected,
            None,
        )?),
        Format::Saved => Box::new(SavedSink {
            writer: Some(PopulationWriter::create(path, None, &[], &[])?),
            path: path.to_string(),
        }),
        Format::Diary => Box::new(DiarySink { dir: path.to_string(), population: Population::new() }),
        #[cfg(feature = "parquet")]
        Format::Parquet => Box::new(crate::parquet_tables::ParquetSink::create(path)?),
        #[cfg(not(feature = "parquet"))]
        Format::Parquet => {
            return Err(PamError::Unsupported(
                "Parquet output needs the crate to be built with the `parquet` feature".into(),
            ));
        }
    })
}

impl HouseholdSink for Writer {
    fn add(&mut self, household: Household) -> Result<()> {
        self.add_owned(household)
    }
    fn finish(&mut self) -> Result<()> {
        self.close()
    }
}

struct SavedSink {
    writer: Option<PopulationWriter>,
    path: String,
}

impl HouseholdSink for SavedSink {
    fn add(&mut self, household: Household) -> Result<()> {
        match &mut self.writer {
            Some(writer) => writer.add_household(&household),
            None => Err(PamError::Io("the saved population is already finished".into())),
        }
    }
    fn finish(&mut self) -> Result<()> {
        self.writer.take().map(PopulationWriter::finish).unwrap_or(Ok(()))
    }
}

/// An output that was not finished is removed rather than left looking complete.
impl Drop for SavedSink {
    fn drop(&mut self) {
        if self.writer.take().is_some() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Diary tables are written whole, so the households are held until the end.
struct DiarySink {
    dir: String,
    population: Population,
}

impl HouseholdSink for DiarySink {
    fn add(&mut self, household: Household) -> Result<()> {
        self.population.add(household);
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        to_csv(&self.population, &self.dir, None, None, false)
    }
}

/// Copy a population from one file format to another.
pub fn convert(source: &mut HouseholdSource, sink: &mut dyn HouseholdSink) -> Result<()> {
    source.for_each(|household| sink.add(household))?;
    sink.finish()
}
