//! Run files: a whole run described in one small file.
//!
//! A run file says where the population comes from, what is done to it, and
//! what is written. It is the same thing as a [`crate::pipeline`] built in
//! code, written down so that a run can be repeated, reviewed and kept with
//! its results. The population goes through one household at a time, so the
//! size of the run does not matter.
//!
//! ```toml
//! seed = 1234                     # makes every random step repeatable
//!
//! [input]
//! path = "plans.xml"              # .xml, .jsonl or a diary .csv
//! household_key = "hid"
//!
//! [[step]]
//! kind = "crop"
//! boundary = "study_area.geojson"
//!
//! [[step]]
//! kind = "policy"
//! policy = "remove_person_activities"
//! activities = ["work"]
//! probability = 0.3
//! where = { employment = "office" }
//!
//! [[step]]
//! kind = "sample"
//! size = 0.1
//!
//! [output]
//! path = "scenario.xml.gz"
//!
//! [report]
//! summary = "summary.txt"
//! benchmarks = "benchmarks"
//! plots = "report.html"
//! by = [["purpose", "departure_hour"]]
//! ```
//!
//! Paths are taken relative to the folder the run file is in. Steps run in
//! the order written. See [`StepSpec`] for every kind of step and
//! [`PolicySpec`] for the policies.
use crate::core::Household;
use crate::error::{PamError, Result};
use crate::formats::{DiaryInput, SinkOptions};
use crate::geom::GeoTable;
use crate::operations::snap::NetworkSnapper;
use crate::pipeline::{Crop, PolicyStep, Sample, Snap, SourceOptions, Step, WipeLinks, run};
use crate::policy::{
    HouseholdQuarantined, How, MovePersonActivitiesToHome, PersonAttributeFilter, PersonStayAtHome, Policy,
    ReduceSharedHouseholdActivities, RemoveHouseholdActivities, RemoveIndividualActivities, RemovePersonActivities,
};
use crate::random::Random;
use crate::read::ReadMatsimOptions;
use crate::report::benchmarks::{BenchmarkSet, Dimension};
use crate::report::summary::SummaryBuilder;
use crate::value::{Num, Value};
use geo::Buffer;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// A run, as read from a run file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunFile {
    /// Seed for the random steps. Each random step gets its own stream from
    /// it, so adding or removing a step does not change the draws of the
    /// others. Without a seed every run is different.
    pub seed: Option<u64>,
    /// Where the population comes from.
    pub input: InputSpec,
    /// What is done to it, in order.
    #[serde(default, rename = "step")]
    pub steps: Vec<StepSpec>,
    /// Where the resulting population is written, if anywhere.
    pub output: Option<OutputSpec>,
    /// Reports on the resulting population.
    pub report: Option<ReportSpec>,
}

/// The population to read.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSpec {
    /// The file: MATSim plans (`.xml`), a saved population (`.jsonl`) or a
    /// travel diary trips table (`.csv`). `.gz` may be added to the first two.
    #[serde(default)]
    pub path: String,
    /// Several MATSim plans files to read as one population, in place of
    /// `path`. A household in more than one file is taken from the last.
    #[serde(default)]
    pub paths: Vec<String>,
    /// The person attribute holding the household id in MATSim plans.
    #[serde(default = "default_household_key")]
    pub household_key: String,
    /// MATSim plans version, 11 or 12.
    #[serde(default = "default_version")]
    pub version: u8,
    /// The share of the full population the input is (0.1 for a 10% sample).
    /// Sets the weight of each person in MATSim plans to one over this.
    #[serde(default = "one")]
    pub sample_size: f64,
    /// Read unselected plans too, and write them.
    #[serde(default)]
    pub keep_non_selected: bool,
    /// Turn public transport trips of several legs into one leg each.
    #[serde(default)]
    pub simplify_pt_trips: bool,
    /// Person attributes table, for a travel diary.
    pub persons: Option<String>,
    /// Household attributes table, for a travel diary.
    pub households: Option<String>,
    /// Hold the population in memory even where it could be streamed.
    #[serde(default)]
    pub in_memory: bool,
    /// Where temporary files go if the input has to be regrouped.
    pub temp_dir: Option<String>,
}

