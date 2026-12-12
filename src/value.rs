//! Dynamically typed attribute values and numeric weights.
use crate::sym::Sym;
use crate::text::float_str;
use indexmap::IndexMap;
use std::fmt;

/// An attribute value attached to a person or household.
#[derive(Debug, Clone)]
pub enum Value {
    /// No value.
    Null,
    /// True or false.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// A decimal number. A missing number from a table is `NaN`.
    Float(f64),
    /// Text.
    Str(String),
    /// Mapping of mode to vehicle id (MATSim `PersonVehicles`).
    Map(Box<IndexMap<String, String>>),
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        use Value::*;
        match (self, other) {
            (Null, Null) => true,
            (Bool(a), Bool(b)) => a == b,
            (Int(a), Int(b)) => a == b,
            (Float(a), Float(b)) => a == b,
            (Int(a), Float(b)) | (Float(b), Int(a)) => *a as f64 == *b,
            (Bool(a), Int(b)) | (Int(b), Bool(a)) => (*a as i64) == *b,
            (Str(a), Str(b)) => a == b,
            (Map(a), Map(b)) => a == b,
            _ => false,
        }
    }
}

impl Value {
    /// True for [`Value::Null`].
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
    /// The text, if this is text.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    /// The value as a decimal number, if it is a number or a boolean.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            Value::Bool(b) => Some(*b as i64 as f64),
            Value::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
    /// The value as a whole number, if it is one.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) => Some(*f as i64),
            Value::Bool(b) => Some(*b as i64),
            Value::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
    /// The value as text, as it is written to output files (`True`, `1.0`, `None`).
    pub fn to_text(&self) -> String {
        match self {
            Value::Null => "None".into(),
            Value::Bool(true) => "True".into(),
            Value::Bool(false) => "False".into(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => float_str(*f),
            Value::Str(s) => s.clone(),
            Value::Map(m) => {
                let items: Vec<String> = m.iter().map(|(k, v)| format!("'{k}': '{v}'")).collect();
                format!("{{{}}}", items.join(", "))
            }
        }
    }
    /// True unless the value is missing: no value, not-a-number, or empty text.
    pub fn is_present(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Float(f) => !f.is_nan(),
            Value::Str(s) => !s.is_empty(),
            _ => true,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_text())
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Str(s.to_string())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Str(s)
    }
}
impl From<i64> for Value {
    fn from(i: i64) -> Self {
        Value::Int(i)
    }
}
impl From<f64> for Value {
    fn from(f: f64) -> Self {
        Value::Float(f)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

/// Person and household attributes: a small insertion-ordered map with
/// interned keys, held in one allocation. Lookups are linear.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attributes {
    items: Vec<(Sym, Value)>,
}

impl Value {
    /// The bytes a value holds outside itself: its text, or its mapping.
    pub fn stored_bytes(&self) -> usize {
        match self {
            Value::Str(text) => text.capacity(),
            Value::Map(map) => {
                let texts: usize = map.iter().map(|(key, value)| key.capacity() + value.capacity()).sum();
                std::mem::size_of::<IndexMap<String, String>>() + map.capacity() * 64 + texts
            }
            _ => 0,
        }
    }
}

impl Attributes {
    /// The bytes the attributes hold outside themselves: a name and a value each, and
    /// the text of any value that is text.
    pub fn stored_bytes(&self) -> usize {
        let values: usize = self.items.iter().map(|(_, value)| value.stored_bytes()).sum();
        self.items.capacity() * std::mem::size_of::<(Sym, Value)>() + values
    }
    /// The names and values, in order.
    pub(crate) fn items(&self) -> &[(Sym, Value)] {
        &self.items
    }
    /// Attributes from names and values in order, no name coming twice.
    pub(crate) fn from_items(items: Vec<(Sym, Value)>) -> Attributes {
        Attributes { items }
    }
    /// No attributes.
    pub fn new() -> Attributes {
        Attributes::default()
    }
    /// Number of attributes.
    pub fn len(&self) -> usize {
        self.items.len()
    }
    /// True if there are none.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    /// An attribute by name.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.items.iter().find(|(k, _)| k.as_str() == key).map(|(_, v)| v)
    }
    /// An attribute by name, mutably.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.items.iter_mut().find(|(k, _)| k.as_str() == key).map(|(_, v)| v)
    }
    /// True if the attribute is present.
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    /// Insert or replace (keeping the position of an existing key).
    pub fn insert(&mut self, key: impl AsRef<str>, value: Value) -> Option<Value> {
        let key = key.as_ref();
        if let Some(v) = self.get_mut(key) {
            return Some(std::mem::replace(v, value));
        }
        self.items.push((Sym::new(key), value));
        self.items.shrink_to_fit();
        None
    }
    /// Remove a key, keeping the order of the rest.
    pub fn shift_remove(&mut self, key: &str) -> Option<Value> {
        let i = self.items.iter().position(|(k, _)| k.as_str() == key)?;
        Some(self.items.remove(i).1)
    }
    /// Iterate `(name, value)` in the order the attributes were added.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &Value)> + '_ {
        self.items.iter().map(|(k, v)| (k.as_str(), v))
    }
    /// Attribute names, in order.
    pub fn keys(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.items.iter().map(|(k, _)| k.as_str())
    }
    /// Attribute values, in order.
    pub fn values(&self) -> impl Iterator<Item = &Value> + '_ {
        self.items.iter().map(|(_, v)| v)
    }
}

