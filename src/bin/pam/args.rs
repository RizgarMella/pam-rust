//! The command line arguments: every command, flag and default.
use clap::{ArgAction, Args, Parser, Subcommand};
use pam::read::ReadMatsimOptions;
use pam::value::Num;

/// Population Activity Modeller (PAM) Command Line Tool.
#[derive(Parser)]
#[command(name = "pam", version, about, disable_help_flag = true)]
pub struct Cli {
    /// Show this message and exit.
    #[arg(long, action = ArgAction::Help, global = true)]
    pub help: Option<bool>,
    /// Threads used to read and write plans. Defaults to the number of cores, up to 8. Each
    /// thread adds about 3 MB of memory; `--threads 1` uses the least.
    #[arg(long, global = true)]
    pub threads: Option<usize>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Args, Clone)]
pub struct MatsimOptions {
    /// MATSim plan format, default 12.
    #[arg(long = "matsim_version", short = 'v', default_value_t = 12)]
    pub matsim_version: u8,
    /// Household key, such as 'hid', default None.
    #[arg(long = "household_key", short = 'h')]
    pub household_key: Option<String>,
    /// Optionally simplify transit legs into single trip.
    #[arg(long = "simplify_pt_trips")]
    pub simplify_pt_trips: bool,
    /// Autocomplete plans (default).
    #[arg(long = "autocomplete", overrides_with = "no_autocomplete")]
    pub autocomplete: bool,
    /// Optionally turn off autocomplete, not recommended.
    #[arg(long = "no_autocomplete")]
    pub no_autocomplete: bool,
    /// Crop plans to 24 hours.
    #[arg(long = "crop", overrides_with = "no_crop")]
    pub crop: bool,
    /// Don't crop plans to 24 hours.
    #[arg(long = "no_crop")]
    pub no_crop: bool,
    /// Read leg attributes (default).
    #[arg(long = "leg_attributes", overrides_with = "no_leg_attributes")]
    pub leg_attributes: bool,
    /// Optionally turn off reading of leg_attributes.
    #[arg(long = "no_leg_attributes")]
    pub no_leg_attributes: bool,
    /// Read leg routes (default).
    #[arg(long = "leg_route", overrides_with = "no_leg_route")]
    pub leg_route: bool,
    /// Optionally turn off reading of leg_route.
    #[arg(long = "no_leg_route")]
    pub no_leg_route: bool,
    /// Read the whole population into memory rather than streaming it.
    /// Streaming is used by default where the input allows and gives the same output.
    #[arg(long = "in_memory")]
    pub in_memory: bool,
    /// If a household's people are scattered through the input, hold the population
    /// in memory rather than regrouping the file on disk first.
    #[arg(long = "no_regroup")]
    pub no_regroup: bool,
    /// Memory target, in MB, for each chunk when regrouping a scattered input on disk.
    #[arg(long = "regroup_chunk_mb", default_value_t = 128)]
    pub regroup_chunk_mb: u64,
    /// Directory for temporary files when regrouping (default: the output directory).
    #[arg(long = "temp_dir")]
    pub temp_dir: Option<String>,
    /// Optionally keep (read and write) non selected plans.
    #[arg(long = "keep_non_selected", overrides_with = "selected_only")]
    pub keep_non_selected: bool,
    /// Read selected plans only (default).
    #[arg(long = "selected_only")]
    pub selected_only: bool,
}

impl MatsimOptions {
    pub fn crop_or(&self, default: bool) -> bool {
        if self.crop {
            true
        } else if self.no_crop {
            false
        } else {
            default
        }
    }
    pub fn read_options(&self, weight: impl Into<Num>, default_household_key: Option<&str>) -> ReadMatsimOptions {
        ReadMatsimOptions {
            weight: weight.into(),
            version: self.matsim_version,
            household_key: self.household_key.clone().or(default_household_key.map(|s| s.to_string())),
            simplify_pt_trips: self.simplify_pt_trips,
            autocomplete: !self.no_autocomplete,
            crop: self.crop_or(false),
            keep_non_selected: self.keep_non_selected,
            leg_attributes: !self.no_leg_attributes,
            leg_route: !self.no_leg_route,
            ..Default::default()
        }
    }
    pub fn log(&self, opts: &ReadMatsimOptions) {
        log::debug!("MATSim version set to {}.", opts.version);
        log::debug!("'household_key' set to {}.", opts.household_key.as_deref().unwrap_or("None"));
        log::debug!("Simplify PT trips = {}", opts.simplify_pt_trips);
        log::debug!("Autocomplete MATSim plans (recommended) = {}", opts.autocomplete);
        log::debug!("Crop = {}", opts.crop);
        log::debug!("Leg attributes (required for warm starting) = {}", opts.leg_attributes);
        log::debug!("Leg route (required for warm starting) = {}", opts.leg_route);
        log::debug!("Keep non selected plans (recommended for warm starting) = {}", opts.keep_non_selected);
    }
}

