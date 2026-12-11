#![allow(dead_code)]
//! Generates the IO reference outputs (see ref/gen2.py) for comparison.
use pam::core::SampleContext;
use pam::read::{DiaryOptions, ReadMatsimOptions, load_travel_diary_from_paths, read_matsim};
use pam::write::{OdFilter, WriteMatsimOptions, write_matsim, write_od_matrices};
use pam::{Point, Result};

struct GridSampler(usize);
impl pam::core::LocationSampler for GridSampler {
    fn sample(&mut self, area: &str, act: &str, _: &SampleContext) -> Result<Option<Point>> {
        self.0 += 1;
        let (x, y) = match area {
            "a" => (1000.0, 1000.0),
            "b" => (5000.0, 1500.5),
            _ => (9000.25, 7000.0),
        };
        Ok(Some(Point::new(x + 10.0 * act.len() as f64 + self.0 as f64, y + self.0 as f64 * 3.0)))
    }
}

pub fn run(src: &str, out: &str) -> Result<()> {
    let diary = || {
        load_travel_diary_from_paths(
            &format!("{src}/trips.csv"),
            Some(&format!("{src}/persons.csv")),
            Some(&format!("{src}/hhs.csv")),
            &DiaryOptions::default(),
        )
    };
    let pop = diary()?;
    pop.to_csv(&format!("{out}/out_diary_csv"), None, Some("EPSG:4326"), false)?;
    let mut pop = diary()?;
    pop.sample_locs(&mut GridSampler(0), None, "escort_", true)?;
    write_matsim(&mut pop, &format!("{out}/located_plans.xml"), &WriteMatsimOptions::default().comment("hello"))?;
    pop.to_csv(&format!("{out}/out_located_csv"), None, Some("EPSG:4326"), true)?;
    write_od_matrices(&pop, &format!("{out}/out_od"), None)?;
    write_od_matrices(&pop, &format!("{out}/out_od_mode"), Some(&OdFilter::Mode))?;
    write_od_matrices(
        &pop,
        &format!("{out}/out_od_time"),
        Some(&OdFilter::TimeMinutes(vec![(400, 600), (600, 1100)])),
    )?;
    write_od_matrices(&pop, &format!("{out}/out_od_attr"), Some(&OdFilter::PersonAttribute("gender".into())))?;
    std::fs::create_dir_all(format!("{out}/out_bm"))?;
    for (name, bm) in pam::report::benchmarks::benchmarks(&pop)? {
        bm.to_csv(format!("{out}/out_bm/{name}"), None)?;
    }
    let mut pop2 = read_matsim(&format!("{out}/located_plans.xml"), &ReadMatsimOptions::default().weight(7))?;
    write_matsim(&mut pop2, &format!("{out}/located_plans_rt.xml"), &WriteMatsimOptions::default())?;
    pop2.to_csv(&format!("{out}/out_rt_csv"), None, Some("EPSG:4326"), true)?;
    std::fs::write(format!("{out}/summary.txt"), pam::report::summary::plain_summary(&pop2, Some("gender"))? + "\n")?;
    println!("{} {}", pop2.stats(), pop.stats());
    Ok(())
}
