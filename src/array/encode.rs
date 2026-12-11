//! Encode plans as arrays of time bins.
use crate::activity::Plan;
use crate::error::{PamError, Result};
use indexmap::IndexMap;

/// Round to the nearest whole number, halves going to the even neighbour.
fn round_half_even(x: f64) -> i64 {
    let f = x.floor();
    let d = x - f;
    if d > 0.5 || (d == 0.5 && (f as i64) % 2 != 0) { f as i64 + 1 } else { f as i64 }
}

/// Encode a plan as a one-hot array of shape `(bins, len(mapping))`, given a
/// mapping of activity types (legs are `"travel"`) to column indices.
pub fn plan_to_one_hot(
    plan: &Plan,
    mapping: &IndexMap<String, usize>,
    bin_size: i64,
    duration: i64,
) -> Result<Vec<Vec<f64>>> {
    let bins = (duration / bin_size) as usize;
    let mut encoded = vec![vec![0.0; mapping.len()]; bins];
    let Some(first) = plan.day.first() else { return Ok(encoded) };
    let reference_time = first.start_time();
    let mut start_bin = 0usize;
    for component in &plan.day {
        let index = *mapping
            .get(component.act())
            .ok_or_else(|| PamError::NotFound(format!("'{}' not found in mapping", component.act())))?;
        let d = component.end_time() - reference_time;
        let end_bin = round_half_even((d.days() * 86400 + d.seconds()) as f64 / bin_size as f64).max(0) as usize;
        for row in encoded.iter_mut().take(end_bin.min(bins)).skip(start_bin) {
            row[index] = 1.0;
        }
        if end_bin as i64 >= duration {
            break;
        }
        start_bin = end_bin;
    }
    Ok(encoded)
}

/// Encodes plans as arrays of activity type indices per time bin, building
/// the index of activity types as it goes.
#[derive(Debug, Clone)]
pub struct PlansToCategorical {
    /// Seconds in each time bin.
    pub bin_size: i64,
    /// Seconds covered by the whole encoding.
    pub duration: i64,
    /// The number of time bins.
    pub bins: usize,
    /// The activity type for each index.
    pub index_to_act: IndexMap<usize, String>,
    /// The index for each activity type.
    pub act_to_index: IndexMap<String, usize>,
}

impl PlansToCategorical {
    /// An encoder with bins of `bin_size` seconds over `duration` seconds.
    pub fn new(bin_size: i64, duration: i64) -> Self {
        PlansToCategorical {
            bin_size,
            duration,
            bins: (duration / bin_size) as usize,
            index_to_act: IndexMap::new(),
            act_to_index: IndexMap::new(),
        }
    }
    /// The activity type for an index.
    pub fn get_act(&self, index: usize) -> Option<&str> {
        self.index_to_act.get(&index).map(|s| s.as_str())
    }
    /// Encode a plan as the index of the activity type in each time bin. New activity types are
    /// given the next free index.
    pub fn encode(&mut self, plan: &Plan) -> Vec<usize> {
        let mut encoded = vec![0usize; self.bins];
        let Some(first) = plan.day.first() else { return encoded };
        let reference_time = first.start_time();
        let mut start_bin = 0usize;
        for component in &plan.day {
            let act = component.act().to_string();
            if !self.act_to_index.contains_key(&act) {
                let index = self.act_to_index.len();
                self.act_to_index.insert(act.clone(), index);
                self.index_to_act.insert(index, act.clone());
            }
            let index = self.act_to_index[&act];
            let d = component.end_time() - reference_time;
            let end_bin =
                round_half_even((d.days() * 86400 + d.seconds()) as f64 / self.bin_size as f64).max(0) as usize;
            for cell in encoded.iter_mut().take(end_bin.min(self.bins)).skip(start_bin) {
                *cell = index;
            }
            if end_bin as i64 >= self.duration {
                break;
            }
            start_bin = end_bin;
        }
        encoded
    }
}
