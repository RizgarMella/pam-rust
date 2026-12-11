//! Legs: travel between two activities.
use super::*;
use crate::location::{Location, Point};
use crate::sym::{StrMap, Sym};
use crate::time::{Delta, Time};
use crate::value::Num;

/// Travel between two activities.
#[derive(Debug, Clone, Default)]
pub struct Leg {
    /// Position in the plan's legs.
    pub seq: Option<i32>,
    /// Why the journey is made: the activity it leads to.
    pub purp: Option<Sym>,
    /// How: `car`, `bus`, `walk`...
    pub mode: Option<Sym>,
    /// Where the leg starts.
    pub start_location: Location,
    /// Where the leg ends.
    pub end_location: Location,
    /// Departure time.
    pub start_time: Time,
    /// Arrival time.
    pub end_time: Time,
    /// Weight: how many real journeys this one stands for.
    pub freq: Option<Num>,
    /// Recorded distance in metres, if known.
    pub recorded_distance: Option<f64>,
    /// Leg attributes (relevant for simulated plans).
    pub attributes: StrMap,
    /// The route taken, where known.
    pub route: Route,
}

/// A trip is a leg (possibly simplified from several legs).
pub type Trip = Leg;

impl Leg {
    /// A leg by `mode` from zone `start_area` to zone `end_area`.
    pub fn new(seq: i32, mode: &str, start_area: &str, end_area: &str, start_time: Time, end_time: Time) -> Leg {
        Leg {
            seq: Some(seq),
            mode: Some(Sym::new(mode)),
            start_location: Location::from_area(start_area),
            end_location: Location::from_area(end_area),
            start_time,
            end_time,
            ..Default::default()
        }
    }
    /// Give the leg point locations at each end.
    pub fn with_locs(mut self, start: Point, end: Point) -> Leg {
        self.start_location.loc = Some(start);
        self.end_location.loc = Some(end);
        self
    }
    /// Set the leg's purpose.
    pub fn with_purp(mut self, purp: &str) -> Leg {
        self.purp = Some(Sym::new(purp));
        self
    }
    /// The mode as text (empty if unset).
    pub fn mode_str(&self) -> &str {
        self.mode.map(|m| m.as_str()).unwrap_or("")
    }
    /// How long the journey takes.
    pub fn duration(&self) -> Delta {
        self.end_time - self.start_time
    }
    /// Duration in hours.
    pub fn hours(&self) -> f64 {
        self.duration().hours()
    }
    /// Distance in metres: the recorded distance if known, else euclidean.
    pub fn distance(&self) -> Option<f64> {
        if let Some(d) = self.recorded_distance {
            return Some(d);
        }
        self.euclidean_distance().map(|d| d * 1000.0)
    }
    /// Euclidean distance in **km** (requires point locations).
    pub fn euclidean_distance(&self) -> Option<f64> {
        match (self.start_location.loc, self.end_location.loc) {
            (Some(a), Some(b)) => Some(a.distance(&b) / 1000.0),
            _ => None,
        }
    }
    /// The public transport line used, for a transit leg.
    pub fn service_id(&self) -> Option<String> {
        self.route.transit().get("service_id").cloned()
    }
    /// The public transport route (a pattern of the line) used, for a transit leg.
    pub fn route_id(&self) -> Option<String> {
        self.route.transit().get("route_id").cloned()
    }
    /// The stop boarded at, for a transit leg.
    pub fn o_stop(&self) -> Option<String> {
        self.route.transit().get("o_stop").cloned()
    }
    /// The stop alighted at, for a transit leg.
    pub fn d_stop(&self) -> Option<String> {
        self.route.transit().get("d_stop").cloned()
    }
    /// When the vehicle was boarded, for a transit leg.
    pub fn boarding_time(&self) -> Option<Time> {
        self.route.transit().get("boardingTime").and_then(|t| Time::parse_matsim(t).ok())
    }
    /// The network links travelled, in order, for a routed leg.
    pub fn network_route(&self) -> Vec<String> {
        self.route.network_route()
    }
}

impl PartialEq for Leg {
    fn eq(&self, other: &Leg) -> bool {
        self.start_location == other.start_location
            && self.end_location == other.end_location
            && self.mode == other.mode
            && self.start_time == other.start_time
            && self.end_time == other.end_time
    }
}

impl std::fmt::Display for Leg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Leg(mode:{}, area:{} --> {}, time:{} --> {}, duration:{})",
            self.mode.as_deref().unwrap_or("None"),
            self.start_location,
            self.end_location,
            self.start_time.time_str(),
            self.end_time.time_str(),
            self.duration().to_text()
        )
    }
}
