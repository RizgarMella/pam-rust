//! Benchmarks: aggregate trip statistics.
use crate::core::{DISTANCE_LABELS, DURATION_LABELS, Population, TravelRecord};
use crate::error::Result;
use crate::table::{Cell, Table};
use crate::value::{Num, Sum};
use indexmap::IndexMap;
use std::cmp::Ordering;

/// A dimension to group trips by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    /// Mode of travel.
    Mode,
    /// Purpose of the trip.
    Purpose,
    /// Hour of the day the trip starts.
    DepartureHour,
    /// Hour of the day the trip ends.
    ArrivalHour,
    /// Euclidean distance bands (categorical: all bands are reported).
    EuclideanDistanceCategory,
    /// Duration bands (categorical: all bands are reported).
    DurationCategory,
}

#[derive(Debug, Clone, PartialEq)]
enum Key {
    Str(String),
    Int(i64),
    Cat(usize),
}

impl Key {
    fn cmp(&self, other: &Key) -> Ordering {
        match (self, other) {
            (Key::Str(a), Key::Str(b)) => a.cmp(b),
            (Key::Int(a), Key::Int(b)) => a.cmp(b),
            (Key::Cat(a), Key::Cat(b)) => a.cmp(b),
            _ => Ordering::Equal,
        }
    }
}

impl Dimension {
    /// Every dimension with the name it has in a table heading and on the command line.
    pub const ALL: [(Dimension, &'static str); 6] = [
        (Dimension::Mode, "mode"),
        (Dimension::Purpose, "purpose"),
        (Dimension::DepartureHour, "departure_hour"),
        (Dimension::ArrivalHour, "arrival_hour"),
        (Dimension::EuclideanDistanceCategory, "distance"),
        (Dimension::DurationCategory, "duration"),
    ];
    /// The dimension's name: `mode`, `purpose`, `departure_hour`, `arrival_hour`, `distance` or
    /// `duration`.
    pub fn name(&self) -> &'static str {
        Self::ALL.iter().find(|(d, _)| d == self).map(|(_, n)| *n).unwrap_or("")
    }
    /// The dimension with the given name.
    pub fn parse(name: &str) -> Result<Dimension> {
        Self::ALL.iter().find(|(_, n)| *n == name.trim()).map(|(d, _)| *d).ok_or_else(|| {
            let names: Vec<&str> = Self::ALL.iter().map(|(_, n)| *n).collect();
            crate::error::PamError::InvalidInput(format!(
                "Unknown benchmark dimension '{name}': choose from {}.",
                names.join(", ")
            ))
        })
    }
    fn key(&self, r: &TravelRecord) -> Option<Key> {
        match self {
            Dimension::Mode => r.mode.map(|m| Key::Str(m.to_string())),
            Dimension::Purpose => r.purp.map(|p| Key::Str(p.to_string())),
            Dimension::DepartureHour => Some(Key::Int(r.departure_hour())),
            Dimension::ArrivalHour => Some(Key::Int(r.arrival_hour())),
            Dimension::EuclideanDistanceCategory => r.euclidean_distance_category().map(Key::Cat),
            Dimension::DurationCategory => r.duration_category().map(Key::Cat),
        }
    }
    fn categories(&self) -> Option<usize> {
        match self {
            Dimension::EuclideanDistanceCategory => Some(DISTANCE_LABELS.len()),
            Dimension::DurationCategory => Some(DURATION_LABELS.len()),
            _ => None,
        }
    }
    fn cell(&self, k: &Key) -> Cell {
        match (self, k) {
            (Dimension::EuclideanDistanceCategory, Key::Cat(i)) => Cell::Str(DISTANCE_LABELS[*i].to_string()),
            (Dimension::DurationCategory, Key::Cat(i)) => Cell::Str(DURATION_LABELS[*i].to_string()),
            (_, Key::Str(s)) => Cell::Str(s.clone()),
            (_, Key::Int(i)) => Cell::Int(*i),
            (_, Key::Cat(i)) => Cell::Int(*i as i64),
        }
    }
}

/// A running total of trip frequencies for one group.
///
fn ident(keys: &[Key]) -> Vec<String> {
    keys.iter().map(|k| format!("{k:?}")).collect()
}

/// Accumulates one benchmark from trip records, one record at a time.
pub struct BenchmarkAccumulator {
    dimensions: Vec<Dimension>,
    colnames: Vec<String>,
    groups: IndexMap<Vec<String>, (Vec<Key>, Option<Sum>)>,
    observed_non_cat: IndexMap<Vec<String>, Vec<Key>>,
    all_int: bool,
}

