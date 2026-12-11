//! Reference tests: the outputs of a fixed set of operations on the inputs
//! in `tests/data` are compared with stored copies in `tests/reference`.
//! Any change to an output file shows up here.
//!
//! When a change is intended, look at what differs, then store the new
//! outputs with `PAM_UPDATE_REFERENCE=1 cargo test --test reference`.
//! Set `PAM_REFERENCE_OUT` to a folder to keep the outputs for inspection.
mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn data() -> String {
    format!("{}/tests/data", env!("CARGO_MANIFEST_DIR"))
}
fn golden(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reference").join(rel)
}

/// Run the generators once into a scratch directory.
fn out_dir() -> &'static str {
    static DIR: OnceLock<String> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::var("PAM_REFERENCE_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join(format!("pam-reference-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.to_string_lossy().to_string();
        // the generators share the process-wide random generator, so run them in order
        common::io::run(&data(), &out).unwrap();
        common::full::run(&data(), &out).unwrap();
        common::model::run(&data(), &out).unwrap();
        common::extra::run(&data(), &out).unwrap();
        run_cli(&out);
        out
    })
}

fn pam(dir: &str, args: &[&str]) {
    let status = Command::new(env!("CARGO_BIN_EXE_pam")).current_dir(dir).args(args).output().unwrap();
    assert!(status.status.success(), "pam {args:?} failed: {}", String::from_utf8_lossy(&status.stderr));
    if args[..2] == ["report", "summary"] {
        std::fs::write(Path::new(dir).join("cli_summary.txt"), &status.stdout).unwrap();
    }
}

fn run_cli(out: &str) {
    let d = data();
    let plans = format!("{d}/plans_full.xml");
    let boundary = format!("{d}/boundary.geojson");
    let network = format!("{d}/network.geojson");
    let located = golden("located_plans.xml").to_string_lossy().to_string();
    pam(out, &["report", "summary", &plans, "--text", "-s", "0.5"]);
    pam(out, &["report", "benchmarks", &plans, "cli_bm", "-s", "0.1"]);
    pam(out, &["sample", &plans, "cli_sample", "-s", "2.5", "--seed", "7"]);
    pam(out, &["sample", &plans, "cli_sample_b", "-s", "0.5", "--seed", "abc", "-h", "hid"]);
    pam(out, &["combine", &plans, &located, "-o", "cli_combined.xml", "-f", "--keep_non_selected", "-c", "combo"]);
    pam(out, &["wipe-all-links", &plans, "cli_wipe_all.xml"]);
    pam(out, &["wipe-links", &plans, "cli_wipe.xml", "4-5", "--keep_non_selected"]);
    pam(out, &["crop", &plans, &boundary, "cli_crop", "-h", "hid"]);
    pam(out, &["crop", &plans, &boundary, "cli_crop_buf", "-b", "9000"]);
    pam(out, &["snap-facilities", "cli_wipe_all.xml", "cli_snap.xml", &network]);
    // the same commands again, holding the population in memory
    pam(out, &["sample", &plans, "mem_sample", "-s", "2.5", "--seed", "7", "--in_memory"]);
    pam(
        out,
        &[
            "combine",
            &plans,
            &located,
            "-o",
            "mem_combined.xml",
            "-f",
            "--keep_non_selected",
            "-c",
            "combo",
            "--in_memory",
        ],
    );
    pam(out, &["crop", &plans, &boundary, "mem_crop", "-h", "hid", "--in_memory"]);
}

/// File content without the (timestamped) creation comment.
/// True when the stored outputs are to be replaced by the new ones.
fn updating() -> bool {
    std::env::var("PAM_UPDATE_REFERENCE").is_ok_and(|v| v == "1")
}

/// Replace a stored output with the new one.
fn store(f: &str) {
    let to = golden(f);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::copy(Path::new(out_dir()).join(f), &to).unwrap_or_else(|e| panic!("{f}: {e}"));
}

fn read(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.lines().filter(|l| !l.starts_with("<!--Created ")).collect::<Vec<_>>().join("\n")
}

fn files(rel: &str) -> Vec<String> {
    let g = golden(rel);
    if g.is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(&g)
            .unwrap()
            .map(|e| format!("{rel}/{}", e.unwrap().file_name().to_string_lossy()))
            .collect();
        names.sort();
        names
    } else {
        vec![rel.to_string()]
    }
}

fn assert_identical(rels: &[&str]) {
    for rel in rels {
        for f in files(rel) {
            if updating() {
                store(&f);
                continue;
            }
            let ours = read(&Path::new(out_dir()).join(&f));
            let theirs = read(&golden(&f));
            assert!(ours == theirs, "{f} differs from the stored output");
        }
    }
}

/// Split text into non-numeric text and floats.
fn tokens(text: &str) -> (String, Vec<f64>) {
    let mut skeleton = String::new();
    let mut numbers = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        if chars[i] == '-' && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
        let digits = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i > digits && chars.get(i) == Some(&'.') && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if chars.get(i) == Some(&'e') {
                let mut j = i + 1;
                if chars.get(j) == Some(&'-') || chars.get(j) == Some(&'+') {
                    j += 1;
                }
                if chars.get(j).is_some_and(|c| c.is_ascii_digit()) {
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            numbers.push(chars[start..i].iter().collect::<String>().parse().unwrap());
            skeleton.push('#');
        } else {
            i = (start + 1).max(i.min(start + 1));
            skeleton.push(chars[start]);
        }
    }
    (skeleton, numbers)
}

