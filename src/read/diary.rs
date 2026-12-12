//! Travel diary (tabular trips data) reader.
use super::frame::{Frame, cmp_values, is_missing, key_str};
use crate::activity::{Activity, Leg};
use crate::core::{Household, Person, Population};
use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::random::Random;
use crate::sym::Sym;
use crate::time::Time;
use crate::value::{Attributes, Num, Value};
use crate::variables::START_OF_DAY;
use indexmap::IndexMap;
use std::cmp::Ordering;

/// Options for [`load_travel_diary`].
#[derive(Debug, Clone)]
pub struct DiaryOptions {
    /// Sample the travel population by this fraction (weighted by trip freq).
    pub sample_perc: Option<f64>,
    /// Seed for that sampling, to make it repeatable.
    pub seed: Option<u64>,
    /// Infer activities from tours of trip purposes (recommended). If false a
    /// simpler trip based parser is used, which assumes plans start at home.
    pub tour_based: bool,
    /// Force the from-to parser (requires `oact` and `dact` trips columns).
    pub from_to: bool,
    /// Use point locations from `start_loc` and `end_loc` trips columns (WKT points).
    pub include_loc: bool,
    /// Force trip sorting by `seq` on or off (default: sort if `seq` exists).
    pub sort_by_seq: Option<bool>,
    /// Use each person's trip weight as the weight of the person.
    pub trip_freq_as_person_freq: bool,
    /// Use each household's trip weight as the weight of the household.
    pub trip_freq_as_hh_freq: bool,
}

impl Default for DiaryOptions {
    fn default() -> Self {
        DiaryOptions {
            sample_perc: None,
            seed: None,
            tour_based: true,
            from_to: false,
            include_loc: false,
            sort_by_seq: None,
            trip_freq_as_person_freq: false,
            trip_freq_as_hh_freq: false,
        }
    }
}

/// Load a travel diary from csv paths.
pub fn load_travel_diary_from_paths(
    trips: &str,
    persons_attributes: Option<&str>,
    hhs_attributes: Option<&str>,
    opts: &DiaryOptions,
) -> Result<Population> {
    let trips = Frame::read_csv(trips)?;
    let persons = persons_attributes.map(Frame::read_csv).transpose()?;
    let hhs = hhs_attributes.map(Frame::read_csv).transpose()?;
    load_travel_diary(trips, persons, hhs, opts)
}

fn missing_cols(frame: &Frame, required: &[&str]) -> Vec<String> {
    required.iter().filter(|c| !frame.has(c)).map(|c| c.to_string()).collect()
}

/// Turn tabular trips (and optional person and household attributes) into a population.
///
/// The tables are first made consistent with each other (ids, home zones and
/// weights are copied to wherever they are missing), then each person's trips
/// are turned into a plan of activities and legs.
pub fn load_travel_diary(
    mut trips: Frame,
    mut persons_attributes: Option<Frame>,
    mut hhs_attributes: Option<Frame>,
    opts: &DiaryOptions,
) -> Result<Population> {
    let from_to = check_trip_columns(&trips, opts)?;

    if opts.trip_freq_as_person_freq {
        if !trips.has("freq") {
            return Err(PamError::InvalidInput(
                "You have opted to use 'trip_freq_as_person_freq' but cannot build this mapping: Please check 'freq' is included in the trips_diary input.".into(),
            ));
        }
        move_trip_weights(&mut trips, &mut persons_attributes, "pid")?;
    }
    if opts.trip_freq_as_hh_freq {
        if !trips.has("freq") {
            return Err(PamError::InvalidInput(
                "You have opted to use 'trip_freq_as_hh_freq' but cannot build this mapping: Please check 'freq' is included in the trips_diary input.".into(),
            ));
        }
        if !trips.has("hid") {
            return Err(PamError::InvalidInput(
                "You have opted to use 'trip_freq_as_hh_freq' but cannot build this mapping: Please check 'hid' is included in the trips_diary input.".into(),
            ));
        }
        move_trip_weights(&mut trips, &mut hhs_attributes, "hid")?;
    }

    link_ids_and_home_zones(&mut trips, &mut persons_attributes, &mut hhs_attributes)?;
    add_missing_weight_columns(&mut trips, &mut persons_attributes, &mut hhs_attributes);

    if let Some(perc) = opts.sample_perc {
        trips = sample_population(&trips, perc, "freq", &mut Random::new(opts.seed))?;
    }

    let kind = if from_to {
        Parser::FromTo
    } else if opts.tour_based {
        Parser::TourBased
    } else {
        Parser::TripBased
    };
    travel_diary_read(
        trips,
        persons_attributes.as_ref(),
        hhs_attributes.as_ref(),
        opts.include_loc,
        opts.sort_by_seq,
        kind,
    )
}

