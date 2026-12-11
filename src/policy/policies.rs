//! Policies and their application to populations.
use super::filters::PersonAttributeFilter;
use super::modifiers::{Modifier, MoveActivityTourToHomeLocation, ReduceSharedActivity, RemoveActivity, Target};
use super::probability_samplers::SamplingProbability;
use crate::core::{Household, Population};
use crate::error::{PamError, Result};
use crate::random::Random;

/// A policy that can be applied to a household.
pub trait Policy: Send + Sync {
    /// Apply the policy to a household, which may or may not be changed depending on the policy's
    /// probabilities.
    fn apply_to(&self, household: &mut Household, rng: &mut Random) -> Result<()>;
}

/// One probability, or several whose product is used.
pub enum Probabilities {
    /// One probability.
    One(SamplingProbability),
    /// Several probabilities, multiplied together to give the chance that the policy applies.
    Many(Vec<SamplingProbability>),
}

impl From<f64> for Probabilities {
    fn from(p: f64) -> Self {
        Probabilities::One(SamplingProbability::Simple(p))
    }
}
impl From<SamplingProbability> for Probabilities {
    fn from(p: SamplingProbability) -> Self {
        Probabilities::One(p)
    }
}
impl From<Vec<SamplingProbability>> for Probabilities {
    fn from(p: Vec<SamplingProbability>) -> Self {
        Probabilities::Many(p)
    }
}

impl Probabilities {
    fn items(&self) -> Vec<&SamplingProbability> {
        match self {
            Probabilities::One(p) => vec![p],
            Probabilities::Many(v) => v.iter().collect(),
        }
    }
    fn verify(self, no_household: bool, no_person: bool) -> Result<Self> {
        for p in self.items() {
            if let SamplingProbability::Simple(x) = p
                && !(*x > 0.0 && *x <= 1.0)
            {
                return Err(PamError::InvalidValue(format!("Probability must satisfy 0 < probability <= 1, not {x}")));
            }
            if (no_household && p.is_household_level()) || (no_person && p.is_person_level()) {
                return Err(PamError::WrongKind(
                    "Probability level is not accepted. Check your policy's application level.".into(),
                ));
            }
        }
        Ok(self)
    }
}

/// Policy applied at household level. Accepts all levels of probability.
pub struct HouseholdPolicy {
    /// What is done to a selected household.
    pub modifier: Box<dyn Modifier>,
    /// How likely a household is to be selected.
    pub probability: Probabilities,
    /// Restricts the policy to people with given attributes.
    pub attribute_filter: PersonAttributeFilter,
}

impl HouseholdPolicy {
    /// A policy that selects whole households. `probability` is a single number or a list of
    /// samplers; the filter defaults to everyone.
    pub fn new(
        modifier: impl Modifier + 'static,
        probability: impl Into<Probabilities>,
        attribute_filter: Option<PersonAttributeFilter>,
    ) -> Result<Self> {
        Ok(HouseholdPolicy {
            modifier: Box::new(modifier),
            probability: probability.into().verify(false, false)?,
            attribute_filter: attribute_filter.unwrap_or_default(),
        })
    }
}

impl Policy for HouseholdPolicy {
    fn apply_to(&self, household: &mut Household, rng: &mut Random) -> Result<()> {
        if !self.attribute_filter.household_satisfies_conditions(household) {
            return Ok(());
        }
        let apply = match &self.probability {
            Probabilities::Many(probs) => {
                let mut p = 1.0;
                for prob in probs {
                    p *= prob.p_household(household)?;
                }
                rng.unit() < p
            }
            Probabilities::One(prob) => prob.sample_household(household, rng)?,
        };
        if apply {
            self.modifier.apply_to(household, &Target::Household, rng)?;
        }
        Ok(())
    }
}

