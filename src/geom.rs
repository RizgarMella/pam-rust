//! Geometry support: reading zone/boundary/facility data, coordinate
//! reference system transforms and GeoJSON output.
use crate::error::{PamError, Result};
use crate::location::Point;
use crate::table::{Cell, Table};
use crate::value::Value;
use geo::{BooleanOps, BoundingRect, Geometry, MultiPolygon, Polygon};
use indexmap::IndexMap;
use std::path::Path;

/// A geometry with attributes.
#[derive(Debug, Clone)]
pub struct GeoFeature {
    /// The shape.
    pub geometry: Geometry<f64>,
    /// The attributes of the feature, by name.
    pub properties: IndexMap<String, Value>,
}

/// A table of geometries with attributes (a minimal GeoDataFrame).
#[derive(Debug, Clone, Default)]
pub struct GeoTable {
    /// The features, in file order.
    pub features: Vec<GeoFeature>,
}

fn json_to_value(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else {
                Value::Float(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        serde_json::Value::String(s) => Value::Str(s.clone()),
        other => Value::Str(other.to_string()),
    }
}

impl GeoTable {
    /// Read a GeoJSON (`.geojson`/`.json`) or ESRI shapefile (`.shp`). With
    /// the matching cargo features, GeoPackage (`.gpkg`) and GeoParquet
    /// (`.parquet`) are read too.
    pub fn read_file(path: &str) -> Result<GeoTable> {
        let ext = Path::new(path).extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        match ext.as_str() {
            "shp" => Self::read_shapefile(path),
            "geojson" | "json" => Self::read_geojson(path),
            "gpkg" => crate::geoformats::read_geopackage(path),
            "parquet" | "geoparquet" => crate::geoformats::read_geoparquet(path),
            other => Err(PamError::InvalidValue(format!(
                "Unsupported geometry file type '.{other}' for {path}: use GeoJSON (.geojson), shapefile (.shp), GeoPackage (.gpkg) or GeoParquet (.parquet)."
            ))),
        }
    }

    /// Read a GeoJSON file.
    pub fn read_geojson(path: &str) -> Result<GeoTable> {
        let text = std::fs::read_to_string(path).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
        Self::from_geojson_str(&text)
    }

    /// Read GeoJSON from text.
    pub fn from_geojson_str(text: &str) -> Result<GeoTable> {
        let gj: geojson::GeoJson = text.parse().map_err(|e: geojson::Error| PamError::InvalidValue(e.to_string()))?;
        let mut features = Vec::new();
        let mut push = |f: geojson::Feature| -> Result<()> {
            let Some(g) = f.geometry else { return Ok(()) };
            let geometry: Geometry<f64> =
                g.try_into().map_err(|e: geojson::Error| PamError::InvalidValue(e.to_string()))?;
            let mut properties = IndexMap::new();
            if let Some(p) = f.properties {
                for (k, v) in p.iter() {
                    properties.insert(k.clone(), json_to_value(v));
                }
            }
            features.push(GeoFeature { geometry, properties });
            Ok(())
        };
        match gj {
            geojson::GeoJson::FeatureCollection(fc) => {
                for f in fc.features {
                    push(f)?;
                }
            }
            geojson::GeoJson::Feature(f) => push(f)?,
            geojson::GeoJson::Geometry(g) => {
                let geometry: Geometry<f64> =
                    g.try_into().map_err(|e: geojson::Error| PamError::InvalidValue(e.to_string()))?;
                features.push(GeoFeature { geometry, properties: IndexMap::new() });
            }
        }
        Ok(GeoTable { features })
    }

    /// Read a shapefile (`.shp`, with its `.dbf` attributes alongside).
    pub fn read_shapefile(path: &str) -> Result<GeoTable> {
        let records = shapefile::read(path).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
        let mut features = Vec::new();
        for (shape, record) in records {
            let geometry: Geometry<f64> =
                shape.try_into().map_err(|_| PamError::InvalidValue(format!("{path}: unsupported shape type")))?;
            let mut properties = IndexMap::new();
            for (name, value) in record {
                use shapefile::dbase::FieldValue as F;
                let v = match value {
                    F::Character(Some(s)) => Value::Str(s),
                    F::Numeric(Some(n)) => {
                        if n.fract() == 0.0 && n.abs() < 9e15 {
                            Value::Int(n as i64)
                        } else {
                            Value::Float(n)
                        }
                    }
                    F::Logical(Some(b)) => Value::Bool(b),
                    F::Float(Some(f)) => Value::Float(f as f64),
                    F::Integer(i) => Value::Int(i as i64),
                    F::Double(d) | F::Currency(d) => Value::Float(d),
                    F::Memo(s) => Value::Str(s),
                    _ => Value::Null,
                };
                properties.insert(name, v);
            }
            features.push(GeoFeature { geometry, properties });
        }
        Ok(GeoTable { features })
    }

    /// The number of features.
    pub fn len(&self) -> usize {
        self.features.len()
    }
    /// True if there are no features.
    pub fn is_empty(&self) -> bool {
        self.features.is_empty()
    }

    /// All polygons merged into one (multi)polygon (geopandas `dissolve`).
    pub fn dissolve(&self) -> MultiPolygon<f64> {
        let mut acc: Option<MultiPolygon<f64>> = None;
        for f in &self.features {
            if let Some(mp) = to_multipolygon(&f.geometry) {
                acc = Some(match acc {
                    None => mp,
                    Some(a) => a.union(&mp),
                });
            }
        }
        acc.unwrap_or_else(|| MultiPolygon::new(vec![]))
    }

    /// Value of a property for each feature, as identifier strings.
    pub fn ids(&self, field: Option<&str>) -> Vec<String> {
        self.features
            .iter()
            .enumerate()
            .map(|(i, f)| match field.and_then(|k| f.properties.get(k)) {
                Some(v) => crate::read::frame::key_str(v),
                None => i.to_string(),
            })
            .collect()
    }
}

/// The polygons of a geometry, or `None` if it has none (a point or line, say).
pub fn to_multipolygon(g: &Geometry<f64>) -> Option<MultiPolygon<f64>> {
    match g {
        Geometry::Polygon(p) => Some(MultiPolygon::new(vec![p.clone()])),
        Geometry::MultiPolygon(mp) => Some(mp.clone()),
        Geometry::Rect(r) => Some(MultiPolygon::new(vec![r.to_polygon()])),
        Geometry::Triangle(t) => Some(MultiPolygon::new(vec![t.to_polygon()])),
        Geometry::GeometryCollection(gc) => {
            let mut polys: Vec<Polygon<f64>> = Vec::new();
            for g in gc.iter() {
                if let Some(mp) = to_multipolygon(g) {
                    polys.extend(mp.0);
                }
            }
            if polys.is_empty() { None } else { Some(MultiPolygon::new(polys)) }
        }
        _ => None,
    }
}

/// Bounding box `(min_x, min_y, max_x, max_y)`.
pub fn bounds(g: &Geometry<f64>) -> Option<(f64, f64, f64, f64)> {
    g.bounding_rect().map(|r| (r.min().x, r.min().y, r.max().x, r.max().y))
}

/// A coordinate transform between two EPSG coordinate reference systems.
pub struct Transformer {
    from: proj4rs::Proj,
    to: proj4rs::Proj,
}

fn epsg_code(crs: &str) -> Result<u16> {
    let t = crs.trim();
    let code = t.rsplit(':').next().unwrap_or(t);
    code.parse::<u16>().map_err(|_| {
        PamError::InvalidValue(format!("Unsupported CRS '{crs}': expected an EPSG code such as 'EPSG:27700'"))
    })
}

fn proj_for(crs: &str) -> Result<proj4rs::Proj> {
    let code = epsg_code(crs)?;
    let def = crs_definitions::from_code(code)
        .ok_or_else(|| PamError::InvalidValue(format!("Unknown EPSG code {code} for CRS '{crs}'")))?;
    proj4rs::Proj::from_proj_string(def.proj4).map_err(|e| PamError::InvalidValue(format!("CRS '{crs}': {e}")))
}

impl Transformer {
    /// A transformer between two coordinate systems, each given by EPSG code (for example
    /// `"EPSG:27700"`).
    pub fn new(from_crs: &str, to_crs: &str) -> Result<Transformer> {
        Ok(Transformer { from: proj_for(from_crs)?, to: proj_for(to_crs)? })
    }
    /// Move a point from the first coordinate system to the second.
    pub fn transform(&self, p: Point) -> Result<Point> {
        let mut pt = (p.x, p.y, 0.0);
        if self.from.is_latlong() {
            pt.0 = pt.0.to_radians();
            pt.1 = pt.1.to_radians();
        }
        proj4rs::transform::transform(&self.from, &self.to, &mut pt)
            .map_err(|e| PamError::InvalidValue(format!("coordinate transform failed: {e}")))?;
        if self.to.is_latlong() {
            pt.0 = pt.0.to_degrees();
            pt.1 = pt.1.to_degrees();
        }
        Ok(Point::new(pt.0, pt.1))
    }
    /// True if the second coordinate system is in degrees of longitude and latitude.
    pub fn to_is_latlong(&self) -> bool {
        self.to.is_latlong()
    }
}

/// Geometry attached to an output row.
#[derive(Debug, Clone, PartialEq)]
pub enum RowGeometry {
    /// A single point (a household, a person or an activity).
    Point(Point),
    /// A straight line between two points (a leg).
    Line(Point, Point),
}

/// C `%.15g` number formatting (as GDAL writes coordinates and reals).
pub fn fmt_g15(x: f64) -> String {
    if x == 0.0 {
        return "0.0".into();
    }
    let s = format!("{:.14e}", x);
    let (mant, exp) = s.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    if !(-5..15).contains(&exp) {
        let m = mant.trim_end_matches('0').trim_end_matches('.');
        let sign = if exp < 0 { '-' } else { '+' };
        return format!("{m}e{sign}{:02}", exp.abs());
    }
    let decimals = (14 - exp).max(0) as usize;
    let mut out = format!("{:.*}", decimals, x);
    if out.contains('.') {
        out = out.trim_end_matches('0').to_string();
        if out.ends_with('.') {
            out.push('0');
        }
    } else {
        out.push_str(".0");
    }
    out
}

/// Coordinates as GDAL writes them: 15 decimal places, trailing zeros trimmed.
fn fmt_coord(x: f64, _geographic: bool) -> String {
    let mut out = format!("{x:.15}");
    out = out.trim_end_matches('0').to_string();
    if out.ends_with('.') {
        out.push('0');
    }
    out
}

fn json_str(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

/// A GeoJSON file written a feature at a time, laid out as GDAL does.
pub struct GeoJsonWriter {
    out: std::io::BufWriter<std::fs::File>,
    transformer: Option<Transformer>,
    geographic: bool,
    features: usize,
}

impl GeoJsonWriter {
    /// Start the file. `crs` is the coordinate system of the geometries; if `to_crs` is
    /// given too they are reprojected to it.
    pub fn create(path: &str, crs: Option<&str>, to_crs: Option<&str>) -> Result<GeoJsonWriter> {
        use std::io::Write;
        let transformer = match (crs, to_crs) {
            (Some(from), Some(to)) => Some(Transformer::new(from, to)?),
            _ => None,
        };
        let out_crs = if crs.is_some() { to_crs.or(crs) } else { None };
        let geographic = transformer.as_ref().map(|t| t.to_is_latlong()).unwrap_or(false);
        let name = Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("layer");
        let mut head = String::new();
        head.push_str("{\n\"type\": \"FeatureCollection\",\n");
        head.push_str(&format!("\"name\": {},\n", json_str(name)));
        if let Some(c) = out_crs {
            let code = epsg_code(c)?;
            let urn = if code == 4326 {
                "urn:ogc:def:crs:OGC:1.3:CRS84".to_string()
            } else {
                format!("urn:ogc:def:crs:EPSG::{code}")
            };
            let named = format!("{{ \"type\": \"name\", \"properties\": {{ \"name\": \"{urn}\" }} }}");
            head.push_str(&format!("\"crs\": {named},\n"));
        }
        head.push_str("\"features\": [\n");
        let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
        out.write_all(head.as_bytes())?;
        Ok(GeoJsonWriter { out, transformer, geographic, features: 0 })
    }
    fn point(&self, p: &Point) -> Result<Point> {
        match &self.transformer {
            Some(t) => t.transform(*p),
            None => Ok(*p),
        }
    }
    /// Write one feature: its cells under their column names, and its geometry (null if it
    /// has none). `real` says, for each column, whether its whole numbers are written as
    /// reals: a numeric column with missing values or decimals is.
    pub fn feature(
        &mut self,
        columns: &[String],
        cells: &[&Cell],
        real: &[bool],
        geometry: Option<&RowGeometry>,
    ) -> Result<()> {
        use std::io::Write;
        let mut props: Vec<String> = Vec::new();
        for (c, (col, cell)) in columns.iter().zip(cells).enumerate() {
            let v = match cell {
                Cell::Null => "null".to_string(),
                Cell::Bool(b) => b.to_string(),
                Cell::Int(i) => {
                    if real[c] {
                        crate::text::float_str(*i as f64)
                    } else {
                        i.to_string()
                    }
                }
                Cell::Float(f) => crate::text::float_str(*f),
                Cell::Str(s) => json_str(s),
                Cell::DateTime(t) => {
                    format!("\"{}T{:02}:{:02}:{:02}\"", t.date_str(), t.hour(), t.minute(), t.second())
                }
            };
            props.push(format!("{}: {v}", json_str(col)));
        }
        let geographic = self.geographic;
        let geom = match geometry {
            None => "null".to_string(),
            Some(RowGeometry::Point(p)) => {
                let p = self.point(p)?;
                format!(
                    "{{ \"type\": \"Point\", \"coordinates\": [ {}, {} ] }}",
                    fmt_coord(p.x, geographic),
                    fmt_coord(p.y, geographic)
                )
            }
            Some(RowGeometry::Line(a, b)) => {
                let (a, b) = (self.point(a)?, self.point(b)?);
                format!(
                    "{{ \"type\": \"LineString\", \"coordinates\": [ [ {}, {} ], [ {}, {} ] ] }}",
                    fmt_coord(a.x, geographic),
                    fmt_coord(a.y, geographic),
                    fmt_coord(b.x, geographic),
                    fmt_coord(b.y, geographic)
                )
            }
        };
        // a comma closes every feature but the last, so it is written when the next one comes
        if self.features > 0 {
            self.out.write_all(b",\n")?;
        }
        self.features += 1;
        let properties = props.join(", ");
        write!(self.out, "{{ \"type\": \"Feature\", \"properties\": {{ {properties} }}, \"geometry\": {geom} }}")?;
        Ok(())
    }
    /// Close the list of features and the file.
    pub fn finish(mut self) -> Result<()> {
        use std::io::Write;
        if self.features > 0 {
            self.out.write_all(b"\n")?;
        }
        self.out.write_all(b"]\n}\n")?;
        self.out.flush()?;
        Ok(())
    }
}

/// Write a table and matching row geometries as GeoJSON, laid out as GDAL does.
/// Rows without a geometry are written with a null geometry.
pub fn write_geojson(
    table: &Table,
    geometries: &[Option<RowGeometry>],
    path: &str,
    crs: Option<&str>,
    to_crs: Option<&str>,
) -> Result<()> {
    // a numeric column with missing values or floats is written as reals
    let real: Vec<bool> = (0..table.columns.len())
        .map(|c| {
            let any_float = table.rows.iter().any(|r| matches!(r[c], Cell::Float(_)));
            let any_null = table.rows.iter().any(|r| r[c].is_null());
            let any_int = table.rows.iter().any(|r| matches!(r[c], Cell::Int(_)));
            any_float || (any_null && any_int)
        })
        .collect();
    let mut writer = GeoJsonWriter::create(path, crs, to_crs)?;
    for (i, row) in table.rows.iter().enumerate() {
        let cells: Vec<&Cell> = row.iter().collect();
        writer.feature(&table.columns, &cells, &real, geometries.get(i).and_then(|g| g.as_ref()))?;
    }
    writer.finish()
}