fn assert_close(rel: &str, tolerance: f64) {
    for f in files(rel) {
        if updating() {
            store(&f);
            continue;
        }
        let (ours_text, ours) = tokens(&read(&Path::new(out_dir()).join(&f)));
        let (theirs_text, theirs) = tokens(&read(&golden(&f)));
        assert!(ours_text == theirs_text, "{f} differs from the stored output (beyond float values)");
        for (a, b) in ours.iter().zip(&theirs) {
            let scale = a.abs().max(b.abs()).max(1.0);
            assert!((a - b).abs() / scale <= tolerance, "{f}: {a} vs {b}");
        }
    }
}

/// Python prints sets, and the table columns made from them, in an order
/// that changes from run to run: compare the facts a summary states instead
/// (each set, and each table cell by its row and column names).
fn normalise_summary(text: &str) -> Vec<String> {
    let mut facts = Vec::new();
    let (mut section, mut attribute) = (String::new(), String::new());
    let mut header: Option<Vec<String>> = None;
    for l in text.lines() {
        if l.starts_with("Attribute: ") {
            attribute = l.to_string();
        } else if l.starts_with('|') {
            let cells: Vec<String> = l.trim_matches('|').split('|').map(|c| c.trim().to_string()).collect();
            match &header {
                None => header = Some(cells),
                Some(h) => {
                    for (name, cell) in h.iter().zip(&cells).skip(1) {
                        facts.push(format!("{section} | {} | {name} = {cell}", cells[0]));
                    }
                }
            }
        } else if let (Some(i), true) = (l.find(": {"), l.ends_with('}')) {
            let mut items: Vec<&str> = l[i + 3..l.len() - 1].split(", ").collect();
            items.sort();
            facts.push(format!("{attribute} {}: {{{}}}", &l[..i], items.join(", ")));
        } else if !l.starts_with('+') {
            if !l.trim().is_empty() {
                section = l.to_string();
                facts.push(l.to_string());
            }
            header = None;
        }
    }
    facts.sort();
    facts
}

#[test]
fn travel_diary_outputs_are_unchanged() {
    assert_identical(&[
        "out_diary_csv",
        "located_plans.xml",
        "out_located_csv",
        "out_od",
        "out_od_mode",
        "out_od_time",
        "out_od_attr",
        "out_bm",
    ]);
}

#[test]
fn matsim_round_trip_is_unchanged() {
    assert_identical(&[
        "located_plans_rt.xml",
        "out_rt_csv",
        "full_rt.xml",
        "full_vehs.xml",
        "full_evs.xml",
        "full_simplified.xml",
        "out_simplified_csv",
        "out_full_bm",
        "full_noroute.xml",
        "out_full_csv/activities.csv",
        "out_full_csv/households.csv",
        "out_full_csv/legs.csv",
        "out_full_csv/people.csv",
    ]);
}

#[test]
fn reprojected_geojson_is_unchanged() {
    for f in ["activities", "households", "legs"] {
        assert_close(&format!("out_full_csv/{f}.geojson"), 1e-6);
    }
}

#[test]
fn summaries_are_unchanged() {
    for f in ["full_summary.txt", "cli_summary.txt", "summary.txt"] {
        if updating() {
            store(f);
            continue;
        }
        let ours = normalise_summary(&read(&Path::new(out_dir()).join(f)));
        let theirs = normalise_summary(&read(&golden(f)));
        assert_eq!(ours, theirs, "{f}");
    }
}

#[test]
fn cli_outputs_are_unchanged() {
    assert_identical(&[
        "cli_bm",
        "cli_sample",
        "cli_sample_b",
        "cli_combined.xml",
        "cli_wipe_all.xml",
        "cli_wipe.xml",
        "cli_crop",
        "cli_crop_buf",
        "cli_snap.xml",
    ]);
}

#[test]
fn streaming_and_in_memory_commands_agree() {
    let out = Path::new(out_dir());
    for (streamed, held) in [
        ("cli_sample/plans.xml", "mem_sample/plans.xml"),
        ("cli_combined.xml", "mem_combined.xml"),
        ("cli_crop/plans.xml", "mem_crop/plans.xml"),
    ] {
        assert!(read(&out.join(streamed)) == read(&out.join(held)), "{streamed} differs from {held}");
    }
}

#[test]
fn policies_samplers_and_planner_are_unchanged() {
    // seeded policies, scoring, jitter, sampling, facility and tour samplers,
    // IPF, choice models, clustering, encoders, grid search and cropping.
    // Scores and probabilities can differ in the last digits (NumPy's own
    // exp/log), everything else is identical.
    assert_close("model_out.txt", 1e-12);
    assert_identical(&["facilities_out"]);
}

#[test]
fn batched_choice_and_other_paths_are_unchanged() {
    // batched choice model, trip based and from-to diary parsers, point
    // locations from a diary, version 11 plans, the geometry sampler
    assert_close("extra_out.txt", 1e-12);
    assert_identical(&["v11_rt_False.xml", "v11_rt_True.xml"]);
    for dir in ["out_loc_csv_", "out_loc_csv_tour_based", "out_loc_csv_from_to", "out_v11_False", "out_v11_True"] {
        for f in files(dir) {
            if f.ends_with(".geojson") {
                // reprojected coordinates differ from pyproj in the 8th decimal
                assert_close(&f, 1e-6);
            } else {
                assert_identical(&[&f]);
            }
        }
    }
}
