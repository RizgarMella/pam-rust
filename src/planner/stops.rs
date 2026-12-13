//! Stops on the way: where the activities between two fixed places are.
//!
//! A day has places that are fixed before anything else is chosen (home,
//! work, school: the anchors) and, between them, stops whose places follow
//! from where the person is coming from and going to: a shop on the way
//! home, a visit and back. [`StopChoice`] locates those stops, one after
//! another along each chain, each among all the zones with weights the
//! model's own formulas give.
//!
//! A rule is a condition and a list of weights. For each stop the first
//! rule whose condition holds is used:
//!
//! ```text
//! when:    activity.type == "shop" and mode == "car"
//! weights: od.attraction(from: previous.location.area, by: mode)
//!              * exp(-0.02 * od.time(from: previous.location.area, by: mode)
//!                    + od.open(to: anchor.location.area, by: last_mode))
//!          exp(-0.02 * od.time(from: previous.location.area, by: mode))
//! ```
//!
//! Each weight is a formula ([`formula`](super::formula)) that gives a
//! number for each zone. Beside what any formula can name, it can name
//! `start` (the activity the chain starts at), `previous` (the activity the
//! person comes from: that one, or the stop just located), `anchor` (the
//! activity the chain ends at), `mode` (of the leg to the stop), `last_mode`
//! (of the last leg, into the anchor) and `stop_number` (1 for the first
//! stop of the chain). The zone is drawn with the first weight in the list
//! that is above zero for some zone, so that a model can say what to
//! fall back on where its first choice rules everything out; if none is,
//! every zone is equally likely. How often each was used is reported.
//!
//! Nothing about the weights is built in: what attracts, what deters, and
//! whether the way back counts are all in the formulas. The stop takes the
//! zone drawn, and the legs either side follow.
use crate::activity::PlanComponent;
use crate::core::{Household, Households, Person};
use crate::error::{PamError, Result};
use crate::planner::expr::{Context, Expression, to_vector};
use crate::planner::od::OD;
use crate::planner::utils_planner::{convert_single_anchor_roundtrip, get_act_names, trip_chain_ranges};
use crate::planner::zones::Zones;
use crate::random::Random;
use crate::variables::LONG_TERM_ACTIVITIES;

/// A condition and the weights to draw a stop's zone with where it holds; see the [module](self).
#[derive(Debug, Clone)]
pub struct StopRule {
    /// Whether the rule is for this stop.
    pub when: Expression,
    /// A number for each zone; the first in the list that is above zero somewhere is used.
    pub weights: Vec<Expression>,
}

/// How the random numbers of a [`StopChoice`] are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopDraws {
    /// One generator across the population in its order: a person's draws depend on who
    /// comes before them.
    InOrder,
    /// A generator for each person, keyed by household and person
    /// ([`Random::keyed`]): a person's draws depend only on the seed and the person.
    ByPerson,
}

/// What a [`StopChoice`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StopReport {
    /// The stops located.
    pub located: usize,
    /// For each rule, the stops it was used for.
    pub by_rule: Vec<usize>,
    /// The stops located with the first weight of their rule, with the second, and so on.
    pub by_weight: Vec<usize>,
    /// The stops for which no weight was above zero anywhere, drawn with every zone equally likely.
    pub equally_likely: usize,
}

/// Locates the stops between anchors; see the [module](self).
pub struct StopChoice {
    /// The travel data the formulas read. Its origins and destinations are the same zones.
    pub od: OD,
    /// Zone data the formulas read, if any, in the order of the travel data's zones.
    pub zones: Option<Zones>,
    rules: Vec<StopRule>,
    anchors: Vec<String>,
}

impl StopChoice {
    /// A model with no rules yet, whose anchors are home, work, school and education.
    pub fn new(od: OD, zones: Option<&Zones>) -> Result<StopChoice> {
        if od.labels.origin_zones != od.labels.destination_zones {
            return Err(PamError::InvalidValue(
                "Stops are located among zones that are both origins and destinations: the two lists must be the same"
                    .into(),
            ));
        }
        let zones = zones.map(|z| z.loc(&od.labels.destination_zones)).transpose()?;
        Ok(StopChoice { od, zones, rules: Vec::new(), anchors: LONG_TERM_ACTIVITIES.map(String::from).to_vec() })
    }
    /// Add a rule: used for a stop where `when` holds and no earlier rule does.
    pub fn rule(&mut self, when: &str, weights: &[&str]) -> Result<&mut Self> {
        if weights.is_empty() {
            return Err(PamError::InvalidValue("A rule for stops needs at least one weight".into()));
        }
        let weights = weights.iter().map(|w| Expression::parse(w)).collect::<Result<Vec<_>>>()?;
        self.rules.push(StopRule { when: Expression::parse(when)?, weights });
        Ok(self)
    }
    /// The rules, in the order they are tried.
    pub fn rules(&self) -> &[StopRule] {
        &self.rules
    }
    /// The activity types that are fixed places, between which stops are located.
    pub fn set_anchors(&mut self, types: &[&str]) -> &mut Self {
        self.anchors = types.iter().map(|t| t.to_string()).collect();
        self
    }
    /// The travel data measures the rules read, in the order they first appear; `None` if
    /// that cannot be told from their text.
    pub fn od_measures(&self) -> Option<Vec<String>> {
        let mut all: Vec<String> = Vec::new();
        for rule in &self.rules {
            for expression in std::iter::once(&rule.when).chain(&rule.weights) {
                for measure in expression.od_measures()? {
                    if !all.contains(&measure) {
                        all.push(measure);
                    }
                }
            }
        }
        Some(all)
    }

