//! Further plots: tiled activity breakdowns, duration totals, tour
//! validation maps and the interactive travel map.
use super::plans::plot_activity_breakdown_area;
use super::stats::{calculate_total_activity_duration, calculate_total_leg_duration};
use super::{esc, rgb};
use crate::activity::Plan;
use crate::core::{Person, Population};
use crate::error::{PamError, Result};
use crate::geom::{GeoTable, Transformer, to_multipolygon};
use crate::samplers::tour::{PivotDistributionSampler, TourOdRow, ValidateTourOD};
use geo::{BoundingRect, Geometry};
use indexmap::IndexMap;

fn svg_open(w: f64, h: f64) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"sans-serif\" font-size=\"11\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n"
    )
}

/// Place a standalone SVG document inside another at `(x, y)` scaled to `w`.
fn embed(child: &str, x: f64, y: f64, w: f64, h: f64) -> String {
    let dims = |name: &str| -> f64 {
        child
            .split(&format!("{name}=\""))
            .nth(1)
            .and_then(|s| s.split('"').next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(100.0)
    };
    let (cw, ch) = (dims("width"), dims("height"));
    let body = child.split_once('>').map(|x| x.1).unwrap_or("").trim_end().trim_end_matches("</svg>");
    format!(
        "<svg x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" viewBox=\"0 0 {cw} {ch}\">{body}</svg>\n"
    )
}

/// Tiled area plots (two per row) of the breakdown of activities taking
/// place every minute, one tile per group of plans.
pub fn plot_activity_breakdown_area_tiles<K: std::fmt::Display>(
    plans: &IndexMap<K, Vec<&Plan>>,
    activity_classes: &[String],
) -> Result<String> {
    if plans.is_empty() {
        return Err(PamError::InvalidValue("No plans to plot".into()));
    }
    let nrows = plans.len().div_ceil(2);
    let (tw, th) = (480.0, 270.0);
    let (w, h) = (2.0 * tw + 20.0, nrows as f64 * th + 10.0);
    let mut s = svg_open(w, h);
    let last = plans.len() - 1;
    for (i, (k, v)) in plans.iter().enumerate() {
        let (x, y) = (10.0 + (i % 2) as f64 * tw, (i / 2) as f64 * th + 22.0);
        let tile = plot_activity_breakdown_area(v, activity_classes, true, i == last)?;
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"13\">Cluster {} - {} plans</text>\n",
            x + tw / 2.0,
            y - 6.0,
            esc(&k.to_string()),
            v.len()
        ));
        s.push_str(&embed(&tile, x, y, tw - 10.0, th - 30.0));
    }
    s.push_str("</svg>\n");
    Ok(s)
}

fn simple_bars(title: &str, y_label: &str, names: &[String], values: &[f64], line: bool) -> String {
    let (w, h, left, bottom, top) = (640.0, 380.0, 70.0, 50.0, 40.0);
    let (pw, ph) = (w - left - 20.0, h - bottom - top);
    let max = values.iter().copied().fold(0.0, f64::max).max(1e-12);
    let n = names.len().max(1) as f64;
    let mut s = svg_open(w, h);
    s.push_str(&format!(
        "<text x=\"{:.1}\" y=\"22\" text-anchor=\"middle\" font-size=\"14\">{}</text>\n",
        left + pw / 2.0,
        esc(title)
    ));
    let mut pts = Vec::new();
    let every = (names.len() / 12).max(1);
    for (i, (name, v)) in names.iter().zip(values).enumerate() {
        let (x, bw) = (left + (i as f64 + 0.1) * pw / n, 0.8 * pw / n);
        let y = top + ph - v / max * ph;
        s.push_str(&format!(
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{bw:.1}\" height=\"{:.1}\" fill=\"rgb(31,119,180)\"/>\n",
            (top + ph - y).max(0.0)
        ));
        if i % every == 0 {
            s.push_str(&format!(
                "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>\n",
                x + bw / 2.0,
                top + ph + 16.0,
                esc(name)
            ));
        }
        pts.push(format!("{:.1},{y:.1}", x + bw / 2.0));
    }
    if line {
        s.push_str(&format!(
            "<polyline points=\"{}\" fill=\"none\" stroke=\"orange\" stroke-width=\"1.5\"/>\n",
            pts.join(" ")
        ));
    }
    for k in 0..=4 {
        let v = max * k as f64 / 4.0;
        let label = if max >= 10.0 { format!("{v:.0}") } else { format!("{v:.3}") };
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{label}</text>\n",
            left - 6.0,
            top + ph - ph * k as f64 / 4.0 + 4.0
        ));
    }
    s.push_str(&format!(
        "<text x=\"16\" y=\"{0:.1}\" transform=\"rotate(-90 16 {0:.1})\" text-anchor=\"middle\">{1}</text>\n<line x1=\"{left}\" y1=\"{2:.1}\" x2=\"{3:.1}\" y2=\"{2:.1}\" stroke=\"black\"/>\n</svg>\n",
        top + ph / 2.0,
        esc(y_label),
        top + ph,
        left + pw
    ));
    s
}

