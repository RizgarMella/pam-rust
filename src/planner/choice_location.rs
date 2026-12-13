//! Location and mode choice models.
use super::expr::{Context, Expression, to_vector};
use super::od::{Form, OD};
use super::utils_planner::{
    apply_mode_to_home_chain, calculate_mnl_probabilities, convert_single_anchor_roundtrip, get_act_names,
    get_first_leg_time_ratio, sample_weighted, sample_weighted_matrix, trip_chain_ranges,
};
use super::zones::Zones;
use crate::activity::{Activity, Plan, PlanComponent};
use crate::core::{Household, Households, Person};
use crate::error::{PamError, Result};
use crate::operations::cropping::link_households;
use crate::random::Random;
use crate::variables::LONG_TERM_ACTIVITIES;
use indexmap::IndexMap;
use std::borrow::Cow;

const SMALL_VALUE: f64 = 1e-7;

/// A destination and mode alternative.
#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceLabel {
    /// Destination zone.
    pub destination: String,
    /// Travel mode.
    pub mode: String,
}

/// Identifies an activity for which a choice is made.
#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceIdx {
    /// Person id.
    pub pid: String,
    /// Household id.
    pub hid: String,
    /// Index among the person's activities.
    pub seq: usize,
    /// Position of the household among the households.
    pub household: usize,
}

/// The position of the household of a choice task: the one the task was found at, or, if
/// the households have been moved since, wherever the household of its id now is.
fn position_of<P: Households + ?Sized>(population: &P, idx: &ChoiceIdx) -> Result<usize> {
    if population.id(idx.household) == Some(idx.hid.as_str()) {
        return Ok(idx.household);
    }
    population.find(&idx.hid).ok_or_else(|| PamError::NotFound(idx.hid.clone()))
}

/// The household of a choice task; see [`position_of`].
fn household_of<'a, P: Households + ?Sized>(population: &'a P, idx: &ChoiceIdx) -> Result<Cow<'a, Household>> {
    let position = position_of(population, idx)?;
    population.at(position).ok_or_else(|| PamError::NotFound(idx.hid.clone()))
}

/// Everything a utility or scope function can see.
pub struct ChoiceContext<'a> {
    /// Travel times, costs and so on between zones, by mode.
    pub od: &'a OD,
    /// What each zone offers (jobs, school places...).
    pub zones: &'a Zones,
    /// The household of the person choosing.
    pub hh: &'a Household,
    /// The person choosing.
    pub person: &'a Person,
    /// The activity a destination and mode are being chosen for.
    pub act: &'a Activity,
    /// Index of the activity among the person's activities.
    pub i: usize,
}

type UtilityFn = Box<dyn Fn(&ChoiceContext) -> Result<Vec<f64>> + Send + Sync>;
type ScopeFn = Box<dyn Fn(&ChoiceContext) -> Result<bool> + Send + Sync>;

/// The utility of each alternative for an activity.
pub enum Utility {
    /// One expression giving an array of shape `(destinations, modes)`.
    Expr(Expression),
    /// One expression per mode, each giving a scalar or an array of shape `(destinations,)`.
    ModeExpr(IndexMap<String, Expression>),
    /// A function returning utilities ordered by destination then mode.
    Func(UtilityFn),
}

impl Utility {
    /// Parse a utility formula (see [`super::formula`]).
    pub fn expr(source: &str) -> Result<Utility> {
        Ok(Utility::Expr(Expression::parse(&dedent(source))?))
    }
    /// Parse one utility formula for each mode.
    pub fn mode_exprs(sources: &[(&str, &str)]) -> Result<Utility> {
        let mut m = IndexMap::new();
        for (mode, src) in sources {
            m.insert(mode.to_string(), Expression::parse(&dedent(src))?);
        }
        Ok(Utility::ModeExpr(m))
    }
    /// A utility computed by a function: one value for each alternative, ordered by destination
    /// zone then mode.
    pub fn func(f: impl Fn(&ChoiceContext) -> Result<Vec<f64>> + Send + Sync + 'static) -> Utility {
        Utility::Func(Box::new(f))
    }
}

/// The scope of a choice model: which activities it applies to.
pub enum Scope {
    /// Scope given as a formula, for example `activity.type == "work"`.
    Expr(Expression),
    /// Scope computed by a function.
    Func(ScopeFn),
}

impl Utility {
    /// The travel data measures the utility reads, or `None` if that cannot be told: it is
    /// a function, or a formula that names a measure by something worked out as it runs.
    pub fn od_measures(&self) -> Option<Vec<String>> {
        match self {
            Utility::Expr(e) => e.od_measures(),
            Utility::ModeExpr(by_mode) => {
                let mut all = Vec::new();
                for e in by_mode.values() {
                    for measure in e.od_measures()? {
                        if !all.contains(&measure) {
                            all.push(measure);
                        }
                    }
                }
                Some(all)
            }
            Utility::Func(_) => None,
        }
    }
}

impl Scope {
    /// The travel data measures the scope reads, or `None` if that cannot be told.
    pub fn od_measures(&self) -> Option<Vec<String>> {
        match self {
            Scope::Expr(e) => e.od_measures(),
            Scope::Func(_) => None,
        }
    }
    /// Parse a scope formula, for example `activity.type == "work"`.
    pub fn expr(source: &str) -> Result<Scope> {
        Ok(Scope::Expr(Expression::parse(&dedent(source))?))
    }
    /// A scope computed by a function: true for the activities the model applies to.
    pub fn func(f: impl Fn(&ChoiceContext) -> Result<bool> + Send + Sync + 'static) -> Scope {
        Scope::Func(Box::new(f))
    }
}

fn dedent(s: &str) -> String {
    s.lines().map(|l| l.trim()).collect::<Vec<_>>().join(" ").trim().to_string()
}

