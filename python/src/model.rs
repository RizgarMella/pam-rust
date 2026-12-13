//! Models on a population held in memory: travel data, a location and mode
//! choice model and a facility sampler, as Python classes.
//!
//! The functions of the module work on files and keep nothing in memory.
//! These classes are for a program that builds its inputs itself and applies
//! models to a population between reading and writing it. Arrays cross as
//! bytes of 64 bit floats (`array.tobytes()` in, `numpy.frombuffer` out), so
//! the module does not depend on NumPy.
use crate::{Population, err};
use pam::core::{LocationSampler, SampleContext};
use pam::error::PamError;
use pam::geom::GeoTable;
use pam::planner::choice_location::{ApplyModeTo, Balance, ChoiceMNL as PamChoiceMNL, ChoiceModel};
use pam::planner::expr::Expression;
use pam::planner::matrix::HierarchicalOptions;
use pam::planner::nearest::{Places as PamPlaces, assign_nearest};
use pam::planner::od::{Form, Labels, OD as PamOD};
use pam::planner::stops::{StopChoice as PamStopChoice, StopDraws};
use pam::planner::zones::Zones;
use pam::read::Frame;
use pam::samplers::facility::{FacilitySampler as PamFacilitySampler, FacilitySamplerOptions};
use pam::value::Value;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyDict};
use std::collections::HashMap;

pub(crate) fn invalid(message: impl Into<String>) -> PyErr {
    PyValueError::new_err(message.into())
}

/// A Python value as an attribute value: None, bool, int, float or text.
pub(crate) fn value(item: &Bound<'_, PyAny>) -> PyResult<Value> {
    if item.is_none() {
        return Ok(Value::Null);
    }
    if item.is_instance_of::<PyBool>() {
        return Ok(Value::Bool(item.extract::<bool>()?));
    }
    if let Ok(whole) = item.extract::<i64>() {
        return Ok(Value::Int(whole));
    }
    if let Ok(decimal) = item.extract::<f64>() {
        return Ok(Value::Float(decimal));
    }
    if let Ok(text) = item.extract::<String>() {
        return Ok(Value::Str(text));
    }
    Ok(Value::Str(item.str()?.to_string()))
}

/// A table from a dict of column name to list of values.
pub(crate) fn frame(table: &Bound<'_, PyDict>) -> PyResult<Frame> {
    let mut columns: indexmap::IndexMap<String, Vec<Value>> = indexmap::IndexMap::new();
    for (name, column) in table.iter() {
        let name: String = name.extract()?;
        let mut values = Vec::new();
        for item in column.try_iter()? {
            values.push(value(&item?)?);
        }
        columns.insert(name, values);
    }
    Frame::from_columns(columns).map_err(err)
}

/// 64 bit floats from bytes in this machine's byte order, as `array.tobytes()` gives them.
pub fn floats(data: &[u8], expected: usize, what: &str) -> PyResult<Vec<f64>> {
    if data.len() != expected * 8 {
        return Err(invalid(format!(
            "{what}: {expected} 64 bit floats are needed ({} bytes), and {} bytes were given",
            expected * 8,
            data.len()
        )));
    }
    Ok(data.as_chunks::<8>().0.iter().map(|c| f64::from_ne_bytes(*c)).collect())
}

/// 64 bit floats as bytes, for `numpy.frombuffer(data)`.
pub fn float_bytes(py: Python<'_>, values: &[f64]) -> Py<PyBytes> {
    let mut out = Vec::with_capacity(values.len() * 8);
    for v in values {
        out.extend_from_slice(&v.to_ne_bytes());
    }
    PyBytes::new(py, &out).unbind()
}

/// Unsigned 32 bit whole numbers as bytes, for `numpy.frombuffer(data, dtype="uint32")`.
pub fn index_bytes(py: Python<'_>, values: &[u32]) -> Py<PyBytes> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for v in values {
        out.extend_from_slice(&v.to_ne_bytes());
    }
    PyBytes::new(py, &out).unbind()
}

/// Travel data between zones: for each measure (time, cost, ...) and mode, a
/// value for each origin and destination.
///
/// A measure by a mode is held in the form it is given in: in full
/// (`set_matrix`); by destination (`set_by_destination`) when it has one
/// value for each destination whatever the origin; hierarchically
/// (`set_hierarchical`) when it varies smoothly between places and may be
/// held within a tolerance in less memory; or coded (`set_coded`) when it has
/// few different values. One that is never given takes no memory, and reading
/// it is an error. The form is never worked out from the values.
/// `stored_bytes`, `stored_values` and `dense_values` report the memory taken.
/// Whatever the form, `row`, `column`, `get` and `matrix` read it the same way.
#[pyclass(name = "OD")]
pub struct OD {
    /// The data.
    pub inner: PamOD,
}

