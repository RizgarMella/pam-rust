//! Processing a population one household at a time.
//!
//! A [`HouseholdSource`] hands out households from one or more plans files,
//! a chain of [`Step`]s changes, drops or multiplies them, and whatever is
//! left goes to a sink (a writer, a summary, a set of benchmarks):
//!
//! ```text
//! plans file(s) -> HouseholdSource -> Step -> Step -> ... -> sink
//! ```
//!
//! Only one household is in memory at a time, so the size of the population
//! does not matter. The source hides the one case where that is not directly
//! possible: a file in which the people of a household are not next to each
//! other is first regrouped on disk (or, if that is turned off or cannot be
//! done, read into memory whole), and the steps and sinks never know the
//! difference.
//!
//! ```no_run
//! use pam::pipeline::{HouseholdSource, Sample, SourceOptions, Step, WipeLinks, run};
//! use pam::random::Random;
//! use pam::read::ReadMatsimOptions;
//! use pam::write::Writer;
//!
//! # fn main() -> pam::Result<()> {
//! let opts = ReadMatsimOptions::default().household_key("hid");
//! let mut source = HouseholdSource::open(&["plans.xml".to_string()], &opts, &SourceOptions::default())?;
//! let mut sample = Sample::new(0.1, Random::seeded(1));
//! let mut wipe = WipeLinks::all();
//! let mut writer = Writer::new("sample.xml", Some("hid"), None, false, None)?;
//! let steps: &mut [&mut dyn Step] = &mut [&mut sample, &mut wipe];
//! let result = run(&mut source, steps, &mut |mut household| writer.add_hh(&mut household));
//! writer.conclude(result)
//! # }
//! ```
use crate::activity::Plan;
use crate::core::{Household, Stats};
use crate::error::Result;
use crate::operations::cropping::simplify_external_plans;
use crate::operations::snap::NetworkSnapper;
use crate::random::Random;
use crate::read::{ReadMatsimOptions, read_matsim};
use crate::samplers::population::{SampleProgress, sample_household};
use crate::stream::{ScanInfo, regroup_households, scan_in, stream_matsim_households};
use crate::vehicles::VehicleManager;
use geo::MultiPolygon;
use indexmap::IndexMap;
use std::path::PathBuf;

/// How a [`HouseholdSource`] deals with inputs that cannot be streamed as
/// they are.
#[derive(Debug, Clone)]
pub struct SourceOptions {
    /// Read the whole population into memory even where it could be streamed.
    pub in_memory: bool,
    /// Regroup an input whose households are scattered into a temporary
    /// file, in chunks on disk, so that it can be streamed. If false such an
    /// input is read into memory.
    pub regroup: bool,
    /// Memory target for each chunk when regrouping, in bytes.
    pub chunk_bytes: u64,
    /// Where temporary files go when regrouping.
    pub scratch_dir: PathBuf,
}

impl Default for SourceOptions {
    fn default() -> Self {
        SourceOptions {
            in_memory: false,
            regroup: true,
            chunk_bytes: 128 * 1024 * 1024,
            scratch_dir: PathBuf::from("."),
        }
    }
}

/// A source that is not MATSim plans.
enum Other {
    /// A saved population (`.jsonl`), read a household at a time.
    Saved(String),
    /// A population already in memory, handed out once.
    Held(Box<crate::core::Population>),
}

/// Households from a population, one at a time: from one or more MATSim
/// plans files, from a saved population, or from a population in memory.
pub struct HouseholdSource {
    /// The files read: the originals, or regrouped temporary copies.
    paths: Vec<String>,
    /// The files as given, for reading into memory.
    original_paths: Vec<String>,
    /// A population that is not in MATSim plans files, if that is the source.
    other: Option<Other>,
    opts: ReadMatsimOptions,
    streamed: bool,
    /// What a first pass over the inputs found, if one was made.
    pub found: Option<ScanInfo>,
    /// True if an input had its households scattered and was regrouped on disk.
    pub regrouped: bool,
    /// Counts for each input, filled in as it is read.
    pub input_stats: Vec<Stats>,
    /// Holds the regrouped copies; removed with them when dropped.
    _temp: Option<tempfile::TempDir>,
}

