//! Geospatial file formats besides GeoJSON and shapefile.
//!
//! * GeoPackage (`.gpkg`) reading and writing needs the `gpkg` cargo feature.
//! * GeoParquet (`.parquet`) reading and writing needs the `geoparquet`
//!   cargo feature.
//!
//! Without the feature the functions return an error saying how to enable it.
use crate::error::{PamError, Result};
use crate::geom::{GeoTable, RowGeometry, Transformer};
use crate::location::Point;
use crate::table::Table;
use geo::Geometry;

/// Geospatial output format of tabular outputs with geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeoFormat {
    /// GeoJSON text (`.geojson`).
    GeoJson,
    /// GeoPackage, a SQLite file (`.gpkg`). Needs the `gpkg` feature.
    GeoPackage,
    /// GeoParquet (`.parquet`). Needs the `geoparquet` feature.
    GeoParquet,
}

impl GeoFormat {
    /// File extension, including the dot.
    pub fn extension(self) -> &'static str {
        match self {
            GeoFormat::GeoJson => ".geojson",
            GeoFormat::GeoPackage => ".gpkg",
            GeoFormat::GeoParquet => ".parquet",
        }
    }
    /// Parse a format name: `geojson`, `gpkg` or `geoparquet`.
    pub fn parse(name: &str) -> Result<GeoFormat> {
        match name {
            "geojson" => Ok(GeoFormat::GeoJson),
            "gpkg" => Ok(GeoFormat::GeoPackage),
            "geoparquet" => Ok(GeoFormat::GeoParquet),
            other => Err(PamError::InvalidValue(format!(
                "Unsupported geospatial format '{other}': use geojson, gpkg or geoparquet"
            ))),
        }
    }
}

/// Write a table and matching row geometries in the given format. With both
/// `crs` and `to_crs` the geometry is reprojected.
pub fn write_geo(
    table: &Table,
    geometries: &[Option<RowGeometry>],
    path: &str,
    crs: Option<&str>,
    to_crs: Option<&str>,
    format: GeoFormat,
) -> Result<()> {
    match format {
        GeoFormat::GeoJson => crate::geom::write_geojson(table, geometries, path, crs, to_crs),
        GeoFormat::GeoPackage => write_geopackage(table, geometries, path, crs, to_crs),
        GeoFormat::GeoParquet => write_geoparquet(table, geometries, path, crs, to_crs),
    }
}

#[allow(dead_code)]
fn reproject(
    geometries: &[Option<RowGeometry>],
    crs: Option<&str>,
    to_crs: Option<&str>,
) -> Result<(Vec<Option<RowGeometry>>, Option<String>)> {
    let transformer = match (crs, to_crs) {
        (Some(from), Some(to)) => Some(Transformer::new(from, to)?),
        _ => None,
    };
    let tr = |p: &Point| -> Result<Point> {
        match &transformer {
            Some(t) => t.transform(*p),
            None => Ok(*p),
        }
    };
    let mut out = Vec::with_capacity(geometries.len());
    for g in geometries {
        out.push(match g {
            None => None,
            Some(RowGeometry::Point(p)) => Some(RowGeometry::Point(tr(p)?)),
            Some(RowGeometry::Line(a, b)) => Some(RowGeometry::Line(tr(a)?, tr(b)?)),
        });
    }
    let out_crs = if crs.is_some() { to_crs.or(crs).map(|s| s.to_string()) } else { None };
    Ok((out, out_crs))
}

/// Well-known binary (little endian) of a row geometry.
pub fn wkb(g: &RowGeometry) -> Vec<u8> {
    let geometry: Geometry<f64> = match g {
        RowGeometry::Point(p) => geo::Point::new(p.x, p.y).into(),
        RowGeometry::Line(a, b) => geo::LineString::from(vec![(a.x, a.y), (b.x, b.y)]).into(),
    };
    let mut out = Vec::new();
    let options = wkb::writer::WriteOptions { endianness: wkb::Endianness::LittleEndian };
    wkb::writer::write_geometry(&mut out, &geometry, &options).expect("writing to memory cannot fail");
    out
}

