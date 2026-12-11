//! Random search over activity durations.
use crate::activity::Plan;
use crate::error::Result;
use crate::random::Random;
use crate::scoring::{PlanScorer, ScoringParams};
use crate::text::float_str;
use crate::time::Delta;
use crate::variables::END_OF_DAY;
use indexmap::IndexMap;

/// Randomly re-schedule a plan's activity durations, keeping improvements.
///
/// Stops after `patience` proposals, or once the last `horizon` improvements
/// changed the score by less than `sensitivity`. Returns the best plan and
/// the best score at each improving step.
pub fn reschedule(
    plan: &Plan,
    scorer: &dyn PlanScorer,
    config: &ScoringParams,
    horizon: usize,
    sensitivity: f64,
    patience: usize,
    rng: &mut Random,
) -> Result<(Plan, IndexMap<usize, f64>)> {
    let mut plan = plan.clone();
    let mut best_score = scorer.score_plan(&plan, config, None)?;
    let initial_score = best_score;
    let mut best_scores = IndexMap::new();
    best_scores.insert(0, best_score);
    let mut stopper = Stopper::new(horizon, sensitivity);
    let mut steps = 0;
    for n in 0..=patience {
        steps = n;
        let proposed = random_mutate_activity_durations(&plan, rng);
        let score = scorer.score_plan(&proposed, config, None)?;
        if score > best_score {
            best_scores.insert(n, score);
            best_score = score;
            plan = proposed;
            if stopper.stop(score) {
                break;
            }
        }
    }
    if best_score > initial_score {
        println!("Score improved from {} to {} in {steps} steps.", float_str(initial_score), float_str(best_score));
    } else {
        println!("Failed to improve score from initial {} in {steps} steps.", float_str(initial_score));
    }
    Ok((plan, best_scores))
}

/// A copy of the plan with random activity durations (leg durations kept).
pub fn random_mutate_activity_durations(plan: &Plan, rng: &mut Random) -> Plan {
    let mut allowance = 24.0 * 60.0 * 60.0;
    for leg in plan.legs() {
        allowance -= leg.duration().total_seconds();
    }
    let n_activities = plan.activities().count();
    let mut durations: Vec<Delta> =
        (0..n_activities).map(|_| Delta::from_secs((rng.unit() * allowance / n_activities as f64) as i64)).collect();
    let leg_durations: Vec<Delta> = plan.legs().map(|l| l.duration()).collect();
    let mut plan = plan.clone();
    if plan.is_empty() {
        return plan;
    }
    let mut time = plan.day[0].shift_duration(durations.remove(0), None);
    let mut idx = 1;
    for (activity_duration, leg_duration) in durations.into_iter().zip(leg_durations) {
        time = plan.day[idx].shift_duration(leg_duration, Some(time));
        time = plan.day[idx + 1].shift_duration(activity_duration, Some(time));
        idx += 2;
    }
    let n = plan.len();
    plan.day[n - 1].set_end_time(END_OF_DAY);
    plan
}

/// Early stopping rule for [`reschedule`].
pub struct Stopper {
    record: Vec<f64>,
    horizon: usize,
    sensitivity: f64,
}

impl Stopper {
    /// Stop once the score has changed by less than `sensitivity` over the last `horizon` scores.
    pub fn new(horizon: usize, sensitivity: f64) -> Self {
        Stopper { record: Vec::new(), horizon, sensitivity }
    }
    /// Record a score. Returns true if the search should stop.
    pub fn stop(&mut self, score: f64) -> bool {
        self.record.push(score);
        if self.record.len() > self.horizon {
            self.record.remove(0);
            if (self.record[self.record.len() - 1] - self.record[0]).abs() < self.sensitivity {
                return true;
            }
        }
        false
    }
}
