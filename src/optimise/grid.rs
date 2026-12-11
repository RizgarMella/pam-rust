//! Grid search over activity end times.
use crate::activity::Plan;
use crate::error::Result;
use crate::scoring::{PlanScorer, ScoringParams};
use crate::text::float_str;
use crate::time::Delta;
use crate::variables::START_OF_DAY;

struct Recorder {
    best_plan: Plan,
    best_score: f64,
}

impl Recorder {
    fn update(&mut self, score: f64, plan: &Plan) {
        if score >= self.best_score {
            self.best_score = score;
            self.best_plan = plan.clone();
        }
    }
}

/// Grid search for the best scoring schedule of a plan, moving leg departure
/// times in steps of `step` seconds (leg durations are kept).
/// Returns the best plan and its score.
pub fn grid_search(plan: &Plan, scorer: &dyn PlanScorer, config: &ScoringParams, step: i64) -> Result<(Plan, f64)> {
    let mut plan = plan.clone();
    let initial_score = scorer.score_plan(&plan, config, None)?;
    let mut recorder = Recorder { best_plan: plan.clone(), best_score: initial_score };
    traverse(scorer, config, &mut plan, step, 0, 0, &mut recorder)?;
    if recorder.best_score > initial_score {
        println!(
            "Score improved from {} to {} using step size {step}s.",
            float_str(initial_score),
            float_str(recorder.best_score)
        );
    } else {
        println!("Failed to improve score from initial {} using step size {step}s.", float_str(initial_score));
    }
    Ok((recorder.best_plan, recorder.best_score))
}

fn traverse(
    scorer: &dyn PlanScorer,
    config: &ScoringParams,
    plan: &mut Plan,
    step: i64,
    earliest: i64,
    leg_index: usize,
    recorder: &mut Recorder,
) -> Result<()> {
    if leg_index * 2 + 2 >= plan.len() {
        recorder.update(scorer.score_plan(plan, config, None)?, plan);
        return Ok(());
    }
    let latest_start = latest_start_time(plan, leg_index);
    let mut e = earliest;
    while e < latest_start + step {
        let end = START_OF_DAY + Delta::from_secs(e);
        plan.day[leg_index * 2].set_end_time(end);
        let leg_end = plan.day[leg_index * 2 + 1].shift_start_time(end);
        plan.day[leg_index * 2 + 1].set_end_time(leg_end);
        plan.day[leg_index * 2 + 2].set_start_time(leg_end);
        let mut copy = plan.clone();
        traverse(scorer, config, &mut copy, step, e + step, leg_index + 1, recorder)?;
        e += step;
    }
    Ok(())
}

fn latest_start_time(plan: &Plan, leg_index: usize) -> i64 {
    let mut allowance = 24 * 60 * 60;
    for c in plan.day.iter().skip(leg_index * 2 + 1).step_by(2) {
        allowance -= c.duration().seconds();
    }
    allowance
}
