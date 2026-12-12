//! A population: every household, and the operations that work across them.
use super::*;
use crate::activity::{Leg, Plan, PlanComponent};
use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::random::Random;
use crate::sym::Sym;
use crate::time::Delta;
use crate::value::{Num, Value};
use crate::variables::LONG_TERM_ACTIVITIES;
use crate::vehicles::{Vehicle, VehicleManager, VehicleType};
use indexmap::IndexMap;
use std::borrow::Cow;
use std::collections::BTreeSet;

/// The bytes a population holds, by what holds them ([`Population::held`]). An account
/// made by going through the population and adding up sizes: it leaves out what the
/// allocator adds around each piece, the table of shared names, and the text of routes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Held {
    /// The households themselves.
    pub households: usize,
    /// The people themselves, with any vehicles.
    pub people: usize,
    /// The attributes of households and people: a name and a value each.
    pub attributes: usize,
    /// The activities and legs of every plan.
    pub plans: usize,
    /// The text of ids and of attribute values.
    pub text: usize,
}

impl Held {
    /// All of it.
    pub fn total(&self) -> usize {
        self.households + self.people + self.attributes + self.plans + self.text
    }
}

/// A population of households.
#[derive(Debug, Clone, Default)]
pub struct Population {
    /// A name for the population, used for output folders and plot labels.
    pub name: Option<String>,
    /// Households by id, in the order they were added.
    pub households: IndexMap<String, Household>,
    /// Vehicle types and any vehicles not assigned to a person.
    pub vehicles_manager: VehicleManager,
}

