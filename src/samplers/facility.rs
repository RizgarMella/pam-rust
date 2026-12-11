//! Facility sampler: sample activity locations from facility data.
use super::spatial::RandomPointSampler;
use crate::core::{LocationSampler, SampleContext};
use crate::error::{PamError, Result};
use crate::geom::GeoTable;
use crate::location::Point;
use crate::random::Random;
use crate::read::frame::key_str;
use crate::text::float_str;
use crate::time::Delta;
use crate::variables::{SMALL_VALUE, TRANSIT_MODES, expected_euclidean_speeds};
use crate::xml::{Element, XmlWriter, create_crs_attribute};
use geo::{Contains, Geometry, Intersects};
use indexmap::IndexMap;

/// Options for building a [`FacilitySampler`].
#[derive(Debug, Clone)]
pub struct FacilitySamplerOptions {
    /// Facilities property holding the activity type (default `activity`).
    pub activity_field: String,
    /// Facilities property used as the facility id (default: row position).
    pub facility_id_field: Option<String>,
    /// Zones property used as the zone id (default: row position).
    pub zone_id_field: Option<String>,
    /// Subset of activities to be considered (default: all in the facilities data).
    pub activities: Option<Vec<String>>,
    /// Record sampled facilities for a MATSim facilities xml output.
    pub build_xml: bool,
    /// Fail hard if a sample cannot be found.
    pub fail: bool,
    /// Default to a random point in the zone when an activity is missing.
    pub random_default: bool,
    /// Facilities property holding facility weights (e.g. floorspace).
    pub weight_on: Option<String>,
    /// Maximum walking distance from a transit stop (uses the `transit` property).
    pub max_walk: Option<f64>,
    /// Modes the maximum walk distance applies to. Defaults to bus, rail, pt and subway.
    pub transit_modes: Option<Vec<String>>,
    /// Euclidean speeds by mode (m/s); must include `average`.
    pub expected_euclidean_speeds: Option<IndexMap<String, f64>>,
    /// Seed for the random default sampler.
    pub seed: Option<u64>,
}

impl Default for FacilitySamplerOptions {
    fn default() -> Self {
        FacilitySamplerOptions {
            activity_field: "activity".into(),
            facility_id_field: None,
            zone_id_field: None,
            activities: None,
            build_xml: true,
            fail: true,
            random_default: true,
            weight_on: None,
            max_walk: None,
            transit_modes: None,
            expected_euclidean_speeds: None,
            seed: None,
        }
    }
}

struct Candidates {
    points: Vec<(String, Point)>,
    weights: Option<Vec<f64>>,
    transit: Option<Vec<f64>>,
    /// position within the current shuffled cycle (simple sampler)
    cursor: usize,
    started: bool,
}

/// Sampler of facility locations by zone and activity.
///
/// If a zone id is missing the sampler cannot default to a random sample, so
/// it returns `None` or fails as per the `fail` flag.
pub struct FacilitySampler {
    samplers: IndexMap<String, IndexMap<String, Option<Candidates>>>,
    /// The activity types the sampler knows about.
    pub activities: Vec<String>,
    opts: FacilitySamplerOptions,
    transit_modes: Vec<String>,
    speeds: IndexMap<String, f64>,
    random_sampler: Option<RandomPointSampler>,
    rng: Random,
    /// Sampled facilities: id → (location, activity).
    pub facilities: IndexMap<String, (Point, String)>,
    index_counter: usize,
    error_counter: usize,
    /// Activity types that draw from the facilities of another type.
    stand_ins: IndexMap<String, String>,
}

fn point_of(g: &Geometry<f64>) -> Option<Point> {
    match g {
        Geometry::Point(p) => Some(Point::from(*p)),
        Geometry::MultiPoint(mp) => mp.0.first().map(|p| Point::from(*p)),
        _ => None,
    }
}

