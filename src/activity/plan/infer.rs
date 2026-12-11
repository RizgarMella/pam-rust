//! Working out activity types and trip purposes from what a plan records.
use super::*;
use crate::activity::*;
use crate::location::Location;
use crate::sym::Sym;
use crate::variables::END_OF_DAY;
use indexmap::IndexMap;
use std::collections::BTreeSet;

impl Plan {
    /// Infer indices of activities at the target location.
    pub fn infer_activity_idxs(&self, target: &Location, default: bool) -> BTreeSet<usize> {
        let mut candidates = BTreeSet::new();
        let mut exclude = BTreeSet::new();
        for (idx, leg) in self.legs().enumerate() {
            let prev_act_idx = 2 * idx;
            let next_act_idx = prev_act_idx + 2;
            if leg.start_location == leg.end_location && leg.end_location == *target {
                if next_act_idx < self.day.len()
                    && self.closed_duration(prev_act_idx) > self.closed_duration(next_act_idx)
                {
                    exclude.insert(next_act_idx);
                } else {
                    exclude.insert(prev_act_idx);
                }
            }
        }
        for (idx, act) in self.activities().enumerate() {
            if act.location == *target && !exclude.contains(&(idx * 2)) {
                candidates.insert(idx * 2);
            }
        }
        if default && candidates.is_empty() {
            if self.closed() {
                return BTreeSet::from([0, self.day.len() - 1]);
            }
            return BTreeSet::from([0]);
        }
        candidates
    }

    /// Infer and set activity types from trip purposes.
    ///
    /// Works like a breadth first search starting from the inferred home
    /// activities: forward first (a diary is filled in forwards), giving
    /// each activity the purpose of the trip that reaches it, then to other
    /// activities at places already named, then backward for what is left.
    ///
    /// Activities are visited in a fixed order (sets of plan positions are
    /// kept sorted), so the same plan always gets the same labels. Where a
    /// person is at the same place several times in a day, that order
    /// decides which visit is taken for which activity.
    ///
    /// The steps, each of which only labels activities that have none yet:
    ///
    /// 1. activities at the home location are "home";
    /// 2. working forwards from each home activity, an activity takes the
    ///    purpose of the trip that arrives at it;
    /// 3. other activities at a location labelled in step 2 take the same
    ///    label, and the forward pass carries on from them;
    /// 4. anything left is labelled working backwards, from the purpose of
    ///    the trip that leaves it.
    pub fn infer_activities_from_tour_purpose(&mut self) {
        if self.day.is_empty() {
            return;
        }
        let key_str = |loc: &Location| -> String {
            match loc.loc {
                Some(p) => format!("\u{0}S{}", p.wkt()),
                None => loc.min_str().unwrap_or_default(),
            }
        };
        let key_raw = |loc: &Location| -> String {
            match loc.loc {
                Some(p) => format!("\u{0}P{}", p.wkt()),
                None => loc.min_str().unwrap_or_default(),
            }
        };
        let n = self.day.len();
        let home = self.home();
        let home_idxs = self.infer_activity_idxs(&home, true);
        for &idx in &home_idxs {
            self.act_at_mut(idx).act = Some("home".into());
        }
        // activities sit at the even positions; those not at home are still to be labelled
        let mut found = TourInference {
            area_map: IndexMap::new(),
            remaining: (0..n).step_by(2).filter(|i| !home_idxs.contains(i)).collect(),
            last_act: None,
        };

        // forward traverse
        let mut queue: Vec<usize> = home_idxs.iter().map(|i| i + 2).filter(|i| *i < n).collect();
        while let Some(idx) = queue.pop() {
            if self.act_at(idx).act.is_none() {
                let location = key_str(&self.act_at(idx).location);
                self.label_from_leg(idx, idx - 1, location, &mut found);
                if found.remaining.contains(&(idx + 2)) {
                    queue.push(idx + 2);
                }
            }
        }

        let mut queue: Vec<usize> = Vec::new();
        let snapshot: Vec<(String, String)> = found.area_map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (location, activity) in snapshot {
            let candidates = self.infer_activity_idxs(&Location::from_area(location), false);
            for &idx in &candidates {
                if found.remaining.contains(&(idx)) {
                    self.act_at_mut(idx).act = Some(Sym::new(&activity));
                    found.remaining.remove(&idx);
                    if found.remaining.contains(&(idx + 2)) {
                        queue.push(idx + 2);
                    }
                }
            }
        }
        while let Some(idx) = queue.pop() {
            if self.act_at(idx).act.is_none() {
                let location = key_raw(&self.act_at(idx).location);
                self.label_from_leg(idx, idx - 1, location, &mut found);
                if idx + 2 < n {
                    queue.push(idx + 2);
                }
            }
        }

        // backward traverse
        let mut queue: Vec<usize> = found.remaining.iter().copied().collect();
        while let Some(idx) = queue.pop() {
            if self.act_at(idx).act.is_none() {
                let location = key_raw(&self.act_at(idx).location);
                self.label_from_leg(idx, idx + 1, location, &mut found);
                if idx >= 2 {
                    queue.push(idx - 2);
                }
            }
        }
    }

    /// Set activity end times from the start time of the next component.
    pub fn finalise_activity_end_times(&mut self) {
        let n = self.day.len();
        if n > 1 {
            for seq in (0..n - 1).step_by(2) {
                let t = self.day[seq + 1].start_time();
                self.day[seq].set_end_time(t);
            }
        }
        if let Some(last) = self.day.last_mut() {
            last.set_end_time(END_OF_DAY);
        }
    }

    /// Set leg purposes to the destination activity, skipping pt interactions.
    pub fn set_leg_purposes(&mut self) {
        let n = self.day.len();
        for seq in 0..n {
            if !self.day[seq].is_leg() {
                continue;
            }
            let mut j = seq + 1;
            while j + 1 < n {
                let act = self.day[j].act().to_string();
                if act != "pt interaction" {
                    if let PlanComponent::Leg(l) = &mut self.day[seq] {
                        l.purp = Some(Sym::new(&act));
                    }
                    break;
                }
                j += 2;
            }
        }
    }

    /// Complete leg start and end locations from adjacent activities.
    pub fn autocomplete_matsim(&mut self) {
        self.autocomplete_range(0, self.day.len());
    }
}

/// What has been worked out so far while inferring activity types.
struct TourInference {
    /// The activity type given to each location so far.
    area_map: IndexMap<String, String>,
    /// Positions in the plan of activities still without a type.
    remaining: BTreeSet<usize>,
    /// The type given to the last activity labelled.
    last_act: Option<String>,
}

impl Plan {
    /// Give the activity at `idx` the purpose of the leg at `leg_idx`. If
    /// that repeats the last label given, and the activity's location already
    /// has a label, the location's label is used instead.
    fn label_from_leg(&mut self, idx: usize, leg_idx: usize, location: String, found: &mut TourInference) {
        let mut act = self.day[leg_idx].as_leg().and_then(|l| l.purp).map(|p| p.to_lowercase()).unwrap_or_default();
        if Some(&act) == found.last_act.as_ref()
            && let Some(mapped) = found.area_map.get(&location)
        {
            act = mapped.clone();
        }
        self.act_at_mut(idx).act = Some(Sym::new(&act));
        found.remaining.remove(&idx);
        found.last_act = Some(act.clone());
        found.area_map.insert(location, act);
    }
}