impl Population {
    /// An empty population.
    pub fn new() -> Population {
        Population::default()
    }
    /// An empty, named population.
    pub fn with_name(name: &str) -> Population {
        Population { name: Some(name.to_string()), ..Default::default() }
    }
    /// Add a household, replacing any household with the same id.
    pub fn add(&mut self, household: Household) {
        self.households.insert(household.hid.clone(), household);
    }
    /// Move the households of another population into this one, after those already
    /// here, and return how many came. A household id that is in both is an error, and
    /// then nothing is moved. Only households come: the other population's name and
    /// vehicles are dropped.
    ///
    /// This is how a population too large to build in one go is built in parts: each
    /// part from the rows of some of the households, appended in turn.
    pub fn append(&mut self, other: Population) -> Result<usize> {
        if let Some(hid) = other.households.keys().find(|hid| self.households.contains_key(*hid)) {
            return Err(PamError::InvalidInput(format!("household {hid} is already in the population")));
        }
        let added = other.households.len();
        self.households.extend(other.households);
        Ok(added)
    }
    /// The bytes the population holds, by what holds them.
    pub fn held(&self) -> Held {
        let households = self.households.capacity() * entry(std::mem::size_of::<(String, Household)>());
        let mut held = Held { households, ..Default::default() };
        for (key, household) in &self.households {
            held.text += key.capacity();
            held_in(household, &mut held);
        }
        held
    }
    /// Add a person directly, in a new single person household of the same id.
    pub fn add_person(&mut self, person: Person) {
        let mut hh = Household::new(person.pid.clone());
        hh.add(person);
        self.add(hh);
    }
    /// The household with the given id.
    pub fn get(&self, hid: &str) -> Option<&Household> {
        self.households.get(hid)
    }
    /// The household with the given id, mutably.
    pub fn get_mut(&mut self, hid: &str) -> Option<&mut Household> {
        self.households.get_mut(hid)
    }
    /// True if there is a household with the given id.
    pub fn contains(&self, hid: &str) -> bool {
        self.get(hid).is_some()
    }
    /// Iterate `(key, household)`.
    pub fn iter(&self) -> indexmap::map::Iter<'_, String, Household> {
        self.households.iter()
    }
    /// Iterate `(hid, pid, person)`.
    pub fn people(&self) -> impl Iterator<Item = (&String, &String, &Person)> {
        self.households.values().flat_map(|hh| hh.people.iter().map(move |(pid, p)| (&hh.hid, pid, p)))
    }
    /// Everyone in the population, mutably.
    pub fn people_mut(&mut self) -> impl Iterator<Item = &mut Person> {
        self.households.values_mut().flat_map(|hh| hh.people.values_mut())
    }
    /// Everyone's selected plan.
    pub fn plans(&self) -> impl Iterator<Item = &Plan> {
        self.people().map(|(_, _, p)| &p.plan)
    }
    /// Unweighted person count.
    pub fn population(&self) -> usize {
        self.households.values().map(|h| h.len()).sum()
    }
    /// Number of people (unweighted).
    pub fn len(&self) -> usize {
        self.population()
    }
    /// True if there are no people.
    pub fn is_empty(&self) -> bool {
        self.population() == 0
    }
    /// True if an equal household is in the population.
    pub fn contains_household(&self, other: &Household) -> bool {
        self.households.values().any(|h| h == other)
    }
    /// True if an equal person is in the population.
    pub fn contains_person(&self, other: &Person) -> bool {
        self.people().any(|(_, _, p)| p == other)
    }
    /// Number of households (unweighted).
    pub fn num_households(&self) -> usize {
        self.households.len()
    }
    /// Weighted size (sum of household weights), if all are known.
    pub fn size(&self) -> Option<Num> {
        self.freq()
    }
    /// Total weight of the households: the size of the real population this one stands for. `None`
    /// if any household has no weight.
    pub fn freq(&self) -> Option<Num> {
        let freqs: Option<Vec<Num>> = self.households.values().map(|h| h.freq()).collect();
        freqs.map(Num::sum)
    }
    /// The distinct activity types in the population.
    pub fn activity_classes(&self) -> BTreeSet<String> {
        self.people().flat_map(|(_, _, p)| p.activity_classes()).collect()
    }
    /// The distinct modes in the population.
    pub fn mode_classes(&self) -> BTreeSet<String> {
        self.people().flat_map(|(_, _, p)| p.mode_classes()).collect()
    }
    /// The distinct subpopulations in the population.
    pub fn subpopulations(&self) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        for (_, _, p) in self.people() {
            let v = p.subpopulation().cloned().unwrap_or(Value::Null);
            if !out.contains(&v) {
                out.push(v);
            }
        }
        out
    }
    /// Observed values (as strings, first seen order) of each attribute key,
    /// limited to `show` values per key.
    pub fn attributes(&self, show: usize) -> IndexMap<String, Vec<String>> {
        let mut attributes: IndexMap<String, Vec<String>> = IndexMap::new();
        for hh in self.households.values() {
            for (k, v) in &hh.attributes {
                let e = attributes.entry(k.to_string()).or_default();
                let s = v.to_text();
                if !e.contains(&s) {
                    e.push(s);
                }
            }
            for p in hh.people.values() {
                for (k, v) in &p.attributes {
                    let e = attributes.entry(k.to_string()).or_default();
                    let s = v.to_text();
                    if !e.contains(&s) {
                        e.push(s);
                    }
                }
            }
        }
        for v in attributes.values_mut() {
            if v.len() > show {
                v.truncate(show);
            }
        }
        attributes
    }

    // ---- vehicles ----

    /// (Re)build the vehicles manager from the vehicles held by persons.
    pub fn rebuild_vehicles_manager(&mut self) -> Result<()> {
        self.vehicles_manager.clear_vehs();
        self.update_vehicles_manager()
    }
    /// Rebuild the vehicle manager's list of vehicles from the vehicles people hold. Fails if two
    /// vehicles share an id.
    pub fn update_vehicles_manager(&mut self) -> Result<()> {
        let mut vehs: IndexMap<String, Vehicle> = IndexMap::new();
        for (_, _, _, veh) in self.vehicles() {
            if vehs.contains_key(&veh.vid) {
                return Err(PamError::VehicleId(format!("Failed to build due to duplicate vehicle id: {}", veh.vid)));
            }
            vehs.insert(veh.vid.clone(), veh.clone());
        }
        self.vehicles_manager.vehicles.extend(vehs);
        self.vehicles_manager.is_consistent()?;
        Ok(())
    }
    /// Check that all person vehicles have types defined by the vehicles manager.
    pub fn check_vehicles(&self) -> Result<bool> {
        for (_, _, _, veh) in self.vehicles() {
            if !self.vehicles_manager.veh_types.contains_key(&veh.type_id) {
                return Err(PamError::VehicleId(format!(
                    "Failed to find veh type of id '{}', specified for veh id '{}'.",
                    veh.type_id, veh.vid
                )));
            }
        }
        Ok(true)
    }
    /// The vehicle types known to the population.
    pub fn vehicle_types(&self) -> &IndexMap<String, VehicleType> {
        &self.vehicles_manager.veh_types
    }
    /// Iterate `(hid, pid, mode, vehicle)`.
    pub fn vehicles(&self) -> impl Iterator<Item = (&String, &String, &String, &Vehicle)> {
        self.people().flat_map(|(hid, pid, p)| p.vehicles.iter().map(move |(m, v)| (hid, pid, m, v)))
    }
    /// Electric vehicles as `(hid, pid, mode, vehicle)`.
    pub fn evs(&self) -> impl Iterator<Item = (&String, &String, &String, &Vehicle)> {
        self.vehicles().filter(|(_, _, _, v)| v.is_electric())
    }
    /// True if anyone has a vehicle.
    pub fn has_vehicles(&self) -> bool {
        self.vehicles().next().is_some()
    }
    /// True if anyone has an electric vehicle.
    pub fn has_electric_vehicles(&self) -> bool {
        self.evs().next().is_some()
    }
    /// Add a vehicle type.
    pub fn add_veh_type(&mut self, vehicle_type: VehicleType) {
        self.vehicles_manager.add_type(vehicle_type)
    }
    /// Remove a vehicle type. Fails if there is no type of that name.
    pub fn remove_vehicle_type(&mut self, tid: &str) -> Result<()> {
        self.vehicles_manager.remove_type(tid)
    }
    /// Add a vehicle of the given mode to a person, checking the id is unique
    /// and the vehicle type is known.
    pub fn add_veh(&mut self, hid: &str, pid: &str, mode: &str, vehicle: Vehicle) -> Result<()> {
        if !self.vehicles_manager.veh_types.contains_key(&vehicle.type_id) {
            return Err(PamError::InvalidInput(format!(
                "Unable to add vehicle with unknown type: '{}'.",
                vehicle.type_id
            )));
        }
        let replacing = self
            .get(hid)
            .and_then(|h| h.get(pid))
            .ok_or_else(|| PamError::NotFound(format!("{hid}/{pid}")))?
            .vehicles
            .get(mode)
            .is_some_and(|v| v.vid == vehicle.vid);
        if !replacing && self.vehicles().any(|(_, _, _, v)| v.vid == vehicle.vid) {
            return Err(PamError::InvalidInput(format!(
                "Unable to add vehicle with duplicate vehicle id (vid): {}",
                vehicle.vid
            )));
        }
        if let Some(person) = self.get_mut(hid).and_then(|h| h.people.get_mut(pid)) {
            person.vehicles.insert(mode.to_string(), vehicle);
        }
        Ok(())
    }

    /// A household chosen at random.
    pub fn random_household(&self, rng: &mut Random) -> Option<&Household> {
        if self.households.is_empty() {
            return None;
        }
        let i = rng.index(self.households.len());
        self.households.get_index(i).map(|(_, h)| h)
    }
    /// A person chosen at random (a random household, then a random member).
    pub fn random_person(&self, rng: &mut Random) -> Option<&Person> {
        self.random_household(rng).and_then(|h| h.random_person(rng))
    }

    /// Save the population (losslessly) to a file; see [`crate::store`].
    pub fn save(&self, path: &str) -> Result<()> {
        crate::store::save_population(self, path)
    }
    /// Load a population saved with [`Population::save`].
    pub fn load(path: &str) -> Result<Population> {
        crate::store::load_population(path)
    }

    /// Release spare capacity held by the population's containers.
    pub fn shrink_to_fit(&mut self) {
        self.households.shrink_to_fit();
        for hh in self.households.values_mut() {
            hh.people.shrink_to_fit();
            for p in hh.people.values_mut() {
                p.plan.day.shrink_to_fit();
            }
        }
    }

    /// Counts of households, people, activities and legs.
    pub fn stats(&self) -> Stats {
        let mut s = Stats { num_households: 0, num_people: 0, num_activities: 0, num_legs: 0 };
        for hh in self.households.values() {
            s.num_households += 1;
            for p in hh.people.values() {
                s.num_people += 1;
                s.num_activities += p.num_activities();
                s.num_legs += p.num_legs();
            }
        }
        s
    }

    fn travel_record(hid: &str, pid: &str, person: &Person, seq: usize, leg: &Leg) -> Result<TravelRecord> {
        let euclidean_distance = leg.euclidean_distance().ok_or_else(|| {
            PamError::InvalidValue(format!(
                "Cannot calculate euclidean distance for person {pid}: legs require start and end point locations."
            ))
        })?;
        Ok(TravelRecord {
            pid: pid.to_string(),
            hid: hid.to_string(),
            hzone: person.home().area,
            ozone: leg.start_location.area,
            dzone: leg.end_location.area,
            oloc: leg.start_location.clone(),
            dloc: leg.end_location.clone(),
            seq,
            purp: leg.purp,
            mode: leg.mode,
            tst: leg.start_time,
            tet: leg.end_time,
            duration: leg.duration().minutes(),
            euclidean_distance,
            freq: person.freq(),
            attributes: person.attributes.clone(),
        })
    }

    /// Trip records (multi-leg trips merged) of one person.
    pub fn person_trip_records(hid: &str, pid: &str, person: &Person) -> Result<Vec<TravelRecord>> {
        person
            .plan
            .trips()
            .iter()
            .enumerate()
            .map(|(seq, trip)| Self::travel_record(hid, pid, person, seq, trip))
            .collect()
    }

    /// Tabular record of all legs.
    pub fn legs_df(&self) -> Result<Vec<TravelRecord>> {
        let mut out = Vec::new();
        for (hid, pid, person) in self.people() {
            for (seq, leg) in person.legs().enumerate() {
                out.push(Self::travel_record(hid, pid, person, seq, leg)?);
            }
        }
        Ok(out)
    }

    /// Tabular record of all trips (multi-leg trips merged).
    pub fn trips_df(&self) -> Result<Vec<TravelRecord>> {
        let mut out = Vec::new();
        for (hid, pid, person) in self.people() {
            for (seq, trip) in person.plan.trips().iter().enumerate() {
                out.push(Self::travel_record(hid, pid, person, seq, trip)?);
            }
        }
        Ok(out)
    }

    /// Repair every plan; see [`Plan::fix`].
    pub fn fix_plans(&mut self, crop: bool, times: bool, locations: bool) {
        for p in self.people_mut() {
            p.fix_plan(crop, times, locations);
        }
    }
    /// Check every plan; the error names the first that fails.
    pub fn validate(&self) -> Result<()> {
        for (_, _, p) in self.people() {
            p.validate()?;
        }
        Ok(())
    }
    /// Print the whole population to standard output.
    pub fn print(&self) {
        println!("{self}");
        for hh in self.households.values() {
            hh.print();
        }
    }
    /// Write the population to a directory of csv (and geojson) files.
    pub fn to_csv(&self, dir: &str, crs: Option<&str>, to_crs: Option<&str>, geojson: bool) -> Result<()> {
        crate::write::diary::to_csv(self, dir, crs, to_crs, geojson)
    }

    /// As [`Population::extend`], but moves the other population's households
    /// rather than copying them.
    pub fn absorb(&mut self, other: Population) {
        for (hid, hh) in other.households {
            self.households.insert(hid, hh);
        }
    }

    /// Unsafe addition (no guarantee of unique ids): later households replace
    /// earlier ones with the same id.
    pub fn extend(&mut self, other: &Population) {
        for (hid, hh) in &other.households {
            self.households.insert(hid.clone(), hh.clone());
        }
    }
    /// Add a copy of a household, replacing any with the same id.
    pub fn extend_household(&mut self, other: &Household) {
        self.households.insert(other.hid.clone(), other.clone());
    }
    /// Add a copy of a person as a household of one.
    pub fn extend_person(&mut self, other: &Person) {
        let mut hh = Household::new(other.pid.clone());
        hh.people.insert(other.pid.clone(), other.clone());
        self.households.insert(other.pid.clone(), hh);
    }

    /// Reindex all household and person identifiers with a prefix.
    pub fn reindex(&mut self, prefix: &str) -> Result<()> {
        let keys: Vec<String> = self.households.keys().cloned().collect();
        for key in keys {
            let Some(mut hh) = self.households.shift_remove(&key) else { continue };
            hh.reindex(prefix)?;
            if self.households.contains_key(&hh.hid) {
                return Err(PamError::NotFound(format!("Duplicate household identifier (hid): {}", hh.hid)));
            }
            self.households.insert(hh.hid.clone(), hh);
        }
        Ok(())
    }

    /// Safe addition: the other population's ids are prefixed first.
    pub fn combine(&mut self, mut other: Population, prefix: &str) -> Result<()> {
        other.reindex(prefix)?;
        self.extend(&other);
        Ok(())
    }
    /// Add a household after putting `prefix` in front of its ids, replacing any household that
    /// already has the resulting id.
    pub fn combine_household(&mut self, mut other: Household, prefix: &str) -> Result<()> {
        other.reindex(prefix)?;
        self.extend_household(&other);
        Ok(())
    }
    /// Add a person, as a household of one, after putting `prefix` in front of their id.
    pub fn combine_person(&mut self, other: Person, prefix: &str) -> Result<()> {
        let mut hh = Household::new(other.pid.clone());
        hh.add(other);
        hh.reindex(prefix)?;
        self.extend_household(&hh);
        Ok(())
    }

    /// Sample point locations for all activities using a sampler.
    ///
    /// Households share locations for activities of the same type in the same
    /// zone when the type is a long term activity (home, work, education...).
    /// Escort activities (prefixed `escort_`) are treated as the escorted
    /// activity. With `location_override` false, existing locations are kept.
    pub fn sample_locs(
        &mut self,
        sampler: &mut dyn LocationSampler,
        long_term_activities: Option<&[&str]>,
        joint_trips_prefix: &str,
        location_override: bool,
    ) -> Result<()> {
        self.sample_locs_impl(sampler, long_term_activities, joint_trips_prefix, location_override, false)
    }

    /// As [`Population::sample_locs`], but passes the previous mode, leg
    /// duration and location to the sampler for rule based sampling.
    pub fn sample_locs_complex(
        &mut self,
        sampler: &mut dyn LocationSampler,
        long_term_activities: Option<&[&str]>,
        joint_trips_prefix: &str,
    ) -> Result<()> {
        self.sample_locs_impl(sampler, long_term_activities, joint_trips_prefix, true, true)
    }

    fn sample_locs_impl(
        &mut self,
        sampler: &mut dyn LocationSampler,
        long_term_activities: Option<&[&str]>,
        joint_trips_prefix: &str,
        location_override: bool,
        complex: bool,
    ) -> Result<()> {
        sample_locations(self, sampler, long_term_activities, joint_trips_prefix, location_override, complex)
    }
}

