//! Iterative proportional fitting (IPF) and population synthesis from zonal marginals.
use super::utils_planner::safe_divide;
use crate::core::{Person, Population};
use crate::error::{PamError, Result};
use crate::random::Random;
use crate::value::Value;
use indexmap::IndexMap;

/// A dense array of decimals with any number of dimensions.
pub type NdArray = ndarray::ArrayD<f64>;

/// An array from a shape and its values, the last dimension varying fastest.
/// Fails if they do not match.
pub fn array(shape: &[usize], data: Vec<f64>) -> Result<NdArray> {
    NdArray::from_shape_vec(ndarray::IxDyn(shape), data)
        .map_err(|_| PamError::InvalidValue("Array data does not match its shape".into()))
}

/// Totals along one dimension (summing over all the others).
pub fn totals(x: &NdArray, dim: usize) -> Vec<f64> {
    x.axis_iter(ndarray::Axis(dim)).map(|slice| slice.sum()).collect()
}

/// Multiply everything at each position along a dimension by that position's factor.
fn scale(x: &mut NdArray, dim: usize, factors: &[f64]) {
    for (mut slice, factor) in x.axis_iter_mut(ndarray::Axis(dim)).zip(factors) {
        slice *= *factor;
    }
}

/// Scaling factor for IPF along the selected dimension.
pub fn get_scaling_factor(x: &NdArray, sel_dim: usize, marginals: &[f64]) -> Vec<f64> {
    let totals = totals(x, sel_dim);
    if totals.iter().zip(marginals).any(|(t, m)| *t == 0.0 && t != m) {
        log::warn!("Zero-cell issue found! Please check the seed matrix totals.");
    }
    safe_divide(marginals, &totals)
}

/// Each dimension of `x` with its marginal. There must be one marginal per
/// dimension.
fn dimensions<'a>(x: &NdArray, marginals: &'a [Vec<f64>]) -> impl Iterator<Item = (usize, &'a Vec<f64>)> {
    assert!(marginals.len() >= x.ndim(), "one marginal is needed for each dimension");
    marginals.iter().take(x.ndim()).enumerate()
}

/// Maximum difference between totals and marginals (as scaling factor error).
pub fn get_max_error(x: &NdArray, marginals: &[Vec<f64>]) -> f64 {
    let mut max_error: f64 = 0.0;
    for (dim, marginal) in dimensions(x, marginals) {
        for f in get_scaling_factor(x, dim, marginal) {
            max_error = max_error.max((f - 1.0).abs());
        }
    }
    max_error
}

/// Iterative proportional fitting of a seed matrix to marginals (one vector
/// per dimension).
///
/// Each pass scales the matrix along every dimension in turn so that its
/// totals meet that dimension's marginals. Passes stop once every total is
/// within `tolerance` (as a proportion) of its marginal, or after
/// `max_iterations`.
pub fn ipf(x: &NdArray, marginals: &[Vec<f64>], tolerance: f64, max_iterations: usize) -> NdArray {
    let mut fitted = x.clone();
    let mut iters = 0;
    while iters < max_iterations && get_max_error(&fitted, marginals) > tolerance {
        for (sel_dim, marginal) in dimensions(x, marginals) {
            let factors = get_scaling_factor(&fitted, sel_dim, marginal);
            scale(&mut fitted, sel_dim, &factors);
        }
        iters += 1;
    }
    fitted
}

/// Zone marginals: for each zone, one vector of totals per variable.
pub type Marginals = IndexMap<String, Vec<Vec<f64>>>;
/// Category labels of each variable.
pub type Encodings = IndexMap<String, Vec<String>>;

/// Prepare zone marginals from zone data with columns named
/// `variable|category` (e.g. `gender|male`); `zone_data` maps zone → column → value.
pub fn prepare_zone_marginals(
    columns: &[String],
    zone_data: &IndexMap<String, Vec<f64>>,
) -> Result<(Encodings, Marginals)> {
    let mut encodings: Encodings = IndexMap::new();
    let mut col_var: Vec<String> = Vec::new();
    for c in columns {
        let (var, cat) = c.split_once('|').ok_or_else(|| {
            PamError::InvalidValue(format!("Zone data column '{c}' must be named 'variable|category'"))
        })?;
        encodings.entry(var.to_string()).or_default().push(cat.to_string());
        col_var.push(var.to_string());
    }
    let mut marginals: Marginals = IndexMap::new();
    for (zone, row) in zone_data {
        if row.len() != columns.len() {
            return Err(PamError::InvalidValue(format!("Zone '{zone}' data does not match the columns")));
        }
        let per_var: Vec<Vec<f64>> = encodings
            .keys()
            .map(|var| row.iter().zip(&col_var).filter(|(_, v)| *v == var).map(|(x, _)| *x).collect())
            .collect();
        marginals.insert(zone.clone(), per_var);
    }
    Ok((encodings, marginals))
}