#[allow(dead_code)]
fn bounds(geometries: &[Option<RowGeometry>]) -> Option<[f64; 4]> {
    let mut b: Option<[f64; 4]> = None;
    for g in geometries.iter().flatten() {
        let points: &[Point] = match g {
            RowGeometry::Point(p) => std::slice::from_ref(p),
            RowGeometry::Line(a, c) => &[*a, *c],
        };
        for p in points {
            let e = b.get_or_insert([p.x, p.y, p.x, p.y]);
            *e = [e[0].min(p.x), e[1].min(p.y), e[2].max(p.x), e[3].max(p.y)];
        }
    }
    b
}

#[allow(dead_code)]
fn geometry_type(geometries: &[Option<RowGeometry>]) -> Option<&'static str> {
    let points = geometries.iter().flatten().any(|g| matches!(g, RowGeometry::Point(_)));
    let lines = geometries.iter().flatten().any(|g| matches!(g, RowGeometry::Line(..)));
    match (points, lines) {
        (true, false) => Some("Point"),
        (false, true) => Some("LineString"),
        _ => None,
    }
}

/// Parse a well-known binary geometry (ISO or EWKB; extra dimensions are dropped).
pub fn parse_wkb(bytes: &[u8]) -> Result<Geometry<f64>> {
    use geo_traits::to_geo::ToGeoGeometry;
    let parsed =
        wkb::reader::read_wkb(bytes).map_err(|e| PamError::InvalidValue(format!("Invalid WKB geometry: {e}")))?;
    parsed.try_to_geometry().ok_or_else(|| PamError::InvalidValue("Empty WKB geometry".into()))
}

#[cfg(not(feature = "gpkg"))]
fn no_gpkg<T>() -> Result<T> {
    Err(PamError::InvalidInput(
        "GeoPackage support is not built in: rebuild with `--features gpkg` (or `all-formats`).".into(),
    ))
}
#[cfg(not(feature = "geoparquet"))]
fn no_parquet<T>() -> Result<T> {
    Err(PamError::InvalidInput(
        "Parquet support is not built in: rebuild with `--features geoparquet` (or `all-formats`).".into(),
    ))
}

/// Write a table with geometry as a GeoPackage (needs the `gpkg` feature).
#[cfg(not(feature = "gpkg"))]
pub fn write_geopackage(_: &Table, _: &[Option<RowGeometry>], _: &str, _: Option<&str>, _: Option<&str>) -> Result<()> {
    no_gpkg()
}
/// Read the first feature table of a GeoPackage (needs the `gpkg` feature).
#[cfg(not(feature = "gpkg"))]
pub fn read_geopackage(_: &str) -> Result<GeoTable> {
    no_gpkg()
}
/// Write a table with geometry as GeoParquet (needs the `geoparquet` feature).
#[cfg(not(feature = "geoparquet"))]
pub fn write_geoparquet(_: &Table, _: &[Option<RowGeometry>], _: &str, _: Option<&str>, _: Option<&str>) -> Result<()> {
    no_parquet()
}
/// Read a GeoParquet file (needs the `geoparquet` feature).
#[cfg(not(feature = "geoparquet"))]
pub fn read_geoparquet(_: &str) -> Result<GeoTable> {
    no_parquet()
}

#[cfg(feature = "gpkg")]
pub use gpkg::{read_geopackage, write_geopackage};
#[cfg(feature = "geoparquet")]
pub use pq::{read_geoparquet, write_geoparquet};

/// A column is written as reals if it holds a float, or integers and gaps.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq)]
enum ColType {
    Bool,
    Int,
    Float,
    Text,
    DateTime,
}