impl Households for Population {
    fn count(&self) -> usize {
        self.households.len()
    }
    fn id(&self, position: usize) -> Option<&str> {
        self.households.get_index(position).map(|(_, household)| household.hid.as_str())
    }
    fn shape(&self, position: usize) -> Option<(usize, usize, usize)> {
        self.households.get_index(position).map(|(_, household)| shape_of(household))
    }
    fn at(&self, position: usize) -> Option<Cow<'_, Household>> {
        self.households.get_index(position).map(|(_, household)| Cow::Borrowed(household))
    }
    fn find(&self, hid: &str) -> Option<usize> {
        self.households.get_index_of(hid)
    }
    fn each(&self, f: &mut dyn FnMut(usize, &Household) -> Result<()>) -> Result<()> {
        for (position, household) in self.households.values().enumerate() {
            f(position, household)?;
        }
        Ok(())
    }
    fn change(&mut self, position: usize, f: &mut dyn FnMut(&mut Household) -> Result<()>) -> Result<()> {
        match self.households.get_index_mut(position) {
            Some((_, household)) => f(household),
            None => Err(PamError::OutOfRange(format!("there is no household at position {position}"))),
        }
    }
    fn each_mut(&mut self, f: &mut dyn FnMut(usize, &mut Household) -> Result<()>) -> Result<()> {
        for (position, household) in self.households.values_mut().enumerate() {
            f(position, household)?;
        }
        Ok(())
    }
}

