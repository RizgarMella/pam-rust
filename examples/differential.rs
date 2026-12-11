//! The Rust side of the differential test against cml-pam: runs the same
//! pipeline as `tools/python_audit/run_python.py` over generated cases.
//!
//! ```sh
//! python tools/python_audit/gen_cases.py cases 200
//! python tools/python_audit/run_python.py cases out_py
//! cargo run --release --example differential -- cases out_rs
//! python tools/python_audit/compare.py out_py out_rs
//! ```
use pam::core::{LocationSampler, SampleContext};
use pam::operations::cropping::simplify_population;
use pam::policy::{HouseholdQuarantined, MovePersonActivitiesToHome, RemovePersonActivities, apply_policies};
use pam::random::Random;
use pam::read::{DiaryOptions, ReadMatsimOptions, load_travel_diary_from_paths, read_matsim};
use pam::samplers::population as popsampler;
use pam::samplers::time::apply_jitter_to_plan;
use pam::write::{OdFilter, WriteMatsimOptions, write_matsim, write_od_matrices};
use pam::{Delta, Point, Population, Result};

/// Scoring parameters used by both sides.
const SCORING: &str = r#"{"default": {"mUM": 10, "utilityOfLineSwitch": -1, "performing": 6, "waiting": -1, "waitingPt": -1, "lateArrival": -18, "earlyDeparture": -10,
  "work": {"typicalDuration": "08:00:00", "openingTime": "08:30:00", "closingTime": "17:00:00", "latestStartTime": "09:00:00", "earliestEndTime": "16:15:00", "minimalDuration": "01:00:00"},
  "home": {"typicalDuration": "12:00:00", "minimalDuration": "05:00:00"},
  "shop": {"typicalDuration": "00:30:00", "openingTime": "06:00:00", "closingTime": "20:00:00"},
  "education": {"typicalDuration": "06:00:00", "openingTime": "08:00:00"}, "leisure": {"typicalDuration": "01:00:00"},
  "visit": {"typicalDuration": "02:00:00"}, "escort": {"typicalDuration": "00:10:00"}, "other": {"typicalDuration": "01:00:00"}, "external": {"typicalDuration": "04:00:00"},
  "car": {"constant": -10, "dailyMonetaryConstant": -1, "dailyUtilityConstant": -1, "marginalUtilityOfDistance": -0.001, "marginalUtilityOfTravelling": -1, "monetaryDistanceRate": -0.0001},
  "walk": {"constant": -2, "marginalUtilityOfTravelling": -3}, "bus": {"marginalUtilityOfTravelling": -2, "constant": -1},
  "train": {"marginalUtilityOfTravelling": -1.5, "constant": -0.5, "monetaryDistanceRate": -0.0002}, "pt": {"marginalUtilityOfTravelling": -1.5}, "bike": {}}}"#;

