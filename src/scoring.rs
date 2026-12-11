//! Plan scoring (MATSim Charypar-Nagel utility function).
use crate::activity::{Activity, Leg, PT_INTERACTION, Plan, PlanComponent};
use crate::core::Person;
use crate::error::{PamError, Result};
use crate::time::{Delta, Time};
use crate::variables::TRANSIT_MODES;
use indexmap::IndexMap;

/// Scoring parameters for an activity type or a mode.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComponentParams {
    // activity parameters (MATSim times, `hh:mm:ss`)
    /// Activity: the duration at which the activity is neither rushed nor dragging (`hh:mm:ss`).
    /// The score grows with the logarithm of the time spent relative to this.
    pub typical_duration: Option<String>,
    /// Activity: time before which being there earns nothing (and counts as waiting).
    pub opening_time: Option<String>,
    /// Activity: time after which being there earns nothing.
    pub closing_time: Option<String>,
    /// Activity: arriving after this is penalised as late.
    pub latest_start_time: Option<String>,
    /// Activity: leaving before this is penalised as early.
    pub earliest_end_time: Option<String>,
    /// Activity: staying less than this is penalised.
    pub minimal_duration: Option<String>,
    // mode parameters
    /// Mode: utility of using the mode for a leg at all (usually negative).
    pub constant: Option<f64>,
    /// Mode: money cost of using the mode on a day, such as a share of owning a car.
    pub daily_monetary_constant: Option<f64>,
    /// Mode: utility of using the mode on a day.
    pub daily_utility_constant: Option<f64>,
    /// Mode: utility per metre travelled.
    pub marginal_utility_of_distance: Option<f64>,
    /// Mode: utility per hour of travel (usually negative).
    pub marginal_utility_of_travelling: Option<f64>,
    /// Mode: money cost per metre travelled.
    pub monetary_distance_rate: Option<f64>,
}

/// Scoring configuration for one subpopulation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScoringParams {
    /// Marginal utility of money (`mUM`).
    pub m_um: Option<f64>,
    /// Utility of each change between public transport services within a trip
    /// (`utilityOfLineSwitch`).
    pub utility_of_line_switch: Option<f64>,
    /// Utility per hour of doing an activity at its typical duration (`performing`).
    pub performing: Option<f64>,
    /// Utility per hour of waiting for an activity to open (`waiting`).
    pub waiting: Option<f64>,
    /// Utility per hour of waiting to board public transport (`waitingPt`).
    pub waiting_pt: Option<f64>,
    /// Utility per hour of arriving late (`lateArrival`).
    pub late_arrival: Option<f64>,
    /// Utility per hour of leaving early or staying too short a time (`earlyDeparture`).
    pub early_departure: Option<f64>,
    /// Parameters by activity type or mode name.
    pub components: IndexMap<String, ComponentParams>,
}

/// Scoring configuration by subpopulation.
pub type ScoringConfig = IndexMap<String, ScoringParams>;

fn truthy(x: Option<f64>) -> Option<f64> {
    x.filter(|v| *v != 0.0)
}

impl ScoringParams {
    /// Parse from JSON using MATSim parameter names, e.g.
    /// `{"mUM": 10, "performing": 6, "work": {"typicalDuration": "08:00:00"}, "car": {"constant": -10}}`.
    pub fn from_json(v: &serde_json::Value) -> Result<ScoringParams> {
        let obj = v.as_object().ok_or_else(|| PamError::WrongKind("Scoring config must be an object".into()))?;
        let mut p = ScoringParams::default();
        for (k, v) in obj {
            match (k.as_str(), v) {
                ("mUM", n) if n.is_number() => p.m_um = n.as_f64(),
                ("utilityOfLineSwitch", n) if n.is_number() => p.utility_of_line_switch = n.as_f64(),
                ("performing", n) if n.is_number() => p.performing = n.as_f64(),
                ("waiting", n) if n.is_number() => p.waiting = n.as_f64(),
                ("waitingPt", n) if n.is_number() => p.waiting_pt = n.as_f64(),
                ("lateArrival", n) if n.is_number() => p.late_arrival = n.as_f64(),
                ("earlyDeparture", n) if n.is_number() => p.early_departure = n.as_f64(),
                (name, serde_json::Value::Object(o)) => {
                    let s = |key: &str| o.get(key).and_then(|x| x.as_str()).map(|x| x.to_string());
                    let f = |key: &str| o.get(key).and_then(|x| x.as_f64());
                    p.components.insert(
                        name.to_string(),
                        ComponentParams {
                            typical_duration: s("typicalDuration"),
                            opening_time: s("openingTime"),
                            closing_time: s("closingTime"),
                            latest_start_time: s("latestStartTime"),
                            earliest_end_time: s("earliestEndTime"),
                            minimal_duration: s("minimalDuration"),
                            constant: f("constant"),
                            daily_monetary_constant: f("dailyMonetaryConstant"),
                            daily_utility_constant: f("dailyUtilityConstant"),
                            marginal_utility_of_distance: f("marginalUtilityOfDistance"),
                            marginal_utility_of_travelling: f("marginalUtilityOfTravelling"),
                            monetary_distance_rate: f("monetaryDistanceRate"),
                        },
                    );
                }
                (other, _) => return Err(PamError::NotFound(format!("Unrecognised scoring parameter '{other}'"))),
            }
        }
        Ok(p)
    }

