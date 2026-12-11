//! MATSim population (v6) xml writer.
use crate::activity::{Plan, PlanComponent};
use crate::core::{Household, Person, Population};
use crate::error::{PamError, Result};
use crate::text::float_str;
use crate::value::Value;
use crate::xml::{Element, XmlWriter, create_crs_attribute};

/// Options for [`write_matsim`].
#[derive(Debug, Clone)]
pub struct WriteMatsimOptions {
    /// Output path for vehicles (`vehicleDefinitions_v2.0`).
    pub vehs_path: Option<String>,
    /// Output path for electric vehicles.
    pub evs_path: Option<String>,
    /// Comment added to the xml output.
    pub comment: Option<String>,
    /// Person attribute to which the household id is written.
    pub household_key: Option<String>,
    /// Also write each person's unselected plans.
    pub keep_non_selected: bool,
    /// CRS attribute added to the xml output.
    pub coordinate_reference_system: Option<String>,
}

impl Default for WriteMatsimOptions {
    fn default() -> Self {
        WriteMatsimOptions {
            vehs_path: None,
            evs_path: None,
            comment: None,
            household_key: Some("hid".to_string()),
            keep_non_selected: false,
            coordinate_reference_system: None,
        }
    }
}

impl WriteMatsimOptions {
    /// Set a comment to include at the top of the file.
    pub fn comment(mut self, c: &str) -> Self {
        self.comment = Some(c.to_string());
        self
    }
    /// Choose whether unselected plans are written too.
    pub fn keep_non_selected(mut self, keep: bool) -> Self {
        self.keep_non_selected = keep;
        self
    }
    /// Set the person attribute that the household id is written to.
    pub fn household_key(mut self, key: Option<&str>) -> Self {
        self.household_key = key.map(|s| s.to_string());
        self
    }
}

/// Write a population to MATSim population v6 xml (`.xml` or `.xml.gz`).
/// Activities require point locations or links.
pub fn write_matsim(population: &mut Population, plans_path: &str, opts: &WriteMatsimOptions) -> Result<()> {
    if opts.vehs_path.is_none() && opts.evs_path.is_some() {
        return Err(PamError::InvalidInput("You must provide a vehs_path in addition to evs_path.".into()));
    }
    let mut writer = Writer::new(
        plans_path,
        opts.household_key.as_deref(),
        opts.comment.as_deref(),
        opts.keep_non_selected,
        opts.coordinate_reference_system.as_deref(),
    )?;
    let mut result = Ok(());
    for household in population.households.values_mut() {
        result = writer.add_hh(household);
        if result.is_err() {
            break;
        }
    }
    writer.conclude(result)?;
    if let Some(vehs_path) = &opts.vehs_path {
        population.rebuild_vehicles_manager()?;
        population.vehicles_manager.to_xml(vehs_path, opts.evs_path.as_deref())?;
    }
    Ok(())
}

fn created_stamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    // seconds since 1900-01-01 → reuse Time formatting
    let secs_1900 = d.as_secs() as i64 + 2_208_988_800;
    let t = crate::time::Time(secs_1900 * 1_000_000 + d.subsec_micros() as i64);
    format!("{} {:02}:{:02}:{:02}.{:06}", t.date_str(), t.hour(), t.minute(), t.second(), t.microsecond())
}

/// Streaming writer for MATSim population xml.
///
/// ```no_run
/// # use pam::write::Writer;
/// # fn main() -> pam::Result<()> {
/// # let population = pam::core::Population::new();
/// let mut writer = Writer::new("plans.xml", None, None, false, None)?;
/// for (_, _, person) in population.people() {
///     writer.add_person(person)?;
/// }
/// writer.close()?;
/// # Ok(()) }
/// ```
pub struct Writer {
    out: Option<XmlWriter>,
    household_key: Option<String>,
    keep_non_selected: bool,
    /// Households waiting to be turned into xml together (see [`Writer::add_owned`]).
    pending: Vec<Household>,
}

/// How many households are turned into xml at once when several threads are available.
const WRITE_BATCH: usize = 128;

