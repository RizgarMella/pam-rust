//! Checking a plan and repairing its times and locations.
use super::*;
use crate::activity::*;
use crate::error::{PamError, Result};
use crate::time::Delta;
use crate::variables::{END_OF_DAY, START_OF_DAY};

impl Plan {
    // ---- validation ----

    /// True if the plan is activities joined by legs, starting and ending with an activity.
    pub fn valid_sequence(&self) -> bool {
        if self.day.is_empty() || !self.day[0].is_activity() {
            return false;
        }
        for (i, c) in self.day.iter().enumerate() {
            if i % 2 == 1 {
                if !c.is_leg() {
                    return false;
                }
            } else if !c.is_activity() {
                return false;
            }
        }
        self.day.last().is_some_and(|c| c.is_activity())
    }

    /// True if the day starts at 00:00.
    pub fn valid_start_of_day_time(&self) -> bool {
        self.day.first().is_some_and(|c| c.start_time() == START_OF_DAY)
    }

    /// True if every component starts when the one before it ends.
    pub fn valid_time_sequence(&self) -> bool {
        self.day.windows(2).all(|w| w[0].end_time() == w[1].start_time())
    }

    /// True if the day ends at 24:00.
    pub fn valid_end_of_day_time(&self) -> bool {
        self.day.last().is_some_and(|c| c.end_time() == END_OF_DAY)
    }

    /// True if every leg starts and ends where its neighbouring activities are.
    pub fn valid_locations(&self) -> bool {
        for i in 1..self.day.len() {
            match (&self.day[i], &self.day[i - 1]) {
                (PlanComponent::Activity(a), PlanComponent::Leg(prev)) => {
                    if a.location != prev.end_location {
                        return false;
                    }
                }
                (PlanComponent::Leg(l), PlanComponent::Activity(prev)) => {
                    if l.start_location != prev.location {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }

    /// Check sequence, time and location consistency.
    pub fn is_valid(&self) -> bool {
        self.valid_sequence() && self.valid_time_sequence() && self.valid_locations()
    }

    /// Check sequence, times and locations; the error says which failed.
    pub fn validate(&self) -> Result<()> {
        self.validate_sequence()?;
        self.validate_times()?;
        self.validate_locations()
    }

    /// Error unless the plan is a proper sequence (see [`Plan::valid_sequence`]).
    pub fn validate_sequence(&self) -> Result<()> {
        if !self.valid_sequence() {
            return Err(PamError::SequenceValidation(String::new()));
        }
        Ok(())
    }

    /// Error unless times are consistent.
    pub fn validate_times(&self) -> Result<()> {
        if !self.valid_time_sequence() {
            return Err(PamError::InvalidTimeSequence("Plan activity and trips times are not consistent".into()));
        }
        Ok(())
    }

    /// Error unless locations are consistent.
    pub fn validate_locations(&self) -> Result<()> {
        if !self.valid_locations() {
            return Err(PamError::LocationsValidation(String::new()));
        }
        Ok(())
    }

    /// Position of the first or last component of the given type.
    pub fn position_of(&self, target: &str, search: Search) -> Option<usize> {
        let mut it = self.day.iter().enumerate().filter(|(_, c)| c.act().to_lowercase() == target).map(|(i, _)| i);
        match search {
            Search::First => it.next(),
            Search::Last => it.next_back(),
        }
    }

    // ---- fixing ----

    /// Repair a plan: optionally crop it to 24 hours, make times follow on, and make leg ends match
    /// their activities.
    pub fn fix(&mut self, crop: bool, times: bool, locations: bool) {
        if crop {
            self.crop();
        }
        if times {
            self.fix_time_consistency();
        }
        if locations {
            self.fix_location_consistency();
        }
    }

    /// Crop a plan to the end of the day. Components starting after the end
    /// of day are removed and a trailing leg is dropped.
    pub fn crop(&mut self) {
        // crop plan beyond end of day
        for idx in (0..self.day.len()).rev() {
            if self.day[idx].start_time() > END_OF_DAY {
                self.day.truncate(idx);
            } else {
                break;
            }
        }
        // crop plan that is out of sequence
        for idx in 1..self.day.len() {
            if self.day[idx].start_time() < self.day[idx - 1].end_time() {
                self.day.truncate(idx);
                break;
            }
            if self.day[idx].start_time() > self.day[idx].end_time() {
                self.day.truncate(idx + 1);
                break;
            }
        }
        // deal with last component
        if matches!(self.day.last(), Some(PlanComponent::Leg(_))) {
            self.day.pop();
        }
        if let Some(last) = self.day.last_mut() {
            last.set_end_time(END_OF_DAY);
        }
    }

    /// Force each component to start when the previous one ends.
    pub fn fix_time_consistency(&mut self) {
        for i in 0..self.day.len().saturating_sub(1) {
            let t = self.day[i].end_time();
            self.day[i + 1].set_start_time(t);
        }
    }

    /// Force leg locations to match adjacent activities.
    pub fn fix_location_consistency(&mut self) {
        self.autocomplete_range(1, self.day.len().saturating_sub(1));
    }

    pub(super) fn autocomplete_range(&mut self, from: usize, to: usize) {
        for i in from..to {
            if !self.day[i].is_leg() || i == 0 || i + 1 >= self.day.len() {
                continue;
            }
            let start = self.day[i - 1].location_or_end().clone();
            let end = match &self.day[i + 1] {
                PlanComponent::Activity(a) => a.location.clone(),
                PlanComponent::Leg(l) => l.start_location.clone(),
            };
            if let PlanComponent::Leg(l) = &mut self.day[i] {
                l.start_location = start;
                l.end_location = end;
            }
        }
    }

    /// Duration of the component at `idx`; for closed plans the first and
    /// last durations are combined.
    pub fn closed_duration(&self, idx: usize) -> Delta {
        if self.closed() && (idx == 0 || idx == self.day.len() - 1) {
            return self.day[0].duration() + self.day[self.day.len() - 1].duration();
        }
        self.day[idx].duration()
    }
}