    fn component(&self, name: &str) -> Result<&ComponentParams> {
        self.components.get(name).ok_or_else(|| PamError::NotFound(format!("'{name}'")))
    }
    fn m_um(&self) -> f64 {
        self.m_um.unwrap_or(1.0)
    }
}

/// Parse a scoring config (`{subpopulation: params}`) from JSON.
pub fn scoring_config_from_json(v: &serde_json::Value) -> Result<ScoringConfig> {
    let obj = v.as_object().ok_or_else(|| PamError::WrongKind("Scoring config must be an object".into()))?;
    obj.iter().map(|(k, v)| Ok((k.clone(), ScoringParams::from_json(v)?))).collect()
}

/// An example configuration, with typical values.
pub fn example_config() -> ScoringConfig {
    let json = serde_json::json!({
        "default": {
            "mUM": 10, "utilityOfLineSwitch": -1, "performing": 6, "waiting": -0, "waitingPt": -1,
            "lateArrival": -18, "earlyDeparture": -10,
            "work": {"typicalDuration": "08:00:00", "openingTime": "06:00:00", "closingTime": "20:00:00",
                     "latestStartTime": "09:30:00", "earliestEndTime": "16:00:00", "minimalDuration": "01:00:00"},
            "home": {"typicalDuration": "12:00:00", "minimalDuration": "05:00:00"},
            "shop": {"typicalDuration": "00:30:00", "openingTime": "06:00:00", "closingTime": "20:00:00"},
            "car": {"constant": -10, "dailyMonetaryConstant": -1, "dailyUtilityConstant": -1,
                    "marginalUtilityOfDistance": -0.001, "marginalUtilityOfTravelling": -1,
                    "monetaryDistanceRate": -0.0001},
            "walk": {"constant": -20}
        }
    });
    scoring_config_from_json(&json).expect("valid example config")
}

/// Anything that can score a plan (used by the optimisers).
pub trait PlanScorer {
    /// The score of a plan under the given parameters. `plan_cost` is a monetary cost of the whole
    /// plan, if any.
    fn score_plan(&self, plan: &Plan, cnfg: &ScoringParams, plan_cost: Option<f64>) -> Result<f64>;
}

fn hours(d: Delta) -> f64 {
    d.0 as f64 / Delta::from_hours(1).0 as f64
}

fn is_pt_interaction(a: &Activity) -> bool {
    PT_INTERACTION.contains(&a.act_str())
}

/// Charypar-Nagel plan scorer.
#[derive(Debug, Clone)]
pub struct CharyparNagelPlanScorer {
    /// Scoring parameters by subpopulation.
    pub cnfg: ScoringConfig,
}

impl CharyparNagelPlanScorer {
    /// A scorer with the given parameters for each subpopulation.
    pub fn new(cnfg: ScoringConfig) -> Self {
        CharyparNagelPlanScorer { cnfg }
    }

    /// Score a person's plan using the config of their subpopulation
    /// (the person attribute named by `key`).
    pub fn score_person(&self, person: &Person, key: &str, plan_costs: Option<f64>) -> Result<f64> {
        let subpop = person.attributes.get(key).ok_or_else(|| PamError::NotFound(format!("'{key}'")))?.to_text();
        let cnfg = self.cnfg.get(&subpop).ok_or_else(|| PamError::NotFound(format!("'{subpop}'")))?;
        self.score_plan(&person.plan, cnfg, plan_costs)
    }