/// Check the trips table has the columns the chosen options need. Returns
/// whether trips give the activity at each end ("oact" and "dact") rather
/// than a purpose.
fn check_trip_columns(trips: &Frame, opts: &DiaryOptions) -> Result<bool> {
    let mut from_to = opts.from_to;
    if (trips.has("oact") && trips.has("dact")) || from_to {
        from_to = true;
        let missing = missing_cols(trips, &["pid", "ozone", "dzone", "oact", "dact", "mode", "tst", "tet"]);
        if !missing.is_empty() {
            return Err(PamError::InvalidInput(format!(
                "Input trips_diary missing required column names: {missing:?}."
            )));
        }
    } else {
        let missing = missing_cols(trips, &["pid", "ozone", "dzone", "purp", "mode", "tst", "tet"]);
        if !missing.is_empty() {
            return Err(PamError::InvalidInput(format!(
                "Input trips_diary missing required column names: {missing:?}."
            )));
        }
    }
    if opts.sort_by_seq == Some(true) && !trips.has("seq") {
        return Err(PamError::InvalidInput(
        "You must include a trips 'seq' column if you wish to sort trips: Either include a 'seq' column or use the existing ordering by setting 'sort_by_seq' = False/None (default).".into(),
    ));
    }
    if opts.include_loc && !(trips.has("start_loc") && trips.has("end_loc")) {
        return Err(PamError::InvalidInput(
        "You must include a trips 'start_loc' and 'end_loc' column if you wish to use precise locations: Either include a 'start_loc' and 'end_loc' column or set 'include_loc' = False (default).".into(),
    ));
    }
    Ok(from_to)
}

/// Move the trip weights onto the people or households (`id` is "pid" or
/// "hid"), creating that attributes table if there is none.
fn move_trip_weights(trips: &mut Frame, attributes: &mut Option<Frame>, id: &str) -> Result<()> {
    let weights = trips.mapping(id, "freq")?;
    match attributes {
        None => {
            let mut cols = IndexMap::new();
            let mut seen: IndexMap<String, Value> = IndexMap::new();
            for v in trips.col(id)? {
                seen.entry(key_str(v)).or_insert_with(|| v.clone());
            }
            cols.insert(id.to_string(), seen.values().cloned().collect::<Vec<_>>());
            cols.insert("freq".to_string(), seen.keys().map(|k| weights[k].clone()).collect::<Vec<_>>());
            *attributes = Some(Frame::from_columns(cols)?);
        }
        Some(table) => table.map_into("freq", id, &weights)?,
    }
    trips.drop("freq");
    Ok(())
}