#[allow(dead_code)]
fn column_types(table: &Table) -> Vec<ColType> {
    use crate::table::Cell;
    (0..table.columns.len())
        .map(|c| {
            let has = |f: fn(&Cell) -> bool| table.rows.iter().any(|r| f(&r[c]));
            if has(|x| matches!(x, Cell::Str(_))) {
                ColType::Text
            } else if has(|x| matches!(x, Cell::DateTime(_))) {
                ColType::DateTime
            } else if has(|x| matches!(x, Cell::Float(_))) {
                ColType::Float
            } else if has(|x| matches!(x, Cell::Int(_))) {
                if has(|x| x.is_null()) { ColType::Float } else { ColType::Int }
            } else if has(|x| matches!(x, Cell::Bool(_))) {
                ColType::Bool
            } else {
                ColType::Text
            }
        })
        .collect()
}

#[allow(dead_code)]
fn epsg(crs: &str) -> Result<(u16, &'static str)> {
    let t = crs.trim();
    let code: u16 = t.rsplit(':').next().unwrap_or(t).parse().map_err(|_| {
        PamError::InvalidValue(format!("Unsupported CRS '{crs}': expected an EPSG code such as 'EPSG:27700'"))
    })?;
    let def =
        crs_definitions::from_code(code).ok_or_else(|| PamError::InvalidValue(format!("Unknown EPSG code {code}")))?;
    Ok((code, def.wkt))
}

#[cfg(feature = "gpkg")]
mod gpkg {
    use super::*;
    use crate::table::Cell;
    use crate::value::Value;
    use rusqlite::Connection;
    use rusqlite::types::{Value as Sql, ValueRef};

    fn sql_err(e: rusqlite::Error) -> PamError {
        PamError::Io(format!("GeoPackage: {e}"))
    }
    fn ident(name: &str) -> String {
        format!("\"{}\"", name.replace('"', "\"\""))
    }