impl OD {
    fn var(&self, measure: &str) -> PyResult<usize> {
        self.inner.var_index(measure).map_err(err)
    }
    fn mode(&self, mode: &str) -> PyResult<usize> {
        self.inner.mode_index(mode).map_err(err)
    }
}

#[pymethods]
impl OD {
    /// Travel data with these names along its four sides and nothing held yet.
    #[new]
    fn new(measures: Vec<String>, origins: Vec<String>, destinations: Vec<String>, modes: Vec<String>) -> OD {
        OD {
            inner: PamOD::unfilled(Labels {
                vars: measures,
                origin_zones: origins,
                destination_zones: destinations,
                mode: modes,
            }),
        }
    }
    fn __repr__(&self) -> String {
        let s = self.inner.shape();
        format!(
            "<pam_rust.OD: {} measures, {} origins, {} destinations, {} modes; {} of {} values held>",
            s[0],
            s[1],
            s[2],
            s[3],
            self.inner.stored_values(),
            self.inner.dense_values()
        )
    }
    /// The names of the measures.
    #[getter]
    fn measures(&self) -> Vec<String> {
        self.inner.labels.vars.clone()
    }
    /// The names of the origin zones.
    #[getter]
    fn origins(&self) -> Vec<String> {
        self.inner.labels.origin_zones.clone()
    }
    /// The names of the destination zones.
    #[getter]
    fn destinations(&self) -> Vec<String> {
        self.inner.labels.destination_zones.clone()
    }
    /// The names of the modes.
    #[getter]
    fn modes(&self) -> Vec<String> {
        self.inner.labels.mode.clone()
    }
    /// Write the travel data as it is held to a file, with a line of text to say what it
    /// was made from. `OD.load` reads it back without building anything again, so data
    /// that takes minutes to prepare is prepared once.
    #[pyo3(signature = (path, built_from=""))]
    fn save(&self, py: Python<'_>, path: &str, built_from: &str) -> PyResult<()> {
        let inner = &self.inner;
        py.detach(|| inner.save(path, built_from)).map_err(err)
    }
    /// Travel data read from a file written by `save`: the same names, forms and values.
    #[staticmethod]
    fn load(py: Python<'_>, path: &str) -> PyResult<OD> {
        let (inner, _) = py.detach(|| PamOD::load(path)).map_err(err)?;
        Ok(OD { inner })
    }
    /// The line of text a file written by `save` was saved with, without reading the data:
    /// for checking that a file is the one a run expects.
    #[staticmethod]
    fn built_from(path: &str) -> PyResult<String> {
        PamOD::built_from(path).map_err(err)
    }
    /// The memory held, counted in 64 bit values.
    #[getter]
    fn stored_values(&self) -> usize {
        self.inner.stored_values()
    }
    /// The bytes held by the measures.
    #[getter]
    fn stored_bytes(&self) -> usize {
        self.inner.stored_bytes()
    }
    /// The number of values there would be with every measure and mode in full.
    #[getter]
    fn dense_values(&self) -> usize {
        self.inner.dense_values()
    }
    /// A copy. It shares its data with this one until either is written to.
    fn copy(&self) -> OD {
        OD { inner: self.inner.clone() }
    }
    /// How a measure by a mode is held: "full", "by destination", "hierarchical", "coded" or
    /// "not held".
    fn form(&self, measure: &str, mode: &str) -> PyResult<&'static str> {
        Ok(match self.inner.form(self.var(measure)?, self.mode(mode)?).map_err(err)? {
            Form::Full => "full",
            Form::ByDestination => "by destination",
            Form::Hierarchical => "hierarchical",
            Form::Coded => "coded",
            Form::NotHeld => "not held",
        })
    }
    /// Give a measure by a mode in full: 64 bit floats, origins by destinations, as bytes.
    fn set_matrix(&mut self, py: Python<'_>, measure: &str, mode: &str, data: &[u8]) -> PyResult<()> {
        let (v, m) = (self.var(measure)?, self.mode(mode)?);
        let s = self.inner.shape();
        let inner = &mut self.inner;
        let values = floats(data, s[1] * s[2], "set_matrix")?;
        py.detach(|| inner.set_matrix(v, m, values)).map_err(err)
    }
    /// Give a measure by a mode by destination: one 64 bit float for each destination, as
    /// bytes. It is the value from every origin.
    fn set_by_destination(&mut self, measure: &str, mode: &str, data: &[u8]) -> PyResult<()> {
        let (v, m) = (self.var(measure)?, self.mode(mode)?);
        let values = floats(data, self.inner.shape()[2], "set_by_destination")?;
        self.inner.set_by_destination(v, m, values).map_err(err)
    }
    /// Give a measure by a mode to be held hierarchically, for one that varies smoothly
    /// between places. `data` is the matrix in full (64 bit floats, origins by destinations,
    /// as bytes) and is not kept. Every value read back is within `tolerance` of the value
    /// given, in the units of the measure; zero is exact and saves little. `origin_points`
    /// is an x and a y for each origin (64 bit floats, as bytes), and `destination_points`
    /// the same for the destinations; left out, they are where the origins are, which
    /// needs as many destinations as origins. `leaf` is the size of the smallest groups of
    /// zones, and `separation` how far apart two groups are to count as well apart.
    #[pyo3(signature = (measure, mode, data, tolerance, origin_points, destination_points=None, leaf=64, separation=1.0))]
    #[allow(clippy::too_many_arguments)]
    fn set_hierarchical(
        &mut self,
        py: Python<'_>,
        measure: &str,
        mode: &str,
        data: &[u8],
        tolerance: f64,
        origin_points: &[u8],
        destination_points: Option<&[u8]>,
        leaf: usize,
        separation: f64,
    ) -> PyResult<()> {
        let (v, m) = (self.var(measure)?, self.mode(mode)?);
        let s = self.inner.shape();
        let points = |data: &[u8], count: usize, what: &str| -> PyResult<Vec<[f64; 2]>> {
            Ok(floats(data, count * 2, what)?.as_chunks::<2>().0.to_vec())
        };
        let origins = points(origin_points, s[1], "set_hierarchical, origin_points")?;
        let destinations = match destination_points {
            Some(data) => points(data, s[2], "set_hierarchical, destination_points")?,
            None if s[1] == s[2] => origins.clone(),
            None => {
                return Err(invalid(
                    "set_hierarchical: destination_points is needed when origins and destinations differ in number",
                ));
            }
        };
        if leaf == 0 || separation.is_nan() || separation <= 0.0 {
            return Err(invalid("set_hierarchical: leaf is 1 or more and separation is more than 0"));
        }
        let values = floats(data, s[1] * s[2], "set_hierarchical")?;
        let options = HierarchicalOptions { tolerance, leaf, separation };
        let inner = &mut self.inner;
        py.detach(|| inner.set_hierarchical(v, m, &values, &origins, &destinations, options)).map_err(err)
    }
    /// Give a measure by a mode to be held coded, for one with few different values (a yes
    /// or no, a number of steps): 64 bit floats, origins by destinations, as bytes. It is
    /// exact. More than 65,536 different values are refused.
    fn set_coded(&mut self, py: Python<'_>, measure: &str, mode: &str, data: &[u8]) -> PyResult<()> {
        let (v, m) = (self.var(measure)?, self.mode(mode)?);
        let s = self.inner.shape();
        let values = floats(data, s[1] * s[2], "set_coded")?;
        let inner = &mut self.inner;
        py.detach(|| inner.set_coded(v, m, &values)).map_err(err)
    }
    /// What a measure by a mode held hierarchically holds: its tolerance, the number of
    /// blocks, how many are low rank, the highest rank, the share of values in low-rank
    /// blocks, the bytes held and the number of values changed since it was given.
    fn hierarchical_summary(&self, py: Python<'_>, measure: &str, mode: &str) -> PyResult<Py<PyDict>> {
        let found = self.inner.hierarchical_summary(self.var(measure)?, self.mode(mode)?).map_err(err)?;
        let out = PyDict::new(py);
        out.set_item("tolerance", found.tolerance)?;
        out.set_item("blocks", found.blocks)?;
        out.set_item("low_rank_blocks", found.low_rank_blocks)?;
        out.set_item("highest_rank", found.highest_rank)?;
        out.set_item("low_rank_share", found.low_rank_share)?;
        out.set_item("bytes", found.bytes)?;
        out.set_item("changed_values", found.changed_values)?;
        Ok(out.unbind())
    }
    /// Stop holding a measure by a mode.
    fn unset(&mut self, measure: &str, mode: &str) -> PyResult<()> {
        let (v, m) = (self.var(measure)?, self.mode(mode)?);
        self.inner.unset(v, m).map_err(err)
    }
    /// A measure by a mode as origins by destinations, whichever form it is held in: 64 bit
    /// floats as bytes.
    fn matrix(&self, py: Python<'_>, measure: &str, mode: &str) -> PyResult<Py<PyBytes>> {
        let values = self.inner.matrix(self.var(measure)?, self.mode(mode)?).map_err(err)?;
        Ok(float_bytes(py, &values))
    }
    /// The values by destination of a measure by a mode that is held by destination.
    fn by_destination(&self, py: Python<'_>, measure: &str, mode: &str) -> PyResult<Py<PyBytes>> {
        let values = self.inner.by_destination(self.var(measure)?, self.mode(mode)?).map_err(err)?;
        Ok(float_bytes(py, values))
    }
    /// A measure by a mode from one origin to every destination.
    fn row(&self, py: Python<'_>, measure: &str, origin: &str, mode: &str) -> PyResult<Py<PyBytes>> {
        Ok(float_bytes(py, &self.inner.from_origin(measure, origin, mode).map_err(err)?))
    }
    /// A measure by a mode from every origin to one destination.
    fn column(&self, py: Python<'_>, measure: &str, destination: &str, mode: &str) -> PyResult<Py<PyBytes>> {
        Ok(float_bytes(py, &self.inner.to_destination(measure, destination, mode).map_err(err)?))
    }
    /// A single value.
    fn get(&self, measure: &str, origin: &str, destination: &str, mode: &str) -> PyResult<f64> {
        self.inner.get(measure, origin, destination, mode).map_err(err)
    }
    /// Set a single value of a measure by a mode held in full, hierarchically or coded.
    fn set(&mut self, measure: &str, origin: &str, destination: &str, mode: &str, value: f64) -> PyResult<()> {
        let (v, m) = (self.var(measure)?, self.mode(mode)?);
        let o = self.inner.origin_index(origin).map_err(err)?;
        let d = self.inner.destination_index(destination).map_err(err)?;
        self.inner.set(v, o, d, m, value).map_err(err)
    }
    /// Set the value of one destination from every origin, in any form.
    fn set_destination(&mut self, measure: &str, destination: &str, mode: &str, value: f64) -> PyResult<()> {
        let (v, m) = (self.var(measure)?, self.mode(mode)?);
        let d = self.inner.destination_index(destination).map_err(err)?;
        self.inner.set_destination(v, d, m, value).map_err(err)
    }
    /// Check that these measures are held for every mode; the error names what is missing.
    fn require(&self, measures: Vec<String>) -> PyResult<()> {
        self.inner.require(&measures).map_err(err)
    }
}

