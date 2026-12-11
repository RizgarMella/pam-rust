//! A person's plan for a day, and the basics of reading and building one.
//!
//! The rest of what can be done to a plan is in the other files here:
//!
//! - `trips`: trips, tours and public transport simplification
//! - `validate`: checking a plan and repairing times and locations
//! - `infer`: working out activity types and trip purposes
//! - `edit`: removing, moving and reshaping activities
mod edit;
mod infer;
mod trips;
mod validate;

use super::*;
use crate::error::{PamError, Result};
use crate::location::Location;
use crate::value::Num;
use indexmap::IndexMap;

/// Which match to return when searching a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    /// The first match in the day.
    First,
    /// The last match in the day.
    Last,
}

/// Where to move an activity to.
#[derive(Debug, Clone)]
pub enum MoveTarget {
    /// The person's home.
    Home,
    /// A given location.
    Location(Location),
}

/// Average mode speeds (kph) from the National Travel Survey (NTS0303).
pub fn default_mode_speeds() -> IndexMap<String, f64> {
    [("car", 37.0), ("bus", 10.0), ("walk", 4.0), ("cycle", 14.0), ("pt", 23.0), ("rail", 37.0)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
}

/// A person's plan for a day.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// The components of the day in order: activity, leg, activity... ending with an activity.
    pub day: Vec<PlanComponent>,
    /// Where home is, if known apart from the activities (a household's zone, say).
    pub home_location: Location,
    /// Weight of the plan. Usually unset.
    pub plan_freq: Option<Num>,
    /// Experienced plan score (from MATSim).
    pub score: Option<f64>,
}

/// Plans are equal if all paired components are equal.
impl PartialEq for Plan {
    fn eq(&self, other: &Plan) -> bool {
        self.day.iter().zip(other.day.iter()).all(|(a, b)| a == b)
    }
}

impl Plan {
    /// An empty plan.
    pub fn new() -> Plan {
        Plan::default()
    }

    /// An empty plan for someone living at `home_location`.
    pub fn with_home(home_location: Location) -> Plan {
        Plan { home_location, ..Default::default() }
    }

    /// An empty plan for someone living in zone `area`.
    pub fn with_home_area(area: &str) -> Plan {
        Plan::with_home(Location::from_area(area))
    }

    /// Home location: explicit, else first "home" activity, else first component.
    pub fn home(&self) -> Location {
        if self.home_location.exists() {
            return self.home_location.clone();
        }
        for act in self.activities() {
            if let Some(a) = &act.act {
                let lower = a.to_lowercase();
                if lower.chars().take(4).collect::<String>() == "home" {
                    return act.location.clone();
                }
            }
        }
        match self.day.first() {
            Some(PlanComponent::Activity(a)) => a.location.clone(),
            _ => Location::default(),
        }
    }

    /// The activities of the day, in order.
    pub fn activities(&self) -> impl Iterator<Item = &Activity> {
        self.day.iter().filter_map(|c| c.as_activity())
    }

    /// The activities of the day, mutably.
    pub fn activities_mut(&mut self) -> impl Iterator<Item = &mut Activity> {
        self.day.iter_mut().filter_map(|c| c.as_activity_mut())
    }

    /// The legs of the day, in order.
    pub fn legs(&self) -> impl Iterator<Item = &Leg> {
        self.day.iter().filter_map(|c| c.as_leg())
    }

    /// The legs of the day, mutably.
    pub fn legs_mut(&mut self) -> impl Iterator<Item = &mut Leg> {
        self.day.iter_mut().filter_map(|c| c.as_leg_mut())
    }

    /// All components in order.
    pub fn iter(&self) -> std::slice::Iter<'_, PlanComponent> {
        self.day.iter()
    }

    /// Number of components (activities and legs together).
    pub fn len(&self) -> usize {
        self.day.len()
    }

    /// True if the plan has no components.
    pub fn is_empty(&self) -> bool {
        self.day.is_empty()
    }

    /// Component at index, where negative indices count back from the end.
    pub fn get(&self, idx: i64) -> Option<&PlanComponent> {
        let n = self.day.len() as i64;
        if -n <= idx && idx < n {
            let i = if idx < 0 { n + idx } else { idx };
            return self.day.get(i as usize);
        }
        None
    }

    pub(super) fn act_at(&self, idx: usize) -> &Activity {
        self.day[idx].as_activity().expect("expected Activity at plan index")
    }

    pub(super) fn act_at_mut(&mut self, idx: usize) -> &mut Activity {
        self.day[idx].as_activity_mut().expect("expected Activity at plan index")
    }

    /// True if an equal component is in the plan.
    pub fn contains(&self, other: &PlanComponent) -> bool {
        self.day.iter().any(|c| c == other)
    }

    /// Safely add a new component, enforcing activity-leg-activity order.
    pub fn add(&mut self, p: impl Into<PlanComponent>) -> Result<()> {
        let p = p.into();
        match &p {
            PlanComponent::Activity(_) => {
                if matches!(self.day.last(), Some(PlanComponent::Activity(_))) {
                    return Err(PamError::SequenceValidation(
                        "Failed to add to plan, next component must be a Trip or Leg.".into(),
                    ));
                }
            }
            PlanComponent::Leg(_) => match self.day.last() {
                None => {
                    return Err(PamError::SequenceValidation(
                        "Failed to add to plan, first component must be Activity instance.".into(),
                    ));
                }
                Some(PlanComponent::Leg(_)) => {
                    return Err(PamError::SequenceValidation(
                        "Failed to add to plan, next component must be Activity instance.".into(),
                    ));
                }
                _ => {}
            },
        }
        self.day.push(p);
        Ok(())
    }

    /// Add several activities and legs in order, stopping at the first that does not fit.
    pub fn add_all<I, C>(&mut self, items: I) -> Result<()>
    where
        I: IntoIterator<Item = C>,
        C: Into<PlanComponent>,
    {
        for c in items {
            self.add(c)?;
        }
        Ok(())
    }

    /// Remove every component.
    pub fn clear(&mut self) {
        self.day.clear();
    }

    /// Print the plan to standard output.
    pub fn print(&self) {
        for (seq, c) in self.day.iter().enumerate() {
            println!("{seq}:\t{c}");
        }
    }
}

impl std::ops::Index<usize> for Plan {
    type Output = PlanComponent;
    fn index(&self, i: usize) -> &PlanComponent {
        &self.day[i]
    }
}
impl std::ops::IndexMut<usize> for Plan {
    fn index_mut(&mut self, i: usize) -> &mut PlanComponent {
        &mut self.day[i]
    }
}
impl<'a> IntoIterator for &'a Plan {
    type Item = &'a PlanComponent;
    type IntoIter = std::slice::Iter<'a, PlanComponent>;
    fn into_iter(self) -> Self::IntoIter {
        self.day.iter()
    }
}
