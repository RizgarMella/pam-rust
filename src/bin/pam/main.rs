//! Population Activity Modeller (PAM) command line tool.
//!
//! `args` declares the commands and their flags; `commands` carries them out.
mod args;
mod commands;

use args::{Cli, Command, Report};
use clap::Parser;
use pam::error::Result;
use pam::report::stringify::stringify_plans;
use std::sync::atomic::{AtomicBool, Ordering};

static DEBUG: AtomicBool = AtomicBool::new(false);

/// Prints log messages to the terminal as `LEVEL message`. Debug messages
/// are shown only when a command is given `--debug`.
struct TerminalLog;

impl log::Log for TerminalLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info || DEBUG.load(Ordering::Relaxed)
    }
    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            let level = match record.level() {
                log::Level::Warn => "WARNING".to_string(),
                other => other.to_string(),
            };
            eprintln!("{level} {}", record.args());
        }
    }
    fn flush(&self) {}
}

fn set_debug(d: bool) {
    DEBUG.store(d, Ordering::Relaxed);
}

/// Hand the parsed command line to the function that carries it out.
fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Report(Report::Plots { path_population_input, path_output, matsim, title, debug }) => {
            commands::plots(path_population_input, path_output, matsim, title, debug)
        }
        Command::Report(Report::Summary {
            path_population_input,
            matsim,
            sample_size,
            attribute_key,
            rich: _,
            text,
            debug,
        }) => commands::summary(path_population_input, matsim, sample_size, attribute_key, text, debug),
        Command::Report(Report::Benchmarks { population_input_path, output_directory, sample_size, by, debug }) => {
            commands::benchmarks(population_input_path, output_directory, sample_size, by, debug)
        }
        Command::Report(Report::Stringify {
            path_population_input,
            colour: _,
            bw,
            width,
            simplify_pt_trips,
            crop: _,
            no_crop,
        }) => {
            commands::require_exists(&path_population_input)?;
            stringify_plans(&path_population_input, simplify_pt_trips, !no_crop, !bw, width)
        }
        Command::Crop {
            path_population_input,
            path_boundary,
            dir_population_output,
            matsim,
            comment,
            buffer,
            debug,
        } => {
            commands::crop(path_population_input, path_boundary, dir_population_output, matsim, comment, buffer, debug)
        }
        Command::Combine { population_paths, matsim, comment, population_output, force, debug } => {
            commands::combine(population_paths, matsim, comment, population_output, force, debug)
        }
        Command::Sample { path_population_input, dir_population_output, matsim, comment, sample_size, seed, debug } => {
            commands::sample(path_population_input, dir_population_output, matsim, comment, sample_size, seed, debug)
        }
        Command::Regroup { path_population_input, path_population_output, matsim, debug } => {
            commands::regroup(path_population_input, path_population_output, matsim, debug)
        }
        Command::WipeAllLinks { path_population_input, path_population_output, matsim, comment, debug } => {
            commands::wipe_all_links(path_population_input, path_population_output, matsim, comment, debug)
        }
        Command::WipeLinks { path_population_input, path_population_output, links, matsim, comment, debug } => {
            commands::wipe_links(path_population_input, path_population_output, links, matsim, comment, debug)
        }
        Command::SnapFacilities { path_population_in, path_population_out, path_network_geometry, link_id_field } => {
            commands::snap_facilities(path_population_in, path_population_out, path_network_geometry, link_id_field)
        }
        Command::Convert {
            path_population_input,
            path_population_output,
            persons,
            households,
            matsim,
            comment,
            debug,
        } => commands::convert(
            path_population_input,
            path_population_output,
            persons,
            households,
            matsim,
            comment,
            debug,
        ),
        Command::Run { run_file, example, dry_run, debug } => commands::run_file(run_file, example, dry_run, debug),
        Command::Formula { expressions, file } => commands::formula(expressions, file),
        Command::Check { path_population_input, matsim, debug } => {
            commands::check(path_population_input, matsim, debug)
        }
        Command::Chain {
            path_population_input,
            path_population_output,
            crop_to,
            buffer,
            sample_size,
            seed,
            wipe_links,
            snap_to,
            link_id_field,
            matsim,
            comment,
            debug,
        } => {
            let steps = commands::ChainSteps {
                crop: crop_to,
                buffer,
                sample: sample_size,
                seed,
                wipe_links,
                snap: snap_to,
                link_id_field,
            };
            commands::chain(path_population_input, path_population_output, steps, matsim, comment, debug)
        }
    }
}

fn main() {
    log::set_logger(&TerminalLog).expect("no other logger is set");
    log::set_max_level(log::LevelFilter::Debug);
    let cli = Cli::parse();
    // an explicit flag wins, then RAYON_NUM_THREADS, then the cores there are (up to 8)
    let threads = cli.threads.or_else(|| std::env::var("RAYON_NUM_THREADS").ok().and_then(|n| n.parse().ok()));
    let threads = threads.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()).min(8)).max(1);
    let _ = rayon::ThreadPoolBuilder::new().num_threads(threads).build_global();
    if let Err(e) = run(cli) {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}
