//! Package-wide constants.
use crate::time::Time;

/// Default plan start (1900-01-01 00:00:00).
pub const START_OF_DAY: Time = Time(0);
/// Default plan end (1900-01-02 00:00:00).
pub const END_OF_DAY: Time = Time(86_400_000_000);

/// Mode speeds expressed as *euclidean* metres per second.
pub fn expected_euclidean_speeds() -> Vec<(&'static str, f64)> {
    vec![
        ("average", 10.0 * 1000.0 / 3600.0),
        ("car", 20.0 * 1000.0 / 3600.0),
        ("bus", 10.0 * 1000.0 / 3600.0),
        ("rail", 15.0 * 1000.0 / 3600.0),
        ("pt", 15.0 * 1000.0 / 3600.0),
        ("subway", 15.0 * 1000.0 / 3600.0),
        ("walk", 5.0 * 1000.0 / 3600.0),
        ("cycle", 15.0 * 1000.0 / 3600.0),
        ("freight", 50.0 * 1000.0 / 3600.0),
    ]
}

/// Modes for which the maximum walk distance applies.
pub const TRANSIT_MODES: [&str; 4] = ["bus", "rail", "pt", "subway"];
/// A very small weight, given to facilities that should be all but ruled out.
pub const SMALL_VALUE: f64 = 0.000001;
/// Activities a person does at the same place from day to day.
pub const LONG_TERM_ACTIVITIES: [&str; 4] = ["work", "school", "education", "home"];
/// Width of an activity plot, in the units plot widths are given in (16 is full width).
pub const DEFAULT_ACTIVITIES_PLOT_WIDTH: f64 = 16.0;
/// Font size of the labels in an activity plot.
pub const DEFAULT_ACTIVITIES_FONTSIZE: f64 = 10.0;
/// gzip compression level used by writers (as per the gzip manpage default).
pub const DEFAULT_GZIP_COMPRESSION: u32 = 6;
