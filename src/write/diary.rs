//! Tabular (csv) population writer.
use crate::activity::{Activity, Leg, PlanComponent};
use crate::core::{Household, Person, Population};
use crate::error::Result;
use crate::geoformats::{GeoFormat, write_geo};
use crate::geom::RowGeometry;
use crate::table::{Cell, Record, Table};
use crate::value::Value;
use std::path::Path;

fn id_cell(typed: Option<&Value>, id: &str) -> Cell {
    match typed {
        Some(v) => Cell::from_value(v),
        None => Cell::Str(id.to_string()),
    }
}

/// Write a population to disk as tabular data in csv format.
///
/// Outputs are `households.csv`, `people.csv`, `legs.csv` and
/// `activities.csv`. Where point locations are available and `geojson` is
/// true, matching `.geojson` files are written too. `crs` is the population
/// coordinate system; if given, geometries are reprojected to `to_crs`.
pub fn to_csv(
    population: &Population,
    dir: &str,
    crs: Option<&str>,
    to_crs: Option<&str>,
    geojson: bool,
) -> Result<()> {
    to_csv_with_format(population, dir, crs, to_crs, geojson.then_some(GeoFormat::GeoJson))
}

/// The `households.csv` row for a household.
fn household_record(hh: &Household, hid_cell: &Cell, hzone: Option<&str>) -> Record {
    let mut d = Record::new();
    d.insert("hid".into(), hid_cell.clone());
    d.insert("freq".into(), Cell::from_num(hh.freq()));
    d.insert("hzone".into(), Cell::opt_str(hzone));
    for (k, v) in &hh.attributes {
        d.insert(k.to_string(), Cell::from_value(v));
    }
    d
}

/// The `people.csv` row for a person. `hzone` is the home zone of their household.
fn person_record(person: &Person, pid_cell: &Cell, hid_cell: &Cell, hzone: Option<&str>) -> Record {
    let mut d = Record::new();
    d.insert("pid".into(), pid_cell.clone());
    d.insert("hid".into(), hid_cell.clone());
    d.insert("freq".into(), Cell::from_num(person.freq()));
    d.insert("hzone".into(), Cell::opt_str(hzone));
    for (k, v) in &person.attributes {
        d.insert(k.to_string(), Cell::from_value(v));
    }
    d
}

/// The `legs.csv` row for the leg at position `seq` of a person's plan. The
/// activities either side give the origin and destination activity; a leg at
/// the start of a plan takes the plan's last component as its origin.
fn leg_record(leg: &Leg, seq: usize, person: &Person, pid_cell: &Cell, hid_cell: &Cell) -> Record {
    let day = &person.plan.day;
    let mut d = Record::new();
    d.insert("pid".into(), pid_cell.clone());
    d.insert("hid".into(), hid_cell.clone());
    d.insert("freq".into(), Cell::from_num(leg.freq));
    d.insert("ozone".into(), Cell::opt_str(leg.start_location.area.as_deref()));
    d.insert("dzone".into(), Cell::opt_str(leg.end_location.area.as_deref()));
    d.insert("purp".into(), Cell::opt_str(leg.purp.as_deref()));
    let prev = if seq > 0 { day.get(seq - 1) } else { day.last() };
    d.insert("origin activity".into(), Cell::opt_str(prev.map(|c| c.act())));
    d.insert("destination activity".into(), Cell::opt_str(day.get(seq + 1).map(|c| c.act())));
    d.insert("mode".into(), Cell::opt_str(leg.mode.as_deref()));
    d.insert("seq".into(), Cell::opt_int(leg.seq));
    d.insert("tst".into(), Cell::DateTime(leg.start_time));
    d.insert("tet".into(), Cell::DateTime(leg.end_time));
    d.insert("duration".into(), Cell::Str(leg.duration().to_text()));
    d
}

/// The `activities.csv` row for an activity.
fn activity_record(act: &Activity, pid_cell: &Cell, hid_cell: &Cell) -> Record {
    let mut d = Record::new();
    d.insert("pid".into(), pid_cell.clone());
    d.insert("hid".into(), hid_cell.clone());
    d.insert("freq".into(), Cell::from_num(act.freq));
    d.insert("activity".into(), Cell::opt_str(act.act.as_deref()));
    d.insert("seq".into(), Cell::opt_int(act.seq));
    d.insert("start time".into(), Cell::DateTime(act.start_time));
    d.insert("end time".into(), Cell::DateTime(act.end_time));
    d.insert("duration".into(), Cell::Str(act.duration().to_text()));
    d.insert("zone".into(), Cell::opt_str(act.location.area.as_deref()));
    d
}

