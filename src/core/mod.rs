//! Populations, households and persons.
//!
//! - `person`: [`Person`], someone with attributes and a plan
//! - `household`: [`Household`], the people who live together
//! - `population`: [`Population`], all the households
//! - `travel`: [`TravelRecord`], one trip as a row, for summaries and benchmarks
//! - `columns`: [`Columns`], all the households in a tenth of the memory or less
//!
//! [`Households`] is what a [`Population`] and [`Columns`] have in common: households in
//! an order, gone through or changed one at a time.
mod columns;
mod household;
mod person;
mod population;
mod travel;

pub use columns::Columns;
pub use household::Household;
pub use person::{Person, attributes_repr};
pub use population::{Held, Population, sample_locations};
pub use travel::{DISTANCE_BINS, DISTANCE_LABELS, DURATION_BINS, DURATION_LABELS, TravelRecord, cut};

use crate::error::Result;
use crate::location::Point;
use crate::time::Delta;
use std::borrow::Cow;

/// Households in an order, however they are held: as objects ([`Population`]) or as
/// columns ([`Columns`]). What goes through households, or changes them, one at a time is
/// written on this and so works on either.
///
/// A position is a household's place in the order, from 0.
pub trait Households: Send + Sync {
    /// The number of households.
    fn count(&self) -> usize;
    /// The id of the household at a position.
    fn id(&self, position: usize) -> Option<&str>;
    /// The numbers of people, activities and legs of the household at a position.
    fn shape(&self, position: usize) -> Option<(usize, usize, usize)>;
    /// The household at a position: itself where households are held as objects, and one
    /// made for the asking where they are not.
    fn at(&self, position: usize) -> Option<Cow<'_, Household>>;
    /// The position of the household of an id.
    fn find(&self, hid: &str) -> Option<usize>;
    /// Go through the households in order, with the position of each.
    fn each(&self, f: &mut dyn FnMut(usize, &Household) -> Result<()>) -> Result<()>;
    /// Change the household at a position.
    fn change(&mut self, position: usize, f: &mut dyn FnMut(&mut Household) -> Result<()>) -> Result<()>;
    /// Go through the households in order, with the position of each, changing them.
    fn each_mut(&mut self, f: &mut dyn FnMut(usize, &mut Household) -> Result<()>) -> Result<()>;
}

/// The numbers of people, activities and legs of a household.
pub(crate) fn shape_of(household: &Household) -> (usize, usize, usize) {
    let (mut activities, mut legs) = (0, 0);
    for person in household.people.values() {
        activities += person.num_activities();
        legs += person.num_legs();
    }
    (household.people.len(), activities, legs)
}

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
