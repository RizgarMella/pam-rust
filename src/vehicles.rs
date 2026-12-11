//! Vehicles, vehicle types and the population vehicle manager.
use crate::error::{PamError, Result};
use crate::text::float_str;
use crate::value::Num;
use crate::xml::{self, Element, XmlWriter};
use indexmap::IndexMap;
use std::collections::BTreeSet;

/// Vehicle capacity (persons).
#[derive(Debug, Clone, PartialEq)]
pub struct CapacityType {
    /// Number of seats.
    pub seats: i64,
    /// Number of standing places.
    pub standing_room_in_persons: i64,
}

impl Default for CapacityType {
    fn default() -> Self {
        CapacityType { seats: 4, standing_room_in_persons: 0 }
    }
}

/// A MATSim vehicle type.
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleType {
    /// Name of the vehicle type.
    pub id: String,
    /// metres
    pub length: f64,
    /// metres
    pub width: f64,
    /// The network mode the vehicle travels as, such as `car`.
    pub network_mode: String,
    /// Seats and standing room.
    pub capacity: CapacityType,
    /// Free text description.
    pub description: String,
    /// Road space taken, in units of a passenger car.
    pub passenger_car_equivalents: f64,
    /// How efficiently the vehicle uses road capacity, relative to a car.
    pub flow_efficiency_factor: f64,
}

impl VehicleType {
    /// A vehicle type with MATSim's default dimensions.
    pub fn new(id: &str) -> VehicleType {
        VehicleType {
            id: id.to_string(),
            length: 7.5,
            width: 1.0,
            network_mode: "car".into(),
            capacity: CapacityType::default(),
            description: "personal_vehicle".into(),
            passenger_car_equivalents: 1.0,
            flow_efficiency_factor: 1.0,
        }
    }

    fn from_xml_elem(elem: &Element) -> Result<VehicleType> {
        let child = |name: &str| {
            elem.child(name).ok_or_else(|| PamError::NotFound(format!("vehicleType missing element '{name}'")))
        };
        let attr_f = |name: &str, attr: &str| -> Result<f64> {
            child(name)?
                .attr(attr)
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| PamError::InvalidValue(format!("vehicleType invalid '{name}/@{attr}'")))
        };
        let cap = child("capacity")?;
        let mut capacity = CapacityType::default();
        for (k, v) in &cap.attributes {
            let v: i64 = v.parse().map_err(|_| PamError::InvalidValue(format!("invalid capacity {k}: {v}")))?;
            match k.as_str() {
                "seats" => capacity.seats = v,
                "standingRoomInPersons" => capacity.standing_room_in_persons = v,
                other => return Err(PamError::WrongKind(format!("unexpected capacity attribute '{other}'"))),
            }
        }
        Ok(VehicleType {
            id: elem.attr("id").unwrap_or_default().to_string(),
            length: attr_f("length", "meter")?,
            width: attr_f("width", "meter")?,
            passenger_car_equivalents: attr_f("passengerCarEquivalents", "pce")?,
            network_mode: child("networkMode")?.attr("networkMode").unwrap_or_default().to_string(),
            flow_efficiency_factor: attr_f("flowEfficiencyFactor", "factor")?,
            capacity,
            description: child("description")?.text.clone().unwrap_or_default(),
        })
    }

    fn to_xml(&self, w: &mut XmlWriter) -> Result<()> {
        w.start("vehicleType", &[("id", &self.id)])?;
        w.text_element("description", &[], &self.description)?;
        w.empty(
            "capacity",
            &[
                ("seats", &self.capacity.seats.to_string()),
                ("standingRoomInPersons", &self.capacity.standing_room_in_persons.to_string()),
            ],
        )?;
        w.empty("length", &[("meter", &float_str(self.length))])?;
        w.empty("width", &[("meter", &float_str(self.width))])?;
        w.empty("passengerCarEquivalents", &[("pce", &float_str(self.passenger_car_equivalents))])?;
        w.empty("networkMode", &[("networkMode", &self.network_mode)])?;
        w.empty("flowEfficiencyFactor", &[("factor", &float_str(self.flow_efficiency_factor))])?;
        w.end("vehicleType")
    }
}

/// Battery details of an electric vehicle.
#[derive(Debug, Clone, PartialEq)]
pub struct EvSpec {
    /// kWh
    pub battery_capacity: Num,
    /// kWh
    pub initial_soc: Num,
    /// Supported charger types as a comma separated list, e.g. `default,other`.
    pub charger_types: String,
}

impl Default for EvSpec {
    fn default() -> Self {
        EvSpec { battery_capacity: Num::Int(60), initial_soc: Num::Int(60), charger_types: "default".into() }
    }
}