impl Writer {
    /// Open a plans file for writing and write its header. `household_key` names the person
    /// attribute the household id is written to. The file appears under its final name only when
    /// the writer is closed without error.
    pub fn new(
        path: &str,
        household_key: Option<&str>,
        comment: Option<&str>,
        keep_non_selected: bool,
        coordinate_reference_system: Option<&str>,
    ) -> Result<Writer> {
        let mut out = XmlWriter::create(path)?;
        out.declaration()?;
        out.raw("<!DOCTYPE population SYSTEM \"http://matsim.org/files/dtd/population_v6.dtd\">\n")?;
        if let Some(c) = comment.filter(|c| !c.is_empty()) {
            out.comment(c)?;
        }
        out.comment(&format!("Created {}", created_stamp()))?;
        out.start("population", &[])?;
        if let Some(crs) = coordinate_reference_system {
            out.element_pretty(&create_crs_attribute(crs))?;
        }
        Ok(Writer {
            out: Some(out),
            household_key: household_key.map(|s| s.to_string()),
            keep_non_selected,
            pending: Vec::new(),
        })
    }

    /// Write all persons of a household. If a household key is set, the
    /// household id is (force) added to each person's attributes.
    pub fn add_hh(&mut self, household: &mut Household) -> Result<()> {
        let hid = household.hid_attribute.clone().unwrap_or_else(|| Value::Str(household.hid.clone()));
        for person in household.people.values_mut() {
            if let Some(key) = &self.household_key {
                person.attributes.insert(key.clone(), hid.clone());
            }
            self.add_person(person)?;
        }
        Ok(())
    }

    /// Write a household that is no longer needed by the caller. With
    /// several threads available, households are held back a few at a time
    /// and turned into xml together, which is the slow part of writing; the
    /// file is the same either way.
    pub fn add_owned(&mut self, mut household: Household) -> Result<()> {
        if rayon::current_num_threads() < 2 {
            return self.add_hh(&mut household);
        }
        self.pending.push(household);
        if self.pending.len() >= WRITE_BATCH { self.flush() } else { Ok(()) }
    }

    /// Write the households being held back.
    fn flush(&mut self) -> Result<()> {
        use rayon::prelude::*;
        if self.pending.is_empty() {
            return Ok(());
        }
        let (key, keep) = (self.household_key.clone(), self.keep_non_selected);
        let texts: Vec<Result<String>> = std::mem::take(&mut self.pending)
            .into_par_iter()
            .map(|mut household| {
                let hid = household.hid_attribute.clone().unwrap_or_else(|| Value::Str(household.hid.clone()));
                let mut text = String::new();
                for person in household.people.values_mut() {
                    if let Some(key) = &key {
                        person.attributes.insert(key.clone(), hid.clone());
                    }
                    text.push_str(&create_person_element(&person.pid, person, keep)?.to_pretty_string());
                }
                Ok(text)
            })
            .collect();
        let out = self.out.as_mut().ok_or_else(|| PamError::Io("the plans writer is already closed".into()))?;
        for text in texts {
            out.raw(&text?)?;
        }
        Ok(())
    }

    /// Write one person.
    pub fn add_person(&mut self, person: &Person) -> Result<()> {
        self.flush()?;
        let e = create_person_element(&person.pid, person, self.keep_non_selected)?;
        match self.out.as_mut() {
            Some(out) => out.element_pretty(&e),
            None => Err(PamError::Io("the plans writer is already closed".into())),
        }
    }

    /// Finish the document and move it into place. Until this is called the
    /// output exists only under a temporary name, and it is discarded if the
    /// writer is dropped without closing.
    pub fn close(&mut self) -> Result<()> {
        self.flush()?;
        if let Some(mut out) = self.out.take() {
            out.end("population")?;
            out.finish()?;
        }
        Ok(())
    }
}

impl Writer {
    /// Finish after streaming persons into the writer: close it if the
    /// streaming succeeded, otherwise discard the incomplete output (the
    /// destination is left as it was). Returns the streaming result.
    pub fn conclude(&mut self, result: Result<()>) -> Result<()> {
        match result {
            Ok(()) => self.close(),
            Err(e) => {
                self.out = None;
                Err(e)
            }
        }
    }
}

