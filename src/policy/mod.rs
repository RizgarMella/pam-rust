//! Policies: probabilistic modifications of activity plans.
//!
//! A policy combines a *modifier* (what to change), a *probability* (how
//! likely) and optionally an attribute *filter* (who is eligible), applied
//! at household, person or activity level.
pub mod filters;
pub mod modifiers;
pub mod policies;
pub mod probability_samplers;

pub use filters::{How, PersonAttributeFilter};
pub use modifiers::{Modifier, MoveActivityTourToHomeLocation, ReduceSharedActivity, RemoveActivity};
pub use policies::{
    ActivityPolicy, HouseholdPolicy, HouseholdQuarantined, MovePersonActivitiesToHome, PersonPolicy, PersonStayAtHome,
    Policy, ReduceSharedHouseholdActivities, RemoveHouseholdActivities, RemoveIndividualActivities,
    RemovePersonActivities, apply_policies,
};
pub use probability_samplers::SamplingProbability;
