//! A person: attributes, a plan for the day, and optionally unselected alternative plans.
use crate::activity::{Activity, Leg, MoveTarget, Plan, PlanComponent};
use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::sym::Sym;
use crate::value::{Attributes, Num, Value};
use crate::vehicles::{Vehicle, VehicleManager};
use indexmap::IndexMap;
use std::collections::BTreeSet;

/// A person with a plan (and optionally unselected plans and vehicles).
#[derive(Debug, Clone)]
pub struct Person {
    /// Person id, unique within the household.
    pub pid: String,
    /// Typed form of the person id, kept when ids were read from numeric tabular data.
    pub pid_attribute: Option<Value>,
    /// Weight: how many real people this person stands for. If unset, the average weight of their
    /// legs is used ([`Person::freq`]).
    pub person_freq: Option<Num>,
    /// Attributes such as age, gender and subpopulation.
    pub attributes: Attributes,
    /// Vehicles by mode.
    pub vehicles: IndexMap<String, Vehicle>,
    /// Where the person lives, if known apart from their plan.
    pub home_location: Location,
    /// The selected plan: the person's day.
    pub plan: Plan,
    /// Other candidate plans carried along from MATSim, untouched by operations.
    pub plans_non_selected: Vec<Plan>,
}

impl Person {
    /// A person with an empty plan.
    pub fn new(pid: impl Into<String>) -> Person {
        Person {
            pid: pid.into(),
            pid_attribute: None,
            person_freq: None,
            attributes: Attributes::new(),
            vehicles: IndexMap::new(),
            home_location: Location::default(),
            plan: Plan::new(),
            plans_non_selected: Vec::new(),
        }
    }
    /// Set the person's weight.
    pub fn with_freq(mut self, freq: impl Into<Num>) -> Person {
        self.person_freq = Some(freq.into());
        self
    }
    /// Set the person's attributes.
    pub fn with_attributes(mut self, attributes: Attributes) -> Person {
        self.attributes = attributes;
        self
    }
    /// Set one attribute.
    pub fn with_attribute(mut self, key: &str, value: impl Into<Value>) -> Person {
        self.attributes.insert(key, value.into());
        self
    }
    /// Set the home zone.
    pub fn with_home_area(mut self, area: &str) -> Person {
        self.set_area(area);
        self
    }
    /// Set the home point.
    pub fn with_home_loc(mut self, loc: Point) -> Person {
        self.set_loc(loc);
        self
    }