fn expr_context<'a>(c: &ChoiceContext<'a>, mode: Option<&'a str>, zone_columns: bool) -> Context<'a> {
    Context {
        hh: Some(c.hh),
        person: Some(c.person),
        act: Some(c.act),
        od: Some(c.od),
        zones: Some(c.zones),
        mode,
        zone_columns,
        i: Some(c.i),
        start: None,
        previous: None,
        anchor: None,
        last_mode: None,
        stop_number: None,
    }
}

fn calculate_utility(u: &Utility, c: &ChoiceContext) -> Result<Vec<f64>> {
    let (nd, nm) = (c.od.labels.destination_zones.len(), c.od.labels.mode.len());
    match u {
        Utility::Func(f) => f(c),
        Utility::Expr(e) => to_vector(&e.eval(&expr_context(c, None, true))?, nd * nm, false),
        Utility::ModeExpr(exprs) => {
            let missing: Vec<&String> = c.od.labels.mode.iter().filter(|m| !exprs.contains_key(*m)).collect();
            let unknown: Vec<&String> = exprs.keys().filter(|m| !c.od.labels.mode.contains(m)).collect();
            if !missing.is_empty() || !unknown.is_empty() {
                return Err(PamError::InvalidValue(format!(
                    "Mode specific utility configuration does not match the OD modes. Missing modes: {missing:?}, unknown modes: {unknown:?}"
                )));
            }
            let mut by_mode: Vec<Vec<f64>> = Vec::with_capacity(nm);
            for mode in &c.od.labels.mode {
                let v = exprs[mode].eval(&expr_context(c, Some(mode.as_str()), false)).map_err(|e| {
                    PamError::InvalidValue(format!("Failed to evaluate utility expression for mode '{mode}': {e}"))
                })?;
                let col = to_vector(&v, nd, true)?;
                if col.len() != nd {
                    return Err(PamError::InvalidValue(format!(
                        "Utility expression for mode '{mode}' returned {} values; expected scalar or {nd}",
                        col.len()
                    )));
                }
                by_mode.push(col);
            }
            let mut out = Vec::with_capacity(nd * nm);
            for d in 0..nd {
                for col in &by_mode {
                    out.push(col[d]);
                }
            }
            Ok(out)
        }
    }
}

/// The set of choices: activities in scope, their utilities and the alternatives.
pub struct ChoiceSet {
    /// The activities in scope, in population order.
    pub idxs: Vec<ChoiceIdx>,
    /// Utility of each alternative (columns) for each activity in scope (rows).
    pub u_choices: Vec<Vec<f64>>,
    /// The alternatives: every destination zone with every mode.
    pub choice_labels: Vec<ChoiceLabel>,
}

/// Calculates probabilities and samples a choice for each activity in scope.
///
/// After a batched run (see [`ChoiceModel::set_batching`]) the utility and
/// probability matrices are not kept: `choice_set.u_choices` and
/// `probabilities` are empty, and only the sampled selections and the
/// expected totals remain.
pub struct SelectionSet {
    /// The activities, utilities and alternatives the choices were made from.
    pub choice_set: ChoiceSet,
    /// Probability of each alternative for each activity in scope.
    pub probabilities: Vec<Vec<f64>>,
    /// The alternative drawn for each activity in scope.
    pub selections: Vec<ChoiceLabel>,
    /// Expected totals accumulated during a batched run.
    pub batched_totals: Option<Vec<f64>>,
}

impl SelectionSet {
    /// The activities in scope, in the order of the selections.
    pub fn idxs(&self) -> &[ChoiceIdx] {
        &self.choice_set.idxs
    }
    /// The alternatives, in the order of the probabilities.
    pub fn choice_labels(&self) -> &[ChoiceLabel] {
        &self.choice_set.choice_labels
    }
    /// Expected number of selections of each alternative.
    pub fn expected_choice_totals(&self) -> Vec<f64> {
        if let Some(totals) = &self.batched_totals {
            return totals.clone();
        }
        let mut totals = vec![0.0; self.choice_set.choice_labels.len()];
        for row in &self.probabilities {
            for (t, p) in totals.iter_mut().zip(row) {
                *t += *p;
            }
        }
        totals
    }
}

/// How a choice model is balanced to totals; see [`ChoiceModel::balance`].
#[derive(Debug, Clone, PartialEq)]
pub struct Balance {
    /// The measure of the travel data that holds a price for each destination by each
    /// mode. The model's utility has to add it; it is held in full or by destination.
    pub price: String,
    /// The total wanted for each destination and mode, destinations first.
    pub targets: Vec<f64>,
    /// How many times the prices are moved.
    pub passes: usize,
    /// How many each activity in scope stands for: 1 for a whole population, and one over
    /// the share for a sample of it. The expected totals are multiplied by it.
    pub weight: f64,
    /// Added to the total wanted and to the total expected before their ratio is taken,
    /// so that a destination where nothing is expected or wanted moves by a limited
    /// amount. Zero is the plain ratio.
    pub offset: f64,
    /// One destination and mode, as positions, whose price is put back to zero after
    /// each pass and so never moves.
    pub fixed: Option<(usize, usize)>,
}

impl Balance {
    /// One pass towards `targets` for a whole population, with the plain ratio.
    pub fn new(price: &str, targets: Vec<f64>) -> Balance {
        Balance { price: price.into(), targets, passes: 1, weight: 1.0, offset: 0.0, fixed: None }
    }
}

/// What one pass of [`ChoiceModel::balance`] found, before it moved the prices.
#[derive(Debug, Clone, PartialEq)]
pub struct BalancePass {
    /// The total expected for each destination and mode, destinations first, with the
    /// prices as they were at the start of the pass.
    pub expected: Vec<f64>,
    /// The most any price was moved, up or down.
    pub largest_change: f64,
}

