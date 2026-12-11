//! A plan component: an activity or a leg.
use super::*;
use crate::location::Location;
use crate::time::{Delta, Time};

/// Either an activity or a leg.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanComponent {
    /// A stay at a place.
    Activity(Activity),
    /// A journey between two activities.
    Leg(Leg),
}

impl From<Activity> for PlanComponent {
    fn from(a: Activity) -> Self {
        PlanComponent::Activity(a)
    }
}
impl From<Leg> for PlanComponent {
    fn from(l: Leg) -> Self {
        PlanComponent::Leg(l)
    }
}

impl PlanComponent {
    /// True for an activity.
    pub fn is_activity(&self) -> bool {
        matches!(self, PlanComponent::Activity(_))
    }
    /// True for a leg.
    pub fn is_leg(&self) -> bool {
        matches!(self, PlanComponent::Leg(_))
    }
    /// The activity, if this is one.
    pub fn as_activity(&self) -> Option<&Activity> {
        match self {
            PlanComponent::Activity(a) => Some(a),
            _ => None,
        }
    }
    /// The activity, mutably, if this is one.
    pub fn as_activity_mut(&mut self) -> Option<&mut Activity> {
        match self {
            PlanComponent::Activity(a) => Some(a),
            _ => None,
        }
    }
    /// The leg, if this is one.
    pub fn as_leg(&self) -> Option<&Leg> {
        match self {
            PlanComponent::Leg(l) => Some(l),
            _ => None,
        }
    }
    /// The leg, mutably, if this is one.
    pub fn as_leg_mut(&mut self) -> Option<&mut Leg> {
        match self {
            PlanComponent::Leg(l) => Some(l),
            _ => None,
        }
    }
    /// Activity type; legs report `"travel"`.
    pub fn act(&self) -> &str {
        match self {
            PlanComponent::Activity(a) => a.act_str(),
            PlanComponent::Leg(_) => "travel",
        }
    }
    /// When the component starts.
    pub fn start_time(&self) -> Time {
        match self {
            PlanComponent::Activity(a) => a.start_time,
            PlanComponent::Leg(l) => l.start_time,
        }
    }
    /// When the component ends.
    pub fn end_time(&self) -> Time {
        match self {
            PlanComponent::Activity(a) => a.end_time,
            PlanComponent::Leg(l) => l.end_time,
        }
    }
    /// Set the start time.
    pub fn set_start_time(&mut self, t: Time) {
        match self {
            PlanComponent::Activity(a) => a.start_time = t,
            PlanComponent::Leg(l) => l.start_time = t,
        }
    }
    /// Set the end time.
    pub fn set_end_time(&mut self, t: Time) {
        match self {
            PlanComponent::Activity(a) => a.end_time = t,
            PlanComponent::Leg(l) => l.end_time = t,
        }
    }
    /// How long the component lasts.
    pub fn duration(&self) -> Delta {
        self.end_time() - self.start_time()
    }
    /// Duration in hours.
    pub fn hours(&self) -> f64 {
        self.duration().hours()
    }
    /// Set a new start time, keeping the duration. Returns the new end time.
    pub fn shift_start_time(&mut self, new_start: Time) -> Time {
        let d = self.duration();
        self.set_start_time(new_start);
        self.set_end_time(new_start + d);
        new_start + d
    }
    /// Set a new end time, keeping the duration. Returns the new start time.
    pub fn shift_end_time(&mut self, new_end: Time) -> Time {
        let d = self.duration();
        self.set_end_time(new_end);
        self.set_start_time(new_end - d);
        new_end - d
    }
    /// Set a new duration (and optionally start time). Returns the new end time.
    pub fn shift_duration(&mut self, new_duration: Delta, new_start: Option<Time>) -> Time {
        if let Some(s) = new_start {
            self.set_start_time(s);
        }
        let e = self.start_time() + new_duration;
        self.set_end_time(e);
        e
    }
    /// Location of an activity, or the end location of a leg.
    pub(super) fn location_or_end(&self) -> &Location {
        match self {
            PlanComponent::Activity(a) => &a.location,
            PlanComponent::Leg(l) => &l.end_location,
        }
    }
}

impl std::fmt::Display for PlanComponent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanComponent::Activity(a) => a.fmt(f),
            PlanComponent::Leg(l) => l.fmt(f),
        }
    }
}