    /// The SQLite column type for a table column.
    fn sql_type(t: ColType) -> &'static str {
        match t {
            ColType::Bool => "BOOLEAN",
            ColType::Int => "INTEGER",
            ColType::Float => "REAL",
            ColType::Text => "TEXT",
            ColType::DateTime => "DATETIME",
        }
    }

    /// A geometry as GeoPackage stores it: a header (magic, version, flags
    /// for little endian with an xy envelope, srs id, envelope) then WKB.
    fn geometry_blob(g: &RowGeometry, srs_id: i64) -> Vec<u8> {
        let e = bounds(std::slice::from_ref(&Some(g.clone()))).unwrap();
        let mut blob = vec![b'G', b'P', 0, 0b0000_0011];
        blob.extend((srs_id as i32).to_le_bytes());
        for v in [e[0], e[2], e[1], e[3]] {
            blob.extend(v.to_le_bytes());
        }
        blob.extend(wkb(g));
        blob
    }

    /// A table cell as a SQLite value, for a column of type `t`.
    fn sql_value(cell: &Cell, t: ColType) -> Sql {
        match cell {
            Cell::Null => Sql::Null,
            Cell::Bool(b) => Sql::Integer(*b as i64),
            Cell::Int(v) if t == ColType::Float => Sql::Real(*v as f64),
            Cell::Int(v) => Sql::Integer(*v),
            Cell::Float(v) => Sql::Real(*v),
            Cell::Str(s) => Sql::Text(s.clone()),
            Cell::DateTime(d) => {
                Sql::Text(format!("{}T{:02}:{:02}:{:02}.000Z", d.date_str(), d.hour(), d.minute(), d.second()))
            }
        }
    }

    /// Write a table with geometry as a GeoPackage with one feature layer,
    /// named after the file.
    pub fn write_geopackage(
        table: &Table,
        geometries: &[Option<RowGeometry>],
        path: &str,
        crs: Option<&str>,
        to_crs: Option<&str>,
    ) -> Result<()> {
        let (geometries, out_crs) = reproject(geometries, crs, to_crs)?;
        let _ = std::fs::remove_file(path);
        let mut db = Connection::open(path).map_err(sql_err)?;
        let layer = std::path::Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("layer").to_string();
        let (srs_id, srs_name, srs_wkt) = match &out_crs {
            Some(c) => {
                let (code, wkt) = epsg(c)?;
                (code as i64, format!("EPSG:{code}"), wkt.to_string())
            }
            None => (-1, "Undefined Cartesian SRS".to_string(), "undefined".to_string()),
        };
        let types = column_types(table);
        let cols: Vec<String> =
            table.columns.iter().zip(&types).map(|(name, t)| format!("{} {}", ident(name), sql_type(*t))).collect();
        let gtype = geometry_type(&geometries).map(|t| t.to_uppercase()).unwrap_or_else(|| "GEOMETRY".into());
        let b = bounds(&geometries);
        let tx = db.transaction().map_err(sql_err)?;
        tx.execute_batch(&format!(
            "PRAGMA application_id = 1196444487; PRAGMA user_version = 10200;
             CREATE TABLE gpkg_spatial_ref_sys (srs_name TEXT NOT NULL, srs_id INTEGER NOT NULL PRIMARY KEY, organization TEXT NOT NULL, organization_coordsys_id INTEGER NOT NULL, definition TEXT NOT NULL, description TEXT);
             CREATE TABLE gpkg_contents (table_name TEXT NOT NULL PRIMARY KEY, data_type TEXT NOT NULL, identifier TEXT UNIQUE, description TEXT DEFAULT '', last_change DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')), min_x DOUBLE, min_y DOUBLE, max_x DOUBLE, max_y DOUBLE, srs_id INTEGER, CONSTRAINT fk_gc_r_srs_id FOREIGN KEY (srs_id) REFERENCES gpkg_spatial_ref_sys(srs_id));
             CREATE TABLE gpkg_geometry_columns (table_name TEXT NOT NULL, column_name TEXT NOT NULL, geometry_type_name TEXT NOT NULL, srs_id INTEGER NOT NULL, z TINYINT NOT NULL, m TINYINT NOT NULL, CONSTRAINT pk_geom_cols PRIMARY KEY (table_name, column_name), CONSTRAINT fk_gc_tn FOREIGN KEY (table_name) REFERENCES gpkg_contents(table_name), CONSTRAINT fk_gc_srs FOREIGN KEY (srs_id) REFERENCES gpkg_spatial_ref_sys (srs_id));
             INSERT INTO gpkg_spatial_ref_sys VALUES ('Undefined Cartesian SRS', -1, 'NONE', -1, 'undefined', 'undefined Cartesian coordinate reference system');
             INSERT INTO gpkg_spatial_ref_sys VALUES ('Undefined geographic SRS', 0, 'NONE', 0, 'undefined', 'undefined geographic coordinate reference system');
             INSERT INTO gpkg_spatial_ref_sys VALUES ('WGS 84 geodetic', 4326, 'EPSG', 4326, 'GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563,AUTHORITY[\"EPSG\",\"7030\"]],AUTHORITY[\"EPSG\",\"6326\"]],PRIMEM[\"Greenwich\",0,AUTHORITY[\"EPSG\",\"8901\"]],UNIT[\"degree\",0.0174532925199433,AUTHORITY[\"EPSG\",\"9122\"]],AXIS[\"Latitude\",NORTH],AXIS[\"Longitude\",EAST],AUTHORITY[\"EPSG\",\"4326\"]]', 'longitude/latitude coordinates in decimal degrees on the WGS 84 spheroid');
             CREATE TABLE {t} (fid INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, geom {gtype}{sep}{cols});",
            t = ident(&layer),
            sep = if cols.is_empty() { "" } else { ", " },
            cols = cols.join(", ")
        ))
        .map_err(sql_err)?;
        if srs_id > 0 && srs_id != 4326 {
            tx.execute(
                "INSERT INTO gpkg_spatial_ref_sys VALUES (?1, ?2, 'EPSG', ?2, ?3, NULL)",
                rusqlite::params![srs_name, srs_id, srs_wkt],
            )
            .map_err(sql_err)?;
        }
        tx.execute(
            "INSERT INTO gpkg_contents (table_name, data_type, identifier, min_x, min_y, max_x, max_y, srs_id) VALUES (?1, 'features', ?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![layer, b.map(|b| b[0]), b.map(|b| b[1]), b.map(|b| b[2]), b.map(|b| b[3]), srs_id],
        )
        .map_err(sql_err)?;
        tx.execute(
            "INSERT INTO gpkg_geometry_columns VALUES (?1, 'geom', ?2, ?3, 0, 0)",
            rusqlite::params![layer, gtype, srs_id],
        )
        .map_err(sql_err)?;
        {
            let placeholders: Vec<String> = (0..=table.columns.len()).map(|i| format!("?{}", i + 1)).collect();
            let names: Vec<String> =
                std::iter::once("geom".to_string()).chain(table.columns.iter().map(|c| ident(c))).collect();
            let mut insert = tx
                .prepare(&format!(
                    "INSERT INTO {} ({}) VALUES ({})",
                    ident(&layer),
                    names.join(", "),
                    placeholders.join(", ")
                ))
                .map_err(sql_err)?;
            for (i, row) in table.rows.iter().enumerate() {
                let mut values: Vec<Sql> = Vec::with_capacity(row.len() + 1);
                values.push(match geometries.get(i).and_then(|g| g.as_ref()) {
                    None => Sql::Null,
                    Some(g) => Sql::Blob(geometry_blob(g, srs_id)),
                });
                values.extend(row.iter().zip(&types).map(|(cell, t)| sql_value(cell, *t)));
                insert.execute(rusqlite::params_from_iter(values)).map_err(sql_err)?;
            }
        }
        tx.commit().map_err(sql_err)
    }

    /// Read the first feature table of a GeoPackage.
    pub fn read_geopackage(path: &str) -> Result<GeoTable> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(sql_err)?;
        let (layer, geom_col): (String, String) = db
            .query_row("SELECT table_name, column_name FROM gpkg_geometry_columns LIMIT 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(|e| PamError::InvalidValue(format!("{path} has no feature table: {e}")))?;
        let mut stmt = db.prepare(&format!("SELECT * FROM {}", ident(&layer))).map_err(sql_err)?;
        let names: Vec<String> = stmt.column_names().map(|s| s.to_string()).collect();
        let pk: Option<String> = db
            .query_row(&format!("SELECT name FROM pragma_table_info({}) WHERE pk = 1", ident(&layer)), [], |r| r.get(0))
            .ok();
        let mut rows = stmt.query([]).map_err(sql_err)?;
        let mut out = GeoTable::default();
        while let Some(row) = rows.next().map_err(sql_err)? {
            let mut geometry = None;
            let mut properties = indexmap::IndexMap::new();
            for (i, name) in names.iter().enumerate() {
                let v = row.get_ref(i).map_err(sql_err)?;
                if *name == geom_col {
                    if let ValueRef::Blob(b) = v {
                        if b.len() < 8 || &b[..2] != b"GP" {
                            return Err(PamError::InvalidValue(format!("{path}: invalid GeoPackage geometry")));
                        }
                        let envelope = match (b[3] >> 1) & 7 {
                            0 => 0,
                            1 => 32,
                            2 | 3 => 48,
                            _ => 64,
                        };
                        geometry = Some(parse_wkb(b.get(8 + envelope..).unwrap_or(&[]))?);
                    }
                } else if Some(name) != pk.as_ref() {
                    properties.insert(
                        name.clone(),
                        match v {
                            ValueRef::Null => Value::Null,
                            ValueRef::Integer(i) => Value::Int(i),
                            ValueRef::Real(f) => Value::Float(f),
                            ValueRef::Text(t) => Value::Str(String::from_utf8_lossy(t).to_string()),
                            ValueRef::Blob(_) => Value::Null,
                        },
                    );
                }
            }
            if let Some(geometry) = geometry {
                out.features.push(crate::geom::GeoFeature { geometry, properties });
            }
        }
        Ok(out)
    }
}