type RowFn = Box<dyn Fn(&[f64]) -> Vec<f64> + Send + Sync>;
/// Picks an alternative from a row of probabilities, given a random number from 0 up to 1.
type SampleFn = Box<dyn Fn(&[f64], f64) -> usize + Send + Sync>;

/// What a leg mode choice is applied to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyModeTo {
    /// All legs of the home-based trip chain containing the activity.
    Chain,
    /// The leg preceding the activity.
    PreviousLeg,
}

/// A destination and mode choice model.
///
/// Combines a population, OD data (skims etc. by variable and mode) and zone
/// data. Configure a utility and a scope, then sample and apply selections.
pub struct ChoiceModel {
    /// Travel times, costs and so on between zones, by mode.
    pub od: OD,
    /// Zone data, in the order of the OD data's destination zones.
    pub zones: Zones,
    u: Option<Utility>,
    scope: Option<Scope>,
    func_probabilities: Option<RowFn>,
    func_sampling: Option<SampleFn>,
    /// The generator alternatives are drawn with. See [`ChoiceModel::set_seed`].
    rng: Random,
    /// See [`ChoiceModel::set_draws_by_person`].
    draws_by_person: bool,
    /// True while the sampling function is the built-in weighted sampler.
    builtin_sampling: bool,
    choice_batch_size: Option<usize>,
    choice_workers: usize,
    selections: Option<SelectionSet>,
}

impl ChoiceModel {
    /// Zones data is re-ordered to the destination zones of the OD data.
    /// The population's plans are linked (legs take adjacent activity locations).
    /// The population is households however they are held: a
    /// [`Population`](crate::core::Population) or [`Columns`](crate::core::Columns).
    pub fn new<P: Households + ?Sized>(population: &mut P, od: OD, zones: &Zones) -> Result<Self> {
        link_households(population)?;
        let zones = zones.loc(&od.labels.destination_zones)?;
        Ok(ChoiceModel {
            od,
            zones,
            u: None,
            scope: None,
            func_probabilities: None,
            func_sampling: None,
            rng: Random::unseeded(),
            draws_by_person: false,
            builtin_sampling: false,
            choice_batch_size: None,
            choice_workers: 1,
            selections: None,
        })
    }

    /// Set the utility specification (resets any selections).
    pub fn set_utility(&mut self, u: Utility) -> &mut Self {
        self.u = Some(u);
        self.selections = None;
        self
    }
    /// Set the model scope (resets any selections).
    pub fn set_scope(&mut self, scope: Scope) -> &mut Self {
        self.scope = Some(scope);
        self.selections = None;
        self
    }
    /// Set the utility and the scope from formulas.
    pub fn configure(&mut self, u: &str, scope: &str) -> Result<&mut Self> {
        self.u = Some(Utility::expr(u)?);
        self.scope = Some(Scope::expr(scope)?);
        self.selections = None;
        Ok(self)
    }
    /// Make the model's random choices repeatable.
    pub fn set_seed(&mut self, seed: u64) -> &mut Self {
        self.rng = Random::seeded(seed);
        self.selections = None;
        self
    }
    /// Draw for each activity from a generator of its own, keyed by its
    /// household, person and place in the plan ([`Random::keyed`]).
    ///
    /// As it is by default, one generator runs across the activities in
    /// population order, so what an activity draws depends on how many come
    /// before it. With this on, it depends only on the model's seed, the
    /// pass and the activity itself: the same person makes the same draw
    /// whoever else is in the population and in whatever order, so a
    /// population can be modelled in parts and give what it gives whole.
    /// The two ways give different draws from the same seed.
    pub fn set_draws_by_person(&mut self, on: bool) -> &mut Self {
        self.draws_by_person = on;
        self.selections = None;
        self
    }
    /// A number from 0 up to 1 for each choice task. Each pass takes one
    /// number from the model's generator when drawing by person, so that
    /// later passes draw afresh, as they do when drawing in order.
    fn draws(&mut self, idxs: &[ChoiceIdx]) -> Vec<f64> {
        if self.draws_by_person {
            let pass = self.rng.below(u64::MAX);
            idxs.iter().map(|i| Random::keyed(pass, &format!("{}/{}/{}", i.hid, i.pid, i.seq)).unit()).collect()
        } else {
            idxs.iter().map(|_| self.rng.unit()).collect()
        }
    }
    /// Set the function turning a row of utilities into probabilities.
    pub fn set_func_probabilities(&mut self, f: impl Fn(&[f64]) -> Vec<f64> + Send + Sync + 'static) -> &mut Self {
        self.func_probabilities = Some(Box::new(f));
        self.selections = None;
        self
    }
    /// Set the function that picks an alternative from a row of probabilities.
    /// It is given the probabilities and a random number from 0 up to 1, and
    /// should make the same pick for the same inputs.
    pub fn set_func_sampling(&mut self, f: impl Fn(&[f64], f64) -> usize + Send + Sync + 'static) -> &mut Self {
        self.func_sampling = Some(Box::new(f));
        self.builtin_sampling = false;
        self.selections = None;
        self
    }