/// A vehicle, optionally electric.
#[derive(Debug, Clone, PartialEq)]
pub struct Vehicle {
    /// Vehicle id.
    pub vid: String,
    /// Name of the vehicle's type.
    pub type_id: String,
    /// Battery details, for an electric vehicle.
    pub ev: Option<EvSpec>,
}

impl Vehicle {
    /// A vehicle of the given type.
    pub fn new(vid: &str, type_id: &str) -> Vehicle {
        Vehicle { vid: vid.to_string(), type_id: type_id.to_string(), ev: None }
    }
    /// An electric vehicle of the given type.
    pub fn electric(vid: &str, type_id: &str, spec: EvSpec) -> Vehicle {
        Vehicle { vid: vid.to_string(), type_id: type_id.to_string(), ev: Some(spec) }
    }
    /// True for an electric vehicle.
    pub fn is_electric(&self) -> bool {
        self.ev.is_some()
    }
}

/// Holds the vehicle types and vehicles of a population.
#[derive(Debug, Clone, Default)]
pub struct VehicleManager {
    /// Vehicle types by name.
    pub veh_types: IndexMap<String, VehicleType>,
    /// Vehicles by id.
    pub vehicles: IndexMap<String, Vehicle>,
}

impl VehicleManager {
    /// An empty manager.
    pub fn new() -> Self {
        Self::default()
    }
    /// Add a vehicle type, replacing any of the same name.
    pub fn add_type(&mut self, vehicle_type: VehicleType) {
        self.veh_types.insert(vehicle_type.id.clone(), vehicle_type);
    }
    /// Remove a vehicle type. Fails if there is no type of that name.
    pub fn remove_type(&mut self, tid: &str) -> Result<()> {
        if self.veh_types.shift_remove(tid).is_none() {
            return Err(PamError::VehicleType(format!("Failed to remove vehicle type {tid}, id not found.")));
        }
        Ok(())
    }
    /// Add a vehicle. Fails if its type is unknown.
    pub fn add_veh(&mut self, v: Vehicle) -> Result<()> {
        if !self.veh_types.contains_key(&v.type_id) {
            return Err(PamError::VehicleType(format!(
                "Failed to add vehicle: {}, the vehicle type '{}' is an unknown veh type.",
                v.vid, v.type_id
            )));
        }
        self.vehicles.insert(v.vid.clone(), v);
        Ok(())
    }
    /// A vehicle by id.
    pub fn get(&self, vid: &str) -> Option<&Vehicle> {
        self.vehicles.get(vid)
    }
    /// Take a vehicle out of the manager, to give it to a person.
    pub fn pop(&mut self, vid: &str) -> Result<Vehicle> {
        self.vehicles.shift_remove(vid).ok_or_else(|| PamError::NotFound(vid.to_string()))
    }
    /// Number of vehicles held.
    pub fn len(&self) -> usize {
        self.vehicles.len()
    }
    /// True if no vehicles are held.
    pub fn is_empty(&self) -> bool {
        self.vehicles.is_empty()
    }
    /// The electric vehicles held.
    pub fn evs(&self) -> impl Iterator<Item = &Vehicle> {
        self.vehicles.values().filter(|v| v.is_electric())
    }
    /// All charger types used by the electric vehicles.
    pub fn charger_types(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for v in self.evs() {
            if let Some(ev) = &v.ev {
                out.extend(ev.charger_types.split(',').map(|s| s.to_string()));
            }
        }
        out
    }
    /// Check that all vehicles have a known type.
    pub fn is_consistent(&self) -> Result<bool> {
        for (k, v) in &self.vehicles {
            if !self.veh_types.contains_key(&v.type_id) {
                return Err(PamError::VehicleId(format!(
                    "Failed to find veh type of id '{}', specified for veh id '{k}'.",
                    v.type_id
                )));
            }
        }
        Ok(true)
    }
    /// Vehicle types not used by any vehicle.
    pub fn redundant_types(&self) -> IndexMap<String, VehicleType> {
        let used: BTreeSet<&String> = self.vehicles.values().map(|v| &v.type_id).collect();
        self.veh_types.iter().filter(|(k, _)| !used.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
    }
    /// Remove all vehicle types.
    pub fn clear_types(&mut self) {
        self.veh_types.clear();
    }
    /// Remove all vehicles.
    pub fn clear_vehs(&mut self) {
        self.vehicles.clear();
    }

    /// Load vehicle types and vehicles (and optionally EVs) from MATSim xml.
    pub fn from_xml(&mut self, vehs_path: &str, evs_path: Option<&str>) -> Result<()> {
        self.types_from_xml(vehs_path)?;
        self.vehs_from_xml(vehs_path)?;
        if let Some(p) = evs_path {
            self.evs_from_xml(p)?;
        }
        self.is_consistent()?;
        Ok(())
    }

    /// Read vehicle types from a MATSim vehicles file.
    pub fn types_from_xml(&mut self, path: &str) -> Result<()> {
        let mut types = IndexMap::new();
        xml::for_each_element(path, "vehicleType", |e| {
            types.insert(e.attr("id").unwrap_or_default().to_string(), VehicleType::from_xml_elem(e)?);
            Ok(())
        })?;
        let dups: Vec<&String> = types.keys().filter(|k| self.veh_types.contains_key(*k)).collect();
        if !dups.is_empty() {
            return Err(PamError::VehicleId(format!(
                "Failed to read types from xml due to duplicate keys with existing types: {dups:?}"
            )));
        }
        self.veh_types.extend(types);
        Ok(())
    }

    /// Read vehicles from a MATSim vehicles file. Their types must already be known.
    pub fn vehs_from_xml(&mut self, path: &str) -> Result<()> {
        let mut vehs = IndexMap::new();
        xml::for_each_element(path, "vehicle", |e| {
            let id = e.attr("id").unwrap_or_default().to_string();
            vehs.insert(id.clone(), Vehicle::new(&id, e.attr("type").unwrap_or_default()));
            Ok(())
        })?;
        let dups: Vec<&String> = vehs.keys().filter(|k| self.vehicles.contains_key(*k)).collect();
        if !dups.is_empty() {
            return Err(PamError::VehicleId(format!(
                "Failed to read vehs from xml due to duplicate keys with existing: {dups:?}"
            )));
        }
        self.vehicles.extend(vehs);
        Ok(())
    }

    /// Read battery details from a MATSim electric vehicles file and attach them to the vehicles
    /// named.
    pub fn evs_from_xml(&mut self, path: &str) -> Result<()> {
        let mut evs = IndexMap::new();
        xml::for_each_element(path, "vehicle", |e| {
            let id = e.attr("id").unwrap_or_default().to_string();
            let f = |k: &str| -> Result<f64> {
                e.attr(k)
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| PamError::InvalidValue(format!("invalid ev attribute {k}")))
            };
            let spec = EvSpec {
                battery_capacity: Num::Float(f("battery_capacity")?),
                initial_soc: Num::Float(f("initial_soc")?),
                charger_types: e.attr("charger_types").unwrap_or("default").to_string(),
            };
            evs.insert(id.clone(), Vehicle::electric(&id, e.attr("vehicle_type").unwrap_or_default(), spec));
            Ok(())
        })?;
        for (k, v) in evs {
            self.vehicles.insert(k, v);
        }
        Ok(())
    }

