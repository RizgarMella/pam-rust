//! Plots of activity plans.
use super::{SET3, TAB20, esc, rgb};
use crate::activity::{Plan, PlanComponent};
use crate::core::{Household, Person, Population};
use crate::error::{PamError, Result};
use crate::geom::{RowGeometry, write_geojson};
use crate::planner::encoder::PlansOneHotEncoder;
use crate::table::{Cell, Record, Table};
use crate::text::title;
use crate::variables::{DEFAULT_ACTIVITIES_FONTSIZE, DEFAULT_ACTIVITIES_PLOT_WIDTH};
use indexmap::IndexMap;

/// One bar of an activity plot.
#[derive(Debug, Clone)]
pub struct PlanRow {
    /// The person the bar belongs to.
    pub pid: String,
    /// Activity type in title case (legs are `Travel`).
    pub act: String,
    /// Mode of travel, for legs.
    pub mode: Option<String>,
    /// Hours since midnight.
    pub start_time: f64,
    /// Hours since midnight.
    pub end_time: f64,
    /// Duration in hours.
    pub dur: f64,
}

/// Tabular description of a plan for plotting.
pub fn build_plan_df(plan: &Plan, pid: &str) -> Vec<PlanRow> {
    plan.day
        .iter()
        .map(|c| PlanRow {
            pid: pid.to_string(),
            act: title(&c.act().to_lowercase()),
            mode: match c {
                PlanComponent::Leg(l) => l.mode.as_ref().map(|m| title(&m.to_lowercase())),
                _ => None,
            },
            start_time: c.start_time().hour() as f64 + c.start_time().minute() as f64 / 60.0,
            end_time: c.end_time().hour() as f64 + c.end_time().minute() as f64 / 60.0,
            dur: c.duration().total_seconds() / 3600.0,
        })
        .collect()
}

/// The bars for one person's plan: one per activity and one per leg.
pub fn build_person_df(person: &Person) -> Vec<PlanRow> {
    build_plan_df(&person.plan, &person.pid)
}

/// Colour of each activity type: `Set3` colours (reversed) in order of
/// appearance, with travel in dark grey.
pub fn build_cmap(rows: &[PlanRow]) -> IndexMap<String, (f64, f64, f64)> {
    let mut cmap = IndexMap::new();
    for r in rows {
        if !cmap.contains_key(&r.act) {
            let i = cmap.len() % SET3.len();
            cmap.insert(r.act.clone(), SET3[SET3.len() - 1 - i]);
        }
    }
    cmap.insert("Travel".to_string(), (0.3, 0.3, 0.3));
    cmap
}

/// Options for [`plot_activities`].
#[derive(Debug, Clone)]
pub struct ActivityPlotOptions {
    /// Colour (red, green, blue, each 0 to 1) for each activity type. Colours are chosen
    /// automatically if not given.
    pub cmap: Option<IndexMap<String, (f64, f64, f64)>>,
    /// Plot width (in the reference units of 16 for a full width figure).
    pub width: f64,
    /// Whether to draw the key to the colours.
    pub legend: bool,
    /// Size of the labels on the bars. Scaled from the plot width if not given.
    pub label_fontsize: Option<f64>,
}

impl Default for ActivityPlotOptions {
    fn default() -> Self {
        ActivityPlotOptions { cmap: None, width: DEFAULT_ACTIVITIES_PLOT_WIDTH, legend: true, label_fontsize: None }
    }
}

