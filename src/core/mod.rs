//! Populations, households and persons.
//!
//! - `person`: [`Person`], someone with attributes and a plan
//! - `household`: [`Household`], the people who live together
//! - `population`: [`Population`], all the households
//! - `travel`: [`TravelRecord`], one trip as a row, for summaries and benchmarks
mod household;
mod person;
mod population;
mod travel;

pub use household::Household;
pub use person::{Person, attributes_repr};
pub use population::{Held, Population};
pub use travel::{DISTANCE_BINS, DISTANCE_LABELS, DURATION_BINS, DURATION_LABELS, TravelRecord, cut};

use crate::error::Result;
use crate::location::Point;
use crate::time::Delta;

/// Extra information available to complex location samplers.
#[derive(Debug, Clone, Default)]
pub struct SampleContext<'a> {
    /// Mode used to reach the activity.
    pub mode: Option<&'a str>,
    /// Duration of the arriving leg.
    pub previous_duration: Option<Delta>,
    /// Location of the previously visited activity.
    pub previous_loc: Option<Point>,
}

/// Anything that can sample a point location for an activity in a zone.
pub trait LocationSampler {
    /// A point for an activity of the given type in the given area, or `None` if none can be found.
    fn sample(&mut self, area: &str, activity: &str, ctx: &SampleContext) -> Result<Option<Point>>;
}

impl<F> LocationSampler for F
where
    F: FnMut(&str, &str) -> Option<Point>,
{
    fn sample(&mut self, area: &str, activity: &str, _ctx: &SampleContext) -> Result<Option<Point>> {
        Ok(self(area, activity))
    }
}

/// Summary counts of a population.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stats {
    /// Number of households.
    pub num_households: usize,
    /// Number of people (unweighted).
    pub num_people: usize,
    /// Number of activities in selected plans.
    pub num_activities: usize,
    /// Number of legs in selected plans.
    pub num_legs: usize,
}

impl std::fmt::Display for Stats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{{'num_households': {}, 'num_people': {}, 'num_activities': {}, 'num_legs': {}}}",
            self.num_households, self.num_people, self.num_activities, self.num_legs
        )
    }
}
