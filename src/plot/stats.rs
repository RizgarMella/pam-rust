//! Summary statistics and plots of activity and leg times.
use super::{TAB20, esc, rgb};
use crate::core::Population;
use crate::table::{Cell, Table};
use crate::text::title;
use indexmap::IndexMap;

/// A logged activity or leg: `(type or mode, start, end, duration)` in seconds.
pub type TimeLog = Vec<(String, i64, i64, i64)>;

/// The start, end and duration of every activity in the population, by activity type.
pub fn extract_activity_log(population: &Population) -> TimeLog {
    let mut log = Vec::new();
    for (_, _, person) in population.people() {
        for a in person.activities() {
            let d = a.duration();
            log.push((
                a.act_str().to_string(),
                a.start_time.seconds_of_day(),
                a.end_time.seconds_of_day(),
                d.days() * 86400 + d.seconds(),
            ));
        }
    }
    log
}

/// The start, end and duration of every leg in the population, by mode.
pub fn extract_leg_log(population: &Population) -> TimeLog {
    let mut log = Vec::new();
    for (_, _, person) in population.people() {
        for l in person.legs() {
            let d = l.duration();
            log.push((
                l.mode_str().to_string(),
                l.start_time.seconds_of_day(),
                l.end_time.seconds_of_day(),
                d.days() * 86400 + d.seconds(),
            ));
        }
    }
    log
}

/// Counts in 96 fifteen minute bins of duration, end and start, each scaled
/// to its maximum: `[duration, end, start]`.
pub fn time_binner(data: &[(i64, i64, i64)]) -> [Vec<f64>; 3] {
    let bin = |x: i64| -> Option<usize> {
        if !(0..100 * 3600).contains(&x) { None } else { Some(((x / 900) as usize).min(95)) }
    };
    let mut out = [vec![0.0; 96], vec![0.0; 96], vec![0.0; 96]];
    for (start, end, duration) in data {
        for (k, v) in [duration, end, start].into_iter().enumerate() {
            if let Some(b) = bin(*v) {
                out[k][b] += 1.0;
            }
        }
    }
    for col in out.iter_mut() {
        let max = col.iter().copied().fold(0.0, f64::max);
        col.iter_mut().for_each(|v| *v = if max > 0.0 { *v / max } else { f64::NAN });
    }
    out
}

/// Heat maps of start time, end time and duration distributions for each
/// activity type or mode in the log. Returns an SVG document.
pub fn plot_time_bins(log: &TimeLog) -> String {
    let mut subs: Vec<&String> = log.iter().map(|r| &r.0).collect();
    subs.sort();
    subs.dedup();
    let (w, left, cell_h, block_h) = (12.0 * 72.0, 80.0, 16.0, 86.0);
    let pw = w - left - 20.0;
    let h = block_h * subs.len() as f64 + 10.0;
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"sans-serif\" font-size=\"10\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n"
    );
    for (i, sub) in subs.iter().enumerate() {
        let top = i as f64 * block_h + 16.0;
        let data: Vec<(i64, i64, i64)> = log.iter().filter(|r| &&r.0 == sub).map(|r| (r.1, r.2, r.3)).collect();
        let binned = time_binner(&data);
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"12\">{}</text>\n",
            left + pw / 2.0,
            top - 4.0,
            esc(&title(sub))
        ));
        // rows drawn bottom to top: duration, end time, start time
        for (k, name) in ["Duration", "End time", "Start time"].iter().enumerate() {
            let y = top + (2 - k) as f64 * cell_h;
            s.push_str(&format!(
                "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{name}</text>\n",
                left - 6.0,
                y + cell_h * 0.7
            ));
            for (b, v) in binned[k].iter().enumerate() {
                let v = if v.is_nan() { 0.0 } else { *v };
                // matplotlib "cool" colour map: cyan to magenta
                s.push_str(&format!(
                    "<rect x=\"{:.2}\" y=\"{y:.1}\" width=\"{:.2}\" height=\"{cell_h}\" fill=\"{}\" stroke=\"white\"/>\n",
                    left + b as f64 * pw / 96.0,
                    pw / 96.0,
                    rgb((v, 1.0 - v, 1.0))
                ));
            }
        }
        for hour in (0..=24).step_by(2) {
            s.push_str(&format!(
                "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{hour:02}:00</text>\n",
                left + hour as f64 * 4.0 * pw / 96.0,
                top + 3.0 * cell_h + 12.0
            ));
        }
    }
    s.push_str("</svg>\n");
    s
}

/// Histograms of when each activity type starts and ends and how long it lasts. Returns the figure
/// as SVG.
pub fn plot_activity_times(population: &Population) -> String {
    plot_time_bins(&extract_activity_log(population))
}

/// Histograms of when legs by each mode start and end and how long they last. Returns the figure as
/// SVG.
pub fn plot_leg_times(population: &Population) -> String {
    plot_time_bins(&extract_leg_log(population))
}

fn hours(d: crate::time::Delta) -> f64 {
    (d.days() * 24) as f64 + d.seconds() as f64 / 3600.0
}

/// Total leg duration (hours) by mode, sorted by mode.
pub fn calculate_leg_duration_by_mode(population: &Population) -> IndexMap<String, f64> {
    let mut out: IndexMap<String, f64> = IndexMap::new();
    for (_, _, person) in population.people() {
        for leg in person.legs() {
            *out.entry(leg.mode_str().to_string()).or_insert(0.0) += hours(leg.duration());
        }
    }
    out.sort_keys();
    out
}

