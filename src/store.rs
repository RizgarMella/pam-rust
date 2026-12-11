//! Saving and loading populations in a lossless native format.
//!
//! A save keeps everything a
//! population holds (household attributes, zones, weights, unselected plans,
//! routes, vehicles) survives a save and load, which MATSim xml and csv do
//! not guarantee. The format is JSON lines (one household per line, after a
//! header line), gzipped if the path ends `.gz`, and is read and written as
//! a stream.
use crate::activity::{Activity, Leg, Plan, PlanComponent, Route, RouteXml};
use crate::core::{Household, Person, Population};
use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::sym::{StrMap, Sym};
use crate::time::Time;
use crate::value::{Attributes, Num, Value};
use crate::vehicles::{CapacityType, EvSpec, Vehicle, VehicleType};
use crate::xml::{is_gzip_path, open_maybe_gzip};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Map, Value as J, json};
use std::io::{BufRead, BufWriter, Write};

const FORMAT: u64 = 1;

fn bad(what: &str) -> PamError {
    PamError::InvalidValue(format!("Invalid saved population: {what}"))
}

fn f64_j(x: f64) -> J {
    if x.is_finite() {
        json!(x)
    } else {
        json!({ "float": if x.is_nan() { "nan" } else if x > 0.0 { "inf" } else { "-inf" } })
    }
}
fn j_f64(j: &J) -> Option<f64> {
    match j {
        J::Number(n) => n.as_f64(),
        J::Object(o) => match o.get("float").and_then(|v| v.as_str()) {
            Some("nan") => Some(f64::NAN),
            Some("inf") => Some(f64::INFINITY),
            Some("-inf") => Some(f64::NEG_INFINITY),
            _ => None,
        },
        _ => None,
    }
}
fn num_j(n: Option<Num>) -> J {
    match n {
        None => J::Null,
        Some(Num::Int(i)) => json!(i),
        Some(Num::Float(f)) => f64_j(f),
    }
}
fn j_num(j: Option<&J>) -> Option<Num> {
    match j? {
        J::Number(n) if n.is_i64() => n.as_i64().map(Num::Int),
        other => j_f64(other).map(Num::Float),
    }
}
fn value_j(v: &Value) -> J {
    match v {
        Value::Null => J::Null,
        Value::Bool(b) => json!(b),
        Value::Int(i) => json!(i),
        Value::Float(f) => f64_j(*f),
        Value::Str(s) => json!(s),
        Value::Map(m) => json!({ "map": m.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>() }),
    }
}
fn j_value(j: &J) -> Value {
    match j {
        J::Null => Value::Null,
        J::Bool(b) => Value::Bool(*b),
        J::Number(n) if n.is_i64() => Value::Int(n.as_i64().unwrap_or(0)),
        J::Number(n) => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        J::String(s) => Value::Str(s.clone()),
        J::Object(o) => match o.get("map").and_then(|m| m.as_array()) {
            Some(items) => Value::Map(Box::new(
                items
                    .iter()
                    .filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string())))
                    .collect(),
            )),
            None => j_f64(j).map(Value::Float).unwrap_or(Value::Null),
        },
        J::Array(_) => Value::Null,
    }
}
fn attrs_j(a: &Attributes) -> J {
    J::Array(a.iter().map(|(k, v)| json!([k, value_j(v)])).collect())
}
fn j_attrs(j: Option<&J>) -> Attributes {
    let mut out = Attributes::new();
    for pair in j.and_then(|j| j.as_array()).into_iter().flatten() {
        if let (Some(k), Some(v)) = (pair.get(0).and_then(|k| k.as_str()), pair.get(1)) {
            out.insert(k, j_value(v));
        }
    }
    out
}
fn strmap_j(m: &StrMap) -> J {
    J::Array(m.iter().map(|(k, v)| json!([k, v])).collect())
}
fn j_strmap(j: Option<&J>) -> StrMap {
    j.and_then(|j| j.as_array())
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p.get(0)?.as_str()?, p.get(1)?.as_str()?)))
        .collect()
}
fn loc_j(l: &Location) -> J {
    let mut m = Map::new();
    if let Some(p) = l.loc {
        m.insert("x".into(), f64_j(p.x));
        m.insert("y".into(), f64_j(p.y));
    }
    if let Some(link) = l.link {
        m.insert("link".into(), json!(link.as_str()));
    }
    if let Some(area) = l.area {
        m.insert("area".into(), json!(area.as_str()));
    }
    J::Object(m)
}
fn j_loc(j: Option<&J>) -> Location {
    let Some(j) = j else { return Location::default() };
    let loc = match (j.get("x").and_then(j_f64), j.get("y").and_then(j_f64)) {
        (Some(x), Some(y)) => Some(Point::new(x, y)),
        _ => None,
    };
    let sym = |k: &str| j.get(k).and_then(|v| v.as_str()).map(Sym::new);
    Location { loc, link: sym("link"), area: sym("area") }
}
fn opt_sym(j: &J, k: &str) -> Option<Sym> {
    j.get(k).and_then(|v| v.as_str()).map(Sym::new)
}
fn time(j: &J, k: &str) -> Result<Time> {
    j.get(k).and_then(|v| v.as_i64()).map(Time).ok_or_else(|| bad("missing time"))
}