impl std::ops::Index<&str> for Attributes {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        self.get(key).unwrap_or_else(|| panic!("no attribute '{key}'"))
    }
}

impl<'a> IntoIterator for &'a Attributes {
    type Item = (&'static str, &'a Value);
    type IntoIter = Box<dyn Iterator<Item = (&'static str, &'a Value)> + 'a>;
    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}

/// A number that remembers whether it is whole or decimal. Used for sample
/// weights (`freq`) so that a whole weight is written as `100` and a
/// decimal one as `100.0`, and whole weights add up exactly.
#[derive(Debug, Clone, Copy)]
pub enum Num {
    /// A whole number weight.
    Int(i64),
    /// A decimal weight.
    Float(f64),
}

impl Num {
    /// The weight as a decimal number.
    pub fn as_f64(self) -> f64 {
        match self {
            Num::Int(i) => i as f64,
            Num::Float(f) => f,
        }
    }
    /// True if the weight is zero.
    pub fn is_zero(self) -> bool {
        self.as_f64() == 0.0
    }
    /// The weight as text (`2` or `2.5`).
    pub fn to_text(self) -> String {
        match self {
            Num::Int(i) => i.to_string(),
            Num::Float(f) => float_str(f),
        }
    }
    /// The weight as an attribute value.
    pub fn to_value(self) -> Value {
        match self {
            Num::Int(i) => Value::Int(i),
            Num::Float(f) => Value::Float(f),
        }
    }
    /// A weight from an attribute value, if it is a number.
    pub fn from_value(v: &Value) -> Option<Num> {
        match v {
            Value::Int(i) => Some(Num::Int(*i)),
            Value::Float(f) if f.is_nan() => Some(Num::Float(*f)),
            Value::Float(f) => Some(Num::Float(*f)),
            Value::Bool(b) => Some(Num::Int(*b as i64)),
            _ => None,
        }
    }
    /// The weight each person carries in a sample of the given size: one
    /// over the sample size (10 for a 10% sample, 3.33… for a 30% sample).
    pub fn weight_of_sample(sample_size: f64) -> Num {
        let weight = 1.0 / sample_size;
        // whole weights stay whole so that they are written as whole numbers
        if (weight - weight.round()).abs() < 1e-9 * weight.abs().max(1.0) && weight.abs() < 9e15 {
            Num::Int(weight.round() as i64)
        } else {
            Num::Float(weight)
        }
    }
    /// Sum a list of weights. See [`Sum`].
    pub fn sum<I: IntoIterator<Item = Num>>(it: I) -> Num {
        let mut sum = Sum::default();
        it.into_iter().for_each(|n| sum.add(n));
        sum.total()
    }
}

/// A running total of weights that does not lose accuracy as it grows.
///
/// Whole numbers are added exactly. Decimals are added with a correction
/// for the low-order digits that plain floating point addition drops
/// (Neumaier's method), so the total of a million small weights is as
/// accurate as the total of ten. The total is whole if every weight was.
#[derive(Debug, Clone, Copy, Default)]
pub struct Sum {
    whole: i64,
    float: f64,
    correction: f64,
    any_float: bool,
}

impl Sum {
    /// Add one weight.
    pub fn add(&mut self, n: Num) {
        match n {
            Num::Int(i) => self.whole += i,
            Num::Float(x) => {
                self.any_float = true;
                let t = self.float + x;
                let lost = if self.float.abs() >= x.abs() { (self.float - t) + x } else { (x - t) + self.float };
                if lost.is_finite() {
                    self.correction += lost;
                }
                self.float = t;
            }
        }
    }
    /// True if every weight added so far was a whole number.
    pub fn is_whole(&self) -> bool {
        !self.any_float
    }
    /// The total so far.
    pub fn total(&self) -> Num {
        if self.any_float {
            Num::Float(self.whole as f64 + (self.float + self.correction))
        } else {
            Num::Int(self.whole)
        }
    }
}

/// Add two weights: whole numbers stay whole, anything else is decimal.
impl std::ops::Add for Num {
    type Output = Num;
    fn add(self, o: Num) -> Num {
        match (self, o) {
            (Num::Int(a), Num::Int(b)) => Num::Int(a + b),
            (a, b) => Num::Float(a.as_f64() + b.as_f64()),
        }
    }
}
/// Division always gives a decimal.
impl std::ops::Div<f64> for Num {
    type Output = Num;
    fn div(self, o: f64) -> Num {
        Num::Float(self.as_f64() / o)
    }
}
impl PartialEq for Num {
    fn eq(&self, o: &Num) -> bool {
        self.as_f64() == o.as_f64()
    }
}
impl From<i64> for Num {
    fn from(i: i64) -> Self {
        Num::Int(i)
    }
}
impl From<f64> for Num {
    fn from(f: f64) -> Self {
        Num::Float(f)
    }
}
impl fmt::Display for Num {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_text())
    }
}
