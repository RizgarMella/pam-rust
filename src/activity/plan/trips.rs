//! Trips, tours and public transport simplification.
use super::*;
use crate::activity::*;
use crate::sym::{StrMap, Sym};
use indexmap::IndexMap;
use std::collections::BTreeSet;

impl Plan {
    /// Remove pt interaction activities, merging the associated legs into a
    /// single leg with the dominant (longest total distance) mode.
    pub fn simplify_pt_trips(&mut self) {
        self.simplify_pt_trips_ignoring(&PT_INTERACTION)
    }

    /// Merge the legs of each public transport trip into one, keeping the main mode. Legs are
    /// joined across activities of the `ignore` types (by default the `pt interaction` stops).
    pub fn simplify_pt_trips_ignoring(&mut self, ignore: &[&str]) {
        if self.activity_classes().iter().any(|a| ignore.contains(&a.as_str())) {
            self.day = self.tripify(ignore);
        }
    }

    pub(super) fn collect_trips(&self, ignore: &[&str], include_activities: bool) -> Vec<PlanComponent> {
        let mut out = Vec::new();
        let Some(first) = self.day.first() else { return out };
        let mut seq = 0i32;
        let mut modes: IndexMap<Sym, f64> = IndexMap::new();
        let mut start_location = first.location_or_end().clone();
        let mut start_time = first.end_time();
        let mut distance = 0.0;
        let mut attributes = StrMap::new();
        let skip = if include_activities { 0 } else { 1 };
        for component in self.day.iter().skip(skip) {
            match component {
                PlanComponent::Leg(leg) => {
                    let d = leg.distance().unwrap_or(0.0);
                    *modes.entry(leg.mode.unwrap_or_else(|| Sym::new(""))).or_insert(0.0) += d;
                    distance += d;
                    attributes = leg.attributes.clone();
                }
                PlanComponent::Activity(act) => {
                    if !ignore.contains(&act.act_str()) {
                        if !modes.is_empty() {
                            // dominant mode: first maximum in insertion order
                            let mut best: Option<(&Sym, f64)> = None;
                            for (m, d) in &modes {
                                if best.is_none_or(|(_, bd)| *d > bd) {
                                    best = Some((m, *d));
                                }
                            }
                            out.push(PlanComponent::Leg(Leg {
                                seq: Some(seq),
                                mode: best.map(|(m, _)| *m),
                                start_location: start_location.clone(),
                                end_location: act.location.clone(),
                                start_time,
                                end_time: act.start_time,
                                recorded_distance: Some(distance),
                                purp: act.act,
                                attributes: attributes.clone(),
                                ..Default::default()
                            }));
                        }
                        if include_activities {
                            out.push(component.clone());
                        }
                        modes.clear();
                        start_location = act.location.clone();
                        start_time = act.end_time;
                        distance = 0.0;
                        seq += 1;
                    }
                }
            }
        }
        out
    }

    /// Plan components with pt interactions removed (see [`Plan::simplify_pt_trips`]).
    pub fn tripify(&self, ignore: &[&str]) -> Vec<PlanComponent> {
        self.collect_trips(ignore, true)
    }

    /// Trips of the plan: multi-leg trips are merged to the dominant mode.
    pub fn trips(&self) -> Vec<Trip> {
        self.trips_ignoring(&PT_INTERACTION)
    }

    /// The day as trips: all the legs between two real activities count as one, by the mode
    /// covering the greatest distance. Activities of the `ignore` types do not end a trip.
    pub fn trips_ignoring(&self, ignore: &[&str]) -> Vec<Trip> {
        self.collect_trips(ignore, false)
            .into_iter()
            .filter_map(|c| match c {
                PlanComponent::Leg(l) => Some(l),
                _ => None,
            })
            .collect()
    }

    /// Trips as lists of their legs.
    pub fn trip_legs(&self, ignore: &[&str]) -> Vec<Vec<&Leg>> {
        let mut out = Vec::new();
        let mut legs = Vec::new();
        for component in self.day.iter().skip(1) {
            match component {
                PlanComponent::Leg(l) => legs.push(l),
                PlanComponent::Activity(a) => {
                    if !ignore.contains(&a.act_str()) {
                        out.push(std::mem::take(&mut legs));
                    }
                }
            }
        }
        out
    }

    /// The distinct activity types in the plan.
    pub fn activity_classes(&self) -> BTreeSet<String> {
        self.activities().map(|a| a.act_str().to_string()).collect()
    }

    /// The distinct modes in the plan.
    pub fn mode_classes(&self) -> BTreeSet<String> {
        self.legs().map(|l| l.mode_str().to_string()).collect()
    }

    /// True if the plan starts and ends at the same facility (type and location).
    pub fn closed(&self) -> bool {
        match (self.day.first(), self.day.last()) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    /// Type of the first activity.
    pub fn first(&self) -> Option<&str> {
        self.day.first().map(|c| c.act())
    }

    /// Type of the last activity.
    pub fn last(&self) -> Option<&str> {
        self.day.last().map(|c| c.act())
    }

    /// True if the plan starts and ends at home.
    pub fn home_based(&self) -> bool {
        self.first().is_some_and(|a| a.to_lowercase() == "home")
    }

    /// Activities grouped into tours separated by "home" activities.
    pub fn activity_tours(&self) -> Vec<Vec<Activity>> {
        let mut tours = Vec::new();
        let mut tour: Vec<Activity> = Vec::new();
        for act in self.activities() {
            if act.act_str() == "home" {
                if !tour.is_empty() {
                    tours.push(std::mem::take(&mut tour));
                }
            } else {
                tour.push(act.clone());
            }
        }
        if !tour.is_empty() {
            tours.push(tour);
        }
        tours
    }

    /// Indices of the activities in each tour (see [`Plan::activity_tours`]).
    pub(super) fn activity_tour_indices(&self) -> Vec<Vec<usize>> {
        let mut tours = Vec::new();
        let mut tour: Vec<usize> = Vec::new();
        for (i, c) in self.day.iter().enumerate() {
            if let PlanComponent::Activity(act) = c {
                if act.act_str() == "home" {
                    if !tour.is_empty() {
                        tours.push(std::mem::take(&mut tour));
                    }
                } else {
                    tour.push(i);
                }
            }
        }
        if !tour.is_empty() {
            tours.push(tour);
        }
        tours
    }

    pub(super) fn leg_tour_indices(&self, seq: usize) -> Option<Vec<usize>> {
        let act_from = seq.checked_sub(1).and_then(|i| self.day.get(i)).and_then(|c| c.as_activity());
        let act_to = self.day.get(seq + 1).and_then(|c| c.as_activity());
        for tour in self.activity_tour_indices() {
            for t in &tour {
                let tour_act = self.day[*t].as_activity().unwrap();
                if Some(*t) == seq.checked_sub(1)
                    || *t == seq + 1
                    || act_from.is_some_and(|a| a.is_exact(tour_act))
                    || act_to.is_some_and(|a| a.is_exact(tour_act))
                {
                    return Some(tour);
                }
            }
        }
        None
    }

    /// The tour (activities between home activities) a leg belongs to.
    pub fn get_leg_tour(&self, seq: usize) -> Option<Vec<Activity>> {
        assert!(self.day[seq].is_leg());
        self.leg_tour_indices(seq)
            .map(|tour| tour.into_iter().map(|i| self.day[i].as_activity().unwrap().clone()).collect())
    }
}
