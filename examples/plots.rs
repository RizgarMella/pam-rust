//! Write the standard plots for a MATSim population as SVG files.
//!
//! ```sh
//! cargo run --example plots -- tests/data/plans_full.xml out
//! ```
//!
//! Also writes `travel_map.html`, an interactive map of the legs, when the
//! plans have point locations (assumed to be British National Grid here).
use pam::planner::clustering::{ClusteringMethod, Linkage, PlanClusters};
use pam::plot;
use pam::plot::plans::ActivityPlotOptions;
use pam::read::{ReadMatsimOptions, read_matsim};

fn main() -> pam::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: plots PLANS.xml OUT_DIR");
        std::process::exit(2);
    }
    let population = read_matsim(&args[1], &ReadMatsimOptions::default().household_key("hid"))?;
    let out = &args[2];
    std::fs::create_dir_all(out)?;
    let persons: Vec<&pam::Person> = population.people().map(|(_, _, p)| p).take(6).collect();
    std::fs::write(format!("{out}/plans.svg"), plot::plot_persons(&persons, &ActivityPlotOptions::default()))?;
    let classes: Vec<String> = population.activity_classes().into_iter().collect();
    let plans: Vec<&pam::Plan> = population.plans().collect();
    std::fs::write(
        format!("{out}/activity_breakdown.svg"),
        plot::plot_activity_breakdown_area(&plans, &classes, true, true)?,
    )?;
    std::fs::write(format!("{out}/activity_times.svg"), plot::plot_activity_times(&population))?;
    std::fs::write(format!("{out}/leg_times.svg"), plot::plot_leg_times(&population))?;
    std::fs::write(format!("{out}/leg_duration.svg"), plot::plot_leg_duration(&[&population]))?;
    std::fs::write(format!("{out}/activity_duration.svg"), plot::plot_activity_duration(&[&population], None))?;
    // clusters of similar plans
    let mut clusters = PlanClusters::new(&population);
    let n = population.plans().count().min(4);
    clusters.fit(n, ClusteringMethod::Agglomerative(Linkage::Complete))?;
    std::fs::write(format!("{out}/cluster_tiles.svg"), clusters.plot_plan_breakdowns_tiles(None)?)?;
    match plot::plot_population_travel_html(&population, "EPSG:27700", plot::ColourBy::Mode) {
        Ok(html) => std::fs::write(format!("{out}/travel_map.html"), html)?,
        Err(e) => eprintln!("No travel map: {e}"),
    }
    println!("Plots written to {out}");
    Ok(())
}