    /// Calculate choices in batches to bound memory.
    ///
    /// `batch_size` is a soft target for the number of activities evaluated
    /// at once: people are grouped by home zone, zones are kept whole, and a
    /// zone that would take a non-empty batch over the target starts the next
    /// batch. Only the sampled choices and expected totals are kept; the
    /// utility and probability matrices of each batch are dropped. `None`
    /// (the default) evaluates everything in one go and keeps the matrices.
    ///
    /// `workers` batches are evaluated at the same time (each holds its own
    /// batch in memory). More than one worker needs a batch size and the
    /// built-in weighted sampling. Results do not depend on the number of
    /// workers.
    pub fn set_batching(&mut self, batch_size: Option<usize>, workers: usize) -> Result<&mut Self> {
        if batch_size == Some(0) {
            return Err(PamError::InvalidValue("choice_batch_size must be a positive integer or None".into()));
        }
        if workers == 0 {
            return Err(PamError::InvalidValue("choice_workers must be a positive integer".into()));
        }
        if workers > 1 {
            if batch_size.is_none() {
                return Err(PamError::InvalidValue("choice_workers > 1 requires choice_batch_size".into()));
            }
            if !self.builtin_sampling {
                return Err(PamError::InvalidValue(
                    "choice_workers > 1 requires built-in probability and sampling functions".into(),
                ));
            }
        }
        self.choice_batch_size = batch_size;
        self.choice_workers = workers;
        self.selections = None;
        Ok(self)
    }
    /// Forget the choices made so far, so that the next use draws them afresh.
    pub fn reset_selections(&mut self) {
        self.selections = None;
    }

    fn labels(&self) -> Vec<ChoiceLabel> {
        let mut out = Vec::new();
        for d in &self.od.labels.destination_zones {
            for m in &self.od.labels.mode {
                out.push(ChoiceLabel { destination: d.clone(), mode: m.clone() });
            }
        }
        out
    }

    /// The travel data measures the model reads: those its utility and scope name. `None`
    /// if that cannot be told (see [`Utility::od_measures`]), or if either is not set.
    pub fn od_measures(&self) -> Option<Vec<String>> {
        let mut all = self.u.as_ref()?.od_measures()?;
        for measure in self.scope.as_ref()?.od_measures()? {
            if !all.contains(&measure) {
                all.push(measure);
            }
        }
        Some(all)
    }

    /// Check that the travel data holds what the model reads, before any person is
    /// evaluated: the measures its formulas name, or every measure if that cannot be told.
    /// A dataset can therefore be given only the measures a model uses (see
    /// [`OD::unfilled`]), and one that is missing is reported by name.
    pub fn check_od(&self) -> Result<()> {
        match self.od_measures() {
            Some(measures) => self.od.require(&measures),
            None => self.od.require_all(),
        }
    }

    /// Construct the choice set: every activity in scope with its utilities.
    pub fn get_choice_set<P: Households + ?Sized>(&self, population: &P) -> Result<ChoiceSet> {
        self.check_od()?;
        let u = self.u.as_ref().ok_or_else(|| PamError::InvalidValue("Setting u has not been set yet".into()))?;
        let scope =
            self.scope.as_ref().ok_or_else(|| PamError::InvalidValue("Setting scope has not been set yet".into()))?;
        let choice_labels = self.labels();
        let mut idxs = Vec::new();
        let mut u_choices = Vec::new();
        population.each(&mut |position: usize, hh: &Household| -> Result<()> {
            let hid = &hh.hid;
            for (pid, person) in &hh.people {
                for (i, act) in person.activities().enumerate() {
                    let c = ChoiceContext { od: &self.od, zones: &self.zones, hh, person, act, i };
                    let in_scope = match scope {
                        Scope::Func(f) => f(&c)?,
                        Scope::Expr(e) => e.eval_bool(&expr_context(&c, None, true))?,
                    };
                    if in_scope {
                        let row = calculate_utility(u, &c)?;
                        if row.len() != choice_labels.len() {
                            return Err(PamError::InvalidValue(format!(
                                "Utility matrix shape does not match the choice set: got a row of {}, expected {}",
                                row.len(),
                                choice_labels.len()
                            )));
                        }
                        u_choices.push(row);
                        idxs.push(ChoiceIdx { pid: pid.clone(), hid: hid.clone(), seq: i, household: position });
                    }
                }
            }
            Ok(())
        })?;
        Ok(ChoiceSet { idxs, u_choices, choice_labels })
    }

    /// Probabilities and sampled selections (calculated once, then cached).
    pub fn selections<P: Households + ?Sized>(&mut self, population: &P) -> Result<&SelectionSet> {
        if self.selections.is_none() {
            let func_p = self
                .func_probabilities
                .as_ref()
                .ok_or_else(|| PamError::InvalidValue("Setting func_probabilities has not been set yet".into()))?;
            if self.func_sampling.is_none() {
                return Err(PamError::InvalidValue("Setting func_sampling has not been set yet".into()));
            }
            if self.choice_batch_size.is_some() {
                self.check_od()?;
                self.selections = Some(self.batched_selections(population)?);
                return Ok(self.selections.as_ref().unwrap());
            }
            let choice_set = self.get_choice_set(population)?;
            let probabilities: Vec<Vec<f64>> = choice_set.u_choices.iter().map(|r| func_p(r)).collect();
            let uniforms = self.draws(&choice_set.idxs);
            let pick = self.func_sampling.as_ref().unwrap();
            let sampled: Vec<usize> = probabilities.iter().zip(&uniforms).map(|(r, u)| pick(r, *u)).collect();
            let selections = sampled.iter().map(|i| choice_set.choice_labels[*i].clone()).collect();
            self.selections = Some(SelectionSet { choice_set, probabilities, selections, batched_totals: None });
        }
        Ok(self.selections.as_ref().unwrap())
    }

