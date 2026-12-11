//! Trips as flat records, with the distance and duration bands used in reports.
use crate::location::Location;
use crate::sym::Sym;
use crate::time::Time;
use crate::value::{Attributes, Num};

/// A tabular record of a leg or trip, used for benchmarks.
#[derive(Debug, Clone)]
pub struct TravelRecord {
    /// Person id.
    pub pid: String,
    /// Household id.
    pub hid: String,
    /// Home zone.
    pub hzone: Option<Sym>,
    /// Origin zone.
    pub ozone: Option<Sym>,
    /// Destination zone.
    pub dzone: Option<Sym>,
    /// Origin location.
    pub oloc: Location,
    /// Destination location.
    pub dloc: Location,
    /// Position of the trip or leg in the person's day.
    pub seq: usize,
    /// Purpose.
    pub purp: Option<Sym>,
    /// Mode.
    pub mode: Option<Sym>,
    /// Start time.
    pub tst: Time,
    /// End time.
    pub tet: Time,
    /// minutes
    pub duration: f64,
    /// km
    pub euclidean_distance: f64,
    /// Weight.
    pub freq: Option<Num>,
    /// The person's attributes.
    pub attributes: Attributes,
}

/// Edges of the trip distance bands used in benchmarks, in kilometres.
pub const DISTANCE_BINS: [f64; 9] = [0.0, 1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 200.0, 999999.0];
/// Names of the trip distance bands.
pub const DISTANCE_LABELS: [&str; 8] =
    ["0 to 1 km", "1 to 5 km", "5 to 10 km", "10 to 25 km", "25 to 50 km", "50 to 100 km", "100 to 200 km", "200+ km"];
/// Edges of the trip duration bands used in benchmarks, in minutes.
pub const DURATION_BINS: [f64; 10] = [0.0, 5.0, 10.0, 15.0, 30.0, 45.0, 60.0, 90.0, 120.0, 999999.0];
/// Names of the trip duration bands.
pub const DURATION_LABELS: [&str; 9] = [
    "0 to 5 min",
    "5 to 10 min",
    "10 to 15 min",
    "15 to 30 min",
    "30 to 45 min",
    "45 to 60 min",
    "60 to 90 min",
    "90 to 120 min",
    "120+ min",
];

/// Index of the right-closed bin containing `x` (pandas `cut`).
pub fn cut(x: f64, bins: &[f64]) -> Option<usize> {
    (0..bins.len() - 1).find(|&i| x > bins[i] && x <= bins[i + 1])
}

impl TravelRecord {
    /// Weighted hours of travel: duration times weight.
    pub fn personhrs(&self) -> Option<f64> {
        self.freq.map(|f| f.as_f64() * self.duration / 60.0)
    }
    /// Hour of the day the trip starts in.
    pub fn departure_hour(&self) -> i64 {
        self.tst.hour()
    }
    /// Hour of the day the trip ends in.
    pub fn arrival_hour(&self) -> i64 {
        self.tet.hour()
    }
    /// Index of the distance band the trip falls in (straight line distance), if it has point
    /// locations.
    pub fn euclidean_distance_category(&self) -> Option<usize> {
        cut(self.euclidean_distance, &DISTANCE_BINS)
    }
    /// Index of the duration band the trip falls in.
    pub fn duration_category(&self) -> Option<usize> {
        cut(self.duration, &DURATION_BINS)
    }
}
