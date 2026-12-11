//! MATSim population xml reader.
use crate::activity::{Activity, Leg, Plan, Route, RouteXml};
use crate::core::{Household, Person, Population};
use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::sym::{StrMap, Sym};
use crate::time::{Delta, Time};
use crate::value::{Attributes, Num, Value};
use crate::variables::START_OF_DAY;
use crate::vehicles::VehicleManager;
use crate::xml::{self, Element};
use indexmap::IndexMap;

/// Options for reading MATSim plans.
#[derive(Debug, Clone)]
pub struct ReadMatsimOptions {
    /// Separate attributes file (MATSim v11 only).
    pub attributes_path: Option<String>,
    /// Path to a MATSim vehicles file, if vehicles are to be read.
    pub all_vehicles_path: Option<String>,
    /// Path to a MATSim electric vehicles file, if there is one.
    pub electric_vehicles_path: Option<String>,
    /// Weight given to each person and household.
    pub weight: Num,
    /// MATSim plans version: 11 or 12.
    pub version: u8,
    /// Person attribute holding a household id.
    pub household_key: Option<String>,
    /// Simplify multi-leg transit trips into single trips.
    pub simplify_pt_trips: bool,
    /// Fill missing leg locations from adjacent activities.
    pub autocomplete: bool,
    /// Crop plans that go beyond 24 hours.
    pub crop: bool,
    /// Keep non selected plans (in `Person::plans_non_selected`).
    pub keep_non_selected: bool,
    /// Read the attributes of each leg.
    pub leg_attributes: bool,
    /// Read the route of each leg (links, distance). Needed to write the plans back for a warm
    /// start.
    pub leg_route: bool,
    /// Read person ids and attributes only (plans are left empty).
    pub skip_plans: bool,
}

impl Default for ReadMatsimOptions {
    fn default() -> Self {
        ReadMatsimOptions {
            attributes_path: None,
            all_vehicles_path: None,
            electric_vehicles_path: None,
            weight: Num::Int(100),
            version: 12,
            household_key: None,
            simplify_pt_trips: false,
            autocomplete: true,
            crop: false,
            keep_non_selected: false,
            leg_attributes: true,
            leg_route: true,
            skip_plans: false,
        }
    }
}

impl ReadMatsimOptions {
    /// Set the weight given to every person.
    pub fn weight(mut self, w: impl Into<Num>) -> Self {
        self.weight = w.into();
        self
    }
    /// Set the person attribute that holds the household id.
    pub fn household_key(mut self, key: &str) -> Self {
        self.household_key = Some(key.to_string());
        self
    }
    /// Set the MATSim plans version (11 or 12).
    pub fn version(mut self, v: u8) -> Self {
        self.version = v;
        self
    }
    /// Choose whether unselected plans are read too.
    pub fn keep_non_selected(mut self, keep: bool) -> Self {
        self.keep_non_selected = keep;
        self
    }
}

/// Load a MATSim format population.
///
/// Households can be maintained using a household id held as a person
/// attribute (`household_key`); otherwise each person gets their own household.
pub fn read_matsim(plans_path: &str, opts: &ReadMatsimOptions) -> Result<Population> {
    let mut population = Population::new();
    if opts.attributes_path.is_some() && opts.version == 12 {
        return Err(PamError::InvalidInput(
            "\nYou have provided an attributes_path and enabled matsim version 12, but\nv12 does not require an attributes input:\nEither remove the attributes_path arg, or enable version 11.\n"
                .into(),
        ));
    }
    if opts.version != 11 && opts.version != 12 {
        return Err(PamError::InvalidInput("Version must be set to 11 or 12.".into()));
    }
    if let Some(vehs) = &opts.all_vehicles_path {
        population.vehicles_manager.from_xml(vehs, opts.electric_vehicles_path.as_deref())?;
    }
    let attributes = match &opts.attributes_path {
        Some(p) => load_attributes_map(p)?,
        None => IndexMap::new(),
    };
    let mut manager = std::mem::take(&mut population.vehicles_manager);
    let weight = opts.weight;
    stream_matsim_persons(plans_path, opts, &attributes, &mut manager, |person| {
        let key =
            opts.household_key.as_ref().and_then(|k| person.attributes.get(k)).filter(|v| v.is_present()).cloned();
        match key {
            Some(value) => {
                let hid = value.to_text();
                if let Some(hh) = population.households.get_mut(&hid).filter(|h| !h.is_empty()) {
                    hh.add(person);
                } else {
                    let mut hh = Household::new(hid);
                    if !matches!(value, Value::Str(_)) {
                        hh.hid_attribute = Some(value);
                    }
                    hh.hh_freq = Some(weight);
                    hh.add(person);
                    population.add(hh);
                }
            }
            None => {
                let mut hh = Household::new(person.pid.clone());
                hh.hh_freq = Some(weight);
                hh.add(person);
                population.add(hh);
            }
        }
        Ok(())
    })?;
    population.vehicles_manager = manager;
    population.shrink_to_fit();
    Ok(population)
}