    /// Evaluate one batch: sampled alternative of each task and the summed
    /// probabilities. The batch's utilities and probabilities are dropped.
    fn evaluate_batch<P: Households + ?Sized>(
        &self,
        population: &P,
        idxs: &[ChoiceIdx],
        positions: &[usize],
        uniforms: &[f64],
        alternatives: usize,
    ) -> Result<(Vec<usize>, Vec<f64>)> {
        let u = self.u.as_ref().ok_or_else(|| PamError::InvalidValue("Setting u has not been set yet".into()))?;
        let func_p = self.func_probabilities.as_ref().unwrap();
        let mut totals = vec![0.0; alternatives];
        let mut sampled = Vec::with_capacity(positions.len());
        for position in positions {
            let idx = &idxs[*position];
            let hh = household_of(population, idx)?;
            let hh: &Household = &hh;
            let person = hh.people.get(&idx.pid).ok_or_else(|| PamError::NotFound(idx.pid.clone()))?;
            let Some(PlanComponent::Activity(act)) = person.plan.day.get(idx.seq * 2) else {
                return Err(PamError::OutOfRange("Choice task does not match an activity in the plan".into()));
            };
            let c = ChoiceContext { od: &self.od, zones: &self.zones, hh, person, act, i: idx.seq };
            let row = calculate_utility(u, &c)?;
            if row.len() != alternatives {
                return Err(PamError::InvalidValue("Utility rows must match the destination/mode alternatives".into()));
            }
            let probabilities = func_p(&row);
            for (t, p) in totals.iter_mut().zip(&probabilities) {
                *t += *p;
            }
            sampled.push(if self.builtin_sampling {
                sample_weighted_matrix(std::slice::from_ref(&probabilities), &[uniforms[*position]])?[0]
            } else {
                (self.func_sampling.as_ref().unwrap())(&probabilities, uniforms[*position])
            });
        }
        Ok((sampled, totals))
    }

    /// The batched calculation; see [`ChoiceModel::set_batching`].
    fn batched_selections<P: Households + ?Sized>(&mut self, population: &P) -> Result<SelectionSet> {
        let scope =
            self.scope.as_ref().ok_or_else(|| PamError::InvalidValue("Setting scope has not been set yet".into()))?;
        let batch_size = self.choice_batch_size.unwrap_or(usize::MAX);
        let choice_labels = self.labels();
        // choice tasks in population order, and their positions by home zone
        let mut idxs = Vec::new();
        let mut groups: indexmap::IndexMap<Option<crate::Sym>, Vec<usize>> = indexmap::IndexMap::new();
        population.each(&mut |position: usize, hh: &Household| -> Result<()> {
            let hid = &hh.hid;
            for (pid, person) in &hh.people {
                for (i, act) in person.activities().enumerate() {
                    let c = ChoiceContext { od: &self.od, zones: &self.zones, hh, person, act, i };
                    let in_scope = match scope {
                        Scope::Func(f) => f(&c)?,
                        Scope::Expr(e) => e.eval_bool(&expr_context(&c, None, true))?,
                    };
                    if in_scope {
                        groups.entry(person.home().area).or_default().push(idxs.len());
                        idxs.push(ChoiceIdx { pid: pid.clone(), hid: hid.clone(), seq: i, household: position });
                    }
                }
            }
            Ok(())
        })?;
        // one draw per task, made before the batches, so that a task keeps
        // its draw however the tasks are batched
        let uniforms = self.draws(&idxs);
        let mut batches: Vec<Vec<usize>> = Vec::new();
        for rows in groups.into_values() {
            match batches.last_mut() {
                Some(last) if last.len() + rows.len() <= batch_size => last.extend(rows),
                _ => batches.push(rows),
            }
        }
        let alternatives = choice_labels.len();
        let mut totals = vec![0.0; alternatives];
        let mut sampled = vec![0usize; idxs.len()];
        let workers = if self.builtin_sampling { self.choice_workers.max(1) } else { 1 };
        let evaluate =
            |positions: &Vec<usize>| self.evaluate_batch(population, &idxs, positions, &uniforms, alternatives);
        let results: Vec<Result<(Vec<usize>, Vec<f64>)>> = if workers == 1 || batches.len() == 1 {
            batches.iter().map(evaluate).collect()
        } else {
            use rayon::prelude::*;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .map_err(|e| PamError::InvalidValue(format!("could not start choice workers: {e}")))?;
            pool.install(|| batches.par_iter().map(evaluate).collect())
        };
        // accumulate in batch order, so results do not depend on timing
        for (positions, result) in batches.iter().zip(results) {
            let (batch_sampled, batch_totals) = result?;
            for (position, choice) in positions.iter().zip(batch_sampled) {
                sampled[*position] = choice;
            }
            for (t, b) in totals.iter_mut().zip(batch_totals) {
                *t += b;
            }
        }
        let selections = sampled.iter().map(|i| choice_labels[*i].clone()).collect();
        Ok(SelectionSet {
            choice_set: ChoiceSet { idxs, u_choices: Vec::new(), choice_labels },
            probabilities: Vec::new(),
            selections,
            batched_totals: Some(totals),
        })
    }