fn population_names(populations: &[&Population]) -> Vec<String> {
    populations.iter().enumerate().map(|(i, p)| p.name.clone().unwrap_or_else(|| i.to_string())).collect()
}

/// Bar chart of the total activity duration (hours) of each population.
pub fn plot_activity_duration(populations: &[&Population], exclude: Option<&str>) -> String {
    let values: Vec<f64> = populations.iter().map(|p| calculate_total_activity_duration(p, exclude)).collect();
    let title = match exclude {
        Some(e) => format!("activity duration (excl {e})"),
        None => "activity duration".to_string(),
    };
    simple_bars(&title, "duration (hours)", &population_names(populations), &values, false)
}

/// Bar chart of the total travel duration (hours) of each population.
pub fn plot_leg_duration(populations: &[&Population]) -> String {
    let values: Vec<f64> = populations.iter().map(|p| calculate_total_leg_duration(p)).collect();
    simple_bars("leg duration", "duration (hours)", &population_names(populations), &values, false)
}

impl PivotDistributionSampler {
    /// Bar and line plot of the distribution, to check it against expected
    /// demand.
    pub fn plot(&self, plot_title: &str, x_label: &str, y_label: &str) -> String {
        let names: Vec<String> = self.demand.keys().map(|k| k.to_string()).collect();
        let values: Vec<f64> = self.demand.values().copied().collect();
        let mut s = simple_bars(plot_title, y_label, &names, &values, true);
        let end = s.rfind("</svg>").unwrap_or(s.len());
        s.insert_str(end, &format!("<text x=\"345\" y=\"372\" text-anchor=\"middle\">{}</text>\n", esc(x_label)));
        s
    }
}

/// The matplotlib `coolwarm` colour map (sampled).
fn coolwarm(t: f64) -> (f64, f64, f64) {
    const STOPS: [(f64, f64, f64); 9] = [
        (0.2298, 0.2987, 0.7537),
        (0.4044, 0.5346, 0.9320),
        (0.6037, 0.7315, 0.9996),
        (0.7867, 0.8448, 0.9398),
        (0.8674, 0.8644, 0.8626),
        (0.9584, 0.7697, 0.6780),
        (0.9566, 0.5980, 0.4773),
        (0.8704, 0.3761, 0.3020),
        (0.7057, 0.0156, 0.1502),
    ];
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.5 } * 8.0;
    let i = (t.floor() as usize).min(7);
    let f = t - i as f64;
    let (a, b) = (STOPS[i], STOPS[i + 1]);
    (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f, a.2 + (b.2 - a.2) * f)
}