    /// Person weight; if unset, the average weight of the person's legs.
    pub fn freq(&self) -> Option<Num> {
        match self.person_freq {
            Some(f) if !f.is_zero() => Some(f),
            _ => self.av_trip_freq(),
        }
    }
    /// Set the person's weight.
    pub fn set_freq(&mut self, freq: impl Into<Num>) {
        self.person_freq = Some(freq.into());
    }
    /// Average weight of the person's legs, or `None` if they have no legs or any leg has no
    /// weight.
    pub fn av_trip_freq(&self) -> Option<Num> {
        let n = self.num_legs();
        if n == 0 {
            return None;
        }
        let freqs: Option<Vec<Num>> = self.legs().map(|l| l.freq).collect();
        freqs.map(|f| Num::sum(f) / n as f64)
    }
    /// Average weight of the person's activities, or `None` if any has no weight.
    pub fn av_activity_freq(&self) -> Option<Num> {
        let n = self.num_activities();
        if n == 0 {
            return None;
        }
        let freqs: Option<Vec<Num>> = self.activities().map(|a| a.freq).collect();
        freqs.map(|f| Num::sum(f) / n as f64)
    }
    /// Where the person lives: their home location if set, else the home found in their plan.
    pub fn home(&self) -> Location {
        if self.home_location.exists() {
            return self.home_location.clone();
        }
        if !self.plan.is_empty() {
            return self.plan.home();
        }
        Location::default()
    }
    /// The person's subpopulation attribute, which selects their scoring parameters.
    pub fn subpopulation(&self) -> Option<&Value> {
        self.attributes.get("subpopulation")
    }
    /// Set the home location (zone, point and link together).
    pub fn set_location(&mut self, location: Location) {
        self.plan.home_location = location.clone();
        self.home_location = location;
    }
    /// Set the home zone.
    pub fn set_area(&mut self, area: &str) {
        self.home_location.area = Some(Sym::new(area));
        self.plan.home_location.area = Some(Sym::new(area));
    }
    /// Set the home point.
    pub fn set_loc(&mut self, loc: Point) {
        self.home_location.loc = Some(loc);
        self.plan.home_location.loc = Some(loc);
    }
    /// Replace the selected plan, keeping the person's home location.
    pub fn set_plan(&mut self, plan: Plan) {
        self.plan = plan;
    }
    /// Move vehicles named in the `vehicles` attribute from the manager to the person.
    pub fn assign_vehicles_from_manager(&mut self, manager: &mut VehicleManager) -> Result<()> {
        self.vehicles.clear();
        if let Some(Value::Map(m)) = self.attributes.shift_remove("vehicles") {
            for (mode, vid) in *m {
                self.vehicles.insert(mode, manager.pop(&vid)?);
            }
        }
        Ok(())
    }
    /// Activities of the selected plan.
    pub fn activities(&self) -> impl Iterator<Item = &Activity> {
        self.plan.activities()
    }
    /// Activities of the selected plan, mutably.
    pub fn activities_mut(&mut self) -> impl Iterator<Item = &mut Activity> {
        self.plan.activities_mut()
    }
    /// Number of activities in the selected plan.
    pub fn num_activities(&self) -> usize {
        self.plan.activities().count()
    }
    /// Legs of the selected plan.
    pub fn legs(&self) -> impl Iterator<Item = &Leg> {
        self.plan.legs()
    }
    /// Legs of the selected plan, mutably.
    pub fn legs_mut(&mut self) -> impl Iterator<Item = &mut Leg> {
        self.plan.legs_mut()
    }
    /// Number of legs in the selected plan.
    pub fn num_legs(&self) -> usize {
        self.plan.legs().count()
    }
    /// The person's electric vehicles, by mode.
    pub fn evs(&self) -> impl Iterator<Item = (&String, &Vehicle)> {
        self.vehicles.iter().filter(|(_, v)| v.is_electric())
    }
    /// Number of components in the selected plan.
    pub fn len(&self) -> usize {
        self.plan.len()
    }
    /// True if the selected plan is empty.
    pub fn is_empty(&self) -> bool {
        self.plan.is_empty()
    }
    /// The last component of the day.
    pub fn last_component(&self) -> Option<&PlanComponent> {
        self.plan.day.last()
    }
    /// The last activity of the day.
    pub fn last_activity(&self) -> Option<&Activity> {
        self.activities().last()
    }
    /// The last leg of the day.
    pub fn last_leg(&self) -> Option<&Leg> {
        self.legs().last()
    }
    /// The distinct activity types in the selected plan.
    pub fn activity_classes(&self) -> BTreeSet<String> {
        self.plan.activity_classes()
    }
    /// The distinct modes in the selected plan.
    pub fn mode_classes(&self) -> BTreeSet<String> {
        self.plan.mode_classes()
    }
    /// True if the plan passes sequence, time and location checks.
    pub fn has_valid_plan(&self) -> bool {
        self.plan.is_valid()
    }
    /// Check the plan; see [`Plan::validate`].
    pub fn validate(&self) -> Result<()> {
        self.plan.validate()
    }
    /// Error unless the plan is activities joined by legs.
    pub fn validate_sequence(&self) -> Result<()> {
        if !self.plan.valid_sequence() {
            return Err(PamError::SequenceValidation(format!("Person {} has invalid plan sequence", self.pid)));
        }
        Ok(())
    }
    /// Error unless the plan's times follow on.
    pub fn validate_times(&self) -> Result<()> {
        if !self.plan.valid_time_sequence() {
            return Err(PamError::InvalidTimeSequence(format!("Person {} has invalid plan times", self.pid)));
        }
        Ok(())
    }
    /// Error unless the plan's leg ends match its activities.
    pub fn validate_locations(&self) -> Result<()> {
        if !self.plan.valid_locations() {
            return Err(PamError::LocationsValidation(format!("Person {} has invalid plan locations", self.pid)));
        }
        Ok(())
    }
    /// True if the plan starts and ends with the same activity at the same place.
    pub fn closed_plan(&self) -> bool {
        self.plan.closed()
    }
    /// Type of the first activity of the day.
    pub fn first_activity(&self) -> Option<&str> {
        self.plan.first()
    }
    /// True if the plan starts and ends at home.
    pub fn home_based(&self) -> bool {
        self.plan.home_based()
    }
    /// Safely add a new component to the plan.
    pub fn add(&mut self, p: impl Into<PlanComponent>) -> Result<()> {
        self.plan.add(p)
    }
    /// Add activity end times based on the start time of the next component.
    pub fn finalise(&mut self) {
        self.plan.finalise_activity_end_times()
    }
    /// Repair the plan; see [`Plan::fix`].
    pub fn fix_plan(&mut self, crop: bool, times: bool, locations: bool) {
        self.plan.fix(crop, times, locations)
    }
    /// Empty the plan.
    pub fn clear_plan(&mut self) {
        self.plan.clear()
    }
    /// Print the person and their plan to standard output.
    pub fn print(&self) {
        println!("{self}");
        println!("{}", attributes_repr(&self.attributes));
        self.plan.print();
    }
    /// Save this person (losslessly) to a file; see [`crate::store`].
    pub fn save(&self, path: &str) -> Result<()> {
        crate::store::save_person(self, path)
    }
    /// Put a prefix in front of the person's id.
    pub fn reindex(&mut self, prefix: &str) {
        self.pid = format!("{prefix}{}", self.pid);
        self.pid_attribute = None;
    }
    /// Remove the activity at plan position `seq`; see [`Plan::remove_activity`].
    pub fn remove_activity(&mut self, seq: usize) -> Result<(Option<usize>, Option<usize>)> {
        self.plan.remove_activity(seq)
    }
    /// Move the activity at plan position `seq`; see [`Plan::move_activity`].
    pub fn move_activity(&mut self, seq: usize, default: &MoveTarget, new_mode: &str) -> Result<()> {
        self.plan.move_activity(seq, default, new_mode)
    }
    /// Close the gap left by a removed activity; see [`Plan::fill_plan`].
    pub fn fill_plan(&mut self, p_idx: Option<usize>, s_idx: Option<usize>) -> Result<()> {
        self.plan.fill_plan(p_idx, s_idx)
    }
    /// Replace the plan with a day at home.
    pub fn stay_at_home(&mut self) {
        self.plan.stay_at_home()
    }
}

/// Attributes as text: `{'name': value, ...}`.
pub fn attributes_repr(attributes: &Attributes) -> String {
    let items: Vec<String> = attributes
        .iter()
        .map(|(k, v)| match v {
            Value::Str(s) => format!("'{k}': '{s}'"),
            other => format!("'{k}': {}", other.to_text()),
        })
        .collect();
    format!("{{{}}}", items.join(", "))
}

/// Persons are equal if their attributes and plans are equal (ids ignored).
impl PartialEq for Person {
    fn eq(&self, other: &Person) -> bool {
        self.attributes == other.attributes
            && self.plan == other.plan
            && self.plans_non_selected.len() == other.plans_non_selected.len()
            && self.plans_non_selected.iter().zip(&other.plans_non_selected).all(|(a, b)| a == b)
    }
}

impl std::fmt::Display for Person {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Person: {}", self.pid)
    }
}