impl InputSpec {
    /// An input with the usual settings: household ids in `hid`, MATSim
    /// version 12, every person counting for one.
    pub fn new(path: &str) -> InputSpec {
        InputSpec {
            path: path.to_string(),
            paths: Vec::new(),
            household_key: default_household_key(),
            version: default_version(),
            sample_size: 1.0,
            keep_non_selected: false,
            simplify_pt_trips: false,
            persons: None,
            households: None,
            in_memory: false,
            temp_dir: None,
        }
    }
}

impl RunFile {
    /// A run that reads `input` and, so far, does nothing with it: add
    /// steps, an output and reports to its fields.
    pub fn new(input: InputSpec) -> RunFile {
        RunFile { seed: None, input, steps: Vec::new(), output: None, report: None }
    }
}

fn default_household_key() -> String {
    "hid".into()
}
fn default_version() -> u8 {
    12
}
fn one() -> f64 {
    1.0
}
fn default_link_id_field() -> String {
    "id".into()
}

/// One thing done to the population.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StepSpec {
    /// Cut plans back to an area: activities outside it become "external"
    /// and people who never enter it are dropped.
    Crop {
        /// A geometry file holding the area.
        boundary: String,
        /// Grow the area by this distance first.
        #[serde(default)]
        buffer: f64,
    },
    /// Change plans as a policy would: see [`PolicySpec`].
    Policy(PolicySpec),
    /// Draw a smaller or larger population.
    Sample {
        /// The size to sample to, as a share (0.1 for 10%).
        size: f64,
    },
    /// Remove network link references.
    WipeLinks {
        /// Wipe only plans that use one of these links. All plans if left out.
        links: Option<Vec<String>>,
    },
    /// Give each activity the id of its nearest network link.
    Snap {
        /// A geometry file of the network's links.
        network: String,
        /// The property holding each link's id.
        #[serde(default = "default_link_id_field")]
        link_id_field: String,
    },
}

/// A policy: who it may apply to, how likely it is to, and what it does.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicySpec {
    /// What the policy does:
    ///
    /// - `household_quarantined`: everyone in a chosen household stays at home
    /// - `person_stay_at_home`: a chosen person stays at home
    /// - `remove_household_activities`: a chosen household loses the listed activities
    /// - `remove_person_activities`: a chosen person loses the listed activities
    /// - `remove_individual_activities`: each listed activity is removed or kept on its own draw
    /// - `move_person_activities_to_home`: a chosen person does the listed activities at home
    /// - `reduce_shared_household_activities`: where several members of a
    ///   chosen household do a listed activity together, only one still does
    pub policy: String,
    /// The chance that the policy applies to each household, person or
    /// activity it could apply to, from 0 to 1.
    pub probability: f64,
    /// The activity types the policy acts on (not used by the first two).
    #[serde(default)]
    pub activities: Vec<String>,
    /// Limit the policy to people whose attributes have these values, for
    /// example `{ employment = "office" }`.
    #[serde(default, rename = "where")]
    pub filter: std::collections::BTreeMap<String, toml::Value>,
    /// Whether a person must match `all` of the `where` values or `any` one.
    #[serde(default = "default_match", rename = "match")]
    pub how: String,
}

fn default_match() -> String {
    "all".into()
}

/// Where the population is written.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputSpec {
    /// The file. Its name chooses the format, as for the input; a name with
    /// no extension is a folder of csv tables.
    pub path: String,
    /// A comment for the top of a MATSim plans file.
    #[serde(default)]
    pub comment: String,
}