    /// Utility of money spent over the day: the cost times the marginal utility of money.
    pub fn score_plan_monetary_cost(&self, plan_cost: Option<f64>, cnfg: &ScoringParams) -> f64 {
        match plan_cost {
            Some(c) => cnfg.m_um() * c,
            None => 0.0,
        }
    }

    /// Daily cost of the modes used: each mode used at least once contributes its daily constants
    /// once.
    pub fn score_plan_daily(&self, plan: &Plan, cnfg: &ScoringParams) -> Result<f64> {
        let mut total = 0.0;
        for mode in plan.mode_classes() {
            total += self.score_day_mode_use(&mode, cnfg)?;
        }
        Ok(total)
    }

    /// Daily utility of using one mode: its daily utility constant plus its daily money cost as
    /// utility.
    pub fn score_day_mode_use(&self, mode: &str, cnfg: &ScoringParams) -> Result<f64> {
        let c = cnfg.component(mode)?;
        Ok(c.daily_utility_constant.unwrap_or(0.0) + c.daily_monetary_constant.unwrap_or(0.0) * cnfg.m_um())
    }

    /// Score of all activities. If the day starts and ends with the same activity type, those two
    /// are scored as one activity running through midnight. Public transport interaction stops are
    /// not scored.
    pub fn score_plan_activities(&self, plan: &Plan, cnfg: &ScoringParams) -> Result<f64> {
        let activities: Vec<&Activity> = plan.activities().collect();
        if activities.is_empty() {
            return Ok(0.0);
        }
        if activities.len() == 1 {
            return self.score_activity(activities[0], cnfg);
        }
        let first = activities[0];
        let last = activities[activities.len() - 1];
        let mut score = 0.0;
        if first.act != last.act {
            // first and last activity differ, so they are not wrapped
            for act in &activities {
                if !is_pt_interaction(act) {
                    score += self.score_activity(act, cnfg)?;
                }
            }
            Ok(score)
        } else {
            let wrapped = Activity {
                act: first.act,
                start_time: last.start_time,
                end_time: first.end_time + Delta::from_hours(24),
                ..Default::default()
            };
            for act in &activities[1..activities.len() - 1] {
                if !is_pt_interaction(act) {
                    score += self.score_activity(act, cnfg)?;
                }
            }
            Ok(self.score_activity(&wrapped, cnfg)? + score)
        }
    }

    /// Score of one activity: time spent, less penalties for waiting, arriving late and leaving
    /// early.
    pub fn score_activity(&self, activity: &Activity, cnfg: &ScoringParams) -> Result<f64> {
        let parts = [
            self.duration_score(activity, cnfg)?,
            self.waiting_score(activity, cnfg)?,
            self.late_arrival_score(activity, cnfg)?,
            self.early_departure_score(activity, cnfg)?,
        ];
        Ok(parts.iter().fold(0.0, |a, b| a + b))
    }

    /// Score of all legs, plus the cost of changes between public transport services.
    pub fn score_plan_legs(&self, plan: &Plan, cnfg: &ScoringParams) -> Result<f64> {
        let mut legs = 0.0;
        for leg in plan.legs() {
            legs += self.score_leg(leg, cnfg)?;
        }
        Ok(self.score_pt_interchanges(plan, cnfg) + legs)
    }

    /// Utility of line switches: each transit leg after the first in a trip.
    pub fn score_pt_interchanges(&self, plan: &Plan, cnfg: &ScoringParams) -> f64 {
        let Some(utility) = truthy(cnfg.utility_of_line_switch) else { return 0.0 };
        let mut transits = 0i64;
        let mut in_transit = 0i64;
        for c in &plan.day {
            match c {
                PlanComponent::Activity(a) => {
                    if !is_pt_interaction(a) {
                        if in_transit > 0 {
                            in_transit -= 1;
                        }
                        transits += in_transit;
                        in_transit = 0;
                    }
                }
                PlanComponent::Leg(l) => {
                    if TRANSIT_MODES.contains(&l.mode_str()) {
                        in_transit += 1;
                    }
                }
            }
        }
        transits as f64 * utility
    }

    /// Score of one leg: waiting to board, the mode constant, time and distance.
    pub fn score_leg(&self, leg: &Leg, cnfg: &ScoringParams) -> Result<f64> {
        let parts = [
            self.pt_waiting_time_score(leg, cnfg),
            self.mode_constant_score(leg, cnfg)?,
            self.travel_time_score(leg, cnfg)?,
            self.travel_distance_score(leg, cnfg)?,
        ];
        Ok(parts.iter().fold(0.0, |a, b| a + b))
    }