/// Copy household ids ("hid") and home zones ("hzone") between the three
/// tables so that each has them wherever they can be worked out. Without any
/// household id, each person is their own household.
fn link_ids_and_home_zones(
    trips: &mut Frame,
    persons_attributes: &mut Option<Frame>,
    hhs_attributes: &mut Option<Frame>,
) -> Result<()> {
    // add hid to trips if not already added
    if !trips.has("hid")
        && persons_attributes.as_ref().is_none_or(|p| !p.has("hid"))
        && hhs_attributes.as_ref().is_none_or(|h| !h.has("pid"))
    {
        let pid = trips.col("pid")?.clone();
        trips.set_col("hid", pid);
    }

    if let Some(pa) = persons_attributes.as_mut() {
        if !pa.has("pid") {
            return Err(PamError::InvalidInput(
                "Input person_attributes dataframe missing required unique identifier column: 'pid'.".into(),
            ));
        }
        if !pa.has("hid") && trips.has("hid") {
            let mapping = trips.mapping("pid", "hid")?;
            pa.map_into("hid", "pid", &mapping)?;
        }
        if !pa.has("hzone") && pa.has("hid") {
            if let Some(ha) = hhs_attributes.as_ref().filter(|h| h.has("hzone")) {
                let mapping = ha.mapping("hid", "hzone")?;
                pa.map_into("hzone", "hid", &mapping)?;
            } else if trips.has("hzone") && trips.has("hid") {
                let mapping = trips.mapping("hid", "hzone")?;
                pa.map_into("hzone", "hid", &mapping)?;
            }
        }
    }

    if let Some(ha) = hhs_attributes.as_mut() {
        if !ha.has("hid") {
            return Err(PamError::InvalidInput(
                "Input hh_attributes dataframe missing required unique identifier column: 'hid'.".into(),
            ));
        }
        if trips.has("hid") {
            if let Some(pa) = persons_attributes.as_mut().filter(|p| !p.has("hid")) {
                let mapping = trips.mapping("pid", "hid")?;
                pa.map_into("hid", "pid", &mapping)?;
            }
        } else if let Some(pa) = persons_attributes.as_ref().filter(|p| p.has("hid")) {
            let mapping = pa.mapping("pid", "hid")?;
            trips.map_into("hid", "pid", &mapping)?;
        } else {
            return Err(PamError::InvalidInput(
                "Household attributes found but failed to build person to household mapping from provided inputs: Please provide a household ID field ('hid') in either the trips_diary or person_attributes inputs.".into(),
            ));
        }
        if !ha.has("hzone") {
            if let Some(pa) = persons_attributes.as_ref().filter(|p| p.has("hzone") && p.has("hid")) {
                let mapping = pa.mapping("hid", "hzone")?;
                ha.map_into("hzone", "hid", &mapping)?;
            } else if trips.has("hzone") && trips.has("hid") {
                let mapping = trips.mapping("hid", "hzone")?;
                ha.map_into("hzone", "hid", &mapping)?;
            }
        }
    }

    // add hzone to trips
    if !trips.has("hzone") {
        if let Some(ha) = hhs_attributes.as_ref().filter(|h| h.has("hzone")) {
            let mapping = ha.mapping("hid", "hzone")?;
            trips.map_into("hzone", "hid", &mapping)?;
        } else if let Some(pa) = persons_attributes.as_ref().filter(|p| p.has("hzone") && p.has("hid")) {
            let mapping = pa.mapping("hid", "hzone")?;
            trips.map_into("hzone", "hid", &mapping)?;
        }
    }
    Ok(())
}

/// Give every table a weight ("freq") column, empty where none was supplied.
fn add_missing_weight_columns(
    trips: &mut Frame,
    persons_attributes: &mut Option<Frame>,
    hhs_attributes: &mut Option<Frame>,
) {
    if !trips.has("freq") {
        trips.set_const("freq", Value::Null);
    }
    if let Some(pa) = persons_attributes.as_mut().filter(|p| !p.has("freq")) {
        pa.set_const("freq", Value::Null);
    }
    if let Some(ha) = hhs_attributes.as_mut().filter(|h| !h.has("freq")) {
        ha.set_const("freq", Value::Null);
    }
}

fn num_of(v: &Value) -> Option<Num> {
    if is_missing(v) {
        return None;
    }
    Num::from_value(v)
}

fn area_of(v: Option<&Value>) -> Option<Sym> {
    v.filter(|v| !is_missing(v)).map(|v| Sym::new(&key_str(v)))
}

fn typed_id(v: &Value) -> Option<Value> {
    match v {
        Value::Str(_) => None,
        other => Some(other.clone()),
    }
}

/// Build a population of households and persons (without plans).
///
/// Households are taken first from the household attributes, then from the
/// person attributes, then from the trips; people likewise. The first source
/// to mention a household or person wins.
pub fn build_population(
    trips: Option<&Frame>,
    persons_attributes: Option<&Frame>,
    hhs_attributes: Option<&Frame>,
) -> Result<Population> {
    let mut population = Population::new();
    let persons_attributes = persons_attributes.filter(|p| p.has("hid"));
    let trips = trips.filter(|t| t.has("hid"));

    if let Some(ha) = hhs_attributes {
        households_with_attributes(&mut population, ha)?;
    }
    if let Some(pa) = persons_attributes {
        households_by_id(&mut population, pa)?;
    }
    if let Some(tr) = trips {
        households_by_id(&mut population, tr)?;
    }
    if let Some(pa) = persons_attributes {
        persons_with_attributes(&mut population, pa)?;
    }
    if let Some(tr) = trips {
        persons_by_id(&mut population, tr)?;
    }
    Ok(population)
}