/// The activity type of facility `i`.
fn activity_of(facilities: &GeoTable, i: usize, activity_field: &str) -> Result<String> {
    facilities.features[i]
        .properties
        .get(activity_field)
        .map(key_str)
        .ok_or_else(|| PamError::NotFound(format!("'{activity_field}'")))
}

/// A numeric property of facility `i`.
fn number_of(facilities: &GeoTable, i: usize, field: &str) -> Result<f64> {
    facilities.features[i]
        .properties
        .get(field)
        .and_then(|v| v.as_f64())
        .ok_or_else(|| PamError::NotFound(format!("'{field}'")))
}

/// Spatial join: the facilities (by row) in each zone, by activity type.
/// A facility belongs to the zones that contain it, or failing that to the
/// zones it touches.
fn facilities_by_zone(
    facilities: &GeoTable,
    zones: &GeoTable,
    opts: &FacilitySamplerOptions,
) -> Result<IndexMap<String, IndexMap<String, Vec<usize>>>> {
    let zone_ids = zones.ids(opts.zone_id_field.as_deref());
    let mut joined: IndexMap<String, IndexMap<String, Vec<usize>>> = IndexMap::new();
    // bounding boxes rule most zones out cheaply
    let zone_rects: Vec<Option<geo::Rect<f64>>> =
        zones.features.iter().map(|z| geo::BoundingRect::bounding_rect(&z.geometry)).collect();
    for (fi, f) in facilities.features.iter().enumerate() {
        let Some(p) = point_of(&f.geometry) else { continue };
        let gp = p.to_geo();
        let in_rect = |zi: usize| {
            zone_rects[zi].is_some_and(|r| p.x >= r.min().x && p.x <= r.max().x && p.y >= r.min().y && p.y <= r.max().y)
        };
        let mut matches: Vec<usize> =
            (0..zones.len()).filter(|zi| in_rect(*zi) && zones.features[*zi].geometry.contains(&gp)).collect();
        if matches.is_empty() {
            matches =
                (0..zones.len()).filter(|zi| in_rect(*zi) && zones.features[*zi].geometry.intersects(&gp)).collect();
        }
        let act = activity_of(facilities, fi, &opts.activity_field)?;
        for zi in matches {
            joined.entry(zone_ids[zi].clone()).or_default().entry(act.clone()).or_default().push(fi);
        }
    }
    Ok(joined)
}

/// The facilities to draw from for one zone and activity (`rows` of the
/// facilities table), with their weights and transit distances if used.
fn candidates(
    facilities: &GeoTable,
    facility_ids: &[String],
    rows: &[usize],
    opts: &FacilitySamplerOptions,
) -> Result<Candidates> {
    let points: Vec<(String, Point)> = rows
        .iter()
        .map(|fi| (facility_ids[*fi].clone(), point_of(&facilities.features[*fi].geometry).unwrap()))
        .collect();
    let (weights, transit) = match &opts.weight_on {
        Some(w) => {
            let weights = rows.iter().map(|fi| number_of(facilities, *fi, w)).collect::<Result<Vec<f64>>>()?;
            let transit = match opts.max_walk {
                Some(_) => {
                    Some(rows.iter().map(|fi| number_of(facilities, *fi, "transit")).collect::<Result<Vec<f64>>>()?)
                }
                None => None,
            };
            (Some(weights), transit)
        }
        None => (None, None),
    };
    Ok(Candidates { points, weights, transit, cursor: 0, started: false })
}