/// The xml element for a person: their attributes and their plan (and unselected plans, if kept).
pub fn create_person_element(pid: &str, person: &Person, keep_non_selected: bool) -> Result<Element> {
    let mut person_xml = Element::with_attrs("person", &[("id", pid)]);
    let mut attributes = Element::new("attributes");
    if !person.vehicles.is_empty() {
        let mut a =
            Element::with_attrs("attribute", &[("class", "org.matsim.vehicles.PersonVehicles"), ("name", "vehicles")]);
        let items: Vec<String> = person.vehicles.iter().map(|(k, v)| format!("\"{k}\": \"{}\"", v.vid)).collect();
        a.text = Some(format!("{{{}}}", items.join(", ")));
        attributes.push(a);
    }
    for (k, v) in &person.attributes {
        add_attribute(&mut attributes, k, v);
    }
    person_xml.push(attributes);
    write_plan(&mut person_xml, &person.plan, Some(true))?;
    if keep_non_selected {
        for plan in &person.plans_non_selected {
            write_plan(&mut person_xml, plan, Some(false))?;
        }
    }
    Ok(person_xml)
}

/// Add a plan to a person element. `selected` marks it as the selected plan or not.
pub fn write_plan(person_xml: &mut Element, plan: &Plan, selected: Option<bool>) -> Result<()> {
    let mut plan_xml = Element::new("plan");
    if let Some(s) = selected {
        plan_xml.set("selected", if s { "yes" } else { "no" });
    }
    if let Some(score) = plan.score {
        plan_xml.set("score", &float_str(score));
    }
    for component in &plan.day {
        match component {
            PlanComponent::Activity(act) => {
                act.validate_matsim()?;
                let mut e = Element::new("activity");
                e.set("type", act.act_str());
                e.set("start_time", &act.start_time.matsim_str());
                e.set("end_time", &act.end_time.matsim_str());
                if let Some(link) = &act.location.link {
                    e.set("link", link);
                }
                if let Some(p) = act.location.loc {
                    e.set("x", &float_str(p.x));
                    e.set("y", &float_str(p.y));
                }
                plan_xml.push(e);
            }
            PlanComponent::Leg(leg) => {
                let mut e = Element::new("leg");
                e.set("mode", leg.mode_str());
                e.set("trav_time", &leg.duration().matsim_str());
                if !leg.attributes.is_empty() {
                    let mut attributes = Element::new("attributes");
                    for (k, v) in &leg.attributes {
                        let class = if k == "enterVehicleTime" { "java.lang.Double" } else { "java.lang.String" };
                        let mut a = Element::with_attrs("attribute", &[("class", class), ("name", k)]);
                        a.text = Some(v.to_string());
                        attributes.push(a);
                    }
                    e.push(attributes);
                }
                if let Some(route) = &leg.route.xml {
                    let mut r = Element::new("route");
                    for (k, v) in &route.attributes {
                        r.set(k, v);
                    }
                    r.text = route.text().map(|t| t.into_owned());
                    e.push(r);
                }
                plan_xml.push(e);
            }
        }
    }
    person_xml.push(plan_xml);
    Ok(())
}

/// Add one attribute to an attributes element, with the Java class name MATSim expects for its
/// type.
pub fn add_attribute(attributes: &mut Element, k: &str, v: &Value) {
    let class = match v {
        Value::Str(_) => "java.lang.String",
        Value::Bool(_) => "java.lang.Boolean",
        Value::Int(_) => "java.lang.Integer",
        Value::Float(_) => "java.lang.Double",
        Value::Map(_) if k == "vehicles" => "org.matsim.vehicles.PersonVehicles",
        _ => "java.lang.String",
    };
    let name = if class == "org.matsim.vehicles.PersonVehicles" { "vehicles" } else { k };
    let mut a = Element::with_attrs("attribute", &[("class", class), ("name", name)]);
    let text = match v {
        Value::Map(_) => v.to_text().replace('\'', "\""),
        other => other.to_text(),
    };
    // lxml writes an empty text as a self closing element
    a.text = if text.is_empty() { None } else { Some(text) };
    attributes.push(a);
}