/// Total activity duration (hours) by type, sorted by type.
pub fn calculate_activity_duration_by_act(population: &Population, exclude: Option<&str>) -> IndexMap<String, f64> {
    let mut out: IndexMap<String, f64> = IndexMap::new();
    for (_, _, person) in population.people() {
        for a in person.activities() {
            *out.entry(a.act_str().to_string()).or_insert(0.0) += hours(a.duration());
        }
    }
    if let Some(e) = exclude {
        out.shift_remove(e);
    }
    out.sort_keys();
    out
}

/// Total time spent in activities across the population, in hours, leaving out one activity type
/// if asked.
pub fn calculate_total_activity_duration(population: &Population, exclude: Option<&str>) -> f64 {
    let mut total = crate::time::Delta::ZERO;
    for (_, _, person) in population.people() {
        for a in person.activities() {
            if Some(a.act_str()) != exclude {
                total += a.duration();
            }
        }
    }
    hours(total)
}

/// Total time spent travelling across the population, in hours.
pub fn calculate_total_leg_duration(population: &Population) -> f64 {
    let mut total = crate::time::Delta::ZERO;
    for (_, _, person) in population.people() {
        for l in person.legs() {
            total += l.duration();
        }
    }
    hours(total)
}

fn pivot(names: &[String], data: &[IndexMap<String, f64>]) -> Table {
    let mut cols: Vec<String> = data.iter().flat_map(|d| d.keys().cloned()).collect();
    cols.sort();
    cols.dedup();
    let mut header = vec!["scenario".to_string()];
    header.extend(cols.iter().cloned());
    header.push("TOTAL".to_string());
    let mut table = Table { columns: header, rows: Vec::new() };
    for (name, d) in names.iter().zip(data) {
        let mut row = vec![Cell::Str(name.clone())];
        for c in &cols {
            row.push(d.get(c).map(|v| Cell::Float(*v)).unwrap_or(Cell::Null));
        }
        row.push(Cell::Float(d.values().sum()));
        table.push(row);
    }
    table
}

fn stacked_bars(title_text: &str, names: &[String], data: &[IndexMap<String, f64>]) -> String {
    let mut cats: Vec<String> = data.iter().flat_map(|d| d.keys().cloned()).collect();
    cats.sort();
    cats.dedup();
    let max = data.iter().map(|d| d.values().sum::<f64>()).fold(0.0, f64::max).max(1e-9);
    let (w, h, left, bottom, right) = (640.0, 420.0, 70.0, 80.0, 150.0);
    let (pw, ph) = (w - left - right, h - bottom - 40.0);
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"sans-serif\" font-size=\"11\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n<text x=\"{:.1}\" y=\"22\" text-anchor=\"middle\" font-size=\"14\">{}</text>\n",
        left + pw / 2.0,
        esc(title_text)
    );
    let n = names.len().max(1) as f64;
    for (i, (name, d)) in names.iter().zip(data).enumerate() {
        let x = left + (i as f64 + 0.15) * pw / n;
        let bw = 0.7 * pw / n;
        let mut base = 0.0;
        for (c, cat) in cats.iter().enumerate() {
            let v = d.get(cat).copied().unwrap_or(0.0);
            let (y0, y1) = (40.0 + ph - (base + v) / max * ph, 40.0 + ph - base / max * ph);
            s.push_str(&format!(
                "<rect x=\"{x:.1}\" y=\"{y0:.1}\" width=\"{bw:.1}\" height=\"{:.1}\" fill=\"{}\"/>\n",
                (y1 - y0).max(0.0),
                rgb(TAB20[(c * 2) % TAB20.len()])
            ));
            base += v;
        }
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>\n",
            x + bw / 2.0,
            h - bottom + 16.0,
            esc(name)
        ));
    }
    for k in 0..=4 {
        let v = max * k as f64 / 4.0;
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{v:.0}</text>\n",
            left - 6.0,
            40.0 + ph - ph * k as f64 / 4.0 + 4.0
        ));
    }
    s.push_str(&format!(
        "<text x=\"16\" y=\"{:.1}\" transform=\"rotate(-90 16 {:.1})\" text-anchor=\"middle\">duration (hours)</text>\n<line x1=\"{left}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"black\"/>\n",
        40.0 + ph / 2.0,
        40.0 + ph / 2.0,
        40.0 + ph,
        left + pw,
        40.0 + ph
    ));
    for (c, cat) in cats.iter().enumerate() {
        let y = 50.0 + 16.0 * c as f64;
        s.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"14\" height=\"10\" fill=\"{}\"/>\n<text x=\"{:.1}\" y=\"{:.1}\">{}</text>\n",
            w - right + 10.0,
            y - 9.0,
            rgb(TAB20[(c * 2) % TAB20.len()]),
            w - right + 30.0,
            y,
            esc(cat)
        ));
    }
    s.push_str("</svg>\n");
    s
}

/// Compare populations: total leg durations by mode and activity durations
/// by type. Returns `(legs SVG, activities SVG, legs table, activities table)`.
pub fn plot_population_comparisons(
    populations: &[&Population],
    activity_to_exclude: Option<&str>,
) -> (String, String, Table, Table) {
    let names: Vec<String> =
        populations.iter().enumerate().map(|(i, p)| p.name.clone().unwrap_or_else(|| i.to_string())).collect();
    let legs: Vec<IndexMap<String, f64>> = populations.iter().map(|p| calculate_leg_duration_by_mode(p)).collect();
    let acts: Vec<IndexMap<String, f64>> =
        populations.iter().map(|p| calculate_activity_duration_by_act(p, activity_to_exclude)).collect();
    let act_title = match activity_to_exclude {
        Some(e) => format!("activities by type (excl {e})"),
        None => "activities by type".to_string(),
    };
    (
        stacked_bars("legs by mode", &names, &legs),
        stacked_bars(&act_title, &names, &acts),
        pivot(&names, &legs),
        pivot(&names, &acts),
    )
}