/// Policy applied at person level. Accepts all but household level probabilities.
pub struct PersonPolicy {
    /// What is done to a selected person.
    pub modifier: Box<dyn Modifier>,
    /// How likely a person is to be selected.
    pub probability: Probabilities,
    /// Restricts the policy to people with given attributes.
    pub attribute_filter: PersonAttributeFilter,
}

impl PersonPolicy {
    /// A policy that selects people. `probability` is a single number or a list of samplers; the
    /// filter defaults to everyone.
    pub fn new(
        modifier: impl Modifier + 'static,
        probability: impl Into<Probabilities>,
        attribute_filter: Option<PersonAttributeFilter>,
    ) -> Result<Self> {
        Ok(PersonPolicy {
            modifier: Box::new(modifier),
            probability: probability.into().verify(true, false)?,
            attribute_filter: attribute_filter.unwrap_or_default(),
        })
    }
}

impl Policy for PersonPolicy {
    fn apply_to(&self, household: &mut Household, rng: &mut Random) -> Result<()> {
        let pids: Vec<String> = household.people.keys().cloned().collect();
        for pid in pids {
            let person = &household.people[&pid];
            if !self.attribute_filter.person_satisfies_conditions(person) {
                continue;
            }
            let apply = match &self.probability {
                Probabilities::Many(probs) => {
                    let mut p = 1.0;
                    for prob in probs {
                        p *= prob.p_person(person)?;
                    }
                    rng.unit() < p
                }
                Probabilities::One(prob) => prob.sample_person(person, rng)?,
            };
            if apply {
                self.modifier.apply_to(household, &Target::Person(&pid), rng)?;
            }
        }
        Ok(())
    }
}

/// Policy applied at activity level. Accepts simple and activity level probabilities.
pub struct ActivityPolicy {
    /// What is done to a selected activity.
    pub modifier: Box<dyn Modifier>,
    /// How likely an activity is to be selected.
    pub probability: Probabilities,
    /// Restricts the policy to people with given attributes.
    pub attribute_filter: PersonAttributeFilter,
}

impl ActivityPolicy {
    /// A policy that selects individual activities. `probability` is a single number or a list of
    /// samplers; the filter defaults to everyone.
    pub fn new(
        modifier: impl Modifier + 'static,
        probability: impl Into<Probabilities>,
        attribute_filter: Option<PersonAttributeFilter>,
    ) -> Result<Self> {
        Ok(ActivityPolicy {
            modifier: Box::new(modifier),
            probability: probability.into().verify(true, true)?,
            attribute_filter: attribute_filter.unwrap_or_default(),
        })
    }
}

impl Policy for ActivityPolicy {
    fn apply_to(&self, household: &mut Household, rng: &mut Random) -> Result<()> {
        let pids: Vec<String> = household.people.keys().cloned().collect();
        for pid in pids {
            let person = household.people.get_mut(&pid).unwrap();
            if !self.attribute_filter.person_satisfies_conditions(person) {
                continue;
            }
            let mut any = false;
            let mut marks = Vec::new();
            for activity in person.activities() {
                let chosen = match &self.probability {
                    Probabilities::Many(probs) => {
                        let mut p = 1.0;
                        for prob in probs {
                            p *= prob.p_activity(activity)?;
                        }
                        rng.unit() < p
                    }
                    Probabilities::One(prob) => prob.sample_activity(activity, rng)?,
                };
                any |= chosen;
                marks.push(chosen);
            }
            if any {
                for (i, (activity, mark)) in person.activities_mut().zip(marks).enumerate() {
                    activity.selected = if mark { i as u32 + 1 } else { 0 };
                }
                let result = self.modifier.apply_to(household, &Target::Activities(&pid), rng);
                if let Some(person) = household.people.get_mut(&pid) {
                    person.activities_mut().for_each(|a| a.selected = 0);
                }
                result?;
            }
        }
        Ok(())
    }
}

/// Probabilistic everyone-in-the-household stays home.
pub struct HouseholdQuarantined {
    /// How likely a household is to quarantine.
    pub probability: SamplingProbability,
}