    /// Utility of the time spent on an activity. Only time within opening hours counts. At the
    /// typical duration the score is `performing x typical`; it grows with the logarithm of the
    /// duration, and below a small fraction of the typical duration it falls away in a straight
    /// line.
    pub fn duration_score(&self, activity: &Activity, cnfg: &ScoringParams) -> Result<f64> {
        let prio = 1.0;
        let performing = cnfg.performing.ok_or_else(|| PamError::NotFound("'performing'".into()))?;
        let c = cnfg.component(activity.act_str())?;
        let typical = c.typical_duration.as_ref().ok_or_else(|| PamError::NotFound("'typicalDuration'".into()))?;
        let typical_dur = Delta::parse_matsim(typical)?.hours();
        let mut actual_start = activity.start_time;
        if let Some(o) = &c.opening_time {
            let opening = Time::parse_matsim(o)?;
            if opening.time_of_day() > activity.start_time.time_of_day() {
                actual_start = opening;
            }
        }
        let mut actual_end = activity.end_time;
        if let Some(cl) = &c.closing_time {
            let closing = Time::parse_matsim(cl)?;
            if closing.time_of_day() < activity.end_time.time_of_day() {
                actual_end = closing;
            }
        }
        let duration = if actual_end < actual_start { 0.0 } else { hours(actual_end - actual_start) };
        if duration < typical_dur / std::f64::consts::E {
            return Ok((duration * std::f64::consts::E - typical_dur) * performing);
        }
        Ok(performing * typical_dur * ((duration / typical_dur).ln() + (1.0 / prio)))
    }

    /// Penalty for arriving before opening time: the wait times the `waiting` rate.
    pub fn waiting_score(&self, activity: &Activity, cnfg: &ScoringParams) -> Result<f64> {
        let Some(waiting) = truthy(cnfg.waiting) else { return Ok(0.0) };
        let c = cnfg.component(activity.act_str())?;
        let Some(o) = &c.opening_time else { return Ok(0.0) };
        let opening = Time::parse_matsim(o)?;
        if activity.start_time.time_of_day() < opening.time_of_day() {
            return Ok(waiting * hours(opening - activity.start_time));
        }
        Ok(0.0)
    }

    /// Penalty for starting after the latest start time.
    pub fn late_arrival_score(&self, activity: &Activity, cnfg: &ScoringParams) -> Result<f64> {
        let c = cnfg.component(activity.act_str())?;
        if let (Some(t), Some(late)) = (&c.latest_start_time, truthy(cnfg.late_arrival)) {
            let latest = Time::parse_matsim(t)?;
            if activity.start_time.time_of_day() > latest.time_of_day() {
                return Ok(late * hours(activity.start_time - latest));
            }
        }
        Ok(0.0)
    }

    /// Penalty for ending before the earliest end time.
    pub fn early_departure_score(&self, activity: &Activity, cnfg: &ScoringParams) -> Result<f64> {
        let c = cnfg.component(activity.act_str())?;
        if let (Some(t), Some(early)) = (&c.earliest_end_time, truthy(cnfg.early_departure)) {
            let earliest = Time::parse_matsim(t)?;
            if activity.end_time.time_of_day() < earliest.time_of_day() {
                return Ok(early * hours(earliest - activity.end_time));
            }
        }
        Ok(0.0)
    }

    /// Penalty for staying less than the minimal duration.
    pub fn too_short_score(&self, activity: &Activity, cnfg: &ScoringParams) -> Result<f64> {
        let c = cnfg.component(activity.act_str())?;
        if let (Some(t), Some(early)) = (&c.minimal_duration, truthy(cnfg.early_departure)) {
            let minimal = Delta::parse_matsim(t)?.hours();
            if activity.hours() < minimal {
                return Ok(early * (minimal - activity.hours()));
            }
        }
        Ok(0.0)
    }

    /// Penalty for time between the start of a transit leg and boarding the vehicle.
    pub fn pt_waiting_time_score(&self, leg: &Leg, cnfg: &ScoringParams) -> f64 {
        if let (Some(w), Some(boarding)) = (truthy(cnfg.waiting_pt), leg.boarding_time()) {
            let waiting = hours(boarding - leg.start_time);
            if waiting > 0.0 {
                return w * waiting;
            }
        }
        0.0
    }