/// Plot plans as horizontal bars over a 24 hour axis, one row per person.
/// Returns an SVG document.
pub fn plot_activities(rows: &[PlanRow], opts: &ActivityPlotOptions) -> String {
    let cmap = opts.cmap.clone().unwrap_or_else(|| build_cmap(rows));
    let fontscale = opts.width / DEFAULT_ACTIVITIES_PLOT_WIDTH;
    let fontsize = DEFAULT_ACTIVITIES_FONTSIZE * fontscale * 1.33;
    let mut pids: Vec<&String> = Vec::new();
    for r in rows {
        if !pids.contains(&&r.pid) {
            pids.push(&r.pid);
        }
    }
    let px = 72.0;
    let w = opts.width * px;
    let (margin, row_h, bar_h) = (20.0, 1.25 * px, 0.6 * px);
    let legend_h = if opts.legend { 40.0 } else { 0.0 };
    let h = 0.5 * px + row_h * pids.len() as f64 + legend_h;
    let plot_w = w - 2.0 * margin;
    let x_of = |hours: f64| margin + hours / 24.0 * plot_w;
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.0} {h:.0}\" font-family=\"sans-serif\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n"
    );
    // bars beyond 24 hours are clipped to the axis, as the reference plot does
    s.push_str(&format!(
        "<clipPath id=\"day\"><rect x=\"{:.1}\" y=\"0\" width=\"{:.1}\" height=\"{h:.0}\"/></clipPath>\n",
        margin - 1.0,
        plot_w + 2.0
    ));
    for (i, pid) in pids.iter().enumerate() {
        let top = 10.0 + i as f64 * row_h;
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"{fontsize:.1}\">Person ID: {}</text>\n",
            w / 2.0,
            top + fontsize,
            esc(pid)
        ));
        let bar_top = top + fontsize + 6.0;
        s.push_str("<g clip-path=\"url(#day)\">\n");
        for r in rows.iter().filter(|r| &&r.pid == pid) {
            let c = cmap.get(&r.act).copied().unwrap_or((0.8, 0.8, 0.8));
            let (x0, bw) = (x_of(r.start_time), r.dur / 24.0 * plot_w);
            s.push_str(&format!(
                "<rect x=\"{x0:.2}\" y=\"{bar_top:.1}\" width=\"{bw:.2}\" height=\"{bar_h:.1}\" fill=\"{}\" stroke=\"black\" stroke-width=\"2\"/>\n",
                rgb(c)
            ));
            let luminance = (c.0 * 0.2126 + c.1 * 0.7152 + c.2 * 0.0722) * 255.0;
            let colour = if luminance < 140.0 { "white" } else { "black" };
            let fs = opts.label_fontsize.map(|f| f * 1.33).unwrap_or(fontsize);
            let scaled = r.dur * opts.width / DEFAULT_ACTIVITIES_PLOT_WIDTH;
            let (cx, cy) = (x0 + bw / 2.0, bar_top + bar_h / 2.0);
            if scaled >= 2.0 {
                s.push_str(&format!(
                    "<text x=\"{cx:.1}\" y=\"{cy:.1}\" text-anchor=\"middle\" dominant-baseline=\"central\" font-size=\"{fs:.1}\" fill=\"{colour}\">{}</text>\n",
                    esc(&r.act)
                ));
            } else if scaled >= 0.5 {
                s.push_str(&format!(
                    "<text x=\"{cx:.1}\" y=\"{cy:.1}\" text-anchor=\"middle\" dominant-baseline=\"central\" font-size=\"{fs:.1}\" fill=\"{colour}\" transform=\"rotate(-90 {cx:.1} {cy:.1})\">{}</text>\n",
                    esc(&r.act)
                ));
            }
        }
        s.push_str("</g>\n");
        if i + 1 == pids.len() {
            for hour in 0..=24 {
                let x = x_of(hour as f64);
                let y = bar_top + bar_h + 4.0;
                s.push_str(&format!(
                    "<line x1=\"{x:.1}\" y1=\"{y:.1}\" x2=\"{x:.1}\" y2=\"{:.1}\" stroke=\"black\"/>\n<text x=\"{x:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"{fontsize:.1}\">{hour}</text>\n",
                    y + 4.0,
                    y + 6.0 + fontsize
                ));
            }
        }
    }
    if opts.legend {
        let n = cmap.len().max(1) as f64;
        let y = h - 18.0;
        for (i, (act, c)) in cmap.iter().enumerate() {
            let x = margin + (i as f64 + 0.15) * plot_w / n;
            s.push_str(&format!(
                "<rect x=\"{x:.1}\" y=\"{:.1}\" width=\"22\" height=\"12\" fill=\"{}\" stroke=\"black\"/>\n<text x=\"{:.1}\" y=\"{y:.1}\" font-size=\"{:.1}\">{}</text>\n",
                y - 11.0,
                rgb(*c),
                x + 28.0,
                fontsize * 1.1,
                esc(act)
            ));
        }
    }
    s.push_str("</svg>\n");
    s
}