#[cfg(feature = "geoparquet")]
mod pq {
    use super::*;
    use crate::table::Cell;
    use crate::value::Value;
    use parquet::basic::{Compression, LogicalType, Repetition, TimeUnit, Type as Physical};
    use parquet::data_type::{BoolType, ByteArray, ByteArrayType, DoubleType, Int64Type};
    use parquet::file::metadata::KeyValue;
    use parquet::file::properties::WriterProperties;
    use parquet::file::reader::{FileReader, SerializedFileReader};
    use parquet::file::writer::{SerializedColumnWriter, SerializedFileWriter};
    use parquet::record::Field;
    use parquet::schema::types::Type;
    use std::sync::Arc;

    fn pq_err(e: parquet::errors::ParquetError) -> PamError {
        PamError::Io(format!("parquet: {e}"))
    }
    /// Microseconds between 1900-01-01 (the plans' reference day) and 1970-01-01.
    const EPOCH_OFFSET: i64 = 25_567 * 86_400_000_000;

    /// Write a table with geometry as GeoParquet (version 1.0.0 metadata,
    /// WKB geometry, snappy compression).
    ///
    /// Longitude/latitude output (`EPSG:4326`) is recorded as the format's
    /// default CRS. Any other CRS is recorded by its code (for example
    /// `"EPSG:27700"`), which GeoPandas reads; the format formally asks for
    /// a PROJJSON definition, so stricter readers may ignore it.
    pub fn write_geoparquet(
        table: &Table,
        geometries: &[Option<RowGeometry>],
        path: &str,
        crs: Option<&str>,
        to_crs: Option<&str>,
    ) -> Result<()> {
        let (geometries, out_crs) = reproject(geometries, crs, to_crs)?;
        let types = column_types(table);
        let schema = schema(table, &types)?;
        let geo = geo_metadata(&geometries, out_crs.as_deref())?;
        let props = Arc::new(
            WriterProperties::builder()
                .set_compression(Compression::SNAPPY)
                .set_key_value_metadata(Some(vec![KeyValue::new("geo".to_string(), geo.to_string())]))
                .build(),
        );
        let file = std::fs::File::create(path).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
        let mut writer = SerializedFileWriter::new(file, schema, props).map_err(pq_err)?;
        let mut group = writer.next_row_group().map_err(pq_err)?;
        let mut c = 0;
        while let Some(mut col) = group.next_column().map_err(pq_err)? {
            if c == table.columns.len() {
                write_geometry_column(&mut col, table.rows.len(), &geometries)?;
            } else {
                write_column(&mut col, table, c, types[c])?;
            }
            col.close().map_err(pq_err)?;
            c += 1;
        }
        group.close().map_err(pq_err)?;
        writer.close().map_err(pq_err)?;
        Ok(())
    }

