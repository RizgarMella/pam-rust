//! Robustness: damaged or odd inputs must give an error (or a result),
//! never a panic. Inputs are made by randomly damaging the test files
//! (seeded, so runs repeat).
use pam::Population;
use pam::geom::GeoTable;
use pam::operations::cropping::simplify_population;
use pam::plot::plans::ActivityPlotOptions;
use pam::random::Random;
use pam::read::{DiaryOptions, ReadMatsimOptions, load_travel_diary_from_paths, read_matsim};
use pam::report::benchmarks::benchmarks;
use pam::report::summary::plain_summary;
use pam::write::{WriteMatsimOptions, to_csv, write_matsim, write_od_matrices};
use std::panic::{AssertUnwindSafe, catch_unwind};

fn data(name: &str) -> String {
    format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))
}
fn scratch(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("pam-robust-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().to_string()
}

/// A small repeatable random number generator.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Values that tend to break parsers, swapped in for quoted or numeric text.
const NASTY: [&str; 16] = [
    "",
    "0",
    "-1",
    "NaN",
    "inf",
    "-inf",
    "1e400",
    "99:99:99",
    "24:00:00",
    "-00:10:00",
    "abc",
    " ",
    "999999999999999999999",
    "0.0",
    "é",
    "None",
];

fn damage(text: &str, rng: &mut Lcg) -> String {
    let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
    for _ in 0..1 + rng.below(3) {
        if lines.is_empty() {
            break;
        }
        let i = rng.below(lines.len());
        match rng.below(7) {
            0 => {
                lines.remove(i);
            }
            1 => {
                let copy = lines[i].clone();
                lines.insert(i, copy);
            }
            2 => {
                let j = rng.below(lines.len());
                lines.swap(i, j);
            }
            3 => {
                // replace one quoted value or csv field
                let line = lines[i].clone();
                let sep = if line.contains('"') { '"' } else { ',' };
                let mut parts: Vec<String> = line.split(sep).map(|p| p.to_string()).collect();
                if parts.len() > 1 {
                    let k = if sep == '"' { 1 + 2 * rng.below(parts.len() / 2) } else { rng.below(parts.len()) };
                    if k < parts.len() {
                        parts[k] = NASTY[rng.below(NASTY.len())].to_string();
                    }
                }
                lines[i] = parts.join(&sep.to_string());
            }
            4 => {
                let cut = rng.below(lines[i].len() + 1);
                let cut = (0..=cut).rev().find(|c| lines[i].is_char_boundary(*c)).unwrap_or(0);
                lines[i].truncate(cut);
            }
            5 => lines.truncate(i),
            _ => {
                // replace element text
                if let (Some(a), Some(b)) = (lines[i].find('>'), lines[i].rfind("</"))
                    && a < b
                {
                    lines[i].replace_range(a + 1..b, NASTY[rng.below(NASTY.len())]);
                }
            }
        }
    }
    lines.join("\n")
}

/// Run everything a population is usually put through.
fn exercise(mut pop: Population, dir: &str, boundary: &geo::MultiPolygon<f64>) {
    let _ = pop.stats();
    let _ = pop.validate();
    let _ = plain_summary(&pop, Some("subpopulation"));
    let _ = plain_summary(&pop, None);
    let _ = benchmarks(&pop);
    let _ = pop.trips_df();
    let _ = pop.legs_df();
    let _ = to_csv(&pop, &format!("{dir}/csv"), Some("EPSG:27700"), Some("EPSG:4326"), true);
    let _ = write_od_matrices(&pop, &format!("{dir}/od"), None);
    let people: Vec<&pam::Person> = pop.people().map(|(_, _, p)| p).collect();
    let _ = pam::plot::plot_persons(&people, &ActivityPlotOptions::default());
    let _ = pam::plot::plot_activity_times(&pop);
    let _ = pam::plot::plot_leg_times(&pop);
    let _ = pop.save(&format!("{dir}/saved.jsonl")).and_then(|_| Population::load(&format!("{dir}/saved.jsonl")));
    let mut copy = pop.clone();
    let mut rng = Random::seeded(1_u64);
    let _ = pam::samplers::population::sample(&copy, 1.5, &mut rng, false);
    let _ = pam::policy::apply_policies(
        &mut copy,
        &[
            &pam::policy::RemovePersonActivities(&["work"], 0.5, None).unwrap(),
            &pam::policy::HouseholdQuarantined::new(0.5),
        ],
        &mut rng,
    );
    simplify_population(&mut copy, boundary, true, true);
    let _ = write_matsim(&mut copy, &format!("{dir}/cropped.xml"), &WriteMatsimOptions::default());
    pop.fix_plans(true, true, true);
    let _ = write_matsim(
        &mut pop,
        &format!("{dir}/out.xml"),
        &WriteMatsimOptions { keep_non_selected: true, ..Default::default() },
    );
}

fn check(what: &str, n: usize, input: &str, f: impl FnOnce()) {
    // record where a panic happened (the tests run side by side, so the
    // hook is set once and reports through a thread local)
    static HOOK: std::sync::Once = std::sync::Once::new();
    thread_local!(static WHERE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
    HOOK.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
            WHERE.with(|w| *w.borrow_mut() = at);
        }));
    });
    if let Err(e) = catch_unwind(AssertUnwindSafe(f)) {
        let msg = e
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        let keep = format!("{}/pam-panic-{what}-{n}", std::env::temp_dir().display());
        let at = WHERE.with(|w| w.borrow().clone());
        let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
        let entry = found.entry(at).or_insert_with(|| (0, format!("{msg} (input kept at {keep})")));
        entry.0 += 1;
        if entry.0 == 1 {
            let _ = std::fs::copy(input, &keep);
        }
    }
}

