//! A population held as columns.
//!
//! [`Population`] holds each household as an object, with an object for each person and
//! for each activity and leg of their day. Every operation of this crate works on those
//! objects, and they cost a few thousand bytes a person. [`Columns`] holds the same
//! households in a few hundred: one column for each thing a household, a person, an
//! activity or a leg has, with a value in it for each of them.
//!
//! Nothing is lost by it. A household asked for is made from the columns as the object it
//! was given as, equal in everything it holds, and a household changed is written back.
//! That is how [`Households`] is met, so whatever is written on households one at a time
//! works on either way of holding them.
//!
//! A column takes little because of what a population is like:
//!
//! - a zone, an activity type, a mode, a weight or an attribute has few different values,
//!   so each different value is held once and a row holds its position among them, in one
//!   byte while there are no more than 256 of them and in two up to 65,536;
//! - a column in which every row has the same value holds only that value;
//! - a time of day is held in whole seconds while every time is one;
//! - a leg starts and ends where the activities either side of it are, so its ends are
//!   held only where they are not those;
//! - points are held only once one has been given.
//!
//! The columns have no place for a few things a household can have: vehicles, plans that
//! were not selected, a route or attributes on a leg, a day that is not activities and
//! legs in turn, a map as the value of an attribute, a person held under a key that is not
//! their id. A household with any of them is kept as the object it is, among the others
//! and in its place in the order, at the cost it has in a [`Population`].
use super::population::held_in;
use super::{Held, Household, Households, Person, Population, shape_of};
use crate::activity::{Activity, Leg, Plan, PlanComponent, Route};
use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::sym::{StrMap, Sym};
use crate::time::{MICROS, Time};
use crate::value::{Attributes, Num, Value};
use crate::vehicles::VehicleManager;
use indexmap::{Equivalent, IndexMap, IndexSet};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::mem::size_of;

/// Whole numbers from 0, each in as few bytes as the largest of them needs. While every
/// one of them is 0, only how many there are is held.
#[derive(Debug, Clone)]
enum Codes {
    Zeros(usize),
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
}

impl Default for Codes {
    fn default() -> Codes {
        Codes::Zeros(0)
    }
}

impl Codes {
    fn len(&self) -> usize {
        match self {
            Codes::Zeros(rows) => *rows,
            Codes::U8(codes) => codes.len(),
            Codes::U16(codes) => codes.len(),
            Codes::U32(codes) => codes.len(),
        }
    }
    fn get(&self, row: usize) -> u32 {
        match self {
            Codes::Zeros(_) => 0,
            Codes::U8(codes) => codes[row] as u32,
            Codes::U16(codes) => codes[row] as u32,
            Codes::U32(codes) => codes[row],
        }
    }
    /// Make room for a number as large as `code`.
    fn widen(&mut self, code: u32) {
        let wider = match self {
            Codes::Zeros(rows) if code > u16::MAX as u32 => Codes::U32(vec![0; *rows]),
            Codes::Zeros(rows) if code > u8::MAX as u32 => Codes::U16(vec![0; *rows]),
            Codes::Zeros(rows) if code > 0 => Codes::U8(vec![0; *rows]),
            Codes::U8(codes) if code > u16::MAX as u32 => Codes::U32(codes.iter().map(|c| *c as u32).collect()),
            Codes::U8(codes) if code > u8::MAX as u32 => Codes::U16(codes.iter().map(|c| *c as u16).collect()),
            Codes::U16(codes) if code > u16::MAX as u32 => Codes::U32(codes.iter().map(|c| *c as u32).collect()),
            _ => return,
        };
        *self = wider;
    }
    /// Put a number in a row, or in a new row at the end.
    fn put(&mut self, at: Option<usize>, code: u32) {
        self.widen(code);
        match (self, at) {
            (Codes::Zeros(rows), None) => *rows += 1,
            (Codes::Zeros(_), Some(_)) => {}
            (Codes::U8(codes), None) => codes.push(code as u8),
            (Codes::U8(codes), Some(row)) => codes[row] = code as u8,
            (Codes::U16(codes), None) => codes.push(code as u16),
            (Codes::U16(codes), Some(row)) => codes[row] = code as u16,
            (Codes::U32(codes), None) => codes.push(code),
            (Codes::U32(codes), Some(row)) => codes[row] = code,
        }
    }
    fn bytes(&self) -> usize {
        match self {
            Codes::Zeros(_) => 0,
            Codes::U8(codes) => codes.capacity(),
            Codes::U16(codes) => codes.capacity() * size_of::<u16>(),
            Codes::U32(codes) => codes.capacity() * size_of::<u32>(),
        }
    }
}

/// A column of values of which there are few different ones: each different value once,
/// and for each row the position of its value among them.
#[derive(Debug, Clone, Default)]
struct Coded<K> {
    values: IndexSet<K>,
    codes: Codes,
}

impl<K: Hash + Eq> Coded<K> {
    /// A column of `rows` rows that all hold `value`.
    fn of(value: K, rows: usize) -> Coded<K> {
        let mut values = IndexSet::new();
        values.insert(value);
        Coded { values, codes: Codes::Zeros(rows) }
    }
    fn len(&self) -> usize {
        self.codes.len()
    }
    fn get(&self, row: usize) -> &K {
        &self.values[self.codes.get(row) as usize]
    }
    /// Put a value in a row, or in a new row at the end. `own` makes the value to keep,
    /// the first time it is met.
    fn put<Q: Hash + Equivalent<K> + ?Sized>(&mut self, at: Option<usize>, value: &Q, own: impl FnOnce() -> K) {
        let code = match self.values.get_index_of(value) {
            Some(code) => code,
            None => self.values.insert_full(own()).0,
        };
        self.codes.put(at, code as u32);
    }
    fn bytes(&self) -> usize {
        // a set keeps, for each value it has room for, the value, its hash and its position
        self.values.capacity() * (size_of::<K>() + 2 * size_of::<usize>()) + self.codes.bytes()
    }
}