    /// The file schema: one optional column per table column, then the
    /// geometry column.
    fn schema(table: &Table, types: &[ColType]) -> Result<Arc<Type>> {
        let mut fields = Vec::new();
        for (name, t) in table.columns.iter().zip(types) {
            let (physical, logical) = match t {
                ColType::Bool => (Physical::BOOLEAN, None),
                ColType::Int => (Physical::INT64, None),
                ColType::Float => (Physical::DOUBLE, None),
                ColType::Text => (Physical::BYTE_ARRAY, Some(LogicalType::String)),
                ColType::DateTime => (Physical::INT64, Some(LogicalType::timestamp(false, TimeUnit::MICROS))),
            };
            fields.push(Arc::new(
                Type::primitive_type_builder(name, physical)
                    .with_repetition(Repetition::OPTIONAL)
                    .with_logical_type(logical)
                    .build()
                    .map_err(pq_err)?,
            ));
        }
        fields.push(Arc::new(
            Type::primitive_type_builder("geometry", Physical::BYTE_ARRAY)
                .with_repetition(Repetition::OPTIONAL)
                .build()
                .map_err(pq_err)?,
        ));
        Ok(Arc::new(Type::group_type_builder("schema").with_fields(fields).build().map_err(pq_err)?))
    }

    /// The "geo" file metadata that makes a Parquet file a GeoParquet file:
    /// the geometry column's encoding, geometry types, bounding box and CRS.
    fn geo_metadata(geometries: &[Option<RowGeometry>], out_crs: Option<&str>) -> Result<serde_json::Value> {
        let mut column = serde_json::json!({
            "encoding": "WKB",
            "geometry_types": geometry_type(geometries).map(|t| vec![t]).unwrap_or_default(),
        });
        if let Some(b) = bounds(geometries) {
            column["bbox"] = serde_json::json!(b);
        }
        match out_crs {
            None => column["crs"] = serde_json::Value::Null,
            Some(c) => {
                let (code, _) = epsg(c)?;
                if code != 4326 {
                    column["crs"] = serde_json::json!(format!("EPSG:{code}"));
                }
            }
        }
        Ok(serde_json::json!({ "version": "1.0.0", "primary_column": "geometry", "columns": { "geometry": column } }))
    }