/// The bytes a map keeps for each place it has room for: the entry, its hash and its position.
fn entry(bytes: usize) -> usize {
    bytes + 2 * std::mem::size_of::<usize>()
}

/// Add to an account the bytes a household holds, apart from its own place in a population.
pub(super) fn held_in(household: &Household, held: &mut Held) {
    use std::mem::size_of;
    let text_of = |id: &Option<Value>| id.as_ref().map_or(0, Value::stored_bytes);
    let plan = |plan: &Plan| {
        let legs: usize = plan
            .day
            .iter()
            .map(|component| match component {
                PlanComponent::Leg(leg) => {
                    let route = match &leg.route.xml {
                        Some(xml) => size_of::<crate::activity::RouteXml>() + xml.attributes.stored_bytes(),
                        None => 0,
                    };
                    leg.attributes.stored_bytes() + route
                }
                PlanComponent::Activity(_) => 0,
            })
            .sum();
        plan.day.capacity() * size_of::<PlanComponent>() + legs
    };
    held.text += household.hid.capacity() + text_of(&household.hid_attribute);
    let values = household.attributes.stored_bytes();
    let texts: usize = household.attributes.iter().map(|(_, value)| value.stored_bytes()).sum();
    held.attributes += values - texts;
    held.text += texts;
    held.people += household.people.capacity() * entry(size_of::<(String, Person)>());
    for (key, person) in &household.people {
        held.text += key.capacity() + person.pid.capacity() + text_of(&person.pid_attribute);
        let values = person.attributes.stored_bytes();
        let texts: usize = person.attributes.iter().map(|(_, value)| value.stored_bytes()).sum();
        held.attributes += values - texts;
        held.text += texts;
        held.people += person.vehicles.capacity() * entry(size_of::<(String, Vehicle)>());
        held.plans += plan(&person.plan);
        held.plans += person.plans_non_selected.capacity() * size_of::<Plan>();
        held.plans += person.plans_non_selected.iter().map(&plan).sum::<usize>();
    }
}

