//! Probabilistic samplers used by policies.
use crate::activity::Activity;
use crate::core::{Household, Person};
use crate::error::{PamError, Result};
use crate::random::Random;

type HhFn = Box<dyn Fn(&Household) -> f64 + Send + Sync>;
type PersonFn = Box<dyn Fn(&Person) -> f64 + Send + Sync>;
type ActFn = Box<dyn Fn(&Activity) -> f64 + Send + Sync>;

/// A probability evaluated for a household, person or activity.
pub enum SamplingProbability {
    /// The same probability at whatever level it is applied.
    Simple(f64),
    /// A probability for a household (fixed, or a function of the household).
    Household(HhFn),
    /// A probability for a person. For a household, the probability that at
    /// least one person is sampled.
    Person(PersonFn),
    /// A probability for each relevant activity. For persons and households,
    /// the probability that at least one relevant activity is sampled.
    Activity {
        /// The activity types the probability applies to.
        activities: Vec<String>,
        /// The probability for one such activity (fixed, or a function of the activity).
        probability: ActFn,
    },
}

fn check(p: f64) -> Result<f64> {
    if !(p > 0.0 && p <= 1.0) {
        return Err(PamError::InvalidValue(format!("Probability must satisfy 0 < probability <= 1, not {p}")));
    }
    Ok(p)
}

impl SamplingProbability {
    /// The same probability for everything, at whatever level it is applied.
    pub fn simple(p: f64) -> Result<Self> {
        Ok(SamplingProbability::Simple(check(p)?))
    }
    /// A fixed probability per household.
    pub fn household(p: f64) -> Result<Self> {
        let p = check(p)?;
        Ok(SamplingProbability::Household(Box::new(move |_| p)))
    }
    /// A probability per household, from a function of the household.
    pub fn household_fn(f: impl Fn(&Household) -> f64 + Send + Sync + 'static) -> Self {
        SamplingProbability::Household(Box::new(f))
    }
    /// A fixed probability per person.
    pub fn person(p: f64) -> Result<Self> {
        let p = check(p)?;
        Ok(SamplingProbability::Person(Box::new(move |_| p)))
    }
    /// A probability per person, from a function of the person.
    pub fn person_fn(f: impl Fn(&Person) -> f64 + Send + Sync + 'static) -> Self {
        SamplingProbability::Person(Box::new(f))
    }
    /// A fixed probability per activity of the given types.
    pub fn activity(activities: &[&str], p: f64) -> Result<Self> {
        let p = check(p)?;
        Ok(SamplingProbability::Activity {
            activities: activities.iter().map(|s| s.to_string()).collect(),
            probability: Box::new(move |_| p),
        })
    }
    /// A probability per activity of the given types, from a function of the activity.
    pub fn activity_fn(activities: &[&str], f: impl Fn(&Activity) -> f64 + Send + Sync + 'static) -> Self {
        SamplingProbability::Activity {
            activities: activities.iter().map(|s| s.to_string()).collect(),
            probability: Box::new(f),
        }
    }

    /// True if the probability is given per household.
    pub fn is_household_level(&self) -> bool {
        matches!(self, SamplingProbability::Household(_))
    }
    /// True if the probability is given per person.
    pub fn is_person_level(&self) -> bool {
        matches!(self, SamplingProbability::Person(_))
    }

    fn relevant(activities: &[String], act: &Activity) -> bool {
        activities.contains(&act.act_str().to_lowercase())
    }

    /// Probability that the household is selected. A probability given per person or per activity
    /// is compounded: the chance that at least one of the household's people (or relevant
    /// activities) would be selected.
    pub fn p_household(&self, household: &Household) -> Result<f64> {
        Ok(match self {
            SamplingProbability::Simple(p) => *p,
            SamplingProbability::Household(f) => f(household),
            SamplingProbability::Person(f) => {
                let mut p = 1.0;
                for person in household.people.values() {
                    p *= 1.0 - f(person);
                }
                1.0 - p
            }
            SamplingProbability::Activity { activities, probability } => {
                let mut p = 1.0;
                for person in household.people.values() {
                    for act in person.activities() {
                        if Self::relevant(activities, act) {
                            p *= 1.0 - probability(act);
                        }
                    }
                }
                1.0 - p
            }
        })
    }

    /// Probability that the person is selected. A probability given per activity is compounded over
    /// the person's relevant activities. A household level probability cannot be applied to a
    /// person.
    pub fn p_person(&self, person: &Person) -> Result<f64> {
        Ok(match self {
            SamplingProbability::Simple(p) => *p,
            SamplingProbability::Household(_) => {
                return Err(PamError::Unsupported(
                    "A household level probability cannot be evaluated for a person".into(),
                ));
            }
            SamplingProbability::Person(f) => f(person),
            SamplingProbability::Activity { activities, probability } => {
                let mut p = 1.0;
                for act in person.activities() {
                    if Self::relevant(activities, act) {
                        p *= 1.0 - probability(act);
                    }
                }
                1.0 - p
            }
        })
    }

    /// Probability that the activity is selected (zero for activity types the probability does not
    /// cover).
    pub fn p_activity(&self, activity: &Activity) -> Result<f64> {
        Ok(match self {
            SamplingProbability::Simple(p) => *p,
            SamplingProbability::Household(_) | SamplingProbability::Person(_) => {
                return Err(PamError::Unsupported(
                    "A household or person level probability cannot be evaluated for an activity".into(),
                ));
            }
            SamplingProbability::Activity { activities, probability } => {
                if Self::relevant(activities, activity) {
                    probability(activity)
                } else {
                    0.0
                }
            }
        })
    }

    /// Decide at random whether the household is selected.
    pub fn sample_household(&self, household: &Household, rng: &mut Random) -> Result<bool> {
        Ok(rng.unit() < self.p_household(household)?)
    }
    /// Decide at random whether the person is selected.
    pub fn sample_person(&self, person: &Person, rng: &mut Random) -> Result<bool> {
        Ok(rng.unit() < self.p_person(person)?)
    }
    /// Decide at random whether the activity is selected.
    pub fn sample_activity(&self, activity: &Activity, rng: &mut Random) -> Result<bool> {
        Ok(rng.unit() < self.p_activity(activity)?)
    }
}

impl From<f64> for SamplingProbability {
    /// A plain number is a [`SamplingProbability::Simple`] probability.
    fn from(p: f64) -> Self {
        SamplingProbability::Simple(p)
    }
}