impl Coded<Option<Sym>> {
    fn keep(&mut self, at: Option<usize>, value: Option<Sym>) {
        self.put(at, &value, || value);
    }
}

impl Coded<Key> {
    fn keep(&mut self, at: Option<usize>, value: Looked<'_>) {
        self.put(at, &value, || value.own());
    }
    /// The bytes held, with the texts among the values.
    fn held(&self) -> usize {
        let texts: usize = self
            .values
            .iter()
            .map(|value| match value {
                Key::Text(text) => text.len(),
                _ => 0,
            })
            .sum();
        self.bytes() + texts
    }
}

/// What a row of a column of few different values holds: a number, a truth, a text, a
/// value that is missing, or nothing at all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Key {
    #[default]
    Nothing,
    Null,
    Bool(bool),
    Whole(i64),
    /// The bits of a real number, so that every one of them is told from every other.
    Real(u64),
    Text(Box<str>),
}

/// A [`Key`] that borrows its text, to look a value up without making a copy of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Looked<'a> {
    Nothing,
    Null,
    Bool(bool),
    Whole(i64),
    Real(u64),
    Text(&'a str),
}

impl Key {
    fn looked(&self) -> Looked<'_> {
        match self {
            Key::Nothing => Looked::Nothing,
            Key::Null => Looked::Null,
            Key::Bool(truth) => Looked::Bool(*truth),
            Key::Whole(whole) => Looked::Whole(*whole),
            Key::Real(bits) => Looked::Real(*bits),
            Key::Text(text) => Looked::Text(text),
        }
    }
    fn value(&self) -> Option<Value> {
        match self {
            Key::Nothing => None,
            Key::Null => Some(Value::Null),
            Key::Bool(truth) => Some(Value::Bool(*truth)),
            Key::Whole(whole) => Some(Value::Int(*whole)),
            Key::Real(bits) => Some(Value::Float(f64::from_bits(*bits))),
            Key::Text(text) => Some(Value::Str(text.to_string())),
        }
    }
    fn num(&self) -> Option<Num> {
        match self {
            Key::Whole(whole) => Some(Num::Int(*whole)),
            Key::Real(bits) => Some(Num::Float(f64::from_bits(*bits))),
            _ => None,
        }
    }
    fn real(&self) -> Option<f64> {
        match self {
            Key::Real(bits) => Some(f64::from_bits(*bits)),
            _ => None,
        }
    }
    fn whole(&self) -> Option<i32> {
        match self {
            Key::Whole(whole) => Some(*whole as i32),
            _ => None,
        }
    }
}

impl Hash for Key {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.looked().hash(state)
    }
}

impl Equivalent<Key> for Looked<'_> {
    fn equivalent(&self, key: &Key) -> bool {
        *self == key.looked()
    }
}

impl<'a> Looked<'a> {
    fn of_value(value: Option<&'a Value>) -> Looked<'a> {
        match value {
            None => Looked::Nothing,
            Some(Value::Null) => Looked::Null,
            Some(Value::Bool(truth)) => Looked::Bool(*truth),
            Some(Value::Int(whole)) => Looked::Whole(*whole),
            Some(Value::Float(real)) => Looked::Real(real.to_bits()),
            Some(Value::Str(text)) => Looked::Text(text),
            // a household with a map among its values is kept as an object, so none comes here
            Some(Value::Map(_)) => Looked::Null,
        }
    }
    fn of_num(num: Option<Num>) -> Looked<'a> {
        match num {
            None => Looked::Nothing,
            Some(Num::Int(whole)) => Looked::Whole(whole),
            Some(Num::Float(real)) => Looked::Real(real.to_bits()),
        }
    }
    fn of_real(real: Option<f64>) -> Looked<'a> {
        real.map_or(Looked::Nothing, |real| Looked::Real(real.to_bits()))
    }
    fn of_whole(whole: Option<i32>) -> Looked<'a> {
        whole.map_or(Looked::Nothing, |whole| Looked::Whole(whole as i64))
    }
    fn own(self) -> Key {
        match self {
            Looked::Nothing => Key::Nothing,
            Looked::Null => Key::Null,
            Looked::Bool(truth) => Key::Bool(truth),
            Looked::Whole(whole) => Key::Whole(whole),
            Looked::Real(bits) => Key::Real(bits),
            Looked::Text(text) => Key::Text(text.into()),
        }
    }
}

/// Times of day: in whole seconds while every one of them is a whole number of seconds
/// that fits, and as they are once one is not.
#[derive(Debug, Clone)]
enum Times {
    Seconds(Vec<i32>),
    Exact(Vec<i64>),
}

impl Default for Times {
    fn default() -> Times {
        Times::Seconds(Vec::new())
    }
}

impl Times {
    fn len(&self) -> usize {
        match self {
            Times::Seconds(seconds) => seconds.len(),
            Times::Exact(exact) => exact.len(),
        }
    }
    fn get(&self, row: usize) -> Time {
        match self {
            Times::Seconds(seconds) => Time(seconds[row] as i64 * MICROS),
            Times::Exact(exact) => Time(exact[row]),
        }
    }
    /// Put a time in a row, or in a new row at the end.
    fn put(&mut self, at: Option<usize>, time: Time) {
        if let Times::Seconds(seconds) = self {
            match i32::try_from(time.0 / MICROS) {
                Ok(whole) if time.0 % MICROS == 0 => {
                    match at {
                        Some(row) => seconds[row] = whole,
                        None => seconds.push(whole),
                    }
                    return;
                }
                _ => *self = Times::Exact(seconds.iter().map(|s| *s as i64 * MICROS).collect()),
            }
        }
        if let Times::Exact(exact) = self {
            match at {
                Some(row) => exact[row] = time.0,
                None => exact.push(time.0),
            }
        }
    }
    fn bytes(&self) -> usize {
        match self {
            Times::Seconds(seconds) => seconds.capacity() * size_of::<i32>(),
            Times::Exact(exact) => exact.capacity() * size_of::<i64>(),
        }
    }
}

