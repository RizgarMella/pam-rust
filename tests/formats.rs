//! GeoPackage and GeoParquet support (needs `--features all-formats`).
#![cfg(all(feature = "gpkg", feature = "geoparquet"))]
use pam::geoformats::GeoFormat;
use pam::geom::GeoTable;
use pam::read::{ReadMatsimOptions, read_matsim};
use pam::write::to_csv_with_format;

fn data(name: &str) -> String {
    format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))
}
fn scratch(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("pam-formats-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().to_string()
}

/// Files written by GeoPandas read the same as the GeoJSON they came from.
#[test]
fn reads_geopandas_files() {
    for stem in ["network", "zones"] {
        let reference = GeoTable::read_file(&data(&format!("{stem}.geojson"))).unwrap();
        for ext in ["parquet", "gpkg"] {
            let table = GeoTable::read_file(&data(&format!("{stem}.{ext}"))).unwrap();
            assert_eq!(table.len(), reference.len(), "{stem}.{ext}");
            for (a, b) in table.features.iter().zip(&reference.features) {
                // GDAL stores a layer mixing polygons and multipolygons as multipolygons
                match (pam::geom::to_multipolygon(&a.geometry), pam::geom::to_multipolygon(&b.geometry)) {
                    (Some(x), Some(y)) => assert_eq!(x, y, "{stem}.{ext}"),
                    _ => assert_eq!(a.geometry, b.geometry, "{stem}.{ext}"),
                }
                assert_eq!(a.properties, b.properties, "{stem}.{ext}");
            }
        }
    }
}

/// What is written can be read back, with the same geometry as the GeoJSON output.
#[test]
fn written_files_read_back() {
    let dir = scratch("out");
    let golden = format!("{}/tests/reference/located_plans.xml", env!("CARGO_MANIFEST_DIR"));
    let pop = read_matsim(&golden, &ReadMatsimOptions::default()).unwrap();
    for (format, sub) in [(GeoFormat::GeoJson, "json"), (GeoFormat::GeoPackage, "gpkg"), (GeoFormat::GeoParquet, "pq")]
    {
        to_csv_with_format(&pop, &format!("{dir}/{sub}"), Some("EPSG:27700"), Some("EPSG:4326"), Some(format)).unwrap();
    }
    for name in ["households", "people", "legs", "activities"] {
        let reference = GeoTable::read_file(&format!("{dir}/json/{name}.geojson")).unwrap();
        assert!(!reference.is_empty());
        for (sub, ext) in [("gpkg", "gpkg"), ("pq", "parquet")] {
            let table = GeoTable::read_file(&format!("{dir}/{sub}/{name}.{ext}")).unwrap();
            assert_eq!(table.len(), reference.len(), "{name}.{ext}");
            for (a, b) in table.features.iter().zip(&reference.features) {
                use geo::CoordsIter;
                for (p, q) in a.geometry.coords_iter().zip(b.geometry.coords_iter()) {
                    // GeoJSON keeps 15 significant digits
                    assert!((p.x - q.x).abs() < 1e-12 && (p.y - q.y).abs() < 1e-12, "{name}.{ext}");
                }
                assert_eq!(a.properties.len(), b.properties.len(), "{name}.{ext}");
            }
        }
    }
    // output left in the population's own coordinate system
    for (format, sub) in [(GeoFormat::GeoPackage, "native_gpkg"), (GeoFormat::GeoParquet, "native_pq")] {
        to_csv_with_format(&pop, &format!("{dir}/{sub}"), Some("EPSG:27700"), None, Some(format)).unwrap();
    }
    let a = GeoTable::read_file(&format!("{dir}/native_gpkg/legs.gpkg")).unwrap();
    let b = GeoTable::read_file(&format!("{dir}/native_pq/legs.parquet")).unwrap();
    assert!(a.features.iter().zip(&b.features).all(|(x, y)| x.geometry == y.geometry));
    println!("{dir}");
}