    /// Move prices so that the totals the model expects come to the totals wanted.
    ///
    /// Where the places to go to are limited (jobs, school places), a choice model left
    /// to itself sends too many to some and too few to others. A price for each
    /// destination and mode, added to the utility, corrects that: a pass works out the
    /// total expected for each (the sum of its probability over the activities in
    /// scope, times [`Balance::weight`]) and adds
    /// `ln((wanted + offset) / (expected + offset))` to its price. The choices are then
    /// forgotten, so the next pass, and the next use of the model, are made with the new
    /// prices. With one group of people and wanted totals that add up to the number of
    /// activities, one pass with no offset is exact; otherwise each pass comes closer.
    ///
    /// The prices are a measure of the model's travel data ([`Balance::price`]), which
    /// the utility must add for them to have any effect; this does not check that it
    /// does. Read them afterwards from [`ChoiceModel::od`]. What is returned is what each
    /// pass found before it moved them. The draws of each pass follow on from the model's
    /// generator, as they would for the same number of uses of the model.
    pub fn balance<P: Households + ?Sized>(&mut self, population: &P, balance: &Balance) -> Result<Vec<BalancePass>> {
        let v = self.od.var_index(&balance.price)?;
        let (nd, nm) = (self.od.labels.destination_zones.len(), self.od.labels.mode.len());
        if balance.targets.len() != nd * nm {
            return Err(PamError::InvalidValue(format!(
                "Balancing needs a total for each of {nd} destinations by {nm} modes, and was given {}",
                balance.targets.len()
            )));
        }
        let weight_is_right = balance.weight.is_finite() && balance.weight > 0.0;
        let offset_is_right = balance.offset.is_finite() && balance.offset >= 0.0;
        if !(weight_is_right && offset_is_right) {
            return Err(PamError::InvalidValue("A balance needs a weight above 0 and an offset of 0 or more".into()));
        }
        if balance.fixed.is_some_and(|(d, m)| d >= nd || m >= nm) {
            return Err(PamError::OutOfRange("The destination and mode whose price is fixed are not there".into()));
        }
        let mut passes = Vec::new();
        for _ in 0..balance.passes {
            let totals = self.selections(population)?.expected_choice_totals();
            let expected: Vec<f64> = totals.iter().map(|t| t * balance.weight).collect();
            let mut largest_change = 0.0f64;
            for m in 0..nm {
                let mut changes = Vec::with_capacity(nd);
                for d in 0..nd {
                    let wanted = balance.targets[d * nm + m] + balance.offset;
                    let found = expected[d * nm + m] + balance.offset;
                    let change = if wanted == found { 0.0 } else { (wanted / found).ln() };
                    if !change.is_finite() {
                        let (zone, mode) = (&self.od.labels.destination_zones[d], &self.od.labels.mode[m]);
                        return Err(PamError::InvalidValue(format!(
                            "Balancing '{zone}' by '{mode}': {wanted} wanted and {found} expected give no price"
                        )));
                    }
                    largest_change = largest_change.max(change.abs());
                    changes.push(change);
                }
                match self.od.form(v, m)? {
                    Form::ByDestination => {
                        let mut prices = self.od.by_destination(v, m)?.to_vec();
                        for (price, change) in prices.iter_mut().zip(&changes) {
                            *price += change;
                        }
                        self.od.set_by_destination(v, m, prices)?;
                    }
                    Form::Full => {
                        let mut prices = self.od.matrix(v, m)?;
                        for row in prices.chunks_mut(nd) {
                            for (price, change) in row.iter_mut().zip(&changes) {
                                *price += change;
                            }
                        }
                        self.od.set_matrix(v, m, prices)?;
                    }
                    _ => {
                        let (price, mode) = (&balance.price, &self.od.labels.mode[m]);
                        return Err(PamError::InvalidValue(format!(
                            "The prices '{price}' by '{mode}' have to be held in full or by destination to be moved"
                        )));
                    }
                }
            }
            if let Some((d, m)) = balance.fixed {
                self.od.set_destination(v, d, m, 0.0)?;
            }
            self.reset_selections();
            passes.push(BalancePass { expected, largest_change });
        }
        Ok(passes)
    }

    /// Apply the choice model to the population in scope.
    ///
    /// * `apply_location`: update the activity's location (zone).
    /// * `apply_mode`: update travel modes.
    /// * `once_per_agent`: apply the same selection to all of an agent's activities in scope.
    pub fn apply<P: Households + ?Sized>(
        &mut self,
        population: &mut P,
        apply_location: bool,
        apply_mode: bool,
        once_per_agent: bool,
        apply_mode_to: ApplyModeTo,
    ) -> Result<()> {
        self.selections(population)?;
        let selections = self.selections.as_ref().unwrap();
        let idxs = &selections.choice_set.idxs;
        let mut pid: Option<&str> = None;
        let mut destination = String::new();
        let mut trmode = String::new();
        let mut first = 0;
        while first < idxs.len() {
            // the tasks of a household come one after another, and it is changed once for them all
            let task = &idxs[first];
            let together = |idx: &&ChoiceIdx| idx.household == task.household && idx.hid == task.hid;
            let end = first + idxs[first..].iter().take_while(together).count();
            let position =
                position_of(population, task).map_err(|_| PamError::NotFound(format!("{}/{}", task.hid, task.pid)))?;
            population.change(position, &mut |hh: &mut Household| -> Result<()> {
                for (idx, selection) in idxs[first..end].iter().zip(&selections.selections[first..end]) {
                    if !(once_per_agent && pid == Some(idx.pid.as_str())) {
                        destination = selection.destination.clone();
                        trmode = selection.mode.clone();
                    }
                    pid = Some(idx.pid.as_str());
                    let person = hh
                        .people
                        .get_mut(&idx.pid)
                        .ok_or_else(|| PamError::NotFound(format!("{}/{}", idx.hid, idx.pid)))?;
                    let plan_idx = idx.seq * 2;
                    let Some(PlanComponent::Activity(act)) = person.plan.day.get_mut(plan_idx) else {
                        return Err(PamError::OutOfRange("Selection does not match an activity in the plan".into()));
                    };
                    if apply_location {
                        act.location.area = Some(destination.as_str().into());
                    }
                    if apply_mode && plan_idx > 0 {
                        match apply_mode_to {
                            ApplyModeTo::Chain => apply_mode_to_home_chain(&mut person.plan, plan_idx, &trmode),
                            ApplyModeTo::PreviousLeg => {
                                if let PlanComponent::Leg(l) = &mut person.plan.day[plan_idx - 1] {
                                    l.mode = Some(trmode.as_str().into());
                                }
                            }
                        }
                    }
                }
                Ok(())
            })?;
            first = end;
        }
        link_households(population)
    }
}

/// A multinomial logit choice model (MNL probabilities, weighted sampling).
pub struct ChoiceMNL;