    /// Write the geometry column as WKB. Parquet takes the values that are
    /// present plus a "level" per row saying whether the row has one.
    fn write_geometry_column(
        col: &mut SerializedColumnWriter,
        rows: usize,
        geometries: &[Option<RowGeometry>],
    ) -> Result<()> {
        let levels: Vec<i16> = (0..rows).map(|i| geometries.get(i).is_some_and(|g| g.is_some()) as i16).collect();
        let values: Vec<ByteArray> = geometries.iter().flatten().map(|g| ByteArray::from(wkb(g))).collect();
        col.typed::<ByteArrayType>().write_batch(&values, Some(&levels), None).map_err(pq_err)?;
        Ok(())
    }

    /// Write column `c` of the table as type `t`.
    fn write_column(col: &mut SerializedColumnWriter, table: &Table, c: usize, t: ColType) -> Result<()> {
        let cells = || table.rows.iter().map(|r| &r[c]);
        let levels: Vec<i16> = cells().map(|x| !x.is_null() as i16).collect();
        match t {
            ColType::Bool => {
                let v: Vec<bool> =
                    cells().filter_map(|x| if let Cell::Bool(b) = x { Some(*b) } else { None }).collect();
                col.typed::<BoolType>().write_batch(&v, Some(&levels), None).map_err(pq_err)?;
            }
            ColType::Int => {
                let v: Vec<i64> = cells().filter_map(|x| if let Cell::Int(i) = x { Some(*i) } else { None }).collect();
                col.typed::<Int64Type>().write_batch(&v, Some(&levels), None).map_err(pq_err)?;
            }
            ColType::DateTime => {
                let v: Vec<i64> = cells()
                    .filter_map(|x| if let Cell::DateTime(t) = x { Some(t.0 - EPOCH_OFFSET) } else { None })
                    .collect();
                let levels: Vec<i16> = cells().map(|x| matches!(x, Cell::DateTime(_)) as i16).collect();
                col.typed::<Int64Type>().write_batch(&v, Some(&levels), None).map_err(pq_err)?;
            }
            ColType::Float => {
                let v: Vec<f64> = cells()
                    .filter_map(|x| match x {
                        Cell::Float(f) => Some(*f),
                        Cell::Int(i) => Some(*i as f64),
                        Cell::Bool(b) => Some(*b as i64 as f64),
                        _ => None,
                    })
                    .collect();
                let levels: Vec<i16> =
                    cells().map(|x| matches!(x, Cell::Float(_) | Cell::Int(_) | Cell::Bool(_)) as i16).collect();
                col.typed::<DoubleType>().write_batch(&v, Some(&levels), None).map_err(pq_err)?;
            }
            ColType::Text => {
                let v: Vec<ByteArray> =
                    cells().filter(|x| !x.is_null()).map(|x| ByteArray::from(cell_text(x).into_bytes())).collect();
                col.typed::<ByteArrayType>().write_batch(&v, Some(&levels), None).map_err(pq_err)?;
            }
        }
        Ok(())
    }