impl FacilitySampler {
    /// Build a sampler from facility points (each with an activity type)
    /// and zone polygons. Facilities are grouped by the zone they fall in
    /// and by activity, ready to be drawn from.
    pub fn new(facilities: &GeoTable, zones: &GeoTable, opts: FacilitySamplerOptions) -> Result<Self> {
        let activities = match &opts.activities {
            Some(a) => a.clone(),
            None => {
                let mut acts: Vec<String> = Vec::new();
                for i in 0..facilities.len() {
                    let a = activity_of(facilities, i, &opts.activity_field)?;
                    if !acts.contains(&a) {
                        acts.push(a);
                    }
                }
                acts
            }
        };
        let joined = facilities_by_zone(facilities, zones, &opts)?;
        let facility_ids = facilities.ids(opts.facility_id_field.as_deref());
        let mut samplers: IndexMap<String, IndexMap<String, Option<Candidates>>> = IndexMap::new();
        for (zone, zone_facs) in &joined {
            let mut by_act = IndexMap::new();
            for act in &activities {
                let c = match zone_facs.get(act) {
                    None => None,
                    Some(rows) => Some(candidates(facilities, &facility_ids, rows, &opts)?),
                };
                by_act.insert(act.clone(), c);
            }
            samplers.insert(zone.clone(), by_act);
        }

        let opts_seed = opts.seed;
        let random_sampler = opts
            .random_default
            .then(|| RandomPointSampler::new(zones, opts.zone_id_field.as_deref(), 100, opts.fail, opts.seed));
        let transit_modes =
            opts.transit_modes.clone().unwrap_or_else(|| TRANSIT_MODES.iter().map(|s| s.to_string()).collect());
        let speeds = opts
            .expected_euclidean_speeds
            .clone()
            .unwrap_or_else(|| expected_euclidean_speeds().into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        Ok(FacilitySampler {
            samplers,
            activities,
            opts,
            transit_modes,
            speeds,
            random_sampler,
            rng: Random::new(opts_seed),
            facilities: IndexMap::new(),
            index_counter: 0,
            error_counter: 0,
            stand_ins: IndexMap::new(),
        })
    }

    /// Let activities of type `activity` draw from the facilities of type `other`, zone by
    /// zone, as if they were the same type: for an activity type the facilities data has no
    /// entries for, such as business trips that go where work does. The two share one
    /// sequence of draws. Fails if `other` is not a type the sampler knows, or if `activity`
    /// has facilities of its own.
    pub fn use_facilities_of(&mut self, activity: &str, other: &str) -> Result<()> {
        if !self.activities.iter().any(|a| a == other) || self.stand_ins.contains_key(other) {
            return Err(PamError::NotFound(format!("'{other}' is not an activity type with facilities")));
        }
        if self.activities.iter().any(|a| a == activity) {
            return Err(PamError::InvalidValue(format!("'{activity}' has facilities of its own")));
        }
        self.stand_ins.insert(activity.to_string(), other.to_string());
        Ok(())
    }

    /// The activity types that draw from another type's facilities, with the type they use.
    pub fn stand_ins(&self) -> &IndexMap<String, String> {
        &self.stand_ins
    }

    /// Forget the facilities sampled so far.
    pub fn clear(&mut self) {
        self.facilities.clear();
    }

    /// Save the facilities found for each zone and activity (the result of
    /// the spatial join, which is the slow part of building a sampler).
    pub fn export_activity_areas(&self, filepath: &str) -> Result<()> {
        let mut zones = serde_json::Map::new();
        for (zone, by_act) in &self.samplers {
            let mut acts = serde_json::Map::new();
            for (act, candidates) in by_act {
                let value = match candidates {
                    None => serde_json::Value::Null,
                    Some(c) => serde_json::json!({
                        "ids": c.points.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
                        "x": c.points.iter().map(|(_, p)| p.x).collect::<Vec<_>>(),
                        "y": c.points.iter().map(|(_, p)| p.y).collect::<Vec<_>>(),
                        "weights": c.weights,
                        "transit": c.transit,
                    }),
                };
                acts.insert(act.clone(), value);
            }
            zones.insert(zone.clone(), serde_json::Value::Object(acts));
        }
        let doc = serde_json::json!({ "pam_activity_areas": 1, "activities": self.activities, "zones": zones });
        std::fs::write(filepath, doc.to_string())?;
        Ok(())
    }

    /// Replace the sampler's facilities with those saved by
    /// [`FacilitySampler::export_activity_areas`].
    pub fn load_activity_areas(&mut self, filepath: &str) -> Result<()> {
        let bad = || PamError::InvalidValue(format!("{filepath} is not a saved set of activity areas"));
        let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(filepath)?)?;
        if doc.get("pam_activity_areas").and_then(|v| v.as_u64()) != Some(1) {
            return Err(bad());
        }
        let floats = |v: Option<&serde_json::Value>| -> Option<Vec<f64>> {
            v?.as_array().map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
        };
        let mut samplers = IndexMap::new();
        for (zone, acts) in doc.get("zones").and_then(|z| z.as_object()).ok_or_else(bad)? {
            let mut by_act = IndexMap::new();
            for (act, c) in acts.as_object().ok_or_else(bad)? {
                let candidates = if c.is_null() {
                    None
                } else {
                    let ids = c.get("ids").and_then(|v| v.as_array()).ok_or_else(bad)?;
                    let (x, y) = (floats(c.get("x")).ok_or_else(bad)?, floats(c.get("y")).ok_or_else(bad)?);
                    if x.len() != ids.len() || y.len() != ids.len() {
                        return Err(bad());
                    }
                    let points = ids
                        .iter()
                        .zip(x.iter().zip(&y))
                        .map(|(id, (x, y))| (id.as_str().unwrap_or_default().to_string(), Point::new(*x, *y)))
                        .collect();
                    Some(Candidates {
                        points,
                        weights: floats(c.get("weights")),
                        transit: floats(c.get("transit")),
                        cursor: 0,
                        started: false,
                    })
                };
                by_act.insert(act.clone(), candidates);
            }
            samplers.insert(zone.clone(), by_act);
        }
        self.activities = doc
            .get("activities")
            .and_then(|a| a.as_array())
            .ok_or_else(bad)?
            .iter()
            .filter_map(|a| a.as_str().map(|s| s.to_string()))
            .collect();
        self.samplers = samplers;
        Ok(())
    }