fn choropleth(
    zones: &[(String, Geometry<f64>)],
    values: &IndexMap<String, f64>,
    x0: f64,
    y0: f64,
    w: f64,
    h: f64,
    title: &str,
) -> (String, f64, f64) {
    let mut s = format!(
        "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"14\">{}</text>\n",
        x0 + w / 2.0,
        y0 - 8.0,
        esc(title)
    );
    let mut bb: Option<(f64, f64, f64, f64)> = None;
    for (_, g) in zones {
        if let Some(r) = g.bounding_rect() {
            let b = bb.get_or_insert((r.min().x, r.min().y, r.max().x, r.max().y));
            *b = (b.0.min(r.min().x), b.1.min(r.min().y), b.2.max(r.max().x), b.3.max(r.max().y));
        }
    }
    let Some((minx, miny, maxx, maxy)) = bb else { return (s, 0.0, 1.0) };
    let scale = (w / (maxx - minx).max(1e-12)).min(h / (maxy - miny).max(1e-12));
    let (ox, oy) = (x0 + (w - (maxx - minx) * scale) / 2.0, y0 + (h - (maxy - miny) * scale) / 2.0);
    let vals: Vec<f64> = zones.iter().filter_map(|(z, _)| values.get(z).copied()).filter(|v| v.is_finite()).collect();
    let lo = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let (lo, hi) = if lo.is_finite() { (lo, hi) } else { (0.0, 1.0) };
    for (zone, g) in zones {
        let Some(mp) = to_multipolygon(g) else { continue };
        let fill = match values.get(zone) {
            Some(v) if v.is_finite() => rgb(coolwarm(if hi > lo { (v - lo) / (hi - lo) } else { 0.5 })),
            _ => "rgb(230,230,230)".to_string(),
        };
        let mut d = String::new();
        for poly in &mp.0 {
            for ring in std::iter::once(poly.exterior()).chain(poly.interiors()) {
                for (i, c) in ring.coords().enumerate() {
                    d.push_str(&format!(
                        "{}{:.1},{:.1} ",
                        if i == 0 { "M" } else { "L" },
                        ox + (c.x - minx) * scale,
                        oy + (maxy - c.y) * scale
                    ));
                }
                d.push_str("Z ");
            }
        }
        s.push_str(&format!("<path d=\"{d}\" fill=\"{fill}\" fill-rule=\"evenodd\" stroke=\"white\" stroke-width=\"0.5\"><title>{}: {}</title></path>\n", esc(zone), values.get(zone).copied().unwrap_or(f64::NAN)));
    }
    (s, lo, hi)
}

fn colourbar(x: f64, y: f64, h: f64, lo: f64, hi: f64) -> String {
    let mut s = String::new();
    for i in 0..50 {
        let t = 1.0 - i as f64 / 49.0;
        s.push_str(&format!(
            "<rect x=\"{x:.1}\" y=\"{:.1}\" width=\"16\" height=\"{:.1}\" fill=\"{}\"/>\n",
            y + i as f64 * h / 50.0,
            h / 50.0 + 0.5,
            rgb(coolwarm(t))
        ));
    }
    for k in 0..=4 {
        let t = k as f64 / 4.0;
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\">{:.4}</text>\n",
            x + 20.0,
            y + h - t * h + 4.0,
            lo + (hi - lo) * t
        ));
    }
    s
}

fn two_maps(
    zones: &[(String, Geometry<f64>)],
    a: (&str, IndexMap<String, f64>),
    b: (&str, IndexMap<String, f64>),
) -> String {
    let (w, h) = (1100.0, 520.0);
    let mut s = svg_open(w, h);
    let (left, _, _) = choropleth(zones, &a.1, 10.0, 40.0, 480.0, 460.0, a.0);
    let (right, lo, hi) = choropleth(zones, &b.1, 510.0, 40.0, 480.0, 460.0, b.0);
    s.push_str(&left);
    s.push_str(&right);
    // the colour bar describes the right-hand map
    s.push_str(&colourbar(1010.0, 110.0, 320.0, lo, hi));
    s.push_str("</svg>\n");
    s
}

/// Zone geometries keyed by id, for the tour validation maps.
pub fn zone_geometries(zones: &GeoTable, id_field: Option<&str>) -> Vec<(String, Geometry<f64>)> {
    zones.ids(id_field).into_iter().zip(zones.features.iter().map(|f| f.geometry.clone())).collect()
}

/// A measure of [`ValidateTourOD`] that can be mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TourMeasure {
    /// Trips starting in the zone.
    OriginTrips,
    /// Trips ending in the zone.
    DestinationTrips,
    /// Density of sampled tour origins in the zone.
    OriginDensity,
    /// Density of sampled tour destinations in the zone.
    DestinationDensity,
    /// Density of trip starts in the zone, from the trips data.
    OriginTripDensity,
    /// Density of trip ends in the zone, from the trips data.
    DestinationTripDensity,
    /// Difference between the sampled origin density and the trips data.
    OriginDiff,
    /// Difference between the sampled destination density and the trips data.
    DestinationDiff,
}

