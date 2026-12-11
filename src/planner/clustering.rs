//! Clustering of activity plans by edit distance.
use super::encoder::PlansCharacterEncoder;
use crate::activity::Plan;
use crate::core::Population;
use crate::error::{PamError, Result};
use indexmap::IndexMap;

/// Levenshtein similarity ratio in `[0, 1]` (as `Levenshtein.ratio`:
/// insertions and deletions cost 1, substitutions cost 2).
pub fn levenshtein_ratio(a: &str, b: &str) -> f64 {
    let lensum = a.len() + b.len();
    if lensum == 0 {
        return 1.0;
    }
    let dist = rapidfuzz::distance::indel::distance(a.bytes(), b.bytes());
    (lensum - dist) as f64 / lensum as f64
}

/// Matrix of Levenshtein distances (`1 - ratio`) between all `x` and `y`.
pub fn calc_levenshtein_matrix(x: &[String], y: &[String]) -> Vec<Vec<f64>> {
    x.iter().map(|a| y.iter().map(|b| 1.0 - levenshtein_ratio(a, b)).collect()).collect()
}

/// As [`calc_levenshtein_matrix`], splitting the rows over `n_cores` threads.
/// The result is the same for any number of threads.
pub fn calc_levenshtein_matrix_parallel(x: &[String], y: &[String], n_cores: usize) -> Vec<Vec<f64>> {
    if n_cores <= 1 || x.len() < 2 {
        return calc_levenshtein_matrix(x, y);
    }
    use rayon::prelude::*;
    let rows = || x.par_iter().map(|a| y.iter().map(|b| 1.0 - levenshtein_ratio(a, b)).collect()).collect();
    match rayon::ThreadPoolBuilder::new().num_threads(n_cores).build() {
        Ok(pool) => pool.install(rows),
        Err(_) => calc_levenshtein_matrix(x, y),
    }
}

/// How the distance between two clusters is measured when merging them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linkage {
    /// The greatest distance between any two members: gives compact clusters.
    Complete,
    /// The average distance between members.
    Average,
    /// The smallest distance between any two members: gives chains.
    Single,
}

/// The clustering method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusteringMethod {
    /// Repeatedly merge the two closest clusters until the wanted number is left.
    Agglomerative(Linkage),
    /// Cluster on the structure of the similarity graph (an independent implementation; results
    /// differ from scikit-learn's).
    Spectral,
}

/// Agglomerative clustering on a precomputed distance matrix. Returns a
/// cluster label for each item; labels are numbered by first appearance.
pub fn agglomerative(distances: &[Vec<f64>], n_clusters: usize, linkage: Linkage) -> Vec<usize> {
    let n = distances.len();
    let mut d: Vec<Vec<f64>> = distances.to_vec();
    let mut size = vec![1usize; n];
    let mut active = vec![true; n];
    let mut member: Vec<usize> = (0..n).collect();
    let mut clusters = n;
    while clusters > n_clusters.max(1) {
        let mut best = (f64::INFINITY, 0usize, 0usize);
        for i in 0..n {
            if !active[i] {
                continue;
            }
            for j in i + 1..n {
                if active[j] && d[i][j] < best.0 {
                    best = (d[i][j], i, j);
                }
            }
        }
        let (_, a, b) = best;
        if a == b {
            break;
        }
        for k in 0..n {
            if !active[k] || k == a || k == b {
                continue;
            }
            let v = match linkage {
                Linkage::Complete => d[a][k].max(d[b][k]),
                Linkage::Single => d[a][k].min(d[b][k]),
                Linkage::Average => (d[a][k] * size[a] as f64 + d[b][k] * size[b] as f64) / (size[a] + size[b]) as f64,
            };
            d[a][k] = v;
            d[k][a] = v;
        }
        size[a] += size[b];
        active[b] = false;
        for m in member.iter_mut() {
            if *m == b {
                *m = a;
            }
        }
        clusters -= 1;
    }
    relabel(&member)
}

fn relabel(member: &[usize]) -> Vec<usize> {
    let mut map: IndexMap<usize, usize> = IndexMap::new();
    member
        .iter()
        .map(|m| {
            let next = map.len();
            *map.entry(*m).or_insert(next)
        })
        .collect()
}