#[derive(Subcommand)]
pub enum Command {
    /// Various reporting for MATSim formatted plans.
    #[command(subcommand)]
    Report(Report),
    /// Crop a population's plans outside a core area.
    Crop {
        path_population_input: String,
        path_boundary: String,
        dir_population_output: String,
        #[command(flatten)]
        matsim: MatsimOptions,
        /// A comment included in the output population.
        #[arg(long, short = 'c', default_value = "")]
        comment: String,
        /// A buffer distance to (optionally) apply to the core area shapefile.
        #[arg(long, short = 'b', default_value_t = 0.0)]
        buffer: f64,
        /// Switch on debug verbosity.
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Combine multiple populations (e.g. household, freight.. etc).
    Combine {
        population_paths: Vec<String>,
        #[command(flatten)]
        matsim: MatsimOptions,
        #[arg(long, short = 'c', default_value = "")]
        comment: String,
        /// Specify outpath for combined_population.xml, default is cwd
        #[arg(long = "population_output", short = 'o', default_value = "combined_population.xml")]
        population_output: String,
        /// Forces overwrite of existing file.
        #[arg(long, short = 'f')]
        force: bool,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Down- or up-sample a PAM population.
    Sample {
        path_population_input: String,
        dir_population_output: String,
        #[command(flatten)]
        matsim: MatsimOptions,
        #[arg(long, short = 'c', default_value = "")]
        comment: String,
        /// The sample size, eg, use 0.1 to produce a 10% version of the input population.
        #[arg(long = "sample_size", short = 's')]
        sample_size: String,
        /// Random seed.
        #[arg(long)]
        seed: Option<String>,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Rewrite a plans file so each household's people are together, working in chunks on disk.
    Regroup {
        path_population_input: String,
        path_population_output: String,
        #[command(flatten)]
        matsim: MatsimOptions,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Clear all link information from agent plans. Including routes and activity locations.
    WipeAllLinks {
        path_population_input: String,
        path_population_output: String,
        #[command(flatten)]
        matsim: MatsimOptions,
        #[arg(long, short = 'c', default_value = "")]
        comment: String,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Clear selected link information from agent plans. Includes routes and activity locations.
    ///
    /// eg: `pam wipe-links INPUT_PLANS.xml OUTPUT_PLANS.xml link_a link_b link_c`
    WipeLinks {
        path_population_input: String,
        path_population_output: String,
        links: Vec<String>,
        #[command(flatten)]
        matsim: MatsimOptions,
        #[arg(long, short = 'c', default_value = "")]
        comment: String,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Several operations in one pass, with no files in between: crop, then sample, then wipe
    /// links, then snap to a network (whichever are asked for).
    ///
    /// eg: `pam chain plans.xml out.xml --crop_to area.geojson --sample_size 0.1 --wipe_links`
    Chain {
        path_population_input: String,
        path_population_output: String,
        /// Crop to the area in this boundary file.
        #[arg(long = "crop_to")]
        crop_to: Option<String>,
        /// A buffer distance to (optionally) apply to the crop boundary.
        #[arg(long, short = 'b', default_value_t = 0.0)]
        buffer: f64,
        /// Sample to this size, eg 0.1 for a 10% sample.
        #[arg(long = "sample_size", short = 's')]
        sample_size: Option<f64>,
        /// Random seed for the sampling.
        #[arg(long)]
        seed: Option<String>,
        /// Clear all link information from the plans.
        #[arg(long = "wipe_links")]
        wipe_links: bool,
        /// Snap activities to the nearest link of this network geometry.
        #[arg(long = "snap_to")]
        snap_to: Option<String>,
        /// The link ID field to use in the network geometry. Defaults to 'id'.
        #[arg(long = "link_id_field", short = 'f', default_value = "id")]
        link_id_field: String,
        #[command(flatten)]
        matsim: MatsimOptions,
        #[arg(long, short = 'c', default_value = "")]
        comment: String,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Copy a population from one file format to another. The formats are taken from the file
    /// names: `.xml` is MATSim plans, `.jsonl` a saved population (lossless, quick to load),
    /// `.csv` a travel diary trips table; an output name with no extension is a folder of csv
    /// tables. `.gz` may be added to xml and jsonl names.
    ///
    /// eg: `pam convert trips.csv plans.xml --persons persons.csv`
    Convert {
        path_population_input: String,
        path_population_output: String,
        /// Person attributes table, for travel diary input.
        #[arg(long)]
        persons: Option<String>,
        /// Household attributes table, for travel diary input.
        #[arg(long)]
        households: Option<String>,
        #[command(flatten)]
        matsim: MatsimOptions,
        #[arg(long, short = 'c', default_value = "")]
        comment: String,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Carry out a run described in a run file: where the population comes from, the steps
    /// applied to it (crop, policies, sample, wipe links, snap) and what is written (the
    /// population, a summary, benchmarks). `pam run --example` prints a run file to start from.
    Run {
        /// The run file (TOML). Paths in it are relative to its folder.
        run_file: Option<String>,
        /// Print an example run file and stop.
        #[arg(long)]
        example: bool,
        /// Check the run file and the files its steps need, without reading the population.
        #[arg(long = "dry_run")]
        dry_run: bool,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Rewrite choice model expressions written for the Python package as formulas.
    ///
    /// Give the expressions themselves, or --file with one on each line. Lines that are empty
    /// or start with # are kept as they are.
    Formula {
        /// Python expressions, each in quotes.
        #[arg(allow_hyphen_values = true)]
        expressions: Vec<String>,
        /// A text file with one expression on each line.
        #[arg(long, short = 'f')]
        file: Option<String>,
    },
    /// Check a population before using it: people sharing an id, broken plans, activities with
    /// no location, missing weights, and more. Exits with an error if problems are found.
    Check {
        path_population_input: String,
        #[command(flatten)]
        matsim: MatsimOptions,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Snap facilities to a network geometry.
    SnapFacilities {
        path_population_in: String,
        path_population_out: String,
        path_network_geometry: String,
        /// The link ID field to use in the network shapefile. Defaults to 'id'.
        #[arg(long = "link_id_field", short = 'f', default_value = "id")]
        link_id_field: String,
    },
}

#[derive(Subcommand)]
pub enum Report {
    /// Summarise a population.
    Summary {
        path_population_input: String,
        #[command(flatten)]
        matsim: MatsimOptions,
        /// Input sample size. Default 1. For example, use 0.1 to apply a 10% weighting to the input population.
        #[arg(long = "sample_size", short = 's', default_value_t = 1.0)]
        sample_size: f64,
        /// Optional population attribute key to segment output, eg 'subpopulation'.
        #[arg(long = "attribute_key", short = 'k')]
        attribute_key: Option<String>,
        /// Formatted output for the terminal (default).
        #[arg(long, overrides_with = "text")]
        rich: bool,
        /// Regular text output (for .txt).
        #[arg(long)]
        text: bool,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Write an interactive report on a population: one HTML page to open in a browser.
    Plots {
        path_population_input: String,
        /// The page to write, eg report.html
        path_output: String,
        #[command(flatten)]
        matsim: MatsimOptions,
        /// A title for the page. Defaults to the name of the input file.
        #[arg(long)]
        title: Option<String>,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// Write batch of benchmarks to directory.
    Benchmarks {
        population_input_path: String,
        output_directory: String,
        /// Input sample size. Default 1. Required for downsampled populations. eg, use 0.1 for a 10% input population.
        #[arg(long = "sample_size", short = 's', default_value_t = 1.0)]
        sample_size: f64,
        /// An extra benchmark of your own: trips counted by these dimensions, comma separated,
        /// from mode, purpose, departure_hour, arrival_hour, distance and duration. May be
        /// given more than once. eg `--by purpose,departure_hour` writes
        /// `by_purpose_departure_hour.csv`.
        #[arg(long = "by")]
        by: Vec<String>,
        #[arg(long, short = 'd')]
        debug: bool,
    },
    /// ASCII plot activity plans to terminal.
    Stringify {
        path_population_input: String,
        /// Colour output (default).
        #[arg(long, overrides_with = "bw")]
        colour: bool,
        /// Grey-scale output.
        #[arg(long)]
        bw: bool,
        /// Target character width for plot, default 72
        #[arg(long, short = 'w', default_value_t = 72)]
        width: usize,
        /// Optionally simplify transit legs into single trip.
        #[arg(long = "simplify_pt_trips")]
        simplify_pt_trips: bool,
        /// Crop plans to 24 hours (default).
        #[arg(long, overrides_with = "no_crop")]
        crop: bool,
        /// Don't crop plans to 24 hours.
        #[arg(long = "no_crop")]
        no_crop: bool,
    },
}