/// Real numbers, any of which may be missing. Nothing is held while every one is missing.
#[derive(Debug, Clone, Default)]
struct Reals {
    rows: usize,
    /// Not a number where one is missing; empty until one is not.
    values: Vec<f64>,
}

impl Reals {
    fn get(&self, row: usize) -> Option<f64> {
        self.values.get(row).copied().filter(|value| !value.is_nan())
    }
    /// Put a number in a row, or in a new row at the end.
    fn put(&mut self, at: Option<usize>, value: Option<f64>) {
        let held = value.is_some() || !self.values.is_empty();
        if held && self.values.len() < self.rows {
            self.values.resize(self.rows, f64::NAN);
        }
        let value = value.unwrap_or(f64::NAN);
        match at {
            Some(row) if held => self.values[row] = value,
            Some(_) => {}
            None => {
                if held {
                    self.values.push(value);
                }
                self.rows += 1;
            }
        }
    }
    fn bytes(&self) -> usize {
        self.values.capacity() * size_of::<f64>()
    }
}

/// Locations: an area, a link and a point each.
#[derive(Debug, Clone, Default)]
struct Places {
    area: Coded<Option<Sym>>,
    link: Coded<Option<Sym>>,
    x: Reals,
    y: Reals,
}

impl Places {
    fn get(&self, row: usize) -> Location {
        let loc = match (self.x.get(row), self.y.get(row)) {
            (Some(x), Some(y)) => Some(Point::new(x, y)),
            _ => None,
        };
        Location { loc, link: *self.link.get(row), area: *self.area.get(row) }
    }
    fn put(&mut self, at: Option<usize>, location: &Location) {
        self.area.keep(at, location.area);
        self.link.keep(at, location.link);
        self.x.put(at, location.loc.map(|point| point.x));
        self.y.put(at, location.loc.map(|point| point.y));
    }
    fn bytes(&self) -> usize {
        self.area.bytes() + self.link.bytes() + self.x.bytes() + self.y.bytes()
    }
}

/// True if a location can be held in [`Places`]: its point, if it has one, is two numbers.
fn placed(location: &Location) -> bool {
    location.loc.is_none_or(|point| !point.x.is_nan() && !point.y.is_nan())
}

/// True if two locations are the same in everything they hold.
fn same(a: &Location, b: &Location) -> bool {
    let bits = |point: Option<Point>| point.map(|point| (point.x.to_bits(), point.y.to_bits()));
    a.area == b.area && a.link == b.link && bits(a.loc) == bits(b.loc)
}

/// Texts end to end, and where each of them ends.
#[derive(Debug, Clone, Default)]
struct Texts {
    text: String,
    ends: Vec<u32>,
}

impl Texts {
    fn len(&self) -> usize {
        self.ends.len()
    }
    fn get(&self, row: usize) -> &str {
        let start = if row == 0 { 0 } else { self.ends[row - 1] as usize };
        &self.text[start..self.ends[row] as usize]
    }
    /// True if there is room for this many more bytes of text.
    fn room(&self, more: usize) -> bool {
        self.text.len() + more <= u32::MAX as usize
    }
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.ends.push(self.text.len() as u32);
    }
    fn bytes(&self) -> usize {
        self.text.capacity() + self.ends.capacity() * size_of::<u32>()
    }
}

/// The attributes of each row: which names it has and in what order, and its value for
/// each of them.
#[derive(Debug, Clone, Default)]
struct Attrs {
    /// Each different list of names a row has, in the order the row has them.
    layouts: IndexSet<Vec<Sym>>,
    /// For each layout, the column of each of its names.
    columns_of: Vec<Vec<u32>>,
    /// The layout of each row.
    layout: Codes,
    /// The layout of the row last put: nearly every row has the layout of the row before it.
    recent: usize,
    /// A column for each name, with a value for every row: nothing where the row does not
    /// have the name.
    columns: IndexMap<Sym, Coded<Key>>,
}

impl Attrs {
    /// The layout these attributes have, if it has been met.
    fn met(&self, attributes: &Attributes) -> Option<usize> {
        let items = attributes.items();
        if let Some(layout) = self.layouts.get_index(self.recent)
            && layout.len() == items.len()
            && layout.iter().zip(items).all(|(name, (held, _))| name == held)
        {
            return Some(self.recent);
        }
        let names: Vec<Sym> = items.iter().map(|(name, _)| *name).collect();
        self.layouts.get_index_of(&names)
    }
    /// True if these attributes can be held: no value is a map, and no name comes twice.
    fn fits(&self, attributes: &Attributes) -> bool {
        let items = attributes.items();
        if items.iter().any(|(_, value)| matches!(value, Value::Map(_))) {
            return false;
        }
        self.met(attributes).is_some()
            || items.iter().enumerate().all(|(i, (name, _))| items[..i].iter().all(|(other, _)| other != name))
    }
    fn get(&self, row: usize) -> Attributes {
        let layout = self.layout.get(row) as usize;
        let items = self.layouts[layout]
            .iter()
            .zip(&self.columns_of[layout])
            .map(|(name, column)| (*name, self.columns[*column as usize].get(row).value().unwrap_or(Value::Null)))
            .collect();
        Attributes::from_items(items)
    }
    /// Put attributes in a row, or in a new row at the end.
    fn put(&mut self, at: Option<usize>, attributes: &Attributes) {
        let rows = self.layout.len();
        let layout = match self.met(attributes) {
            Some(layout) => layout,
            None => {
                let names: Vec<Sym> = attributes.items().iter().map(|(name, _)| *name).collect();
                let mut columns = Vec::with_capacity(names.len());
                for name in &names {
                    let column = match self.columns.get_index_of(name) {
                        Some(column) => column,
                        None => self.columns.insert_full(*name, Coded::of(Key::Nothing, rows)).0,
                    };
                    columns.push(column as u32);
                }
                self.columns_of.push(columns);
                self.layouts.insert_full(names).0
            }
        };
        self.recent = layout;
        if let Some(row) = at {
            // the names the row had hold nothing, until those it now has are put
            let before = self.layout.get(row) as usize;
            for column in &self.columns_of[before] {
                self.columns[*column as usize].keep(at, Looked::Nothing);
            }
        }
        self.layout.put(at, layout as u32);
        for ((_, value), column) in attributes.items().iter().zip(&self.columns_of[layout]) {
            self.columns[*column as usize].keep(at, Looked::of_value(Some(value)));
        }
        if at.is_none() {
            // a row has a value in every column
            for column in self.columns.values_mut() {
                if column.len() == rows {
                    column.keep(None, Looked::Nothing);
                }
            }
        }
    }
    fn bytes(&self) -> usize {
        let layouts: usize = self.layouts.iter().map(|names| names.capacity() * size_of::<Sym>()).sum();
        let columns_of: usize = self.columns_of.iter().map(|columns| columns.capacity() * size_of::<u32>()).sum();
        let columns: usize = self.columns.values().map(Coded::held).sum();
        layouts + columns_of + self.layout.bytes() + columns
    }
}