    /// Sample a point in the given zone for the given activity.
    pub fn sample_point(
        &mut self,
        location_idx: &str,
        activity: &str,
        mode: Option<&str>,
        previous_duration: Option<Delta>,
        previous_loc: Option<Point>,
    ) -> Result<Option<Point>> {
        let (idx, loc) = self.sample_facility(location_idx, activity, 1000, mode, previous_duration, previous_loc)?;
        if let (Some(idx), true) = (idx, self.opts.build_xml)
            && let Some(loc) = loc
        {
            self.facilities.insert(idx, (loc, activity.to_string()));
        }
        Ok(loc)
    }

    fn random_default(&mut self, location_idx: &str) -> Result<(Option<String>, Option<Point>)> {
        let idx = format!("_{}", self.index_counter);
        self.index_counter += 1;
        let loc = self.random_sampler.as_mut().unwrap().sample_point(location_idx)?;
        Ok((Some(idx), loc))
    }

    /// Sample a facility id and location. If a zone or activity is missing,
    /// can return a random location within the zone.
    pub fn sample_facility(
        &mut self,
        location_idx: &str,
        activity: &str,
        patience: usize,
        mode: Option<&str>,
        previous_duration: Option<Delta>,
        previous_loc: Option<Point>,
    ) -> Result<(Option<String>, Option<Point>)> {
        let stand_in = self.stand_ins.get(activity).cloned();
        let activity = stand_in.as_deref().unwrap_or(activity);
        if !self.samplers.contains_key(location_idx) {
            if self.opts.random_default {
                return self.random_default(location_idx);
            }
            if self.opts.fail {
                return Err(PamError::OutOfRange(format!("Cannot find idx: {location_idx} in facilities sampler")));
            }
            return Ok((None, None));
        }
        let has_sampler = match self.samplers[location_idx].get(activity) {
            Some(s) => s.is_some(),
            None => return Err(PamError::NotFound(format!("'{activity}'"))),
        };
        if !has_sampler {
            self.error_counter += 1;
            if self.error_counter >= patience {
                return Err(PamError::InvalidInput(format!("Failures to sample, exceeded patience of {patience}.")));
            }
            if self.opts.random_default {
                return self.random_default(location_idx);
            }
            if self.opts.fail {
                return Err(PamError::InvalidInput(format!(
                    "Cannot find activity: {activity} in location: {location_idx}, consider allowing random default."
                )));
            }
            return Ok((None, None));
        }
        self.error_counter = 0;
        let max_walk = self.opts.max_walk;
        let c = self.samplers[location_idx][activity].as_mut().unwrap();
        if c.weights.is_none() {
            // simple sampler: endlessly yield shuffled candidates
            if !c.started {
                c.started = true;
                c.cursor = c.points.len();
            }
            if c.cursor >= c.points.len() {
                self.rng.shuffle(&mut c.points);
                c.cursor = 0;
            }
            let (id, p) = c.points[c.cursor].clone();
            c.cursor += 1;
            return Ok((Some(id), Some(p)));
        }
        // weighted sampler (with replacement)
        let mut weights = c.weights.clone().unwrap();
        if let (Some(transit), Some(m)) = (&c.transit, mode)
            && self.transit_modes.iter().any(|t| t == m)
        {
            let max_walk = max_walk.unwrap_or(f64::INFINITY);
            for (w, t) in weights.iter_mut().zip(transit) {
                if *t > max_walk {
                    *w *= SMALL_VALUE;
                }
            }
        }
        if let Some(prev) = previous_loc {
            let speed = mode
                .and_then(|m| self.speeds.get(m))
                .or_else(|| self.speeds.get("average"))
                .copied()
                .ok_or_else(|| PamError::NotFound("'average'".into()))?;
            let duration = previous_duration.ok_or_else(|| {
                PamError::WrongKind("previous_duration is required when previous_loc is given".into())
            })?;
            let expected_distance = duration.total_seconds() * speed;
            for (w, (_, p)) in weights.iter_mut().zip(&c.points) {
                let mut dw = (prev.distance(p) - expected_distance).abs();
                if dw == 0.0 {
                    dw = SMALL_VALUE;
                }
                *w /= dw.powi(2);
            }
        }
        let total: f64 = weights.iter().sum();
        for w in weights.iter_mut() {
            *w /= total;
        }
        let i = self.rng.weighted_index(&weights);
        let (id, p) = c.points[i].clone();
        Ok((Some(id), Some(p)))
    }