/// A location and mode choice model: each activity in scope is given a
/// destination zone and a mode, drawn with probabilities that come from a
/// utility formula by the multinomial logit formula.
///
/// The model keeps a copy of the travel data it is made with (the copy
/// shares the data, so it takes no memory of its own). To have a change to
/// the travel data seen by the model, give it again with `set_od`.
#[pyclass(name = "ChoiceMNL")]
pub struct ChoiceMNL {
    /// The model.
    pub inner: ChoiceModel,
}

#[pymethods]
impl ChoiceMNL {
    /// `zones` is a dict of column name to list of numbers, one for each of `zone_names`.
    /// With neither, the zones are the destinations of the travel data, with no columns.
    #[new]
    #[pyo3(signature = (population, od, zone_names=Vec::new(), zones=None))]
    fn new(
        mut population: PyRefMut<'_, Population>,
        od: PyRef<'_, OD>,
        zone_names: Vec<String>,
        zones: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<ChoiceMNL> {
        let mut columns: indexmap::IndexMap<String, Vec<f64>> = indexmap::IndexMap::new();
        if let Some(zones) = zones {
            for (name, column) in zones.iter() {
                columns.insert(name.extract::<String>()?, column.extract::<Vec<f64>>()?);
            }
        }
        // with no zone data given, the zones are the destinations of the travel data
        let zone_names = if zone_names.is_empty() && columns.is_empty() {
            od.inner.labels.destination_zones.clone()
        } else {
            zone_names
        };
        let zones = Zones::new(zone_names, columns).map_err(err)?;
        let inner = PamChoiceMNL::new(population.inner.households_mut(), od.inner.clone(), &zones).map_err(err)?;
        Ok(ChoiceMNL { inner })
    }
    /// The utility and the scope, as formulas (`pam_rust.formula` rewrites a Python expression).
    fn configure(&mut self, u: &str, scope: &str) -> PyResult<()> {
        self.inner.configure(u, scope).map_err(err)?;
        Ok(())
    }
    /// The travel data measures the formulas read, or None if that cannot be told from them.
    fn measures(&self) -> Option<Vec<String>> {
        self.inner.od_measures()
    }
    /// Use this travel data from here on, and forget the choices made.
    fn set_od(&mut self, od: PyRef<'_, OD>) {
        self.inner.od = od.inner.clone();
        self.inner.reset_selections();
    }
    /// A copy of the travel data the model is using.
    fn od(&self) -> OD {
        OD { inner: self.inner.od.clone() }
    }
    /// Make the draws repeatable. The draws of later passes follow on.
    fn set_seed(&mut self, seed: u64) {
        self.inner.set_seed(seed);
    }
    /// Draw for each activity from a generator of its own, keyed by its household, person
    /// and place in the plan, and not from one generator across the population. A person's
    /// draw then depends only on the seed, the pass and the person: a population modelled
    /// in parts, or in another order, gives what it gives whole.
    #[pyo3(signature = (on=true))]
    fn set_draws_by_person(&mut self, on: bool) {
        self.inner.set_draws_by_person(on);
    }
    /// Evaluate `batch_size` activities at a time on `workers` threads, keeping totals and
    /// choices only. The choices do not depend on either number.
    #[pyo3(signature = (batch_size=None, workers=1))]
    fn set_batching(&mut self, batch_size: Option<usize>, workers: usize) -> PyResult<()> {
        self.inner.set_batching(batch_size, workers).map_err(err)?;
        Ok(())
    }
    /// Forget the choices made, so that they are drawn again when next needed.
    fn reset(&mut self) {
        self.inner.reset_selections();
    }
    /// Make the choices, if not made, and write them into the plans.
    #[pyo3(signature = (population, apply_location=true, apply_mode=true, once_per_agent=true, apply_mode_to="chain"))]
    fn apply(
        &mut self,
        py: Python<'_>,
        mut population: PyRefMut<'_, Population>,
        apply_location: bool,
        apply_mode: bool,
        once_per_agent: bool,
        apply_mode_to: &str,
    ) -> PyResult<()> {
        let to = match apply_mode_to {
            "chain" => ApplyModeTo::Chain,
            "previous_leg" => ApplyModeTo::PreviousLeg,
            other => return Err(invalid(format!("apply_mode_to is chain or previous_leg, not {other}"))),
        };
        let model = &mut self.inner;
        let inner = population.inner.households_mut();
        py.detach(|| model.apply(inner, apply_location, apply_mode, once_per_agent, to)).map_err(err)
    }
    /// The choice made for each activity in scope, in population order: the positions of
    /// its destination and of its mode, each as unsigned 32 bit whole numbers in bytes.
    fn selections(
        &mut self,
        py: Python<'_>,
        population: PyRef<'_, Population>,
    ) -> PyResult<(Py<PyBytes>, Py<PyBytes>)> {
        let destinations: HashMap<String, u32> =
            self.inner.od.labels.destination_zones.iter().enumerate().map(|(i, z)| (z.clone(), i as u32)).collect();
        let modes: HashMap<String, u32> =
            self.inner.od.labels.mode.iter().enumerate().map(|(i, m)| (m.clone(), i as u32)).collect();
        let model = &mut self.inner;
        let inner = population.inner.households();
        let (d, m) = py
            .detach(|| {
                let set = model.selections(inner)?;
                let d: Vec<u32> = set.selections.iter().map(|s| destinations[&s.destination]).collect();
                let m: Vec<u32> = set.selections.iter().map(|s| modes[&s.mode]).collect();
                Ok::<_, PamError>((d, m))
            })
            .map_err(err)?;
        Ok((index_bytes(py, &d), index_bytes(py, &m)))
    }
    /// Move prices so that the totals the model expects come to the totals wanted, for
    /// places that are limited in number (jobs, school places).
    ///
    /// `price` is the measure of the travel data that holds a price for each destination
    /// by each mode, which the utility adds; `targets` the total wanted for each, 64 bit
    /// floats, destinations by modes, as bytes. Each pass adds
    /// `ln((wanted + offset) / (expected + offset))` to each price, where expected is the
    /// sum of the probabilities times `weight` (one over the share, for a sample). `fixed`
    /// names a destination and a mode whose price is put back to zero after each pass.
    /// The choices are drawn again, with the new prices, when the model is next used.
    /// Gives, for each pass, the totals it expected before moving the prices (as bytes)
    /// and the most any price moved; read the prices from `od()`.
    #[pyo3(signature = (population, price, targets, passes=1, weight=1.0, offset=0.0, fixed=None))]
    #[allow(clippy::too_many_arguments)]
    fn balance(
        &mut self,
        py: Python<'_>,
        population: PyRef<'_, Population>,
        price: &str,
        targets: &[u8],
        passes: usize,
        weight: f64,
        offset: f64,
        fixed: Option<(String, String)>,
    ) -> PyResult<Vec<(Py<PyBytes>, f64)>> {
        let od = &self.inner.od;
        let alternatives = od.labels.destination_zones.len() * od.labels.mode.len();
        let fixed = match fixed {
            Some((d, m)) => Some((od.destination_index(&d).map_err(err)?, od.mode_index(&m).map_err(err)?)),
            None => None,
        };
        let balance = Balance {
            price: price.into(),
            targets: floats(targets, alternatives, "balance, targets")?,
            passes,
            weight,
            offset,
            fixed,
        };
        let model = &mut self.inner;
        let inner = population.inner.households();
        let found = py.detach(|| model.balance(inner, &balance)).map_err(err)?;
        Ok(found.iter().map(|pass| (float_bytes(py, &pass.expected), pass.largest_change)).collect())
    }
    /// The sum over the activities in scope of the probability of each alternative: 64 bit
    /// floats, destinations by modes, as bytes.
    fn expected_totals(&mut self, py: Python<'_>, population: PyRef<'_, Population>) -> PyResult<Py<PyBytes>> {
        let model = &mut self.inner;
        let inner = population.inner.households();
        let totals = py.detach(|| model.selections(inner).map(|s| s.expected_choice_totals())).map_err(err)?;
        Ok(float_bytes(py, &totals))
    }
    /// The utility of every alternative for every activity in scope: the number of
    /// activities, and 64 bit floats (activities by destinations by modes) as bytes. All of
    /// it is held at once, so this is for looking at small cases.
    fn utilities(&self, py: Python<'_>, population: PyRef<'_, Population>) -> PyResult<(usize, Py<PyBytes>)> {
        let set = self.inner.get_choice_set(population.inner.households()).map_err(err)?;
        let flat: Vec<f64> = set.u_choices.iter().flatten().copied().collect();
        Ok((set.u_choices.len(), float_bytes(py, &flat)))
    }
}

/// Locates the stops between fixed places (home, work, school): a shop on the way home, a
/// visit and back. `StopChoice(od)` takes travel data whose origins and destinations are
/// the same zones. Each rule is a condition and a list of weights, all formulas; for each
/// stop the first rule whose condition holds is used, and the zone is drawn with the first
/// of its weights that is above zero for some zone. Beside what any formula can name, these
/// can name `previous` (the activity the person comes from), `anchor` (the activity the
/// chain ends at), `mode` (of the leg to the stop) and `last_mode` (of the leg into the
/// anchor).
#[pyclass(name = "StopChoice")]
pub struct StopChoice {
    /// The model.
    pub inner: PamStopChoice,
}

#[pymethods]
impl StopChoice {
    /// A model with no rules yet, whose anchors are home, work, school and education.
    #[new]
    fn new(od: PyRef<'_, OD>) -> PyResult<StopChoice> {
        Ok(StopChoice { inner: PamStopChoice::new(od.inner.clone(), None).map_err(err)? })
    }
    /// Add a rule: used for a stop where `when` holds and no earlier rule does. `weights`
    /// are formulas giving a number for each zone, tried in order.
    fn rule(&mut self, when: &str, weights: Vec<String>) -> PyResult<()> {
        let weights: Vec<&str> = weights.iter().map(String::as_str).collect();
        self.inner.rule(when, &weights).map_err(err)?;
        Ok(())
    }
    /// The activity types that are fixed places, between which stops are located.
    fn set_anchors(&mut self, types: Vec<String>) {
        let types: Vec<&str> = types.iter().map(String::as_str).collect();
        self.inner.set_anchors(&types);
    }
    /// The travel data measures the rules read, or None if that cannot be told.
    fn measures(&self) -> Option<Vec<String>> {
        self.inner.od_measures()
    }
    /// Locate every stop of the population. With `by_person` each person draws from a
    /// generator of their own, so their stops depend only on the seed and on them. Gives
    /// the number located, for each rule the stops it was used for, the stops located with
    /// the first weight of their rule, the second and so on, and the stops for which no
    /// weight was above zero anywhere (drawn with every zone equally likely).
    ///
    /// `workers` is the number of threads. More than one needs `by_person`, and gives
    /// the result one gives: draws taken in population order cannot be shared out.
    #[pyo3(signature = (population, seed, by_person=false, workers=1))]
    fn apply(
        &self,
        py: Python<'_>,
        mut population: PyRefMut<'_, Population>,
        seed: u64,
        by_person: bool,
        workers: usize,
    ) -> PyResult<Py<PyDict>> {
        if workers > 1 && !by_person {
            return Err(invalid("several workers need by_person: draws in population order cannot be shared out"));
        }
        let draws = if by_person { StopDraws::ByPerson } else { StopDraws::InOrder };
        let model = &self.inner;
        let inner = population.inner.households_mut();
        let report = py
            .detach(|| {
                if workers > 1 {
                    model.apply_on(inner, seed, workers)
                } else {
                    model.apply(inner, seed, draws)
                }
            })
            .map_err(err)?;
        let out = PyDict::new(py);
        out.set_item("located", report.located)?;
        out.set_item("by_rule", report.by_rule)?;
        out.set_item("by_weight", report.by_weight)?;
        out.set_item("equally_likely", report.equally_likely)?;
        Ok(out.unbind())
    }
}

/// Points, each of a kind (and in a zone, if given), for putting activities at the nearest
/// place of a kind: the nearest school of a child's level, the nearest hospital.
/// `Places(kinds, x, y, zones=None)` takes a list for each. Nearest is by straight line;
/// of places equally near, the first given is taken.
#[pyclass(name = "Places")]
pub struct Places {
    /// The places.
    pub inner: PamPlaces,
}

#[pymethods]
impl Places {
    /// Places from the kind, x and y of each, and the zone each is in if known.
    #[new]
    #[pyo3(signature = (kinds, x, y, zones=None))]
    fn new(kinds: Vec<String>, x: Vec<f64>, y: Vec<f64>, zones: Option<Vec<String>>) -> PyResult<Places> {
        Ok(Places { inner: PamPlaces::new(&kinds, &x, &y, zones.as_deref()).map_err(err)? })
    }
    fn __len__(&self) -> usize {
        self.inner.len()
    }
    fn __repr__(&self) -> String {
        format!("<pam_rust.Places: {} places of kinds {:?}>", self.inner.len(), self.inner.kinds())
    }
    /// The kinds there are, in the order they were first given.
    #[getter]
    fn kinds(&self) -> Vec<String> {
        self.inner.kinds().into_iter().map(String::from).collect()
    }
    /// The position, among the places given, of the nearest of a kind to a point, or None
    /// if there is no place of the kind.
    fn nearest(&self, kind: &str, x: f64, y: f64) -> Option<usize> {
        self.inner.nearest(kind, x, y)
    }
    /// Put each activity in `scope` at the nearest place, to the person's home point, of
    /// the kind the formula `kind` gives for it, and link the plans. Both are formulas over
    /// the household, the person and the activity, such as `activity.type == "education"`
    /// and `if(person.age < 11, "primary", "secondary")`. Returns the number placed. A
    /// person in scope with no home point, or a kind with no place, is an error.
    fn assign(
        &self,
        py: Python<'_>,
        mut population: PyRefMut<'_, Population>,
        scope: &str,
        kind: &str,
    ) -> PyResult<usize> {
        let (scope, kind) = (Expression::parse(scope).map_err(err)?, Expression::parse(kind).map_err(err)?);
        let places = &self.inner;
        let inner = population.inner.households_mut();
        py.detach(|| assign_nearest(inner, places, &scope, &kind)).map_err(err)
    }
}

/// Draws a place for an activity in a zone, from the facilities of that
/// activity type in the zone.
#[pyclass(name = "FacilitySampler")]
pub struct FacilitySampler {
    /// The sampler.
    pub inner: PamFacilitySampler,
}

#[pymethods]
impl FacilitySampler {
    /// From two geometry files (GeoJSON, shapefile, GeoPackage or GeoParquet): facilities
    /// as points with their activity type in `activity_field`, and zones as areas with their
    /// name in `zone_id_field` (row position if not given). Where a zone has no facility of
    /// a type, `random_default` draws a point anywhere in the zone, and otherwise `fail`
    /// decides between an error and no point.
    #[new]
    #[pyo3(signature = (facilities, zones, zone_id_field=None, activity_field="activity", weight_on=None, random_default=true, fail=true, seed=None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        py: Python<'_>,
        facilities: &str,
        zones: &str,
        zone_id_field: Option<String>,
        activity_field: &str,
        weight_on: Option<String>,
        random_default: bool,
        fail: bool,
        seed: Option<u64>,
    ) -> PyResult<FacilitySampler> {
        let opts = FacilitySamplerOptions {
            activity_field: activity_field.to_string(),
            zone_id_field,
            weight_on,
            random_default,
            fail,
            seed,
            ..Default::default()
        };
        let inner = py
            .detach(|| {
                let facilities = GeoTable::read_file(facilities)?;
                let zones = GeoTable::read_file(zones)?;
                PamFacilitySampler::new(&facilities, &zones, opts)
            })
            .map_err(err)?;
        Ok(FacilitySampler { inner })
    }
    /// The activity types the sampler has facilities for.
    #[getter]
    fn activities(&self) -> Vec<String> {
        self.inner.activities.clone()
    }
    /// Let activities of type `activity` draw from the facilities of type `other`.
    fn use_facilities_of(&mut self, activity: &str, other: &str) -> PyResult<()> {
        self.inner.use_facilities_of(activity, other).map_err(err)
    }
    /// Draw a point for each of many: `zones` and `activities` are each `(bytes of 32 bit
    /// codes, list of categories)`, as text columns of a population are, one entry for each
    /// draw. Returns the x and the y of the points as bytes of 64 bit floats, NaN where
    /// there is no point.
    fn sample_many(
        &mut self,
        py: Python<'_>,
        zones: (Vec<u8>, Vec<String>),
        activities: (Vec<u8>, Vec<String>),
    ) -> PyResult<(Py<PyBytes>, Py<PyBytes>)> {
        let codes =
            |data: &[u8]| -> Vec<i32> { data.as_chunks::<4>().0.iter().map(|c| i32::from_ne_bytes(*c)).collect() };
        let (zone_codes, activity_codes) = (codes(&zones.0), codes(&activities.0));
        if zone_codes.len() != activity_codes.len() {
            return Err(invalid("sample_many: zones and activities must be the same length"));
        }
        let name = |code: i32, categories: &[String], what: &str| -> PyResult<String> {
            usize::try_from(code)
                .ok()
                .and_then(|i| categories.get(i))
                .cloned()
                .ok_or_else(|| invalid(format!("sample_many: {what} code {code} is not one of its categories")))
        };
        let (mut x, mut y) = (Vec::with_capacity(zone_codes.len()), Vec::with_capacity(zone_codes.len()));
        for (zone, activity) in zone_codes.iter().zip(&activity_codes) {
            let zone = name(*zone, &zones.1, "zone")?;
            let activity = name(*activity, &activities.1, "activity")?;
            let point =
                LocationSampler::sample(&mut self.inner, &zone, &activity, &SampleContext::default()).map_err(err)?;
            x.push(point.as_ref().map(|p| p.x).unwrap_or(f64::NAN));
            y.push(point.as_ref().map(|p| p.y).unwrap_or(f64::NAN));
        }
        Ok((float_bytes(py, &x), float_bytes(py, &y)))
    }
    /// Draw a point for an activity type in a zone: (x, y), or None if there is none.
    fn sample(&mut self, zone: &str, activity: &str) -> PyResult<Option<(f64, f64)>> {
        let point = LocationSampler::sample(&mut self.inner, zone, activity, &SampleContext::default()).map_err(err)?;
        Ok(point.map(|p| (p.x, p.y)))
    }
}

/// The travel data measures a formula reads, in the order they first appear, or None if
/// that cannot be told from its text.
#[pyfunction]
pub fn measures(formula: &str) -> PyResult<Option<Vec<String>>> {
    Ok(pam::planner::expr::Expression::parse(formula).map_err(err)?.od_measures())
}

/// Add the classes and functions of this file to a module.
pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<OD>()?;
    m.add_class::<ChoiceMNL>()?;
    m.add_class::<FacilitySampler>()?;
    m.add_class::<Places>()?;
    m.add_class::<StopChoice>()?;
    m.add_function(wrap_pyfunction!(measures, m)?)?;
    Ok(())
}