/// The rows of an item, from where the ends of each item's rows are held: from the end of
/// the item before it to its own.
fn span(ends: &[u32], item: usize) -> (usize, usize) {
    (if item == 0 { 0 } else { ends[item - 1] as usize }, ends[item] as usize)
}

/// A row for each household.
#[derive(Debug, Clone, Default)]
struct HouseholdRows {
    hid: Texts,
    /// Where the people of each household end.
    people: Vec<u32>,
    attributes: Attrs,
    freq: Coded<Key>,
    id_attribute: Coded<Key>,
    place: Places,
}

/// A row for each person.
#[derive(Debug, Clone, Default)]
struct PersonRows {
    pid: Texts,
    id_attribute: Coded<Key>,
    freq: Coded<Key>,
    attributes: Attrs,
    home: Places,
    plan_home: Places,
    plan_freq: Coded<Key>,
    score: Coded<Key>,
    /// Where the activities of each person end.
    activities: Vec<u32>,
    /// Where the legs of each person end.
    legs: Vec<u32>,
}

/// A row for each activity.
#[derive(Debug, Clone, Default)]
struct ActivityRows {
    seq: Coded<Key>,
    act: Coded<Option<Sym>>,
    place: Places,
    start: Times,
    end: Times,
    freq: Coded<Key>,
}

impl ActivityRows {
    fn rows(&self) -> usize {
        self.start.len()
    }
    fn get(&self, row: usize) -> Activity {
        Activity {
            seq: self.seq.get(row).whole(),
            act: *self.act.get(row),
            location: self.place.get(row),
            start_time: self.start.get(row),
            end_time: self.end.get(row),
            freq: self.freq.get(row).num(),
            selected: 0,
        }
    }
    fn put(&mut self, at: Option<usize>, activity: &Activity) {
        self.seq.keep(at, Looked::of_whole(activity.seq));
        self.act.keep(at, activity.act);
        self.place.put(at, &activity.location);
        self.start.put(at, activity.start_time);
        self.end.put(at, activity.end_time);
        self.freq.keep(at, Looked::of_num(activity.freq));
    }
    fn bytes(&self) -> usize {
        self.seq.held()
            + self.act.bytes()
            + self.place.bytes()
            + self.start.bytes()
            + self.end.bytes()
            + self.freq.held()
    }
}

/// A row for each leg.
#[derive(Debug, Clone, Default)]
struct LegRows {
    seq: Coded<Key>,
    purp: Coded<Option<Sym>>,
    mode: Coded<Option<Sym>>,
    start: Times,
    end: Times,
    freq: Coded<Key>,
    distance: Reals,
    /// 1 for a leg that does not start and end where the activities either side of it are:
    /// where it does is then in `from` and `to`. In the rows of the other legs they hold
    /// nothing, so points take no room for them until some leg has one of its own.
    apart: Codes,
    from: Places,
    to: Places,
}

impl LegRows {
    fn rows(&self) -> usize {
        self.start.len()
    }
    /// The leg of a row, without where it starts and ends.
    fn get(&self, row: usize) -> Leg {
        Leg {
            seq: self.seq.get(row).whole(),
            purp: *self.purp.get(row),
            mode: *self.mode.get(row),
            start_location: Location::default(),
            end_location: Location::default(),
            start_time: self.start.get(row),
            end_time: self.end.get(row),
            freq: self.freq.get(row).num(),
            recorded_distance: self.distance.get(row),
            attributes: StrMap::new(),
            route: Route::default(),
        }
    }
    /// Put a leg in a row, or in a new row at the end, without where it starts and ends.
    fn put(&mut self, at: Option<usize>, leg: &Leg) {
        self.seq.keep(at, Looked::of_whole(leg.seq));
        self.purp.keep(at, leg.purp);
        self.mode.keep(at, leg.mode);
        self.start.put(at, leg.start_time);
        self.end.put(at, leg.end_time);
        self.freq.keep(at, Looked::of_num(leg.freq));
        self.distance.put(at, leg.recorded_distance);
    }
    /// Put where a leg starts and ends in a row, or in a new row at the end: nothing, for a
    /// leg that starts and ends where the activities either side of it are.
    fn put_ends(&mut self, at: Option<usize>, ends: Option<(&Location, &Location)>) {
        let nowhere = Location::default();
        self.apart.put(at, ends.is_some() as u32);
        let (from, to) = ends.unwrap_or((&nowhere, &nowhere));
        self.from.put(at, from);
        self.to.put(at, to);
    }
    /// Where a leg starts and ends, if that is not where the activities either side of it are.
    fn ends(&self, row: usize) -> Option<(Location, Location)> {
        (self.apart.get(row) == 1).then(|| (self.from.get(row), self.to.get(row)))
    }
    fn bytes(&self) -> usize {
        self.seq.held()
            + self.purp.bytes()
            + self.mode.bytes()
            + self.start.bytes()
            + self.end.bytes()
            + self.freq.held()
            + self.distance.bytes()
            + self.apart.bytes()
            + self.from.bytes()
            + self.to.bytes()
    }
}