/// Reports on the population as it leaves the last step.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportSpec {
    /// Write the summary (numbers of households and people, activities and
    /// modes) to this text file.
    pub summary: Option<String>,
    /// Split the summary by this person attribute.
    pub summary_by: Option<String>,
    /// Write the standard trip benchmark tables to this folder.
    pub benchmarks: Option<String>,
    /// Extra benchmarks: each is a list of dimensions to count trips by.
    #[serde(default)]
    pub by: Vec<Vec<String>>,
    /// Write the interactive report page (see [`crate::plot::report`]) to
    /// this HTML file.
    #[serde(default)]
    pub plots: Option<String>,
}

/// What a run did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunOutcome {
    /// Households that left the last step.
    pub households: usize,
    /// People that left the last step.
    pub people: usize,
    /// The files written.
    pub written: Vec<PathBuf>,
    /// The summary text, if the run asked for a summary.
    pub summary: Option<String>,
}

impl RunFile {
    /// Read a run file. Unknown settings are an error, so a misspelt one is
    /// not silently ignored.
    pub fn read(path: impl AsRef<Path>) -> Result<RunFile> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| PamError::Io(format!("{}: {e}", path.display())))?;
        RunFile::parse(&text).map_err(|e| PamError::InvalidInput(format!("{}: {e}", path.display())))
    }

    /// Read a run from text.
    pub fn parse(text: &str) -> Result<RunFile> {
        toml::from_str(text).map_err(|e| PamError::InvalidInput(e.to_string()))
    }

    /// Carry out the run. Paths in the file are taken relative to `base`
    /// (normally the folder the run file is in).
    pub fn execute(&self, base: &Path) -> Result<RunOutcome> {
        let at = |p: &str| base.join(p).to_string_lossy().to_string();
        let mut steps = self.build_steps(base)?;
        let mut step_refs: Vec<&mut dyn Step> = steps.iter_mut().map(|s| &mut **s as &mut dyn Step).collect();

        let input = &self.input;
        if !(input.sample_size.is_finite() && input.sample_size > 0.0) {
            return Err(PamError::InvalidInput(format!(
                "input.sample_size must be positive, not {}",
                input.sample_size
            )));
        }
        let opts = ReadMatsimOptions {
            household_key: Some(input.household_key.clone()),
            weight: Num::weight_of_sample(input.sample_size),
            version: input.version,
            simplify_pt_trips: input.simplify_pt_trips,
            keep_non_selected: input.keep_non_selected,
            ..Default::default()
        };
        let output_path = self.output.as_ref().map(|o| at(&o.path));
        let scratch = match (&input.temp_dir, &output_path) {
            (Some(dir), _) => PathBuf::from(at(dir)),
            (None, Some(out)) => {
                Path::new(out).parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(base).to_path_buf()
            }
            (None, None) => base.to_path_buf(),
        };
        let settings = SourceOptions { in_memory: input.in_memory, scratch_dir: scratch, ..Default::default() };
        let diary = DiaryInput {
            persons: input.persons.as_deref().map(at),
            households: input.households.as_deref().map(at),
            ..Default::default()
        };
        let mut source = match (input.path.is_empty(), input.paths.is_empty()) {
            (false, true) => crate::formats::open(&at(&input.path), &opts, &settings, &diary)?,
            (true, false) => {
                let paths: Vec<String> = input.paths.iter().map(|p| at(p)).collect();
                crate::pipeline::HouseholdSource::open(&paths, &opts, &settings)?
            }
            _ => return Err(PamError::InvalidInput("input needs either `path` or `paths`".into())),
        };

        let mut sink = match (&self.output, &output_path) {
            (Some(output), Some(path)) => {
                if let Some(folder) = Path::new(path).parent().filter(|d| !d.as_os_str().is_empty()) {
                    std::fs::create_dir_all(folder)?;
                }
                let options = SinkOptions {
                    household_key: Some(input.household_key.clone()),
                    comment: Some(output.comment.clone()),
                    keep_non_selected: input.keep_non_selected,
                };
                Some(crate::formats::create(path, &options)?)
            }
            _ => None,
        };
        let report = self.report.as_ref();
        let mut summary = report.filter(|r| r.summary.is_some()).map(|r| SummaryBuilder::new(r.summary_by.as_deref()));
        let mut benchmarks = match report.filter(|r| r.benchmarks.is_some()) {
            Some(r) => {
                let mut set = BenchmarkSet::new();
                for dimensions in &r.by {
                    let dimensions = dimensions.iter().map(|d| Dimension::parse(d)).collect::<Result<Vec<_>>>()?;
                    set.add_benchmark(&dimensions);
                }
                Some(set)
            }
            None => None,
        };

        let mut plots = report.and_then(|r| r.plots.as_deref()).map(|path| {
            let name = output_path.clone().unwrap_or_else(|| path.to_string());
            (at(path), crate::plot::PlotReport::new("Population report", &name))
        });

        let mut outcome = RunOutcome::default();
        run(&mut source, &mut step_refs, &mut |household: Household| {
            outcome.households += 1;
            outcome.people += household.len();
            if let Some(summary) = &mut summary {
                summary.add_household(&household)?;
            }
            if let Some((_, page)) = &mut plots {
                page.add_household(&household);
            }
            if let Some(set) = &mut benchmarks {
                for (pid, person) in &household.people {
                    set.add_person(&household.hid, pid, person)?;
                }
            }
            match &mut sink {
                Some(sink) => sink.add(household),
                None => Ok(()),
            }
        })?;

        if let (Some(sink), Some(path)) = (&mut sink, &output_path) {
            sink.finish()?;
            outcome.written.push(PathBuf::from(path));
        }
        if let Some((path, page)) = plots {
            std::fs::write(&path, page.to_html()).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
            outcome.written.push(PathBuf::from(path));
        }
        if let (Some(summary), Some(path)) = (summary, report.and_then(|r| r.summary.as_deref())) {
            let path = at(path);
            let text = summary.finish(false);
            std::fs::write(&path, format!("{text}\n")).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
            outcome.summary = Some(text);
            outcome.written.push(PathBuf::from(path));
        }
        if let (Some(set), Some(folder)) = (benchmarks, report.and_then(|r| r.benchmarks.as_deref())) {
            let folder = at(folder);
            std::fs::create_dir_all(&folder)?;
            for (name, table) in set.finish() {
                let path = Path::new(&folder).join(&name);
                if name.ends_with(".csv") {
                    table.to_csv(&path, None)?;
                } else {
                    std::fs::write(&path, table.to_json_records())?;
                }
                outcome.written.push(path);
            }
        }
        Ok(outcome)
    }

    /// The steps of the run, ready to use. Building them reads the files
    /// they need (boundaries, networks) and checks their settings, so a
    /// mistake is found before the population is touched.
    pub fn build_steps(&self, base: &Path) -> Result<Vec<Box<dyn Step>>> {
        let at = |p: &str| base.join(p).to_string_lossy().to_string();
        let mut steps: Vec<Box<dyn Step>> = Vec::new();
        for (i, spec) in self.steps.iter().enumerate() {
            // a stream of its own for each step, fixed by the seed and the step's position
            let rng = || match self.seed {
                Some(seed) => Random::seeded(seed.wrapping_add(0x9E37_79B9_7F4A_7C15u64.wrapping_mul(i as u64 + 1))),
                None => Random::unseeded(),
            };
            let named = |e: PamError| PamError::InvalidInput(format!("step {} ({}): {e}", i + 1, spec.kind()));
            steps.push(match spec {
                StepSpec::Crop { boundary, buffer } => {
                    let area = GeoTable::read_file(&at(boundary)).map_err(named)?.dissolve();
                    Box::new(Crop::new(if *buffer != 0.0 { area.buffer(*buffer) } else { area }))
                }
                StepSpec::Policy(policy) => Box::new(PolicyStep::new(policy.build().map_err(named)?, rng())),
                StepSpec::Sample { size } => {
                    if !(size.is_finite() && *size > 0.0) {
                        return Err(named(PamError::InvalidInput(format!("size must be positive, not {size}"))));
                    }
                    Box::new(Sample::new(*size, rng()))
                }
                StepSpec::WipeLinks { links: None } => Box::new(WipeLinks::all()),
                StepSpec::WipeLinks { links: Some(links) } => Box::new(WipeLinks::using(links.clone())),
                StepSpec::Snap { network, link_id_field } => {
                    let network = GeoTable::read_file(&at(network)).map_err(named)?;
                    Box::new(Snap::new(NetworkSnapper::new(&network, link_id_field).map_err(named)?))
                }
            });
        }
        Ok(steps)
    }
}