impl HouseholdSource {
    /// Check the inputs and get them ready. A first pass over each input
    /// finds whether its households can be streamed; those that cannot are
    /// regrouped or held in memory, as `settings` says.
    pub fn open(paths: &[String], opts: &ReadMatsimOptions, settings: &SourceOptions) -> Result<HouseholdSource> {
        let found = scan_in(paths, opts, &settings.scratch_dir)?;
        let mut source = HouseholdSource {
            paths: paths.to_vec(),
            original_paths: paths.to_vec(),
            other: None,
            opts: opts.clone(),
            streamed: found.streamable && !settings.in_memory,
            found: Some(found),
            regrouped: false,
            input_stats: Vec::new(),
            _temp: None,
        };
        let found = source.found.as_mut().unwrap();
        if found.streamable || settings.in_memory || !settings.regroup || opts.version != 12 {
            return Ok(source);
        }
        std::fs::create_dir_all(&settings.scratch_dir)?;
        let temp = tempfile::Builder::new().prefix(".pam-regrouped-").tempdir_in(&settings.scratch_dir)?;
        let dir = temp.path().to_path_buf();
        for (i, path) in paths.iter().enumerate() {
            if paths.len() > 1 && scan_in(std::slice::from_ref(path), opts, &settings.scratch_dir)?.streamable {
                continue;
            }
            log::info!("Households are scattered through {path}: regrouping on disk before streaming.");
            let out = dir.join(format!("plans-{i}.xml"));
            let done = regroup_households(
                path,
                &out.to_string_lossy(),
                opts,
                settings.chunk_bytes.max(1024 * 1024),
                &dir.to_string_lossy(),
            )?;
            log::debug!(
                "Regrouped {} people in {} households using {} chunks (largest {} MB).",
                done.persons,
                done.households,
                done.chunks,
                done.largest_chunk_bytes / 1048576
            );
            source.paths[i] = out.to_string_lossy().to_string();
        }
        source._temp = Some(temp);
        source.regrouped = true;
        if paths.len() == 1 {
            // regrouped, so streamable; the counts of the first scan still hold
            found.streamable = true;
        } else {
            // the same household id in more than one input still cannot be streamed
            *found = scan_in(&source.paths, opts, &settings.scratch_dir)?;
            if !found.streamable {
                log::warn!("Household ids repeat across the inputs: holding the population in memory.");
            }
        }
        source.streamed = found.streamable;
        Ok(source)
    }

    /// Stream the inputs as they are, without a first pass to check them.
    /// Each unbroken run of people with the same household id is handed out
    /// as a household, so use this only where that is good enough: where
    /// the steps and the sink treat every person separately.
    pub fn unchecked(paths: &[String], opts: &ReadMatsimOptions) -> HouseholdSource {
        HouseholdSource {
            paths: paths.to_vec(),
            original_paths: paths.to_vec(),
            other: None,
            opts: opts.clone(),
            streamed: true,
            found: None,
            regrouped: false,
            input_stats: Vec::new(),
            _temp: None,
        }
    }

    /// The households of a saved population (see [`crate::store`]), read one at a time.
    pub fn saved(path: &str) -> HouseholdSource {
        let mut source = HouseholdSource::unchecked(&[], &ReadMatsimOptions::default());
        source.other = Some(Other::Saved(path.to_string()));
        source
    }

    /// The households of a population already in memory. They are handed
    /// out once: a second pass over the source gives nothing.
    pub fn from_population(population: crate::core::Population) -> HouseholdSource {
        let mut source = HouseholdSource::unchecked(&[], &ReadMatsimOptions::default());
        source.streamed = false;
        source.other = Some(Other::Held(Box::new(population)));
        source
    }