/// A number made from an id.
fn number(id: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

/// Households held as columns of values, in a tenth of the memory of a [`Population`] or less.
///
/// A [`Population`] holds an object for each household, each person and each activity and
/// leg of their day, at a few thousand bytes a person. This holds the same households in a
/// few hundred: a column for each thing a household, a person, an activity or a leg has,
/// with a value in it for each of them. Few different values (zones, activity types,
/// modes, weights, attributes) are held once each, with a byte or two a row to say which.
///
/// Nothing is lost by it. A household asked for is made from the columns as the object it
/// was given as, equal in everything it holds, and one that is changed is written back.
/// That is how this is [`Households`], so whatever works on households one at a time works
/// on a `Population` and on this alike, and does the same thing.
///
/// The columns have no place for vehicles, plans that were not selected, a route or
/// attributes on a leg, a day that is not activities and legs in turn, a map as the value
/// of an attribute, or a person held under a key that is not their id. A household with
/// any of them is kept as the object it is, in its place in the order
/// ([`Columns::kept_as_objects`]).
///
/// Up to four thousand million people, activities and legs are held, and four gigabytes of
/// ids.
#[derive(Debug, Clone, Default)]
pub struct Columns {
    /// A name for the population, used for output folders and plot labels.
    pub name: Option<String>,
    /// Vehicle types and any vehicles not assigned to a person.
    pub vehicles_manager: VehicleManager,
    households: HouseholdRows,
    people: PersonRows,
    activities: ActivityRows,
    legs: LegRows,
    /// The households kept as objects, by position. One of them has a row among the
    /// households, for its id, and what its other rows hold is not looked at.
    whole: HashMap<u32, Box<Household>>,
    /// A number made from the id of each household, by which an id that is already here is
    /// found without the ids being held a second time.
    ids: HashSet<u64>,
}

impl Columns {
    /// No households.
    pub fn new() -> Columns {
        Columns::default()
    }

    /// The households of a population, held as columns, with its name and its vehicles.
    /// A household is known by its own id, whatever key the population held it under.
    pub fn from_population(population: Population) -> Result<Columns> {
        let mut columns =
            Columns { name: population.name, vehicles_manager: population.vehicles_manager, ..Default::default() };
        for (_, household) in population.households {
            columns.add(household)?;
        }
        Ok(columns)
    }

    /// The households as a population of objects, with the name and the vehicles.
    pub fn to_population(&self) -> Population {
        let mut population = Population {
            name: self.name.clone(),
            vehicles_manager: self.vehicles_manager.clone(),
            ..Default::default()
        };
        for position in 0..self.count() {
            population.add(self.household(position).into_owned());
        }
        population
    }

    /// Add a household after those already here. One whose id is already here is an error.
    pub fn add(&mut self, household: Household) -> Result<()> {
        if self.has(&household.hid) {
            return Err(PamError::InvalidInput(format!("household {} is already in the population", household.hid)));
        }
        self.take(household)
    }

    /// Move the households of a population in after those already here, and return how
    /// many came, as [`Population::append`] does: a household id that is in both is an
    /// error, and then nothing is moved. Only households come.
    pub fn append(&mut self, other: Population) -> Result<usize> {
        if let Some(household) = other.households.values().find(|household| self.has(&household.hid)) {
            return Err(PamError::InvalidInput(format!("household {} is already in the population", household.hid)));
        }
        let added = other.households.len();
        for (_, household) in other.households {
            self.take(household)?;
        }
        Ok(added)
    }

    /// The numbers of people, activities and legs.
    pub fn sizes(&self) -> (usize, usize, usize) {
        if self.whole.is_empty() {
            return (self.people.pid.len(), self.activities.rows(), self.legs.rows());
        }
        (0..self.count())
            .map(|position| self.shape_at(position))
            .fold((0, 0, 0), |all, one| (all.0 + one.0, all.1 + one.1, all.2 + one.2))
    }

    /// How many households are kept as objects, for having something the columns have no
    /// place for.
    pub fn kept_as_objects(&self) -> usize {
        self.whole.len()
    }

    /// The bytes held, by what holds them, as [`Population::held`] gives them. The
    /// households kept as objects are counted as they are there.
    pub fn held(&self) -> Held {
        let ends = |ends: &Vec<u32>| ends.capacity() * size_of::<u32>();
        let (households, people) = (&self.households, &self.people);
        let mut held = Held {
            households: ends(&households.people)
                + households.freq.held()
                + households.id_attribute.held()
                + households.place.bytes()
                + self.ids.capacity() * (size_of::<u64>() + 1)
                + self.whole.capacity() * (size_of::<(u32, Box<Household>)>() + 1),
            people: ends(&people.activities)
                + ends(&people.legs)
                + people.id_attribute.held()
                + people.freq.held()
                + people.home.bytes()
                + people.plan_home.bytes()
                + people.plan_freq.held()
                + people.score.held(),
            attributes: households.attributes.bytes() + people.attributes.bytes(),
            plans: self.activities.bytes() + self.legs.bytes(),
            text: households.hid.bytes() + people.pid.bytes(),
        };
        for household in self.whole.values() {
            held.households += size_of::<Household>();
            held_in(household, &mut held);
        }
        held
    }

    /// The id of the household at a position, which must be one there is.
    fn id_at(&self, position: usize) -> &str {
        match self.whole.get(&(position as u32)) {
            Some(household) => household.hid.as_str(),
            None => self.households.hid.get(position),
        }
    }

    /// True if a household of this id is here.
    fn has(&self, hid: &str) -> bool {
        self.ids.contains(&number(hid)) && (0..self.count()).any(|position| self.id_at(position) == hid)
    }

    /// The numbers of people, activities and legs of the household at a position.
    fn shape_at(&self, position: usize) -> (usize, usize, usize) {
        if let Some(household) = self.whole.get(&(position as u32)) {
            return shape_of(household);
        }
        let (first, end) = span(&self.households.people, position);
        if first == end {
            return (0, 0, 0);
        }
        let activities = span(&self.people.activities, end - 1).1 - span(&self.people.activities, first).0;
        let legs = span(&self.people.legs, end - 1).1 - span(&self.people.legs, first).0;
        (end - first, activities, legs)
    }

    /// True if the columns have a place for everything a household has.
    fn regular(&self, household: &Household) -> bool {
        let id = |value: &Option<Value>| !matches!(value, Some(Value::Map(_)));
        self.households.attributes.fits(&household.attributes)
            && id(&household.hid_attribute)
            && placed(household.own_location())
            && household.people.iter().all(|(key, person)| {
                *key == person.pid
                    && person.vehicles.is_empty()
                    && person.plans_non_selected.is_empty()
                    && id(&person.pid_attribute)
                    && self.people.attributes.fits(&person.attributes)
                    && placed(&person.home_location)
                    && placed(&person.plan.home_location)
                    && person.plan.day.iter().enumerate().all(|(i, component)| match component {
                        PlanComponent::Activity(activity) => {
                            i % 2 == 0 && activity.selected == 0 && placed(&activity.location)
                        }
                        PlanComponent::Leg(leg) => {
                            i % 2 == 1
                                && leg.attributes.is_empty()
                                && leg.route == Route::default()
                                && leg.recorded_distance.is_none_or(|distance| !distance.is_nan())
                                && placed(&leg.start_location)
                                && placed(&leg.end_location)
                        }
                    })
            })
    }

    /// True if there are rows left for the people, activities and legs of a household.
    fn room(&self, household: &Household) -> bool {
        let most = u32::MAX as usize;
        let ids: usize = household.people.values().map(|person| person.pid.len()).sum();
        let parts: usize = household.people.values().map(|person| person.plan.day.len()).sum();
        self.people.pid.room(ids)
            && self.people.pid.len() + household.people.len() <= most
            && self.activities.rows() + parts <= most
            && self.legs.rows() + parts <= most
    }

    /// Add a household whose id is not here.
    fn take(&mut self, household: Household) -> Result<()> {
        let position = self.count();
        if position >= u32::MAX as usize || !self.households.hid.room(household.hid.len()) {
            return Err(PamError::InvalidInput(
                "there are more households, or more text in their ids, than can be held as columns".into(),
            ));
        }
        self.ids.insert(number(&household.hid));
        self.households.hid.push(&household.hid);
        if self.regular(&household) && self.room(&household) {
            self.write(None, &household);
        } else {
            // a row that holds nothing, so that every household has one
            let rows = &mut self.households;
            rows.attributes.put(None, &Attributes::new());
            rows.freq.keep(None, Looked::Nothing);
            rows.id_attribute.keep(None, Looked::Nothing);
            rows.place.put(None, &Location::default());
            rows.people.push(self.people.pid.len() as u32);
            self.whole.insert(position as u32, Box::new(household));
        }
        Ok(())
    }

    /// Write a household that the columns have a place for: over the rows it has, when
    /// `at` is its row and it has as many people, activities and legs as it had, and
    /// otherwise as new rows at the end. Its id is not written.
    fn write(&mut self, at: Option<usize>, household: &Household) {
        let rows = &mut self.households;
        rows.attributes.put(at, &household.attributes);
        rows.freq.keep(at, Looked::of_num(household.hh_freq));
        rows.id_attribute.keep(at, Looked::of_value(household.hid_attribute.as_ref()));
        rows.place.put(at, household.own_location());
        let mut row = at.map(|at| span(&rows.people, at).0);
        for person in household.people.values() {
            self.write_person(row, person);
            row = row.map(|row| row + 1);
        }
        if at.is_none() {
            self.households.people.push(self.people.pid.len() as u32);
        }
    }

    /// Write a person, as [`Columns::write`] writes a household.
    fn write_person(&mut self, at: Option<usize>, person: &Person) {
        let rows = &mut self.people;
        if at.is_none() {
            rows.pid.push(&person.pid);
        }
        rows.id_attribute.keep(at, Looked::of_value(person.pid_attribute.as_ref()));
        rows.freq.keep(at, Looked::of_num(person.person_freq));
        rows.attributes.put(at, &person.attributes);
        rows.home.put(at, &person.home_location);
        rows.plan_home.put(at, &person.plan.home_location);
        rows.plan_freq.keep(at, Looked::of_num(person.plan.plan_freq));
        rows.score.keep(at, Looked::of_real(person.plan.score));
        let mut activity_row = at.map(|at| span(&rows.activities, at).0);
        let mut leg_row = at.map(|at| span(&rows.legs, at).0);
        let day = &person.plan.day;
        let nowhere = Location::default();
        for (i, component) in day.iter().enumerate() {
            match component {
                PlanComponent::Activity(activity) => {
                    self.activities.put(activity_row, activity);
                    activity_row = activity_row.map(|row| row + 1);
                }
                PlanComponent::Leg(leg) => {
                    self.legs.put(leg_row, leg);
                    // where it starts and ends is held only if the activities either side are elsewhere
                    let before = i.checked_sub(1).and_then(|j| day[j].as_activity()).map_or(&nowhere, |a| &a.location);
                    let after = day.get(i + 1).and_then(|next| next.as_activity()).map_or(&nowhere, |a| &a.location);
                    let apart = !(same(&leg.start_location, before) && same(&leg.end_location, after));
                    self.legs.put_ends(leg_row, apart.then_some((&leg.start_location, &leg.end_location)));
                    leg_row = leg_row.map(|row| row + 1);
                }
            }
        }
        if at.is_none() {
            self.people.activities.push(self.activities.rows() as u32);
            self.people.legs.push(self.legs.rows() as u32);
        }
    }

    /// The household at a position, which must be one there is.
    fn household(&self, position: usize) -> Cow<'_, Household> {
        match self.whole.get(&(position as u32)) {
            Some(household) => Cow::Borrowed(&**household),
            None => Cow::Owned(self.read(position)),
        }
    }

    /// The household of a row, made from the columns.
    fn read(&self, position: usize) -> Household {
        let rows = &self.households;
        let mut household = Household::new(rows.hid.get(position));
        household.attributes = rows.attributes.get(position);
        household.hh_freq = rows.freq.get(position).num();
        household.hid_attribute = rows.id_attribute.get(position).value();
        household.set_own_location(rows.place.get(position));
        let (first, end) = span(&rows.people, position);
        household.people.reserve_exact(end - first);
        for row in first..end {
            let person = self.read_person(row);
            household.people.insert(person.pid.clone(), person);
        }
        household
    }

    /// The person of a row, made from the columns.
    fn read_person(&self, row: usize) -> Person {
        let rows = &self.people;
        let mut person = Person::new(rows.pid.get(row));
        person.pid_attribute = rows.id_attribute.get(row).value();
        person.person_freq = rows.freq.get(row).num();
        person.attributes = rows.attributes.get(row);
        person.home_location = rows.home.get(row);
        let (activities, legs) = (span(&rows.activities, row), span(&rows.legs, row));
        let (n_activities, n_legs) = (activities.1 - activities.0, legs.1 - legs.0);
        let mut day = Vec::with_capacity(n_activities + n_legs);
        for i in 0..n_activities.max(n_legs) {
            if i < n_activities {
                day.push(PlanComponent::Activity(self.activities.get(activities.0 + i)));
            }
            if i < n_legs {
                day.push(PlanComponent::Leg(self.legs.get(legs.0 + i)));
            }
        }
        // a leg starts and ends where the activities either side of it are, unless it is held apart
        for i in 0..n_legs {
            let at = 2 * i + 1;
            let (start, end) = match self.legs.ends(legs.0 + i) {
                Some(ends) => ends,
                None => {
                    let place = |part: Option<&PlanComponent>| {
                        part.and_then(|part| part.as_activity()).map(|a| a.location.clone()).unwrap_or_default()
                    };
                    (place(day.get(at - 1)), place(day.get(at + 1)))
                }
            };
            if let Some(PlanComponent::Leg(leg)) = day.get_mut(at) {
                leg.start_location = start;
                leg.end_location = end;
            }
        }
        person.plan = Plan {
            day,
            home_location: rows.plan_home.get(row),
            plan_freq: rows.plan_freq.get(row).num(),
            score: rows.score.get(row).real(),
        };
        person
    }

    /// True if a household can be written over the rows of the one at a position: it has
    /// the same id, the columns have a place for everything it has, and its people are
    /// those there were, each with as many activities and legs.
    fn fits_rows(&self, position: usize, household: &Household) -> bool {
        let (first, end) = span(&self.households.people, position);
        household.hid == self.households.hid.get(position)
            && household.people.len() == end - first
            && self.regular(household)
            && household.people.values().zip(first..end).all(|(person, row)| {
                let (activities, legs) = (span(&self.people.activities, row), span(&self.people.legs, row));
                person.pid == self.people.pid.get(row)
                    && person.num_activities() == activities.1 - activities.0
                    && person.num_legs() == legs.1 - legs.0
            })
    }
}

