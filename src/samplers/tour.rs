//! Tour samplers: build (e.g. freight) tours of stops from zonal distributions.
use super::facility::FacilitySampler;
use crate::activity::{Activity, Leg};
use crate::core::Person;
use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::random::Random;
use crate::time::Time;
use crate::variables::{END_OF_DAY, expected_euclidean_speeds};
use indexmap::IndexMap;

/// Share of facilities of the given activities by zone.
///
/// `facility_zone` rows are `(zone, activity)` for each facility. With
/// `normalise` (e.g. zone area), densities are counts divided by the
/// normaliser, scaled to sum to 1 over zones with a non-zero normaliser.
pub fn create_density(
    facility_zone: &[(String, String)],
    activity: &[&str],
    normalise: Option<&IndexMap<String, f64>>,
) -> IndexMap<(String, String), f64> {
    let mut counts: IndexMap<(String, String), f64> = IndexMap::new();
    for (zone, act) in facility_zone {
        if activity.contains(&act.as_str()) {
            *counts.entry((zone.clone(), act.clone())).or_insert(0.0) += 1.0;
        }
    }
    counts.sort_keys();
    match normalise {
        Some(norm) => {
            let mut density: IndexMap<(String, String), f64> = IndexMap::new();
            let mut total = 0.0;
            for (k, c) in &counts {
                let n = norm.get(&k.0).copied().unwrap_or(f64::NAN);
                let d = c / n;
                if n != 0.0 {
                    total += d;
                }
                density.insert(k.clone(), d);
            }
            density.values_mut().for_each(|d| *d /= total);
            density
        }
        None => {
            let total: f64 = counts.values().sum();
            counts.into_iter().map(|(k, c)| (k, c / total)).collect()
        }
    }
}

/// Builds a distribution over bins by linear interpolation between pivots.
#[derive(Debug, Clone)]
pub struct PivotDistributionSampler {
    /// Expected demand in each bin, interpolated between the pivot values and scaled to the total.
    pub demand: IndexMap<i64, f64>,
}

impl PivotDistributionSampler {
    /// `bins` are the (ordered) values to sample from, e.g. hours `0..24`;
    /// `pivots` gives the demand at some of them. `total` rescales demand.
    pub fn new(bins: &[i64], pivots: &IndexMap<i64, f64>, total: Option<f64>) -> Self {
        let mut pivots = pivots.clone();
        if let (Some(first), Some(last)) = (bins.first(), bins.last()) {
            pivots.entry(*first).or_insert(0.0);
            pivots.entry(*last + 1).or_insert(0.0);
        }
        let mut keys: Vec<i64> = pivots.keys().copied().collect();
        keys.sort();
        let mut demand = IndexMap::new();
        for w in keys.windows(2) {
            let (ka, kb) = (w[0], w[1]);
            let (a, b) = (pivots[&ka], pivots[&kb]);
            for i in bins {
                if ka <= *i && *i < kb {
                    demand.insert(*i, a + (*i - ka) as f64 * (b - a) / (kb - ka) as f64);
                }
            }
        }
        if let Some(total) = total {
            let dist_sum: f64 = demand.values().sum();
            for i in bins {
                if let Some(d) = demand.get_mut(i) {
                    *d = *d / dist_sum * total;
                }
            }
        }
        PivotDistributionSampler { demand }
    }

    /// Draw a bin with probability proportional to its demand.
    pub fn sample(&self, rng: &mut Random) -> i64 {
        let weights: Vec<f64> = self.demand.values().copied().collect();
        let i = rng.weighted_index(&weights);
        *self.demand.get_index(i).unwrap().0
    }
}

/// Samples values with given frequencies.
#[derive(Debug, Clone)]
pub struct FrequencySampler<T: Clone> {
    /// The values that can be drawn.
    pub distribution: Vec<T>,
    /// How often each is drawn relative to the others; equally if `None`.
    pub frequency: Option<Vec<f64>>,
}

