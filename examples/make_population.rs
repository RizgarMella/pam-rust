//! Make a synthetic population as MATSim plans, for benchmarks and tests.
//!
//! Households of one to five people live at random points in a square
//! region. Workers, students and others get plausible days (home, work,
//! home; a shop on the way back; an evening out; a day at home), with modes
//! chosen by distance and travel times from typical speeds. The same seed
//! always gives the same population.
//!
//! ```text
//! cargo run --release --example make_population -- OUT.xml[.gz] --households 20000 \
//!     [--seed 1] [--routes] [--unselected 2] [--scatter] [--region_km 40] \
//!     [--boundary area.geojson] [--network network.geojson]
//! ```
//!
//! - `--routes` gives every leg a route (car legs get a chain of network link
//!   ids), which is what makes real plans files big.
//! - `--unselected N` adds N unselected plans to each person.
//! - `--scatter` writes the people of a household apart from each other.
//! - `--boundary` writes the central part of the region, for cropping.
//! - `--network` writes the grid of links the routes use, for snapping.
use pam::random::Random;
use std::fmt::Write as _;
use std::io::Write as _;

struct Settings {
    region: f64,
    spacing: f64,
    routes: bool,
    unselected: usize,
}

/// The network link nearest a point: links run between the nodes of a square grid.
fn link_at(x: f64, y: f64, s: &Settings) -> String {
    let n = (s.region / s.spacing) as i64;
    let (i, j) = (((x / s.spacing).round() as i64).clamp(0, n - 1), ((y / s.spacing).round() as i64).clamp(0, n));
    format!("{i}_{j}_e")
}

/// Link ids along the grid from one point to another: east or west, then north or south.
fn path(from: (f64, f64), to: (f64, f64), s: &Settings) -> Vec<String> {
    let n = (s.region / s.spacing) as i64;
    let node = |v: f64| ((v / s.spacing).round() as i64).clamp(0, n);
    let (mut i, mut j) = (node(from.0).min(n - 1), node(from.1));
    let (ti, tj) = (node(to.0).min(n - 1), node(to.1));
    let mut links = vec![format!("{i}_{j}_e")];
    while i != ti {
        i += (ti - i).signum();
        links.push(format!("{i}_{j}_{}", if ti >= i { "e" } else { "w" }));
    }
    while j != tj {
        links.push(format!("{i}_{j}_{}", if tj > j { "n" } else { "s" }));
        j += (tj - j).signum();
    }
    links.push(format!("{ti}_{tj}_e"));
    links
}

fn clock(seconds: f64) -> String {
    let s = seconds.round().max(0.0) as i64;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// A stop in a day: what is done, where, and for how long (seconds).
struct Stop {
    act: &'static str,
    at: (f64, f64),
    stay: f64,
}

fn mode_for(distance: f64, rng: &mut Random) -> (&'static str, f64) {
    // mode and speed in metres a second
    let u = rng.unit();
    if distance < 1200.0 {
        ("walk", 1.25)
    } else if distance < 5000.0 {
        if u < 0.25 {
            ("bike", 3.9)
        } else if u < 0.45 {
            ("bus", 5.0)
        } else if u < 0.6 {
            ("walk", 1.25)
        } else {
            ("car", 7.5)
        }
    } else if u < 0.7 {
        ("car", 9.5)
    } else if u < 0.95 {
        ("bus", 6.0)
    } else {
        ("bike", 3.9)
    }
}

/// A point within `reach` of `home` and inside the region.
fn near(home: (f64, f64), reach: f64, s: &Settings, rng: &mut Random) -> (f64, f64) {
    let inside = |v: f64| (0.0..=s.region).contains(&v);
    let (mut x, mut y) = (home.0, home.1);
    // draw again rather than pile points up on the edge of the region
    for _ in 0..50 {
        (x, y) = (home.0 + rng.uniform(-reach, reach), home.1 + rng.uniform(-reach, reach));
        if inside(x) && inside(y) {
            break;
        }
    }
    ((x.clamp(0.0, s.region) * 10.0).round() / 10.0, (y.clamp(0.0, s.region) * 10.0).round() / 10.0)
}

/// One plan: a first departure time and the stops after leaving home.
fn plan_xml(home: (f64, f64), leave: f64, stops: &[Stop], selected: bool, s: &Settings, rng: &mut Random) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "\t\t<plan selected=\"{}\">", if selected { "yes" } else { "no" });
    let activity = |out: &mut String, act: &str, at: (f64, f64), end: Option<f64>| {
        let link = if s.routes { format!(" link=\"{}\"", link_at(at.0, at.1, s)) } else { String::new() };
        let end = end.map(|e| format!(" end_time=\"{}\"", clock(e))).unwrap_or_default();
        let _ = writeln!(out, "\t\t\t<activity type=\"{act}\"{link} x=\"{:?}\" y=\"{:?}\"{end}/>", at.0, at.1);
    };
    if stops.is_empty() {
        activity(&mut out, "home", home, None);
        out.push_str("\t\t</plan>\n");
        return out;
    }
    activity(&mut out, "home", home, Some(leave));
    let (mut now, mut here) = (leave, home);
    // out to each stop, then home again
    let legs = stops.iter().map(|stop| (stop.act, stop.at, Some(stop.stay))).chain([("home", home, None)]);
    for (act, at, stay) in legs {
        let distance = ((at.0 - here.0).abs() + (at.1 - here.1).abs()).max(50.0);
        let (mode, speed) = mode_for(distance, rng);
        let travel = (distance / speed).round().max(60.0);
        if s.routes {
            let (a, b) = (link_at(here.0, here.1, s), link_at(at.0, at.1, s));
            let _ = writeln!(
                out,
                "\t\t\t<leg mode=\"{mode}\" dep_time=\"{}\" trav_time=\"{}\">",
                clock(now),
                clock(travel)
            );
            if mode == "car" {
                let links = path(here, at, s).join(" ");
                let _ = writeln!(
                    out,
                    "\t\t\t\t<route type=\"links\" start_link=\"{a}\" end_link=\"{b}\" trav_time=\"{}\" distance=\"{distance:?}\">{links}</route>",
                    clock(travel)
                );
            } else {
                let _ = writeln!(
                    out,
                    "\t\t\t\t<route type=\"generic\" start_link=\"{a}\" end_link=\"{b}\" trav_time=\"{}\" distance=\"{distance:?}\"></route>",
                    clock(travel)
                );
            }
            out.push_str("\t\t\t</leg>\n");
        } else {
            let _ = writeln!(out, "\t\t\t<leg mode=\"{mode}\" trav_time=\"{}\"/>", clock(travel));
        }
        now += travel;
        let end = stay.map(|stay| now + stay);
        activity(&mut out, act, at, end);
        now = end.unwrap_or(now);
        here = at;
    }
    out.push_str("\t\t</plan>\n");
    out
}

