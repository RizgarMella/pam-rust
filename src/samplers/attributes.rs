//! Attribute samplers.
use crate::error::{PamError, Result};
use crate::random::Random;
use crate::value::{Attributes, Value};
use indexmap::IndexMap;

/// Bin a target integer feature. `bins` maps `(lower, upper]` ranges to new
/// values; values outside all ranges return `default`.
pub fn bin_integer_transformer<T: Clone>(
    features: &Attributes,
    target: &str,
    bins: &[((i64, i64), T)],
    default: Option<T>,
) -> Result<Option<T>> {
    let value = features
        .get(target)
        .filter(|v| !v.is_null())
        .ok_or_else(|| PamError::NotFound(format!("Can not find target key: {target} in sampling features")))?;
    let value = value.as_i64().ok_or_else(|| {
        PamError::InvalidValue(format!("invalid literal for int() with base 10: '{}'", value.to_text()))
    })?;
    for ((lower, upper), new_value) in bins {
        if *lower < value && value <= *upper {
            return Ok(Some(new_value.clone()));
        }
    }
    Ok(default)
}

/// A nested distribution of probabilities keyed by feature values.
#[derive(Debug, Clone)]
pub enum Distribution {
    /// A probability.
    P(f64),
    /// A further level: a distribution for each value of the next feature.
    Nested(IndexMap<String, Distribution>),
}

impl Distribution {
    /// Build from JSON such as `{"0-0": {"male": 0, "female": 0}, ...}`.
    pub fn from_json(v: &serde_json::Value) -> Result<Distribution> {
        match v {
            serde_json::Value::Number(n) => Ok(Distribution::P(n.as_f64().unwrap_or(0.0))),
            serde_json::Value::Object(m) => {
                let mut out = IndexMap::new();
                for (k, v) in m {
                    out.insert(k.clone(), Distribution::from_json(v)?);
                }
                Ok(Distribution::Nested(out))
            }
            other => Err(PamError::InvalidValue(format!("Invalid distribution entry: {other}"))),
        }
    }
}

/// Randomly sample from a joint distribution based on some discrete features.
///
/// `mapping` gives the feature name for each level of the distribution. With
/// `careful`, a feature value missing from the distribution is an error;
/// otherwise it returns false.
pub fn discrete_joint_distribution_sampler(
    features: &Attributes,
    mapping: &[&str],
    distribution: &Distribution,
    careful: bool,
    rng: &mut Random,
) -> Result<bool> {
    let mut p = distribution;
    for key in mapping {
        let value: &Value = features
            .get(key)
            .filter(|v| !v.is_null())
            .ok_or_else(|| PamError::NotFound(format!("Can not find mapping: {key} in sampling features")))?;
        let next = match p {
            Distribution::Nested(m) => m.get(&value.to_text()),
            Distribution::P(_) => None,
        };
        match next {
            Some(n) => p = n,
            None => {
                if careful {
                    return Err(PamError::NotFound(format!(
                        "Can not find feature for {key}: {} in distribution",
                        value.to_text()
                    )));
                }
                return Ok(false);
            }
        }
    }
    match p {
        Distribution::P(prob) => Ok(rng.unit() <= *prob),
        Distribution::Nested(_) => Err(PamError::WrongKind("Distribution is deeper than the mapping provided".into())),
    }
}