impl<T: Clone> FrequencySampler<T> {
    /// A sampler of `distribution` with the given relative frequencies.
    pub fn new(distribution: Vec<T>, frequency: Option<Vec<f64>>) -> Self {
        FrequencySampler { distribution, frequency }
    }
    /// Draw one value.
    pub fn sample(&self, rng: &mut Random) -> T {
        self.samples(1, rng).pop().unwrap()
    }
    /// Draw `n` values, with replacement.
    pub fn samples(&self, n: usize, rng: &mut Random) -> Vec<T> {
        let idx = rng.weighted_indices(self.distribution.len(), self.frequency.as_deref(), n);
        idx.into_iter().map(|i| self.distribution[i].clone()).collect()
    }
    /// Sample from the part of the distribution whose `thresholds` value
    /// (one per item, for example the travel time to it) is within
    /// `threshold_value`. Returns `None` when nothing is within the threshold.
    pub fn threshold_sample(&self, thresholds: &[f64], threshold_value: f64, rng: &mut Random) -> Option<T> {
        let keep: Vec<usize> = (0..self.distribution.len())
            .filter(|i| thresholds.get(*i).is_some_and(|t| *t <= threshold_value))
            .collect();
        if keep.is_empty() {
            return None;
        }
        let weights: Option<Vec<f64>> = self.frequency.as_ref().map(|f| keep.iter().map(|i| f[*i]).collect());
        let chosen = rng.weighted_indices(keep.len(), weights.as_deref(), 1)[0];
        Some(self.distribution[keep[chosen]].clone())
    }
}

/// Model distance between two points, with a scale factor for route detour.
pub fn model_distance(o: &Point, d: &Point, scale: f64) -> f64 {
    o.distance(d) * scale
}

/// Journey time (seconds) for a distance (m) at a speed (m/s, default freight).
pub fn model_journey_time(distance: f64, speed: Option<f64>) -> f64 {
    let default = expected_euclidean_speeds().into_iter().find(|(k, _)| *k == "freight").map(|(_, v)| v).unwrap();
    distance / speed.unwrap_or(default)
}

/// Activity time (seconds) bounded to `[mini, maxi]` (defaults 600, 3600).
pub fn model_activity_time(time: f64, maxi: f64, mini: f64) -> f64 {
    mini.max(time.min(maxi))
}

/// A sampled destination stop.
#[derive(Debug, Clone)]
pub struct Stop {
    /// Position of the stop in the order sampled.
    pub stop: usize,
    /// Zone of the stop.
    pub destination_zone: String,
    /// Point of the stop.
    pub destination_facility: Point,
    /// Modelled distance from the origin.
    pub distance: f64,
}

/// Plans a tour of stops from an origin zone.
pub struct TourPlanner<'a> {
    /// Number of stops on the tour.
    pub stops: usize,
    /// Hour the tour starts.
    pub hour: i64,
    /// Minute the tour starts.
    pub minute: i64,
    /// Zone of the depot the tour starts and ends at.
    pub o_zone: String,
    /// Destination zones and their sampling frequencies.
    pub d_dist: IndexMap<String, f64>,
    /// Chooses a point for the depot and for each stop.
    pub facility_sampler: &'a mut FacilitySampler,
    /// Activity type at the depot.
    pub o_activity: String,
    /// Activity type at each stop.
    pub d_activity: String,
    /// Optional `origin → destination → value` matrix (e.g. distance) and threshold.
    pub threshold_matrix: Option<IndexMap<String, IndexMap<String, f64>>>,
    /// The largest value of the threshold matrix a stop may have from the origin zone.
    pub threshold_value: Option<f64>,
    /// The generator destinations are drawn with. Unseeded unless set.
    pub rng: Random,
}