    /// Write the sampled facilities to MATSim facilities xml.
    pub fn write_facilities_xml(
        &self,
        path: &str,
        comment: Option<&str>,
        coordinate_reference_system: Option<&str>,
    ) -> Result<()> {
        let mut w = XmlWriter::create(path)?;
        w.declaration()?;
        w.raw("<!DOCTYPE facilities SYSTEM \"http://matsim.org/files/dtd/facilities_v1.dtd\">\n")?;
        w.start("facilities", &[])?;
        if let Some(c) = comment.filter(|c| !c.is_empty()) {
            w.comment(c)?;
        }
        if let Some(crs) = coordinate_reference_system {
            w.element_pretty(&create_crs_attribute(crs))?;
        }
        for (i, (loc, act)) in &self.facilities {
            let mut e =
                Element::with_attrs("facility", &[("id", i), ("x", &float_str(loc.x)), ("y", &float_str(loc.y))]);
            e.push(Element::with_attrs("activity", &[("type", act)]));
            w.element_pretty(&e)?;
        }
        w.end("facilities")?;
        w.finish()
    }
}

impl LocationSampler for FacilitySampler {
    fn sample(&mut self, area: &str, activity: &str, ctx: &SampleContext) -> Result<Option<Point>> {
        self.sample_point(area, activity, ctx.mode, ctx.previous_duration, ctx.previous_loc)
    }
}

/// Euclidean distance between two points.
pub fn euclidean_distance(p1: &Point, p2: &Point) -> f64 {
    p1.distance(p2)
}