/// Panic sites found: where, how often, and one example.
static FOUND: std::sync::Mutex<std::collections::BTreeMap<String, (usize, String)>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Fail the test if any case panicked, listing each place once.
fn report(what: &str) {
    let found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    let lines: Vec<String> = found.iter().map(|(at, (n, example))| format!("{at}  x{n}  {example}")).collect();
    if !lines.is_empty() {
        println!("PANICS\n{}", lines.join("\n"));
    }
    assert!(lines.is_empty(), "{what}: {} places panicked on damaged input", lines.len());
}

fn rounds() -> usize {
    std::env::var("PAM_FUZZ_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(300)
}

#[test]
fn damaged_matsim_plans_do_not_panic() {
    let dir = scratch("matsim");
    let boundary = GeoTable::read_file(&data("boundary.geojson")).unwrap().dissolve();
    for (source, version) in [("plans_full.xml", 12), ("plans_v11.xml", 11)] {
        let text = std::fs::read_to_string(data(source)).unwrap();
        let mut rng = Lcg(version as u64);
        for n in 0..rounds() {
            let path = format!("{dir}/in.xml");
            std::fs::write(&path, damage(&text, &mut rng)).unwrap();
            for variant in 0..3 {
                let opts = ReadMatsimOptions {
                    version,
                    attributes_path: (version == 11).then(|| data("attributes_v11.xml")),
                    simplify_pt_trips: variant == 1,
                    keep_non_selected: variant != 1,
                    crop: variant != 2,
                    autocomplete: variant != 2,
                    all_vehicles_path: (version == 12 && variant == 0).then(|| data("vehicles.xml")),
                    electric_vehicles_path: (version == 12 && variant == 0).then(|| data("evs.xml")),
                    ..ReadMatsimOptions::default().household_key("hid")
                };
                check(source, n, &path, || {
                    if let Ok(pop) = read_matsim(&path, &opts) {
                        exercise(pop, &dir, &boundary);
                    }
                    let _ = pam::stream::scan(std::slice::from_ref(&path), &opts);
                    let _ = pam::validate::validate_matsim_population(&path);
                    if version == 12 {
                        let _ = pam::stream::regroup_households(&path, &format!("{dir}/re.xml"), &opts, 2_000, &dir);
                    }
                });
            }
        }
    }
    report("damaged_matsim_plans_do_not_panic");
}

#[test]
fn damaged_travel_diaries_do_not_panic() {
    let dir = scratch("diary");
    let boundary = GeoTable::read_file(&data("boundary.geojson")).unwrap().dissolve();
    let files = ["trips_ft.csv", "persons.csv", "hhs.csv"];
    let texts: Vec<String> = files.iter().map(|f| std::fs::read_to_string(data(f)).unwrap()).collect();
    let mut rng = Lcg(7);
    for n in 0..rounds() {
        let target = rng.below(3);
        let paths: Vec<String> = files.iter().map(|f| format!("{dir}/{f}")).collect();
        for (i, text) in texts.iter().enumerate() {
            let body = if i == target { damage(text, &mut rng) } else { text.clone() };
            std::fs::write(&paths[i], body).unwrap();
        }
        for variant in 0..4 {
            let opts = DiaryOptions {
                tour_based: variant != 1,
                from_to: variant == 2,
                include_loc: variant == 3,
                sample_perc: (variant == 1).then_some(0.5),
                trip_freq_as_person_freq: variant == 2,
                trip_freq_as_hh_freq: variant == 3,
                ..Default::default()
            };
            check("diary", n, &paths[target], || {
                if let Ok(pop) = load_travel_diary_from_paths(&paths[0], Some(&paths[1]), Some(&paths[2]), &opts) {
                    exercise(pop, &dir, &boundary);
                }
            });
        }
    }
    report("damaged_travel_diaries_do_not_panic");
}

#[test]
fn damaged_geometry_and_vehicle_files_do_not_panic() {
    let dir = scratch("geo");
    let mut rng = Lcg(11);
    for source in
        ["zones.geojson", "facilities.geojson", "network.geojson", "boundary.geojson", "vehicles.xml", "evs.xml"]
    {
        // the geojson fixtures are single lines per feature: damage by line, then by value
        let text = std::fs::read_to_string(data(source)).unwrap().replace("},{", "},\n{").replace(",\"", ",\n\"");
        for n in 0..rounds() / 2 {
            let path = format!("{dir}/{source}");
            std::fs::write(&path, damage(&text, &mut rng)).unwrap();
            check(source, n, &path, || {
                if source.ends_with(".geojson") {
                    if let Ok(table) = GeoTable::read_file(&path) {
                        let _ = table.dissolve();
                        let _ = table.ids(Some("zone"));
                        let zones = GeoTable::read_file(&data("zones.geojson")).unwrap();
                        let opts = || pam::samplers::facility::FacilitySamplerOptions {
                            zone_id_field: Some("zone".into()),
                            random_default: true,
                            ..Default::default()
                        };
                        if let Ok(mut sampler) = pam::samplers::facility::FacilitySampler::new(&table, &zones, opts()) {
                            let _ = sampler.sample_point("a", "work", None, None, None);
                        }
                        if let Ok(mut sampler) = pam::samplers::facility::FacilitySampler::new(&zones, &table, opts()) {
                            let _ = sampler.sample_point("a", "work", None, None, None);
                        }
                        let mut pop = read_matsim(&data("plans_full.xml"), &ReadMatsimOptions::default()).unwrap();
                        let _ = pam::operations::snap::snap_facilities_to_network(&mut pop, &table, "id");
                        simplify_population(&mut pop, &table.dissolve(), true, true);
                        if let Ok(mut sampler) =
                            pam::samplers::spatial::GeometryRandomSampler::new(&path, "zone", "a", Some(1))
                        {
                            let _ = sampler.sample_point("a", 20);
                        }
                    }
                } else {
                    let (vehs, evs) = if source == "vehicles.xml" {
                        (path.clone(), data("evs.xml"))
                    } else {
                        (data("vehicles.xml"), path.clone())
                    };
                    let opts = ReadMatsimOptions {
                        all_vehicles_path: Some(vehs),
                        electric_vehicles_path: Some(evs),
                        ..Default::default()
                    };
                    if let Ok(mut pop) = read_matsim(&data("plans_full.xml"), &opts) {
                        let wopts = WriteMatsimOptions {
                            vehs_path: Some(format!("{dir}/v.xml")),
                            evs_path: Some(format!("{dir}/e.xml")),
                            ..Default::default()
                        };
                        let _ = write_matsim(&mut pop, &format!("{dir}/p.xml"), &wopts);
                    }
                }
            });
        }
    }
    report("damaged_geometry_and_vehicle_files_do_not_panic");
}

/// The command line on damaged and degenerate files: an error exit is
/// fine, a panic (exit code 101) is not. This covers the streaming paths.
#[test]
fn commands_do_not_panic_on_damaged_or_empty_plans() {
    let dir = scratch("cli");
    let text = std::fs::read_to_string(data("plans_full.xml")).unwrap();
    let boundary = data("boundary.geojson");
    let network = data("network.geojson");
    let mut inputs: Vec<(String, String)> = vec![
        ("empty population".into(), "<population></population>".into()),
        ("empty file".into(), String::new()),
        ("not xml".into(), "pid,hid\n1,2\n".into()),
        ("person without a plan".into(), "<population><person id=\"a\"/></person></population>".into()),
        ("no selected plan".into(), "<population><person id=\"a\"><plan selected=\"no\"><activity type=\"home\" x=\"1\" y=\"2\"/></plan></person></population>".into()),
        ("plan of one leg".into(), "<population><person id=\"a\"><plan selected=\"yes\"><leg mode=\"car\"/></plan></person></population>".into()),
        ("plan with no activities".into(), "<population><person id=\"a\"><plan selected=\"yes\"/></person></population>".into()),
        ("activity with no type".into(), "<population><person id=\"a\"><plan selected=\"yes\"><activity x=\"1\" y=\"2\" end_time=\"08:00:00\"/><leg/><activity/></plan></person></population>".into()),
        ("repeated person".into(), "<population><person id=\"a\"><plan selected=\"yes\"><activity type=\"home\" x=\"1\" y=\"2\"/></plan></person><person id=\"a\"><plan selected=\"yes\"><activity type=\"home\" x=\"1\" y=\"2\"/></plan></person></population>".into()),
    ];
    let mut rng = Lcg(23);
    for n in 0..rounds() / 6 {
        inputs.push((format!("damaged {n}"), damage(&text, &mut rng)));
    }
    for (label, body) in &inputs {
        let path = format!("{dir}/in.xml");
        std::fs::write(&path, body).unwrap();
        let commands: Vec<Vec<&str>> = vec![
            vec!["report", "summary", &path, "--text", "-h", "hid", "-k", "subpopulation"],
            vec!["report", "summary", &path, "--text", "--in_memory"],
            vec!["report", "benchmarks", &path, "bm"],
            vec!["report", "stringify", &path, "--bw"],
            vec!["sample", &path, "sample", "-s", "1.5", "--seed", "3", "-h", "hid"],
            vec!["sample", &path, "sample_m", "-s", "0.5", "--in_memory"],
            vec!["combine", &path, &path, "-o", "comb.xml", "-f", "-h", "hid"],
            vec!["combine", &path, "-o", "comb1.xml", "-f", "--keep_non_selected"],
            vec!["crop", &path, &boundary, "crop", "-h", "hid"],
            vec!["crop", &path, &boundary, "crop_m", "--in_memory", "-b", "100"],
            vec!["wipe-all-links", &path, "wiped.xml"],
            vec!["wipe-links", &path, "wiped2.xml", "1-2", "3-4"],
            vec!["snap-facilities", &path, "snapped.xml", &network],
            vec!["regroup", &path, "regrouped.xml", "-h", "hid", "--regroup_chunk_mb", "1"],
        ];
        for args in &commands {
            let out =
                std::process::Command::new(env!("CARGO_BIN_EXE_pam")).current_dir(&dir).args(args).output().unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.code() != Some(101) && out.status.code().is_some() && !stderr.contains("panicked"),
                "pam {:?} panicked on {label}:\n{stderr}\ninput:\n{}",
                &args[..2],
                body.chars().take(3000).collect::<String>()
            );
        }
        // streaming (with regrouping where needed) and holding the population
        // in memory must agree: same success or failure, same output
        let pairs: Vec<(Vec<&str>, &str)> = vec![
            (vec!["report", "summary", &path, "--text", "-h", "hid", "-k", "subpopulation"], ""),
            (vec!["sample", &path, "out", "-s", "1.5", "--seed", "3", "-h", "hid"], "out/plans.xml"),
            (vec!["combine", &path, "-o", "out.xml", "-f", "-h", "hid", "--keep_non_selected"], "out.xml"),
            (vec!["crop", &path, &boundary, "out", "-h", "hid"], "out/plans.xml"),
        ];
        for (args, file) in &pairs {
            let mut results = Vec::new();
            for mode in ["stream", "held"] {
                let cwd = format!("{dir}/{mode}");
                let _ = std::fs::remove_dir_all(&cwd);
                std::fs::create_dir_all(&cwd).unwrap();
                let extra: &[&str] = if mode == "held" { &["--in_memory"] } else { &["--regroup_chunk_mb", "1"] };
                let out = std::process::Command::new(env!("CARGO_BIN_EXE_pam"))
                    .current_dir(&cwd)
                    .args(args)
                    .args(extra)
                    .output()
                    .unwrap();
                let written = std::fs::read_to_string(format!("{cwd}/{file}"))
                    .map(|t| t.lines().filter(|l| !l.starts_with("<!--Created")).collect::<Vec<_>>().join("\n"))
                    .unwrap_or_default();
                let ok = out.status.success();
                results.push((
                    ok,
                    if ok { String::from_utf8_lossy(&out.stdout).to_string() } else { String::new() },
                    if ok { written } else { String::new() },
                ));
            }
            assert!(
                results[0] == results[1],
                "pam {:?}: streaming and in-memory disagree on {label}\nstream ok={} held ok={}\ninput:\n{}",
                &args[..2],
                results[0].0,
                results[1].0,
                body.chars().take(3000).collect::<String>()
            );
        }
    }
}

