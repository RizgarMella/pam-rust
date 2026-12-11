#![allow(dead_code)]
//! Generates the MATSim reference outputs (see ref/gen3.py) for comparison.
use pam::Result;
use pam::read::{ReadMatsimOptions, read_matsim};
use pam::report::benchmarks::benchmarks;
use pam::report::summary::plain_summary;
use pam::write::{WriteMatsimOptions, write_matsim};

pub fn run(src: &str, out: &str) -> Result<()> {
    let plans = format!("{src}/plans_full.xml");
    let opts = ReadMatsimOptions {
        household_key: Some("hid".into()),
        keep_non_selected: true,
        all_vehicles_path: Some(format!("{src}/vehicles.xml")),
        electric_vehicles_path: Some(format!("{src}/evs.xml")),
        ..Default::default()
    };
    let mut pop = read_matsim(&plans, &opts)?;
    let wopts = WriteMatsimOptions {
        vehs_path: Some(format!("{out}/full_vehs.xml")),
        evs_path: Some(format!("{out}/full_evs.xml")),
        keep_non_selected: true,
        coordinate_reference_system: Some("EPSG:27700".into()),
        comment: Some("rt".into()),
        ..Default::default()
    };
    write_matsim(&mut pop, &format!("{out}/full_rt.xml"), &wopts)?;
    pop.to_csv(&format!("{out}/out_full_csv"), Some("EPSG:27700"), Some("EPSG:4326"), true)?;

    let opts = ReadMatsimOptions {
        household_key: Some("hid".into()),
        simplify_pt_trips: true,
        crop: true,
        weight: 3.into(),
        ..Default::default()
    };
    let mut pop = read_matsim(&plans, &opts)?;
    write_matsim(&mut pop, &format!("{out}/full_simplified.xml"), &WriteMatsimOptions::default())?;
    pop.to_csv(&format!("{out}/out_simplified_csv"), None, None, false)?;
    std::fs::create_dir_all(format!("{out}/out_full_bm"))?;
    for (name, bm) in benchmarks(&pop)? {
        bm.to_csv(format!("{out}/out_full_bm/{name}"), None)?;
    }
    std::fs::write(format!("{out}/full_summary.txt"), plain_summary(&pop, None)? + "\n")?;

    let opts = ReadMatsimOptions { leg_route: false, leg_attributes: false, autocomplete: false, ..Default::default() };
    let mut pop = read_matsim(&plans, &opts)?;
    write_matsim(&mut pop, &format!("{out}/full_noroute.xml"), &WriteMatsimOptions::default().household_key(None))?;
    Ok(())
}