/// Stream persons from a MATSim plans file, calling `f` with each.
///
/// `attributes` supplies person attributes for version 11 plans. Vehicles
/// named by a person's `vehicles` attribute are moved out of the manager.
pub fn stream_matsim_persons<F>(
    plans_path: &str,
    opts: &ReadMatsimOptions,
    attributes: &IndexMap<String, Attributes>,
    vehicles_manager: &mut VehicleManager,
    mut f: F,
) -> Result<()>
where
    F: FnMut(Person) -> Result<()>,
{
    if opts.version != 11 && opts.version != 12 {
        return Err(PamError::InvalidInput("Version must be set to 11 or 12.".into()));
    }
    // attach vehicles and hand the person on; vehicles are taken from the
    // manager in file order, so this part is never done in parallel
    let with_vehicles = !vehicles_manager.is_empty();
    let mut deliver = |(mut person, vehicles): Parsed| -> Result<()> {
        match vehicles {
            Some(Value::Map(m)) if !vehicles_manager.is_empty() => {
                for (mode, vid) in *m {
                    person.vehicles.insert(mode, vehicles_manager.pop(&vid)?);
                }
            }
            // no vehicles left to hand out: the attribute stays an attribute
            Some(other) => {
                person.attributes.insert("vehicles", other);
            }
            None => {}
        }
        f(person)
    };
    let threads = rayon::current_num_threads();
    if threads < 2 {
        return xml::for_each_element(plans_path, "person", |person_xml| {
            deliver(person_from_element(person_xml, opts, attributes, with_vehicles)?)
        });
    }

    // several threads: cut the file into person elements, parse a few
    // batches of them at once, and deliver the people in file order
    use rayon::prelude::*;
    const BATCH_BYTES: usize = 256 * 1024;
    let mut blocks = xml::PersonBlocks::open(plans_path)?;
    loop {
        let mut batches: Vec<Vec<u8>> = Vec::with_capacity(threads * 2);
        while batches.len() < threads * 2 {
            match blocks.next_batch(BATCH_BYTES)? {
                Some(batch) => batches.push(batch),
                None => break,
            }
        }
        if batches.is_empty() {
            break;
        }
        let parsed: Vec<Result<Vec<Parsed>>> = batches
            .par_iter()
            .map(|batch| {
                let mut people = Vec::new();
                xml::for_each_element_in(&batch[..], plans_path, "person", |person_xml| {
                    people.push(person_from_element(person_xml, opts, attributes, with_vehicles)?);
                    Ok(())
                })?;
                Ok(people)
            })
            .collect();
        for people in parsed {
            people?.into_iter().try_for_each(&mut deliver)?;
        }
    }
    if blocks.persons == 0 {
        // nothing recognised as a person: let the full reader decide what the file is
        return xml::for_each_element(plans_path, "person", |person_xml| {
            deliver(person_from_element(person_xml, opts, attributes, with_vehicles)?)
        });
    }
    blocks.finish()
}

/// A person and, if vehicles are in use, the vehicles attribute naming theirs.
type Parsed = (Person, Option<Value>);

/// Build a person from their xml element. Nothing shared is changed, so
/// this can run on any thread.
fn person_from_element(
    person_xml: &Element,
    opts: &ReadMatsimOptions,
    attributes: &IndexMap<String, Attributes>,
    with_vehicles: bool,
) -> Result<Parsed> {
    let (person_id, mut agent_attributes) = if opts.version == 11 {
        let id = person_xml.attr("id").unwrap_or_default().to_string();
        let attrs = attributes.get(&id).cloned().unwrap_or_default();
        (id, attrs)
    } else {
        get_attributes_from_person(person_xml)?
    };
    let mut person = Person::new(person_id);
    let vehicles = if with_vehicles { agent_attributes.shift_remove("vehicles") } else { None };
    person.attributes = agent_attributes;
    person.pid.shrink_to_fit();
    person.person_freq = Some(opts.weight);
    for plan_xml in person_xml.children_named("plan") {
        if opts.skip_plans {
            break;
        }
        let selected = plan_xml.attr("selected");
        if selected == Some("yes") {
            person.plan = parse_matsim_plan(plan_xml, opts)?;
        } else if opts.keep_non_selected && selected == Some("no") {
            person.plans_non_selected.push(parse_matsim_plan(plan_xml, opts)?);
        }
    }
    person.plans_non_selected.shrink_to_fit();
    Ok((person, vehicles))
}