fn round_half_even(x: f64) -> f64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 && r % 2.0 != 0.0 { x.trunc() } else { r }
}

/// Joint demographic distributions (integer counts) for each zone, by IPF.
pub fn generate_joint_distributions(
    columns: &[String],
    zone_data: &IndexMap<String, Vec<f64>>,
    tolerance: f64,
    max_iterations: usize,
) -> Result<(Encodings, IndexMap<String, NdArray>)> {
    let (encodings, marginals) = prepare_zone_marginals(columns, zone_data)?;
    let mut dist = IndexMap::new();
    for (zone, zone_marginals) in &marginals {
        let shape: Vec<usize> = zone_marginals.iter().map(|m| m.len()).collect();
        let seed = NdArray::from_elem(ndarray::IxDyn(&shape), 0.001);
        let mut fitted = ipf(&seed, zone_marginals, tolerance, max_iterations);
        fitted.mapv_inplace(round_half_even);
        dist.insert(zone.clone(), fitted);
    }
    Ok((encodings, dist))
}

/// Persons of the seed population grouped by their demographic category codes.
pub fn get_sample_pool<'a>(
    population: &'a Population,
    encodings: &Encodings,
) -> Result<IndexMap<Vec<usize>, Vec<&'a Person>>> {
    let mut pool: IndexMap<Vec<usize>, Vec<&Person>> = IndexMap::new();
    for (_, _, person) in population.people() {
        let mut code = Vec::with_capacity(encodings.len());
        for (k, cats) in encodings {
            let v = person.attributes.get(k).ok_or_else(|| PamError::NotFound(format!("'{k}'")))?.to_text();
            code.push(
                cats.iter()
                    .position(|c| *c == v)
                    .ok_or_else(|| PamError::InvalidValue(format!("'{v}' is not in list")))?,
            );
        }
        pool.entry(code).or_default().push(person);
    }
    Ok(pool)
}

/// Sample a population from the seed pool to match each zone's joint distribution.
pub fn sample_population(
    encodings: &Encodings,
    dist: &IndexMap<String, NdArray>,
    sample_pool: &IndexMap<Vec<usize>, Vec<&Person>>,
    rng: &mut Random,
) -> Result<Population> {
    let mut pop_fitted = Population::new();
    let mut n = 0usize;
    for (zone, zone_dist) in dist {
        for (position, sample_size) in zone_dist.indexed_iter() {
            let sample_size = *sample_size as i64;
            if sample_size == 0 {
                continue;
            }
            let code = ndarray::Dimension::slice(&position).to_vec();
            let Some(pool) = sample_pool.get(&code) else {
                let missing: Vec<String> =
                    encodings.iter().zip(&code).map(|((k, cats), j)| format!("['{k}', '{}']", cats[*j])).collect();
                return Err(PamError::InvalidValue(format!(
                    "Missing category in seed population: [{}]",
                    missing.join(", ")
                )));
            };
            let picks = rng.weighted_indices(pool.len(), None, sample_size.max(0) as usize);
            for i in picks {
                let mut person_new = pool[i].clone();
                person_new.pid = format!("{}-{n}", person_new.pid);
                person_new.pid_attribute = None;
                person_new.attributes.insert("hzone", Value::Str(zone.clone()));
                pop_fitted.add_person(person_new);
                n += 1;
            }
        }
    }
    Ok(pop_fitted)
}

/// Generate a population following the joint demographic distributions
/// fitted to each zone's marginals, by sampling persons of the seed population.
pub fn generate_population(
    population: &Population,
    columns: &[String],
    zone_data: &IndexMap<String, Vec<f64>>,
    tolerance: f64,
    max_iterations: usize,
    rng: &mut Random,
) -> Result<Population> {
    let (encodings, dist) = generate_joint_distributions(columns, zone_data, tolerance, max_iterations)?;
    let pool = get_sample_pool(population, &encodings)?;
    sample_population(&encodings, &dist, &pool, rng)
}