    /// Write a MATSim vehicles file and, if a path is given, an electric vehicles file.
    pub fn to_xml(&self, vehs_path: &str, evs_path: Option<&str>) -> Result<()> {
        self.to_veh_xml(vehs_path)?;
        if let Some(p) = evs_path {
            self.to_ev_xml(p)?;
        }
        Ok(())
    }

    /// Write vehicle types and vehicles to MATSim `vehicleDefinitions_v2.0` xml.
    pub fn to_veh_xml(&self, path: &str) -> Result<()> {
        let mut w = XmlWriter::create(path)?;
        w.declaration()?;
        w.start(
            "vehicleDefinitions",
            &[
                ("xmlns", "http://www.matsim.org/files/dtd"),
                ("xmlns:xsi", "http://www.w3.org/2001/XMLSchema-instance"),
                (
                    "xsi:schemaLocation",
                    "http://www.matsim.org/files/dtd http://www.matsim.org/files/dtd/vehicleDefinitions_v2.0.xsd",
                ),
            ],
        )?;
        for t in self.veh_types.values() {
            t.to_xml(&mut w)?;
        }
        for v in self.vehicles.values() {
            w.empty("vehicle", &[("id", &v.vid), ("type", &v.type_id)])?;
        }
        w.end("vehicleDefinitions")?;
        w.finish()
    }

    /// Write electric vehicles to MATSim `electric_vehicles_v1` xml.
    pub fn to_ev_xml(&self, path: &str) -> Result<()> {
        let mut w = XmlWriter::create(path)?;
        w.declaration()?;
        w.raw("<!DOCTYPE vehicles SYSTEM \"http://matsim.org/files/dtd/electric_vehicles_v1.dtd\">\n")?;
        w.start("vehicles", &[])?;
        for v in self.evs() {
            let ev = v.ev.as_ref().unwrap();
            w.empty(
                "vehicle",
                &[
                    ("id", &v.vid),
                    ("battery_capacity", &ev.battery_capacity.to_text()),
                    ("initial_soc", &ev.initial_soc.to_text()),
                    ("charger_types", &ev.charger_types),
                    ("vehicle_type", &v.type_id),
                ],
            )?;
        }
        w.end("vehicles")?;
        w.finish()
    }
}