fn component_j(c: &PlanComponent) -> J {
    let mut m = Map::new();
    match c {
        PlanComponent::Activity(a) => {
            m.insert("k".into(), json!("a"));
            m.insert("seq".into(), json!(a.seq));
            m.insert("act".into(), json!(a.act.map(|s| s.as_str())));
            m.insert("at".into(), loc_j(&a.location));
            m.insert("s".into(), json!(a.start_time.0));
            m.insert("e".into(), json!(a.end_time.0));
            if a.freq.is_some() {
                m.insert("freq".into(), num_j(a.freq));
            }
        }
        PlanComponent::Leg(l) => {
            m.insert("k".into(), json!("l"));
            m.insert("seq".into(), json!(l.seq));
            m.insert("mode".into(), json!(l.mode.map(|s| s.as_str())));
            m.insert("purp".into(), json!(l.purp.map(|s| s.as_str())));
            m.insert("from".into(), loc_j(&l.start_location));
            m.insert("to".into(), loc_j(&l.end_location));
            m.insert("s".into(), json!(l.start_time.0));
            m.insert("e".into(), json!(l.end_time.0));
            if l.freq.is_some() {
                m.insert("freq".into(), num_j(l.freq));
            }
            if let Some(d) = l.recorded_distance {
                m.insert("dist".into(), f64_j(d));
            }
            if !l.attributes.is_empty() {
                m.insert("attrs".into(), strmap_j(&l.attributes));
            }
            if l.route.v11 {
                m.insert("v11".into(), json!(true));
            }
            if let Some(r) = &l.route.xml {
                m.insert("route".into(), json!({ "attrs": strmap_j(&r.attributes), "text": r.text() }));
            }
        }
    }
    J::Object(m)
}
fn j_component(j: &J) -> Result<PlanComponent> {
    let seq = j.get("seq").and_then(|v| v.as_i64()).map(|v| v as i32);
    match j.get("k").and_then(|k| k.as_str()) {
        Some("a") => Ok(PlanComponent::Activity(Activity {
            seq,
            act: opt_sym(j, "act"),
            location: j_loc(j.get("at")),
            start_time: time(j, "s")?,
            end_time: time(j, "e")?,
            freq: j_num(j.get("freq")),
            selected: 0,
        })),
        Some("l") => {
            let xml = j.get("route").map(|r| {
                let attrs = j_strmap(r.get("attrs"));
                let pairs: Vec<(String, String)> = attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
                Box::new(RouteXml::new(
                    pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                    r.get("text").and_then(|t| t.as_str()),
                ))
            });
            Ok(PlanComponent::Leg(Leg {
                seq,
                mode: opt_sym(j, "mode"),
                purp: opt_sym(j, "purp"),
                start_location: j_loc(j.get("from")),
                end_location: j_loc(j.get("to")),
                start_time: time(j, "s")?,
                end_time: time(j, "e")?,
                freq: j_num(j.get("freq")),
                recorded_distance: j.get("dist").and_then(j_f64),
                attributes: j_strmap(j.get("attrs")),
                route: Route { xml, v11: j.get("v11").and_then(|v| v.as_bool()).unwrap_or(false) },
            }))
        }
        _ => Err(bad("unknown plan component")),
    }
}
fn plan_j(p: &Plan) -> J {
    json!({
        "day": p.day.iter().map(component_j).collect::<Vec<_>>(),
        "home": loc_j(&p.home_location),
        "freq": num_j(p.plan_freq),
        "score": p.score.map(f64_j),
    })
}
fn j_plan(j: &J) -> Result<Plan> {
    let mut plan = Plan::new();
    for c in j.get("day").and_then(|d| d.as_array()).ok_or_else(|| bad("missing plan"))? {
        plan.day.push(j_component(c)?);
    }
    plan.day.shrink_to_fit();
    plan.home_location = j_loc(j.get("home"));
    plan.plan_freq = j_num(j.get("freq"));
    plan.score = j.get("score").and_then(j_f64);
    Ok(plan)
}
fn vehicle_j(v: &Vehicle) -> J {
    json!({
        "vid": v.vid,
        "type": v.type_id,
        "ev": v.ev.as_ref().map(|e| json!({
            "battery_capacity": num_j(Some(e.battery_capacity)),
            "initial_soc": num_j(Some(e.initial_soc)),
            "charger_types": e.charger_types,
        })),
    })
}
fn j_vehicle(j: &J) -> Result<Vehicle> {
    let s = |k: &str| j.get(k).and_then(|v| v.as_str()).map(|v| v.to_string()).ok_or_else(|| bad("vehicle"));
    let ev = match j.get("ev").filter(|e| !e.is_null()) {
        None => None,
        Some(e) => Some(EvSpec {
            battery_capacity: j_num(e.get("battery_capacity")).ok_or_else(|| bad("ev"))?,
            initial_soc: j_num(e.get("initial_soc")).ok_or_else(|| bad("ev"))?,
            charger_types: e.get("charger_types").and_then(|v| v.as_str()).unwrap_or("default").to_string(),
        }),
    };
    Ok(Vehicle { vid: s("vid")?, type_id: s("type")?, ev })
}

