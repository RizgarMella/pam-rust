//! Activity plans: sequences of activities joined by legs.
//!
//! - this file: [`Activity`], a stay at a place
//! - `route`: the network route of a leg, as MATSim records it
//! - `leg`: [`Leg`], travel between two activities
//! - `component`: [`PlanComponent`], either of the two
//! - `plan`: [`Plan`], a day of activities and legs, and everything done to one
mod component;
mod leg;
mod plan;
mod route;

pub use component::PlanComponent;
pub use leg::{Leg, Trip};
pub use plan::{MoveTarget, Plan, Search, default_mode_speeds};
pub use route::{Route, RouteText, RouteXml};

use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::sym::Sym;
use crate::time::{Delta, Time};
use crate::value::Num;

/// Activity names that mark a stop between the legs of one public transport trip, rather than a
/// real activity.
pub const PT_INTERACTION: [&str; 2] = ["pt interaction", "pt_interaction"];

/// An activity taking place at a location for a period of time.
#[derive(Debug, Clone, Default)]
pub struct Activity {
    /// Position in the plan's activities, counting from 1 (as read from MATSim) or 0 (from a
    /// diary).
    pub seq: Option<i32>,
    /// What is being done: `home`, `work`, `shop`... `None` until inferred from a travel diary.
    pub act: Option<Sym>,
    /// Where it happens.
    pub location: Location,
    /// When it starts.
    pub start_time: Time,
    /// When it ends. The last activity of a day conventionally ends at 24:00.
    pub end_time: Time,
    /// Weight: how many real activities this one stands for. Usually unset; the person's weight is
    /// used.
    pub freq: Option<Num>,
    /// Transient selection id used while applying policies (0 = not selected;
    /// not part of equality).
    #[doc(hidden)]
    pub selected: u32,
}

impl Activity {
    /// An activity of type `act` in zone `area`.
    pub fn new(seq: i32, act: &str, area: &str, start_time: Time, end_time: Time) -> Activity {
        Activity {
            seq: Some(seq),
            act: Some(Sym::new(act)),
            location: Location::from_area(area),
            start_time,
            end_time,
            freq: None,
            selected: 0,
        }
    }
    /// Give the activity a point location.
    pub fn with_loc(mut self, loc: Point) -> Activity {
        self.location.loc = Some(loc);
        self
    }
    /// Give the activity a network link.
    pub fn with_link(mut self, link: &str) -> Activity {
        self.location.link = Some(Sym::new(link));
        self
    }
    /// Activity type, or `""` if unset.
    pub fn act_str(&self) -> &str {
        self.act.map(|a| a.as_str()).unwrap_or("")
    }
    /// How long the activity lasts.
    pub fn duration(&self) -> Delta {
        self.end_time - self.start_time
    }
    /// Duration in hours.
    pub fn hours(&self) -> f64 {
        self.duration().hours()
    }
    /// Equality on type, location and times.
    pub fn is_exact(&self, other: &Activity) -> bool {
        self.location == other.location
            && self.act == other.act
            && self.start_time == other.start_time
            && self.end_time == other.end_time
    }
    /// True if an identical activity (type, place and times) is in the list.
    pub fn isin_exact(&self, activities: &[Activity]) -> bool {
        activities.iter().any(|o| self.is_exact(o))
    }
    /// Check the activity has the fields required for a valid MATSim plan.
    pub fn validate_matsim(&self) -> Result<()> {
        if self.act.is_none() {
            return Err(PamError::InvalidMatsim("Activity requires a type.".into()));
        }
        if self.location.loc.is_none() && self.location.link.is_none() {
            return Err(PamError::InvalidMatsim("Activity requires link id or x,y coordinates.".into()));
        }
        Ok(())
    }
}

/// Equality on activity type and location, ignoring times.
impl PartialEq for Activity {
    fn eq(&self, other: &Activity) -> bool {
        self.location == other.location && self.act == other.act
    }
}

impl std::fmt::Display for Activity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Activity(act:{}, location:{}, time:{} --> {}, duration:{})",
            self.act.as_deref().unwrap_or("None"),
            self.location,
            self.start_time.time_str(),
            self.end_time.time_str(),
            self.duration().to_text()
        )
    }
}