impl<'a> TourPlanner<'a> {
    /// Set up the planning of one tour: its number of stops, the hour it starts, and the samplers
    /// used to choose where the stops are and how long they take.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        stops: usize,
        hour: i64,
        minute: i64,
        o_zone: &str,
        d_dist: IndexMap<String, f64>,
        facility_sampler: &'a mut FacilitySampler,
        o_activity: &str,
        d_activity: &str,
    ) -> Self {
        TourPlanner {
            stops,
            hour,
            minute,
            o_zone: o_zone.to_string(),
            d_dist,
            facility_sampler,
            o_activity: o_activity.to_string(),
            d_activity: d_activity.to_string(),
            threshold_matrix: None,
            threshold_value: None,
            rng: Random::unseeded(),
        }
    }

    /// Select a destination zone, optionally within a threshold of the origin.
    pub fn d_zone_sample_choice(&mut self) -> Result<Option<String>> {
        match &self.threshold_matrix {
            None => {
                let zones: Vec<String> = self.d_dist.keys().cloned().collect();
                let freq: Vec<f64> = self.d_dist.values().copied().collect();
                Ok(Some(FrequencySampler::new(zones, Some(freq)).sample(&mut self.rng)))
            }
            Some(m) => {
                let row = m.get(&self.o_zone).ok_or_else(|| PamError::NotFound(format!("'{}'", self.o_zone)))?;
                let threshold = self.threshold_value.unwrap_or(f64::INFINITY);
                let within: Vec<(&String, f64)> = self
                    .d_dist
                    .iter()
                    .filter(|(z, _)| row.get(*z).is_some_and(|v| *v <= threshold))
                    .map(|(z, f)| (z, *f))
                    .collect();
                if within.is_empty() {
                    log::warn!("No destinations within this threshold value, change threshold");
                    return Ok(None);
                }
                let zones: Vec<String> = within.iter().map(|(z, _)| (*z).clone()).collect();
                let freq: Vec<f64> = within.iter().map(|(_, f)| *f).collect();
                Ok(Some(FrequencySampler::new(zones, Some(freq)).sample(&mut self.rng)))
            }
        }
    }

    fn sample_destination(&mut self) -> Result<(String, Point)> {
        let d_zone = self
            .d_zone_sample_choice()?
            .ok_or_else(|| PamError::InvalidValue("No destination zone could be sampled".into()))?;
        let d_activity = self.d_activity.clone();
        let facility = self
            .facility_sampler
            .sample_point(&d_zone, &d_activity, None, None, None)?
            .ok_or_else(|| PamError::InvalidValue(format!("No facility could be sampled in zone {d_zone}")))?;
        Ok((d_zone, facility))
    }

    /// Sample destination stops, avoiding the origin and repeated facilities.
    pub fn sample_destinations(&mut self, o_loc: &Point) -> Result<Vec<Stop>> {
        let mut d_seq: Vec<Stop> = Vec::new();
        for stop in 0..self.stops {
            let (mut d_zone, mut d_facility) = self.sample_destination()?;
            while d_facility == *o_loc || d_seq.iter().any(|s| s.destination_facility == d_facility) {
                (d_zone, d_facility) = self.sample_destination()?;
            }
            d_seq.push(Stop {
                stop,
                destination_zone: d_zone,
                distance: model_distance(o_loc, &d_facility, 1.4),
                destination_facility: d_facility,
            });
        }
        Ok(d_seq)
    }

    /// Distance matrix between the origin (index 0) and all stops.
    pub fn create_distance_matrix(&self, o_loc: &Point, d_seq: &[Stop]) -> Vec<Vec<f64>> {
        let mut locs = vec![*o_loc];
        locs.extend(d_seq.iter().map(|s| s.destination_facility));
        locs.iter().map(|a| locs.iter().map(|b| a.distance(b)).collect()).collect()
    }

    /// Greedy (nearest neighbour) travelling salesman tour from node 0 and back.
    pub fn approx_greedy_tsp(&self, dist_matrix: &[Vec<f64>]) -> Vec<usize> {
        let n = dist_matrix.len();
        let mut cycle = vec![0usize];
        let mut remaining: Vec<usize> = (1..n).collect();
        let mut current = 0usize;
        while !remaining.is_empty() {
            let mut best = 0;
            for (k, node) in remaining.iter().enumerate() {
                if dist_matrix[current][*node] < dist_matrix[current][remaining[best]] {
                    best = k;
                }
            }
            current = remaining.remove(best);
            cycle.push(current);
        }
        cycle.push(0);
        cycle
    }

    /// The stops put in the order of a visiting sequence.
    pub fn reorder_destinations(&self, d_seq: &[Stop], seq: &[usize]) -> Vec<Stop> {
        seq[1..seq.len() - 1].iter().map(|order| d_seq[order - 1].clone()).collect()
    }

    /// Sample the origin location and an optimised sequence of stops.
    /// Returns `(origin location, destination zones, destination locations)`.
    pub fn sequence_stops(&mut self) -> Result<(Point, Vec<String>, Vec<Point>)> {
        let (o_zone, o_activity) = (self.o_zone.clone(), self.o_activity.clone());
        let o_loc = self
            .facility_sampler
            .sample_point(&o_zone, &o_activity, None, None, None)?
            .ok_or_else(|| PamError::InvalidValue(format!("No origin facility could be sampled in zone {o_zone}")))?;
        let d_seq = self.sample_destinations(&o_loc)?;
        let dist_matrix = self.create_distance_matrix(&o_loc, &d_seq);
        let seq = self.approx_greedy_tsp(&dist_matrix);
        let ordered = self.reorder_destinations(&d_seq, &seq);
        let d_zones = ordered.iter().map(|s| s.destination_zone.clone()).collect();
        let d_locs = ordered.iter().map(|s| s.destination_facility).collect();
        Ok((o_loc, d_zones, d_locs))
    }

    fn add_activity(
        agent: &mut Person,
        seq: i32,
        act: &str,
        zone: &str,
        loc: Point,
        start: Time,
        end: Time,
    ) -> Result<()> {
        agent.add(Activity {
            seq: Some(seq),
            act: Some(act.into()),
            location: Location { loc: Some(loc), link: None, area: Some(zone.into()) },
            start_time: start,
            end_time: end,
            freq: None,
            selected: 0,
        })
    }

    /// Apply the tour to an agent: an origin activity, then a car leg and a
    /// stop activity for each destination, and a return to the origin.
    pub fn apply(&self, agent: &mut Person, o_loc: Point, d_zones: &[String], d_locs: &[Point]) -> Result<()> {
        if d_locs.is_empty() {
            return Err(PamError::InvalidValue("A tour requires at least one destination".into()));
        }
        let mtdt = Time::from_minutes;
        let mut end_tm = self.hour * 60 + self.minute;
        Self::add_activity(agent, 1, &self.o_activity, &self.o_zone, o_loc, mtdt(0), mtdt(end_tm))?;
        let add_leg = |agent: &mut Person, k: usize, oz: &str, ol: Point, dz: &str, dl: Point, s: i64, e: i64| {
            agent.add(Leg::new(k as i32 + 1, "car", oz, dz, mtdt(s), mtdt(e)).with_locs(ol, dl))
        };
        for k in 0..d_locs.len() {
            let (previous_zone, previous_loc) =
                if k == 0 { (self.o_zone.as_str(), o_loc) } else { (d_zones[k - 1].as_str(), d_locs[k - 1]) };
            let start_tm = end_tm;
            let trip_distance = model_distance(&previous_loc, &d_locs[k], 1.4);
            let trip_duration = model_journey_time(trip_distance, None);
            let activity_duration = model_activity_time(trip_duration, 3600.0, 600.0);
            end_tm += (trip_duration / 60.0) as i64;
            add_leg(agent, k, previous_zone, previous_loc, &d_zones[k], d_locs[k], start_tm, end_tm)?;
            // stop activity (a stop of the origin activity type is treated as an origin activity)
            if self.d_activity == self.o_activity {
                end_tm = self.hour * 60 + self.minute;
                Self::add_activity(agent, 1, &self.d_activity, &d_zones[k], d_locs[k], mtdt(0), mtdt(end_tm))?;
            } else {
                let start = end_tm;
                end_tm += (activity_duration / 60.0) as i64;
                Self::add_activity(
                    agent,
                    k as i32 + 2,
                    &self.d_activity,
                    &d_zones[k],
                    d_locs[k],
                    mtdt(start),
                    mtdt(end_tm),
                )?;
            }
        }
        let k = d_locs.len() - 1;
        let start_tm = end_tm;
        let trip_distance = model_distance(&d_locs[k], &o_loc, 1.4);
        let trip_duration = model_journey_time(trip_distance, None);
        end_tm += (trip_duration / 60.0) as i64;
        add_leg(agent, k + 1, &d_zones[k], d_locs[k], &self.o_zone, o_loc, start_tm, end_tm)?;
        Self::add_activity(agent, k as i32 + 2, &self.o_activity, &self.o_zone, o_loc, mtdt(end_tm), END_OF_DAY)
    }
}

