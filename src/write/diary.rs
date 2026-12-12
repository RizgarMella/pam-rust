//! Tabular (csv) population writer.
use crate::activity::{Activity, Leg, PlanComponent};
use crate::core::{Household, Households, Person, Population};
use crate::error::Result;
use crate::geoformats::{GeoFormat, write_geo};
use crate::geom::{GeoJsonWriter, RowGeometry};
use crate::table::{Cell, ColumnStats, Record, Table};
use crate::value::Value;
use indexmap::IndexMap;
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
pub fn to_csv<P: Households + ?Sized>(
    population: &P,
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

/// The four tables a population is written as.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Which {
    Households = 0,
    People = 1,
    Legs = 2,
    Activities = 3,
}

/// The file name (without its ending) and the index column of each table, in the order of [`Which`].
const TABLES: [(&str, &str); 4] = [("households", "hid"), ("people", "pid"), ("legs", ""), ("activities", "")];

/// Every row of the four tables, a household at a time: the table, the row and its geometry.
fn rows<P: Households + ?Sized>(
    population: &P,
    mut row: impl FnMut(Which, Record, Option<RowGeometry>) -> Result<()>,
) -> Result<()> {
    population.each(&mut |_: usize, hh: &Household| -> Result<()> {
        let location = hh.location();
        let hid_cell = id_cell(hh.hid_attribute.as_ref(), &hh.hid);
        row(
            Which::Households,
            household_record(hh, &hid_cell, location.area.as_deref()),
            location.loc.map(RowGeometry::Point),
        )?;
        for (pid, person) in &hh.people {
            let pid_cell = id_cell(person.pid_attribute.as_ref(), pid);
            row(
                Which::People,
                person_record(person, &pid_cell, &hid_cell, location.area.as_deref()),
                location.loc.map(RowGeometry::Point),
            )?;
            for (seq, component) in person.plan.day.iter().enumerate() {
                match component {
                    PlanComponent::Leg(leg) => {
                        let line = match (leg.start_location.loc, leg.end_location.loc) {
                            (Some(a), Some(b)) => Some(RowGeometry::Line(a, b)),
                            _ => None,
                        };
                        row(Which::Legs, leg_record(leg, seq, person, &pid_cell, &hid_cell), line)?;
                    }
                    PlanComponent::Activity(act) => {
                        row(
                            Which::Activities,
                            activity_record(act, &pid_cell, &hid_cell),
                            act.location.loc.map(RowGeometry::Point),
                        )?;
                    }
                }
            }
        }
        Ok(())
    })
}

/// What one table will hold, found by looking through its rows before any is written: its
/// columns in the order they are first met, what each column's cells are, and whether any
/// row has a geometry.
#[derive(Default)]
struct Shape {
    columns: IndexMap<String, usize>,
    holds: Vec<ColumnStats>,
    seen: Vec<usize>,
    rows: usize,
    any_geometry: bool,
}

impl Shape {
    fn see(&mut self, record: &Record, geometry: bool) {
        for (name, cell) in record {
            let next = self.columns.len();
            let column = *self.columns.entry(name.clone()).or_insert(next);
            if column == next {
                self.holds.push(ColumnStats::default());
                self.seen.push(0);
            }
            self.holds[column].see(cell);
            self.seen[column] += 1;
        }
        self.rows += 1;
        self.any_geometry |= geometry;
    }
    /// A row without one of the columns has a missing value there.
    fn close(&mut self) {
        for (holds, seen) in self.holds.iter_mut().zip(&self.seen) {
            if *seen < self.rows {
                holds.see_missing();
            }
        }
    }
    /// The names of the columns, in the order given.
    fn names(&self, order: &[usize]) -> Vec<String> {
        let all: Vec<&String> = self.columns.keys().collect();
        order.iter().map(|column| all[*column].clone()).collect()
    }
}

/// The GeoJSON file of a table: its columns (the index column first) and which hold reals.
struct Features {
    writer: GeoJsonWriter,
    names: Vec<String>,
    real: Vec<bool>,
}

/// One table being written a row at a time: its csv file, and its GeoJSON file if any row
/// has a geometry.
struct Sink {
    shape: Shape,
    /// The columns in the order the files have them: the index column first.
    order: Vec<usize>,
    /// Whether the csv file starts each row with its number.
    numbered: bool,
    csv: csv::Writer<std::io::BufWriter<std::fs::File>>,
    features: Option<Features>,
    row: usize,
}