struct GridSampler(usize);
impl LocationSampler for GridSampler {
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
    let cfg = pam::scoring::scoring_config_from_json(&serde_json::from_str(SCORING)?)?;
    let scorer = pam::scoring::CharyparNagelPlanScorer::new(cfg.clone());
    for name in names {
        let (c, o) = (format!("{cases}/{name}"), format!("{out}/{name}"));
        std::fs::create_dir_all(&o)?;
        let opt: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{c}/options.json"))?)?;
        let seed = opt["seed"].as_i64().unwrap_or(0);
        let weight = opt["weight"].as_i64().unwrap_or(1);
        let sample = opt["sample"].as_f64().unwrap_or(1.0);
        let step = |tag: &str, result: Result<()>| -> bool {
            if let Err(e) = &result {
                let _ = std::fs::write(format!("{o}/{tag}.error"), e.to_string());
            }
            result.is_ok()
        };
        let load = || -> Result<Population> {
            load_travel_diary_from_paths(
                &format!("{c}/trips.csv"),
                Some(&format!("{c}/persons.csv")),
                Some(&format!("{c}/hhs.csv")),
                &DiaryOptions { tour_based: opt["tour_based"].as_bool().unwrap_or(true), ..Default::default() },
            )
        };
        let located = || -> Result<Population> {
            let mut p = load()?;
            p.sample_locs(&mut GridSampler(0), None, "escort_", true)?;
            Ok(p)
        };
        let mut pop = match load() {
            Ok(p) => p,
            Err(e) => {
                step("load", Err(e));
                continue;
            }
        };
        step("csv", pop.to_csv(&format!("{o}/csv"), None, Some("EPSG:4326"), false));
        if !step("locs", pop.sample_locs(&mut GridSampler(0), None, "escort_", true)) {
            continue;
        }
        let plans = format!("{o}/plans.xml");
        step("plans", write_matsim(&mut pop, &plans, &WriteMatsimOptions::default().comment("c")));
        step("located_csv", pop.to_csv(&format!("{o}/located_csv"), None, Some("EPSG:4326"), false));
        step("od", write_od_matrices(&pop, &format!("{o}/od"), None));
        step("od_mode", write_od_matrices(&pop, &format!("{o}/od_mode"), Some(&OdFilter::Mode)));
        step(
            "od_attr",
            write_od_matrices(&pop, &format!("{o}/od_attr"), Some(&OdFilter::PersonAttribute("gender".into()))),
        );
        step(
            "bm",
            (|| {
                std::fs::create_dir_all(format!("{o}/bm"))?;
                for (n, bm) in pam::report::benchmarks::benchmarks(&pop)? {
                    bm.to_csv(format!("{o}/bm/{n}"), None)?;
                }
                Ok(())
            })(),
        );
        step(
            "summary",
            pam::report::summary::plain_summary(&pop, Some("gender"))
                .and_then(|s| Ok(std::fs::write(format!("{o}/summary.txt"), s + "\n")?)),
        );
        let mut p2 = None;
        if std::path::Path::new(&plans).exists() {
            let result = (|| -> Result<Population> {
                let ropts = ReadMatsimOptions::default().household_key("hid").weight(weight);
                let mut p2 = read_matsim(&plans, &ropts)?;
                write_matsim(&mut p2, &format!("{o}/rt.xml"), &WriteMatsimOptions::default())?;
                p2.to_csv(&format!("{o}/rt_csv"), None, Some("EPSG:4326"), false)?;
                let mut p3 = read_matsim(&plans, &ReadMatsimOptions { simplify_pt_trips: true, crop: false, ..ropts })?;
                write_matsim(&mut p3, &format!("{o}/rt_simplified.xml"), &WriteMatsimOptions::default())?;
                Ok(p2)
            })();
            match result {
                Ok(p) => p2 = Some(p),
                Err(e) => {
                    step("roundtrip", Err(e));
                }
            }
        }
        step(
            "policy",
            (|| {
                let mut p = located()?;
                let mut rng = Random::seeded((seed) as u64);
                let a = RemovePersonActivities(&["work", "shop"], 0.5, None)?;
                let b = HouseholdQuarantined::new(0.2);
                let c = MovePersonActivitiesToHome(&["visit", "leisure"], 0.6, None)?;
                apply_policies(&mut p, &[&a, &b, &c], &mut rng)?;
                p.to_csv(&format!("{o}/policy_csv"), None, Some("EPSG:4326"), false)?;
                write_matsim(&mut p, &format!("{o}/policy.xml"), &WriteMatsimOptions::default())
            })(),
        );
        step(
            "policy2",
            (|| {
                let mut p = load()?;
                let mut rng = Random::seeded((seed + 7) as u64);
                let a = RemovePersonActivities(&["work", "education", "escort"], 0.6, None)?;
                let b = MovePersonActivitiesToHome(&["shop", "other"], 0.5, None)?;
                apply_policies(&mut p, &[&a, &b], &mut rng)?;
                p.to_csv(&format!("{o}/policy2_csv"), None, Some("EPSG:4326"), false)
            })(),
        );
        step(
            "sample",
            (|| {
                let p2 = p2.as_ref().ok_or_else(|| pam::PamError::InvalidValue("no round trip".into()))?;
                let mut s = popsampler::sample(p2, sample, &mut Random::seeded((seed) as u64), false)?;
                write_matsim(&mut s, &format!("{o}/sample.xml"), &WriteMatsimOptions::default())
            })(),
        );
        step(
            "crop",
            (|| {
                let mut p = located()?;
                simplify_population(&mut p, &boundary, false, false);
                write_matsim(&mut p, &format!("{o}/cropped.xml"), &WriteMatsimOptions::default())
            })(),
        );
        step(
            "jitter",
            (|| {
                let mut p = located()?;
                let mut rng = Random::seeded((seed + 1) as u64);
                for person in p.people_mut() {
                    apply_jitter_to_plan(&mut person.plan, Delta::from_minutes(25), Delta::from_minutes(10), &mut rng)?;
                }
                write_matsim(&mut p, &format!("{o}/jitter.xml"), &WriteMatsimOptions::default())
            })(),
        );
        step(
            "score",
            (|| {
                use pam::scoring::PlanScorer;
                let p = located()?;
                let mut text = String::new();
                for (hid, pid, person) in p.people() {
                    let score = scorer.score_plan(&person.plan, &cfg["default"], None)?;
                    text.push_str(&format!("{hid} {pid} {}\n", pam::text::float_str(score)));
                }
                std::fs::create_dir_all(format!("{o}/score"))?;
                Ok(std::fs::write(format!("{o}/score/scores.tol.txt"), text)?)
            })(),
        );
        step(
            "from_to",
            (|| {
                let p = load_travel_diary_from_paths(
                    &format!("{c}/trips_ft.csv"),
                    Some(&format!("{c}/persons.csv")),
                    Some(&format!("{c}/hhs.csv")),
                    &DiaryOptions { from_to: true, ..Default::default() },
                )?;
                p.to_csv(&format!("{o}/from_to"), None, Some("EPSG:4326"), false)
            })(),
        );
    }
    println!("done");
    Ok(())
}