impl TourMeasure {
    fn of(self, r: &TourOdRow) -> f64 {
        match self {
            TourMeasure::OriginTrips => r.origin_trips,
            TourMeasure::DestinationTrips => r.destination_trips,
            TourMeasure::OriginDensity => r.origin_density,
            TourMeasure::DestinationDensity => r.destination_density,
            TourMeasure::OriginTripDensity => r.origin_trip_density,
            TourMeasure::DestinationTripDensity => r.destination_trip_density,
            TourMeasure::OriginDiff => r.origin_diff,
            TourMeasure::DestinationDiff => r.destination_diff,
        }
    }
}

fn polyfit1(x: &[f64], y: &[f64]) -> (f64, f64) {
    let n = x.len() as f64;
    let (mx, my) = (x.iter().sum::<f64>() / n, y.iter().sum::<f64>() / n);
    let sxx: f64 = x.iter().map(|v| (v - mx).powi(2)).sum();
    let sxy: f64 = x.iter().zip(y).map(|(a, b)| (a - mx) * (b - my)).sum();
    let m = if sxx > 0.0 { sxy / sxx } else { 0.0 };
    (m, my - m * mx)
}

fn scatter(x: &[f64], y: &[f64], x0: f64, title: &str) -> String {
    let (top, pw, ph) = (40.0, 420.0, 340.0);
    let left = x0 + 60.0;
    let max = |v: &[f64]| v.iter().copied().fold(0.0, f64::max).max(1e-12) * 1.05;
    let (xm, ym) = (max(x), max(y));
    let (m, b) = polyfit1(x, y);
    let px = |v: f64| left + v / xm * pw;
    let py = |v: f64| top + ph - (v / ym).clamp(-0.05, 1.05) * ph;
    let mut s = format!(
        "<text x=\"{:.1}\" y=\"24\" text-anchor=\"middle\" font-size=\"14\">{}</text>\n<rect x=\"{left}\" y=\"{top}\" width=\"{pw}\" height=\"{ph}\" fill=\"none\" stroke=\"black\"/>\n",
        left + pw / 2.0,
        esc(title)
    );
    for (a, c) in x.iter().zip(y) {
        s.push_str(&format!(
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"3.5\" fill=\"rgb(31,119,180)\"/>\n",
            px(*a),
            py(*c)
        ));
    }
    s.push_str(&format!(
        "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"rgb(31,119,180)\" stroke-width=\"1.5\"/>\n<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">y = {m:.2} + {b:.2}*x</text>\n",
        px(0.0),
        py(b),
        px(xm),
        py(m * xm + b),
        left + pw - 8.0,
        top + ph - 8.0
    ));
    for k in 0..=4 {
        let t = k as f64 / 4.0;
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{:.3}</text>\n<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{:.3}</text>\n",
            px(xm * t),
            top + ph + 16.0,
            xm * t,
            left - 6.0,
            py(ym * t) + 4.0,
            ym * t
        ));
    }
    s
}

impl ValidateTourOD {
    fn column(&self, m: TourMeasure) -> IndexMap<String, f64> {
        self.od_density.iter().map(|(z, r)| (z.clone(), m.of(r))).collect()
    }

    /// Side-by-side maps of an input density and the resulting trips, to
    /// check trips spatially align with input densities.
    pub fn plot_validate_spatial_density(
        &self,
        zones: &[(String, Geometry<f64>)],
        title_1: &str,
        title_2: &str,
        density_metric: TourMeasure,
        density_trips: TourMeasure,
    ) -> String {
        two_maps(zones, (title_1, self.column(density_metric)), (title_2, self.column(density_trips)))
    }

    /// Scatter plots (with fitted lines) of input density against trip
    /// density, for origins and destinations.
    pub fn plot_compare_density(&self, title_1: &str, title_2: &str) -> String {
        let col = |m: TourMeasure| -> Vec<f64> { self.od_density.values().map(|r| m.of(r)).collect() };
        let mut s = svg_open(1020.0, 420.0);
        s.push_str(&scatter(&col(TourMeasure::OriginDensity), &col(TourMeasure::OriginTripDensity), 0.0, title_1));
        s.push_str(&scatter(
            &col(TourMeasure::DestinationDensity),
            &col(TourMeasure::DestinationTripDensity),
            510.0,
            title_2,
        ));
        s.push_str("</svg>\n");
        s
    }