    /// A cell as text, as csv output writes it.
    fn cell_text(cell: &Cell) -> String {
        match cell {
            Cell::Str(s) => s.clone(),
            Cell::Bool(b) => if *b { "True" } else { "False" }.to_string(),
            Cell::Int(i) => i.to_string(),
            Cell::Float(f) => crate::text::float_str(*f),
            Cell::DateTime(t) => t.datetime_str(),
            Cell::Null => String::new(),
        }
    }

    /// Read a GeoParquet file (WKB geometry) into a table of features. Rows
    /// without a geometry are skipped.
    pub fn read_geoparquet(path: &str) -> Result<GeoTable> {
        let file = std::fs::File::open(path).map_err(|e| PamError::Io(format!("{path}: {e}")))?;
        let reader = SerializedFileReader::new(file).map_err(pq_err)?;
        let geo: Option<serde_json::Value> = reader
            .metadata()
            .file_metadata()
            .key_value_metadata()
            .and_then(|kv| kv.iter().find(|k| k.key == "geo"))
            .and_then(|k| k.value.as_ref())
            .and_then(|v| serde_json::from_str(v).ok());
        let geom_col = geo
            .as_ref()
            .and_then(|g| g.get("primary_column"))
            .and_then(|v| v.as_str())
            .unwrap_or("geometry")
            .to_string();
        if let Some(encoding) = geo
            .as_ref()
            .and_then(|g| g.get("columns")?.get(&geom_col)?.get("encoding")?.as_str().map(|s| s.to_string()))
            && encoding != "WKB"
        {
            return Err(PamError::InvalidValue(format!(
                "{path}: geometry encoding '{encoding}' is not supported (WKB only)"
            )));
        }
        let mut out = GeoTable::default();
        for row in reader.get_row_iter(None).map_err(pq_err)? {
            let row = row.map_err(pq_err)?;
            let mut geometry = None;
            let mut properties = indexmap::IndexMap::new();
            for (name, field) in row.get_column_iter() {
                if *name == geom_col {
                    if let Field::Bytes(b) = field {
                        geometry = Some(parse_wkb(b.data())?);
                    }
                } else if !name.starts_with("__index_level_") {
                    properties.insert(
                        name.clone(),
                        match field {
                            Field::Null => Value::Null,
                            Field::Bool(b) => Value::Bool(*b),
                            Field::Byte(v) => Value::Int(*v as i64),
                            Field::Short(v) => Value::Int(*v as i64),
                            Field::Int(v) => Value::Int(*v as i64),
                            Field::Long(v) => Value::Int(*v),
                            Field::UByte(v) => Value::Int(*v as i64),
                            Field::UShort(v) => Value::Int(*v as i64),
                            Field::UInt(v) => Value::Int(*v as i64),
                            Field::ULong(v) => Value::Int(*v as i64),
                            Field::Float(v) => Value::Float(*v as f64),
                            Field::Double(v) => Value::Float(*v),
                            Field::Str(s) => Value::Str(s.clone()),
                            other => Value::Str(other.to_string()),
                        },
                    );
                }
            }
            if let Some(geometry) = geometry {
                out.features.push(crate::geom::GeoFeature { geometry, properties });
            }
        }
        Ok(out)
    }
}
