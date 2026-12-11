#![allow(dead_code)]
//! Generates the model reference output (see ref/gen4.py) for comparison
//! with the Python package: policies, scoring, samplers and planner.
use indexmap::IndexMap;
use pam::activity::PlanComponent;
use pam::array::decode::{DecodeOptions, one_hot_to_plan};
use pam::array::encode::{PlansToCategorical, plan_to_one_hot};
use pam::core::{LocationSampler, Population, SampleContext};
use pam::geom::GeoTable;
use pam::operations::cropping::simplify_external_plans;
use pam::optimise::grid::grid_search;
use pam::planner::choice_location::{ApplyModeTo, ChoiceMNL, DiscretionaryTrips, Scope, Utility};
use pam::planner::clustering::{ClusteringMethod, Linkage, PlanClusters};
use pam::planner::encoder::PlanOneHotEncoder;
use pam::planner::ipf;
use pam::planner::od::{OD, ODMatrix};
use pam::planner::zones::Zones;
use pam::policy::*;
use pam::random::Random;
use pam::read::{DiaryOptions, ReadMatsimOptions, load_travel_diary_from_paths, read_matsim};
use pam::samplers::facility::{FacilitySampler, FacilitySamplerOptions};
use pam::samplers::population as popsampler;
use pam::samplers::spatial::RandomPointSampler;
use pam::samplers::time::apply_jitter_to_plan;
use pam::samplers::tour::{PivotDistributionSampler, TourPlanner};
use pam::scoring::{CharyparNagelPlanScorer, PlanScorer, scoring_config_from_json};
use pam::text::float_str;
use pam::{Delta, Person, Point, Result, Value};
use std::fmt::Write as _;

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

pub fn q(s: &str) -> String {
    format!("'{s}'")
}
pub fn list(items: Vec<String>) -> String {
    format!("[{}]", items.join(", "))
}
pub fn tuple(items: Vec<String>) -> String {
    format!("({})", items.join(", "))
}
pub fn opt(s: Option<&str>) -> String {
    s.map(|x| x.to_string()).unwrap_or_else(|| "None".into())
}

