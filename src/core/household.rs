//! A household: the people who live together, with shared attributes and a home location.
use super::*;
use crate::activity::{Activity, Leg};
use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::random::Random;
use crate::sym::Sym;
use crate::value::{Attributes, Num, Value};
use crate::vehicles::Vehicle;
use indexmap::IndexMap;
use std::collections::BTreeSet;

/// A household of persons.
#[derive(Debug, Clone)]
pub struct Household {
    /// Household id.
    pub hid: String,
    /// The people of the household, by person id, in the order they were added.
    pub people: IndexMap<String, Person>,
    /// Household attributes, such as the number of cars.
    pub attributes: Attributes,
    /// Weight: how many real households this one stands for. If unset, the average weight of its
    /// people is used ([`Household::freq`]).
    pub hh_freq: Option<Num>,
    /// Typed form of the household id, kept when ids were read from numeric
    /// tabular data so that it can be written back with the same type.
    pub hid_attribute: Option<Value>,
    location: Location,
}

impl Household {
    /// An empty household.
    pub fn new(hid: impl Into<String>) -> Household {
        Household {
            hid: hid.into(),
            people: IndexMap::new(),
            attributes: Attributes::new(),
            hh_freq: None,
            hid_attribute: None,
            location: Location::default(),
        }
    }
    /// Set the household's weight.
    pub fn with_freq(mut self, freq: impl Into<Num>) -> Household {
        self.hh_freq = Some(freq.into());
        self
    }
    /// Set the household's attributes.
    pub fn with_attributes(mut self, attributes: Attributes) -> Household {
        self.attributes = attributes;
        self
    }
    /// Set the household's home zone.
    pub fn with_area(mut self, area: &str) -> Household {
        self.location.area = Some(Sym::new(area));
        self
    }
    /// Set the household's home point.
    pub fn with_loc(mut self, loc: Point) -> Household {
        self.location.loc = Some(loc);
        self
    }
    /// Add a person, replacing any person with the same id.
    pub fn add(&mut self, person: Person) {
        // avoid the default over-allocation: most households hold a few people
        self.people.reserve_exact(1);
        self.people.insert(person.pid.clone(), person);
    }
    /// A person by id.
    pub fn get(&self, pid: &str) -> Option<&Person> {
        self.people.get(pid)
    }
    /// A person by id, mutably.
    pub fn get_mut(&mut self, pid: &str) -> Option<&mut Person> {
        self.people.get_mut(pid)
    }
    /// A person chosen at random.
    pub fn random_person(&self, rng: &mut Random) -> Option<&Person> {
        if self.people.is_empty() {
            return None;
        }
        let i = rng.index(self.people.len());
        self.people.get_index(i).map(|(_, p)| p)
    }
    /// Iterate `(pid, person)`.
    pub fn iter(&self) -> indexmap::map::Iter<'_, String, Person> {
        self.people.iter()
    }
    /// Number of people.
    pub fn len(&self) -> usize {
        self.people.len()
    }
    /// True if the household has no people.
    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
    }
    /// Number of people.
    pub fn size(&self) -> usize {
        self.people.len()
    }
    /// True if an equal person is in the household.
    pub fn contains(&self, other: &Person) -> bool {
        self.people.values().any(|p| p == other)
    }
    /// Household location: explicit, else the first person home that exists.
    pub fn location(&self) -> Location {
        if self.location.exists() {
            return self.location.clone();
        }
        for p in self.people.values() {
            let home = p.home();
            if home.exists() {
                return home;
            }
        }
        self.location.clone()
    }
    /// Set the household's own location record without touching its persons.
    pub fn set_own_location(&mut self, location: Location) {
        self.location = location;
    }
    /// Save this household (losslessly) to a file; see [`crate::store`].
    pub fn save(&self, path: &str) -> Result<()> {
        crate::store::save_household(self, path)
    }
    /// The household's own location record (without falling back to persons).
    pub fn own_location(&self) -> &Location {
        &self.location
    }
    /// Set both household and person home locations.
    pub fn set_location(&mut self, location: Location) {
        for p in self.people.values_mut() {
            p.set_location(location.clone());
        }
        self.location = location;
    }
    /// Set the home zone of the household and of everyone in it.
    pub fn set_area(&mut self, area: &str) {
        self.location.area = Some(Sym::new(area));
        for p in self.people.values_mut() {
            p.set_area(area);
        }
    }
    /// Set the home point of the household and of everyone in it.
    pub fn set_loc(&mut self, loc: Point) {
        self.location.loc = Some(loc);
        for p in self.people.values_mut() {
            p.set_loc(loc);
        }
    }
    /// Activities of everyone in the household.
    pub fn activities(&self) -> impl Iterator<Item = &Activity> {
        self.people.values().flat_map(|p| p.plan.activities())
    }
    /// The distinct activity types across the household.
    pub fn activity_classes(&self) -> BTreeSet<String> {
        self.activities().map(|a| a.act_str().to_string()).collect()
    }
    /// Legs of everyone in the household.
    pub fn legs(&self) -> impl Iterator<Item = &Leg> {
        self.people.values().flat_map(|p| p.plan.legs())
    }
    /// The distinct modes across the household.
    pub fn mode_classes(&self) -> BTreeSet<String> {
        self.legs().map(|l| l.mode_str().to_string()).collect()
    }
    /// Values for an attribute key: the household's own, else those of its occupants.
    pub fn get_attribute(&self, key: &str) -> Vec<Value> {
        if let Some(v) = self.attributes.get(key) {
            return vec![v.clone()];
        }
        let mut out: Vec<Value> = Vec::new();
        for p in self.people.values() {
            let v = p.attributes.get(key).cloned().unwrap_or(Value::Null);
            if !out.contains(&v) {
                out.push(v);
            }
        }
        out
    }
    /// The subpopulations of the household's people.
    pub fn subpopulation(&self) -> Vec<Value> {
        self.get_attribute("subpopulation")
    }
    /// The household's vehicles as `(pid, mode, vehicle)`.
    pub fn vehicles(&self) -> impl Iterator<Item = (&String, &String, &Vehicle)> {
        self.people.iter().flat_map(|(pid, p)| p.vehicles.iter().map(move |(m, v)| (pid, m, v)))
    }
    /// Household weight; if unset, the average weight of its members.
    pub fn freq(&self) -> Option<Num> {
        match self.hh_freq {
            Some(f) if !f.is_zero() => Some(f),
            _ => self.av_person_freq(),
        }
    }
    /// Set the household's weight.
    pub fn set_freq(&mut self, freq: impl Into<Num>) {
        self.hh_freq = Some(freq.into());
    }
    /// Average weight of the household's people, or `None` if it is empty or any person has no
    /// weight.
    pub fn av_person_freq(&self) -> Option<Num> {
        if self.people.is_empty() {
            return None;
        }
        let freqs: Option<Vec<Num>> = self.people.values().map(|p| p.freq()).collect();
        freqs.map(|f| Num::sum(f) / self.people.len() as f64)
    }
    /// Repair everyone's plans; see [`Plan::fix`](crate::activity::Plan::fix).
    pub fn fix_plans(&mut self, crop: bool, times: bool, locations: bool) {
        for p in self.people.values_mut() {
            p.fix_plan(crop, times, locations);
        }
    }
    /// Activities (type, location and times) carried out by more than one member.
    pub fn shared_activities(&self) -> Vec<Activity> {
        let mut shared = Vec::new();
        let mut household_activities: Vec<Activity> = Vec::new();
        for p in self.people.values() {
            for a in p.activities() {
                if a.isin_exact(&household_activities) {
                    shared.push(a.clone());
                } else {
                    household_activities.push(a.clone());
                }
            }
        }
        shared
    }
    /// Print the household and its people to standard output.
    pub fn print(&self) {
        println!("{self}");
        println!("{}", attributes_repr(&self.attributes));
        for p in self.people.values() {
            p.print();
        }
    }
    /// Unsafe addition of persons (no guarantee of unique ids).
    pub fn extend(&mut self, other: &Household) {
        for (pid, p) in &other.people {
            self.people.insert(pid.clone(), p.clone());
        }
    }
    /// Reindex the household and all its persons with a prefix.
    /// Put a prefix in front of the household's id and its people's ids. Fails if that would make
    /// two people's ids the same.
    pub fn reindex(&mut self, prefix: &str) -> Result<()> {
        self.hid = format!("{prefix}{}", self.hid);
        self.hid_attribute = None;
        let pids: Vec<String> = self.people.keys().cloned().collect();
        for pid in pids {
            let new_pid = format!("{prefix}{pid}");
            if self.people.contains_key(&new_pid) {
                return Err(PamError::NotFound(format!("Duplicate person identifier (pid): {new_pid}")));
            }
            let mut person = self.people.shift_remove(&pid).unwrap();
            person.reindex(prefix);
            self.people.insert(new_pid, person);
        }
        Ok(())
    }
}

/// Households are equal if their attributes and members are equal (ids ignored).
impl PartialEq for Household {
    fn eq(&self, other: &Household) -> bool {
        if self.attributes != other.attributes || self.len() != other.len() {
            return false;
        }
        // members are compared in order (its search
        // for a match only ever tries the first member not yet matched).
        self.people.values().zip(other.people.values()).all(|(a, b)| a == b)
    }
}

impl std::fmt::Display for Household {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Household: {}", self.hid)
    }
}

impl std::ops::Index<&str> for Household {
    type Output = Person;
    fn index(&self, pid: &str) -> &Person {
        &self.people[pid]
    }
}
impl std::ops::IndexMut<&str> for Household {
    fn index_mut(&mut self, pid: &str) -> &mut Person {
        &mut self.people[pid]
    }
}