/// As [`to_csv`], choosing the geospatial output format (GeoJSON,
/// GeoPackage or GeoParquet), or `None` for no geospatial output.
pub fn to_csv_with_format(
    population: &Population,
    dir: &str,
    crs: Option<&str>,
    to_crs: Option<&str>,
    geospatial_format: Option<GeoFormat>,
) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut hhs: Vec<Record> = Vec::new();
    let mut hh_geoms = Vec::new();
    let mut people: Vec<Record> = Vec::new();
    let mut people_geoms = Vec::new();
    let mut acts: Vec<Record> = Vec::new();
    let mut act_geoms = Vec::new();
    let mut legs: Vec<Record> = Vec::new();
    let mut leg_geoms = Vec::new();

    for hh in population.households.values() {
        let location = hh.location();
        let hid_cell = id_cell(hh.hid_attribute.as_ref(), &hh.hid);
        hhs.push(household_record(hh, &hid_cell, location.area.as_deref()));
        hh_geoms.push(location.loc.map(RowGeometry::Point));

        for (pid, person) in &hh.people {
            let pid_cell = id_cell(person.pid_attribute.as_ref(), pid);
            people.push(person_record(person, &pid_cell, &hid_cell, location.area.as_deref()));
            people_geoms.push(location.loc.map(RowGeometry::Point));

            for (seq, component) in person.plan.day.iter().enumerate() {
                match component {
                    PlanComponent::Leg(leg) => {
                        legs.push(leg_record(leg, seq, person, &pid_cell, &hid_cell));
                        leg_geoms.push(match (leg.start_location.loc, leg.end_location.loc) {
                            (Some(a), Some(b)) => Some(RowGeometry::Line(a, b)),
                            _ => None,
                        });
                    }
                    PlanComponent::Activity(act) => {
                        acts.push(activity_record(act, &pid_cell, &hid_cell));
                        act_geoms.push(act.location.loc.map(RowGeometry::Point));
                    }
                }
            }
        }
    }

    let mut wrote_geo = false;
    let mut save = |records: &[Record], geoms: &[Option<RowGeometry>], name: &str, index: Option<&str>| -> Result<()> {
        let table = Table::from_records(records);
        if let Some(format) = geospatial_format.filter(|_| geoms.iter().any(|g| g.is_some())) {
            let mut geo_table = table.clone();
            // geopandas writes a named index as the first column
            if let Some(i) = index.filter(|i| !i.is_empty()).and_then(|i| geo_table.column_index(i)) {
                let name = geo_table.columns.remove(i);
                geo_table.columns.insert(0, name);
                for r in &mut geo_table.rows {
                    let c = r.remove(i);
                    r.insert(0, c);
                }
            }
            let path = Path::new(dir).join(format!("{name}{}", format.extension()));
            write_geo(&geo_table, geoms, &path.to_string_lossy(), crs, to_crs, format)?;
            wrote_geo = true;
        }
        table.to_csv(Path::new(dir).join(format!("{name}.csv")), index)
    };
    save(&hhs, &hh_geoms, "households", Some("hid"))?;
    save(&people, &people_geoms, "people", Some("pid"))?;
    save(&legs, &leg_geoms, "legs", Some(""))?;
    save(&acts, &act_geoms, "activities", Some(""))?;
    if geospatial_format.is_some() && !wrote_geo {
        log::warn!("No geometry data found. CSV files were written without geospatial output.");
    }
    Ok(())
}

/// Write several populations to sub-directories named after each population,
/// with a `populations.csv` summary.
pub fn write_population_csvs(
    populations: &mut [Population],
    dir: &str,
    crs: Option<&str>,
    to_crs: Option<&str>,
    geojson: bool,
) -> Result<()> {
    write_population_csvs_with_format(populations, dir, crs, to_crs, geojson.then_some(GeoFormat::GeoJson))
}

/// As [`write_population_csvs`], choosing the geospatial output format.
pub fn write_population_csvs_with_format(
    populations: &mut [Population],
    dir: &str,
    crs: Option<&str>,
    to_crs: Option<&str>,
    geospatial_format: Option<GeoFormat>,
) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut summary = Table::new(&["population_id", "population_name"]);
    for (idx, population) in populations.iter_mut().enumerate() {
        let name = population.name.get_or_insert_with(|| idx.to_string()).clone();
        summary.push(vec![Cell::Int(idx as i64), Cell::Str(name.clone())]);
        to_csv_with_format(population, &Path::new(dir).join(&name).to_string_lossy(), crs, to_crs, geospatial_format)?;
    }
    summary.to_csv(Path::new(dir).join("populations.csv"), None)
}