impl Sink {
    fn open(shape: Shape, dir: &str, name: &str, index: &str) -> Result<Sink> {
        use std::io::Write;
        let found = if index.is_empty() { None } else { shape.columns.get_index_of(index) };
        let mut order: Vec<usize> = (0..shape.columns.len()).collect();
        if let Some(i) = found {
            order.retain(|c| *c != i);
            order.insert(0, i);
        }
        let numbered = found.is_none();
        let names = shape.names(&order);
        let mut header: Vec<String> = Vec::new();
        if numbered {
            header.push(String::new());
        }
        header.extend(names.iter().cloned());
        let mut file = std::io::BufWriter::new(std::fs::File::create(Path::new(dir).join(format!("{name}.csv")))?);
        // a header of one empty name is written by pandas as a quoted empty field
        let lone_empty_header = header.len() == 1 && header[0].is_empty();
        if lone_empty_header {
            file.write_all(b"\"\"\n")?;
        }
        let mut csv = csv::WriterBuilder::new().terminator(csv::Terminator::Any(b'\n')).from_writer(file);
        if !lone_empty_header {
            csv.write_record(&header)?;
        }
        Ok(Sink { shape, order, numbered, csv, features: None, row: 0 })
    }
    /// Start the GeoJSON file, if any row of the table has a geometry.
    fn with_features(mut self, dir: &str, name: &str, crs: Option<&str>, to_crs: Option<&str>) -> Result<Sink> {
        if self.shape.any_geometry {
            let path = Path::new(dir).join(format!("{name}{}", GeoFormat::GeoJson.extension()));
            let writer = GeoJsonWriter::create(&path.to_string_lossy(), crs, to_crs)?;
            // geopandas writes a named index as the first column: the order of the csv file
            let names = self.shape.names(&self.order);
            let real = self.order.iter().map(|column| self.shape.holds[*column].real()).collect();
            self.features = Some(Features { writer, names, real });
        }
        Ok(self)
    }
    fn write(&mut self, record: &Record, geometry: Option<&RowGeometry>) -> Result<()> {
        let missing = Cell::Null;
        let mut cells: Vec<&Cell> = vec![&missing; self.shape.columns.len()];
        for (name, cell) in record {
            cells[self.shape.columns[name]] = cell;
        }
        let mut fields: Vec<String> = Vec::with_capacity(self.order.len() + 1);
        if self.numbered {
            fields.push(self.row.to_string());
        }
        for column in &self.order {
            fields.push(self.shape.holds[*column].csv(cells[*column]));
        }
        self.csv.write_record(&fields)?;
        if let Some(features) = &mut self.features {
            let ordered: Vec<&Cell> = self.order.iter().map(|column| cells[*column]).collect();
            features.writer.feature(&features.names, &ordered, &features.real, geometry)?;
        }
        self.row += 1;
        Ok(())
    }
    fn finish(self) -> Result<()> {
        let mut file = self.csv.into_inner().map_err(|e| crate::error::PamError::Io(e.to_string()))?;
        std::io::Write::flush(&mut file)?;
        match self.features {
            Some(features) => features.writer.finish(),
            None => Ok(()),
        }
    }
}

/// As [`to_csv`], choosing the geospatial output format (GeoJSON,
/// GeoPackage or GeoParquet), or `None` for no geospatial output.
///
/// With GeoJSON or no geospatial output the files are written a household
/// at a time, so writing takes little memory whatever the size of the
/// population: the population is gone through once to find the columns of
/// each table and what they hold, and once more to write the rows. GeoPackage
/// and GeoParquet files are written from whole tables, which are built first.
pub fn to_csv_with_format<P: Households + ?Sized>(
    population: &P,
    dir: &str,
    crs: Option<&str>,
    to_crs: Option<&str>,
    geospatial_format: Option<GeoFormat>,
) -> Result<()> {
    match geospatial_format {
        None | Some(GeoFormat::GeoJson) => a_row_at_a_time(population, dir, crs, to_crs, geospatial_format.is_some()),
        Some(_) => from_whole_tables(population, dir, crs, to_crs, geospatial_format),
    }
}

/// The tables written as the population is gone through; see [`to_csv_with_format`].
fn a_row_at_a_time<P: Households + ?Sized>(
    population: &P,
    dir: &str,
    crs: Option<&str>,
    to_crs: Option<&str>,
    geojson: bool,
) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut shapes: [Shape; 4] = Default::default();
    rows(population, |which, record, geometry| {
        shapes[which as usize].see(&record, geometry.is_some());
        Ok(())
    })?;
    let mut sinks = Vec::with_capacity(4);
    for (mut shape, (name, index)) in shapes.into_iter().zip(TABLES) {
        shape.close();
        let sink = Sink::open(shape, dir, name, index)?;
        sinks.push(if geojson { sink.with_features(dir, name, crs, to_crs)? } else { sink });
    }
    let wrote_geo = sinks.iter().any(|sink| sink.features.is_some());
    rows(population, |which, record, geometry| sinks[which as usize].write(&record, geometry.as_ref()))?;
    for sink in sinks {
        sink.finish()?;
    }
    if geojson && !wrote_geo {
        log::warn!("No geometry data found. CSV files were written without geospatial output.");
    }
    Ok(())
}

