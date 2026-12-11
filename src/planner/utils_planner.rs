//! Planner utilities.
use crate::activity::{Activity, Leg, Plan, PlanComponent};
use crate::error::{PamError, Result};
use crate::random::Random;
use crate::variables::LONG_TERM_ACTIVITIES;

/// Multinomial logit probabilities from a row of utilities.
pub fn calculate_mnl_probabilities(x: &[f64]) -> Vec<f64> {
    let exp: Vec<f64> = x.iter().map(|v| v.exp()).collect();
    let total: f64 = exp.iter().sum();
    exp.into_iter().map(|v| v / total).collect()
}

/// Weighted random sampling of an index.
pub fn sample_weighted(weights: &[f64], rng: &mut Random) -> usize {
    rng.weighted_index(weights)
}

/// Sample one index per row of a matrix of probabilities (rows sum to 1).
/// `uniforms` optionally supplies the uniform draw for each row.
pub fn sample_weighted_matrix(weights: &[Vec<f64>], uniforms: &[f64]) -> Result<Vec<usize>> {
    let mut out = Vec::with_capacity(weights.len());
    for (i, row) in weights.iter().enumerate() {
        if row.iter().any(|w| *w < 0.0) {
            return Err(PamError::InvalidValue("weights must not contain negative values".into()));
        }
        let total: f64 = row.iter().sum();
        // written this way round so that a total that is not a number fails too
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        if !((total - 1.0).abs() <= 1e-8 + 1e-5) {
            return Err(PamError::InvalidValue("Each row of weights must sum to 1.0".into()));
        }
        let u = *uniforms.get(i).filter(|v| v.is_finite() && (0.0..1.0).contains(*v)).ok_or_else(|| {
            PamError::InvalidValue("uniform draws must contain one finite value in [0, 1) per row".into())
        })?;
        let threshold = u * total;
        let mut acc = 0.0;
        let mut chosen = 0;
        for (j, w) in row.iter().enumerate() {
            acc += *w;
            if acc > threshold {
                chosen = j;
                break;
            }
        }
        out.push(chosen);
    }
    Ok(out)
}

/// Index ranges `(start, end)` (inclusive) of trip chains between activities
/// of the given types (default "home"); see [`get_trip_chains`].
pub fn trip_chain_ranges(plan: &Plan, acts: &[&str]) -> Vec<(usize, usize)> {
    let mut chains = Vec::new();
    let mut start: Option<usize> = None;
    let mut count = 0usize;
    for (i, elem) in plan.day.iter().enumerate() {
        let anchor = matches!(elem, PlanComponent::Activity(a) if acts.contains(&a.act_str()));
        if anchor && count > 0 {
            chains.push((start.unwrap(), i));
            start = None;
            count = 0;
        }
        if start.is_none() {
            start = Some(i);
        }
        count += 1;
    }
    if count > 1 {
        chains.push((start.unwrap(), plan.day.len() - 1));
    }
    chains
}

/// Trip chains of a plan: sequences of components between "home" activities.
pub fn get_trip_chains(plan: &Plan, act: &str) -> Vec<Vec<PlanComponent>> {
    trip_chain_ranges(plan, &[act]).into_iter().map(|(s, e)| plan.day[s..=e].to_vec()).collect()
}

/// Trip chains between any long term activities (work, school, education, home).
pub fn get_trip_chains_either_anchor(plan: &Plan) -> Vec<Vec<PlanComponent>> {
    trip_chain_ranges(plan, &LONG_TERM_ACTIVITIES).into_iter().map(|(s, e)| plan.day[s..=e].to_vec()).collect()
}

/// Apply a transport mode across the home-based trip chain containing the
/// activity at `idx`.
pub fn apply_mode_to_home_chain(plan: &mut Plan, idx: usize, trmode: &str) {
    let mut i = idx + 1;
    while i < plan.day.len() && plan.day[i].act() != "home" {
        if let PlanComponent::Leg(l) = &mut plan.day[i] {
            l.mode = Some(trmode.into());
        }
        i += 1;
    }
    let mut i = idx;
    while i > 0 {
        i -= 1;
        if plan.day[i].act() == "home" {
            break;
        }
        if let PlanComponent::Leg(l) = &mut plan.day[i] {
            l.mode = Some(trmode.into());
        }
    }
}

/// The activity type of each activity in a sequence, in order.
pub fn get_act_names(seqs: &[PlanComponent]) -> Vec<String> {
    seqs.iter().filter_map(|x| x.as_activity()).map(|a| a.act_str().to_string()).collect()
}

/// Share of the chain's total leg time taken by its first leg.
pub fn get_first_leg_time_ratio(chain: &[PlanComponent]) -> f64 {
    let durations: Vec<f64> = chain.iter().filter_map(|x| x.as_leg()).map(|l| l.duration().total_seconds()).collect();
    durations[0] / durations.iter().sum::<f64>()
}

fn is_anchor(c: &PlanComponent) -> bool {
    LONG_TERM_ACTIVITIES.contains(&c.act())
}

/// If a trip chain has a single anchor (or none), make it a round trip by
/// adding copies of the anchor (or a home activity) at the open end(s).
/// Returns how many components were inserted at the front.
pub fn convert_single_anchor_roundtrip(chain: &mut Vec<PlanComponent>) -> usize {
    let n = chain.len();
    if n < 2 {
        return 0;
    }
    let (first_anchor, last_anchor) = (is_anchor(&chain[0]), is_anchor(&chain[n - 1]));
    let loc_of = |c: &PlanComponent| c.as_activity().map(|a| a.location.clone()).unwrap_or_default();
    if !first_anchor && last_anchor {
        let mut leg = chain[n - 2].clone();
        let act = chain[n - 1].clone();
        if let PlanComponent::Leg(l) = &mut leg {
            l.start_location = loc_of(&act);
        }
        chain.insert(0, leg);
        chain.insert(0, act);
        2
    } else if !last_anchor && first_anchor {
        let leg = chain[1].clone();
        let act = chain[0].clone();
        chain.push(leg);
        chain.push(act);
        0
    } else if !last_anchor && !first_anchor {
        let mut act = chain[0].clone();
        let mut leg = chain[1].clone();
        if let PlanComponent::Activity(a) = &mut act {
            a.act = Some("home".into());
        }
        if let PlanComponent::Leg(l) = &mut leg {
            l.start_location = loc_of(&act);
        }
        chain.insert(0, leg.clone());
        chain.insert(0, act.clone());
        chain.push(leg);
        chain.push(act);
        2
    } else {
        0
    }
}

/// Element-wise division, returning 0 where the divisor is 0.
pub fn safe_divide(x: &[f64], y: &[f64]) -> Vec<f64> {
    x.iter().zip(y).map(|(a, b)| if *b != 0.0 { a / b } else { 0.0 }).collect()
}

#[allow(unused)]
fn _types(_: &Activity, _: &Leg) {}
