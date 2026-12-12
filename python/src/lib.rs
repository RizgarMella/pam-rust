//! Python bindings: the Rust `pam` as the Python module `pam_rust`.
//!
//! Every function works on files and streams the population through, so
//! memory stays small whatever the size of the population.
//!
//! `Population` and the classes of [`model`] are the other way of working: a
//! population held in memory, built from tables or read from a file, with
//! travel data, a choice model and a facility sampler applied to it before it
//! is written. It is read and changed from Python as tables of columns
//! (`tables`), never as an object for each person, so a program applies
//! rules of its own on arrays and this crate has no method for any of them.
pub mod model;
mod tables;

use pam::core::{Columns as PamColumns, Household, Households, Population as PamPopulation};
use pam::error::PamError;
use pam::formats::{DiaryInput, SinkOptions};
use pam::pipeline::{HouseholdSource, SourceOptions};
use pam::random::Random;
use pam::read::ReadMatsimOptions;
use pam::report::summary::SummaryBuilder;
use pam::runfile::{InputSpec, OutputSpec, PolicySpec, ReportSpec, RunFile, RunOutcome, StepSpec};
use pam::value::{Num, Value};
use pyo3::exceptions::{PyOSError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use serde_json::{Value as Json, json};
use std::path::Path;

/// A `pam` error as the Python exception it is raised as.
pub fn err(e: PamError) -> PyErr {
    match e {
        PamError::Io(m) => PyOSError::new_err(m),
        PamError::Xml(m) => PyValueError::new_err(format!("xml error: {m}")),
        other => PyValueError::new_err(other.to_string()),
    }
}

/// Turn JSON-like data into Python dicts, lists, strings and numbers.
fn to_py(py: Python<'_>, value: &Json) -> PyResult<Py<PyAny>> {
    Ok(match value {
        Json::Null => py.None(),
        Json::Bool(b) => b.into_pyobject(py)?.to_owned().into_any().unbind(),
        Json::Number(n) => match n.as_i64() {
            Some(i) => i.into_pyobject(py)?.into_any().unbind(),
            None => n.as_f64().unwrap_or(f64::NAN).into_pyobject(py)?.into_any().unbind(),
        },
        Json::String(s) => s.into_pyobject(py)?.into_any().unbind(),
        Json::Array(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(to_py(py, item)?)?;
            }
            list.into_any().unbind()
        }
        Json::Object(fields) => {
            let dict = PyDict::new(py);
            for (key, item) in fields {
                dict.set_item(key, to_py(py, item)?)?;
            }
            dict.into_any().unbind()
        }
    })
}

fn value_json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(b) => json!(b),
        Value::Int(i) => json!(i),
        Value::Float(f) if f.is_finite() => json!(f),
        Value::Float(_) => Json::Null,
        Value::Str(s) => json!(s),
        Value::Map(m) => Json::Object(m.iter().map(|(k, v)| (k.clone(), json!(v))).collect()),
    }
}

fn weight(freq: Option<Num>) -> Json {
    freq.map_or(Json::Null, |f| json!(f.as_f64()))
}

/// Seconds from the start of the modelled day.
fn seconds(time: pam::time::Time) -> i64 {
    time.0.div_euclid(pam::time::MICROS)
}

fn household_json(household: &Household) -> Json {
    let people: Vec<Json> = household
        .people
        .iter()
        .map(|(pid, person)| {
            let plan: Vec<Json> = person
                .plan
                .day
                .iter()
                .map(|component| match component {
                    pam::activity::PlanComponent::Activity(a) => json!({
                        "kind": "activity",
                        "type": a.act.as_deref(),
                        "x": a.location.loc.map(|p| p.x),
                        "y": a.location.loc.map(|p| p.y),
                        "link": a.location.link.as_deref(),
                        "zone": a.location.area.as_deref(),
                        "start_s": seconds(a.start_time),
                        "end_s": seconds(a.end_time),
                    }),
                    pam::activity::PlanComponent::Leg(l) => json!({
                        "kind": "leg",
                        "mode": l.mode.as_deref(),
                        "purpose": l.purp.as_deref(),
                        "start_s": seconds(l.start_time),
                        "end_s": seconds(l.end_time),
                        "distance_m": l.distance(),
                    }),
                })
                .collect();
            let attributes: serde_json::Map<String, Json> =
                person.attributes.iter().map(|(k, v)| (k.to_string(), value_json(v))).collect();
            json!({ "pid": pid, "freq": weight(person.freq()), "attributes": attributes, "plan": plan })
        })
        .collect();
    let attributes: serde_json::Map<String, Json> =
        household.attributes.iter().map(|(k, v)| (k.to_string(), value_json(v))).collect();
    json!({ "hid": household.hid, "freq": weight(household.freq()), "attributes": attributes, "people": people })
}