impl StepSpec {
    /// The step's `kind`, as written in a run file.
    pub fn kind(&self) -> &'static str {
        match self {
            StepSpec::Crop { .. } => "crop",
            StepSpec::Policy(_) => "policy",
            StepSpec::Sample { .. } => "sample",
            StepSpec::WipeLinks { .. } => "wipe_links",
            StepSpec::Snap { .. } => "snap",
        }
    }
}

impl PolicySpec {
    /// The policy this describes.
    pub fn build(&self) -> Result<Box<dyn Policy>> {
        if !(0.0..=1.0).contains(&self.probability) {
            return Err(PamError::InvalidInput(format!("probability must be from 0 to 1, not {}", self.probability)));
        }
        let how = match self.how.as_str() {
            "all" => How::All,
            "any" => How::Any,
            other => return Err(PamError::InvalidInput(format!("match must be \"all\" or \"any\", not \"{other}\""))),
        };
        let filter = || {
            if self.filter.is_empty() {
                return None;
            }
            let mut filter = PersonAttributeFilter::new(how);
            for (key, wanted) in &self.filter {
                // compared as text, so 30 matches an age written as 30 or "30"
                let wanted = match wanted {
                    toml::Value::String(s) => s.clone(),
                    toml::Value::Boolean(b) => if *b { "True" } else { "False" }.to_string(),
                    other => other.to_string(),
                };
                filter = filter.with_condition(key, move |value: &Value| value.to_text() == wanted);
            }
            Some(filter)
        };
        let activities: Vec<&str> = self.activities.iter().map(|a| a.as_str()).collect();
        let needs_activities = !matches!(self.policy.as_str(), "household_quarantined" | "person_stay_at_home");
        if needs_activities && activities.is_empty() {
            return Err(PamError::InvalidInput(format!("policy \"{}\" needs a list of activities", self.policy)));
        }
        if !needs_activities && !self.filter.is_empty() {
            return Err(PamError::InvalidInput(format!("policy \"{}\" cannot be limited with `where`", self.policy)));
        }
        let p = self.probability;
        Ok(match self.policy.as_str() {
            "household_quarantined" => Box::new(HouseholdQuarantined::new(p)),
            "person_stay_at_home" => Box::new(PersonStayAtHome::new(p)?),
            "remove_household_activities" => Box::new(RemoveHouseholdActivities(&activities, p, filter())?),
            "remove_person_activities" => Box::new(RemovePersonActivities(&activities, p, filter())?),
            "remove_individual_activities" => Box::new(RemoveIndividualActivities(&activities, p, filter())?),
            "move_person_activities_to_home" => Box::new(MovePersonActivitiesToHome(&activities, p, filter())?),
            "reduce_shared_household_activities" => {
                Box::new(ReduceSharedHouseholdActivities(&activities, p, filter())?)
            }
            other => {
                return Err(PamError::InvalidInput(format!(
                    "unknown policy \"{other}\": choose from household_quarantined, person_stay_at_home, \
                     remove_household_activities, remove_person_activities, remove_individual_activities, \
                     move_person_activities_to_home, reduce_shared_household_activities"
                )));
            }
        })
    }
}

/// A policy from the text of its settings in a run file (the lines under a
/// `[[step]]` with `kind = "policy"`).
pub fn policy_from_text(text: &str) -> Result<PolicySpec> {
    toml::from_str(text).map_err(|e| PamError::InvalidInput(e.to_string()))
}

/// A text value for a policy's `where` settings.
pub fn text_value(text: &str) -> toml::Value {
    toml::Value::String(text.to_string())
}