/// Sample point locations for all activities of households however they are held: what
/// [`Population::sample_locs`] does, and with `complex` what
/// [`Population::sample_locs_complex`] does.
pub fn sample_locations<P: Households + ?Sized>(
    population: &mut P,
    sampler: &mut dyn LocationSampler,
    long_term_activities: Option<&[&str]>,
    joint_trips_prefix: &str,
    location_override: bool,
    complex: bool,
) -> Result<()> {
    let long_term: Vec<&str> = long_term_activities.map(|l| l.to_vec()).unwrap_or(LONG_TERM_ACTIVITIES.to_vec());
    let none = SampleContext::default();
    population.each_mut(&mut |_: usize, household: &mut Household| -> Result<()> {
        let hh_area = household.location().area;
        let home_loc = Location {
            area: hh_area,
            loc: sampler.sample(hh_area.map(|a| a.as_str()).unwrap_or(""), "home", &none)?,
            link: None,
        };
        let mut unique: IndexMap<(Option<Sym>, String), Location> = IndexMap::new();
        unique.insert((hh_area, "home".to_string()), home_loc);

        for person in household.people.values_mut() {
            let mut mode: Option<Sym> = None;
            let mut previous_duration: Option<Delta> = None;
            let mut previous_loc: Option<Point> = None;
            for component in person.plan.day.iter_mut() {
                match component {
                    PlanComponent::Leg(leg) => {
                        mode = leg.mode;
                        previous_duration = Some(leg.duration());
                    }
                    PlanComponent::Activity(act) => {
                        let name = act.act_str().to_string();
                        let target_act = name.strip_prefix(joint_trips_prefix).unwrap_or(&name).to_string();
                        let key = (act.location.area, target_act.clone());
                        if let Some(location) = unique.get(&key) {
                            act.location = location.clone();
                        } else if location_override || act.location.loc.is_none() {
                            let ctx = if complex {
                                SampleContext { mode: mode.map(|m| m.as_str()), previous_duration, previous_loc }
                            } else {
                                SampleContext::default()
                            };
                            let location = Location {
                                area: act.location.area,
                                loc: sampler.sample(
                                    act.location.area.map(|a| a.as_str()).unwrap_or(""),
                                    &target_act,
                                    &ctx,
                                )?,
                                link: None,
                            };
                            if long_term.contains(&target_act.as_str()) {
                                unique.insert(key, location.clone());
                            }
                            act.location = location;
                        }
                        previous_loc = act.location.loc;
                    }
                }
            }
            person.plan.autocomplete_matsim();
        }
        Ok(())
    })
}

/// Populations are equal if their households are equal (ids ignored).
impl PartialEq for Population {
    fn eq(&self, other: &Population) -> bool {
        if self.len() != other.len() || self.stats() != other.stats() {
            return false;
        }
        // households are compared in order (its
        // search for a match only ever tries the first one not yet matched).
        // Comparing pairwise gives the same answer without its quadratic cost.
        self.households.values().zip(other.households.values()).all(|(a, b)| a == b)
    }
}

impl std::fmt::Display for Population {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Population: {} people in {} households.", self.population(), self.num_households())
    }
}

impl std::ops::Index<&str> for Population {
    type Output = Household;
    fn index(&self, hid: &str) -> &Household {
        self.get(hid).unwrap_or_else(|| panic!("no household '{hid}'"))
    }
}
impl std::ops::IndexMut<&str> for Population {
    fn index_mut(&mut self, hid: &str) -> &mut Household {
        self.get_mut(hid).unwrap_or_else(|| panic!("no household '{hid}'"))
    }
}