    /// Locate every stop of the population, and say what was done.
    pub fn apply<P: Households + ?Sized>(&self, population: &mut P, seed: u64, draws: StopDraws) -> Result<StopReport> {
        match self.od_measures() {
            Some(measures) => self.od.require(&measures)?,
            None => self.od.require_all()?,
        }
        let mut report = self.nothing_yet();
        let mut in_order = Random::seeded(seed);
        population.each_mut(&mut |_: usize, household: &mut Household| -> Result<()> {
            let mut changed: Vec<(String, Vec<(usize, PlanComponent)>)> = Vec::new();
            let hh: &Household = household;
            for (pid, person) in &hh.people {
                let mut own = Random::keyed(seed, &format!("{}/{pid}", hh.hid));
                let rng = if draws == StopDraws::ByPerson { &mut own } else { &mut in_order };
                let located = self.locate(hh, person, rng, &mut report)?;
                if !located.is_empty() {
                    changed.push((pid.clone(), located));
                }
            }
            for (pid, located) in changed {
                if let Some(person) = household.people.get_mut(&pid) {
                    for (at, component) in located {
                        person.plan.day[at] = component;
                    }
                }
            }
            Ok(())
        })?;
        Ok(report)
    }

    /// A report of nothing, with a place for each rule and each weight.
    fn nothing_yet(&self) -> StopReport {
        let widest = self.rules.iter().map(|rule| rule.weights.len()).max().unwrap_or(0);
        StopReport { located: 0, by_rule: vec![0; self.rules.len()], by_weight: vec![0; widest], equally_likely: 0 }
    }

    /// As [`apply`](Self::apply) with draws by person, on `workers` threads. Each person
    /// draws from a generator of their own and nothing a person's stops depend on is
    /// changed by another's, so the result is that of one thread, whatever the number.
    /// Households are worked through in blocks, so the changes held at once are those of
    /// a block and not of the population.
    pub fn apply_on<P: Households + ?Sized>(
        &self,
        population: &mut P,
        seed: u64,
        workers: usize,
    ) -> Result<StopReport> {
        use rayon::prelude::*;
        if workers <= 1 {
            return self.apply(population, seed, StopDraws::ByPerson);
        }
        match self.od_measures() {
            Some(measures) => self.od.require(&measures)?,
            None => self.od.require_all()?,
        }
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .map_err(|e| PamError::InvalidValue(format!("could not start workers for stops: {e}")))?;
        type Changed = Vec<(String, Vec<(usize, PlanComponent)>)>;
        const BLOCK: usize = 4096;
        let mut report = self.nothing_yet();
        let count = population.count();
        let mut start = 0;
        while start < count {
            let end = (start + BLOCK).min(count);
            let found: Vec<Result<(Changed, StopReport)>> = {
                let shared: &P = population;
                pool.install(|| {
                    (start..end)
                        .into_par_iter()
                        .map(|position| {
                            let mut own = self.nothing_yet();
                            let mut changed: Changed = Vec::new();
                            if let Some(hh) = shared.at(position) {
                                for (pid, person) in &hh.people {
                                    let mut rng = Random::keyed(seed, &format!("{}/{pid}", hh.hid));
                                    let located = self.locate(&hh, person, &mut rng, &mut own)?;
                                    if !located.is_empty() {
                                        changed.push((pid.clone(), located));
                                    }
                                }
                            }
                            Ok((changed, own))
                        })
                        .collect()
                })
            };
            for (position, result) in (start..end).zip(found) {
                let (mut changed, own) = result?;
                report.located += own.located;
                report.equally_likely += own.equally_likely;
                report.by_rule.iter_mut().zip(&own.by_rule).for_each(|(all, n)| *all += n);
                report.by_weight.iter_mut().zip(&own.by_weight).for_each(|(all, n)| *all += n);
                if changed.is_empty() {
                    continue;
                }
                population.change(position, &mut |household: &mut Household| -> Result<()> {
                    for (pid, located) in changed.drain(..) {
                        if let Some(person) = household.people.get_mut(&pid) {
                            for (at, component) in located {
                                person.plan.day[at] = component;
                            }
                        }
                    }
                    Ok(())
                })?;
            }
            start = end;
        }
        Ok(report)
    }

