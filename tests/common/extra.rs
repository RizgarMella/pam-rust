#![allow(dead_code)]
//! Generates the second model reference output (see golden/gen5.py).
use super::model::{dump, list, q, tuple};
use indexmap::IndexMap;
use pam::Person;
use pam::Result;
use pam::geom::GeoTable;
use pam::optimise::random::{random_mutate_activity_durations, reschedule};
use pam::planner::choice_location::{ApplyModeTo, ChoiceMNL};
use pam::planner::od::{OD, ODMatrix};
use pam::planner::zones::Zones;
use pam::random::Random;
use pam::read::{DiaryOptions, ReadMatsimOptions, load_travel_diary_from_paths, read_matsim};
use pam::samplers::facility::{FacilitySampler, FacilitySamplerOptions};
use pam::samplers::spatial::GeometryRandomSampler;
use pam::samplers::tour::TourPlanner;
use pam::scoring::{CharyparNagelPlanScorer, scoring_config_from_json};
use pam::text::float_str;
use pam::write::{WriteMatsimOptions, to_csv, write_matsim};
use std::fmt::Write as _;

pub fn run(src: &str, out: &str) -> Result<()> {
    let mut text = String::new();
    let diary_pop = || {
        load_travel_diary_from_paths(
            &format!("{src}/trips.csv"),
            Some(&format!("{src}/persons.csv")),
            Some(&format!("{src}/hhs.csv")),
            &DiaryOptions::default(),
        )
    };

    // 1 batched choice
    let zl: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
    let tcar = vec![vec![5.0, 20.0, 40.0], vec![20.0, 5.0, 25.0], vec![40.0, 25.0, 5.0]];
    let tbus: Vec<Vec<f64>> = tcar.iter().map(|r| r.iter().map(|x| x * 1.6 + 5.0).collect()).collect();
    let mat = |mode: &str, m: Vec<Vec<f64>>| ODMatrix {
        var: "time".into(),
        mode: mode.into(),
        origin_zones: zl.clone(),
        destination_zones: zl.clone(),
        matrix: m,
    };
    let od = OD::from_matrices(&[mat("car", tcar), mat("bus", tbus)])?;
    let mut zdata = IndexMap::new();
    zdata.insert("jobs".to_string(), vec![100.0, 400.0, 50.0]);
    zdata.insert("schools".to_string(), vec![3.0, 1.0, 2.0]);
    let zdf = Zones::new(zl.clone(), zdata)?;
    for (batch, workers) in [(1, 1), (3, 1), (2, 2), (1000, 1)] {
        let mut rng = Random::seeded(21_u64);
        let mut pop = diary_pop()?;
        let mut m = ChoiceMNL::new(&mut pop, od.clone(), &zdf)?;
        m.set_seed(21_u64);
        m.configure(
            "[0,-1] + (np.array([0,2]) * (person.attributes['subpopulation']=='poor')) + ([-0.05,-0.07] * od['time', person.home.area]) + (0.4 * np.log(zones['jobs']))",
            "act.act in ['work', 'shop', 'education']",
        )?;
        m.set_batching(Some(batch), workers)?;
        {
            let sel = m.selections(&pop)?;
            assert!(sel.probabilities.is_empty() && sel.choice_set.u_choices.is_empty());
            writeln!(
                text,
                "## batched choice {batch} {workers} {} {} {}",
                list(sel.idxs().iter().map(|i| tuple(vec![i.hid.clone(), i.pid.clone(), i.seq.to_string()])).collect()),
                list(sel.selections.iter().map(|s| tuple(vec![q(&s.destination), q(&s.mode)])).collect()),
                list(sel.expected_choice_totals().iter().map(|v| q(&float_str(*v))).collect())
            )
            .unwrap();
        }
        m.apply(&mut pop, true, true, false, ApplyModeTo::Chain)?;
        dump(&mut text, &pop, "batched applied");
        writeln!(text, "{}", float_str(rng.unit())).unwrap();
    }

    // 2 diary parsers
    let diary = |trips: &str, opts: DiaryOptions| {
        load_travel_diary_from_paths(
            &format!("{src}/{trips}"),
            Some(&format!("{src}/persons.csv")),
            Some(&format!("{src}/hhs.csv")),
            &opts,
        )
    };
    dump(&mut text, &diary("trips.csv", DiaryOptions { tour_based: false, ..Default::default() })?, "trip based");
    dump(&mut text, &diary("trips_ft.csv", DiaryOptions { from_to: true, ..Default::default() })?, "from to");
    for (tag, name, opts) in [
        ("[]", "", DiaryOptions::default()),
        ("['tour_based']", "tour_based", DiaryOptions { tour_based: false, ..Default::default() }),
        ("['from_to']", "from_to", DiaryOptions { from_to: true, ..Default::default() }),
    ] {
        let pop = diary("trips_ft.csv", DiaryOptions { include_loc: true, ..opts })?;
        dump(&mut text, &pop, &format!("include loc {tag}"));
        to_csv(&pop, &format!("{out}/out_loc_csv_{name}"), Some("EPSG:27700"), Some("EPSG:4326"), true)?;
    }

    // 3 version 11 plans
    for (simplify, tag) in [(false, "False"), (true, "True")] {
        let opts = ReadMatsimOptions {
            attributes_path: Some(format!("{src}/attributes_v11.xml")),
            version: 11,
            simplify_pt_trips: simplify,
            keep_non_selected: true,
            ..ReadMatsimOptions::default().household_key("hid")
        };
        let mut pop = read_matsim(&format!("{src}/plans_v11.xml"), &opts)?;
        dump(&mut text, &pop, &format!("v11 {tag}"));
        let rows: Vec<String> = pop
            .people()
            .map(|(hid, pid, p)| {
                let mut attrs: Vec<(String, String)> =
                    p.attributes.iter().map(|(k, v)| (k.to_string(), q(&v.to_text()))).collect();
                attrs.sort();
                tuple(vec![
                    q(hid),
                    q(pid),
                    list(attrs.into_iter().map(|(k, v)| tuple(vec![q(&k), format!("\"{v}\"")])).collect()),
                    p.plans_non_selected.len().to_string(),
                ])
            })
            .collect();
        writeln!(text, "{}", list(rows)).unwrap();
        to_csv(&pop, &format!("{out}/out_v11_{tag}"), Some("EPSG:27700"), Some("EPSG:4326"), true)?;
        let wopts = WriteMatsimOptions { keep_non_selected: true, ..Default::default() };
        write_matsim(&mut pop, &format!("{out}/v11_rt_{tag}.xml"), &wopts)?;
    }

    // 4 geometry sampler (shapefile and geojson)
    for f in ["zones.shp", "zones.geojson"] {
        let path = format!("{src}/{f}");
        let mut gs = GeometryRandomSampler::new(&path, "zone", "a", Some(3))?;
        let points: Vec<String> = ["a", "b", "c", "nowhere"]
            .iter()
            .map(|z| gs.sample_point(z, 1000).map(|p| q(&p.wkt())))
            .collect::<Result<_>>()?;
        writeln!(text, "## geometry sampler {f} {}", list(points)).unwrap();
        let mut gs = GeometryRandomSampler::new(&path, "zone", "c", Some(4))?;
        let points: Vec<String> = ["c", "b", "nowhere"]
            .iter()
            .map(|z| gs.sample_point(z, 1000).map(|p| q(&p.wkt())))
            .collect::<Result<_>>()?;
        writeln!(text, "{}", list(points)).unwrap();
    }

    // 5 tour planner with a threshold matrix
    let zones = GeoTable::read_file(&format!("{src}/zones.geojson"))?;
    let facilities = GeoTable::read_file(&format!("{src}/facilities.geojson"))?;
    let names = ["a", "b", "c"];
    let matrix = [[0.0, 10.0, 30.0], [10.0, 0.0, 15.0], [30.0, 15.0, 0.0]];
    // as the pandas frame: threshold_matrix.loc[origin][destination]
    let tm: IndexMap<String, IndexMap<String, f64>> = names
        .iter()
        .enumerate()
        .map(|(r, o)| (o.to_string(), names.iter().enumerate().map(|(c, d)| (d.to_string(), matrix[c][r])).collect()))
        .collect();
    for (seed, o_zone, limit) in [(31, "a", 12.0), (32, "b", 15.0), (33, "c", 20.0)] {
        let mut fs = FacilitySampler::new(
            &facilities,
            &zones,
            FacilitySamplerOptions {
                facility_id_field: Some("fid".into()),
                zone_id_field: Some("zone".into()),
                activities: Some(vec!["depot".into(), "delivery".into()]),
                seed: Some(13),
                ..Default::default()
            },
        )?;
        let d_dist: IndexMap<String, f64> =
            [("a", 0.2), ("b", 0.5), ("c", 0.3)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let mut agent = Person::new("truck").with_attribute("subpopulation", "lgv");
        let mut tp = TourPlanner::new(5, 6, 15, o_zone, d_dist, &mut fs, "depot", "delivery");
        tp.rng = Random::seeded((seed) as u64);
        tp.threshold_matrix = Some(tm.clone());
        tp.threshold_value = Some(limit);
        let (o_loc, d_zones, d_locs) = tp.sequence_stops()?;
        tp.apply(&mut agent, o_loc, &d_zones, &d_locs)?;
        writeln!(text, "## tour threshold {o_zone} {limit} {}", list(d_zones.iter().map(|z| q(z)).collect())).unwrap();
        for comp in &agent.plan.day {
            writeln!(text, "   {comp}").unwrap();
        }
    }

    // 6 more utility and scope expressions
    let cases = [
        (
            "np.exp(-0.02 * od['time', person.home.area]) * [1, 0.5] + (int(person.attributes['age']) > 20) * np.sqrt(zones['schools']) / 3 - abs(act.hours - 6) * 0.1",
            "act.act != 'home' and person.attributes['gender'] == 'f' or act.hours > 5 and not act.act in ['home', 'escort']",
        ),
        (
            "-(od['time', person.home.area] ** 0.5) / 2 + np.log(zones['jobs'] + 1) * (hh.attributes.get('cars', 0) >= 1) + [0.25, -0.25]",
            "act.act in ['work', 'education'] and person.attributes.get('missing', 'x') == 'x'",
        ),
    ];
    for (n, (u, scope)) in cases.iter().enumerate() {
        let mut pop = diary_pop()?;
        let mut m = ChoiceMNL::new(&mut pop, od.clone(), &zdf)?;
        m.set_seed((40 + n as i64) as u64);
        m.configure(u, scope)?;
        let sel = m.selections(&pop)?;
        writeln!(
            text,
            "## expressions {n} {} {} {}",
            list(sel.idxs().iter().map(|i| tuple(vec![i.hid.clone(), i.pid.clone(), i.seq.to_string()])).collect()),
            list(sel.selections.iter().map(|s| tuple(vec![q(&s.destination), q(&s.mode)])).collect()),
            list(sel.probabilities.iter().flatten().map(|v| q(&float_str(*v))).collect())
        )
        .unwrap();
    }

    // 7 random rescheduling
    let cfg = scoring_config_from_json(
        &serde_json::json!({"default": {"mUM": 10, "utilityOfLineSwitch": -1, "performing": 6, "waiting": -1, "waitingPt": -1, "lateArrival": -18, "earlyDeparture": -10,
      "work": {"typicalDuration": "08:00:00", "openingTime": "08:30:00", "closingTime": "17:00:00", "latestStartTime": "08:00:00", "earliestEndTime": "17:15:00", "minimalDuration": "10:00:00"},
      "home": {"typicalDuration": "12:00:00", "minimalDuration": "05:00:00"},
      "shop": {"typicalDuration": "00:30:00", "openingTime": "06:00:00", "closingTime": "20:00:00"},
      "education": {"typicalDuration": "06:00:00"}, "leisure": {"typicalDuration": "01:00:00"},
      "car": {"constant": -10, "dailyMonetaryConstant": -1, "dailyUtilityConstant": -1, "marginalUtilityOfDistance": -0.001, "marginalUtilityOfTravelling": -1, "monetaryDistanceRate": -0.0001},
      "walk": {"constant": -20, "marginalUtilityOfTravelling": -3}, "bus": {"marginalUtilityOfTravelling": -2, "constant": -1}, "bike": {}}}),
    )?;
    let scorer = CharyparNagelPlanScorer::new(cfg.clone());
    let people = read_matsim(&format!("{src}/plans_full.xml"), &ReadMatsimOptions::default().household_key("hid"))?;
    for (seed, hid, pid) in [(5, "A", "chris"), (6, "A", "fatema"), (7, "A", "chris")] {
        let mut rng = Random::seeded((seed) as u64);
        let plan = random_mutate_activity_durations(&people.households[hid].people[pid].plan, &mut rng);
        writeln!(
            text,
            "## mutated {seed} {}",
            list(
                plan.day
                    .iter()
                    .map(|c| tuple(vec![q(&c.start_time().datetime_str()), q(&c.end_time().datetime_str())]))
                    .collect()
            )
        )
        .unwrap();
        let (best, scores) = reschedule(&plan, &scorer, &cfg["default"], 5, 0.01, 300, &mut rng)?;
        writeln!(
            text,
            "## reschedule {seed} {} {}",
            list(scores.iter().map(|(n, s)| tuple(vec![n.to_string(), q(&float_str(*s))])).collect()),
            list(
                best.day
                    .iter()
                    .map(|c| tuple(vec![q(&c.start_time().datetime_str()), q(&c.end_time().datetime_str())]))
                    .collect()
            )
        )
        .unwrap();
    }
    std::fs::write(format!("{out}/extra_out.txt"), text)?;
    Ok(())
}
