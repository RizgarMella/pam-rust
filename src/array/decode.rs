//! Decode arrays of time bins into plans.
use crate::activity::{Activity, Leg, Plan, PlanComponent};
use crate::error::{PamError, Result};
use crate::sym::Sym;
use crate::time::{Delta, Time};
use indexmap::IndexMap;

/// Options for [`one_hot_to_plan`].
#[derive(Debug, Clone)]
pub struct DecodeOptions {
    /// Seconds in each time bin.
    pub bin_size: i64,
    /// Seconds covered by the whole encoding (86400 for a day).
    pub duration: i64,
    /// The time the first bin starts.
    pub start_of_day: Time,
    /// The time the last bin ends.
    pub end_of_day: Time,
    /// The label that marks a bin as travel.
    pub leg_encoding: String,
    /// The mode given to decoded legs.
    pub default_leg_mode: String,
    /// The activity type used where a plan must be padded.
    pub default_activity: String,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        DecodeOptions {
            bin_size: 3600,
            duration: 86400,
            start_of_day: crate::variables::START_OF_DAY,
            end_of_day: crate::variables::END_OF_DAY,
            leg_encoding: "travel".into(),
            default_leg_mode: "car".into(),
            default_activity: "other".into(),
        }
    }
}

fn argmax(row: &[f64]) -> usize {
    let mut best = 0;
    for (i, v) in row.iter().enumerate() {
        if *v > row[best] {
            best = i;
        }
    }
    best
}

/// Decode a one-hot encoded plan array (shape `(bins, classes)`) into a plan.
/// Missing start/end activities and missing legs/activities are filled in.
pub fn one_hot_to_plan(array: &[Vec<f64>], mapping: &IndexMap<usize, String>, opts: &DecodeOptions) -> Result<Plan> {
    let bins = (opts.duration / opts.bin_size) as usize;
    if array.len() != bins {
        return Err(PamError::InvalidInput(
            "Specified plan duration and bin lengths do not match given array length.".into(),
        ));
    }
    let mut proposed: Vec<PlanComponent> = Vec::new();
    let mut prev: Option<&Vec<f64>> = None;
    for (i, time_bin) in array.iter().enumerate() {
        if prev != Some(time_bin) {
            let idx = argmax(time_bin);
            let class = mapping
                .get(&idx)
                .ok_or_else(|| PamError::InvalidInput(format!("Not found index of {idx} in supplied mapping.")))?;
            let start_time = opts.start_of_day + Delta::from_secs(i as i64 * opts.bin_size);
            if *class == opts.leg_encoding {
                proposed.push(PlanComponent::Leg(Leg {
                    mode: Some(Sym::new(&opts.default_leg_mode)),
                    start_time,
                    ..Default::default()
                }));
            } else {
                proposed.push(PlanComponent::Activity(Activity {
                    act: Some(Sym::new(class)),
                    start_time,
                    ..Default::default()
                }));
            }
        }
        prev = Some(time_bin);
    }
    if proposed.is_empty() {
        return Ok(Plan::new());
    }
    // end times
    for i in 0..proposed.len() - 1 {
        let t = proposed[i + 1].start_time();
        proposed[i].set_end_time(t);
    }
    let n = proposed.len();
    proposed[n - 1].set_end_time(opts.end_of_day);
    // missing start activity
    if !proposed[0].is_activity() {
        let end_time = opts.start_of_day + Delta::from_secs(opts.bin_size / 2);
        proposed.insert(
            0,
            PlanComponent::Activity(Activity {
                act: Some("home".into()),
                start_time: opts.start_of_day,
                end_time,
                ..Default::default()
            }),
        );
        proposed[1].set_start_time(end_time);
    }
    // missing end activity
    if !proposed[proposed.len() - 1].is_activity() {
        let start_time = opts.end_of_day - Delta::from_secs(opts.bin_size / 2);
        proposed.push(PlanComponent::Activity(Activity {
            act: Some("home".into()),
            start_time,
            end_time: opts.end_of_day,
            ..Default::default()
        }));
        let k = proposed.len() - 2;
        proposed[k].set_end_time(start_time);
    }
    // missing components between two of the same kind
    let quarter = Delta::from_secs(opts.bin_size / 4);
    let mut i = 0;
    while i + 1 < proposed.len() {
        if proposed[i].is_activity() == proposed[i + 1].is_activity() {
            let start_time = proposed[i].end_time() - quarter;
            let end_time = proposed[i].end_time() + quarter;
            let filler = if proposed[i].is_activity() {
                PlanComponent::Leg(Leg {
                    mode: Some(Sym::new(&opts.default_leg_mode)),
                    start_time,
                    end_time,
                    ..Default::default()
                })
            } else {
                PlanComponent::Activity(Activity {
                    act: Some(Sym::new(&opts.default_activity)),
                    start_time,
                    end_time,
                    ..Default::default()
                })
            };
            proposed.insert(i + 1, filler);
            proposed[i].set_end_time(start_time);
            proposed[i + 2].set_start_time(end_time);
        }
        i += 1;
    }
    let mut plan = Plan::new();
    plan.day = proposed;
    Ok(plan)
}
