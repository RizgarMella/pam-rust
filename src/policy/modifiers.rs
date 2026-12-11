//! Modifiers: classes which change activities in a person's plan.
use crate::activity::{Activity, MoveTarget, PlanComponent};
use crate::core::{Household, Person};
use crate::error::{PamError, Result};
use crate::location::Location;
use crate::random::Random;

/// The level a modifier is being applied at.
pub enum Target<'a> {
    /// All activities in all plans of the household.
    Household,
    /// All activities in a person's plan.
    Person(&'a str),
    /// The activities of a person's plan marked as selected.
    Activities(&'a str),
}

/// A change to the activities of persons in a household.
pub trait Modifier: Send + Sync {
    /// Change the plans of the household. `target` says who or what was selected: the whole
    /// household, some people, or some activities.
    fn apply_to(&self, household: &mut Household, target: &Target, rng: &mut Random) -> Result<()>;
}

fn person_mut<'a>(household: &'a mut Household, pid: &str) -> Result<&'a mut Person> {
    household.people.get_mut(pid).ok_or_else(|| PamError::NotFound(format!("'{pid}'")))
}

/// Adds specified activities. This modifier is a
/// placeholder: applying it returns an error.
pub struct AddActivity {
    /// Activity types to add.
    pub activities: Vec<String>,
}

impl AddActivity {
    /// A modifier adding the given activity types.
    pub fn new(activities: &[&str]) -> Self {
        AddActivity { activities: activities.iter().map(|s| s.to_string()).collect() }
    }
}

impl Modifier for AddActivity {
    fn apply_to(&self, _household: &mut Household, _target: &Target, _rng: &mut Random) -> Result<()> {
        Err(PamError::Unsupported("Watch this space".into()))
    }
}

/// Removes specified activities.
pub struct RemoveActivity {
    /// Activity types to remove.
    pub activities: Vec<String>,
}

impl RemoveActivity {
    /// A modifier removing the given activity types.
    pub fn new(activities: &[&str]) -> Self {
        RemoveActivity { activities: activities.iter().map(|s| s.to_string()).collect() }
    }
    fn is_activity_for_removal(&self, c: &PlanComponent) -> bool {
        self.activities.contains(&c.act().to_lowercase())
    }
    fn remove_activities(&self, person: &mut Person, selected_only: bool) -> Result<()> {
        // Selected activities that have left the plan still count: an activity
        // exactly matching one of them (type, location and times) is removed
        // too.
        let mut ghosts: Vec<Activity> = Vec::new();
        let mut seq = 0;
        while seq < person.plan.len() {
            let c = &person.plan.day[seq];
            let chosen = match c {
                PlanComponent::Activity(a) => {
                    !selected_only
                        || a.selected != 0
                        || ghosts.iter().any(|g| a.is_exact(g))
                        || person.plan.activities().any(|o| o.selected != 0 && a.is_exact(o))
                }
                PlanComponent::Leg(_) => false,
            };
            if self.is_activity_for_removal(c) && chosen {
                let before: Vec<Activity> = if selected_only {
                    person.plan.activities().filter(|a| a.selected != 0).cloned().collect()
                } else {
                    Vec::new()
                };
                let (previous_idx, subsequent_idx) = person.remove_activity(seq)?;
                person.fill_plan(previous_idx, subsequent_idx)?;
                for b in before {
                    if !person.plan.activities().any(|a| a.selected == b.selected) {
                        ghosts.push(b);
                    }
                }
            } else {
                seq += 1;
            }
        }
        Ok(())
    }
}

impl Modifier for RemoveActivity {
    fn apply_to(&self, household: &mut Household, target: &Target, _rng: &mut Random) -> Result<()> {
        match target {
            Target::Activities(pid) => self.remove_activities(person_mut(household, pid)?, true),
            Target::Person(pid) => self.remove_activities(person_mut(household, pid)?, false),
            Target::Household => {
                for person in household.people.values_mut() {
                    self.remove_activities(person, false)?;
                }
                Ok(())
            }
        }
    }
}

/// For activities shared within a household (matching type, times and
/// locations), randomly picks a person whose activities are retained and
/// deletes the shared activities from other persons. Household level only.
pub struct ReduceSharedActivity {
    /// Activity types that only one household member need do.
    pub activities: Vec<String>,
}