    /// The components of a person's plan that change, with their positions in the plan.
    fn locate(
        &self,
        hh: &Household,
        person: &Person,
        rng: &mut Random,
        report: &mut StopReport,
    ) -> Result<Vec<(usize, PlanComponent)>> {
        let anchors: Vec<&str> = self.anchors.iter().map(String::as_str).collect();
        let mut out = Vec::new();
        for (start, end) in trip_chain_ranges(&person.plan, &anchors) {
            let mut chain: Vec<PlanComponent> = person.plan.day[start..=end].to_vec();
            // a chain with an anchor at one end only is read as out from it and back
            let offset = convert_single_anchor_roundtrip(&mut chain);
            if get_act_names(&chain).len() <= 2 {
                continue;
            }
            if chain.len().is_multiple_of(2) {
                return Err(PamError::InvalidValue(format!(
                    "Person '{}': a chain of stops is activities joined by legs, and this one is not",
                    person.pid
                )));
            }
            let mut from = 0;
            while from + 4 < chain.len() {
                let zone = self.choose(hh, person, &chain, from, rng, report)?;
                let area = Some(crate::Sym::from(self.od.labels.destination_zones[zone].as_str()));
                if let Some(activity) = chain[from + 2].as_activity_mut() {
                    activity.location.area = area;
                }
                if let Some(leg) = chain[from + 1].as_leg_mut() {
                    leg.end_location.area = area;
                }
                if let Some(leg) = chain[from + 3].as_leg_mut() {
                    leg.start_location.area = area;
                }
                from += 2;
            }
            for (k, component) in chain.into_iter().enumerate() {
                if k >= offset && k - offset <= end - start {
                    out.push((start + k - offset, component));
                }
            }
        }
        Ok(out)
    }

    /// The zone, as a position among the zones, for the stop two places on from `from`.
    fn choose(
        &self,
        hh: &Household,
        person: &Person,
        chain: &[PlanComponent],
        from: usize,
        rng: &mut Random,
        report: &mut StopReport,
    ) -> Result<usize> {
        let who = || format!("Person '{}'", person.pid);
        let wrong = || PamError::WrongKind(format!("{}: a chain of stops is activities joined by legs", who()));
        let previous = chain[from].as_activity().ok_or_else(wrong)?;
        let stop = chain[from + 2].as_activity().ok_or_else(wrong)?;
        let anchor = chain[chain.len() - 1].as_activity().ok_or_else(wrong)?;
        let mode_of = |at: usize| -> Result<&'static str> {
            let leg = chain[at].as_leg().ok_or_else(wrong)?;
            leg.mode.map(|m| m.as_str()).ok_or_else(|| PamError::InvalidValue(format!("{}: a leg has no mode", who())))
        };
        let ctx = Context {
            hh: Some(hh),
            person: Some(person),
            act: Some(stop),
            od: Some(&self.od),
            zones: self.zones.as_ref(),
            mode: Some(mode_of(from + 1)?),
            zone_columns: false,
            i: None,
            start: chain[0].as_activity(),
            previous: Some(previous),
            anchor: Some(anchor),
            last_mode: Some(mode_of(chain.len() - 2)?),
            stop_number: Some(from / 2 + 1),
        };
        let count = self.od.labels.destination_zones.len();
        for (r, rule) in self.rules.iter().enumerate() {
            if !rule.when.eval_bool(&ctx)? {
                continue;
            }
            report.located += 1;
            report.by_rule[r] += 1;
            for (w, weight) in rule.weights.iter().enumerate() {
                let values = to_vector(&weight.eval(&ctx)?, count, true)?;
                if values.len() != count || values.iter().any(|v| v.is_nan() || *v < 0.0) {
                    return Err(PamError::InvalidValue(format!(
                        "{}: a weight for a '{}' stop is not a number of zero or more for each zone",
                        who(),
                        stop.act_str()
                    )));
                }
                let total: f64 = values.iter().sum();
                if total > 0.0 && total.is_finite() {
                    report.by_weight[w] += 1;
                    return Ok(rng.weighted_index(&values));
                }
            }
            report.equally_likely += 1;
            return Ok(rng.index(count));
        }
        Err(PamError::NotFound(format!(
            "{}: no rule is for a '{}' stop reached by '{}'; a last rule with `true` would be for every stop left",
            who(),
            stop.act_str(),
            ctx.mode.unwrap_or("")
        )))
    }
}