fn outcome_json(outcome: &RunOutcome) -> Json {
    json!({
        "households": outcome.households,
        "people": outcome.people,
        "written": outcome.written.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>(),
        "summary": outcome.summary,
    })
}

/// The options shared by the functions that read a population.
fn input(path: &str, household_key: &str, sample_size: f64, keep_non_selected: bool) -> InputSpec {
    let mut input = InputSpec::new(path);
    input.household_key = household_key.to_string();
    input.sample_size = sample_size;
    input.keep_non_selected = keep_non_selected;
    input
}

/// Carry out a run with the interpreter released, so other Python threads can work meanwhile.
fn execute(py: Python<'_>, run: RunFile, base: &str) -> PyResult<Py<PyAny>> {
    let outcome = py.detach(|| run.execute(Path::new(base))).map_err(err)?;
    to_py(py, &outcome_json(&outcome))
}

fn source(path: &str, household_key: &str, sample_size: f64) -> Result<HouseholdSource, PamError> {
    let opts = ReadMatsimOptions {
        household_key: Some(household_key.to_string()),
        weight: Num::weight_of_sample(sample_size),
        ..Default::default()
    };
    pam::formats::open(path, &opts, &SourceOptions::default(), &DiaryInput::default())
}

/// The summary of a population as text: numbers of households and people,
/// the attributes present, and activities and modes, optionally split by a
/// person attribute (`by`).
#[pyfunction]
#[pyo3(signature = (path, by=None, household_key="hid", sample_size=1.0))]
fn summary(py: Python<'_>, path: &str, by: Option<&str>, household_key: &str, sample_size: f64) -> PyResult<String> {
    py.detach(|| {
        let mut builder = SummaryBuilder::new(by);
        source(path, household_key, sample_size)?.for_each(|household| builder.add_household(&household))?;
        Ok(builder.finish(false))
    })
    .map_err(err)
}

/// Write the interactive report on a population: one HTML page with what
/// people do through the day, when and how they travel, and a sample of
/// plans. `title` heads the page (the file name if not given).
#[pyfunction]
#[pyo3(signature = (path, out, title=None, household_key="hid"))]
fn plots(py: Python<'_>, path: &str, out: &str, title: Option<&str>, household_key: &str) -> PyResult<()> {
    py.detach(|| {
        let mut page = pam::plot::PlotReport::new(title.unwrap_or(path), path);
        source(path, household_key, 1.0)?.for_each(|household| {
            page.add_household(&household);
            Ok(())
        })?;
        std::fs::write(out, page.to_html()).map_err(|e| pam::PamError::Io(format!("{out}: {e}")))
    })
    .map_err(err)
}

/// Rewrite a choice model expression written for the Python package (such
/// as `np.log(zones['jobs'])`) as a formula (`ln(zones.jobs)`).
#[pyfunction]
fn formula(python_expression: &str) -> PyResult<String> {
    pam::planner::formula::from_python(python_expression).map_err(err)
}

/// Check a population before using it. Returns a dict with the counts, the
/// `problems` and `notes` found (each with a count and a first example),
/// `clean` (true if there are no problems) and the report as `text`.
#[pyfunction]
#[pyo3(signature = (path, household_key="hid"))]
fn check(py: Python<'_>, path: &str, household_key: &str) -> PyResult<Py<PyAny>> {
    let report =
        py.detach(|| pam::check::check(&mut source(path, household_key, 1.0)?, &std::env::temp_dir())).map_err(err)?;
    let findings = |found: &indexmap_like::Map| -> Json {
        Json::Object(
            found.iter().map(|(k, f)| (k.clone(), json!({ "count": f.count, "example": f.example }))).collect(),
        )
    };
    let counts =
        |c: &indexmap_like::Counts| -> Json { Json::Object(c.iter().map(|(k, n)| (k.clone(), json!(n))).collect()) };
    to_py(
        py,
        &json!({
            "households": report.households,
            "people": report.people,
            "activities": report.activities,
            "legs": report.legs,
            "problems": findings(&report.problems),
            "notes": findings(&report.notes),
            "extent": report.extent.map(|e| vec![e.0, e.1, e.2, e.3]),
            "activity_types": counts(&report.activity_types),
            "modes": counts(&report.modes),
            "attributes": counts(&report.attributes),
            "clean": report.is_clean(),
            "text": report.to_string(),
        }),
    )
}