/// The point location of an activity element, if it has `x` and `y`.
fn activity_point(stage: &Element) -> Result<Option<Point>> {
    let (Some(x), Some(y)) = (stage.attr("x"), stage.attr("y")) else { return Ok(None) };
    if x.is_empty() || y.is_empty() {
        return Ok(None);
    }
    let coordinate = |v: &str| -> Result<f64> {
        match v.trim().parse::<f64>() {
            Ok(f) if f.is_finite() => Ok(f),
            Ok(_) => Err(PamError::InvalidValue(format!("activity coordinate is not a finite number: '{v}'"))),
            Err(_) => Err(PamError::InvalidValue(format!("could not convert string to float: '{v}'"))),
        }
    };
    Ok(Some(Point::new(coordinate(x)?, coordinate(y)?)))
}

/// An activity from its element. It starts when the leg before it arrived
/// (`arrival`). Without an end time it runs to the end of the day, except
/// that a public transport interaction takes no time.
fn parse_activity(stage: &Element, seq: i32, arrival: Time) -> Result<Activity> {
    let act_type = stage.attr("type");
    let loc = activity_point(stage)?;
    let end_time = if act_type == Some("pt interaction") {
        match stage.attr("end_time") {
            Some(t) => Time::parse_matsim(t)?,
            None => arrival,
        }
    } else {
        Time::parse_matsim(stage.attr("end_time").unwrap_or("24:00:00"))?
    };
    Ok(Activity {
        seq: Some(seq),
        act: act_type.map(Sym::new),
        location: Location { loc, link: stage.attr("link").map(Sym::new), area: None },
        start_time: arrival,
        end_time,
        freq: None,
        selected: 0,
    })
}

/// A leg from its element. It leaves at `departure` and arrives after its
/// travel time. The route (links, distance) is kept only if asked for.
fn parse_leg(stage: &Element, seq: i32, departure: Time, opts: &ReadMatsimOptions) -> Result<Leg> {
    let route_elem = stage.child("route");
    let route = Route {
        xml: route_elem.map(|r| {
            Box::new(RouteXml::new(r.attributes.iter().map(|(k, v)| (k.as_str(), v.as_str())), r.text.as_deref()))
        }),
        v11: opts.version == 11,
    };
    let attributes =
        if opts.version == 12 && opts.leg_attributes { get_attributes_from_legs(stage) } else { StrMap::new() };
    let arrival = match stage.attr("trav_time") {
        Some(t) => departure + Delta::parse_matsim(t)?,
        None => departure,
    };
    let mut leg = Leg {
        seq: Some(seq),
        mode: stage.attr("mode").map(Sym::new),
        start_time: departure,
        end_time: arrival,
        attributes,
        ..Default::default()
    };
    leg.route.v11 = opts.version == 11;
    if opts.leg_route {
        leg.start_location.link = route.get("start_link").map(Sym::new);
        leg.end_location.link = route.get("end_link").map(Sym::new);
        leg.recorded_distance = route.distance();
        leg.route = route;
    }
    Ok(leg)
}

/// Parse a MATSim plan element.
///
/// MATSim gives each activity an end time and each leg a travel time; start
/// times are worked out by walking through the plan from the start of the day.
pub fn parse_matsim_plan(plan_xml: &Element, opts: &ReadMatsimOptions) -> Result<Plan> {
    let mut act_seq = 0;
    let mut leg_seq = 0;
    let mut arrival_dt = START_OF_DAY;
    let mut departure_dt: Option<Time> = None;
    let mut plan = Plan::new();

    for stage in &plan_xml.children {
        if stage.name == "act" || stage.name == "activity" {
            act_seq += 1;
            let activity = parse_activity(stage, act_seq, arrival_dt)?;
            departure_dt = Some(activity.end_time);
            plan.add(activity)?;
        }
        if stage.name == "leg" {
            leg_seq += 1;
            let leg = parse_leg(stage, leg_seq, departure_dt.unwrap_or(START_OF_DAY), opts)?;
            arrival_dt = leg.end_time;
            plan.add(leg)?;
        }
    }

    if opts.simplify_pt_trips {
        plan.simplify_pt_trips();
    }
    plan.set_leg_purposes();
    plan.score = match plan_xml.attr("score") {
        Some(s) if !s.is_empty() => Some(
            s.trim()
                .parse::<f64>()
                .map_err(|_| PamError::InvalidValue(format!("could not convert string to float: '{s}'")))?,
        ),
        _ => None,
    };
    if opts.crop {
        plan.crop();
    }
    if opts.autocomplete {
        plan.autocomplete_matsim();
    }
    plan.day.shrink_to_fit();
    Ok(plan)
}