    /// True if households are read from disk one at a time, false if the
    /// population is held in memory.
    pub fn is_streamed(&self) -> bool {
        self.streamed
    }

    /// Hand every household to `f`, in the order a whole read would give.
    pub fn for_each(&mut self, mut f: impl FnMut(Household) -> Result<()>) -> Result<()> {
        self.input_stats.clear();
        match &mut self.other {
            Some(Other::Saved(path)) => {
                return crate::store::stream_saved_households(path, f).map(|_| ());
            }
            Some(Other::Held(population)) => {
                self.input_stats.push(population.stats());
                return std::mem::take(&mut population.households).into_values().try_for_each(f);
            }
            None => {}
        }
        if self.streamed {
            for path in &self.paths {
                let mut stats = Stats { num_households: 0, num_people: 0, num_activities: 0, num_legs: 0 };
                let mut manager = VehicleManager::new();
                stream_matsim_households(path, &self.opts, &IndexMap::new(), &mut manager, |household| {
                    stats.num_households += 1;
                    for person in household.people.values() {
                        stats.num_people += 1;
                        stats.num_activities += person.num_activities();
                        stats.num_legs += person.num_legs();
                    }
                    f(household)
                })?;
                self.input_stats.push(stats);
            }
            return Ok(());
        }
        // held in memory: later inputs replace households of the same id
        let mut combined = crate::core::Population::new();
        for path in &self.original_paths {
            let population = read_matsim(path, &self.opts)?;
            self.input_stats.push(population.stats());
            combined.absorb(population);
        }
        combined.households.into_values().try_for_each(f)
    }
}

/// One stage of a pipeline. It is given each household in turn and passes
/// on, through `out`, whatever should carry on down the pipeline: the same
/// household changed, nothing at all, or several households.
pub trait Step {
    /// Deal with one household.
    fn apply(&mut self, household: Household, out: &mut dyn FnMut(Household) -> Result<()>) -> Result<()>;
}

/// Run every household of `source` through `steps` in order, and give what
/// comes out of the last step to `sink`.
pub fn run(
    source: &mut HouseholdSource,
    steps: &mut [&mut dyn Step],
    sink: &mut dyn FnMut(Household) -> Result<()>,
) -> Result<()> {
    source.for_each(|household| feed(steps, household, sink))
}

fn feed(
    steps: &mut [&mut dyn Step],
    household: Household,
    sink: &mut dyn FnMut(Household) -> Result<()>,
) -> Result<()> {
    match steps.split_first_mut() {
        None => sink(household),
        Some((first, rest)) => first.apply(household, &mut |h| feed(rest, h, sink)),
    }
}

/// Cut plans back to a core area: activities outside the boundary become
/// "external", people who never enter it are dropped, and so are households
/// left with nobody.
pub struct Crop {
    boundary: MultiPolygon<f64>,
}

impl Crop {
    /// Crop to the given area.
    pub fn new(boundary: MultiPolygon<f64>) -> Crop {
        Crop { boundary }
    }
}

impl Step for Crop {
    fn apply(&mut self, mut household: Household, out: &mut dyn FnMut(Household) -> Result<()>) -> Result<()> {
        for person in household.people.values_mut() {
            simplify_external_plans(&mut person.plan, &self.boundary, false, false);
        }
        household.people.retain(|_, p| !(p.plan.len() == 1 && p.plan.day[0].act() == "external"));
        if household.people.is_empty() {
            return Ok(());
        }
        out(household)
    }
}

/// Draw a smaller or larger population: each household is dropped, kept or
/// copied according to its weight and the sample size, and the copies are
/// given the weight of the sample (10 for a 10% sample).
pub struct Sample {
    size: f64,
    rng: Random,
    /// Reports progress as households are sampled, if set.
    pub progress: Option<SampleProgress>,
    /// The number of people passed on so far.
    pub people_out: usize,
}