impl ChoiceMNL {
    /// A multinomial logit model: probabilities from utilities by the logit formula, and one
    /// alternative drawn at random by those probabilities.
    #[allow(clippy::new_ret_no_self)]
    pub fn new<P: Households + ?Sized>(population: &mut P, od: OD, zones: &Zones) -> Result<ChoiceModel> {
        let mut model = ChoiceModel::new(population, od, zones)?;
        model.func_probabilities = Some(Box::new(calculate_mnl_probabilities));
        model.builtin_sampling = true;
        model.func_sampling =
            Some(Box::new(|w: &[f64], u: f64| sample_weighted_matrix(&[w.to_vec()], &[u]).map(|v| v[0]).unwrap_or(0)));
        Ok(model)
    }
}

/// NumPy `interp`: piecewise linear interpolation, clamped at the ends.
fn interp(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    let n = xp.len();
    if x <= xp[0] {
        return fp[0];
    }
    if x >= xp[n - 1] {
        return fp[n - 1];
    }
    let mut j = 0;
    while j + 1 < n && xp[j + 1] <= x {
        j += 1;
    }
    let slope = (fp[j + 1] - fp[j]) / (xp[j + 1] - xp[j]);
    slope * (x - xp[j]) + fp[j]
}

fn area_of(c: &PlanComponent) -> Result<String> {
    c.as_activity()
        .and_then(|a| a.location.area.map(|x| x.to_string()))
        .ok_or_else(|| PamError::InvalidValue("Trip chain activity has no zone (area)".into()))
}

/// Location choice for the discretionary (non-mandatory) activities of a
/// plan, for both anchored and non-anchored trip chains. Destinations depend
/// on the previous and next mandatory activity locations.
pub struct DiscretionaryTrips<'a> {
    plan: &'a mut Plan,
    od: &'a OD,
}

impl<'a> DiscretionaryTrips<'a> {
    /// A solver for the discretionary activities of `plan`, using the travel times and trip
    /// probabilities in `od`.
    pub fn new(plan: &'a mut Plan, od: &'a OD) -> Self {
        DiscretionaryTrips { plan, od }
    }

    /// Choose a discretionary location for each trip chain and update the plan.
    pub fn update_plan(&mut self, rng: &mut Random) -> Result<()> {
        for (start, end) in trip_chain_ranges(self.plan, &LONG_TERM_ACTIVITIES) {
            let mut chain: Vec<PlanComponent> = self.plan.day[start..=end].to_vec();
            let offset = convert_single_anchor_roundtrip(&mut chain);
            let act_names = get_act_names(&chain);
            if act_names.len() > 2 {
                update_chain(&mut chain, 0, self.od, rng)?;
            }
            // write back the components that belong to the plan
            for (k, c) in chain.into_iter().enumerate() {
                if k >= offset && k - offset <= end - start {
                    self.plan.day[start + k - offset] = c;
                }
            }
        }
        Ok(())
    }
}

fn check_chain(chain: &[PlanComponent]) -> Result<()> {
    if chain.len().is_multiple_of(2) {
        return Err(PamError::InvalidValue(
            "Trip chain must have an odd number of elements as it is a sequence of activities joined by trip legs"
                .into(),
        ));
    }
    if !chain.iter().skip(1).step_by(2).all(|c| c.is_leg()) {
        return Err(PamError::WrongKind("Each odd element in the trip chain should be a leg".into()));
    }
    if !chain.iter().step_by(2).all(|c| c.is_activity()) {
        return Err(PamError::WrongKind("Each even element in the trip chain should be an activity".into()));
    }
    Ok(())
}

fn update_chain(chain: &mut [PlanComponent], from: usize, od: &OD, rng: &mut Random) -> Result<()> {
    let sub = &chain[from..];
    check_chain(sub)?;
    let act_names = get_act_names(sub);
    if act_names.len() <= 2 {
        return Ok(());
    }
    let round = act_names[0] == act_names[act_names.len() - 1];
    let area = if round {
        DiscretionaryTripRound::new(sub, od)?.choose_destination(rng)?
    } else {
        DiscretionaryTripOD::new(sub, od)?.choose_destination(rng)?
    };
    if let PlanComponent::Activity(a) = &mut chain[from + 2] {
        a.location.area = Some(area.as_str().into());
    }
    if let PlanComponent::Leg(l) = &mut chain[from + 1] {
        l.end_location.area = Some(area.as_str().into());
    }
    if let PlanComponent::Leg(l) = &mut chain[from + 3] {
        l.start_location.area = Some(area.as_str().into());
    }
    update_chain(chain, from + 2, od, rng)
}

struct ChainInfo {
    anchor_zone_start: String,
    anchor_zone_end: String,
    trmode: String,
}

fn chain_info(chain: &[PlanComponent]) -> Result<ChainInfo> {
    check_chain(chain)?;
    Ok(ChainInfo {
        anchor_zone_start: area_of(&chain[0])?,
        anchor_zone_end: area_of(&chain[chain.len() - 1])?,
        trmode: chain
            .get(1)
            .and_then(|c| c.as_leg())
            .and_then(|l| l.mode.map(|m| m.to_string()))
            .ok_or_else(|| PamError::InvalidValue("Trip chain leg has no mode".into()))?,
    })
}

/// A discretionary activity on a round trip (anchored at one location):
/// the destination is chosen by a simple origin-destination probability.
pub struct DiscretionaryTripRound<'a> {
    info: ChainInfo,
    od: &'a OD,
}

