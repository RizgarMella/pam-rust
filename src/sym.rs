//! Compact string storage.
//!
//! Populations repeat a small vocabulary of strings a very large number of
//! times: activity types, modes, zones, link ids, attribute names. Holding
//! each occurrence as its own `String` dominated the memory footprint, so:
//!
//! * [`Sym`] is an interned string: one pointer, compared by identity.
//! * [`StrMap`] is a small ordered string map held in a single allocation.
//! * Network route link sequences are held as 4 byte link numbers.
//!
//! Interned strings live for the life of the process. Only vocabulary-like
//! values are interned; person ids and free text attribute values are not.
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

/// An interned string. Cheap to copy and compare.
///
/// Holds a pointer to a boxed string rather than the string slice itself, so
/// a `Sym` is one machine word (8 bytes) instead of two.
#[derive(Clone, Copy)]
#[allow(clippy::borrowed_box)]
pub struct Sym(&'static Box<str>);

fn table() -> &'static RwLock<HashMap<&'static str, Sym>> {
    static TABLE: OnceLock<RwLock<HashMap<&'static str, Sym>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

impl Sym {
    /// The interned form of a string. The same text always gives the same `Sym`.
    pub fn new(s: &str) -> Sym {
        // nearly every call finds the string already there, so readers share the table
        if let Some(sym) = table().read().unwrap_or_else(|e| e.into_inner()).get(s) {
            return *sym;
        }
        let mut t = table().write().unwrap_or_else(|e| e.into_inner());
        if let Some(sym) = t.get(s) {
            return *sym;
        }
        #[allow(clippy::borrowed_box)]
        let leaked: &'static Box<str> = Box::leak(Box::new(s.to_string().into_boxed_str()));
        let sym = Sym(leaked);
        t.insert(&**leaked, sym);
        sym
    }
    /// The text.
    pub fn as_str(&self) -> &'static str {
        self.0
    }
}

impl std::ops::Deref for Sym {
    type Target = str;
    fn deref(&self) -> &str {
        self.0
    }
}
impl PartialEq for Sym {
    fn eq(&self, other: &Sym) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}
impl Eq for Sym {}
impl std::hash::Hash for Sym {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (self.0 as *const Box<str> as usize).hash(state)
    }
}
impl PartialEq<str> for Sym {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}
impl PartialEq<&str> for Sym {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}
impl PartialEq<String> for Sym {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}
impl PartialOrd for Sym {
    fn partial_cmp(&self, other: &Sym) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Sym {
    fn cmp(&self, other: &Sym) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}
impl std::fmt::Debug for Sym {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}
impl std::fmt::Display for Sym {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
impl From<&str> for Sym {
    fn from(s: &str) -> Sym {
        Sym::new(s)
    }
}
impl From<String> for Sym {
    fn from(s: String) -> Sym {
        Sym::new(&s)
    }
}
impl From<&String> for Sym {
    fn from(s: &String) -> Sym {
        Sym::new(s)
    }
}
impl AsRef<str> for Sym {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// A small insertion-ordered map of strings in a single allocation.
/// Lookups are linear; intended for a handful of entries.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct StrMap {
    // repeated: key length (u32 LE), key bytes, value length (u32 LE), value bytes
    data: Option<Box<[u8]>>,
}

/// Iterator over the entries of a [`StrMap`].
pub struct StrMapIter<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for StrMapIter<'a> {
    type Item = (&'a str, &'a str);
    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let mut take = || {
            let n = u32::from_le_bytes([self.rest[0], self.rest[1], self.rest[2], self.rest[3]]) as usize;
            let s = std::str::from_utf8(&self.rest[4..4 + n]).expect("StrMap holds valid utf-8");
            self.rest = &self.rest[4 + n..];
            s
        };
        let k = take();
        let v = take();
        Some((k, v))
    }
}