/// Add a household, with its attributes, weight and home zone, for each row
/// of the household attributes.
fn households_with_attributes(population: &mut Population, ha: &Frame) -> Result<()> {
    for (key, rows) in ha.groupby(&["hid"])? {
        let hid = key_str(&key[0]);
        if population.contains(&hid) {
            continue;
        }
        let row = rows[0];
        let mut attributes = Attributes::new();
        for (name, col) in &ha.columns {
            if name != "hid" {
                attributes.insert(name.clone(), col[row].clone());
            }
        }
        let freq = attributes.shift_remove("freq").and_then(|v| num_of(&v));
        let area = area_of(attributes.shift_remove("hzone").as_ref());
        let mut hh = Household::new(hid).with_attributes(attributes);
        hh.hid_attribute = typed_id(&key[0]);
        hh.hh_freq = freq;
        if let Some(a) = area {
            hh = hh.with_area(&a);
        }
        population.add(hh);
    }
    Ok(())
}

/// Add any household not yet known that `frame` (person attributes or trips)
/// mentions, with its home zone if given.
fn households_by_id(population: &mut Population, frame: &Frame) -> Result<()> {
    for (key, rows) in frame.groupby(&["hid"])? {
        let hid = key_str(&key[0]);
        if population.contains(&hid) {
            continue;
        }
        let mut hh = Household::new(hid);
        hh.hid_attribute = typed_id(&key[0]);
        if let Some(a) = area_of(frame.get("hzone", rows[0])) {
            hh = hh.with_area(&a);
        }
        population.add(hh);
    }
    Ok(())
}

/// Add each person in the person attributes to their household, with their
/// attributes, weight and home zone.
fn persons_with_attributes(population: &mut Population, pa: &Frame) -> Result<()> {
    for (key, rows) in pa.groupby(&["hid"])? {
        let hid = key_str(&key[0]);
        let Some(household) = population.get_mut(&hid) else { continue };
        for row in rows {
            let pid_value = &pa.col("pid")?[row];
            let pid = key_str(pid_value);
            if household.people.contains_key(&pid) {
                continue;
            }
            let mut attributes = Attributes::new();
            for (name, col) in &pa.columns {
                if name != "hid" && name != "pid" {
                    attributes.insert(name.clone(), col[row].clone());
                }
            }
            let home_area = area_of(attributes.get("hzone"));
            let freq = attributes.shift_remove("freq").and_then(|v| num_of(&v));
            let mut person = Person::new(pid).with_attributes(attributes);
            person.pid_attribute = typed_id(pid_value);
            person.person_freq = freq;
            if let Some(a) = home_area {
                person.set_area(&a);
            }
            household.add(person);
        }
    }
    Ok(())
}

/// Add any person not yet known who appears in the trips.
fn persons_by_id(population: &mut Population, tr: &Frame) -> Result<()> {
    for (key, rows) in tr.groupby(&["hid", "pid"])? {
        let hid = key_str(&key[0]);
        let pid = key_str(&key[1]);
        let Some(household) = population.get_mut(&hid) else { continue };
        if household.people.contains_key(&pid) {
            continue;
        }
        let mut person = Person::new(pid);
        person.pid_attribute = typed_id(&key[1]);
        if let Some(a) = area_of(tr.get("hzone", rows[0])) {
            person.set_area(&a);
        }
        household.add(person);
    }
    Ok(())
}

/// Row order and sequence numbers for trips.
fn prepare_trips(trips: &Frame, sort_by_seq: Option<bool>) -> Result<(Vec<usize>, Vec<Value>)> {
    let has_seq = trips.has("seq");
    let sort = sort_by_seq.unwrap_or(has_seq);
    let hid = trips.col("hid")?;
    let pid = trips.col("pid")?;
    let seq: Vec<Value> = if has_seq {
        trips.col("seq")?.clone()
    } else {
        let mut counts: IndexMap<(String, String), i64> = IndexMap::new();
        (0..trips.len())
            .map(|r| {
                if is_missing(&hid[r]) || is_missing(&pid[r]) {
                    return Value::Int(0);
                }
                let c = counts.entry((key_str(&hid[r]), key_str(&pid[r]))).or_insert(0);
                let v = *c;
                *c += 1;
                Value::Int(v)
            })
            .collect()
    };
    let mut order: Vec<usize> = (0..trips.len()).collect();
    if sort {
        order.sort_by(|a, b| {
            cmp_values(&hid[*a], &hid[*b])
                .then_with(|| cmp_values(&pid[*a], &pid[*b]))
                .then_with(|| cmp_values(&seq[*a], &seq[*b]))
                .then(Ordering::Equal)
        });
    }
    Ok((order, seq))
}

