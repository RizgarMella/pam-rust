//! Plots: an interactive HTML report on a population ([`report`]), and
//! single figures as standalone SVG documents.
pub mod extra;
pub mod plans;
pub mod report;
pub mod stats;

pub use report::PlotReport;

pub use extra::{
    ColourBy, TourMeasure, plot_activity_breakdown_area_tiles, plot_activity_duration, plot_leg_duration,
    plot_population_travel_html, plot_travel_plans_html, zone_geometries,
};
pub use plans::{plot_activities, plot_activity_breakdown_area, plot_household, plot_person, plot_persons, plot_plan};
pub use stats::{plot_activity_times, plot_leg_times, plot_population_comparisons};

pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub(crate) fn rgb(c: (f64, f64, f64)) -> String {
    format!("rgb({},{},{})", (c.0 * 255.0).round() as u8, (c.1 * 255.0).round() as u8, (c.2 * 255.0).round() as u8)
}

/// The matplotlib `Set3` qualitative colours.
pub(crate) const SET3: [(f64, f64, f64); 12] = [
    (0.5529, 0.8275, 0.7804),
    (1.0, 1.0, 0.7020),
    (0.7451, 0.7294, 0.8549),
    (0.9843, 0.5020, 0.4471),
    (0.5020, 0.6941, 0.8275),
    (0.9922, 0.7059, 0.3843),
    (0.7020, 0.8706, 0.4118),
    (0.9882, 0.8039, 0.8980),
    (0.8510, 0.8510, 0.8510),
    (0.7373, 0.5020, 0.7412),
    (0.8, 0.9216, 0.7725),
    (1.0, 0.9294, 0.4353),
];

/// The matplotlib `tab20` qualitative colours.
pub(crate) const TAB20: [(f64, f64, f64); 20] = [
    (0.1216, 0.4667, 0.7059),
    (0.6824, 0.7804, 0.9098),
    (1.0, 0.4980, 0.0549),
    (1.0, 0.7333, 0.4706),
    (0.1725, 0.6275, 0.1725),
    (0.5961, 0.8745, 0.5412),
    (0.8392, 0.1529, 0.1569),
    (1.0, 0.5961, 0.5882),
    (0.5804, 0.4039, 0.7412),
    (0.7725, 0.6902, 0.8353),
    (0.5490, 0.3373, 0.2941),
    (0.7686, 0.6118, 0.5804),
    (0.8902, 0.4667, 0.7608),
    (0.9686, 0.7137, 0.8235),
    (0.4980, 0.4980, 0.4980),
    (0.7804, 0.7804, 0.7804),
    (0.7373, 0.7412, 0.1333),
    (0.8588, 0.8588, 0.5529),
    (0.0902, 0.7451, 0.8118),
    (0.6196, 0.8549, 0.8980),
];
