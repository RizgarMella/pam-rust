//! Smoke tests for parts not covered by the Python parity tests.
use indexmap::IndexMap;
use pam::array::distance::{accuracy, cross_entropy};
use pam::optimise::random::reschedule;
use pam::planner::clustering::{ClusteringMethod, PlanClusters};
use pam::plot;
use pam::plot::plans::ActivityPlotOptions;
use pam::random::Random;
use pam::read::{ReadMatsimOptions, read_matsim};
use pam::samplers::attributes::{Distribution, bin_integer_transformer, discrete_joint_distribution_sampler};
use pam::scoring::{CharyparNagelPlanScorer, example_config};
use pam::value::Attributes;
use pam::write::{WriteMatsimOptions, write_matsim, write_population_csvs};
use pam::{Population, Value};

fn data(name: &str) -> String {
    format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))
}
fn full() -> Population {
    read_matsim(&data("plans_full.xml"), &ReadMatsimOptions::default().household_key("hid")).unwrap()
}
fn scratch(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("pam-smoke-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().to_string()
}

#[test]
fn gzip_round_trip() {
    let dir = scratch("gz");
    let mut pop = full();
    let path = format!("{dir}/plans.xml.gz");
    write_matsim(&mut pop, &path, &WriteMatsimOptions::default()).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..2], &[0x1f, 0x8b], "output is gzipped");
    let again = read_matsim(&path, &ReadMatsimOptions::default().household_key("hid")).unwrap();
    assert_eq!(again.stats(), pop.stats());
    assert!(again == pop);
}

#[test]
fn plots_are_well_formed_svg() {
    let pop = full();
    let person = &pop.households["A"].people["fatema"];
    let classes: Vec<String> = pop.activity_classes().into_iter().collect();
    let plans: Vec<&pam::Plan> = pop.plans().collect();
    let (legs, acts, leg_table, act_table) = plot::plot_population_comparisons(&[&pop, &pop], Some("home"));
    let svgs = [
        plot::plot_person(person, &ActivityPlotOptions::default()),
        plot::plot_household(&pop.households["A"], &ActivityPlotOptions::default()),
        plot::plot_activity_breakdown_area(&plans, &classes, true, true).unwrap(),
        plot::plot_activity_times(&pop),
        plot::plot_leg_times(&pop),
        legs,
        acts,
    ];
    for svg in &svgs {
        assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
        assert_eq!(svg.matches("<text").count(), svg.matches("</text>").count());
        assert!(!svg.contains("NaN"));
    }
    assert_eq!(leg_table.len(), 2);
    assert!(act_table.columns.contains(&"work".to_string()) && !act_table.columns.contains(&"home".to_string()));
    let dir = scratch("plots");
    plot::plans::write_travel_geojson(&pop, &format!("{dir}/travel.geojson"), Some("EPSG:27700"), Some("EPSG:4326"))
        .unwrap();
    let travel = pam::geom::GeoTable::read_file(&format!("{dir}/travel.geojson")).unwrap();
    assert_eq!(travel.len(), pop.stats().num_legs);
}

#[test]
fn attribute_samplers() {
    let mut features = Attributes::new();
    features.insert("age", Value::Int(34));
    features.insert("gender", Value::Str("female".into()));
    let bins = [((0, 17), "child"), ((17, 120), "adult")];
    assert_eq!(bin_integer_transformer(&features, "age", &bins, None).unwrap(), Some("adult"));
    assert!(bin_integer_transformer(&features, "missing", &bins, None).is_err());
    let dist = Distribution::from_json(&serde_json::json!({"adult": {"male": 0, "female": 1}})).unwrap();
    let mut mapped = features.clone();
    mapped.insert("age", Value::Str("adult".into()));
    let mut rng = Random::seeded(1);
    assert!(discrete_joint_distribution_sampler(&mapped, &["age", "gender"], &dist, true, &mut rng).unwrap());
    mapped.insert("gender", Value::Str("male".into()));
    assert!(!discrete_joint_distribution_sampler(&mapped, &["age", "gender"], &dist, true, &mut rng).unwrap());
    mapped.insert("age", Value::Str("child".into()));
    assert!(!discrete_joint_distribution_sampler(&mapped, &["age", "gender"], &dist, false, &mut rng).unwrap());
    assert!(discrete_joint_distribution_sampler(&mapped, &["age", "gender"], &dist, true, &mut rng).is_err());
}

#[test]
fn random_reschedule_never_gets_worse() {
    let pop = full();
    let plan = &pop.households["A"].people["chris"].plan;
    let scorer = CharyparNagelPlanScorer::new(example_config());
    let cnfg = &scorer.cnfg["default"];
    let mut rng = Random::seeded(1);
    let (best, scores) = reschedule(plan, &scorer, cnfg, 5, 0.01, 200, &mut rng).unwrap();
    assert!(best.valid_time_sequence());
    assert_eq!(best.len(), plan.len());
    let values: Vec<f64> = scores.values().copied().collect();
    assert!(values.windows(2).all(|w| w[1] > w[0]));
}