    /// Maps of the difference between input and output densities.
    pub fn plot_density_difference(&self, zones: &[(String, Geometry<f64>)], title_1: &str, title_2: &str) -> String {
        two_maps(
            zones,
            (title_1, self.column(TourMeasure::OriginDiff)),
            (title_2, self.column(TourMeasure::DestinationDiff)),
        )
    }
}

/// What to colour the legs of a travel map by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourBy {
    /// By mode of travel.
    Mode,
    /// By the purpose of the trip.
    Purpose,
    /// By person.
    Person,
    /// By household.
    Household,
}

/// An interactive map of the travel legs of some people, as a standalone
/// HTML page.
///
/// Legs need point locations in the `epsg` coordinate system (for example
/// `"EPSG:27700"`). Legs are grouped by `colour_by`; each group can be
/// switched on and off, and hovering a leg shows its details. The page loads
/// the Leaflet library and OpenStreetMap tiles when online, and otherwise
/// draws the legs on a plain background.
pub fn plot_travel_plans_html<'a>(
    people: impl IntoIterator<Item = (&'a str, &'a Person)>,
    epsg: &str,
    colour_by: ColourBy,
    cmap: Option<&IndexMap<String, String>>,
) -> Result<String> {
    let transformer = Transformer::new(epsg, "EPSG:4326")?;
    let mut groups: IndexMap<String, Vec<String>> = IndexMap::new();
    for (hid, person) in people {
        for leg in person.legs() {
            let (Some(a), Some(b)) = (leg.start_location.loc, leg.end_location.loc) else {
                return Err(PamError::InvalidValue(
                    "To create travel geometry you need specific locations. Make sure Legs have point locations defined.".into(),
                ));
            };
            let (a, b) = (transformer.transform(a)?, transformer.transform(b)?);
            let mode = leg.mode.as_deref().unwrap_or("");
            let purp = leg.purp.as_deref().unwrap_or("");
            let key = match colour_by {
                ColourBy::Mode => mode,
                ColourBy::Purpose => purp,
                ColourBy::Person => person.pid.as_str(),
                ColourBy::Household => hid,
            };
            let tip = format!(
                "pid: {}<br>hid: {}<br>seq: {}<br>mode: {}<br>purpose: {}<br>{} to {}",
                esc(&person.pid),
                esc(hid),
                leg.seq.map(|s| s.to_string()).unwrap_or_default(),
                esc(mode),
                esc(purp),
                leg.start_time.time_str(),
                leg.end_time.time_str()
            );
            groups.entry(key.to_string()).or_default().push(format!(
                "[{:.6},{:.6},{:.6},{:.6},{}]",
                a.y,
                a.x,
                b.y,
                b.x,
                serde_json::Value::String(tip)
            ));
        }
    }
    let palette = super::TAB20;
    let data: Vec<String> = groups
        .iter()
        .enumerate()
        .map(|(i, (name, legs))| {
            let colour =
                cmap.and_then(|c| c.get(name)).cloned().unwrap_or_else(|| rgb(palette[(i * 2) % palette.len()]));
            format!(
                "{{\"name\":{},\"colour\":{},\"legs\":[{}]}}",
                serde_json::Value::String(name.clone()),
                serde_json::Value::String(colour),
                legs.join(",")
            )
        })
        .collect();
    // "</" must not appear inside the inline script
    let data = format!("[{}]", data.join(",")).replace("</", "<\\/");
    Ok(MAP_PAGE.replace("__DATA__", &data))
}

/// Interactive travel map of a whole population; see
/// [`plot_travel_plans_html`].
pub fn plot_population_travel_html(population: &Population, epsg: &str, colour_by: ColourBy) -> Result<String> {
    plot_travel_plans_html(population.people().map(|(hid, _, p)| (hid.as_str(), p)), epsg, colour_by, None)
}