/// Person id and typed attributes from a v12 person element.
pub fn get_attributes_from_person(elem: &Element) -> Result<(String, Attributes)> {
    let ident = elem.attr("id").unwrap_or_default().to_string();
    let mut attributes = Attributes::new();
    if let Some(attrs) = elem.child("attributes") {
        for attr in attrs.children_named("attribute") {
            let name = attr.attr("name").unwrap_or_default().to_string();
            let text = attr.text.as_deref();
            let bad = |t: &str, what: &str| PamError::InvalidValue(format!("invalid {what} attribute '{name}': '{t}'"));
            let value = match (attr.attr("class"), text) {
                (Some("java.lang.Boolean"), Some(t)) => Value::Bool(t.to_lowercase() == "true"),
                (Some("java.lang.Integer"), Some(t)) => Value::Int(t.trim().parse().map_err(|_| bad(t, "integer"))?),
                (Some("java.lang.Double"), Some(t)) => Value::Float(t.trim().parse().map_err(|_| bad(t, "double"))?),
                (Some("org.matsim.vehicles.PersonVehicles"), Some(t)) => Value::Map(Box::new(parse_veh_attribute(t)?)),
                (_, Some(t)) => Value::Str(t.to_string()),
                (_, None) => Value::Null,
            };
            attributes.insert(name, value);
        }
    }
    Ok((ident, attributes))
}

/// Parse a MATSim `PersonVehicles` attribute (a JSON mapping of mode to vehicle id).
pub fn parse_veh_attribute(text: &str) -> Result<IndexMap<String, String>> {
    let v: serde_json::Value = serde_json::from_str(text)?;
    let mut out = IndexMap::new();
    if let serde_json::Value::Object(m) = v {
        for (k, v) in m {
            out.insert(
                k,
                match v {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                },
            );
        }
    }
    Ok(out)
}

/// The attributes of a leg element, as text.
pub fn get_attributes_from_legs(elem: &Element) -> StrMap {
    match elem.child("attributes") {
        Some(attrs) => attrs
            .children_named("attribute")
            .map(|attr| (attr.attr("name").unwrap_or_default(), attr.text.as_deref().unwrap_or("None")))
            .collect(),
        None => StrMap::new(),
    }
}

/// Attributes of all persons in a v12 plans file.
pub fn load_attributes_map_from_v12(plans_path: &str) -> Result<IndexMap<String, Attributes>> {
    let mut out = IndexMap::new();
    xml::for_each_element(plans_path, "person", |e| {
        let (id, attrs) = get_attributes_from_person(e)?;
        out.insert(id, attrs);
        Ok(())
    })?;
    Ok(out)
}

/// Attributes (as strings) from a MATSim v11 `objectattributes` file.
pub fn load_attributes_map(attributes_path: &str) -> Result<IndexMap<String, Attributes>> {
    let mut out = IndexMap::new();
    xml::for_each_element(attributes_path, "object", |person| {
        let mut att_map = Attributes::new();
        for attribute in &person.children {
            att_map.insert(
                attribute.attr("name").unwrap_or_default(),
                attribute.text.clone().map(Value::Str).unwrap_or(Value::Null),
            );
        }
        out.insert(person.attr("id").unwrap_or_default().to_string(), att_map);
        Ok(())
    })?;
    Ok(out)
}

/// Person id and selected plan element for every person in a plans file.
pub fn selected_plans(plans_path: &str) -> Result<Vec<(String, Element)>> {
    let mut out = Vec::new();
    xml::for_each_element(plans_path, "person", |person| {
        for plan in person.children_named("plan") {
            if plan.attr("selected") == Some("yes") {
                out.push((person.attr("id").unwrap_or_default().to_string(), plan.clone()));
            }
        }
        Ok(())
    })?;
    Ok(out)
}