/// Reading on several threads gives exactly what reading on one does, for
/// sound files and damaged ones alike: the same people, or an error in both.
#[test]
fn reading_on_several_threads_matches_one_thread() {
    use pam::read::{ReadMatsimOptions, read_matsim};
    let dir = scratch("threads");
    let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let four = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    let opts = ReadMatsimOptions::default().household_key("hid").keep_non_selected(true);
    let mut rng = Lcg(77);
    let (mut sound, mut refused) = (0, 0);
    for source in ["plans_full.xml"] {
        let text = std::fs::read_to_string(data(source)).unwrap();
        for round in 0..rounds().min(3000) {
            // the first round is the file as it is
            let damaged = if round == 0 { text.clone() } else { damage(&text, &mut rng) };
            let path = format!("{dir}/case.xml");
            std::fs::write(&path, &damaged).unwrap();
            let a = one.install(|| read_matsim(&path, &opts));
            let b = four.install(|| read_matsim(&path, &opts));
            match (a, b) {
                (Ok(a), Ok(b)) => {
                    assert!(format!("{a:?}") == format!("{b:?}"), "round {round} of {source}: different populations");
                    sound += 1;
                }
                (Err(_), Err(_)) => refused += 1,
                (a, b) => panic!(
                    "round {round} of {source}: one thread {}, four threads {}\n{damaged}",
                    a.map(|_| "read it".to_string()).unwrap_or_else(|e| e.to_string()),
                    b.map(|_| "read it".to_string()).unwrap_or_else(|e| e.to_string()),
                ),
            }
        }
    }
    assert!(sound > 10 && refused > 10, "{sound} read, {refused} refused: the damage is not varied enough");
}
