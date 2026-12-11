//! Changing a plan: removing, moving and reshaping its activities.
use super::*;
use crate::activity::*;
use crate::error::{PamError, Result};
use crate::location::Location;
use crate::sym::Sym;
use crate::time::Delta;
use crate::variables::{END_OF_DAY, START_OF_DAY};
use indexmap::IndexMap;

impl Plan {
    /// Remove the activity at `seq` (adjacent legs are not removed). Returns
    /// the adjusted indices of the previous and subsequent activities.
    ///
    /// The plan must be a proper sequence (activities joined by legs,
    /// starting and ending with an activity) and `seq` must be an activity;
    /// otherwise an error is returned and the plan is left alone.
    pub fn remove_activity(&mut self, seq: usize) -> Result<(Option<usize>, Option<usize>)> {
        self.check_activity_at(seq)?;
        Ok(self.remove_activity_unchecked(seq))
    }

    /// Check the plan is a proper sequence with an activity at `seq`.
    pub(super) fn check_activity_at(&self, seq: usize) -> Result<()> {
        if !self.valid_sequence() {
            return Err(PamError::SequenceValidation(
                "plan must be activities joined by legs, starting and ending with an activity".into(),
            ));
        }
        if !self.day.get(seq).is_some_and(|c| c.is_activity()) {
            return Err(PamError::OutOfRange(format!("no activity at plan position {seq}")));
        }
        Ok(())
    }

    pub(super) fn remove_activity_unchecked(&mut self, seq: usize) -> (Option<usize>, Option<usize>) {
        let n = self.day.len();
        if seq == 0 && seq == n - 1 {
            self.day.remove(0);
            return (None, None);
        }
        if (seq == 0 || seq == n - 1) && self.closed() {
            self.day.remove(0);
            self.day.pop();
            if self.day.len() == 1 {
                return (None, None);
            }
            return (Some(self.day.len() - 2), Some(1));
        }
        if seq == 0 {
            self.day.remove(seq);
            return (None, Some(1));
        }
        if seq == n - 1 {
            self.day.remove(seq);
            return (Some(self.day.len() - 2), None);
        }
        self.day.remove(seq);
        (Some(seq - 2), Some(seq + 1))
    }

    /// Change an activity's location (and associated legs, which switch to `new_mode`).
    pub fn move_activity(&mut self, seq: usize, default: &MoveTarget, new_mode: &str) -> Result<()> {
        self.check_activity_at(seq)?;
        let new_location = match default {
            MoveTarget::Home => self.home(),
            MoveTarget::Location(l) => l.clone(),
        };
        self.act_at_mut(seq).location = new_location.clone();
        if seq != 0 {
            if let PlanComponent::Leg(l) = &mut self.day[seq - 1] {
                l.end_location = new_location.clone();
            }
            self.mode_shift(seq - 1, new_mode, None, false);
        }
        if seq != self.day.len() - 1 {
            if let PlanComponent::Leg(l) = &mut self.day[seq + 1] {
                l.start_location = new_location;
            }
            self.mode_shift(seq + 1, new_mode, None, false);
        }
        Ok(())
    }

    /// Fill a plan after an activity has been removed, between the remaining
    /// previous (`idx_start`) and subsequent (`idx_end`) activities.
    pub fn fill_plan(&mut self, idx_start: Option<usize>, idx_end: Option<usize>) -> Result<()> {
        let (s, e) = match (idx_start, idx_end) {
            (None, None) => {
                self.stay_at_home();
                return Ok(());
            }
            (None, Some(e)) => {
                self.day.remove(0);
                self.expand(e - 1);
                return Ok(());
            }
            (Some(s), None) => {
                self.day.pop();
                self.expand(s);
                return Ok(());
            }
            (Some(s), Some(e)) => (s, e),
        };
        if s >= self.day.len() || e >= self.day.len() {
            return Err(PamError::OutOfRange(format!(
                "plan positions {s} and {e} are not both in a plan of {}",
                self.day.len()
            )));
        }
        if s == e {
            if self.position_of("home", Search::Last).is_none() {
                return Err(PamError::InvalidValue("Require home activity".into()));
            }
            self.stay_at_home();
            return Ok(());
        }
        if self.day[s] == self.day[e] {
            if e < s {
                self.combine_wrapped_activities(s, e);
            } else {
                self.combine_matching_activities(s, e);
            }
            return Ok(());
        }
        if e < s {
            self.day.remove(0);
            self.day.pop();
            match self.position_of("home", Search::Last) {
                None => self.stay_at_home(),
                Some(pivot) => self.expand(pivot),
            }
            return Ok(());
        }
        self.join_activities(s, e);
        Ok(())
    }

    /// Fill plan by expanding a pivot activity.
    pub fn expand(&mut self, pivot_idx: usize) {
        let mut new_time = START_OF_DAY;
        for part in &mut self.day[..=pivot_idx] {
            new_time = part.shift_start_time(new_time);
        }
        let mut new_time = END_OF_DAY;
        for part in self.day[pivot_idx + 1..].iter_mut().rev() {
            new_time = part.shift_end_time(new_time);
        }
        self.day[pivot_idx].set_end_time(new_time);
    }

