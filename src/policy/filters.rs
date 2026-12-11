//! Attribute based filters.
use crate::core::{Household, Person};
use crate::value::Value;
use indexmap::IndexMap;

/// How rigorously conditions need to be met.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// All conditions for a person need to be met.
    All,
    /// At least one condition needs to be met.
    Any,
}

type Condition = Box<dyn Fn(&Value) -> bool + Send + Sync>;

/// Filters persons (and households) on their attributes.
pub struct PersonAttributeFilter {
    conditions: IndexMap<String, Condition>,
    /// Whether a person must meet all of the conditions or any one of them.
    pub how: How,
}

impl Default for PersonAttributeFilter {
    fn default() -> Self {
        PersonAttributeFilter { conditions: IndexMap::new(), how: How::All }
    }
}

impl PersonAttributeFilter {
    /// A filter with no conditions yet (everyone passes).
    pub fn new(how: How) -> Self {
        PersonAttributeFilter { conditions: IndexMap::new(), how }
    }
    /// Add a condition: a function of the person's attribute value at `key`
    /// (a missing attribute is passed as [`Value::Null`]).
    pub fn with_condition(mut self, key: &str, condition: impl Fn(&Value) -> bool + Send + Sync + 'static) -> Self {
        self.conditions.insert(key.to_string(), Box::new(condition));
        self
    }
    /// A household satisfies the conditions if any one of its persons does.
    pub fn household_satisfies_conditions(&self, household: &Household) -> bool {
        if self.conditions.is_empty() {
            return true;
        }
        household.people.values().any(|p| self.person_satisfies_conditions(p))
    }
    /// True if the person meets the conditions.
    pub fn person_satisfies_conditions(&self, person: &Person) -> bool {
        if self.conditions.is_empty() {
            return true;
        }
        let null = Value::Null;
        let mut results = self.conditions.iter().map(|(k, c)| c(person.attributes.get(k).unwrap_or(&null)));
        match self.how {
            How::All => results.all(|r| r),
            How::Any => results.any(|r| r),
        }
    }
}