impl BenchmarkAccumulator {
    /// An empty table grouped by the given dimensions, with the given column names.
    pub fn new(dimensions: &[Dimension], colnames: &[&str]) -> Self {
        BenchmarkAccumulator {
            dimensions: dimensions.to_vec(),
            colnames: colnames.iter().map(|s| s.to_string()).collect(),
            groups: IndexMap::new(),
            observed_non_cat: IndexMap::new(),
            all_int: true,
        }
    }

    /// Add one trip.
    pub fn add(&mut self, r: &TravelRecord) {
        // missing frequencies count as nothing and leave whole number totals whole
        self.all_int &= !matches!(r.freq, Some(Num::Float(_)));
        let keys: Vec<Option<Key>> = self.dimensions.iter().map(|d| d.key(r)).collect();
        // a value of a plain dimension counts as seen even if the record
        // falls outside every band of a banded dimension (pandas reports
        // its bands as zeros)
        let non_cat: Option<Vec<Key>> = self
            .dimensions
            .iter()
            .zip(&keys)
            .filter(|(d, _)| d.categories().is_none())
            .map(|(_, k)| k.clone())
            .collect();
        if let Some(non_cat) = non_cat {
            self.observed_non_cat.entry(ident(&non_cat)).or_insert(non_cat);
        }
        let Some(keys) = keys.into_iter().collect::<Option<Vec<Key>>>() else { return };
        let e = self.groups.entry(ident(&keys)).or_insert_with(|| (keys.clone(), None));
        if let Some(f) = r.freq {
            e.1.get_or_insert_with(Sum::default).add(f);
        }
    }

    /// The finished table, one row per group.
    pub fn finish(self) -> Table {
        let BenchmarkAccumulator { dimensions, colnames, mut groups, observed_non_cat, all_int } = self;
        // unobserved categories are reported as zero
        let cat_dims: Vec<usize> = dimensions.iter().filter_map(|d| d.categories()).collect();
        if !cat_dims.is_empty() {
            let mut combos: Vec<Vec<usize>> = vec![vec![]];
            for n in &cat_dims {
                combos = combos.into_iter().flat_map(|c| (0..*n).map(move |i| [c.clone(), vec![i]].concat())).collect();
            }
            for non_cat in observed_non_cat.values() {
                for combo in &combos {
                    let (mut nc, mut cc) = (non_cat.iter(), combo.iter());
                    let keys: Vec<Key> = dimensions
                        .iter()
                        .map(|d| {
                            if d.categories().is_some() {
                                Key::Cat(*cc.next().unwrap())
                            } else {
                                nc.next().unwrap().clone()
                            }
                        })
                        .collect();
                    groups.entry(ident(&keys)).or_insert((keys, None));
                }
            }
        }
        let mut rows: Vec<(Vec<Key>, Option<Sum>)> = groups.into_values().collect();
        rows.sort_by(|a, b| {
            for (x, y) in a.0.iter().zip(&b.0) {
                let o = x.cmp(y);
                if o != Ordering::Equal {
                    return o;
                }
            }
            Ordering::Equal
        });
        let cols: Vec<&str> = colnames.iter().map(|s| s.as_str()).collect();
        let mut table = Table::new(&cols);
        for (keys, total) in rows {
            let mut row: Vec<Cell> = dimensions.iter().zip(&keys).map(|(d, k)| d.cell(k)).collect();
            row.push(match total {
                // a column with any decimal weight is written as decimals throughout
                Some(t) => match t.total() {
                    Num::Int(i) if all_int => Cell::Int(i),
                    total => Cell::Float(total.as_f64()),
                },
                None if all_int => Cell::Int(0),
                None => Cell::Float(0.0),
            });
            table.push(row);
        }
        table
    }
}

/// Sum trip frequencies grouped by the given dimensions.
///
/// Categorical dimensions (distance and duration bands) report every band
/// for each observed combination of the other dimensions. `colnames` names
/// the output columns (dimensions then the trips total).
pub fn create_benchmark(data: &[TravelRecord], dimensions: &[Dimension], colnames: &[&str]) -> Table {
    let mut acc = BenchmarkAccumulator::new(dimensions, colnames);
    for r in data {
        acc.add(r);
    }
    acc.finish()
}

/// The standard batch of benchmarks, built up person by person so that a
/// population never needs to be held in memory.
pub struct BenchmarkSet {
    accumulators: Vec<(String, BenchmarkAccumulator)>,
}