impl<'a> DiscretionaryTripRound<'a> {
    /// A round trip from an anchor activity, out to one discretionary activity and back.
    /// `trip_chain` is the chain of components from one anchor to the next.
    pub fn new(trip_chain: &[PlanComponent], od: &'a OD) -> Result<Self> {
        Ok(DiscretionaryTripRound { info: chain_info(trip_chain)?, od })
    }
    /// Probability of each zone as the destination: the observed distribution of trips from the
    /// anchor's zone by the leg's mode (`od_probs`).
    pub fn destination_p(&self) -> Result<Vec<f64>> {
        let p = self.od.from_origin("od_probs", &self.info.anchor_zone_start, &self.info.trmode)?;
        let total: f64 = p.iter().sum();
        Ok(p.into_iter().map(|x| x / total).collect())
    }
    /// Draw a destination zone.
    pub fn choose_destination(&self, rng: &mut Random) -> Result<String> {
        let zone = sample_weighted(&self.destination_p()?, rng);
        Ok(self.od.labels.destination_zones[zone].clone())
    }
}

/// A discretionary activity between two anchors: the destination depends on
/// zone attraction, the leg time ratio and the diversion from the direct route.
pub struct DiscretionaryTripOD<'a> {
    info: ChainInfo,
    observed_leg_ratio: f64,
    od: &'a OD,
}

impl<'a> DiscretionaryTripOD<'a> {
    /// A discretionary activity between two different anchors. `trip_chain` is the chain of
    /// components from one anchor to the next.
    pub fn new(trip_chain: &[PlanComponent], od: &'a OD) -> Result<Self> {
        Ok(DiscretionaryTripOD {
            info: chain_info(trip_chain)?,
            observed_leg_ratio: get_first_leg_time_ratio(trip_chain),
            od,
        })
    }
    fn first_leg(&self) -> Result<Vec<f64>> {
        self.od.from_origin("time", &self.info.anchor_zone_start, &self.info.trmode)
    }
    fn second_leg(&self) -> Result<Vec<f64>> {
        self.od.to_destination("time", &self.info.anchor_zone_end, &self.info.trmode)
    }
    /// Ratio of first leg time to total time, for each candidate destination.
    pub fn leg_ratios(&self) -> Result<Vec<f64>> {
        Ok(self.first_leg()?.iter().zip(self.second_leg()?).map(|(a, b)| a / (a + b)).collect())
    }
    /// Share of the observed travel time spent on the first leg.
    pub fn observed_leg_ratio(&self) -> f64 {
        self.observed_leg_ratio
    }
    /// How well each candidate destination matches the observed split of travel time between the
    /// two legs.
    pub fn leg_ratio_p(&self) -> Result<Vec<f64>> {
        let obs = self.observed_leg_ratio;
        Ok(self.leg_ratios()?.iter().map(|r| interp(*r, &[0.0, obs, 1.0], &[0.0, 1.0, 0.0])).collect())
    }
    /// Travel time via each destination relative to the direct travel time.
    pub fn diversion_factors(&self) -> Result<Vec<f64>> {
        let direct =
            self.od.get("time", &self.info.anchor_zone_start, &self.info.anchor_zone_end, &self.info.trmode)?;
        Ok(self.first_leg()?.iter().zip(self.second_leg()?).map(|(a, b)| (a + b) / direct).collect())
    }
    /// Probability factor for the diversion; the maximum diversion considered
    /// is relaxed in steps (2.1, 4.5, 62) where no nearer option exists.
    pub fn diversion_p(&self) -> Result<Vec<f64>> {
        let factors = self.diversion_factors()?;
        let min = factors.iter().copied().fold(f64::INFINITY, |a, b| if b < a || b.is_nan() { b } else { a });
        let max_diversion = if min > 2.1 && min <= 4.5 {
            4.5
        } else if min > 4.5 {
            62.0
        } else {
            2.1
        };
        if min >= 1.0 {
            Ok(factors.iter().map(|d| interp(*d, &[1.0, max_diversion], &[1.0, 0.0])).collect())
        } else if min < 1.0 {
            Ok(vec![1.0; factors.len()])
        } else {
            Err(PamError::InvalidValue("Diversion factors are undefined (check OD travel times)".into()))
        }
    }
    /// How attractive each zone is as a destination, from the observed distribution of trips.
    pub fn attraction_p(&self) -> Result<Vec<f64>> {
        let probs: Vec<f64> = self
            .od
            .from_origin("od_probs", &self.info.anchor_zone_start, &self.info.trmode)?
            .into_iter()
            .map(|p| if p == 0.0 { SMALL_VALUE } else { p })
            .collect();
        let total: f64 = probs.iter().sum();
        Ok(probs.into_iter().map(|p| p / total).collect())
    }
    /// Destination probabilities from attraction, diversion and leg ratio.
    pub fn destination_p(&self) -> Result<Vec<f64>> {
        let (ratio, diversion, attraction) = (self.leg_ratio_p()?, self.diversion_p()?, self.attraction_p()?);
        let avail_from = self.od.from_origin("avail", &self.info.anchor_zone_start, &self.info.trmode)?;
        let avail_to = self.od.to_destination("avail", &self.info.anchor_zone_end, &self.info.trmode)?;
        let mut p: Vec<f64> = (0..ratio.len())
            .map(|i| (ratio[i] * diversion[i] * attraction[i] + avail_from[i] + avail_to[i]).exp())
            .collect();
        let mut total: f64 = p.iter().sum();
        if total == 0.0 {
            p.iter_mut().for_each(|x| {
                if *x == 0.0 {
                    *x = SMALL_VALUE
                }
            });
            total = p.iter().sum();
        }
        Ok(p.into_iter().map(|x| x / total).collect())
    }
    /// Draw a destination zone.
    pub fn choose_destination(&self, rng: &mut Random) -> Result<String> {
        let zone = sample_weighted(&self.destination_p()?, rng);
        Ok(self.od.labels.destination_zones[zone].clone())
    }
}