/// A person as a JSON value.
pub fn person_to_json(p: &Person) -> J {
    json!({
        "pid": p.pid,
        "pid_attribute": p.pid_attribute.as_ref().map(value_j),
        "freq": num_j(p.person_freq),
        "attributes": attrs_j(&p.attributes),
        "vehicles": p.vehicles.iter().map(|(m, v)| json!([m, vehicle_j(v)])).collect::<Vec<_>>(),
        "home": loc_j(&p.home_location),
        "plan": plan_j(&p.plan),
        "plans_non_selected": p.plans_non_selected.iter().map(plan_j).collect::<Vec<_>>(),
    })
}

/// A person from their saved JSON form.
pub fn person_from_json(j: &J) -> Result<Person> {
    let mut p = Person::new(j.get("pid").and_then(|v| v.as_str()).ok_or_else(|| bad("missing pid"))?);
    p.pid_attribute = j.get("pid_attribute").filter(|v| !v.is_null()).map(j_value);
    p.person_freq = j_num(j.get("freq"));
    p.attributes = j_attrs(j.get("attributes"));
    for pair in j.get("vehicles").and_then(|v| v.as_array()).into_iter().flatten() {
        if let (Some(mode), Some(v)) = (pair.get(0).and_then(|m| m.as_str()), pair.get(1)) {
            p.vehicles.insert(mode.to_string(), j_vehicle(v)?);
        }
    }
    p.home_location = j_loc(j.get("home"));
    p.plan = j_plan(j.get("plan").ok_or_else(|| bad("missing plan"))?)?;
    for plan in j.get("plans_non_selected").and_then(|v| v.as_array()).into_iter().flatten() {
        p.plans_non_selected.push(j_plan(plan)?);
    }
    Ok(p)
}

/// A household as a JSON value.
pub fn household_to_json(hh: &Household) -> J {
    json!({
        "hid": hh.hid,
        "hid_attribute": hh.hid_attribute.as_ref().map(value_j),
        "freq": num_j(hh.hh_freq),
        "attributes": attrs_j(&hh.attributes),
        "location": loc_j(hh.own_location()),
        "people": hh.people.values().map(person_to_json).collect::<Vec<_>>(),
    })
}

/// A household from its saved JSON form.
pub fn household_from_json(j: &J) -> Result<Household> {
    let mut hh = Household::new(j.get("hid").and_then(|v| v.as_str()).ok_or_else(|| bad("missing hid"))?);
    hh.hid_attribute = j.get("hid_attribute").filter(|v| !v.is_null()).map(j_value);
    hh.hh_freq = j_num(j.get("freq"));
    hh.attributes = j_attrs(j.get("attributes"));
    hh.set_own_location(j_loc(j.get("location")));
    for p in j.get("people").and_then(|v| v.as_array()).into_iter().flatten() {
        hh.add(person_from_json(p)?);
    }
    Ok(hh)
}

fn veh_type_j(t: &VehicleType) -> J {
    json!({
        "id": t.id, "length": t.length, "width": t.width, "networkMode": t.network_mode,
        "seats": t.capacity.seats, "standingRoomInPersons": t.capacity.standing_room_in_persons,
        "description": t.description, "passengerCarEquivalents": t.passenger_car_equivalents,
        "flowEfficiencyFactor": t.flow_efficiency_factor,
    })
}
fn j_veh_type(j: &J) -> Result<VehicleType> {
    let f = |k: &str| j.get(k).and_then(|v| v.as_f64()).ok_or_else(|| bad("vehicle type"));
    let s = |k: &str| j.get(k).and_then(|v| v.as_str()).map(|v| v.to_string()).ok_or_else(|| bad("vehicle type"));
    let i = |k: &str| j.get(k).and_then(|v| v.as_i64()).ok_or_else(|| bad("vehicle type"));
    Ok(VehicleType {
        id: s("id")?,
        length: f("length")?,
        width: f("width")?,
        network_mode: s("networkMode")?,
        capacity: CapacityType { seats: i("seats")?, standing_room_in_persons: i("standingRoomInPersons")? },
        description: s("description")?,
        passenger_car_equivalents: f("passengerCarEquivalents")?,
        flow_efficiency_factor: f("flowEfficiencyFactor")?,
    })
}