/// Compares the zonal distribution of sampled tour trips with input densities.
#[derive(Debug, Clone)]
pub struct ValidateTourOD {
    /// Per zone: origin trips, destination trips, origin density, destination
    /// density, origin trip density, destination trip density, origin diff,
    /// destination diff.
    pub od_density: IndexMap<String, TourOdRow>,
}

/// For one zone: the trips generated, the densities they were drawn from, and the difference.
#[derive(Debug, Clone, Default)]
pub struct TourOdRow {
    /// Tours starting in the zone.
    pub origin_trips: f64,
    /// Stops in the zone.
    pub destination_trips: f64,
    /// Share of origins expected in the zone.
    pub origin_density: f64,
    /// Share of destinations expected in the zone.
    pub destination_density: f64,
    /// Share of generated tours starting in the zone.
    pub origin_trip_density: f64,
    /// Share of generated stops in the zone.
    pub destination_trip_density: f64,
    /// Generated share of origins less the expected share.
    pub origin_diff: f64,
    /// Generated share of destinations less the expected share.
    pub destination_diff: f64,
}

impl ValidateTourOD {
    /// `trips` rows are `(ozone, dzone, origin activity, destination activity)`.
    pub fn new(
        trips: &[(String, String, String, String)],
        zones: &[String],
        o_dist: &IndexMap<String, f64>,
        d_dist: &IndexMap<String, f64>,
        o_activity: &str,
        d_activity: &str,
    ) -> Self {
        let mut od: IndexMap<String, TourOdRow> = zones.iter().map(|z| (z.clone(), TourOdRow::default())).collect();
        for (ozone, dzone, oact, dact) in trips {
            if oact == o_activity
                && let Some(r) = od.get_mut(ozone)
            {
                r.origin_trips += 1.0;
            }
            if dact == d_activity
                && let Some(r) = od.get_mut(dzone)
            {
                r.destination_trips += 1.0;
            }
        }
        let o_total: f64 = od.values().map(|r| r.origin_trips).sum();
        let d_total: f64 = od.values().map(|r| r.destination_trips).sum();
        for (zone, r) in od.iter_mut() {
            r.origin_density = o_dist.get(zone).copied().unwrap_or(0.0);
            r.destination_density = d_dist.get(zone).copied().unwrap_or(0.0);
            r.origin_trip_density = r.origin_trips / o_total;
            r.destination_trip_density = r.destination_trips / d_total;
            r.origin_diff = r.origin_trip_density - r.origin_density;
            r.destination_diff = r.destination_trip_density - r.destination_density;
        }
        ValidateTourOD { od_density: od }
    }
}