    /// Join two activities with a single leg, then expand the last home activity.
    pub fn join_activities(&mut self, idx_start: usize, idx_end: usize) {
        let (end_location, purp) = match &self.day[idx_end - 1] {
            PlanComponent::Leg(l) => (l.end_location.clone(), l.purp),
            PlanComponent::Activity(a) => (a.location.clone(), None),
        };
        if let PlanComponent::Leg(l) = &mut self.day[idx_start + 1] {
            l.end_location = end_location;
            l.purp = purp;
        }
        self.day.remove(idx_end - 1);
        match self.position_of("home", Search::Last) {
            None => self.stay_at_home(),
            Some(pivot) => self.expand(pivot),
        }
    }

    /// Merge two matching activities either side of a removed one (home, shop, home with the shop
    /// removed): the first is extended to the end of the second, and the legs between go.
    pub fn combine_matching_activities(&mut self, idx_start: usize, idx_end: usize) {
        let t = self.day[idx_end].end_time();
        self.day[idx_start].set_end_time(t);
        self.day.remove(idx_end);
        self.day.remove(idx_end - 1);
        self.day.remove(idx_start + 1);
    }

    /// As [`Plan::combine_matching_activities`] where the matching pair is the last and first
    /// activity of the day.
    pub fn combine_wrapped_activities(&mut self, idx_start: usize, idx_end: usize) {
        self.day[idx_start].set_end_time(END_OF_DAY);
        self.day[idx_end].set_start_time(START_OF_DAY);
        self.day.remove(idx_start + 1);
        self.day.remove(idx_end - 1);
    }

    /// Replace the plan with a single activity at home lasting the whole day.
    pub fn stay_at_home(&mut self) {
        let home = self.home();
        self.day = vec![PlanComponent::Activity(Activity {
            seq: Some(1),
            act: Some("home".into()),
            location: Location { loc: None, link: None, area: home.area },
            start_time: START_OF_DAY,
            end_time: END_OF_DAY,
            freq: None,
            selected: 0,
        })];
    }

    /// Total duration of "home" activities.
    pub fn get_home_duration(&self) -> Delta {
        self.day.iter().filter(|c| c.act() == "home").fold(Delta::ZERO, |a, c| a + c.duration())
    }

    /// Change the mode of a leg and of all legs in the same tour.
    ///
    /// With `update_duration`, leg durations are scaled by the ratio of mode
    /// speeds (kph) and home activities are adjusted to fit the 24 hour day.
    pub fn mode_shift(
        &mut self,
        seq: usize,
        new_mode: &str,
        mode_speed: Option<&IndexMap<String, f64>>,
        update_duration: bool,
    ) {
        assert!(self.day[seq].is_leg());
        let default_speeds = default_mode_speeds();
        let mode_speed = mode_speed.unwrap_or(&default_speeds);
        let tour = self.leg_tour_indices(seq).unwrap_or_default();
        for s in 0..self.day.len() {
            if !self.day[s].is_leg() || s == 0 || s + 1 >= self.day.len() {
                continue;
            }
            for t in &tour {
                // the tour refers to live activities, which may shift as durations change
                let matches = |plan: &Plan, i: usize| -> bool {
                    i == *t
                        || match (plan.day[i].as_activity(), plan.day[*t].as_activity()) {
                            (Some(a), Some(b)) => a.is_exact(b),
                            _ => false,
                        }
                };
                if matches(self, s - 1) || matches(self, s + 1) {
                    let mut shift = Delta::ZERO;
                    if let PlanComponent::Leg(l) = &mut self.day[s] {
                        if update_duration {
                            let old = mode_speed.get(l.mode_str()).copied().unwrap_or(f64::NAN);
                            let new = mode_speed.get(new_mode).copied().unwrap_or(f64::NAN);
                            shift = l.duration().mul_f64(old / new) - l.duration();
                        }
                        l.mode = Some(Sym::new(new_mode));
                    }
                    if update_duration {
                        self.change_duration(s, shift);
                    }
                }
            }
        }
        if update_duration {
            let home_duration = self.get_home_duration();
            let overrun = self.day[self.day.len() - 1].end_time() - END_OF_DAY;
            let factor = overrun.0 as f64 / home_duration.0 as f64;
            for s in 0..self.day.len() {
                if self.day[s].act() == "home" {
                    let shift = self.day[s].duration().mul_f64(-factor);
                    // round to whole seconds (half to even)
                    let secs = round_half_even_f(shift.0 as f64 / 1e6);
                    self.change_duration(s, Delta::from_secs(secs));
                }
            }
            if let Some(last) = self.day.last_mut()
                && last.end_time() != END_OF_DAY
            {
                last.set_end_time(END_OF_DAY);
            }
        }
    }

    /// Change the duration of a component and shift all later components.
    pub fn change_duration(&mut self, seq: usize, shift: Delta) {
        let e = self.day[seq].end_time() + shift;
        self.day[seq].set_end_time(e);
        for idx in seq + 1..self.day.len() {
            let s = self.day[idx].start_time();
            self.day[idx].shift_start_time(s + shift);
        }
    }
}

fn round_half_even_f(x: f64) -> i64 {
    let f = x.floor();
    let diff = x - f;
    // above the half way point, or exactly on it with an odd whole part
    if diff > 0.5 || (diff == 0.5 && (f as i64) % 2 != 0) { f as i64 + 1 } else { f as i64 }
}