impl Households for Columns {
    fn count(&self) -> usize {
        self.households.hid.len()
    }
    fn id(&self, position: usize) -> Option<&str> {
        (position < self.count()).then(|| self.id_at(position))
    }
    fn shape(&self, position: usize) -> Option<(usize, usize, usize)> {
        (position < self.count()).then(|| self.shape_at(position))
    }
    fn at(&self, position: usize) -> Option<Cow<'_, Household>> {
        (position < self.count()).then(|| self.household(position))
    }
    fn find(&self, hid: &str) -> Option<usize> {
        if !self.ids.contains(&number(hid)) {
            return None;
        }
        (0..self.count()).find(|position| self.id_at(*position) == hid)
    }
    fn each(&self, f: &mut dyn FnMut(usize, &Household) -> Result<()>) -> Result<()> {
        for position in 0..self.count() {
            let household = self.household(position);
            f(position, &household)?;
        }
        Ok(())
    }
    /// A household held in columns is changed as an object made from them and written
    /// back: over its rows if it still fits them, and kept as an object from then on if
    /// it does not (it has more or fewer people, activities or legs than it had, another
    /// id, or something the columns have no place for). If `f` fails it is left as it was.
    fn change(&mut self, position: usize, f: &mut dyn FnMut(&mut Household) -> Result<()>) -> Result<()> {
        if position >= self.count() {
            return Err(PamError::OutOfRange(format!("there is no household at position {position}")));
        }
        if let Some(mut household) = self.whole.remove(&(position as u32)) {
            let done = f(&mut household);
            self.ids.insert(number(&household.hid));
            self.whole.insert(position as u32, household);
            return done;
        }
        let mut household = self.read(position);
        f(&mut household)?;
        if self.fits_rows(position, &household) {
            self.write(Some(position), &household);
        } else {
            self.ids.insert(number(&household.hid));
            self.whole.insert(position as u32, Box::new(household));
        }
        Ok(())
    }
    fn each_mut(&mut self, f: &mut dyn FnMut(usize, &mut Household) -> Result<()>) -> Result<()> {
        for position in 0..self.count() {
            self.change(position, &mut |household: &mut Household| -> Result<()> { f(position, household) })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operations::cropping::{link_households, link_population};
    use crate::read::{DiaryOptions, ReadMatsimOptions, load_travel_diary_from_paths, read_matsim};
    use crate::vehicles::Vehicle;

    /// Three populations: plans with points, plans with routes and vehicles, and a travel diary.
    fn populations() -> Vec<Population> {
        let root = env!("CARGO_MANIFEST_DIR");
        let data = |name: &str| format!("{root}/tests/data/{name}");
        vec![
            read_matsim(&format!("{root}/tests/reference/located_plans.xml"), &ReadMatsimOptions::default()).unwrap(),
            read_matsim(&data("plans_full.xml"), &ReadMatsimOptions::default()).unwrap(),
            load_travel_diary_from_paths(
                &data("trips.csv"),
                Some(&data("persons.csv")),
                Some(&data("hhs.csv")),
                &DiaryOptions::default(),
            )
            .unwrap(),
        ]
    }

    /// Everything a population holds, as text: equal texts are equal populations.
    fn all_of(population: &Population) -> String {
        format!("{:?}", population.households)
    }

    /// A population read back from columns is the one given, in everything it holds.
    #[test]
    fn households_come_back_as_they_went_in() {
        for population in populations() {
            let columns = Columns::from_population(population.clone()).unwrap();
            assert_eq!(columns.count(), population.households.len());
            assert_eq!(all_of(&columns.to_population()), all_of(&population));
            let stats = population.stats();
            assert_eq!(columns.sizes(), (stats.num_people, stats.num_activities, stats.num_legs));
            for (position, household) in population.households.values().enumerate() {
                assert_eq!(columns.id(position), Some(household.hid.as_str()));
                assert_eq!(columns.shape(position), Some(shape_of(household)));
                assert_eq!(columns.find(&household.hid), Some(position));
            }
            assert_eq!(columns.find("no such household"), None);
        }
    }

    /// The travel diary is held in columns alone, and in far fewer bytes than as objects.
    #[test]
    fn a_travel_diary_is_held_in_columns() {
        let diary = populations().pop().unwrap();
        let columns = Columns::from_population(diary.clone()).unwrap();
        assert_eq!(columns.kept_as_objects(), 0);
        assert!(columns.held().total() < diary.held().total(), "{:?} {:?}", columns.held(), diary.held());
    }

    /// What the columns have no place for is kept, as the object it is.
    #[test]
    fn a_household_the_columns_have_no_place_for_is_kept_whole() {
        let mut diary = populations().pop().unwrap();
        let hids: Vec<String> = diary.households.keys().cloned().collect();
        {
            let person = diary.households[0].people.values_mut().next().unwrap();
            person.vehicles.insert("car".to_string(), Vehicle::new("v1", "small"));
        }
        {
            let person = diary.households[1].people.values_mut().next().unwrap();
            person.plans_non_selected.push(Plan::new());
        }
        let columns = Columns::from_population(diary.clone()).unwrap();
        assert_eq!(columns.kept_as_objects(), 2);
        assert_eq!(all_of(&columns.to_population()), all_of(&diary));
        assert_eq!(columns.find(&hids[1]), Some(1));
    }

    /// A change made a household at a time is the change made to the objects.
    #[test]
    fn households_are_changed_in_their_columns() {
        for mut population in populations() {
            let mut columns = Columns::from_population(population.clone()).unwrap();
            let kept = columns.kept_as_objects();
            let mut change = |position: usize, household: &mut Household| -> Result<()> {
                household.attributes.insert("position", Value::Int(position as i64));
                household.set_freq(2.5);
                for person in household.people.values_mut() {
                    person.attributes.insert("seen", Value::Bool(true));
                    person.attributes.shift_remove("age");
                    person.home_location.area = Some(Sym::new("elsewhere"));
                    for activity in person.activities_mut() {
                        activity.location.area = Some(Sym::new("moved"));
                        activity.location.loc = Some(Point::new(position as f64, 0.5));
                        activity.start_time = Time(activity.start_time.0 + 1);
                    }
                    for leg in person.legs_mut() {
                        leg.mode = Some(Sym::new("hovercraft"));
                        leg.recorded_distance = Some(1.5);
                        // an end of its own, which is not where the activity after it is
                        leg.end_location.loc = Some(Point::new(0.25, position as f64));
                    }
                }
                Ok(())
            };
            columns.each_mut(&mut change).unwrap();
            population.each_mut(&mut change).unwrap();
            assert_eq!(all_of(&columns.to_population()), all_of(&population));
            // the same people, activities and legs: nothing more is kept as an object
            assert_eq!(columns.kept_as_objects(), kept);
            link_households(&mut columns).unwrap();
            link_population(&mut population);
            assert_eq!(all_of(&columns.to_population()), all_of(&population));
        }
    }

    /// A household that no longer fits its rows is kept as an object, and nothing is lost.
    #[test]
    fn a_household_that_outgrows_its_rows_is_kept_whole() {
        let mut diary = populations().pop().unwrap();
        let mut columns = Columns::from_population(diary.clone()).unwrap();
        let mut change = |household: &mut Household| -> Result<()> {
            let person = household.people.values_mut().next().unwrap();
            person.plan.day.truncate(1);
            Ok(())
        };
        columns.change(0, &mut change).unwrap();
        diary.change(0, &mut change).unwrap();
        assert_eq!(columns.kept_as_objects(), 1);
        assert_eq!(all_of(&columns.to_population()), all_of(&diary));
        let stats = diary.stats();
        assert_eq!(columns.sizes(), (stats.num_people, stats.num_activities, stats.num_legs));
        assert!(columns.change(columns.count(), &mut change).is_err());
    }

    /// Households come in parts, and one that is already here is refused.
    #[test]
    fn households_are_added_in_parts() {
        let diary = populations().pop().unwrap();
        let mut columns = Columns::new();
        let (mut first, mut second) = (Population::new(), Population::new());
        for (i, household) in diary.households.values().enumerate() {
            if i % 2 == 0 {
                first.add(household.clone());
            } else {
                second.add(household.clone());
            }
        }
        let mut both = first.clone();
        both.append(second.clone()).unwrap();
        assert_eq!(columns.append(first.clone()).unwrap(), first.households.len());
        assert_eq!(columns.append(second).unwrap(), both.households.len() - first.households.len());
        assert_eq!(all_of(&columns.to_population()), all_of(&both));
        assert!(columns.append(first).is_err());
        assert_eq!(columns.count(), both.households.len());
    }
}