const MAP_PAGE: &str = r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Travel plans</title>
<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.css">
<style>
html,body{margin:0;height:100%;font-family:sans-serif;font-size:13px}
#map{position:absolute;inset:0;background:#f4f4f2}
#legend{position:absolute;top:10px;right:10px;z-index:1000;background:rgba(255,255,255,.92);padding:8px 10px;border-radius:6px;max-height:80%;overflow:auto;box-shadow:0 1px 4px rgba(0,0,0,.3)}
#legend label{display:block;white-space:nowrap;cursor:pointer}
#legend i{display:inline-block;width:18px;height:4px;margin:0 6px 2px 4px;vertical-align:middle}
#tip{position:absolute;z-index:1001;display:none;background:#fff;border:1px solid #999;padding:4px 6px;border-radius:4px;pointer-events:none}
canvas{width:100%;height:100%}
</style></head><body>
<div id="map"></div><div id="legend"></div><div id="tip"></div>
<script src="https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.js"></script>
<script>
const groups = __DATA__;
const legend = document.getElementById('legend');
const on = groups.map(() => true);
let redraw = () => {};
groups.forEach((g, i) => {
  const l = document.createElement('label');
  const c = document.createElement('input'); c.type = 'checkbox'; c.checked = true;
  c.onchange = () => { on[i] = c.checked; redraw(); };
  const sw = document.createElement('i'); sw.style.background = g.colour;
  l.append(c, sw, document.createTextNode(g.name + ' (' + g.legs.length + ')'));
  legend.append(l);
});
let s = 90, w = 180, n = -90, e = -180;
groups.forEach(g => g.legs.forEach(q => { s = Math.min(s, q[0], q[2]); n = Math.max(n, q[0], q[2]); w = Math.min(w, q[1], q[3]); e = Math.max(e, q[1], q[3]); }));
if (window.L) {
  const map = L.map('map', {preferCanvas: true});
  L.tileLayer('https://tile.openstreetmap.org/{z}/{x}/{y}.png', {maxZoom: 19, attribution: '&copy; OpenStreetMap contributors'}).addTo(map);
  const layers = groups.map(g => L.layerGroup(g.legs.map(q => L.polyline([[q[0], q[1]], [q[2], q[3]]], {color: g.colour, weight: 3, opacity: .75}).bindTooltip(q[4], {sticky: true}))).addTo(map));
  redraw = () => layers.forEach((l, i) => on[i] ? l.addTo(map) : l.remove());
  if (s <= n) map.fitBounds([[s, w], [n, e]], {padding: [20, 20]}); else map.setView([0, 0], 2);
} else {
  const holder = document.getElementById('map'), tip = document.getElementById('tip');
  const cv = document.createElement('canvas'); holder.append(cv);
  let segs = [];
  redraw = () => {
    const W = cv.width = holder.clientWidth * devicePixelRatio, H = cv.height = holder.clientHeight * devicePixelRatio;
    const k = Math.cos((s + n) / 2 * Math.PI / 180), pad = 30 * devicePixelRatio;
    const sc = Math.min((W - 2 * pad) / Math.max((e - w) * k, 1e-9), (H - 2 * pad) / Math.max(n - s, 1e-9));
    const X = lon => pad + (lon - w) * k * sc, Y = lat => H - pad - (lat - s) * sc;
    const ctx = cv.getContext('2d'); ctx.clearRect(0, 0, W, H); ctx.lineWidth = 2 * devicePixelRatio; ctx.globalAlpha = .75; segs = [];
    groups.forEach((g, i) => { if (!on[i]) return; ctx.strokeStyle = g.colour; ctx.beginPath();
      g.legs.forEach(q => { const a = [X(q[1]), Y(q[0])], b = [X(q[3]), Y(q[2])]; ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); segs.push([a, b, q[4]]); }); ctx.stroke(); });
  };
  cv.onmousemove = ev => {
    const p = [ev.offsetX * devicePixelRatio, ev.offsetY * devicePixelRatio]; let best = null, bd = 6 * devicePixelRatio;
    segs.forEach(([a, b, t]) => { const dx = b[0] - a[0], dy = b[1] - a[1], l2 = dx * dx + dy * dy || 1;
      const u = Math.max(0, Math.min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2)), d = Math.hypot(a[0] + u * dx - p[0], a[1] + u * dy - p[1]);
      if (d < bd) { bd = d; best = t; } });
    if (best) { tip.innerHTML = best; tip.style.display = 'block'; tip.style.left = ev.offsetX + 12 + 'px'; tip.style.top = ev.offsetY + 12 + 'px'; } else tip.style.display = 'none';
  };
  window.onresize = redraw; redraw();
}
</script></body></html>
"#;
