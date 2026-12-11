//! The Rust side of the differential test on MATSim plans: runs the same
//! pipeline as `tools/python_audit/run_python_plans.py` over generated cases.
//!
//! ```sh
//! python tools/python_audit/gen_plans.py cases 200
//! python tools/python_audit/run_python_plans.py cases out_py
//! cargo run --release --example differential_plans -- cases out_rs
//! python tools/python_audit/compare.py out_py out_rs
//! ```
use pam::operations::cropping::simplify_population;
use pam::policy::{HouseholdQuarantined, MovePersonActivitiesToHome, RemovePersonActivities, apply_policies};
use pam::random::Random;
use pam::read::{ReadMatsimOptions, read_matsim};
use pam::samplers::population as popsampler;
use pam::write::{OdFilter, WriteMatsimOptions, write_matsim, write_od_matrices};
use pam::{Population, Result};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (cases, out) = (&args[1], &args[2]);
    let boundary = geo::MultiPolygon(vec![geo::Polygon::new(
        geo::LineString::from(vec![(0.0, 0.0), (6000.0, 0.0), (6000.0, 4000.0), (0.0, 4000.0), (0.0, 0.0)]),
        vec![],
    )]);
    let mut names: Vec<String> =
        std::fs::read_dir(cases)?.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    names.sort();
    for name in names {
        let (c, o) = (format!("{cases}/{name}"), format!("{out}/{name}"));
        std::fs::create_dir_all(&o)?;
        let opt: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{c}/options.json"))?)?;
        let seed = opt["seed"].as_i64().unwrap_or(0);
        let sample = opt["sample"].as_f64().unwrap_or(1.0);
        let base = ReadMatsimOptions {
            household_key: opt["household_key"].as_str().map(|s| s.to_string()),
            weight: opt["weight"].as_i64().unwrap_or(1).into(),
            ..Default::default()
        };
        let plans = format!("{c}/plans.xml");
        let step = |tag: &str, result: Result<()>| {
            if let Err(e) = &result {
                let _ = std::fs::write(format!("{o}/{tag}.error"), e.to_string());
            }
        };
        let load = || -> Result<Population> { read_matsim(&plans, &base) };
        let variants: Vec<(&str, ReadMatsimOptions)> = vec![
            ("plain", base.clone()),
            ("simplified", ReadMatsimOptions { simplify_pt_trips: true, ..base.clone() }),
            ("all_plans", ReadMatsimOptions { keep_non_selected: true, ..base.clone() }),
            ("raw", ReadMatsimOptions { crop: false, autocomplete: false, ..base.clone() }),
            ("light", ReadMatsimOptions { leg_attributes: false, leg_route: false, ..base.clone() }),
        ];
        for (tag, opts) in &variants {
            step(
                tag,
                (|| {
                    let mut p = read_matsim(&plans, opts)?;
                    std::fs::create_dir_all(format!("{o}/{tag}"))?;
                    let w = WriteMatsimOptions { keep_non_selected: opts.keep_non_selected, ..Default::default() };
                    write_matsim(&mut p, &format!("{o}/{tag}/rt.xml"), &w)?;
                    p.to_csv(&format!("{o}/{tag}/csv"), None, Some("EPSG:4326"), false)?;
                    std::fs::write(format!("{o}/{tag}/stats.txt"), format!("{} {}", p.stats(), p.households.len()))?;
                    Ok(())
                })(),
            );
        }
        step(
            "bm",
            (|| {
                let p = load()?;
                std::fs::create_dir_all(format!("{o}/bm"))?;
                for (n, bm) in pam::report::benchmarks::benchmarks(&p)? {
                    bm.to_csv(format!("{o}/bm/{n}"), None)?;
                }
                Ok(())
            })(),
        );
        step(
            "summary",
            (|| {
                let p = load()?;
                let text = pam::report::summary::plain_summary(&p, Some("subpopulation"))?;
                std::fs::create_dir_all(format!("{o}/summary"))?;
                Ok(std::fs::write(format!("{o}/summary/summary.txt"), text + "\n")?)
            })(),
        );
        step(
            "od",
            (|| {
                let p = load()?;
                write_od_matrices(&p, &format!("{o}/od/all"), None)?;
                write_od_matrices(&p, &format!("{o}/od/mode"), Some(&OdFilter::Mode))
            })(),
        );
        step(
            "crop",
            (|| {
                let mut p = load()?;
                simplify_population(&mut p, &boundary, false, false);
                std::fs::create_dir_all(format!("{o}/crop"))?;
                p.to_csv(&format!("{o}/crop/csv"), None, Some("EPSG:4326"), false)?;
                write_matsim(&mut p, &format!("{o}/crop/cropped.xml"), &WriteMatsimOptions::default())
            })(),
        );
        step(
            "crop_snap",
            (|| {
                let mut p = load()?;
                simplify_population(&mut p, &boundary, true, true);
                std::fs::create_dir_all(format!("{o}/crop_snap"))?;
                p.to_csv(&format!("{o}/crop_snap/csv"), None, Some("EPSG:4326"), false)
            })(),
        );
        step(
            "sample",
            (|| {
                let mut s = popsampler::sample(&load()?, sample, &mut Random::seeded((seed) as u64), false)?;
                std::fs::create_dir_all(format!("{o}/sample"))?;
                write_matsim(&mut s, &format!("{o}/sample/sample.xml"), &WriteMatsimOptions::default())
            })(),
        );
        step(
            "policy",
            (|| {
                let mut p = load()?;
                let mut rng = Random::seeded((seed) as u64);
                let a = RemovePersonActivities(&["work", "shop"], 0.5, None)?;
                let b = HouseholdQuarantined::new(0.2);
                let c = MovePersonActivitiesToHome(&["visit", "leisure"], 0.6, None)?;
                apply_policies(&mut p, &[&a, &b, &c], &mut rng)?;
                std::fs::create_dir_all(format!("{o}/policy"))?;
                p.to_csv(&format!("{o}/policy/csv"), None, Some("EPSG:4326"), false)?;
                write_matsim(&mut p, &format!("{o}/policy/policy.xml"), &WriteMatsimOptions::default())
            })(),
        );
    }
    println!("done");
    Ok(())
}