    /// The mode's constant.
    pub fn mode_constant_score(&self, leg: &Leg, cnfg: &ScoringParams) -> Result<f64> {
        Ok(cnfg.component(leg.mode_str())?.constant.unwrap_or(0.0))
    }

    /// Utility of the time spent travelling (less any time already counted as waiting to board).
    pub fn travel_time_score(&self, leg: &Leg, cnfg: &ScoringParams) -> Result<f64> {
        let mut duration = leg.hours();
        if let (Some(_), Some(boarding)) = (truthy(cnfg.waiting_pt), leg.boarding_time()) {
            duration -= hours(boarding - leg.start_time);
        }
        Ok(duration * cnfg.component(leg.mode_str())?.marginal_utility_of_travelling.unwrap_or(0.0))
    }

    /// Utility of the distance travelled: the mode's utility per metre plus its money cost per
    /// metre as utility. Needs a recorded distance or point locations.
    pub fn travel_distance_score(&self, leg: &Leg, cnfg: &ScoringParams) -> Result<f64> {
        let c = cnfg.component(leg.mode_str())?;
        let distance = leg.distance().ok_or_else(|| {
            PamError::InvalidValue("Leg distance unknown: requires a recorded distance or point locations".into())
        })?;
        Ok(distance
            * (c.marginal_utility_of_distance.unwrap_or(0.0) + cnfg.m_um() * c.monetary_distance_rate.unwrap_or(0.0)))
    }

    /// Print a breakdown of a person's plan score.
    pub fn print_summary(&self, person: &Person, subpopulation: &str) -> Result<()> {
        use crate::text::float_str as f;
        let subpop =
            person.attributes.get(subpopulation).ok_or_else(|| PamError::NotFound(format!("'{subpopulation}'")))?;
        let config = self.cnfg.get(&subpop.to_text()).ok_or_else(|| PamError::NotFound(subpop.to_text()))?;
        println!("Total plan score: {}", f(self.score_person(person, subpopulation, None)?));
        println!("Total activities score: {}", f(self.score_plan_activities(&person.plan, config)?));
        println!("Total legs score: {}", f(self.score_plan_legs(&person.plan, config)?));
        println!("Pt interchanges score: {}", f(self.score_pt_interchanges(&person.plan, config)));
        println!("Day score: {}", f(self.score_plan_daily(&person.plan, config)?));
        println!();
        for (i, component) in person.plan.day.iter().enumerate() {
            match component {
                PlanComponent::Activity(a) => {
                    println!();
                    println!("({i}) Activity: {}", a.act_str());
                    println!("\tDuration: {}", a.duration().to_text());
                    if is_pt_interaction(a) {
                        continue;
                    }
                    println!("\tScore: {}", f(self.score_activity(a, config)?));
                    println!("\tDuration_score: {}", f(self.duration_score(a, config)?));
                    println!("\tWaiting_score: {}", f(self.waiting_score(a, config)?));
                    println!("\tLate_arrival_score: {}", f(self.late_arrival_score(a, config)?));
                    println!("\tEarly_departure_score: {}", f(self.early_departure_score(a, config)?));
                    println!("\tToo_short_score: {}", f(self.too_short_score(a, config)?));
                }
                PlanComponent::Leg(l) => {
                    println!();
                    println!("({i}) Leg: {}", l.mode_str());
                    println!(
                        "\tDistance: {} Duration: {}",
                        l.distance().map(f).unwrap_or_else(|| "None".into()),
                        l.duration().to_text()
                    );
                    println!("\tScore: {}", f(self.score_leg(l, config)?));
                    println!("\tPt_waiting_time_score: {}", f(self.pt_waiting_time_score(l, config)));
                    println!("\tConstant: {}", f(self.mode_constant_score(l, config)?));
                    println!("\tTravel_time_score: {}", f(self.travel_time_score(l, config)?));
                    println!("\tTravel_distance_score: {}", f(self.travel_distance_score(l, config)?));
                }
            }
        }
        Ok(())
    }
}

impl PlanScorer for CharyparNagelPlanScorer {
    /// Score a plan: activities + legs + monetary cost + daily mode constants.
    fn score_plan(&self, plan: &Plan, cnfg: &ScoringParams, plan_cost: Option<f64>) -> Result<f64> {
        Ok(self.score_plan_activities(plan, cnfg)?
            + self.score_plan_legs(plan, cnfg)?
            + self.score_plan_monetary_cost(plan_cost, cnfg)
            + self.score_plan_daily(plan, cnfg)?)
    }
}