/// Generic parse of a time: integers are minutes, strings are `%Y-%m-%d %H:%M:%S`.
pub fn parse_time(v: &Value) -> Result<Time> {
    match v {
        Value::Int(m) => Ok(Time::from_minutes(*m)),
        Value::Str(s) => Time::parse_datetime(s),
        other => Err(PamError::WrongKind(format!(
            "Cannot parse {} that is not int (assuming minutes) or str (%Y-%m-%d %H:%M:%S)",
            other.to_text()
        ))),
    }
}

fn parse_point(v: &Value) -> Result<Option<Point>> {
    if is_missing(v) {
        return Ok(None);
    }
    let s = v.to_text();
    let err = || PamError::InvalidValue(format!("Cannot parse point location from '{s}', expected WKT 'POINT (x y)'"));
    let t = s.trim();
    let inner = t
        .strip_prefix("POINT")
        .map(|r| r.trim())
        .and_then(|r| r.strip_prefix('('))
        .and_then(|r| r.strip_suffix(')'))
        .ok_or_else(err)?;
    let parts: Vec<&str> = inner.split_whitespace().collect();
    if parts.len() < 2 {
        return Err(err());
    }
    Ok(Some(Point::new(parts[0].parse().map_err(|_| err())?, parts[1].parse().map_err(|_| err())?)))
}

