//! Build a small population from a travel diary, apply a policy, and write
//! it out as MATSim xml and csv.
//!
//! ```sh
//! cargo run --example quickstart -- tests/data/trips.csv tests/data/persons.csv tests/data/hhs.csv out
//! ```
use pam::policy::{RemovePersonActivities, apply_policies};
use pam::random::Random;
use pam::read::{DiaryOptions, load_travel_diary_from_paths};
use pam::report::summary::print_summary;
use pam::write::{WriteMatsimOptions, write_matsim};
use pam::{Point, Result};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 {
        eprintln!("usage: quickstart TRIPS.csv PERSONS.csv HOUSEHOLDS.csv OUT_DIR");
        std::process::exit(2);
    }
    let mut population =
        load_travel_diary_from_paths(&args[1], Some(&args[2]), Some(&args[3]), &DiaryOptions::default())?;
    println!("{population}");

    // half of all people stop going to work
    let mut rng = Random::seeded(1234_u64);
    let policy = RemovePersonActivities(&["work"], 0.5, None)?;
    apply_policies(&mut population, &[&policy], &mut rng)?;

    // give every activity a point location (here: a made up grid position per zone)
    let mut sampler = |area: &str, _activity: &str| -> Option<Point> {
        let n = area.bytes().map(|b| b as f64).sum::<f64>();
        Some(Point::new(1000.0 * (n % 7.0), 1000.0 * (n % 5.0)))
    };
    population.sample_locs(&mut sampler, None, "escort_", true)?;

    // people without trips have no weight in the diary: count them once
    for person in population.people_mut() {
        if person.freq().is_none() {
            person.set_freq(1i64);
        }
    }
    print_summary(&population, Some("subpopulation"))?;
    let out = &args[4];
    write_matsim(&mut population, &format!("{out}/plans.xml"), &WriteMatsimOptions::default())?;
    population.to_csv(out, None, None, true)?;
    println!("Written to {out}");
    Ok(())
}
