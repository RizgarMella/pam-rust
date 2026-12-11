//! An interactive report on a population: one HTML page, with nothing to
//! install and nothing fetched from the internet.
//!
//! The page shows what people are doing through the day, when trips start,
//! how they are made and how long they take, how long is spent on each
//! activity, and the plans of the first people in the file. Every chart
//! answers to the pointer and the keyboard, and has a table of the numbers
//! behind it.
//!
//! [`PlotReport`] is built a household at a time, so it works on a stream
//! and uses the same memory whatever the size of the population.
//!
//! ```no_run
//! use pam::plot::PlotReport;
//! use pam::read::{ReadMatsimOptions, read_matsim};
//!
//! let population = read_matsim("plans.xml", &ReadMatsimOptions::default())?;
//! let mut report = PlotReport::new("Baseline", "plans.xml");
//! for household in population.households.values() {
//!     report.add_household(household);
//! }
//! std::fs::write("report.html", report.to_html())?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
use crate::activity::PlanComponent;
use crate::core::Household;
use indexmap::IndexMap;
use serde_json::{Value, json};

/// Steps of the day in the "through the day" chart.
const BIN_MINUTES: usize = 15;
const BINS: usize = 24 * 60 / BIN_MINUTES;
/// Steps of the trip time chart, and where its last, open step starts.
const DURATION_STEP: usize = 5;
const DURATION_TOP: usize = 120;
/// The most activity types or modes given a colour of their own.
const NAMED: usize = 7;
/// The most plans drawn.
const SAMPLE: usize = 40;

const TEMPLATE: &str = include_str!("report.html");

#[derive(Default, Clone)]
struct ActivityStats {
    /// People doing this in each step of the day.
    present: Vec<f64>,
    count: u64,
    hours: f64,
}

#[derive(Default, Clone)]
struct ModeStats {
    /// Trips starting in each hour.
    departures: [f64; 24],
    trips: u64,
    minutes: f64,
}

/// What the report page shows, gathered a household at a time.
pub struct PlotReport {
    title: String,
    source: String,
    households: u64,
    people: u64,
    activities: IndexMap<String, ActivityStats>,
    modes: IndexMap<String, ModeStats>,
    travelling: Vec<f64>,
    durations: Vec<u64>,
    sample: Vec<Value>,
}

/// Add one to every step of the day whose middle falls in `start..end` seconds.
fn mark_present(present: &mut [f64], start: f64, end: f64) {
    let step = (BIN_MINUTES * 60) as f64;
    let first = ((start / step - 0.5).ceil().max(0.0)) as usize;
    for (bin, slot) in present.iter_mut().enumerate().skip(first) {
        if (bin as f64 + 0.5) * step >= end {
            break;
        }
        *slot += 1.0;
    }
}

impl PlotReport {
    /// An empty report. `title` heads the page and `source` says where the
    /// population came from.
    pub fn new(title: &str, source: &str) -> PlotReport {
        PlotReport {
            title: title.to_string(),
            source: source.to_string(),
            households: 0,
            people: 0,
            activities: IndexMap::new(),
            modes: IndexMap::new(),
            travelling: vec![0.0; BINS],
            durations: vec![0; DURATION_TOP / DURATION_STEP + 1],
            sample: Vec::new(),
        }
    }

    /// Count a household's people and their plans.
    pub fn add_household(&mut self, household: &Household) {
        self.households += 1;
        for (pid, person) in &household.people {
            self.people += 1;
            let mut parts = Vec::new();
            for component in &person.plan.day {
                let (kind, label, start, end) = match component {
                    PlanComponent::Activity(a) => (
                        "a",
                        a.act_str(),
                        a.start_time.since_start().total_seconds(),
                        a.end_time.since_start().total_seconds(),
                    ),
                    PlanComponent::Leg(l) => (
                        "l",
                        l.mode_str(),
                        l.start_time.since_start().total_seconds(),
                        l.end_time.since_start().total_seconds(),
                    ),
                };
                let length = (end - start).max(0.0);
                if kind == "a" {
                    let stats = self.activities.entry(label.to_string()).or_default();
                    if stats.present.is_empty() {
                        stats.present = vec![0.0; BINS];
                    }
                    stats.count += 1;
                    stats.hours += length / 3600.0;
                    mark_present(&mut stats.present, start, end);
                } else {
                    let stats = self.modes.entry(label.to_string()).or_default();
                    stats.trips += 1;
                    stats.minutes += length / 60.0;
                    if start >= 0.0 {
                        stats.departures[(start / 3600.0) as usize % 24] += 1.0;
                    }
                    mark_present(&mut self.travelling, start, end);
                    let step = ((length / 60.0) as usize / DURATION_STEP).min(self.durations.len() - 1);
                    self.durations[step] += 1;
                }
                if self.sample.len() < SAMPLE {
                    parts.push(json!([kind, label, start.round(), end.round()]));
                }
            }
            if self.sample.len() < SAMPLE {
                self.sample.push(json!({ "id": pid, "household": household.hid, "parts": parts }));
            }
        }
    }