#[test]
fn spectral_clustering_labels_every_plan() {
    let pop = full();
    let mut clusters = PlanClusters::new(&pop);
    clusters.fit(2, ClusteringMethod::Spectral).unwrap();
    let labels = clusters.labels.clone().unwrap();
    assert_eq!(labels.len(), pop.len());
    assert!(labels.iter().all(|l| *l < 2));
    assert_eq!(clusters.get_cluster_sizes().unwrap().values().sum::<usize>(), pop.len());
    assert_eq!(clusters.get_closest_matches(0, 2).unwrap().len(), 2);
}

#[test]
fn array_distances() {
    let actual = vec![vec![1.0, 0.0], vec![0.0, 1.0]];
    let predicted = vec![vec![0.9, 0.1], vec![0.6, 0.4]];
    assert_eq!(accuracy(&actual, &predicted), 0.5);
    let expected = -((0.9f64).ln() + (0.4f64).ln()) / 2.0;
    assert!((cross_entropy(&actual, &predicted) - expected).abs() < 1e-12);
}

#[test]
fn population_csvs_and_version_11() {
    let dir = scratch("csvs");
    let mut pops = vec![full(), full()];
    pops[1].name = Some("second".into());
    write_population_csvs(&mut pops, &dir, None, None, false).unwrap();
    let summary = std::fs::read_to_string(format!("{dir}/populations.csv")).unwrap();
    assert_eq!(summary, "population_id,population_name\n0,0\n1,second\n");
    assert!(std::path::Path::new(&format!("{dir}/second/legs.csv")).exists());
    // version 11 plans carry no attributes of their own
    let v11 = read_matsim(&data("plans_full.xml"), &ReadMatsimOptions::default().version(11)).unwrap();
    assert_eq!(v11.len(), 4);
    assert!(v11.people().all(|(_, _, p)| p.attributes.is_empty()));
    let mut attrs: IndexMap<String, Attributes> = IndexMap::new();
    attrs.insert("x".into(), Attributes::new());
    assert!(read_matsim(&data("plans_full.xml"), &ReadMatsimOptions::default().version(10)).is_err());
}