/// The tables built whole and then written: for the formats that are written from a
/// whole table, and what [`a_row_at_a_time`] is checked against.
fn from_whole_tables<P: Households + ?Sized>(
    population: &P,
    dir: &str,
    crs: Option<&str>,
    to_crs: Option<&str>,
    geospatial_format: Option<GeoFormat>,
) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut records: [Vec<Record>; 4] = Default::default();
    let mut geometries: [Vec<Option<RowGeometry>>; 4] = Default::default();
    rows(population, |which, record, geometry| {
        records[which as usize].push(record);
        geometries[which as usize].push(geometry);
        Ok(())
    })?;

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
    for (which, (name, index)) in TABLES.into_iter().enumerate() {
        save(&records[which], &geometries[which], name, Some(index))?;
    }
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
        let population: &Population = population;
        to_csv_with_format(population, &Path::new(dir).join(&name).to_string_lossy(), crs, to_crs, geospatial_format)?;
    }
    summary.to_csv(Path::new(dir).join("populations.csv"), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Columns;
    use crate::read::{DiaryOptions, ReadMatsimOptions, load_travel_diary_from_paths, read_matsim};

    fn scratch(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("pam-diary-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.to_string_lossy().to_string()
    }

    fn files(dir: &str) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().to_string()).collect();
        names.sort();
        names
    }

    /// The files of both ways of writing are the same, byte for byte. Returns how many.
    /// `test` names the folders, which no other test may share: tests run side by side.
    fn same_files(test: &str, people: &Population, crs: Option<&str>, to_crs: Option<&str>, geojson: bool) -> usize {
        let (whole, streamed) = (scratch(&format!("{test}-whole")), scratch(&format!("{test}-streamed")));
        from_whole_tables(people, &whole, crs, to_crs, geojson.then_some(GeoFormat::GeoJson)).unwrap();
        a_row_at_a_time(people, &streamed, crs, to_crs, geojson).unwrap();
        let names = files(&whole);
        assert_eq!(names, files(&streamed));
        for name in &names {
            let a = std::fs::read(format!("{whole}/{name}")).unwrap();
            let b = std::fs::read(format!("{streamed}/{name}")).unwrap();
            assert!(a == b, "{name} differs ({crs:?}, {to_crs:?}, {geojson})");
        }
        names.len()
    }

    /// Written a row at a time, every file is byte for byte what it is from whole tables.
    #[test]
    fn a_row_at_a_time_writes_the_same_files_as_whole_tables() {
        let root = env!("CARGO_MANIFEST_DIR");
        let data = |name: &str| format!("{root}/tests/data/{name}");
        let located = format!("{root}/tests/reference/located_plans.xml");
        let populations = [
            read_matsim(&located, &ReadMatsimOptions::default()).unwrap(),
            read_matsim(&data("plans_full.xml"), &ReadMatsimOptions::default()).unwrap(),
            load_travel_diary_from_paths(
                &data("trips.csv"),
                Some(&data("persons.csv")),
                Some(&data("hhs.csv")),
                &DiaryOptions::default(),
            )
            .unwrap(),
        ];
        let mut compared = 0;
        for population in &populations {
            compared += same_files("three", population, Some("EPSG:27700"), Some("EPSG:4326"), true);
            compared += same_files("three", population, Some("EPSG:27700"), None, true);
            compared += same_files("three", population, None, None, true);
            assert_eq!(same_files("three", population, None, None, false), 4);
        }
        // the located plans have a geometry in every table: eight files each time
        assert!(compared >= 3 * 8 + 6 * 4, "{compared}");
    }

    /// Households held as columns write the files they write held as objects, byte for byte.
    #[test]
    fn columns_write_the_same_files() {
        let root = env!("CARGO_MANIFEST_DIR");
        let data = |name: &str| format!("{root}/tests/data/{name}");
        let located = format!("{root}/tests/reference/located_plans.xml");
        let populations = [
            read_matsim(&located, &ReadMatsimOptions::default()).unwrap(),
            load_travel_diary_from_paths(
                &data("trips.csv"),
                Some(&data("persons.csv")),
                Some(&data("hhs.csv")),
                &DiaryOptions::default(),
            )
            .unwrap(),
        ];
        for (i, population) in populations.iter().enumerate() {
            let columns = Columns::from_population(population.clone()).unwrap();
            let (objects, held) = (scratch(&format!("as-objects-{i}")), scratch(&format!("as-columns-{i}")));
            to_csv(population, &objects, Some("EPSG:27700"), Some("EPSG:4326"), true).unwrap();
            to_csv(&columns, &held, Some("EPSG:27700"), Some("EPSG:4326"), true).unwrap();
            let names = files(&objects);
            assert_eq!(names, files(&held));
            assert!(names.len() >= 4, "{names:?}");
            for name in &names {
                let a = std::fs::read(format!("{objects}/{name}")).unwrap();
                let b = std::fs::read(format!("{held}/{name}")).unwrap();
                assert!(a == b, "{name} differs");
            }
        }
    }

    /// A population with nobody in it still writes its four files.
    #[test]
    fn an_empty_population_writes_the_same_files() {
        assert_eq!(same_files("empty", &Population::new(), None, None, true), 4);
    }
}