impl HouseholdQuarantined {
    /// A quarantine policy with the given probability per household.
    pub fn new(probability: impl Into<SamplingProbability>) -> Self {
        HouseholdQuarantined { probability: probability.into() }
    }
}

impl Policy for HouseholdQuarantined {
    fn apply_to(&self, household: &mut Household, rng: &mut Random) -> Result<()> {
        let p = self.probability.p_household(household)?;
        if rng.unit() < p {
            for person in household.people.values_mut() {
                person.stay_at_home();
            }
        }
        Ok(())
    }
}

/// Probabilistic person stays home.
pub struct PersonStayAtHome {
    /// How likely a person is to stay at home.
    pub probability: SamplingProbability,
}

impl PersonStayAtHome {
    /// A stay at home policy with the given probability per person.
    pub fn new(probability: impl Into<SamplingProbability>) -> Result<Self> {
        let probability = probability.into();
        if probability.is_household_level() {
            return Err(PamError::WrongKind(
                "Household level probability is not accepted. Check your policy's application level.".into(),
            ));
        }
        Ok(PersonStayAtHome { probability })
    }
}

impl Policy for PersonStayAtHome {
    fn apply_to(&self, household: &mut Household, rng: &mut Random) -> Result<()> {
        for person in household.people.values_mut() {
            let u = rng.unit();
            if u < self.probability.p_person(person)? {
                person.stay_at_home();
            }
        }
        Ok(())
    }
}

/// Removes activities of the given types from all persons of sampled households.
#[allow(non_snake_case)]
pub fn RemoveHouseholdActivities(
    activities: &[&str],
    probability: impl Into<Probabilities>,
    attribute_filter: Option<PersonAttributeFilter>,
) -> Result<HouseholdPolicy> {
    HouseholdPolicy::new(RemoveActivity::new(activities), probability, attribute_filter)
}

/// Removes activities of the given types from sampled persons.
#[allow(non_snake_case)]
pub fn RemovePersonActivities(
    activities: &[&str],
    probability: impl Into<Probabilities>,
    attribute_filter: Option<PersonAttributeFilter>,
) -> Result<PersonPolicy> {
    PersonPolicy::new(RemoveActivity::new(activities), probability, attribute_filter)
}

/// Removes sampled individual activities of the given types.
#[allow(non_snake_case)]
pub fn RemoveIndividualActivities(
    activities: &[&str],
    probability: impl Into<Probabilities>,
    attribute_filter: Option<PersonAttributeFilter>,
) -> Result<ActivityPolicy> {
    ActivityPolicy::new(RemoveActivity::new(activities), probability, attribute_filter)
}

/// Moves tours of the given activities to the home location for sampled persons.
#[allow(non_snake_case)]
pub fn MovePersonActivitiesToHome(
    activities: &[&str],
    probability: impl Into<Probabilities>,
    attribute_filter: Option<PersonAttributeFilter>,
) -> Result<PersonPolicy> {
    PersonPolicy::new(MoveActivityTourToHomeLocation::new(activities), probability, attribute_filter)
}

/// Reduces shared activities of the given types in sampled households.
#[allow(non_snake_case)]
pub fn ReduceSharedHouseholdActivities(
    activities: &[&str],
    probability: impl Into<Probabilities>,
    attribute_filter: Option<PersonAttributeFilter>,
) -> Result<HouseholdPolicy> {
    HouseholdPolicy::new(ReduceSharedActivity::new(activities), probability, attribute_filter)
}

/// Apply policies to every household of a population, in place.
/// (Clone the population first to keep the original.)
pub fn apply_policies(population: &mut Population, policies: &[&dyn Policy], rng: &mut Random) -> Result<()> {
    for household in population.households.values_mut() {
        for policy in policies {
            policy.apply_to(household, rng)?;
        }
    }
    Ok(())
}