impl ReduceSharedActivity {
    /// A modifier reducing shared activities of the given types.
    pub fn new(activities: &[&str]) -> Self {
        ReduceSharedActivity { activities: activities.iter().map(|s| s.to_string()).collect() }
    }
    fn shared_activities_for_removal(&self, household: &Household) -> Vec<Activity> {
        household
            .shared_activities()
            .into_iter()
            .filter(|a| self.activities.contains(&a.act_str().to_lowercase()))
            .collect()
    }
    /// Ids of people sharing activities for removal (once per shared activity).
    pub fn people_who_share_activities_for_removal(&self, household: &Household) -> Vec<String> {
        let shared = self.shared_activities_for_removal(household);
        let mut out = Vec::new();
        for (pid, person) in &household.people {
            for activity in person.activities() {
                if activity.isin_exact(&shared) {
                    out.push(pid.clone());
                }
            }
        }
        out
    }
    fn remove_activities(person: &mut Person, shared: &[Activity]) -> Result<()> {
        let mut seq = 0;
        while seq < person.plan.len() {
            let matches = person.plan.day[seq].as_activity().is_some_and(|a| shared.contains(a));
            if matches {
                let (previous_idx, subsequent_idx) = person.remove_activity(seq)?;
                person.fill_plan(previous_idx, subsequent_idx)?;
            } else {
                seq += 1;
            }
        }
        Ok(())
    }
}

impl Modifier for ReduceSharedActivity {
    fn apply_to(&self, household: &mut Household, target: &Target, rng: &mut Random) -> Result<()> {
        if !matches!(target, Target::Household) {
            return Err(PamError::Unsupported("This modifier exists only for Households".into()));
        }
        let acts_for_removal = self.shared_activities_for_removal(household);
        if acts_for_removal.is_empty() {
            return Ok(());
        }
        let sharing = self.people_who_share_activities_for_removal(household);
        if sharing.is_empty() {
            return Ok(());
        }
        let retained_pid = rng.choose(&sharing).clone();
        let retained = household.people[&retained_pid].clone();
        for person in household.people.values_mut() {
            if *person != retained {
                Self::remove_activities(person, &acts_for_removal)?;
            }
        }
        Ok(())
    }
}

/// Moves tours of activities (activities between two home activities) to the
/// home location, switching the legs involved to a new mode.
pub struct MoveActivityTourToHomeLocation {
    /// Activity types that may be moved. A tour is moved only if all of its activities are of these
    /// types.
    pub activities: Vec<String>,
    /// Where the activities are moved to: home by default.
    pub default: MoveTarget,
    /// Mode given to the legs of a moved tour (`walk` by default).
    pub new_mode: String,
}

impl MoveActivityTourToHomeLocation {
    /// A modifier moving tours of the given activity types to home.
    pub fn new(activities: &[&str]) -> Self {
        MoveActivityTourToHomeLocation {
            activities: activities.iter().map(|s| s.to_string()).collect(),
            default: MoveTarget::Home,
            new_mode: "walk".into(),
        }
    }
    /// Move activities to a given location instead of home.
    pub fn with_location(mut self, location: Location) -> Self {
        self.default = MoveTarget::Location(location);
        self
    }
    /// Set the mode given to the legs of a moved tour.
    pub fn with_mode(mut self, mode: &str) -> Self {
        self.new_mode = mode.to_string();
        self
    }
    fn move_activities(&self, person: &mut Person, selected_only: bool) -> Result<()> {
        // flag activities that are part of a matching tour
        let n = person.plan.len();
        let mut in_tour = vec![false; n];
        let mut tour: Vec<usize> = Vec::new();
        let close = |tour: &mut Vec<usize>, plan: &crate::activity::Plan, in_tour: &mut Vec<bool>| {
            if !tour.is_empty() {
                let acts: Vec<&Activity> = tour.iter().map(|i| plan.day[*i].as_activity().unwrap()).collect();
                let all_listed = acts.iter().all(|a| self.activities.iter().any(|x| x == a.act_str()));
                let any_chosen = acts.iter().any(|a| !selected_only || a.selected != 0);
                if all_listed && any_chosen {
                    for i in tour.iter() {
                        in_tour[*i] = true;
                    }
                }
                tour.clear();
            }
        };
        for i in 0..n {
            if let Some(a) = person.plan.day[i].as_activity() {
                if a.act_str() == "home" {
                    close(&mut tour, &person.plan, &mut in_tour);
                } else {
                    tour.push(i);
                }
            }
        }
        close(&mut tour, &person.plan, &mut in_tour);
        for (seq, _) in in_tour.iter().enumerate().filter(|(_, inside)| **inside) {
            person.move_activity(seq, &self.default, &self.new_mode)?;
        }
        Ok(())
    }
}

impl Modifier for MoveActivityTourToHomeLocation {
    fn apply_to(&self, household: &mut Household, target: &Target, _rng: &mut Random) -> Result<()> {
        match target {
            Target::Activities(pid) => self.move_activities(person_mut(household, pid)?, true)?,
            Target::Person(pid) => self.move_activities(person_mut(household, pid)?, false)?,
            Target::Household => {
                for person in household.people.values_mut() {
                    self.move_activities(person, false)?;
                }
            }
        }
        Ok(())
    }
}