/// Spectral clustering on a precomputed affinity matrix (normalised
/// Laplacian embedding followed by deterministic k-means).
pub fn spectral(affinity: &[Vec<f64>], n_clusters: usize) -> Vec<usize> {
    let n = affinity.len();
    if n == 0 {
        return Vec::new();
    }
    let deg: Vec<f64> = affinity.iter().map(|r| r.iter().sum::<f64>().max(1e-12)).collect();
    let norm: Vec<Vec<f64>> =
        (0..n).map(|i| (0..n).map(|j| affinity[i][j] / (deg[i].sqrt() * deg[j].sqrt())).collect()).collect();
    let eigen = nalgebra::SymmetricEigen::new(nalgebra::DMatrix::from_fn(n, n, |i, j| norm[i][j]));
    let (values, vectors) = (&eigen.eigenvalues, &eigen.eigenvectors);
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|a, b| values[*b].partial_cmp(&values[*a]).unwrap_or(std::cmp::Ordering::Equal));
    let k = n_clusters.clamp(1, n);
    let mut points: Vec<Vec<f64>> = (0..n).map(|i| order[..k].iter().map(|c| vectors[(i, *c)]).collect()).collect();
    for p in points.iter_mut() {
        let norm = p.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
        p.iter_mut().for_each(|x| *x /= norm);
    }
    // k-means with farthest-point initialisation
    let dist2 = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f64>();
    let mut centres: Vec<Vec<f64>> = vec![points[0].clone()];
    while centres.len() < k {
        let far = (0..n)
            .max_by(|a, b| {
                let da = centres.iter().map(|c| dist2(&points[*a], c)).fold(f64::INFINITY, f64::min);
                let db = centres.iter().map(|c| dist2(&points[*b], c)).fold(f64::INFINITY, f64::min);
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap();
        centres.push(points[far].clone());
    }
    let mut labels = vec![0usize; n];
    for _ in 0..100 {
        let mut changed = false;
        for i in 0..n {
            let best = (0..k)
                .min_by(|a, b| {
                    dist2(&points[i], &centres[*a])
                        .partial_cmp(&dist2(&points[i], &centres[*b]))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap();
            if labels[i] != best {
                labels[i] = best;
                changed = true;
            }
        }
        for (c, centre) in centres.iter_mut().enumerate() {
            let members: Vec<&Vec<f64>> = (0..n).filter(|i| labels[*i] == c).map(|i| &points[i]).collect();
            if !members.is_empty() {
                for (d, x) in centre.iter_mut().enumerate() {
                    *x = members.iter().map(|m| m[d]).sum::<f64>() / members.len() as f64;
                }
            }
        }
        if !changed {
            break;
        }
    }
    relabel(&labels)
}

/// Clusters the plans of a population by the edit distance between their
/// per-minute activity sequences.
pub struct PlanClusters<'a> {
    /// The population being clustered.
    pub population: &'a Population,
    /// Everyone's selected plan, in population order.
    pub plans: Vec<&'a Plan>,
    /// The activity types in the population, plus `travel`, sorted.
    pub activity_classes: Vec<String>,
    /// Encodes each plan as a string with one character per minute.
    pub plans_encoder: PlansCharacterEncoder,
    distances: Option<Vec<Vec<f64>>>,
    /// Threads used to calculate distances.
    pub n_cores: usize,
    /// Cluster label of each plan, once fitted.
    pub labels: Option<Vec<usize>>,
}

impl<'a> PlanClusters<'a> {
    /// Prepare to cluster the plans of a population.
    pub fn new(population: &'a Population) -> Self {
        let mut activity_classes: Vec<String> = population.activity_classes().into_iter().collect();
        activity_classes.push("travel".into());
        activity_classes.sort();
        let plans_encoder = PlansCharacterEncoder::new(&activity_classes);
        PlanClusters {
            population,
            plans: population.plans().collect(),
            activity_classes,
            plans_encoder,
            distances: None,
            n_cores: 1,
            labels: None,
        }
    }

    /// As [`PlanClusters::new`], calculating distances on `n_cores` threads.
    pub fn with_cores(population: &'a Population, n_cores: usize) -> Self {
        PlanClusters { n_cores: n_cores.max(1), ..Self::new(population) }
    }

    /// Plans encoded as strings (one character per minute).
    pub fn plans_encoded(&self) -> Result<Vec<String>> {
        self.plans_encoder.encode(&self.plans)
    }

    /// Levenshtein distances between activity plans.
    pub fn distances(&mut self) -> Result<&Vec<Vec<f64>>> {
        if self.distances.is_none() {
            let encoded = self.plans_encoded()?;
            self.distances = Some(calc_levenshtein_matrix_parallel(&encoded, &encoded, self.n_cores));
        }
        Ok(self.distances.as_ref().unwrap())
    }

    /// Fit a clustering model.
    pub fn fit(&mut self, n_clusters: usize, method: ClusteringMethod) -> Result<()> {
        let d = self.distances()?.clone();
        let labels = match method {
            ClusteringMethod::Agglomerative(linkage) => agglomerative(&d, n_clusters, linkage),
            ClusteringMethod::Spectral => {
                let affinity: Vec<Vec<f64>> = d.iter().map(|r| r.iter().map(|x| 1.0 - x).collect()).collect();
                spectral(&affinity, n_clusters)
            }
        };
        self.labels = Some(labels);
        Ok(())
    }

    fn fitted(&self) -> Result<&Vec<usize>> {
        self.labels.as_ref().ok_or_else(|| PamError::InvalidValue("Clustering model has not been fitted yet".into()))
    }

    /// The `n` plans closest to the plan at index `idx`.
    pub fn get_closest_matches(&mut self, idx: usize, n: usize) -> Result<Vec<&'a Plan>> {
        let mut row = self.distances()?[idx].clone();
        row[idx] = 1.0;
        let mut order: Vec<usize> = (0..row.len()).collect();
        order.sort_by(|a, b| row[*a].partial_cmp(&row[*b]).unwrap_or(std::cmp::Ordering::Equal));
        Ok(order.into_iter().take(n).map(|i| self.plans[i]).collect())
    }

    /// The plans that belong in a specific cluster.
    pub fn get_cluster_plans(&self, cluster: usize) -> Result<Vec<&'a Plan>> {
        Ok(self.fitted()?.iter().zip(&self.plans).filter(|(l, _)| **l == cluster).map(|(_, p)| *p).collect())
    }

    /// Number of plans in each cluster, largest first.
    pub fn get_cluster_sizes(&self) -> Result<IndexMap<usize, usize>> {
        let mut sizes: IndexMap<usize, usize> = IndexMap::new();
        for l in self.fitted()? {
            *sizes.entry(*l).or_insert(0) += 1;
        }
        sizes.sort_by(|_, a, _, b| b.cmp(a));
        Ok(sizes)
    }

    /// Cluster of each `(hid, pid)`.
    pub fn get_cluster_membership(&self) -> Result<IndexMap<(String, String), usize>> {
        Ok(self
            .population
            .people()
            .zip(self.fitted()?)
            .map(|((hid, pid, _), l)| ((hid.clone(), pid.clone()), *l))
            .collect())
    }

    /// Area plot (SVG) of the breakdown of activities taking place every
    /// minute, for one cluster or (with `None`) all plans.
    pub fn plot_plan_breakdowns(&self, cluster: Option<usize>, normalize: bool, legend: bool) -> Result<String> {
        let plans = match cluster {
            Some(c) => self.get_cluster_plans(c)?,
            None => self.plans.clone(),
        };
        crate::plot::plot_activity_breakdown_area(&plans, &self.activity_classes, normalize, legend)
    }

    /// Tiled area plots (SVG) for the `n` largest clusters (all if `None`).
    pub fn plot_plan_breakdowns_tiles(&self, n: Option<usize>) -> Result<String> {
        let sizes = self.get_cluster_sizes()?;
        let mut plans = IndexMap::new();
        for cluster in sizes.keys().take(n.unwrap_or(sizes.len())) {
            plans.insert(*cluster, self.get_cluster_plans(*cluster)?);
        }
        crate::plot::plot_activity_breakdown_area_tiles(&plans, &self.activity_classes)
    }
}
