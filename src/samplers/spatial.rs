//! Spatial samplers: random points within geometries.
use crate::core::{LocationSampler, SampleContext};
use crate::error::{PamError, Result};
use crate::geom::{GeoTable, bounds};
use crate::location::Point;
use crate::random::Random;
use geo::{Area, Contains, Euclidean, Geometry, InterpolatableLine, LineString, Polygon};
use indexmap::IndexMap;

/// Returns randomly placed points within given geometries.
///
/// Polygons are sampled by drawing within the bounding box until a point is
/// within the geometry (up to `patience` attempts).
pub struct RandomPointSampler {
    geoms: IndexMap<String, Geometry<f64>>,
    /// How many random draws to try before giving up on a geometry.
    pub patience: usize,
    /// Return an error when no point can be found, rather than `None`.
    pub fail: bool,
    /// The generator the points are drawn from.
    pub rng: Random,
}

impl RandomPointSampler {
    /// `id_field` names the property holding each geometry's id; if `None`
    /// the row position is used.
    pub fn new(geoms: &GeoTable, id_field: Option<&str>, patience: usize, fail: bool, seed: Option<u64>) -> Self {
        let ids = geoms.ids(id_field);
        let geoms = ids.into_iter().zip(geoms.features.iter().map(|f| f.geometry.clone())).collect();
        RandomPointSampler { geoms, patience, fail, rng: Random::new(seed) }
    }

    /// A random point within the geometry named `idx`.
    pub fn sample_point(&mut self, idx: &str) -> Result<Option<Point>> {
        let RandomPointSampler { geoms, patience, fail, rng } = self;
        let Some(geom) = geoms.get(idx) else {
            if *fail {
                return Err(PamError::OutOfRange(format!("Cannot find idx: {idx} in geoms index")));
            }
            return Ok(None);
        };
        let point = match geom {
            Geometry::Polygon(p) => Some(point_in_polygon(p, *patience, rng)),
            Geometry::MultiPolygon(mp) => {
                let weights: Vec<f64> = mp.iter().map(|p| p.unsigned_area()).collect();
                let i = rng.weighted_index(&weights);
                Some(point_in_polygon(&mp.0[i], *patience, rng))
            }
            Geometry::LineString(l) => point_on_line(rng, l),
            Geometry::Line(l) => point_on_line(rng, &LineString::from(vec![l.start, l.end])),
            Geometry::MultiLineString(ml) => {
                let i = rng.index(ml.0.len());
                point_on_line(rng, &ml.0[i])
            }
            Geometry::Point(p) => Some(Point::from(*p)),
            Geometry::MultiPoint(mp) => {
                let i = rng.index(mp.0.len());
                Some(Point::from(mp.0[i]))
            }
            other => bounds(other)
                .map(|(min_x, min_y, max_x, max_y)| Point::new(rng.uniform(min_x, max_x), rng.uniform(min_y, max_y))),
        };
        if point.is_none() && *fail {
            return Err(PamError::GaveUp(format!("Failed to sample point for geom idx: {idx}")));
        }
        Ok(point)
    }
}

/// A point a random proportion of the way along a line.
fn point_on_line(rng: &mut Random, geom: &LineString<f64>) -> Option<Point> {
    let f = rng.unit();
    geom.point_at_ratio_from_start(&Euclidean, f).map(Point::from)
}

/// A random point within a polygon: points are drawn in its bounding box
/// until one falls inside. After `patience` attempts the next draw is
/// returned whether or not it is inside.
fn point_in_polygon(geom: &Polygon<f64>, patience: usize, rng: &mut Random) -> Point {
    let (min_x, min_y, max_x, max_y) = bounds(&Geometry::Polygon(geom.clone())).unwrap_or((0.0, 0.0, 0.0, 0.0));
    for _ in 0..patience {
        let p = Point::new(rng.uniform(min_x, max_x), rng.uniform(min_y, max_y));
        if geom.contains(&p.to_geo()) {
            return p;
        }
    }
    Point::new(rng.uniform(min_x, max_x), rng.uniform(min_y, max_y))
}

impl LocationSampler for RandomPointSampler {
    fn sample(&mut self, area: &str, _activity: &str, _ctx: &SampleContext) -> Result<Option<Point>> {
        self.sample_point(area)
    }
}

/// Samples random points within named regions of a geometry file, falling
/// back to a default region for unknown names.
pub struct GeometryRandomSampler {
    geoms: IndexMap<String, Geometry<f64>>,
    /// The region used for names that are not in the file.
    pub default_region: String,
    /// The generator the points are drawn from.
    pub rng: Random,
}

impl GeometryRandomSampler {
    /// Read the regions from a geometry file. `geometry_name_column` is the property holding each
    /// region's name.
    pub fn new(geo_df_file: &str, geometry_name_column: &str, default_region: &str, seed: Option<u64>) -> Result<Self> {
        let table = GeoTable::read_file(geo_df_file)?;
        let ids = table.ids(Some(geometry_name_column));
        let geoms: IndexMap<String, Geometry<f64>> =
            ids.into_iter().zip(table.features.iter().map(|f| f.geometry.clone())).collect();
        if !geoms.contains_key(default_region) {
            return Err(PamError::NotFound(format!("'{default_region}'")));
        }
        Ok(GeometryRandomSampler { geoms, default_region: default_region.to_string(), rng: Random::new(seed) })
    }

    /// Randomly sample a point within a region.
    pub fn sample_point(&mut self, geo_region: &str, patience: usize) -> Result<Point> {
        let geom = match self.geoms.get(geo_region) {
            Some(g) => g,
            None => {
                println!("Unknown region: {geo_region}, sampling from {}", self.default_region);
                &self.geoms[&self.default_region]
            }
        };
        let (min_x, min_y, max_x, max_y) = bounds(geom).unwrap_or((0.0, 0.0, 0.0, 0.0));
        let mut found = None;
        for _ in 0..patience {
            let p = Point::new(self.rng.uniform(min_x, max_x), self.rng.uniform(min_y, max_y));
            if geom.contains(&p.to_geo()) {
                found = Some(p);
                break;
            }
        }
        found.ok_or_else(|| {
            PamError::GaveUp(format!("unable to sample point from geometry:{geo_region} with {patience} attempts"))
        })
    }
}