impl StrMap {
    /// The bytes the map holds outside itself.
    pub fn stored_bytes(&self) -> usize {
        self.data.as_ref().map_or(0, |data| data.len())
    }
    /// An empty map.
    pub fn new() -> StrMap {
        StrMap::default()
    }
    /// True if the map has no entries.
    pub fn is_empty(&self) -> bool {
        self.data.is_none()
    }
    /// The number of entries.
    pub fn len(&self) -> usize {
        self.iter().count()
    }
    /// The entries, in the order they were added.
    pub fn iter(&self) -> StrMapIter<'_> {
        StrMapIter { rest: self.data.as_deref().unwrap_or(&[]) }
    }
    /// The value for a key.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }
    /// Whether the key is present.
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    /// Insert or replace (keeping the position of an existing key).
    pub fn insert(&mut self, key: &str, value: &str) {
        let mut items: Vec<(String, String)> = self.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        match items.iter_mut().find(|(k, _)| k == key) {
            Some(e) => e.1 = value.to_string(),
            None => items.push((key.to_string(), value.to_string())),
        }
        *self = items.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    }
    /// Approximate heap bytes used.
    pub fn heap_size(&self) -> usize {
        self.data.as_ref().map(|d| d.len()).unwrap_or(0)
    }
}

impl<'a> FromIterator<(&'a str, &'a str)> for StrMap {
    fn from_iter<I: IntoIterator<Item = (&'a str, &'a str)>>(iter: I) -> StrMap {
        let mut data: Vec<u8> = Vec::new();
        for (k, v) in iter {
            for s in [k, v] {
                data.extend_from_slice(&(s.len() as u32).to_le_bytes());
                data.extend_from_slice(s.as_bytes());
            }
        }
        StrMap { data: if data.is_empty() { None } else { Some(data.into_boxed_slice()) } }
    }
}

impl std::fmt::Debug for StrMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<'a> IntoIterator for &'a StrMap {
    type Item = (&'a str, &'a str);
    type IntoIter = StrMapIter<'a>;
    fn into_iter(self) -> StrMapIter<'a> {
        self.iter()
    }
}

struct Links {
    ids: RwLock<HashMap<&'static str, u32>>,
    names: RwLock<Vec<&'static str>>,
}

fn links() -> &'static Links {
    static LINKS: OnceLock<Links> = OnceLock::new();
    LINKS.get_or_init(|| Links { ids: RwLock::new(HashMap::new()), names: RwLock::new(Vec::new()) })
}

/// Number for a network link id (assigned on first sight).
pub fn link_number(name: &str) -> u32 {
    let l = links();
    if let Some(i) = l.ids.read().unwrap_or_else(|e| e.into_inner()).get(name) {
        return *i;
    }
    let mut ids = l.ids.write().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = ids.get(name) {
        return *i;
    }
    let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
    let mut names = l.names.write().unwrap_or_else(|e| e.into_inner());
    let i = names.len() as u32;
    names.push(leaked);
    ids.insert(leaked, i);
    i
}

/// Link id for a link number.
pub fn link_name(number: u32) -> &'static str {
    links().names.read().unwrap_or_else(|e| e.into_inner())[number as usize]
}

/// Link ids for many link numbers (one lock).
pub fn link_names(numbers: &[u32]) -> Vec<&'static str> {
    let names = links().names.read().unwrap_or_else(|e| e.into_inner());
    numbers.iter().map(|n| names[*n as usize]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interning_and_maps() {
        let (a, b) = (Sym::new("work"), Sym::from("work".to_string()));
        assert!(a == b && a == "work" && &*a == "work");
        assert_eq!(std::mem::size_of::<Option<Sym>>(), 8);
        let mut m: StrMap = [("type", "links"), ("distance", "10.5")].into_iter().collect();
        assert_eq!(m.get("distance"), Some("10.5"));
        m.insert("type", "generic");
        m.insert("é", "");
        assert_eq!(m.iter().collect::<Vec<_>>(), vec![("type", "generic"), ("distance", "10.5"), ("é", "")]);
        assert!(StrMap::new().is_empty() && StrMap::new().get("x").is_none());
        let n = link_number("1-2");
        assert_eq!(link_number("1-2"), n);
        assert_eq!(link_name(n), "1-2");
    }
}