/// The types `check` reports with (named here to keep the closures above readable).
mod indexmap_like {
    pub type Map = pam::check::Findings;
    pub type Counts = pam::check::Counts;
}

/// Write the standard trip benchmark tables to `out_dir`, plus one for each
/// list of dimensions in `by` (from mode, purpose, departure_hour,
/// arrival_hour, distance, duration). Returns the files written.
#[pyfunction]
#[pyo3(signature = (path, out_dir, by=None, household_key="hid", sample_size=1.0))]
fn benchmarks(
    py: Python<'_>,
    path: &str,
    out_dir: &str,
    by: Option<Vec<Vec<String>>>,
    household_key: &str,
    sample_size: f64,
) -> PyResult<Py<PyAny>> {
    let mut run = RunFile::new(input(path, household_key, sample_size, false));
    run.report = Some(ReportSpec {
        summary: None,
        summary_by: None,
        benchmarks: Some(out_dir.to_string()),
        by: by.unwrap_or_default(),
        plots: None,
    });
    let outcome = py.detach(|| run.execute(Path::new("."))).map_err(err)?;
    to_py(py, &json!(outcome.written.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>()))
}

fn with_output(mut run: RunFile, out: &str, steps: Vec<StepSpec>, seed: Option<u64>) -> RunFile {
    run.steps = steps;
    run.seed = seed;
    run.output = Some(OutputSpec { path: out.to_string(), comment: String::new() });
    run
}

/// Draw a sample of a population: `size` 0.1 keeps about a tenth of the
/// households and gives each the weight 10. Give a `seed` to be able to
/// repeat it.
#[pyfunction]
#[pyo3(signature = (path, out, size, seed=None, household_key="hid", keep_non_selected=false))]
fn sample(
    py: Python<'_>,
    path: &str,
    out: &str,
    size: f64,
    seed: Option<u64>,
    household_key: &str,
    keep_non_selected: bool,
) -> PyResult<Py<PyAny>> {
    let run = RunFile::new(input(path, household_key, 1.0, keep_non_selected));
    execute(py, with_output(run, out, vec![StepSpec::Sample { size }], seed), ".")
}

/// Cut plans back to the area in `boundary` (a geometry file), optionally
/// grown by `buffer`.
#[pyfunction]
#[pyo3(signature = (path, boundary, out, buffer=0.0, household_key="hid", keep_non_selected=false))]
fn crop(
    py: Python<'_>,
    path: &str,
    boundary: &str,
    out: &str,
    buffer: f64,
    household_key: &str,
    keep_non_selected: bool,
) -> PyResult<Py<PyAny>> {
    let run = RunFile::new(input(path, household_key, 1.0, keep_non_selected));
    execute(py, with_output(run, out, vec![StepSpec::Crop { boundary: boundary.to_string(), buffer }], None), ".")
}

/// Write several MATSim plans files out as one population.
#[pyfunction]
#[pyo3(signature = (paths, out, household_key="hid", keep_non_selected=false))]
fn combine(
    py: Python<'_>,
    paths: Vec<String>,
    out: &str,
    household_key: &str,
    keep_non_selected: bool,
) -> PyResult<Py<PyAny>> {
    let mut spec = input("", household_key, 1.0, keep_non_selected);
    spec.paths = paths;
    execute(py, with_output(RunFile::new(spec), out, Vec::new(), None), ".")
}

/// Remove network link references: from every plan, or only from plans
/// that use one of `links`.
#[pyfunction]
#[pyo3(signature = (path, out, links=None, household_key="hid", keep_non_selected=false))]
fn wipe_links(
    py: Python<'_>,
    path: &str,
    out: &str,
    links: Option<Vec<String>>,
    household_key: &str,
    keep_non_selected: bool,
) -> PyResult<Py<PyAny>> {
    let run = RunFile::new(input(path, household_key, 1.0, keep_non_selected));
    execute(py, with_output(run, out, vec![StepSpec::WipeLinks { links }], None), ".")
}

