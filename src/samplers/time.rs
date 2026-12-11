//! Time jitter for plans.
use crate::activity::Plan;
use crate::error::{PamError, Result};
use crate::random::Random;
use crate::time::Delta;
use crate::variables::END_OF_DAY;

/// Apply time jitter to activity durations in a plan; leg durations are kept.
///
/// Activities are jittered in sequence order, each by at most `jitter`,
/// keeping durations of at least `min_duration`.
pub fn apply_jitter_to_plan(plan: &mut Plan, jitter: Delta, min_duration: Delta, rng: &mut Random) -> Result<()> {
    if plan.len() == 1 {
        return Ok(());
    }
    for i in (0..plan.len().saturating_sub(1)).step_by(2) {
        jitter_activity(plan, i, jitter, min_duration, rng)?;
    }
    Ok(())
}

/// Jitter the duration of the activity at index `i`. Later components are
/// shifted, and later activity durations changed equally to keep a 24hr plan.
pub fn jitter_activity(plan: &mut Plan, i: usize, jitter: Delta, min_duration: Delta, rng: &mut Random) -> Result<()> {
    if !plan.day[i].is_activity() {
        return Err(PamError::InvalidInput("Expected type of Activity for act, not Leg".into()));
    }
    let n = plan.len();
    let (act_start, act_end) = (plan.day[i].start_time(), plan.day[i].end_time());
    let prev_duration = plan.day[i].duration();
    let tail = (n - i) as f64 / 2.0;
    let min_end = (act_start + min_duration).max(act_end - jitter);
    let last_end = plan.day[n - 1].end_time();
    // time that must be left after this activity: the later legs as they
    // are, and the minimum duration for each later activity
    let mut reserved = Delta::ZERO;
    for j in (i + 1..n).step_by(2) {
        reserved += plan.day[j].duration();
    }
    for _ in (i + 2..n).step_by(2) {
        reserved += min_duration;
    }
    let max_end = (last_end - reserved).min(act_end + jitter);
    let jitter_range = (max_end - min_end).seconds().max(1);
    let jitter = Delta::from_secs(rng.below(jitter_range as u64) as i64);
    let new_duration = min_end - act_start + jitter;
    let change = (new_duration - prev_duration).div_f64(tail);
    let mut time = plan.day[i].shift_duration(new_duration, None);
    time = plan.day[i + 1].shift_start_time(time);
    for j in (i + 2..n - 1).step_by(2) {
        plan.day[j].shift_start_time(time);
        let d = plan.day[j].duration() - change;
        time = plan.day[j].shift_duration(d, None);
        time = plan.day[j + 1].shift_start_time(time);
    }
    plan.day[n - 1].shift_start_time(time);
    plan.day[n - 1].set_end_time(END_OF_DAY);
    Ok(())
}