/// Draw one plan as a row of bars through the day. Returns the figure as SVG.
pub fn plot_plan(plan: &Plan, opts: &ActivityPlotOptions) -> String {
    plot_activities(&build_plan_df(plan, "sample"), opts)
}
/// Draw one person's plan. Returns the figure as SVG.
pub fn plot_person(person: &Person, opts: &ActivityPlotOptions) -> String {
    plot_activities(&build_person_df(person), opts)
}
/// Draw several people's plans, one row each. Returns the figure as SVG.
pub fn plot_persons(persons: &[&Person], opts: &ActivityPlotOptions) -> String {
    let rows: Vec<PlanRow> = persons.iter().flat_map(|p| build_person_df(p)).collect();
    plot_activities(&rows, opts)
}
/// Draw the plans of everyone in a household, one row each. Returns the figure as SVG.
pub fn plot_household(household: &Household, opts: &ActivityPlotOptions) -> String {
    let rows: Vec<PlanRow> = household.people.values().flat_map(build_person_df).collect();
    plot_activities(&rows, opts)
}

/// Number of plans in each activity type at each minute of the day:
/// `(labels, freqs[label][minute])`.
pub fn activity_breakdown(plans: &[&Plan], activity_classes: &[String]) -> Result<(Vec<String>, Vec<Vec<f64>>)> {
    let encoder = PlansOneHotEncoder::new(activity_classes);
    let labels = encoder.plan_encoder.activity_encoder.labels.clone();
    let encoded = encoder.encode(plans)?;
    let minutes = encoded.iter().map(|p| p.first().map(|r| r.len()).unwrap_or(0)).max().unwrap_or(0);
    let mut freqs = vec![vec![0.0; minutes]; labels.len()];
    for plan in &encoded {
        for (l, row) in plan.iter().enumerate() {
            for (m, on) in row.iter().enumerate() {
                if *on {
                    freqs[l][m] += 1.0;
                }
            }
        }
    }
    Ok((labels, freqs))
}

/// Stacked area plot of the breakdown of activities taking place every
/// minute. Returns an SVG document.
pub fn plot_activity_breakdown_area(
    plans: &[&Plan],
    activity_classes: &[String],
    normalize: bool,
    legend: bool,
) -> Result<String> {
    let (labels, mut freqs) = activity_breakdown(plans, activity_classes)?;
    let minutes = freqs.first().map(|r| r.len()).unwrap_or(0);
    if minutes == 0 {
        return Err(PamError::InvalidValue("No plans to plot".into()));
    }
    let totals: Vec<f64> = (0..minutes).map(|m| freqs.iter().map(|r| r[m]).sum()).collect();
    if normalize {
        for row in freqs.iter_mut() {
            for (m, v) in row.iter_mut().enumerate() {
                if totals[m] > 0.0 {
                    *v /= totals[m];
                }
            }
        }
    }
    let y_max = if normalize { 1.0 } else { totals.iter().copied().fold(0.0, f64::max).max(1.0) };
    let (w, h, left, bottom, right) = (760.0, 400.0, 60.0, 40.0, if legend { 150.0 } else { 20.0 });
    let (pw, ph) = (w - left - right, h - bottom - 20.0);
    let x_of = |m: f64| left + m / minutes as f64 * pw;
    let y_of = |v: f64| 20.0 + ph - v / y_max * ph;
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"sans-serif\" font-size=\"11\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n"
    );
    let mut base = vec![0.0; minutes];
    for (l, row) in freqs.iter().enumerate() {
        let top: Vec<f64> = base.iter().zip(row).map(|(b, v)| b + v).collect();
        let mut pts: Vec<String> = (0..minutes).map(|m| format!("{:.1},{:.1}", x_of(m as f64), y_of(top[m]))).collect();
        pts.extend((0..minutes).rev().map(|m| format!("{:.1},{:.1}", x_of(m as f64), y_of(base[m]))));
        s.push_str(&format!("<polygon points=\"{}\" fill=\"{}\"/>\n", pts.join(" "), rgb(TAB20[l % TAB20.len()])));
        base = top;
    }
    s.push_str(&format!(
        "<rect x=\"{left}\" y=\"20\" width=\"{pw}\" height=\"{ph}\" fill=\"none\" stroke=\"black\"/>\n"
    ));
    for hour in (0..=24).step_by(4) {
        let x = x_of(hour as f64 * 60.0);
        s.push_str(&format!(
            "<text x=\"{x:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{:02}:00</text>\n",
            h - bottom + 16.0,
            hour
        ));
    }
    for k in 0..=4 {
        let v = y_max * k as f64 / 4.0;
        let label = if normalize { format!("{:.0}%", v * 100.0) } else { format!("{v:.0}") };
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{label}</text>\n",
            left - 6.0,
            y_of(v) + 4.0
        ));
    }
    if legend {
        for (l, label) in labels.iter().enumerate() {
            let y = h - bottom - 14.0 * (l as f64 + 1.0);
            s.push_str(&format!(
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"14\" height=\"10\" fill=\"{}\"/>\n<text x=\"{:.1}\" y=\"{:.1}\">{}</text>\n",
                w - right + 10.0,
                y - 9.0,
                rgb(TAB20[l % TAB20.len()]),
                w - right + 30.0,
                y,
                esc(label)
            ));
        }
    }
    s.push_str("</svg>\n");
    Ok(s)
}