fn person_xml(pid: &str, hid: &str, home: (f64, f64), s: &Settings, rng: &mut Random) -> String {
    let h = 3600.0;
    let age = 5 + rng.index(85);
    let role = if age < 18 {
        "student"
    } else if age < 66 && rng.unit() < 0.7 {
        "worker"
    } else {
        "other"
    };
    let income = ["low", "medium", "high"][rng.weighted_index(&[0.3, 0.5, 0.2])];
    let gender = if rng.unit() < 0.5 { "female" } else { "male" };
    let (leave, stops): (f64, Vec<Stop>) = match role {
        "worker" => {
            let mut stops =
                vec![Stop { act: "work", at: near(home, 15_000.0, s, rng), stay: rng.uniform(7.0, 9.5) * h }];
            if rng.unit() < 0.3 {
                stops.push(Stop { act: "shop", at: near(home, 4_000.0, s, rng), stay: rng.uniform(0.3, 1.0) * h });
            }
            (rng.uniform(6.5, 9.0) * h, stops)
        }
        "student" => {
            let mut stops =
                vec![Stop { act: "education", at: near(home, 5_000.0, s, rng), stay: rng.uniform(6.0, 7.5) * h }];
            if rng.unit() < 0.2 {
                stops.push(Stop { act: "leisure", at: near(home, 6_000.0, s, rng), stay: rng.uniform(1.0, 2.0) * h });
            }
            (rng.uniform(7.5, 8.5) * h, stops)
        }
        _ => match rng.unit() {
            u if u < 0.15 => (0.0, Vec::new()),
            u if u < 0.75 => {
                let act = ["shop", "leisure", "other"][rng.index(3)];
                (
                    rng.uniform(9.0, 15.0) * h,
                    vec![Stop { act, at: near(home, 6_000.0, s, rng), stay: rng.uniform(0.5, 2.5) * h }],
                )
            }
            _ => (
                rng.uniform(9.0, 11.0) * h,
                vec![
                    Stop { act: "shop", at: near(home, 4_000.0, s, rng), stay: rng.uniform(0.5, 1.5) * h },
                    Stop { act: "leisure", at: near(home, 8_000.0, s, rng), stay: rng.uniform(1.0, 3.0) * h },
                ],
            ),
        },
    };
    let mut out = String::new();
    let _ = writeln!(out, "\t<person id=\"{pid}\">\n\t\t<attributes>");
    let _ = writeln!(out, "\t\t\t<attribute name=\"hid\" class=\"java.lang.String\">{hid}</attribute>");
    let _ = writeln!(out, "\t\t\t<attribute name=\"subpopulation\" class=\"java.lang.String\">{income}</attribute>");
    let _ = writeln!(out, "\t\t\t<attribute name=\"age\" class=\"java.lang.Integer\">{age}</attribute>");
    let _ = writeln!(out, "\t\t\t<attribute name=\"gender\" class=\"java.lang.String\">{gender}</attribute>");
    let _ = writeln!(out, "\t\t\t<attribute name=\"role\" class=\"java.lang.String\">{role}</attribute>");
    out.push_str("\t\t</attributes>\n");
    out.push_str(&plan_xml(home, leave, &stops, true, s, rng));
    for _ in 0..s.unselected {
        // the same day, leaving a little earlier or later
        out.push_str(&plan_xml(home, (leave + rng.uniform(-1800.0, 1800.0)).max(0.0), &stops, false, s, rng));
    }
    out.push_str("\t</person>\n");
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let out_path = args.first().filter(|a| !a.starts_with("--")).ok_or("give an output file")?.clone();
    let households: usize = value("--households").map(|v| v.parse()).transpose()?.unwrap_or(1000);
    let seed: u64 = value("--seed").map(|v| v.parse()).transpose()?.unwrap_or(1);
    let s = Settings {
        region: value("--region_km").map(|v| v.parse::<f64>()).transpose()?.unwrap_or(40.0) * 1000.0,
        spacing: 500.0,
        routes: flag("--routes"),
        unselected: value("--unselected").map(|v| v.parse()).transpose()?.unwrap_or(0),
    };
    let scatter = flag("--scatter");
    let mut rng = Random::seeded(seed);

    let file = std::fs::File::create(&out_path)?;
    let mut out: Box<dyn std::io::Write> = if out_path.ends_with(".gz") {
        Box::new(flate2::write::GzEncoder::new(std::io::BufWriter::new(file), flate2::Compression::fast()))
    } else {
        Box::new(std::io::BufWriter::new(file))
    };
    out.write_all(b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE population SYSTEM \"http://www.matsim.org/files/dtd/population_v6.dtd\">\n<population>\n")?;
    let mut people = 0usize;
    // made a thousand households at a time; scattering mixes the people within each thousand
    let mut first = 0;
    while first < households {
        let block = (households - first).min(1000);
        let mut members: Vec<Vec<String>> = Vec::with_capacity(block);
        for h in first..first + block {
            let hid = format!("h{h}");
            let home = near((rng.uniform(0.0, s.region), rng.uniform(0.0, s.region)), 0.0, &s, &mut rng);
            let size = 1 + rng.weighted_index(&[0.3, 0.35, 0.15, 0.15, 0.05]);
            members.push((0..size).map(|p| person_xml(&format!("{hid}_p{p}"), &hid, home, &s, &mut rng)).collect());
            people += size;
        }
        if scatter {
            // everyone's first person, then everyone's second, and so on
            for round in 0..5 {
                for household in &members {
                    if let Some(person) = household.get(round) {
                        out.write_all(person.as_bytes())?;
                    }
                }
            }
        } else {
            for person in members.iter().flatten() {
                out.write_all(person.as_bytes())?;
            }
        }
        first += block;
    }
    out.write_all(b"</population>\n")?;
    out.flush()?;
    drop(out);

    if let Some(path) = value("--boundary") {
        // the middle of the region: half its width and height
        let (a, b) = (s.region * 0.25, s.region * 0.75);
        std::fs::write(
            path,
            format!(
                "{{\"type\":\"FeatureCollection\",\"features\":[{{\"type\":\"Feature\",\"properties\":{{\"name\":\"core\"}},\"geometry\":{{\"type\":\"Polygon\",\"coordinates\":[[[{a},{a}],[{b},{a}],[{b},{b}],[{a},{b}],[{a},{a}]]]}}}}]}}\n"
            ),
        )?;
    }
    if let Some(path) = value("--network") {
        let n = (s.region / s.spacing) as i64;
        let mut network = std::io::BufWriter::new(std::fs::File::create(path)?);
        network.write_all(b"{\"type\":\"FeatureCollection\",\"features\":[\n")?;
        let mut comma = "";
        for i in 0..n {
            for j in 0..=n {
                let (x, y) = (i as f64 * s.spacing, j as f64 * s.spacing);
                writeln!(
                    network,
                    "{comma}{{\"type\":\"Feature\",\"properties\":{{\"id\":\"{i}_{j}_e\"}},\"geometry\":{{\"type\":\"LineString\",\"coordinates\":[[{x},{y}],[{},{y}]]}}}}",
                    x + s.spacing
                )?;
                comma = ",";
            }
        }
        network.write_all(b"]}\n")?;
    }
    eprintln!("{people} people in {households} households written to {out_path}");
    Ok(())
}