    /// The numbers behind the page, as the page reads them.
    pub fn data(&self) -> Value {
        // the busiest activity types and modes are named; the rest are "other"
        let mut activities: Vec<(String, ActivityStats)> = self.activities.clone().into_iter().collect();
        activities.sort_by(|a, b| b.1.hours.total_cmp(&a.1.hours).then(a.0.cmp(&b.0)));
        if activities.len() > NAMED {
            let mut other = ActivityStats { present: vec![0.0; BINS], ..Default::default() };
            for (_, stats) in activities.split_off(NAMED - 1) {
                other.count += stats.count;
                other.hours += stats.hours;
                other.present.iter_mut().zip(&stats.present).for_each(|(a, b)| *a += b);
            }
            activities.push(("other".to_string(), other));
        }
        let mut modes: Vec<(String, ModeStats)> = self.modes.clone().into_iter().collect();
        modes.sort_by(|a, b| b.1.trips.cmp(&a.1.trips).then(a.0.cmp(&b.0)));
        if modes.len() > NAMED {
            let mut other = ModeStats::default();
            for (_, stats) in modes.split_off(NAMED - 1) {
                other.trips += stats.trips;
                other.minutes += stats.minutes;
                other.departures.iter_mut().zip(&stats.departures).for_each(|(a, b)| *a += b);
            }
            modes.push(("other".to_string(), other));
        }
        let trips: u64 = modes.iter().map(|m| m.1.trips).sum();
        let travel_minutes: f64 = modes.iter().map(|m| m.1.minutes).sum();
        let mut day: Vec<Value> =
            activities.iter().map(|(name, stats)| json!({ "name": name, "values": stats.present })).collect();
        if trips > 0 {
            day.push(json!({ "name": "travelling", "values": self.travelling }));
        }
        json!({
            "title": self.title,
            "source": self.source,
            "households": self.households,
            "people": self.people,
            "trips": trips,
            "trip_minutes": if trips > 0 { travel_minutes / trips as f64 } else { 0.0 },
            "travel_minutes": travel_minutes,
            "day": { "bin_minutes": BIN_MINUTES, "series": day },
            "departures": {
                "series": modes.iter().map(|(name, m)| json!({ "name": name, "values": m.departures })).collect::<Vec<_>>(),
            },
            "modes": modes
                .iter()
                .map(|(name, m)| json!({ "name": name, "trips": m.trips, "minutes": if m.trips > 0 { m.minutes / m.trips as f64 } else { 0.0 } }))
                .collect::<Vec<_>>(),
            "durations": {
                "edges": (0..self.durations.len()).map(|i| i * DURATION_STEP).collect::<Vec<_>>(),
                "counts": self.durations,
            },
            "activities": activities
                .iter()
                .map(|(name, a)| json!({ "name": name, "count": a.count, "hours": a.hours }))
                .collect::<Vec<_>>(),
            "plans": self.sample,
            "note": "Counts are of the people and trips in the file, without weights. \
                     A step of the day counts the people whose activity or trip covers its middle. \
                     Made by pam.",
        })
    }

    /// The page: one self-contained HTML document.
    pub fn to_html(&self) -> String {
        // "</" must not appear inside the script element that carries the data
        let data = self.data().to_string().replace("</", "<\\/");
        TEMPLATE.replacen("/*DATA*/", &data, 1)
    }
}