impl Default for BenchmarkSet {
    fn default() -> Self {
        use Dimension::*;
        let specs: Vec<(&str, Vec<Dimension>, Vec<&str>)> = vec![
            ("mode_counts.csv", vec![Mode], vec!["mode", "trips"]),
            ("distances.csv", vec![EuclideanDistanceCategory], vec!["distance", "trips"]),
            ("mode_distances.csv", vec![Mode, EuclideanDistanceCategory], vec!["mode", "distance", "trips"]),
            ("durations.csv", vec![DurationCategory], vec!["duration", "trips"]),
            ("mode_durations.csv", vec![Mode, DurationCategory], vec!["mode", "duration", "trips"]),
            ("departure_times.csv", vec![DepartureHour], vec!["departure_hour", "trips"]),
            ("mode_purposes.csv", vec![Mode, Purpose], vec!["mode", "purpose", "trips"]),
        ];
        BenchmarkSet {
            accumulators: specs
                .into_iter()
                .map(|(name, dims, cols)| (name.to_string(), BenchmarkAccumulator::new(&dims, &cols)))
                .collect(),
        }
    }
}

impl BenchmarkSet {
    /// The standard set of benchmarks, empty.
    pub fn new() -> Self {
        Self::default()
    }
    /// Add a benchmark of your own: the number of trips for each combination
    /// of the given dimensions. It is written as `by_<dimension>_<dimension>.csv`.
    pub fn add_benchmark(&mut self, dimensions: &[Dimension]) {
        let names: Vec<&str> = dimensions.iter().map(|d| d.name()).collect();
        let columns: Vec<&str> = names.iter().copied().chain(["trips"]).collect();
        self.accumulators
            .push((format!("by_{}.csv", names.join("_")), BenchmarkAccumulator::new(dimensions, &columns)));
    }
    /// Add every trip of a person to every benchmark.
    pub fn add_person(&mut self, hid: &str, pid: &str, person: &crate::core::Person) -> Result<()> {
        for record in Population::person_trip_records(hid, pid, person)? {
            for (_, acc) in self.accumulators.iter_mut() {
                acc.add(&record);
            }
        }
        Ok(())
    }
    /// The benchmarks as `(file name, table)`.
    pub fn finish(self) -> Vec<(String, Table)> {
        self.accumulators.into_iter().map(|(name, acc)| (name, acc.finish())).collect()
    }
}

/// The standard batch of benchmarks as `(file name, table)`.
pub fn benchmarks(population: &Population) -> Result<Vec<(String, Table)>> {
    let mut set = BenchmarkSet::new();
    for (hid, pid, person) in population.people() {
        set.add_person(hid, pid, person)?;
    }
    Ok(set.finish())
}

/// Number of trips by mode.
pub fn mode_counts(population: &Population) -> Result<Table> {
    Ok(create_benchmark(&population.trips_df()?, &[Dimension::Mode], &["mode", "trips"]))
}
/// Number of trips by (euclidean) distance category.
pub fn distance_counts(population: &Population) -> Result<Table> {
    Ok(create_benchmark(&population.trips_df()?, &[Dimension::EuclideanDistanceCategory], &["distance", "trips"]))
}
/// Number of trips by (euclidean) distance category and mode.
pub fn mode_distance_counts(population: &Population) -> Result<Table> {
    Ok(create_benchmark(
        &population.trips_df()?,
        &[Dimension::Mode, Dimension::EuclideanDistanceCategory],
        &["mode", "distance", "trips"],
    ))
}
/// Number of trips by duration.
pub fn duration_counts(population: &Population) -> Result<Table> {
    Ok(create_benchmark(&population.trips_df()?, &[Dimension::DurationCategory], &["duration", "trips"]))
}
/// Number of trips by duration and mode.
pub fn mode_duration_counts(population: &Population) -> Result<Table> {
    Ok(create_benchmark(
        &population.trips_df()?,
        &[Dimension::Mode, Dimension::DurationCategory],
        &["mode", "duration", "trips"],
    ))
}
/// Number of trips by hour of departure.
pub fn departure_time_counts(population: &Population) -> Result<Table> {
    Ok(create_benchmark(&population.trips_df()?, &[Dimension::DepartureHour], &["departure_hour", "trips"]))
}
/// Purpose split for each mode.
pub fn mode_purpose_counts(population: &Population) -> Result<Table> {
    Ok(create_benchmark(&population.trips_df()?, &[Dimension::Mode, Dimension::Purpose], &["mode", "purpose", "trips"]))
}