impl Sample {
    /// Sample to `size` (0.1 for a 10% sample), drawing from `rng`.
    pub fn new(size: f64, rng: Random) -> Sample {
        Sample { size, rng, progress: None, people_out: 0 }
    }
}

impl Step for Sample {
    fn apply(&mut self, household: Household, out: &mut dyn FnMut(Household) -> Result<()>) -> Result<()> {
        let copies = sample_household(&household, self.size, &mut self.rng)?;
        if let Some(progress) = &mut self.progress {
            progress.add(copies.len());
        }
        for copy in copies {
            self.people_out += copy.len();
            out(copy)?;
        }
        Ok(())
    }
}

/// Remove network link references from plans (activity links and leg
/// routes), so that they can be used with a changed or different network.
pub struct WipeLinks {
    /// Wipe only plans that use one of these links; `None` wipes the
    /// activity links of every plan.
    links: Option<Vec<String>>,
}

impl WipeLinks {
    /// Remove every link reference: the link of each activity and the route of each leg.
    pub fn all() -> WipeLinks {
        WipeLinks { links: None }
    }
    /// Remove links and routes from each plan that uses any of `links`
    /// (in an activity or in a route). Other plans are left alone.
    pub fn using(links: Vec<String>) -> WipeLinks {
        WipeLinks { links: Some(links) }
    }
    fn uses_any(plan: &Plan, links: &[String]) -> bool {
        if links.is_empty() {
            return false;
        }
        let listed = |link: &str| links.iter().any(|x| x == link);
        plan.legs().any(|leg| {
            leg.route.uses_any_link(links)
                || leg.route.get("start_link").is_some_and(listed)
                || leg.route.get("end_link").is_some_and(listed)
        }) || plan.activities().any(|a| a.location.link.is_some_and(|l| listed(&l)))
    }
    fn wipe(&self, plan: &mut Plan) {
        match &self.links {
            None => {
                for leg in plan.legs_mut() {
                    leg.route.xml = None;
                    leg.start_location.link = None;
                    leg.end_location.link = None;
                    leg.recorded_distance = None;
                }
                plan.activities_mut().for_each(|a| a.location.link = None);
            }
            Some(links) => {
                if Self::uses_any(plan, links) {
                    plan.legs_mut().for_each(|leg| leg.route.xml = None);
                    plan.activities_mut().for_each(|a| a.location.link = None);
                }
            }
        }
    }
}

impl Step for WipeLinks {
    fn apply(&mut self, mut household: Household, out: &mut dyn FnMut(Household) -> Result<()>) -> Result<()> {
        for person in household.people.values_mut() {
            self.wipe(&mut person.plan);
            for plan in person.plans_non_selected.iter_mut() {
                self.wipe(plan);
            }
        }
        out(household)
    }
}

/// Give each activity the id of its nearest network link.
pub struct Snap {
    snapper: NetworkSnapper,
}

impl Snap {
    /// Snap to the links indexed by `snapper`.
    pub fn new(snapper: NetworkSnapper) -> Snap {
        Snap { snapper }
    }
}

impl Step for Snap {
    fn apply(&mut self, mut household: Household, out: &mut dyn FnMut(Household) -> Result<()>) -> Result<()> {
        for person in household.people.values_mut() {
            self.snapper.snap_person(person)?;
        }
        out(household)
    }
}

/// Apply a policy to each household: with the policy's probability, change
/// the plans of the household, of some of its people, or some of their
/// activities.
pub struct PolicyStep {
    policy: Box<dyn crate::policy::Policy>,
    rng: Random,
}

impl PolicyStep {
    /// Apply `policy`, drawing from `rng`.
    pub fn new(policy: Box<dyn crate::policy::Policy>, rng: Random) -> PolicyStep {
        PolicyStep { policy, rng }
    }
}

impl Step for PolicyStep {
    fn apply(&mut self, mut household: Household, out: &mut dyn FnMut(Household) -> Result<()>) -> Result<()> {
        self.policy.apply_to(&mut household, &mut self.rng)?;
        out(household)
    }
}