fn lower(v: &Value, col: &str) -> Result<String> {
    match v {
        Value::Str(s) => Ok(s.to_lowercase()),
        other => Err(PamError::WrongKind(format!("trips column '{col}' must be a string, found {}", other.to_text()))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Parser {
    TourBased,
    TripBased,
    FromTo,
}

fn travel_diary_read(
    trips: Frame,
    persons_attributes: Option<&Frame>,
    hhs_attributes: Option<&Frame>,
    include_loc: bool,
    sort_by_seq: Option<bool>,
    parser: Parser,
) -> Result<Population> {
    let mut population = build_population(Some(&trips), persons_attributes, hhs_attributes)?;
    let (order, seqs) = prepare_trips(&trips, sort_by_seq)?;

    let hid_col = trips.col("hid")?;
    let pid_col = trips.col("pid")?;
    let purp_col = if parser == Parser::FromTo { trips.col("dact")? } else { trips.col("purp")? };
    let mode_col = trips.col("mode")?;
    let ozone = trips.col("ozone")?;
    let dzone = trips.col("dzone")?;
    let tst = trips.col("tst")?;
    let tet = trips.col("tet")?;
    let freq = trips.col("freq")?;
    let distance = trips.columns.get("distance");

    for row in order {
        let hid = key_str(&hid_col[row]);
        let pid = key_str(&pid_col[row]);
        let Some(person) = population.get_mut(&hid).and_then(|h| h.people.get_mut(&pid)) else {
            continue;
        };
        let (start_loc, end_loc) = if include_loc {
            (parse_point(&trips.col("start_loc")?[row])?, parse_point(&trips.col("end_loc")?[row])?)
        } else {
            (None, None)
        };
        if person.plan.day.is_empty() {
            let first_act = match parser {
                Parser::TourBased => None,
                Parser::TripBased => Some("home".to_string()),
                Parser::FromTo => Some(lower(&trips.col("oact")?[row], "oact")?),
            };
            person.add(Activity {
                seq: Some(0),
                act: first_act.map(Sym::from),
                location: Location { loc: start_loc, link: None, area: area_of(Some(&ozone[row])) },
                start_time: START_OF_DAY,
                end_time: START_OF_DAY,
                freq: None,
                selected: 0,
            })?;
        }
        let purpose = lower(&purp_col[row], "purp")?;
        let seq = seqs[row].as_i64().unwrap_or(0) as i32;
        let leg = Leg {
            seq: Some(seq),
            purp: Some(Sym::new(&purpose)),
            mode: Some(Sym::from(lower(&mode_col[row], "mode")?)),
            start_location: Location { loc: start_loc, link: None, area: area_of(Some(&ozone[row])) },
            end_location: Location { loc: end_loc, link: None, area: area_of(Some(&dzone[row])) },
            start_time: parse_time(&tst[row])?,
            end_time: parse_time(&tet[row])?,
            recorded_distance: distance.and_then(|d| d[row].as_f64()).filter(|d| !d.is_nan()),
            freq: if parser == Parser::TourBased { num_of(&freq[row]) } else { None },
            ..Default::default()
        };
        person.add(leg)?;
        person.add(Activity {
            seq: Some(seq + 1),
            act: if parser == Parser::TourBased { None } else { Some(Sym::from(purpose)) },
            location: Location { loc: end_loc, link: None, area: area_of(Some(&dzone[row])) },
            start_time: parse_time(&tet[row])?,
            end_time: parse_time(&tet[row])?,
            freq: None,
            selected: 0,
        })?;
    }

    for person in population.people_mut() {
        person.plan.day.shrink_to_fit();
        if !person.plan.day.is_empty() {
            person.plan.finalise_activity_end_times();
            if parser == Parser::TourBased {
                person.plan.infer_activities_from_tour_purpose();
                person.plan.set_leg_purposes();
            }
        } else {
            person.stay_at_home();
        }
    }
    population.shrink_to_fit();
    Ok(population)
}

/// Return the trips of a weighted random sample of the travel population.
pub fn sample_population(trips: &Frame, sample_perc: f64, weight_col: &str, rng: &mut Random) -> Result<Frame> {
    // total weight per person, in sorted person order
    let groups = trips.groupby(&["pid"])?;
    let weights_col = trips.col(weight_col)?;
    let mut weights: Vec<f64> = groups
        .iter()
        .map(|(_, rows)| rows.iter().filter_map(|r| weights_col[*r].as_f64()).filter(|w| !w.is_nan()).sum())
        .collect();
    let n = (groups.len() as f64 * sample_perc).round() as usize;
    let mut chosen: Vec<String> = Vec::new();
    // weighted sampling without replacement
    for _ in 0..n.min(groups.len()) {
        let total: f64 = weights.iter().sum();
        if total <= 0.0 {
            break;
        }
        let i = rng.weighted_index(&weights);
        chosen.push(key_str(&groups[i].0[0]));
        weights[i] = 0.0;
    }
    let pid = trips.col("pid")?;
    let rows: Vec<usize> = (0..trips.len()).filter(|r| chosen.contains(&key_str(&pid[*r]))).collect();
    Ok(trips.take(&rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(name: &str) -> Frame {
        Frame::read_csv(&format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// The rows of a table whose household is one of those given.
    fn of(frame: &Frame, households: &[String]) -> Frame {
        let hid = frame.col("hid").unwrap();
        let rows: Vec<usize> = (0..frame.len()).filter(|row| households.contains(&key_str(&hid[*row]))).collect();
        frame.take(&rows)
    }

    fn tables(population: &Population, name: &str) -> Vec<Vec<u8>> {
        let dir = std::env::temp_dir().join(format!("pam-diary-parts-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::write::to_csv(population, &dir.to_string_lossy(), None, None, false).unwrap();
        ["households", "people", "legs", "activities"]
            .iter()
            .map(|table| std::fs::read(dir.join(format!("{table}.csv"))).unwrap())
            .collect()
    }

    /// Built from the rows of a few households at a time and appended, a population is
    /// the one built from the whole tables.
    #[test]
    fn a_population_built_in_parts_is_the_one_built_whole() {
        let (trips, persons, hhs) = (data("trips.csv"), data("persons.csv"), data("hhs.csv"));
        let options = DiaryOptions::default();
        let whole = load_travel_diary(trips.clone(), Some(persons.clone()), Some(hhs.clone()), &options).unwrap();
        let households: Vec<String> = whole.households.keys().cloned().collect();
        assert!(households.len() >= 2);
        for size in [1, 2, households.len()] {
            let mut built = Population::new();
            for part in households.chunks(size) {
                let (t, p, h) = (of(&trips, part), of(&persons, part), of(&hhs, part));
                let more = load_travel_diary(t, Some(p), Some(h), &options).unwrap();
                assert_eq!(built.append(more).unwrap(), part.len());
            }
            assert_eq!(built.households.keys().collect::<Vec<_>>(), whole.households.keys().collect::<Vec<_>>());
            assert!(tables(&built, "parts") == tables(&whole, "whole"), "in parts of {size}");
        }
        // a household cannot come twice
        let again = load_travel_diary(trips.clone(), Some(persons.clone()), Some(hhs.clone()), &options).unwrap();
        let mut built = load_travel_diary(trips, Some(persons), Some(hhs), &options).unwrap();
        assert!(built.append(again).is_err());
        assert_eq!(built.households.len(), households.len());
    }
}