pub fn dump(out: &mut String, pop: &Population, tag: &str) {
    writeln!(out, "## {tag}").unwrap();
    for (hid, pid, p) in pop.people() {
        writeln!(out, "{hid} {pid} {}", p.freq().map(|f| f.to_text()).unwrap_or_else(|| "None".into())).unwrap();
        for c in &p.plan.day {
            let (mode, purp) = match c {
                PlanComponent::Leg(l) => (opt(l.mode.as_deref()), opt(l.purp.as_deref())),
                _ => ("None".to_string(), "None".to_string()),
            };
            writeln!(out, "   {} {mode} {purp} {c}", c.act()).unwrap();
        }
    }
}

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
    let located_pop = || -> Result<Population> {
        let mut pop = diary_pop()?;
        pop.sample_locs(&mut GridSampler(0), None, "escort_", true)?;
        Ok(pop)
    };
    let full = || read_matsim(&format!("{src}/plans_full.xml"), &ReadMatsimOptions::default().household_key("hid"));

    // 1 policies
    type Mk = Box<dyn Fn() -> Result<Box<dyn Policy>>>;
    let pols: Vec<(&str, Mk)> = vec![
        ("a", Box::new(|| Ok(Box::new(RemovePersonActivities(&["work"], 0.5, None)?) as Box<dyn Policy>))),
        ("b", Box::new(|| Ok(Box::new(HouseholdQuarantined::new(0.5)) as Box<dyn Policy>))),
        ("c", Box::new(|| Ok(Box::new(PersonStayAtHome::new(0.3)?) as Box<dyn Policy>))),
        ("d", Box::new(|| Ok(Box::new(MovePersonActivitiesToHome(&["shop", "work"], 0.9, None)?) as Box<dyn Policy>))),
        (
            "e",
            Box::new(|| {
                Ok(Box::new(RemoveIndividualActivities(
                    &["shop", "work", "education"],
                    SamplingProbability::activity(&["shop", "work", "education"], 0.6)?,
                    None,
                )?) as Box<dyn Policy>)
            }),
        ),
        (
            "f",
            Box::new(|| {
                let filter = PersonAttributeFilter::new(How::All)
                    .with_condition("gender", |v| matches!(v, Value::Str(s) if s == "f"));
                Ok(Box::new(RemoveHouseholdActivities(
                    &["education", "work"],
                    vec![SamplingProbability::person(0.9)?, SamplingProbability::simple(0.9)?],
                    Some(filter),
                )?) as Box<dyn Policy>)
            }),
        ),
        (
            "h",
            Box::new(|| {
                Ok(Box::new(RemoveIndividualActivities(&["shop", "work", "visit", "education"], 0.5, None)?)
                    as Box<dyn Policy>)
            }),
        ),
    ];
    for (tag, mk) in &pols {
        for seed in [1, 2] {
            let mut rng = Random::seeded((seed) as u64);
            let mut pop = located_pop()?;
            let policy = mk()?;
            apply_policies(&mut pop, &[policy.as_ref()], &mut rng)?;
            dump(&mut text, &pop, &format!("policy {tag} {seed}"));
        }
    }
    let mut rng = Random::seeded(11_u64);
    let mut pop = located_pop()?;
    let plan0 = pop["0"].people["0"].plan.clone();
    pop["0"].people["1"].plan = plan0;
    let policy = ReduceSharedHouseholdActivities(&["work", "shop"], 1.0, None)?;
    apply_policies(&mut pop, &[&policy], &mut rng)?;
    dump(&mut text, &pop, "policy shared");
    let mut pop = located_pop()?;
    pop["0"].people["0"].plan.mode_shift(1, "walk", None, true);
    dump(&mut text, &pop, "mode_shift");

    // 2 scoring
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
    let c = &cfg["default"];
    writeln!(text, "## scoring").unwrap();
    let int_like = |x: f64| if x == 0.0 { "0".to_string() } else { float_str(x) };
    for (_, pid, p) in full()?.people() {
        writeln!(
            text,
            "{pid} {} {} {} {} {}",
            float_str(scorer.score_plan(&p.plan, c, None)?),
            float_str(scorer.score_plan_activities(&p.plan, c)?),
            if p.num_legs() == 0 { "0".to_string() } else { float_str(scorer.score_plan_legs(&p.plan, c)?) },
            int_like(scorer.score_pt_interchanges(&p.plan, c)),
            float_str(scorer.score_plan(&p.plan, c, Some(-2.5))?)
        )
        .unwrap();
        for comp in &p.plan.day {
            match comp {
                PlanComponent::Leg(l) => writeln!(text, "  leg {}", float_str(scorer.score_leg(l, c)?)).unwrap(),
                PlanComponent::Activity(a) if a.act_str() != "pt interaction" => writeln!(
                    text,
                    "  act {} {}",
                    float_str(scorer.score_activity(a, c)?),
                    float_str(scorer.too_short_score(a, c)?)
                )
                .unwrap(),
                _ => {}
            }
        }
    }

    // 3 jitter
    let mut rng = Random::seeded(3_u64);
    let mut pop = full()?;
    for p in pop.people_mut() {
        apply_jitter_to_plan(&mut p.plan, Delta::from_minutes(30), Delta::from_minutes(5), &mut rng)?;
    }
    dump(&mut text, &pop, "jitter");

    // 4 sampler
    let freqs =
        |s: &Population| list(s.people().map(|(_, _, p)| p.freq().map(|f| f.to_text()).unwrap_or_default()).collect());
    let s = popsampler::sample(&full()?, 0.37, &mut Random::seeded(4_u64), false)?;
    writeln!(text, "## sample {} {}", list(s.households.keys().map(|k| q(k)).collect()), freqs(&s)).unwrap();
    let weighted =
        read_matsim(&format!("{src}/plans_full.xml"), &ReadMatsimOptions::default().household_key("hid").weight(7))?;
    let s = popsampler::sample(&weighted, 0.37, &mut Random::seeded(5_u64), false)?;
    writeln!(text, "## sample {} {}", list(s.households.keys().map(|k| q(k)).collect()), freqs(&s)).unwrap();

    // 5 facility sampler
    let zones = GeoTable::read_file(&format!("{src}/zones.geojson"))?;
    let facilities = GeoTable::read_file(&format!("{src}/facilities.geojson"))?;
    let acts: Vec<String> = ["home", "work", "shop", "education", "visit"].iter().map(|s| s.to_string()).collect();
    let fopts = |seed: Option<u64>| FacilitySamplerOptions {
        facility_id_field: Some("fid".into()),
        zone_id_field: Some("zone".into()),
        activities: Some(acts.clone()),
        seed,
        ..Default::default()
    };
    let mut fs = FacilitySampler::new(&facilities, &zones, fopts(Some(5)))?;
    let mut pop = diary_pop()?;
    pop.sample_locs(&mut fs, None, "escort_", true)?;
    dump(&mut text, &pop, "facility simple");
    fs.write_facilities_xml(&format!("{}/facilities_out/fac.xml", out), Some("c"), Some("EPSG:27700"))?;
    let mut o = fopts(Some(6));
    o.weight_on = Some("floorspace".into());
    o.max_walk = Some(400.0);
    let mut fs = FacilitySampler::new(&facilities, &zones, o)?;
    let mut pop = diary_pop()?;
    pop.sample_locs_complex(&mut fs, None, "escort_")?;
    dump(&mut text, &pop, "facility weighted");
    let mut rs = RandomPointSampler::new(&zones, Some("zone"), 100, true, Some(8));
    let pts: Vec<String> =
        ["a", "b", "c", "a"].iter().map(|z| q(&rs.sample_point(z).unwrap().unwrap().wkt())).collect();
    writeln!(text, "## random points {}", list(pts)).unwrap();
    let mut rs = RandomPointSampler::new(&zones, Some("zone"), 100, true, Some(9));
    let pts: Vec<String> = ["a", "b", "c", "c", "c"]
        .iter()
        .map(|z| {
            let p = rs.sample_point(z).unwrap().unwrap();
            tuple(vec![q(&float_str(p.x)), q(&float_str(p.y))])
        })
        .collect();
    writeln!(text, "## random points unseeded {}", list(pts)).unwrap();

    // 6 ipf
    let columns: Vec<String> =
        ["gender|m", "gender|f", "subpopulation|rich", "subpopulation|poor"].iter().map(|s| s.to_string()).collect();
    let mut zone_data: IndexMap<String, Vec<f64>> = IndexMap::new();
    zone_data.insert("a".into(), vec![3.0, 4.0, 2.0, 5.0]);
    zone_data.insert("b".into(), vec![5.0, 6.0, 7.0, 4.0]);
    let (enc, dist) = ipf::generate_joint_distributions(&columns, &zone_data, 0.001, 1000)?;
    let enc_s: Vec<String> =
        enc.iter().map(|(k, v)| format!("{}: {}", q(k), list(v.iter().map(|x| q(x)).collect()))).collect();
    let dist_s: Vec<String> = dist
        .iter()
        .map(|(k, v)| {
            let rows: Vec<String> = v
                .iter()
                .copied()
                .collect::<Vec<f64>>()
                .chunks(v.shape()[1])
                .map(|r| list(r.iter().map(|x| format!("{}", *x as i64)).collect()))
                .collect();
            format!("{}: {}", q(k), list(rows))
        })
        .collect();
    writeln!(text, "## ipf {{{}}} {{{}}}", enc_s.join(", "), dist_s.join(", ")).unwrap();
    let x = ipf::array(&[3, 3], vec![1.0, 2.0, 1.0, 3.0, 5.0, 5.0, 6.0, 2.0, 2.0])?;
    let fitted = ipf::ipf(&x, &[vec![20.0, 18.0, 22.0], vec![18.0, 16.0, 26.0]], 0.001, 20);
    writeln!(text, "{}", list(fitted.iter().map(|v| q(&float_str(*v))).collect())).unwrap();
    let mut rng = Random::seeded(6_u64);
    let g = ipf::generate_population(&diary_pop()?, &columns, &zone_data, 0.001, 1000, &mut rng)?;
    let rows: Vec<String> = g
        .people()
        .map(|(hid, _, p)| {
            tuple(vec![q(hid), q(&p.attributes["hzone"].to_text()), q(&p.attributes["gender"].to_text())])
        })
        .collect();
    writeln!(text, "{}", list(rows)).unwrap();

    // 7 choice
    let zl: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
    let tcar = vec![vec![5.0, 20.0, 40.0], vec![20.0, 5.0, 25.0], vec![40.0, 25.0, 5.0]];
    let scale = |m: &Vec<Vec<f64>>, f: f64, add: f64| -> Vec<Vec<f64>> {
        m.iter().map(|r| r.iter().map(|x| x * f + add).collect()).collect()
    };
    let mat = |var: &str, mode: &str, m: Vec<Vec<f64>>| ODMatrix {
        var: var.into(),
        mode: mode.into(),
        origin_zones: zl.clone(),
        destination_zones: zl.clone(),
        matrix: m,
    };
    let od = OD::from_matrices(&[mat("time", "car", tcar.clone()), mat("time", "bus", scale(&tcar, 1.6, 5.0))])?;
    let mut zdata = IndexMap::new();
    zdata.insert("jobs".to_string(), vec![100.0, 400.0, 50.0]);
    zdata.insert("schools".to_string(), vec![3.0, 1.0, 2.0]);
    let zdf = Zones::new(zl.clone(), zdata)?;
    let mut pop = diary_pop()?;
    let mut m = ChoiceMNL::new(&mut pop, od.clone(), &zdf)?;
    m.set_seed(7_u64);
    m.configure(
        "[0, -1] + [0, 2] * (person.subpopulation == \"poor\") + [-0.05, -0.07] * od.time(from: person.home.area) + 0.4 * ln(zones.jobs)",
        "activity.type == \"work\"",
    )?;
    {
        let sel = m.selections(&pop)?;
        writeln!(
            text,
            "## choice {} {} {}",
            list(sel.selections.iter().map(|s| tuple(vec![q(&s.destination), q(&s.mode)])).collect()),
            list(sel.probabilities[0].iter().map(|v| q(&float_str(*v))).collect()),
            list(sel.expected_choice_totals().iter().map(|v| q(&float_str(*v))).collect())
        )
        .unwrap();
    }
    m.apply(&mut pop, true, true, true, ApplyModeTo::Chain)?;
    dump(&mut text, &pop, "choice applied");
    let mut pop = diary_pop()?;
    let mut m = ChoiceMNL::new(&mut pop, od.clone(), &zdf)?;
    m.set_seed(17_u64);
    m.set_utility(Utility::mode_exprs(&[
        ("car", "-0.05 * od.time(from: person.home.area, by: mode) + 0.4 * ln(zones.schools)"),
        ("bus", "-1 - 0.07 * od.time(from: person.home.area, by: mode) + (activity.type == \"education\") * 2"),
    ])?);
    m.set_scope(Scope::expr("activity.type in [\"education\", \"shop\", \"visit\"]")?);
    m.apply(&mut pop, true, true, false, ApplyModeTo::PreviousLeg)?;
    dump(&mut text, &pop, "choice applied modes");

    // 8 discretionary
    let probs = vec![vec![0.2, 0.5, 0.3], vec![0.6, 0.1, 0.3], vec![0.3, 0.3, 0.4]];
    let zeros = vec![vec![0.0; 3]; 3];
    let mut mats = vec![
        mat("time", "car", tcar.clone()),
        mat("time", "bus", scale(&tcar, 1.6, 5.0)),
        mat("time", "walk", scale(&tcar, 4.0, 0.0)),
        mat("time", "bike", scale(&tcar, 2.0, 0.0)),
    ];
    for mode in ["car", "bus", "walk", "bike"] {
        mats.push(mat("od_probs", mode, probs.clone()));
    }
    for mode in ["car", "bus", "walk", "bike"] {
        mats.push(mat("avail", mode, zeros.clone()));
    }
    let od2 = OD::from_matrices(&mats)?;
    for seed in [8, 9, 10] {
        let mut rng = Random::seeded((seed) as u64);
        let mut pop = diary_pop()?;
        for p in pop.people_mut() {
            DiscretionaryTrips::new(&mut p.plan, &od2).update_plan(&mut rng)?;
        }
        dump(&mut text, &pop, &format!("discretionary {seed}"));
    }

    // 9 clustering
    let mut pop = full()?;
    pop.extend(&diary_pop()?);
    let mut pc = PlanClusters::new(&pop);
    let d = pc.distances()?.clone();
    let round12 = |x: f64| (x * 1e12).round() / 1e12;
    writeln!(text, "## clustering {}", list(d.iter().flatten().map(|x| q(&float_str(round12(*x)))).collect())).unwrap();
    for (name, link) in [("complete", Linkage::Complete), ("average", Linkage::Average), ("single", Linkage::Single)] {
        pc.fit(3, ClusteringMethod::Agglomerative(link))?;
        let labels = pc.labels.clone().unwrap();
        let mut part: Vec<Vec<usize>> = Vec::new();
        for k in 0..3 {
            let members: Vec<usize> = (0..labels.len()).filter(|i| labels[*i] == k).collect();
            if !members.is_empty() {
                part.push(members);
            }
        }
        part.sort();
        writeln!(
            text,
            "{name} {}",
            list(part.iter().map(|p| list(p.iter().map(|i| i.to_string()).collect())).collect())
        )
        .unwrap();
    }

    // 10 encoders
    let fpop = full()?;
    let pl = &fpop.households["A"].people["fatema"].plan;
    let labels: Vec<String> = ["home", "work", "shop", "pt interaction"].iter().map(|s| s.to_string()).collect();
    let ohe = PlanOneHotEncoder::new(&labels);
    let e = ohe.encode(pl)?;
    let mut sums: Vec<usize> = e.iter().map(|r| r.iter().filter(|x| **x).count()).collect();
    sums.sort();
    writeln!(text, "## encoders ({}, {}) {}", e.len(), e[0].len(), list(sums.iter().map(|s| s.to_string()).collect()))
        .unwrap();
    let dec = ohe.decode(&e)?;
    writeln!(
        text,
        "{}",
        list(
            dec.day
                .iter()
                .map(|c| tuple(vec![q(c.act()), q(&c.start_time().datetime_str()), q(&c.end_time().datetime_str())]))
                .collect()
        )
    )
    .unwrap();
    let mapping: IndexMap<String, usize> =
        [("home", 0), ("work", 1), ("shop", 2), ("travel", 3), ("pt interaction", 4)]
            .iter()
            .map(|(k, v)| (k.to_string(), *v))
            .collect();
    let oh = plan_to_one_hot(pl, &mapping, 1800, 86400)?;
    let col_sums: Vec<String> = (0..5).map(|c| float_str(oh.iter().map(|r| r[c]).sum())).collect();
    let argmax: Vec<String> = oh
        .iter()
        .map(|r| {
            let mut best = 0;
            for (i, v) in r.iter().enumerate() {
                if *v > r[best] {
                    best = i;
                }
            }
            best.to_string()
        })
        .collect();
    writeln!(text, "({}, {}) {} {}", oh.len(), oh[0].len(), list(col_sums), list(argmax)).unwrap();
    let mut ptc = PlansToCategorical::new(600, 86400);
    let enc = ptc.encode(pl);
    let idx: Vec<String> = ptc.act_to_index.iter().map(|(k, v)| format!("{}: {v}", q(k))).collect();
    writeln!(text, "{} {{{}}}", list(enc.iter().map(|x| x.to_string()).collect()), idx.join(", ")).unwrap();
    let mut arr = vec![vec![0.0; 3]; 24];
    for (i, row) in arr.iter_mut().enumerate() {
        let k = if !(7..18).contains(&i) {
            0
        } else if i == 7 || i == 17 {
            2
        } else {
            1
        };
        row[k] = 1.0;
    }
    let dmap: IndexMap<usize, String> =
        [(0, "home"), (1, "work"), (2, "travel")].iter().map(|(k, v)| (*k, v.to_string())).collect();
    let dp = one_hot_to_plan(&arr, &dmap, &DecodeOptions::default())?;
    let rows: Vec<String> = dp
        .day
        .iter()
        .map(|c| {
            let mode = match c {
                PlanComponent::Leg(l) => q(l.mode_str()),
                _ => "None".to_string(),
            };
            tuple(vec![q(c.act()), mode, q(&c.start_time().datetime_str()), q(&c.end_time().datetime_str())])
        })
        .collect();
    writeln!(text, "{}", list(rows)).unwrap();

    // 11 grid search
    let plan = fpop.households["A"].people["chris"].plan.clone();
    let (best, score) = grid_search(&plan, &scorer, c, 3600)?;
    writeln!(
        text,
        "## grid {} {}",
        float_str(score),
        list(
            best.day
                .iter()
                .map(|c| tuple(vec![q(&c.start_time().datetime_str()), q(&c.end_time().datetime_str())]))
                .collect()
        )
    )
    .unwrap();

    // 12 tour
    let mut rng = Random::seeded(12_u64);
    let tour_acts: Vec<String> = ["depot", "delivery"].iter().map(|s| s.to_string()).collect();
    let mut fs = FacilitySampler::new(
        &facilities,
        &zones,
        FacilitySamplerOptions {
            facility_id_field: Some("fid".into()),
            zone_id_field: Some("zone".into()),
            activities: Some(tour_acts),
            seed: Some(13),
            ..Default::default()
        },
    )?;
    let d_dist: IndexMap<String, f64> =
        [("a", 0.2), ("b", 0.5), ("c", 0.3)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
    let mut agent = Person::new("truck").with_attribute("subpopulation", "lgv");
    let mut tp = TourPlanner::new(4, 7, 30, "a", d_dist, &mut fs, "depot", "delivery");
    tp.rng = Random::seeded(12_u64);
    let (o_loc, d_zones, d_locs) = tp.sequence_stops()?;
    tp.apply(&mut agent, o_loc, &d_zones, &d_locs)?;
    writeln!(text, "## tour {}", list(d_zones.iter().map(|z| q(z)).collect())).unwrap();
    for comp in &agent.plan.day {
        writeln!(text, "   {comp}").unwrap();
    }
    let bins: Vec<i64> = (0..24).collect();
    let pivots: IndexMap<i64, f64> = [(7, 14.0), (8, 9.0), (14, 7.0), (17, 2.0), (21, 3.0)].into_iter().collect();
    let pv = PivotDistributionSampler::new(&bins, &pivots, Some(100.0));
    writeln!(
        text,
        "{} {}",
        list(pv.demand.values().map(|v| q(&float_str(*v))).collect()),
        list((0..5).map(|_| pv.sample(&mut rng).to_string()).collect())
    )
    .unwrap();

    // 14 cropping
    let boundary = GeoTable::read_file(&format!("{src}/boundary.geojson"))?.dissolve();
    for (snap, ren) in [(false, true), (true, true)] {
        let mut pop = full()?;
        for p in pop.people_mut() {
            simplify_external_plans(&mut p.plan, &boundary, snap, ren);
        }
        dump(&mut text, &pop, &format!("cropped snap={}", if snap { "True" } else { "False" }));
    }
    std::fs::write(format!("{out}/model_out.txt"), text)?;
    Ok(())
}