/// Streaming writer of saved populations.
pub struct PopulationWriter {
    out: Box<dyn Write>,
}

impl PopulationWriter {
    /// Open a file for saving a population one household at a time, and write its header line.
    pub fn create(
        path: &str,
        name: Option<&str>,
        vehicle_types: &[&VehicleType],
        vehicles: &[&Vehicle],
    ) -> Result<Self> {
        if let Some(dir) = std::path::Path::new(path).parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let f = std::fs::File::create(path).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
        let mut out: Box<dyn Write> = if is_gzip_path(path) {
            Box::new(BufWriter::new(GzEncoder::new(f, Compression::new(6))))
        } else {
            Box::new(BufWriter::new(f))
        };
        let header = json!({
            "pam_population": FORMAT,
            "name": name,
            "vehicle_types": vehicle_types.iter().map(|t| veh_type_j(t)).collect::<Vec<_>>(),
            "vehicles": vehicles.iter().map(|v| vehicle_j(v)).collect::<Vec<_>>(),
        });
        writeln!(out, "{header}")?;
        Ok(PopulationWriter { out })
    }
    /// Save one household.
    pub fn add_household(&mut self, hh: &Household) -> Result<()> {
        writeln!(self.out, "{}", household_to_json(hh))?;
        Ok(())
    }
    /// Flush and close the file.
    pub fn finish(mut self) -> Result<()> {
        self.out.flush()?;
        Ok(())
    }
}

/// Save a population (losslessly) to `path`; gzipped if it ends `.gz`.
pub fn save_population(population: &Population, path: &str) -> Result<()> {
    let types: Vec<&VehicleType> = population.vehicles_manager.veh_types.values().collect();
    let vehicles: Vec<&Vehicle> = population.vehicles_manager.vehicles.values().collect();
    let mut w = PopulationWriter::create(path, population.name.as_deref(), &types, &vehicles)?;
    for hh in population.households.values() {
        w.add_household(hh)?;
    }
    w.finish()
}

/// Stream the households of a saved population. Returns the population
/// shell (name and vehicle types) that the households belong to.
pub fn stream_saved_households(path: &str, mut f: impl FnMut(Household) -> Result<()>) -> Result<Population> {
    let reader = open_maybe_gzip(path)?;
    let mut lines = reader.lines();
    let header: J = serde_json::from_str(&lines.next().ok_or_else(|| bad("empty file"))??)?;
    if header.get("pam_population").and_then(|v| v.as_u64()) != Some(FORMAT) {
        return Err(bad("not a saved population, or an unsupported version"));
    }
    let mut population = Population::new();
    population.name = header.get("name").and_then(|v| v.as_str()).map(|s| s.to_string());
    for t in header.get("vehicle_types").and_then(|v| v.as_array()).into_iter().flatten() {
        population.vehicles_manager.add_type(j_veh_type(t)?);
    }
    for v in header.get("vehicles").and_then(|v| v.as_array()).into_iter().flatten() {
        population.vehicles_manager.add_veh(j_vehicle(v)?)?;
    }
    for line in lines {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        f(household_from_json(&serde_json::from_str(&line)?)?)?;
    }
    Ok(population)
}

/// Load a population saved with [`save_population`].
pub fn load_population(path: &str) -> Result<Population> {
    let mut households = Vec::new();
    let mut population = stream_saved_households(path, |hh| {
        households.push(hh);
        Ok(())
    })?;
    for hh in households {
        population.add(hh);
    }
    population.shrink_to_fit();
    Ok(population)
}

/// Save a single household.
pub fn save_household(hh: &Household, path: &str) -> Result<()> {
    std::fs::write(path, household_to_json(hh).to_string())?;
    Ok(())
}
/// Load a household saved with `Household::save`.
pub fn load_household(path: &str) -> Result<Household> {
    household_from_json(&serde_json::from_str(&std::fs::read_to_string(path)?)?)
}
/// Save a single person.
pub fn save_person(person: &Person, path: &str) -> Result<()> {
    std::fs::write(path, person_to_json(person).to_string())?;
    Ok(())
}
/// Load a person saved with `Person::save`.
pub fn load_person(path: &str) -> Result<Person> {
    person_from_json(&serde_json::from_str(&std::fs::read_to_string(path)?)?)
}