/// Write the legs of a population as GeoJSON lines with their attributes
///. Legs need point
/// locations. With both `from_epsg` and `to_epsg` the geometry is reprojected.
pub fn write_travel_geojson(
    population: &Population,
    path: &str,
    from_epsg: Option<&str>,
    to_epsg: Option<&str>,
) -> Result<()> {
    let (table, geoms) = build_travel_table(population.people().map(|(hid, _, p)| (hid.as_str(), p)))?;
    let to = if from_epsg.is_some() { to_epsg } else { None };
    write_geojson(&table, &geoms, path, from_epsg, to)
}

/// As [`write_travel_geojson`] in a chosen geospatial format.
pub fn write_travel_geo(
    population: &Population,
    path: &str,
    from_epsg: Option<&str>,
    to_epsg: Option<&str>,
    format: crate::geoformats::GeoFormat,
) -> Result<()> {
    let (table, geoms) = build_travel_table(population.people().map(|(hid, _, p)| (hid.as_str(), p)))?;
    let to = if from_epsg.is_some() { to_epsg } else { None };
    crate::geoformats::write_geo(&table, &geoms, path, from_epsg, to, format)
}

/// The legs of some people as a table of attributes with a line geometry
/// per row. People are
/// given with their household id. Legs need point locations; an S2 cell can
/// be turned into a point with [`crate::Point::from_s2_cell`].
pub fn build_travel_table<'a>(
    people: impl IntoIterator<Item = (&'a str, &'a Person)>,
) -> Result<(Table, Vec<Option<RowGeometry>>)> {
    let mut records: Vec<Record> = Vec::new();
    let mut geoms = Vec::new();
    for (hid, person) in people {
        let pid = &person.pid;
        for leg in person.legs() {
            let (Some(a), Some(b)) = (leg.start_location.loc, leg.end_location.loc) else {
                return Err(PamError::InvalidValue(
                    "To create travel geometry you need specific locations. Make sure Legs have point locations defined.".into(),
                ));
            };
            let mut r = Record::new();
            r.insert("mode".into(), Cell::opt_str(leg.mode.as_deref()));
            r.insert("purp".into(), Cell::opt_str(leg.purp.as_deref()));
            r.insert("seq".into(), Cell::opt_int(leg.seq));
            r.insert("freq".into(), Cell::from_num(leg.freq));
            r.insert("start_time".into(), Cell::DateTime(leg.start_time));
            r.insert("end_time".into(), Cell::DateTime(leg.end_time));
            r.insert("distance".into(), leg.distance().map(Cell::Float).unwrap_or(Cell::Null));
            r.insert("service_id".into(), Cell::opt_str(leg.service_id().as_deref()));
            r.insert("route_id".into(), Cell::opt_str(leg.route_id().as_deref()));
            r.insert("o_stop".into(), Cell::opt_str(leg.o_stop().as_deref()));
            r.insert("d_stop".into(), Cell::opt_str(leg.d_stop().as_deref()));
            r.insert("network_route".into(), Cell::Str(leg.network_route().join(" ")));
            r.insert("pid".into(), Cell::Str(pid.clone()));
            r.insert("hid".into(), Cell::Str(hid.to_string()));
            records.push(r);
            geoms.push(Some(RowGeometry::Line(a, b)));
        }
    }
    Ok((Table::from_records(&records), geoms))
}