/// Give each activity the id of its nearest link in `network` (a geometry file).
#[pyfunction]
#[pyo3(signature = (path, out, network, link_id_field="id", household_key="hid", keep_non_selected=false))]
fn snap(
    py: Python<'_>,
    path: &str,
    out: &str,
    network: &str,
    link_id_field: &str,
    household_key: &str,
    keep_non_selected: bool,
) -> PyResult<Py<PyAny>> {
    let run = RunFile::new(input(path, household_key, 1.0, keep_non_selected));
    let step = StepSpec::Snap { network: network.to_string(), link_id_field: link_id_field.to_string() };
    execute(py, with_output(run, out, vec![step], None), ".")
}

/// Apply a policy. `policy` is one of household_quarantined,
/// person_stay_at_home, remove_household_activities,
/// remove_person_activities, remove_individual_activities,
/// move_person_activities_to_home, reduce_shared_household_activities.
/// `where` limits it to people with those attribute values.
#[pyfunction]
#[pyo3(signature = (path, out, policy, probability, activities=None, r#where=None, r#match="all", seed=None, household_key="hid"))]
#[allow(clippy::too_many_arguments)]
fn apply_policy(
    py: Python<'_>,
    path: &str,
    out: &str,
    policy: &str,
    probability: f64,
    activities: Option<Vec<String>>,
    r#where: Option<std::collections::BTreeMap<String, String>>,
    r#match: &str,
    seed: Option<u64>,
    household_key: &str,
) -> PyResult<Py<PyAny>> {
    let text = format!("policy = {policy:?}\nprobability = {probability:?}\nmatch = {:?}\n", r#match);
    let mut spec: PolicySpec = pam::runfile::policy_from_text(&text).map_err(err)?;
    spec.activities = activities.unwrap_or_default();
    spec.filter = r#where.unwrap_or_default().into_iter().map(|(k, v)| (k, pam::runfile::text_value(&v))).collect();
    let run = RunFile::new(input(path, household_key, 1.0, false));
    execute(py, with_output(run, out, vec![StepSpec::Policy(spec)], seed), ".")
}

/// Several operations in one pass over the population, in this order: crop,
/// sample, wipe links, snap. Leave out the ones not wanted.
#[pyfunction]
#[pyo3(signature = (path, out, crop_to=None, buffer=0.0, sample_size=None, wipe_links=false, snap_to=None, link_id_field="id", seed=None, household_key="hid", keep_non_selected=false))]
#[allow(clippy::too_many_arguments)]
fn chain(
    py: Python<'_>,
    path: &str,
    out: &str,
    crop_to: Option<&str>,
    buffer: f64,
    sample_size: Option<f64>,
    wipe_links: bool,
    snap_to: Option<&str>,
    link_id_field: &str,
    seed: Option<u64>,
    household_key: &str,
    keep_non_selected: bool,
) -> PyResult<Py<PyAny>> {
    let mut steps = Vec::new();
    if let Some(boundary) = crop_to {
        steps.push(StepSpec::Crop { boundary: boundary.to_string(), buffer });
    }
    if let Some(size) = sample_size {
        steps.push(StepSpec::Sample { size });
    }
    if wipe_links {
        steps.push(StepSpec::WipeLinks { links: None });
    }
    if let Some(network) = snap_to {
        steps.push(StepSpec::Snap { network: network.to_string(), link_id_field: link_id_field.to_string() });
    }
    let run = RunFile::new(input(path, household_key, 1.0, keep_non_selected));
    execute(py, with_output(run, out, steps, seed), ".")
}

/// Copy a population between formats, chosen by file name: MATSim plans
/// (.xml), saved population (.jsonl), travel diary (.csv in; a folder name
/// out), Parquet tables for analysis (a name ending .parquet, out only).
#[pyfunction]
#[pyo3(signature = (src, dst, persons=None, households=None, household_key="hid", keep_non_selected=false))]
fn convert(
    py: Python<'_>,
    src: &str,
    dst: &str,
    persons: Option<String>,
    households: Option<String>,
    household_key: &str,
    keep_non_selected: bool,
) -> PyResult<Py<PyAny>> {
    let mut spec = input(src, household_key, 1.0, keep_non_selected);
    spec.persons = persons;
    spec.households = households;
    execute(py, with_output(RunFile::new(spec), dst, Vec::new(), None), ".")
}

/// Carry out the run described in a run file (see `pam run --example`).
#[pyfunction]
fn run(py: Python<'_>, run_file: &str) -> PyResult<Py<PyAny>> {
    let run = RunFile::read(run_file).map_err(err)?;
    let base = Path::new(run_file).parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    execute(py, run, &base.to_string_lossy())
}

/// Carry out a run given as the text of a run file. Paths in it are relative to `base_dir`.
#[pyfunction]
#[pyo3(signature = (text, base_dir="."))]
fn run_text(py: Python<'_>, text: &str, base_dir: &str) -> PyResult<Py<PyAny>> {
    execute(py, RunFile::parse(text).map_err(err)?, base_dir)
}

/// Call `callback` with each household in turn, as a dict, without holding
/// the population in memory. Each household has `hid`, `freq`, `attributes`
/// and `people`; each person has `pid`, `freq`, `attributes` and `plan`, a
/// list of activities and legs with times in seconds from the start of the day.
#[pyfunction]
#[pyo3(signature = (path, callback, household_key="hid"))]
fn each_household(py: Python<'_>, path: &str, callback: Py<PyAny>, household_key: &str) -> PyResult<usize> {
    let mut source = source(path, household_key, 1.0).map_err(err)?;
    let mut count = 0usize;
    let mut failure: Option<PyErr> = None;
    let result = source.for_each(|household| {
        count += 1;
        let called = to_py(py, &household_json(&household)).and_then(|h| callback.call1(py, (h,)));
        called.map(|_| ()).map_err(|e| {
            failure = Some(e);
            PamError::InvalidInput("the callback raised an exception".into())
        })
    });
    match (result, failure) {
        (_, Some(raised)) => Err(raised),
        (Err(e), None) => Err(err(e)),
        (Ok(()), None) => Ok(count),
    }
}

/// How the households of a [`Population`] are held.
pub enum Inner {
    /// An object for each household, person, activity and leg.
    Objects(Box<PamPopulation>),
    /// Columns of values (`pam::core::Columns`), in a tenth of the memory or less.
    Columns(Box<PamColumns>),
}

impl Inner {
    /// The households, however they are held.
    pub fn households(&self) -> &dyn Households {
        match self {
            Inner::Objects(population) => population.as_ref(),
            Inner::Columns(columns) => columns.as_ref(),
        }
    }
    /// The households, to change them.
    pub fn households_mut(&mut self) -> &mut dyn Households {
        match self {
            Inner::Objects(population) => population.as_mut(),
            Inner::Columns(columns) => columns.as_mut(),
        }
    }
}

/// A population held in memory: for interactive work, and for a program that
/// applies models to it between building or reading it and writing it. The
/// functions that work on files need far less memory for anything they can do.
///
/// The households are held as objects, or as columns in a tenth of the memory or
/// less (`columns=True` to `from_tables`, or `hold_as`). Everything here works
/// the same on either, and gives the same results.
#[pyclass(name = "Population")]
pub struct Population {
    /// The households.
    pub inner: Inner,
    /// The person attribute the household id is written to in MATSim plans.
    pub household_key: String,
}

#[pymethods]
impl Population {
    /// The number of households.
    fn __len__(&self) -> usize {
        self.inner.households().count()
    }
    fn __repr__(&self) -> String {
        format!("<pam_rust.Population: {} households, {} people>", self.__len__(), self.num_people())
    }
    /// The number of people.
    #[getter]
    fn num_people(&self) -> usize {
        self.sizes().0
    }
    /// How the households are held: `"objects"` or `"columns"`.
    #[getter]
    fn form(&self) -> &'static str {
        match self.inner {
            Inner::Objects(_) => "objects",
            Inner::Columns(_) => "columns",
        }
    }
    /// Hold the households as `"columns"` or as `"objects"` from here on. As columns they
    /// take a tenth of the memory or less, and a household is made into objects only while
    /// it is being worked on; nothing a household holds is lost either way. Columns hold
    /// up to four thousand million people, and four gigabytes of ids: past that this
    /// fails, and the population is left empty.
    fn hold_as(&mut self, py: Python<'_>, form: &str) -> PyResult<()> {
        let columns = match form {
            "columns" => true,
            "objects" => false,
            other => return Err(model::invalid(format!("a population is held as objects or as columns, not {other}"))),
        };
        let nobody = Inner::Objects(Box::new(PamPopulation::new()));
        self.inner = match (std::mem::replace(&mut self.inner, nobody), columns) {
            (Inner::Objects(population), true) => {
                Inner::Columns(Box::new(py.detach(move || PamColumns::from_population(*population)).map_err(err)?))
            }
            (Inner::Columns(held), false) => Inner::Objects(Box::new(py.detach(move || held.to_population()))),
            (inner, _) => inner,
        };
        Ok(())
    }
    /// Numbers of households, people, activities and legs.
    fn stats(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let (people, activities, legs) = self.sizes();
        let mut stats = serde_json::Map::new();
        stats.insert("num_households".to_string(), json!(self.__len__()));
        stats.insert("num_people".to_string(), json!(people));
        stats.insert("num_activities".to_string(), json!(activities));
        stats.insert("num_legs".to_string(), json!(legs));
        to_py(py, &Json::Object(stats))
    }
    /// The summary as text, optionally split by a person attribute.
    #[pyo3(signature = (by=None))]
    fn summary(&self, by: Option<&str>) -> PyResult<String> {
        let mut builder = SummaryBuilder::new(by);
        let mut add = |_: usize, household: &Household| builder.add_household(household);
        self.inner.households().each(&mut add).map_err(err)?;
        Ok(builder.finish(false))
    }
    /// The households as a list of dicts (see `each_household`).
    fn households(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let mut all = Vec::with_capacity(self.__len__());
        let mut add = |_: usize, household: &Household| -> pam::Result<()> {
            all.push(household_json(household));
            Ok(())
        };
        self.inner.households().each(&mut add).map_err(err)?;
        to_py(py, &Json::Array(all))
    }
    /// A sample of this population (see `sample`), held as objects.
    #[pyo3(signature = (size, seed=None))]
    fn sample(&self, size: f64, seed: Option<u64>) -> PyResult<Population> {
        let objects;
        let population = match &self.inner {
            Inner::Objects(population) => population.as_ref(),
            Inner::Columns(columns) => {
                objects = columns.to_population();
                &objects
            }
        };
        let inner = pam::samplers::population::sample(population, size, &mut Random::new(seed), false).map_err(err)?;
        Ok(Population { inner: Inner::Objects(Box::new(inner)), household_key: self.household_key.clone() })
    }
    /// A population from travel diary tables: trips, and optionally people and households,
    /// each a dict of column name to list of values (`{c: df[c].tolist() for c in df}`).
    /// The columns are those of a travel diary: `pid`, `hid`, `seq`, `hzone`, `ozone`,
    /// `dzone`, `purp`, `mode`, `tst`, `tet` and `freq` for trips. With `columns` the
    /// households are held as columns (see `hold_as`), and so are those `add_tables` adds.
    #[staticmethod]
    #[pyo3(signature = (trips, people=None, households=None, household_key="hid", columns=false))]
    fn from_tables(
        py: Python<'_>,
        trips: &Bound<'_, PyDict>,
        people: Option<&Bound<'_, PyDict>>,
        households: Option<&Bound<'_, PyDict>>,
        household_key: &str,
        columns: bool,
    ) -> PyResult<Population> {
        let trips = model::frame(trips)?;
        let people = people.map(model::frame).transpose()?;
        let households = households.map(model::frame).transpose()?;
        let inner = py
            .detach(move || -> pam::Result<Inner> {
                let options = pam::read::DiaryOptions::default();
                let population = pam::read::load_travel_diary(trips, people, households, &options)?;
                if columns {
                    return Ok(Inner::Columns(Box::new(PamColumns::from_population(population)?)));
                }
                Ok(Inner::Objects(Box::new(population)))
            })
            .map_err(err)?;
        Ok(Population { inner, household_key: household_key.to_string() })
    }
    /// Add the households of more travel diary tables, given as for `from_tables`, after
    /// those already here, and return how many came. This is how a large population is
    /// built without holding its tables whole: hand over the rows of some of the
    /// households at a time, each part with every row of its households in all three
    /// tables. A household that is already here is an error.
    ///
    /// The population is the one `from_tables` builds from the whole tables when the
    /// parts come in the order it puts households in (sorted by id) and every table
    /// names the household of each row. A column pam has to work out for a table, such as
    /// a home zone it copies from another table, is typed from the rows of the part.
    #[pyo3(signature = (trips, people=None, households=None))]
    fn add_tables(
        &mut self,
        py: Python<'_>,
        trips: &Bound<'_, PyDict>,
        people: Option<&Bound<'_, PyDict>>,
        households: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<usize> {
        let trips = model::frame(trips)?;
        let people = people.map(model::frame).transpose()?;
        let households = households.map(model::frame).transpose()?;
        let more = py
            .detach(move || {
                pam::read::load_travel_diary(trips, people, households, &pam::read::DiaryOptions::default())
            })
            .map_err(err)?;
        match &mut self.inner {
            Inner::Objects(population) => population.append(more),
            Inner::Columns(columns) => columns.append(more),
        }
        .map_err(err)
    }
    /// The bytes the population holds, by what holds them: `households`, `people`,
    /// `attributes` (a name and a value each), `plans` (activities and legs), `text` (ids
    /// and attribute values that are text) and `total`; and the bytes one `person`,
    /// one `activity_or_leg` and one `attribute` takes as an object. An account made by
    /// adding up sizes, which leaves out what the allocator adds around each piece: for
    /// objects that is a great deal, for columns next to nothing. `form` is how the
    /// households are held, and `kept_as_objects` how many of them are objects: all of
    /// them, or for columns those with something the columns have no place for.
    fn held(&self, py: Python<'_>) -> PyResult<Py<PyDict>> {
        use std::mem::size_of;
        let (held, kept) = match &self.inner {
            Inner::Objects(population) => (population.held(), population.households.len()),
            Inner::Columns(columns) => (columns.held(), columns.kept_as_objects()),
        };
        let out = PyDict::new(py);
        out.set_item("households", held.households)?;
        out.set_item("people", held.people)?;
        out.set_item("attributes", held.attributes)?;
        out.set_item("plans", held.plans)?;
        out.set_item("text", held.text)?;
        out.set_item("total", held.total())?;
        out.set_item("person", size_of::<pam::core::Person>())?;
        out.set_item("activity_or_leg", size_of::<pam::activity::PlanComponent>())?;
        out.set_item("attribute", size_of::<(pam::sym::Sym, pam::value::Value)>())?;
        out.set_item("form", self.form())?;
        out.set_item("kept_as_objects", kept)?;
        Ok(out.unbind())
    }
    /// The number of rows of the three tables: (people, activities, legs).
    fn sizes(&self) -> (usize, usize, usize) {
        match &self.inner {
            Inner::Objects(population) => tables::sizes(population.as_ref()),
            Inner::Columns(columns) => columns.sizes(),
        }
    }
    /// Columns of one of the tables `people`, `activities` and `legs`, for the rows from
    /// `start` up to `stop` (all of them if not given). A row is a position in population
    /// order. Each column comes as `(kind, data, categories)`: `"float64"` or `"int64"` with
    /// bytes for `numpy.frombuffer`, or `"codes"` with bytes of 32 bit positions in the list
    /// `categories` (-1 for missing), which is how every text column comes.
    ///
    /// people: `household`, `hid`, `pid`, `home_zone`, `home_x`, `home_y`, `first_activity`,
    /// `activities`, `first_leg`, `legs` (the first row and the number of rows the person has
    /// in the other two tables), and `attribute:<name>` for any attribute.
    /// activities: `person`, `position`, `type`, `zone`, `x`, `y`, `start`, `end`.
    /// legs: `person`, `position`, `mode`, `purpose`, `from_zone`, `to_zone`, `from_x`,
    /// `from_y`, `to_x`, `to_y`, `start`, `end`. Times are seconds from the start of the day.
    #[pyo3(signature = (table, names, start=0, stop=None))]
    fn columns(
        &self,
        py: Python<'_>,
        table: &str,
        names: Vec<String>,
        start: usize,
        stop: Option<usize>,
    ) -> PyResult<Py<PyDict>> {
        tables::read(py, self.inner.households(), table, names, start, stop)
    }
    /// Write columns of a table: a dict of column name to bytes of 64 bit floats (NaN for
    /// missing), or for text `(bytes of 32 bit codes, list of categories)` with -1 for
    /// missing. `rows` (bytes of 64 bit whole numbers) says which row each value is for;
    /// without it the values are for the rows from `start` on. Returns the number written.
    ///
    /// people: `home_zone`, `home_x`, `home_y`, `attribute:<name>`. activities: `type`,
    /// `zone`, `x`, `y`. legs: `mode`, `purpose`, `from_zone`, `to_zone`, `from_x`, `from_y`,
    /// `to_x`, `to_y`. A point with either coordinate missing is no point.
    #[pyo3(signature = (table, values, rows=None, start=0))]
    fn set_columns(
        &mut self,
        table: &str,
        values: &Bound<'_, PyDict>,
        rows: Option<&[u8]>,
        start: usize,
    ) -> PyResult<usize> {
        tables::write(self.inner.households_mut(), table, values, rows, start)
    }
    /// Draw a point for each activity in its zone. Each household gets one home point, and
    /// activities of the same type in the same zone within a household share a point.
    /// With `location_override` false, an activity that already has a point keeps it.
    #[pyo3(signature = (sampler, location_override=true, joint_trips_prefix="escort_"))]
    fn sample_locations(
        &mut self,
        py: Python<'_>,
        mut sampler: PyRefMut<'_, model::FacilitySampler>,
        location_override: bool,
        joint_trips_prefix: &str,
    ) -> PyResult<()> {
        let inner = self.inner.households_mut();
        let sampler = &mut sampler.inner;
        py.detach(|| pam::core::sample_locations(inner, sampler, None, joint_trips_prefix, location_override, false))
            .map_err(err)
    }
    /// Write the tables of a travel diary to a folder: `households.csv`, `people.csv`,
    /// `legs.csv` and `activities.csv`, and with `geojson` the same with geometry. `crs` is
    /// the coordinate system of the points and `to_crs` the one to write them in. The files
    /// are written a household at a time, so this takes little memory at any size.
    #[pyo3(signature = (folder, crs=None, to_crs=None, geojson=true))]
    fn write_tables(
        &self,
        py: Python<'_>,
        folder: &str,
        crs: Option<&str>,
        to_crs: Option<&str>,
        geojson: bool,
    ) -> PyResult<()> {
        let inner = self.inner.households();
        py.detach(|| pam::write::to_csv(inner, folder, crs, to_crs, geojson)).map_err(err)
    }
    /// Write the population. The file name chooses the format (see `convert`).
    #[pyo3(signature = (path, keep_non_selected=false))]
    fn write(&self, path: &str, keep_non_selected: bool) -> PyResult<()> {
        let options = SinkOptions { household_key: Some(self.household_key.clone()), comment: None, keep_non_selected };
        let mut sink = pam::formats::create(path, &options).map_err(err)?;
        let mut add = |_: usize, household: &Household| sink.add(household.clone());
        self.inner.households().each(&mut add).map_err(err)?;
        sink.finish().map_err(err)
    }
}

/// Read a population into memory. Use for small populations and
/// interactive work; the other functions do not need this.
#[pyfunction]
#[pyo3(signature = (path, household_key="hid", keep_non_selected=false, sample_size=1.0))]
fn read(
    py: Python<'_>,
    path: &str,
    household_key: &str,
    keep_non_selected: bool,
    sample_size: f64,
) -> PyResult<Population> {
    let inner = py
        .detach(|| {
            let mut population = PamPopulation::new();
            let opts = ReadMatsimOptions {
                household_key: Some(household_key.to_string()),
                weight: Num::weight_of_sample(sample_size),
                keep_non_selected,
                ..Default::default()
            };
            pam::formats::open(path, &opts, &SourceOptions::default(), &DiaryInput::default())?
                .for_each(|household| {
                    population.add(household);
                    Ok(())
                })
                .map(|_| population)
        })
        .map_err(err)?;
    Ok(Population { inner: Inner::Objects(Box::new(inner)), household_key: household_key.to_string() })
}

/// Set how many threads read and write plans. Call before anything else;
/// once work has started the number is fixed.
#[pyfunction]
fn set_threads(threads: usize) -> PyResult<()> {
    pam::set_threads(threads).map_err(|e| PyRuntimeError::new_err(e.to_string()))
}

#[pymodule]
fn pam_rust(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    register(m)
}

/// Add every class and function of `pam_rust` to a module.
fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Population>()?;
    model::register(m)?;
    for function in [
        wrap_pyfunction!(summary, m)?,
        wrap_pyfunction!(check, m)?,
        wrap_pyfunction!(plots, m)?,
        wrap_pyfunction!(formula, m)?,
        wrap_pyfunction!(benchmarks, m)?,
        wrap_pyfunction!(sample, m)?,
        wrap_pyfunction!(crop, m)?,
        wrap_pyfunction!(combine, m)?,
        wrap_pyfunction!(wipe_links, m)?,
        wrap_pyfunction!(snap, m)?,
        wrap_pyfunction!(apply_policy, m)?,
        wrap_pyfunction!(chain, m)?,
        wrap_pyfunction!(convert, m)?,
        wrap_pyfunction!(run, m)?,
        wrap_pyfunction!(run_text, m)?,
        wrap_pyfunction!(each_household, m)?,
        wrap_pyfunction!(read, m)?,
        wrap_pyfunction!(set_threads, m)?,
    ] {
        m.add_function(function)?;
    }
    Ok(())
}
