//! One function per command. Each is a short pipeline: a source of
//! households, perhaps a step or two, and somewhere for the result to go.
use crate::args::MatsimOptions;
use crate::set_debug;
use geo::Buffer;
use pam::core::Household;
use pam::error::{PamError, Result};
use pam::geom::GeoTable;
use pam::operations::snap::NetworkSnapper;
use pam::pipeline::{Crop, HouseholdSource, Sample, Snap, SourceOptions, Step, WipeLinks, run};
use pam::random::Random;
use pam::read::ReadMatsimOptions;
use pam::report::benchmarks::{BenchmarkSet, Dimension};
use pam::report::summary::SummaryBuilder;
use pam::samplers::population::SampleProgress;
use pam::value::Num;
use std::path::Path;

/// Open the inputs as a source of households, regrouping or holding them in
/// memory as the command line options say. `scratch` is where temporary
/// files go unless `--temp_dir` is given.
fn open(paths: &[String], opts: &ReadMatsimOptions, matsim: &MatsimOptions, scratch: &Path) -> Result<HouseholdSource> {
    let settings = SourceOptions {
        in_memory: matsim.in_memory,
        regroup: !matsim.no_regroup,
        chunk_bytes: matsim.regroup_chunk_mb.max(1) * 1024 * 1024,
        scratch_dir: matsim.temp_dir.as_deref().map(Path::new).unwrap_or(scratch).to_path_buf(),
    };
    // a single saved population (.jsonl) can stand in for MATSim plans
    let saved =
        paths.len() == 1 && pam::formats::Format::of_path(&paths[0]).is_ok_and(|f| f == pam::formats::Format::Saved);
    let source = if saved { HouseholdSource::saved(&paths[0]) } else { HouseholdSource::open(paths, opts, &settings)? };
    if source.is_streamed() {
        log::debug!("Streaming households.");
    }
    Ok(source)
}

/// Run a source through some steps and write what comes out, in the format
/// the output name implies. The output appears only if everything succeeds.
fn write_through(
    source: &mut HouseholdSource,
    steps: &mut [&mut dyn Step],
    output: &str,
    household_key: Option<&str>,
    comment: &str,
    keep_non_selected: bool,
) -> Result<()> {
    let options = pam::formats::SinkOptions {
        household_key: household_key.map(|k| k.to_string()),
        comment: Some(comment.to_string()),
        keep_non_selected,
    };
    let mut sink = pam::formats::create(output, &options)?;
    run(source, steps, &mut |household: Household| sink.add(household))?;
    sink.finish()
}