#[test]
fn stringify_command_runs() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pam"))
        .args(["report", "stringify", &data("plans_full.xml"), "--bw", "-w", "48"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Key:") && text.contains("chris"));
    let row = text.lines().find(|l| l.starts_with("chris")).unwrap();
    assert_eq!(row.matches('▇').count(), 48);
}

#[test]
fn native_save_and_load_is_lossless() {
    let dir = scratch("store");
    let mut pop = read_matsim(
        &data("plans_full.xml"),
        &ReadMatsimOptions {
            all_vehicles_path: Some(data("vehicles.xml")),
            electric_vehicles_path: Some(data("evs.xml")),
            keep_non_selected: true,
            ..ReadMatsimOptions::default().household_key("hid")
        },
    )
    .unwrap();
    pop.name = Some("saved".into());
    for path in [format!("{dir}/pop.jsonl"), format!("{dir}/pop.jsonl.gz")] {
        pop.save(&path).unwrap();
        let mut again = Population::load(&path).unwrap();
        assert!(again == pop);
        // every field, not only what population equality looks at
        assert!(format!("{again:?}") == format!("{pop:?}"), "a field was lost in {path}");
        assert_eq!(again.name, pop.name);
        assert_eq!(again.stats(), pop.stats());
        // every output written from the reloaded population is identical
        let opts = WriteMatsimOptions {
            vehs_path: Some(format!("{dir}/v_b.xml")),
            evs_path: Some(format!("{dir}/e_b.xml")),
            keep_non_selected: true,
            ..Default::default()
        };
        write_matsim(&mut again, &format!("{dir}/b.xml"), &opts).unwrap();
        let opts = WriteMatsimOptions {
            vehs_path: Some(format!("{dir}/v_a.xml")),
            evs_path: Some(format!("{dir}/e_a.xml")),
            ..opts
        };
        write_matsim(&mut pop, &format!("{dir}/a.xml"), &opts).unwrap();
        for f in ["", "v_", "e_"] {
            let body = |name: &str| -> String {
                let text = std::fs::read_to_string(format!("{dir}/{f}{name}.xml")).unwrap();
                text.lines().filter(|l| !l.starts_with("<!--Created")).collect::<Vec<_>>().join("\n")
            };
            assert!(body("a") == body("b"), "{f} output differs after save and load");
        }
    }
    let hh = pop.households.values().next().unwrap();
    hh.save(&format!("{dir}/hh.json")).unwrap();
    assert!(&pam::store::load_household(&format!("{dir}/hh.json")).unwrap() == hh);
    let person = hh.people.values().next().unwrap();
    person.save(&format!("{dir}/p.json")).unwrap();
    assert!(&pam::store::load_person(&format!("{dir}/p.json")).unwrap() == person);
}

#[test]
fn extra_plots_render() {
    let pop = full();
    let people: Vec<(&str, &pam::Person)> = pop.people().map(|(h, _, p)| (h.as_str(), p)).collect();
    let n_legs: usize = people.iter().map(|(_, p)| p.legs().count()).sum();
    let html = plot::plot_travel_plans_html(people, "EPSG:27700", plot::ColourBy::Mode, None).unwrap();
    assert_eq!(html.matches("pid: ").count(), n_legs);
    assert!(html.contains("\"name\":\"car\""));
    assert!(!html.contains("__DATA__"));
    let svg = plot::plot_leg_duration(&[&pop]);
    assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
    assert!(plot::plot_activity_duration(&[&pop, &pop], Some("home")).contains("excl home"));
    let mut clusters = PlanClusters::new(&pop);
    clusters.fit(2, ClusteringMethod::Agglomerative(pam::planner::clustering::Linkage::Complete)).unwrap();
    let tiles = clusters.plot_plan_breakdowns_tiles(None).unwrap();
    assert_eq!(tiles.matches("Cluster ").count(), 2);
    assert!(clusters.plot_plan_breakdowns(Some(0), true, true).unwrap().contains("<polygon"));
}

#[test]
fn s2_cell_centres_match_s2sphere() {
    // (cell id, longitude, latitude) from the s2sphere Python package
    let cases: [(u64, f64, f64); 40] = [
        (13131156764646262351u64, 15.922521080759479, -46.64229634579582),
        (2251014918540099584u64, 37.41122084870243, -23.147978559634275),
        (1614869043391201795u64, 38.01583082276756, 14.391671011295953),
        (5711197706936909824u64, -11.076305141588886, 72.76943239058241),
        (12107349268123535349u64, 178.43214078038704, -47.28908890448087),
        (3295668500537802752u64, 121.12664580766216, -5.293913169828144),
        (3125638414191831721u64, 129.96795906962367, -18.310045309158713),
        (11644345505809730220u64, -125.41594452316829, -47.71788300095878),
        (4232361941095219285u64, 86.85066825941941, 4.126255467382241),
        (9115920580630196224u64, -156.94868233375547, 30.511240121301206),
        (5799164747781212457u64, -164.5959493014835, 81.43447887110533),
        (6760061370357514240u64, 116.31087409366226, 49.819205702275795),
        (2657072163498963293u64, 78.77661263765725, -4.850662223054916),
        (4944829985802797236u64, 77.08661406751604, 67.42867845897922),
        (2715543580273015473u64, 82.12535025976284, -13.005590305948102),
        (7228277401929646080u64, 166.45630866778862, 13.180387837346142),
        (5847033964874162265u64, -144.9164483960443, 67.4382655592306),
        (11774397082522877952u64, -101.88469868888177, -64.7975209618432),
        (2483079025837074023u64, 45.59338474441437, -11.363187737430879),
        (2100406751986712576u64, 2.609004319476514, -35.41725166580827),
        (1226658328019961885u64, 12.277110624497574, 13.176046874740441),
        (11114695863862034432u64, -96.3651570426858, -16.485324198437894),
        (7026411439290044309u64, 154.4204164349985, 32.392820285360514),
        (6477403168277528576u64, 176.75629305725425, 63.439316235842576),
        (4097080036921390781u64, 71.50171328983284, 34.81064186652285),
        (2038069366452387840u64, 15.035833422543856, -30.902470697029067),
        (4300673964099597485u64, 76.97412724679688, 12.30113563277986),
        (12430138594281127936u64, 119.3788568849625, -51.41958336012591),
        (11548351467623895909u64, -135.2034587657764, -41.458886709806194),
        (2503829419106238464u64, 49.953352426191714, -3.2028538142054606),
        (12556149999812250339u64, 108.21431569408614, -73.24377945818227),
        (11371012915017547776u64, -125.65328482242008, -16.030389223548617),
        (499559216997024875u64, -30.528970442774778, -12.968766456680175),
        (12771241774808895488u64, 37.79584205126098, -67.83273535010095),
        (12695353576536268117u64, 78.63857174423403, -81.00063667721115),
        (7681504890991935488u64, 136.98051028792509, -30.167202550783223),
        (7301614746139564529u64, 179.46322033742706, 0.9648265224103131),
        (8398526169506381824u64, -152.29061201222058, -33.8787170266787),
        (7333008752869271471u64, 161.60237751919155, 6.332914093265938),
        (5754562384802873344u64, -74.18694217696198, 83.87100726215984),
    ];
    for (id, lng, lat) in cases {
        let p = pam::Point::from_s2_cell(id);
        assert!((p.x - lng).abs() < 1e-9 && (p.y - lat).abs() < 1e-9, "{id}: {p:?} vs ({lng}, {lat})");
    }
}

#[test]
fn small_ports_behave() {
    use pam::planner::clustering::{calc_levenshtein_matrix, calc_levenshtein_matrix_parallel};
    use pam::samplers::tour::FrequencySampler;
    let pop = full();
    let encoded = PlanClusters::new(&pop).plans_encoded().unwrap();
    for cores in [2, 3, 16] {
        assert!(
            calc_levenshtein_matrix_parallel(&encoded, &encoded, cores) == calc_levenshtein_matrix(&encoded, &encoded)
        );
    }
    let sampler = FrequencySampler::new(vec!["a", "b", "c"], Some(vec![1.0, 5.0, 3.0]));
    let mut rng = Random::seeded(1);
    assert_eq!(sampler.threshold_sample(&[9.0, 2.0, 9.0], 5.0, &mut rng), Some("b"));
    assert_eq!(sampler.threshold_sample(&[9.0, 9.0, 9.0], 5.0, &mut rng), None);
    // validation of written plans against the MATSim definition
    let dir = scratch("dtd");
    let mut pop = full();
    let path = format!("{dir}/plans.xml.gz");
    write_matsim(&mut pop, &path, &WriteMatsimOptions::default()).unwrap();
    assert_eq!(pam::validate::validate_matsim_population(&path).unwrap(), pop.stats().num_people);
    assert_eq!(pam::validate::validate_matsim_population(&data("plans_full.xml")).unwrap(), pop.stats().num_people);
    std::fs::write(format!("{dir}/bad.xml"), "<population><person><plan/></person></population>").unwrap();
    assert!(pam::validate::validate_matsim_population(&format!("{dir}/bad.xml")).is_err());
    // travel table
    let (table, geoms) = plot::plans::build_travel_table(pop.people().map(|(h, _, p)| (h.as_str(), p))).unwrap();
    assert_eq!(geoms.len(), pop.people().map(|(_, _, p)| p.legs().count()).sum::<usize>());
    assert!(table.to_csv_string(None).unwrap().contains("mode,purp,seq"));
}

#[test]
fn facility_areas_save_and_load() {
    use pam::geom::GeoTable;
    use pam::samplers::facility::{FacilitySampler, FacilitySamplerOptions};
    let dir = scratch("areas");
    let zones = GeoTable::read_file(&data("zones.geojson")).unwrap();
    let facilities = GeoTable::read_file(&data("facilities.geojson")).unwrap();
    let opts = || FacilitySamplerOptions { zone_id_field: Some("zone".into()), seed: Some(5), ..Default::default() };
    let mut a = FacilitySampler::new(&facilities, &zones, opts()).unwrap();
    let path = format!("{dir}/areas.json");
    a.export_activity_areas(&path).unwrap();
    let empty = GeoTable { features: Vec::new() };
    let mut b = FacilitySampler::new(&empty, &zones, opts()).unwrap();
    b.load_activity_areas(&path).unwrap();
    assert_eq!(a.activities, b.activities);
    for zone in zones.ids(Some("zone")) {
        for act in a.activities.clone() {
            let x = a.sample_point(&zone, &act, None, None, None).unwrap();
            let y = b.sample_point(&zone, &act, None, None, None).unwrap();
            assert_eq!(x, y, "{zone} {act}");
        }
    }
}

#[test]
fn tour_validation_plots_render() {
    use pam::geom::GeoTable;
    use pam::plot::{TourMeasure, zone_geometries};
    use pam::samplers::tour::{PivotDistributionSampler, ValidateTourOD};
    let zones = GeoTable::read_file(&data("zones.geojson")).unwrap();
    let geoms = zone_geometries(&zones, Some("zone"));
    let trips: Vec<(String, String, String, String)> =
        [("a", "b"), ("a", "b"), ("a", "c"), ("b", "c"), ("a", "a"), ("c", "b")]
            .iter()
            .map(|(o, d)| (o.to_string(), d.to_string(), "depot".to_string(), "delivery".to_string()))
            .collect();
    let dist = |v: [f64; 3]| -> IndexMap<String, f64> {
        ["a", "b", "c"].iter().zip(v).map(|(k, v)| (k.to_string(), v)).collect()
    };
    let v = ValidateTourOD::new(
        &trips,
        &zones.ids(Some("zone")),
        &dist([0.6, 0.3, 0.1]),
        &dist([0.2, 0.5, 0.3]),
        "depot",
        "delivery",
    );
    let dir = std::env::var("PAM_PLOT_DIR").unwrap_or_else(|_| scratch("tourplots"));
    let maps = v.plot_validate_spatial_density(
        &geoms,
        "input",
        "trips",
        TourMeasure::DestinationDensity,
        TourMeasure::DestinationTrips,
    );
    let diff = v.plot_density_difference(&geoms, "origins", "destinations");
    let compare = v.plot_compare_density("origins", "destinations");
    let bins: Vec<i64> = (0..24).collect();
    let pivots: IndexMap<i64, f64> = [(7, 14.0), (8, 9.0), (14, 7.0), (17, 2.0), (21, 3.0)].into_iter().collect();
    let pivot = PivotDistributionSampler::new(&bins, &pivots, Some(100.0)).plot("demand", "hour", "trips");
    for (name, svg) in [("maps", &maps), ("diff", &diff), ("compare", &compare), ("pivot", &pivot)] {
        assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"), "{name}");
        std::fs::write(format!("{dir}/{name}.svg"), svg).unwrap();
    }
    assert_eq!(maps.matches("<path").count(), 2 * geoms.len());
    assert!(compare.contains("y = ") && pivot.contains("<polyline"));
}

/// A plans file with `copies` of the test households, each household's
/// people far apart in the file.
fn scattered_plans(path: &str, copies: usize) {
    let src = std::fs::read_to_string(data("plans_full.xml")).unwrap();
    let block = |name: &str| -> String {
        let start = src.find(&format!("<person id=\"{name}\">")).unwrap();
        let end = start + src[start..].find("</person>").unwrap() + "</person>".len();
        src[start..end].to_string()
    };
    let person = |name: &str, i: usize| -> String {
        block(name)
            .replace(&format!("id=\"{name}\""), &format!("id=\"{name}_{i}\""))
            .replace(">A<", &format!(">A{i}<"))
            .replace(">B<", &format!(">B{i}<"))
            .replace("chris_car", &format!("chris_car_{i}"))
    };
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<population>\n");
    for name in ["chris", "sarah", "nick"] {
        for i in 0..copies {
            out.push_str(&person(name, i));
            out.push('\n');
        }
    }
    for i in (0..copies).rev() {
        out.push_str(&person("fatema", i));
        out.push('\n');
    }
    out.push_str("</population>\n");
    std::fs::write(path, out).unwrap();
}

#[test]
fn scattered_households_are_regrouped_in_chunks() {
    use pam::stream::{regroup_households, scan};
    let dir = scratch("regroup");
    let input = format!("{dir}/scattered.xml");
    scattered_plans(&input, 40);
    let opts = ReadMatsimOptions { keep_non_selected: true, ..ReadMatsimOptions::default().household_key("hid") };
    assert!(!scan(std::slice::from_ref(&input), &opts).unwrap().streamable);
    let whole = read_matsim(&input, &opts).unwrap();
    let order =
        |p: &Population| -> Vec<(String, String)> { p.people().map(|(h, pid, _)| (h.clone(), pid.clone())).collect() };
    let mut outputs = Vec::new();
    // one chunk, a few chunks, and a chunk per household or so
    for (n, chunk_bytes) in [u64::MAX, 40_000, 1_000].into_iter().enumerate() {
        let out = format!("{dir}/regrouped-{n}.xml");
        let done = regroup_households(&input, &out, &opts, chunk_bytes, &dir).unwrap();
        assert_eq!((done.persons, done.households), (160, 120));
        assert!(if n == 0 { done.chunks == 1 } else { done.chunks > 1 }, "{} chunks", done.chunks);
        assert!(scan(std::slice::from_ref(&out), &opts).unwrap().streamable);
        let regrouped = read_matsim(&out, &opts).unwrap();
        assert_eq!(order(&regrouped), order(&whole), "household and person order as when read whole");
        assert!(regrouped == whole);
        outputs.push(std::fs::read(&out).unwrap());
    }
    assert!(outputs.windows(2).all(|w| w[0] == w[1]), "chunk size does not change the result");
    // no temporary files are left behind
    let left: Vec<String> =
        std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    assert_eq!(left.len(), 4, "{left:?}");
}

#[test]
fn commands_regroup_scattered_input_and_match_in_memory() {
    let dir = scratch("regroup-cli");
    let input = format!("{dir}/scattered.xml");
    scattered_plans(&input, 25);
    let boundary = data("boundary.geojson");
    let run = |sub: &str, args: &[&str], extra: &[&str]| -> String {
        let cwd = format!("{dir}/{sub}");
        std::fs::create_dir_all(&cwd).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pam"))
            .current_dir(&cwd)
            .args(args)
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success(), "pam {args:?} {extra:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let commands: Vec<Vec<&str>> = vec![
        vec!["report", "summary", &input, "--text", "-h", "hid", "-k", "subpopulation"],
        vec!["sample", &input, "sample", "-s", "2.5", "--seed", "7", "-h", "hid"],
        vec!["combine", &input, "-o", "combined.xml", "-f", "-h", "hid", "--keep_non_selected"],
        vec!["crop", &input, &boundary, "crop", "-h", "hid"],
    ];
    for args in &commands {
        let streamed = run("streamed", args, &["--regroup_chunk_mb", "1"]);
        let held = run("held", args, &["--in_memory"]);
        assert!(streamed == held, "{args:?}: printed output differs");
    }
    let body = |sub: &str, f: &str| -> String {
        let text = std::fs::read_to_string(format!("{dir}/{sub}/{f}")).unwrap();
        text.lines().filter(|l| !l.starts_with("<!--Created")).collect::<Vec<_>>().join("\n")
    };
    for f in ["sample/plans.xml", "combined.xml", "crop/plans.xml"] {
        assert!(body("streamed", f) == body("held", f), "{f} differs");
        assert!(body("streamed", f).matches("<person ").count() >= 25, "{f} has people");
    }
    // temporary files are cleaned up
    for sub in ["streamed", "streamed/sample", "streamed/crop"] {
        let hidden: Vec<String> = std::fs::read_dir(format!("{dir}/{sub}"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(hidden.is_empty(), "{sub}: {hidden:?}");
    }
}

#[test]
fn save_and_load_keeps_diary_populations_exactly() {
    use pam::read::{DiaryOptions, load_travel_diary_from_paths};
    let dir = scratch("store-diary");
    for (trips, opts) in [
        ("trips.csv", DiaryOptions::default()),
        ("trips_ft.csv", DiaryOptions { include_loc: true, trip_freq_as_person_freq: true, ..Default::default() }),
    ] {
        let pop = load_travel_diary_from_paths(&data(trips), Some(&data("persons.csv")), Some(&data("hhs.csv")), &opts)
            .unwrap();
        let path = format!("{dir}/{trips}.jsonl.gz");
        pop.save(&path).unwrap();
        let again = Population::load(&path).unwrap();
        // zones, weights, typed ids, household attributes and missing values all survive
        assert!(format!("{again:?}") == format!("{pop:?}"), "{trips}: a field was lost");
        again.save(&format!("{dir}/again.jsonl")).unwrap();
        pop.save(&format!("{dir}/first.jsonl")).unwrap();
        assert!(
            std::fs::read(format!("{dir}/again.jsonl")).unwrap()
                == std::fs::read(format!("{dir}/first.jsonl")).unwrap()
        );
    }
}

#[test]
fn outputs_are_complete_or_absent() {
    let dir = scratch("atomic");
    let pam = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_pam")).current_dir(&dir).args(args).output().unwrap()
    };
    // a file can be rewritten in place, even though it is streamed
    let plans = format!("{dir}/plans.xml");
    std::fs::copy(data("plans_full.xml"), &plans).unwrap();
    let out = pam(&["wipe-all-links", &plans, &plans]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let wiped = read_matsim(&plans, &ReadMatsimOptions::default().household_key("hid")).unwrap();
    assert_eq!(wiped.stats(), full().stats());
    assert!(wiped.people().all(|(_, _, p)| p.activities().all(|a| a.location.link.is_none())));

    // an input that fails part way leaves no output, and does not disturb an existing one
    let text = std::fs::read_to_string(data("plans_full.xml")).unwrap();
    let cut = text.find("<person id=\"sarah\">").unwrap();
    let broken = format!("{dir}/broken.xml");
    std::fs::write(&broken, format!("{}<person id=\"x\"><plan selected=\"yes\"><activity type=\"home\" x=\"oops\" y=\"1\"/></plan></person></population>", &text[..cut])).unwrap();
    let fresh = format!("{dir}/fresh.xml");
    let existing = format!("{dir}/existing.xml");
    std::fs::write(&existing, "keep me").unwrap();
    for target in [&fresh, &existing] {
        let out = pam(&["wipe-all-links", &broken, target]);
        assert!(!out.status.success());
    }
    assert!(!std::path::Path::new(&fresh).exists(), "no partial output is left");
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "keep me");
    // a truncated file is an error, not a short population
    let truncated = format!("{dir}/truncated.xml");
    std::fs::write(&truncated, &text[..cut + 200]).unwrap();
    let err = read_matsim(&truncated, &ReadMatsimOptions::default()).unwrap_err().to_string();
    assert!(err.contains("incomplete") || err.contains("xml"), "{err}");
    assert!(!pam(&["report", "summary", &truncated, "--text"]).status.success());
    // nothing temporary is left behind
    let hidden: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(hidden.is_empty(), "{hidden:?}");
}

/// A household id of 0 is an id like any other: the people who share it are
/// one household. Streaming gives the same answer as holding the population.
#[test]
fn household_id_zero_is_a_household() {
    let dir = scratch("typed-ids");
    let person = |pid: &str, hid: i64| {
        format!(
            "<person id=\"{pid}\"><attributes><attribute name=\"hid\" class=\"java.lang.Integer\">{hid}</attribute></attributes>\
             <plan selected=\"yes\"><activity type=\"home\" x=\"1\" y=\"2\" end_time=\"08:00:00\"/><leg mode=\"car\" trav_time=\"00:10:00\"/>\
             <activity type=\"work\" x=\"5\" y=\"6\"/></plan></person>\n"
        )
    };
    let text = format!(
        "<population>\n{}{}{}{}{}</population>\n",
        person("0", 0),
        person("1", 0),
        person("2", 1),
        person("3", 1),
        person("4", 2)
    );
    let plans = format!("{dir}/plans.xml");
    std::fs::write(&plans, text).unwrap();
    let opts = ReadMatsimOptions::default().household_key("hid");
    let pop = read_matsim(&plans, &opts).unwrap();
    let sizes: Vec<(String, usize)> = pop.households.values().map(|h| (h.hid.clone(), h.len())).collect();
    assert_eq!(sizes, vec![("0".into(), 2), ("1".into(), 2), ("2".into(), 1)]);
    assert_eq!(pop.get("2").map(|h| h.len()), Some(1));
    let found = pam::stream::scan(std::slice::from_ref(&plans), &opts).unwrap();
    assert!(found.streamable && found.households == 3);

    let run = |sub: &str, extra: &[&str]| -> String {
        let cwd = format!("{dir}/{sub}");
        std::fs::create_dir_all(&cwd).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pam"))
            .current_dir(&cwd)
            .args(["sample", &plans, "out", "-s", "2", "--seed", "3", "-h", "hid"])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = std::fs::read_to_string(format!("{cwd}/out/plans.xml")).unwrap();
        text.lines().filter(|l| !l.starts_with("<!--Created")).collect::<Vec<_>>().join("\n")
    };
    let (streamed, held) = (run("default", &[]), run("held", &["--in_memory"]));
    assert!(streamed == held, "sampling differs between the default and in-memory paths");
    // weight 1, sample 2: every household is copied twice, and no copy replaces another
    for pid in 0..5 {
        assert_eq!(held.matches(&format!("<person id=\"{pid}-")).count(), 2, "person {pid}");
    }
}

/// `pam chain` gives the same file as running its steps as separate commands.
#[test]
fn chain_equals_separate_commands() {
    let dir = scratch("chain");
    let data = format!("{}/tests/data", env!("CARGO_MANIFEST_DIR"));
    let (plans, boundary) = (format!("{data}/plans_full.xml"), format!("{data}/boundary.geojson"));
    let pam = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pam")).current_dir(&dir).args(args).output().unwrap();
        assert!(out.status.success(), "pam {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    pam(&["crop", &plans, &boundary, "cropped", "-h", "hid", "-b", "9000"]);
    pam(&["sample", "cropped/plans.xml", "sampled", "-s", "3", "--seed", "5", "-h", "hid"]);
    pam(&["wipe-all-links", "sampled/plans.xml", "separate.xml", "-h", "hid"]);
    pam(&[
        "chain",
        &plans,
        "chained.xml",
        "--crop_to",
        &boundary,
        "-b",
        "9000",
        "-s",
        "3",
        "--seed",
        "5",
        "--wipe_links",
    ]);
    let body = |name: &str| {
        let text = std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
        text.lines().filter(|l| !l.starts_with("<!--Created")).collect::<Vec<_>>().join("\n")
    };
    assert!(body("separate.xml").contains("<person "), "the steps left nobody to compare");
    assert!(body("separate.xml") == body("chained.xml"), "chain differs from the separate commands");
}

/// Any format converts to any other, and a round trip through the lossless
/// save format changes nothing.
#[test]
fn formats_convert_into_each_other() {
    let dir = scratch("convert");
    let data = format!("{}/tests/data", env!("CARGO_MANIFEST_DIR"));
    let pam = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pam")).current_dir(&dir).args(args).output().unwrap();
        assert!(out.status.success(), "pam {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let body = |name: &str| {
        let text = std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
        text.lines().filter(|l| !l.starts_with("<!--Created")).collect::<Vec<_>>().join("\n")
    };
    // a diary with point locations can become MATSim plans
    let trips = format!("{data}/trips_ft.csv");
    pam(&["convert", &trips, "diary.xml"]);
    // one placed only by zone cannot, but can be saved and written as tables
    let (zoned, persons, hhs) = (format!("{data}/trips.csv"), format!("{data}/persons.csv"), format!("{data}/hhs.csv"));
    pam(&["convert", &zoned, "zoned.jsonl", "--persons", &persons, "--households", &hhs]);
    pam(&["convert", "zoned.jsonl", "zoned_tables"]);
    assert!(std::path::Path::new(&format!("{dir}/zoned_tables/legs.csv")).exists());
    pam(&["convert", "diary.xml", "diary.jsonl.gz"]);
    pam(&["convert", "diary.jsonl.gz", "diary_again.xml"]);
    assert!(body("diary.xml").contains("<person "));
    assert!(body("diary.xml") == body("diary_again.xml"), "xml -> saved -> xml changed the plans");
    pam(&["convert", "diary.xml", "tables"]);
    for table in ["households.csv", "people.csv", "legs.csv", "activities.csv"] {
        assert!(std::path::Path::new(&format!("{dir}/tables/{table}")).exists(), "{table} missing");
    }
    let refused = std::process::Command::new(env!("CARGO_BIN_EXE_pam"))
        .current_dir(&dir)
        .args(["convert", "diary.xml", "plans.txt"])
        .output()
        .unwrap();
    assert!(!refused.status.success(), "an unknown format should be refused");
}

/// A run file gives the same result every time for a seed, applies its
/// steps, and refuses settings it does not know.
#[test]
fn run_files_are_repeatable_and_checked() {
    use pam::runfile::RunFile;
    let dir = scratch("runfile");
    let data = format!("{}/tests/data", env!("CARGO_MANIFEST_DIR"));
    let text = format!(
        r#"
seed = 7
[input]
path = '{data}/plans_full.xml'
[[step]]
kind = "policy"
policy = "remove_person_activities"
activities = ["work"]
probability = 1.0
[[step]]
kind = "sample"
size = 3.0
[output]
path = "out.xml"
[report]
summary = "summary.txt"
benchmarks = "bm"
by = [["purpose", "mode"]]
plots = "report.html"
"#
    );
    let run = RunFile::parse(&text).unwrap();
    let first = run.execute(std::path::Path::new(&dir)).unwrap();
    let plans = std::fs::read_to_string(format!("{dir}/out.xml")).unwrap();
    assert!(first.people > 0 && plans.contains("<person "));
    assert!(!plans.contains("type=\"work\""), "the policy should have removed every work activity");
    assert!(std::path::Path::new(&format!("{dir}/bm/by_purpose_mode.csv")).exists());
    let summary = std::fs::read_to_string(format!("{dir}/summary.txt")).unwrap();
    assert!(std::fs::read_to_string(format!("{dir}/report.html")).unwrap().contains("\"people\":"));
    let second = run.execute(std::path::Path::new(&dir)).unwrap();
    assert_eq!(first, second);
    assert_eq!(summary, std::fs::read_to_string(format!("{dir}/summary.txt")).unwrap());
    let body = |t: &str| t.lines().filter(|l| !l.starts_with("<!--Created")).collect::<Vec<_>>().join("\n");
    assert!(body(&plans) == body(&std::fs::read_to_string(format!("{dir}/out.xml")).unwrap()));

    let misspelt = text.replace("probability", "probabilty");
    assert!(RunFile::parse(&misspelt).is_err(), "an unknown setting should be refused");
    let unknown = text.replace("remove_person_activities", "ban_cars");
    assert!(RunFile::parse(&unknown).unwrap().execute(std::path::Path::new(&dir)).is_err());
}

/// The report page carries the numbers it draws, and they are the population's.
#[test]
fn report_page_counts_the_population() {
    use pam::plot::PlotReport;
    use pam::read::{ReadMatsimOptions, read_matsim};
    let path = format!("{}/tests/data/plans_full.xml", env!("CARGO_MANIFEST_DIR"));
    let population = read_matsim(&path, &ReadMatsimOptions::default().household_key("hid")).unwrap();
    let mut report = PlotReport::new("A </script> title", &path);
    for household in population.households.values() {
        report.add_household(household);
    }
    let data = report.data();
    let people = population.households.values().map(|h| h.len()).sum::<usize>() as u64;
    let legs: usize = population.people().map(|(_, _, p)| p.legs().count()).sum();
    assert_eq!(data["people"].as_u64(), Some(people));
    assert_eq!(data["trips"].as_u64(), Some(legs as u64));
    assert_eq!(
        data["durations"]["counts"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).sum::<u64>(),
        legs as u64
    );
    // at three in the morning everyone is somewhere, and nearly all at home
    let at_three: f64 =
        data["day"]["series"].as_array().unwrap().iter().map(|s| s["values"][12].as_f64().unwrap()).sum();
    assert_eq!(at_three, people as f64);
    let html = report.to_html();
    // the data sits in the page as JSON and cannot end its script element early
    let start = html.find("type=\"application/json\">").unwrap() + 24;
    let end = start + html[start..].find("</script>").unwrap();
    let embedded: serde_json::Value = serde_json::from_str(&html[start..end].replace("<\\/", "</")).unwrap();
    assert_eq!(embedded, data);
    assert!(!html.contains("/*DATA*/"));
}