/// The folder a file is in, for temporary files that should sit beside it.
fn folder_of(path: &str) -> &Path {
    Path::new(path).parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// The weight each person stands for in a sample of the given size
/// (0.1 for a 10% sample gives 10).
fn weight_for(sample_size: f64) -> Result<Num> {
    if !(sample_size.is_finite() && sample_size > 0.0) {
        return Err(PamError::InvalidInput(format!("Sample size must be a positive number, not {sample_size}.")));
    }
    Ok(Num::weight_of_sample(sample_size))
}

/// Fail early, with the path named, if an input is missing.
pub fn require_exists(path: &str) -> Result<()> {
    if !Path::new(path).exists() {
        return Err(PamError::Io(format!("Path '{path}' does not exist.")));
    }
    Ok(())
}

/// `pam report summary`: print counts of households, people, activities and
/// modes, optionally split by a person attribute.
pub fn summary(
    path_population_input: String,
    matsim: MatsimOptions,
    sample_size: f64,
    attribute_key: Option<String>,
    text: bool,
    d: bool,
) -> Result<()> {
    set_debug(d);
    require_exists(&path_population_input)?;
    log::info!("Loading plans from {path_population_input}.");
    log::debug!("Attribute key = {}.", attribute_key.as_deref().unwrap_or("None"));
    log::debug!("Sample size = {sample_size}.");
    let opts = matsim.read_options(weight_for(sample_size)?, None);
    matsim.log(&opts);
    let mut source = open(std::slice::from_ref(&path_population_input), &opts, &matsim, Path::new("."))?;
    let mut builder = SummaryBuilder::new(attribute_key.as_deref());
    source.for_each(|household| builder.add_household(&household))?;
    log::info!("Loading complete.");
    println!("{}", builder.finish(!text));
    Ok(())
}

/// `pam report benchmarks`: write the standard set of trip benchmark tables.
pub fn benchmarks(
    population_input_path: String,
    output_directory: String,
    sample_size: f64,
    by: Vec<String>,
    d: bool,
) -> Result<()> {
    set_debug(d);
    require_exists(&population_input_path)?;
    log::info!("Loading plans from {population_input_path}.");
    log::debug!("Sample size = {sample_size}.");
    let opts = ReadMatsimOptions { weight: weight_for(sample_size)?, ..Default::default() };
    // trips are counted person by person, so the input needs no checking first
    let mut source = HouseholdSource::unchecked(std::slice::from_ref(&population_input_path), &opts);
    let mut set = BenchmarkSet::new();
    for dimensions in &by {
        let dimensions = dimensions.split(',').map(Dimension::parse).collect::<Result<Vec<_>>>()?;
        set.add_benchmark(&dimensions);
    }
    source
        .for_each(|household| household.people.iter().try_for_each(|(pid, person)| set.add_person(pid, pid, person)))?;
    log::info!("Loading complete, creating benchmarks...");
    std::fs::create_dir_all(&output_directory)?;
    for (name, bm) in set.finish() {
        let path = Path::new(&output_directory).join(&name);
        log::debug!("Writing benchmark to {}.", path.display());
        if name.to_lowercase().ends_with(".csv") {
            bm.to_csv(&path, None)?;
        } else {
            std::fs::write(&path, bm.to_json_records())?;
        }
        println!("{name} written to disk.");
    }
    log::info!("Done.");
    Ok(())
}

/// `pam crop`: cut plans back to a core area. Activities outside the boundary
/// become "external" and people who never enter it are dropped.
pub fn crop(
    path_population_input: String,
    path_boundary: String,
    dir_population_output: String,
    matsim: MatsimOptions,
    comment: String,
    buffer: f64,
    d: bool,
) -> Result<()> {
    set_debug(d);
    require_exists(&path_population_input)?;
    require_exists(&path_boundary)?;
    log::info!("Starting population cropping");
    log::debug!("Loading plans from {path_population_input}.");
    log::debug!("Loading boundary from {path_boundary}.");
    log::debug!("Buffer = {buffer}");
    log::debug!("Writing cropped plans to {dir_population_output}.");
    let opts = matsim.read_options(100, None);
    matsim.log(&opts);
    let mut crop = Crop::new(boundary(&path_boundary, buffer)?);
    std::fs::create_dir_all(&dir_population_output)?;
    let out = Path::new(&dir_population_output).join("plans.xml");
    let mut source =
        open(std::slice::from_ref(&path_population_input), &opts, &matsim, Path::new(&dir_population_output))?;
    write_through(
        &mut source,
        &mut [&mut crop],
        &out.to_string_lossy(),
        Some("hid"),
        &comment,
        opts.keep_non_selected,
    )?;
    log::info!("Population cropping complete");
    log::info!("Output saved at {dir_population_output}/plan.xml");
    Ok(())
}

/// The area in a boundary file as one shape, grown by `buffer` if not zero.
fn boundary(path: &str, buffer: f64) -> Result<geo::MultiPolygon<f64>> {
    let boundary = GeoTable::read_file(path)?.dissolve();
    Ok(if buffer != 0.0 { boundary.buffer(buffer) } else { boundary })
}

/// `pam combine`: write several populations out as one.
pub fn combine(
    population_paths: Vec<String>,
    matsim: MatsimOptions,
    comment: String,
    population_output: String,
    force: bool,
    d: bool,
) -> Result<()> {
    set_debug(d);
    for p in &population_paths {
        require_exists(p)?;
    }
    log::info!("Starting population combiner");
    log::debug!("Loading plans from {population_paths:?}.");
    let opts = matsim.read_options(1, None);
    matsim.log(&opts);
    if !force && Path::new(&population_output).exists() {
        eprint!("{population_output} exists, overwrite? [y/n]:");
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !["y", "yes", "ok"].contains(&answer.trim().to_lowercase().as_str()) {
            return Err(PamError::InvalidInput(format!("Aborting to avoid overwrite of {population_output}")));
        }
    }
    let mut source = open(&population_paths, &opts, &matsim, folder_of(&population_output))?;
    println!("==================================================");
    println!("Combining input populations");
    log::debug!("Writing combinined population to {population_output}.");
    let written =
        write_through(&mut source, &mut [], &population_output, Some("hid"), &comment, opts.keep_non_selected);
    for stats in &source.input_stats {
        println!("population: {stats}");
    }
    written?;
    log::info!("Population combiner complete");
    log::info!("Output saved at {population_output}");
    Ok(())
}

/// `pam sample`: draw a smaller or larger population. Each household is kept,
/// dropped or copied according to its weight and the sample size.
pub fn sample(
    path_population_input: String,
    dir_population_output: String,
    matsim: MatsimOptions,
    comment: String,
    sample_size: String,
    seed: Option<String>,
    d: bool,
) -> Result<()> {
    set_debug(d);
    require_exists(&path_population_input)?;
    log::info!("Starting population sampling");
    log::debug!("Loading plans from {path_population_input}.");
    log::debug!("Sample size = {sample_size}.");
    log::debug!("Seed = {}", seed.as_deref().unwrap_or("none"));
    log::debug!("Writing sampled plans to {dir_population_output}.");
    let opts = matsim.read_options(1, Some("hid"));
    matsim.log(&opts);
    let size: f64 = sample_size
        .parse()
        .map_err(|_| PamError::InvalidValue(format!("Sample size is not a number: '{sample_size}'")))?;
    let rng = seed.as_deref().map(Random::from_text).unwrap_or_else(Random::unseeded);
    let mut source =
        open(std::slice::from_ref(&path_population_input), &opts, &matsim, Path::new(&dir_population_output))?;
    let found = source.found.clone().unwrap_or_default();
    log::info!("Initial population size (number of agents): {}", found.persons);
    let mut sample = Sample::new(size, rng);
    sample.progress = Some(SampleProgress::new(found.households as f64 * size));
    std::fs::create_dir_all(&dir_population_output)?;
    let out = Path::new(&dir_population_output).join("plans.xml");
    write_through(
        &mut source,
        &mut [&mut sample],
        &out.to_string_lossy(),
        Some("hid"),
        &comment,
        opts.keep_non_selected,
    )?;
    if let Some(progress) = &sample.progress {
        progress.finish();
    }
    log::info!("Population sampling complete");
    log::info!("Output population size (number of agents): {}", sample.people_out);
    log::info!("Output saved at {dir_population_output}/plans.xml");
    Ok(())
}

/// `pam regroup`: rewrite a plans file so that the people of each household
/// sit together, which lets the other commands stream it.
pub fn regroup(
    path_population_input: String,
    path_population_output: String,
    matsim: MatsimOptions,
    d: bool,
) -> Result<()> {
    set_debug(d);
    require_exists(&path_population_input)?;
    let opts = matsim.read_options(1, Some("hid"));
    let scratch = matsim.temp_dir.as_deref().map(Path::new).unwrap_or(folder_of(&path_population_output));
    std::fs::create_dir_all(scratch)?;
    let done = pam::stream::regroup_households(
        &path_population_input,
        &path_population_output,
        &opts,
        matsim.regroup_chunk_mb.max(1) * 1024 * 1024,
        &scratch.to_string_lossy(),
    )?;
    log::info!(
        "Regrouped {} people in {} households using {} chunks (largest {} MB).",
        done.persons,
        done.households,
        done.chunks,
        done.largest_chunk_bytes / 1048576
    );
    log::info!("Output saved at {path_population_output}");
    Ok(())
}

/// `pam wipe-all-links`: remove every network link reference, so the plans
/// can be used with a different network.
pub fn wipe_all_links(
    path_population_input: String,
    path_population_output: String,
    matsim: MatsimOptions,
    comment: String,
    d: bool,
) -> Result<()> {
    set_debug(d);
    require_exists(&path_population_input)?;
    log::warn!("Clearing links from all plans.");
    let mut opts = matsim.read_options(1, None);
    opts.leg_route = false;
    wipe(&path_population_input, &path_population_output, &opts, WipeLinks::all(), &comment)
}

/// `pam wipe-links`: remove link references from plans that use any of the
/// given links (for example links removed from the network).
pub fn wipe_links(
    path_population_input: String,
    path_population_output: String,
    links: Vec<String>,
    matsim: MatsimOptions,
    comment: String,
    d: bool,
) -> Result<()> {
    set_debug(d);
    require_exists(&path_population_input)?;
    log::warn!("Clearing links from plans that contain links: {}.", links.join(", "));
    let mut opts = matsim.read_options(1, None);
    opts.leg_route = true;
    wipe(&path_population_input, &path_population_output, &opts, WipeLinks::using(links), &comment)
}

fn wipe(input: &str, output: &str, opts: &ReadMatsimOptions, mut wipe: WipeLinks, comment: &str) -> Result<()> {
    if opts.version != 12 {
        log::warn!("This handler is not intended to work with v11 plans");
    }
    // people are dealt with one by one, so the input needs no checking first
    let mut source = HouseholdSource::unchecked(&[input.to_string()], opts);
    write_through(&mut source, &mut [&mut wipe], output, None, comment, opts.keep_non_selected)?;
    log::info!("Population wipe complete");
    log::info!("Output saved at {output}");
    Ok(())
}

/// `pam snap-facilities`: give each activity the id of its nearest network link.
pub fn snap_facilities(input: String, output: String, network: String, link_id_field: String) -> Result<()> {
    require_exists(&input)?;
    require_exists(&network)?;
    pam::operations::snap::run_facility_link_snapping(&input, &output, &network, &link_id_field)
}

/// The steps of `pam chain`, each optional, applied in this order.
pub struct ChainSteps {
    /// Crop to the area in this boundary file.
    pub crop: Option<String>,
    /// Grow the crop boundary by this distance.
    pub buffer: f64,
    /// Sample to this size.
    pub sample: Option<f64>,
    /// Seed for the sampling.
    pub seed: Option<String>,
    /// Remove every network link reference.
    pub wipe_links: bool,
    /// Snap activities to the links in this network file.
    pub snap: Option<String>,
    /// The link id field of the network file.
    pub link_id_field: String,
}

/// `pam chain`: several operations in one pass over the input, with no
/// files in between.
pub fn chain(
    input: String,
    output: String,
    chosen: ChainSteps,
    matsim: MatsimOptions,
    comment: String,
    d: bool,
) -> Result<()> {
    set_debug(d);
    require_exists(&input)?;
    let opts = matsim.read_options(1, Some("hid"));
    matsim.log(&opts);
    let mut crop = match &chosen.crop {
        Some(path) => Some(Crop::new(boundary(path, chosen.buffer)?)),
        None => None,
    };
    let mut sample = match chosen.sample {
        Some(size) if size.is_finite() && size > 0.0 => {
            Some(Sample::new(size, chosen.seed.as_deref().map(Random::from_text).unwrap_or_else(Random::unseeded)))
        }
        Some(size) => {
            return Err(PamError::InvalidInput(format!("Sample size must be a positive number, not {size}.")));
        }
        None => None,
    };
    let mut wipe = chosen.wipe_links.then(WipeLinks::all);
    let mut snap = match &chosen.snap {
        Some(path) => Some(Snap::new(NetworkSnapper::new(&GeoTable::read_file(path)?, &chosen.link_id_field)?)),
        None => None,
    };
    let mut steps: Vec<&mut dyn Step> = Vec::new();
    if let Some(step) = &mut crop {
        steps.push(step);
    }
    if let Some(step) = &mut sample {
        steps.push(step);
    }
    if let Some(step) = &mut wipe {
        steps.push(step);
    }
    if let Some(step) = &mut snap {
        steps.push(step);
    }
    log::info!("Running {} step(s) over {input}.", steps.len());
    let mut source = open(std::slice::from_ref(&input), &opts, &matsim, folder_of(&output))?;
    write_through(&mut source, &mut steps, &output, Some("hid"), &comment, opts.keep_non_selected)?;
    log::info!("Output saved at {output}");
    Ok(())
}

/// `pam convert`: copy a population from one file format to another.
pub fn convert(
    input: String,
    output: String,
    persons: Option<String>,
    households: Option<String>,
    matsim: MatsimOptions,
    comment: String,
    d: bool,
) -> Result<()> {
    use pam::formats::{DiaryInput, SinkOptions};
    set_debug(d);
    require_exists(&input)?;
    for table in persons.iter().chain(&households) {
        require_exists(table)?;
    }
    let opts = matsim.read_options(1, Some("hid"));
    matsim.log(&opts);
    let settings = SourceOptions {
        in_memory: matsim.in_memory,
        regroup: !matsim.no_regroup,
        chunk_bytes: matsim.regroup_chunk_mb.max(1) * 1024 * 1024,
        scratch_dir: matsim.temp_dir.as_deref().map(Path::new).unwrap_or(folder_of(&output)).to_path_buf(),
    };
    let diary = DiaryInput { persons, households, ..Default::default() };
    let mut source = pam::formats::open(&input, &opts, &settings, &diary)?;
    let sink_options = SinkOptions {
        household_key: Some("hid".into()),
        comment: Some(comment),
        keep_non_selected: opts.keep_non_selected,
    };
    let mut sink = pam::formats::create(&output, &sink_options)?;
    let mut people = 0usize;
    source.for_each(|household| {
        people += household.len();
        sink.add(household)
    })?;
    sink.finish()?;
    log::info!("Converted {people} people.");
    log::info!("Output saved at {output}");
    Ok(())
}

/// A run file to start from, printed by `pam run --example`.
const EXAMPLE_RUN_FILE: &str = r#"# A run: where the population comes from, what is done to it, what is written.
# Paths are relative to the folder this file is in. Steps run in the order written.

seed = 1234                      # makes every random step repeatable; leave out for a different run each time

[input]
path = "plans.xml"               # MATSim plans (.xml), a saved population (.jsonl) or a diary trips table (.csv)
household_key = "hid"            # the person attribute holding the household id
# version = 12                   # MATSim plans version, 11 or 12
# sample_size = 0.1              # if the input is a 10% sample, so each person counts for 10
# keep_non_selected = true       # carry unselected plans through
# persons = "persons.csv"        # attribute tables for a diary
# households = "households.csv"

[[step]]
kind = "crop"
boundary = "study_area.geojson"
# buffer = 500.0

[[step]]
kind = "policy"
policy = "remove_person_activities"      # see below for the others
activities = ["work"]
probability = 0.3
where = { employment = "office" }        # only people with these attribute values
# match = "any"                          # "all" (default) or "any" of the where values

# Other policies:
#   household_quarantined, person_stay_at_home          (no activities, no where)
#   remove_household_activities, remove_individual_activities,
#   move_person_activities_to_home, reduce_shared_household_activities

[[step]]
kind = "sample"
size = 0.1

# [[step]]
# kind = "wipe_links"            # links = ["1-2", "2-1"] to wipe only plans using those links

# [[step]]
# kind = "snap"
# network = "network.geojson"
# link_id_field = "id"

[output]
path = "scenario.xml.gz"         # .xml, .jsonl, or a folder name for csv tables
# comment = "30% of office workers at home"

[report]
summary = "summary.txt"
# summary_by = "subpopulation"
benchmarks = "benchmarks"
plots = "report.html"
by = [["purpose", "departure_hour"]]     # extra benchmarks of your own
"#;

/// `pam run`: carry out the run described in a run file.
pub fn run_file(path: Option<String>, example: bool, dry_run: bool, d: bool) -> Result<()> {
    use pam::runfile::RunFile;
    set_debug(d);
    if example {
        print!("{EXAMPLE_RUN_FILE}");
        return Ok(());
    }
    let path = path.ok_or_else(|| PamError::InvalidInput("Give a run file, or --example to print one.".into()))?;
    require_exists(&path)?;
    let run = RunFile::read(&path)?;
    let base = folder_of(&path);
    log::info!("Run file {path}: {} step(s).", run.steps.len());
    if dry_run {
        run.build_steps(base)?;
        for input in std::iter::once(&run.input.path).chain(&run.input.paths).filter(|p| !p.is_empty()) {
            require_exists(&base.join(input).to_string_lossy())?;
        }
        log::info!("The run file and the files its steps need are in order.");
        return Ok(());
    }
    let outcome = run.execute(base)?;
    log::info!("{} people in {} households came through.", outcome.people, outcome.households);
    for written in &outcome.written {
        log::info!("Wrote {}", written.display());
    }
    Ok(())
}

/// `pam check`: report on a population before it is used.
pub fn check(input: String, matsim: MatsimOptions, d: bool) -> Result<()> {
    set_debug(d);
    require_exists(&input)?;
    let opts = matsim.read_options(1, Some("hid"));
    matsim.log(&opts);
    let scratch = matsim.temp_dir.as_deref().map(Path::new).unwrap_or(Path::new(".")).to_path_buf();
    let mut source = open(std::slice::from_ref(&input), &opts, &matsim, &scratch)?;
    let report = pam::check::check(&mut source, &scratch)?;
    print!("{report}");
    if report.is_clean() {
        Ok(())
    } else {
        let found: usize = report.problems.values().map(|p| p.count).sum();
        Err(PamError::InvalidInput(format!("{found} problem(s) found in {input}")))
    }
}

/// Rewrite Python choice expressions as formulas, one result on each line.
pub fn formula(expressions: Vec<String>, file: Option<String>) -> Result<()> {
    let mut lines = expressions;
    if let Some(path) = &file {
        require_exists(path)?;
        let text = std::fs::read_to_string(path).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
        lines.extend(text.lines().map(str::to_string));
    }
    if lines.is_empty() {
        return Err(PamError::InvalidInput("give an expression in quotes, or --file".into()));
    }
    let mut failed = 0;
    for line in &lines {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            println!("{line}");
            continue;
        }
        match pam::planner::formula::from_python(line) {
            Ok(native) => println!("{native}"),
            Err(e) => {
                failed += 1;
                eprintln!("{e}");
                println!("# not rewritten: {line}");
            }
        }
    }
    if failed > 0 {
        return Err(PamError::InvalidInput(format!("{failed} could not be rewritten")));
    }
    Ok(())
}

/// `pam report plots`: write the interactive report page.
pub fn plots(input: String, output: String, matsim: MatsimOptions, title: Option<String>, d: bool) -> Result<()> {
    set_debug(d);
    require_exists(&input)?;
    let opts = matsim.read_options(1, Some("hid"));
    matsim.log(&opts);
    let scratch = matsim.temp_dir.as_deref().map(Path::new).unwrap_or(Path::new(".")).to_path_buf();
    let mut source = open(std::slice::from_ref(&input), &opts, &matsim, &scratch)?;
    let name = Path::new(&input).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| input.clone());
    let mut report = pam::plot::PlotReport::new(title.as_deref().unwrap_or(&name), &input);
    source.for_each(|household| {
        report.add_household(&household);
        Ok(())
    })?;
    std::fs::write(&output, report.to_html()).map_err(|e| PamError::Io(format!("{output}: {e}")))?;
    log::info!("Report written to {output}.");
    Ok(())
}
