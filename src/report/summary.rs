//! Text summaries of populations.
use crate::core::{Household, Population};
use crate::error::{PamError, Result};
use crate::text::float_str;
use crate::value::{Num, Value};
use indexmap::IndexMap;

const HEADER: &str = "\x1b[95m";
const OKBLUE: &str = "\x1b[94m";
const END: &str = "\x1b[0m";

/// A minimal text table with boxed, centred cells.
#[derive(Debug, Clone, Default)]
pub struct PrettyTable {
    /// The column headings.
    pub field_names: Vec<String>,
    /// The rows, as text.
    pub rows: Vec<Vec<String>>,
    /// Right aligned columns (others are centred).
    pub right_aligned: Vec<String>,
}

impl PrettyTable {
    fn justify(text: &str, width: usize, right: bool) -> String {
        let len = text.chars().count();
        let excess = width.saturating_sub(len);
        if right {
            return format!("{}{text}", " ".repeat(excess));
        }
        if excess % 2 == 1 {
            // uneven padding: more space on the right for odd length text
            if len % 2 == 1 {
                format!("{}{text}{}", " ".repeat(excess / 2), " ".repeat(excess / 2 + 1))
            } else {
                format!("{}{text}{}", " ".repeat(excess / 2 + 1), " ".repeat(excess / 2))
            }
        } else {
            format!("{}{text}{}", " ".repeat(excess / 2), " ".repeat(excess / 2))
        }
    }
}

impl std::fmt::Display for PrettyTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let widths: Vec<usize> = (0..self.field_names.len())
            .map(|c| {
                self.rows
                    .iter()
                    .map(|r| r[c].chars().count())
                    .chain(std::iter::once(self.field_names[c].chars().count()))
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let rule: String = format!("+{}+", widths.iter().map(|w| "-".repeat(w + 2)).collect::<Vec<_>>().join("+"));
        let line = |cells: &[String]| -> String {
            let parts: Vec<String> = cells
                .iter()
                .enumerate()
                .map(|(c, t)| {
                    format!(" {} ", Self::justify(t, widths[c], self.right_aligned.contains(&self.field_names[c])))
                })
                .collect();
            format!("|{}|", parts.join("|"))
        };
        let mut lines = vec![rule.clone(), line(&self.field_names), rule.clone()];
        for r in &self.rows {
            lines.push(line(r));
        }
        lines.push(rule);
        write!(f, "{}", lines.join("\n"))
    }
}

/// A string in quotes, with any quotes inside it escaped.
fn py_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Attribute values formatted as a set (`{'a', 'b'}`), or `---` if too many.
fn set_repr(values: &Option<Vec<String>>) -> String {
    match values {
        None => "---".to_string(),
        Some(v) => format!("{{{}}}", v.iter().map(|s| py_repr(s)).collect::<Vec<_>>().join(", ")),
    }
}

fn fmt_num(n: Option<&Num>) -> String {
    match n {
        None => "None".into(),
        Some(Num::Int(i)) => i.to_string(),
        Some(Num::Float(f)) => float_str(*f),
    }
}

fn build_table(
    name: &str,
    total: &IndexMap<String, Num>,
    by_slice: &IndexMap<String, IndexMap<String, Num>>,
) -> PrettyTable {
    let mut table = PrettyTable { field_names: vec![name.to_string(), "total".to_string()], ..Default::default() };
    table.field_names.extend(by_slice.keys().cloned());
    for (stat, total_value) in total {
        let mut row = vec![stat.clone(), fmt_num(Some(total_value))];
        for s in by_slice.values() {
            row.push(fmt_num(s.get(stat)));
        }
        table.rows.push(row);
    }
    table.right_aligned = vec![name.to_string()];
    table
}

fn matches(attr: Option<&Value>, value: &str) -> bool {
    matches!(attr, Some(Value::Str(s)) if s == value)
}

/// Observed values of each person attribute (`None` where there are more
/// than `show`), optionally for persons with attribute `key` equal to `value`.
pub fn get_attributes(
    population: &Population,
    show: usize,
    key: Option<&str>,
    value: Option<&str>,
) -> IndexMap<String, Option<Vec<String>>> {
    let mut attributes: IndexMap<String, Vec<String>> = IndexMap::new();
    for (_, _, person) in population.people() {
        if let (Some(k), Some(v)) = (key, value)
            && !matches(person.attributes.get(k), v)
        {
            continue;
        }
        for (k, v) in &person.attributes {
            if Some(k) == key {
                continue;
            }
            let e = attributes.entry(k.to_string()).or_default();
            let s = v.to_text();
            if !e.contains(&s) {
                e.push(s);
            }
        }
    }
    attributes
        .into_iter()
        .map(|(k, mut v)| {
            if v.len() > show {
                (k, None)
            } else {
                v.sort();
                (k, Some(v))
            }
        })
        .collect()
}

#[derive(Default)]
struct Group {
    hhs: Option<Num>,
    persons: Option<Num>,
    occupants: Vec<usize>,
    /// attribute → observed values (tracked up to one beyond the display limit)
    attributes: IndexMap<String, Vec<String>>,
    activities: IndexMap<String, Num>,
    modes: IndexMap<String, Num>,
}

const SHOW: usize = 10;

impl Group {
    fn add_person_details(&mut self, person: &crate::core::Person, skip_key: Option<&str>) -> Result<()> {
        for (k, v) in &person.attributes {
            if Some(k) == skip_key {
                continue;
            }
            let e = self.attributes.entry(k.to_string()).or_default();
            if e.len() <= SHOW {
                let s = v.to_text();
                if !e.contains(&s) {
                    e.push(s);
                }
            }
        }
        if person.plan.is_empty() {
            return Ok(());
        }
        let unknown = || PamError::WrongKind("Cannot summarise a population with unknown (None) frequencies.".into());
        let freq = person.freq();
        for a in person.activities() {
            let e = self.activities.entry(a.act_str().to_string()).or_insert(Num::Int(0));
            *e = *e + freq.ok_or_else(unknown)?;
        }
        for l in person.legs() {
            let e = self.modes.entry(l.mode_str().to_string()).or_insert(Num::Int(0));
            *e = *e + freq.ok_or_else(unknown)?;
        }
        Ok(())
    }
    fn stats(&self) -> IndexMap<String, Num> {
        let mut summary = IndexMap::new();
        summary.insert("hhs".to_string(), self.hhs.unwrap_or(Num::Int(0)));
        summary.insert("persons".to_string(), self.persons.unwrap_or(Num::Int(0)));
        if !self.occupants.is_empty() {
            summary.insert(
                "av_occupancy".to_string(),
                Num::Float(self.occupants.iter().sum::<usize>() as f64 / self.occupants.len() as f64),
            );
        }
        summary
    }
    fn attribute_sets(&self) -> IndexMap<String, Option<Vec<String>>> {
        self.attributes
            .iter()
            .map(|(k, v)| {
                if v.len() > SHOW {
                    (k.clone(), None)
                } else {
                    let mut v = v.clone();
                    v.sort();
                    (k.clone(), Some(v))
                }
            })
            .collect()
    }
}

/// Builds a population summary one household at a time, so that very large
/// populations can be summarised without being held in memory.
pub struct SummaryBuilder {
    key: Option<String>,
    total: Group,
    /// values of the key attribute (first seen order, up to the display limit)
    slices: IndexMap<String, Group>,
    occupancy_sum: usize,
    occupancy_n: usize,
}

impl SummaryBuilder {
    /// An empty summary, optionally split by the person attribute `key`.
    pub fn new(key: Option<&str>) -> Self {
        SummaryBuilder {
            key: key.map(|s| s.to_string()),
            total: Group::default(),
            slices: IndexMap::new(),
            occupancy_sum: 0,
            occupancy_n: 0,
        }
    }

    fn note_slice(&mut self, value: &Value) {
        if self.slices.len() < SHOW {
            let s = value.to_text();
            if !self.slices.contains_key(&s) {
                self.slices.insert(s, Group::default());
            }
        }
    }

    /// Count one household and its people.
    pub fn add_household(&mut self, hh: &Household) -> Result<()> {
        let unknown = || PamError::WrongKind("Cannot summarise a population with unknown (None) frequencies.".into());
        let key = self.key.clone();
        if let Some(k) = key.as_deref() {
            if let Some(v) = hh.attributes.get(k) {
                self.note_slice(v);
            }
            for p in hh.people.values() {
                if let Some(v) = p.attributes.get(k) {
                    self.note_slice(v);
                }
            }
        }
        // totals
        let hh_freq = hh.freq().ok_or_else(unknown)?;
        self.total.hhs = Some(self.total.hhs.unwrap_or(Num::Int(0)) + hh_freq);
        for person in hh.people.values() {
            let f = person.freq().ok_or_else(unknown)?;
            self.total.persons = Some(self.total.persons.unwrap_or(Num::Int(0)) + f);
            self.total.add_person_details(person, None)?;
        }
        self.occupancy_sum += hh.people.len();
        self.occupancy_n += 1;
        // slices
        if let Some(k) = key.as_deref() {
            let hh_values = hh.get_attribute(k);
            for (value, group) in self.slices.iter_mut() {
                if hh_values.iter().any(|a| matches(Some(a), value)) {
                    group.hhs = Some(group.hhs.unwrap_or(Num::Int(0)) + hh_freq);
                    let mut occupants = 0;
                    for person in hh.people.values() {
                        if matches(person.attributes.get(k), value) {
                            occupants += 1;
                            let f = person.freq().ok_or_else(unknown)?;
                            group.persons = Some(group.persons.unwrap_or(Num::Int(0)) + f);
                        }
                    }
                    group.occupants.push(occupants);
                }
                for person in hh.people.values() {
                    if matches(person.attributes.get(k), value) {
                        group.add_person_details(person, Some(k))?;
                    }
                }
            }
        }
        Ok(())
    }

    fn table(&self, name: &str, pick: &dyn Fn(&Group) -> IndexMap<String, Num>, classes: bool) -> PrettyTable {
        let mut total = pick(&self.total);
        if classes {
            total.sort_keys();
        }
        let by_slice: IndexMap<String, IndexMap<String, Num>> = self
            .slices
            .iter()
            .map(|(v, g)| {
                let mut m = pick(g);
                if classes {
                    // every class is listed for every slice
                    for k in total.keys() {
                        m.entry(k.clone()).or_insert(Num::Int(0));
                    }
                }
                (v.clone(), m)
            })
            .collect();
        build_table(name, &total, &by_slice)
    }

    /// A summary of a whole population, optionally split by the person attribute `key`.
    pub fn of(population: &Population, key: Option<&str>) -> Result<Self> {
        let mut builder = SummaryBuilder::new(key);
        population.households.values().try_for_each(|hh| builder.add_household(hh))?;
        Ok(builder)
    }

    /// Weighted numbers of households and people and the average household size, for everyone.
    fn total_stats(&self) -> IndexMap<String, Num> {
        let mut stats = self.total.stats();
        if self.occupancy_n > 0 {
            stats.insert("av_occupancy".to_string(), Num::Float(self.occupancy_sum as f64 / self.occupancy_n as f64));
        }
        stats
    }

    /// One row of counts: for everyone, or for the people whose key attribute has `value`.
    /// Every class seen anywhere is listed, with zero where the group has none.
    fn counts(&self, value: Option<&str>, pick: &dyn Fn(&Group) -> &IndexMap<String, Num>) -> IndexMap<String, Num> {
        let mut classes: Vec<&String> = pick(&self.total).keys().collect();
        classes.sort();
        let empty = Group::default();
        let group = match value {
            Some(v) => self.slices.get(v).unwrap_or(&empty),
            None => &self.total,
        };
        classes.into_iter().map(|c| (c.clone(), pick(group).get(c).copied().unwrap_or(Num::Int(0)))).collect()
    }

    /// The table of household and person numbers.
    pub fn stats_table(&self) -> PrettyTable {
        let by_slice: IndexMap<String, IndexMap<String, Num>> =
            self.slices.iter().map(|(v, g)| (v.clone(), g.stats())).collect();
        build_table("stat", &self.total_stats(), &by_slice)
    }

    /// The table of activities by type.
    pub fn activities_table(&self) -> PrettyTable {
        self.table("activities", &|g| g.activities.clone(), true)
    }

    /// The table of legs by mode.
    pub fn modes_table(&self) -> PrettyTable {
        self.table("modes", &|g| g.modes.clone(), true)
    }

    /// The summary text (with terminal colours if `pretty`).
    pub fn finish(self, pretty: bool) -> String {
        let header = |h: &str| if pretty { format!("{HEADER}{h}{END}") } else { h.to_string() };
        let sub = |h: &str, text: &str| if pretty { format!("{OKBLUE}{h}{END} {text}") } else { format!("{h} {text}") };
        let mut out: Vec<String> = vec![
            header("Population Stats:"),
            self.stats_table().to_string(),
            String::new(),
            header("Population Attributes:"),
        ];
        for (k, vs) in self.total.attribute_sets() {
            out.push(sub(&format!("{k}:"), &set_repr(&vs)));
        }
        out.push(String::new());
        if self.key.is_some() {
            for (v, group) in &self.slices {
                if pretty {
                    out.push(header(&format!("Attribute: \x1b[4m{v}\x1b[0m:")));
                } else {
                    out.push(format!("Attribute: {v}"));
                }
                for (k, vs) in group.attribute_sets() {
                    out.push(sub(&format!("{k}:"), &set_repr(&vs)));
                }
                out.push(String::new());
            }
        }
        out.push(header("Activities:"));
        out.push(self.activities_table().to_string());
        out.push(String::new());
        out.push(header("Modes:"));
        out.push(self.modes_table().to_string());
        out.join("\n")
    }
}

fn summary_text(population: &Population, key: Option<&str>, pretty: bool) -> Result<String> {
    Ok(SummaryBuilder::of(population, key)?.finish(pretty))
}

/// Weighted household and person counts and average household size, optionally
/// for the people with attribute `key` equal to `value`.
pub fn calc_stats(population: &Population, key: Option<&str>, value: Option<&str>) -> Result<IndexMap<String, Num>> {
    let builder = SummaryBuilder::of(population, key)?;
    Ok(match value {
        Some(v) => builder.slices.get(v).map(|g| g.stats()).unwrap_or_else(|| Group::default().stats()),
        None => builder.total_stats(),
    })
}

/// The weighted number of households and people, optionally split by a person attribute.
pub fn stats_summary(population: &Population, key: Option<&str>) -> Result<PrettyTable> {
    Ok(SummaryBuilder::of(population, key)?.stats_table())
}

/// Weighted counts of activities by type, optionally for the people with
/// attribute `key` equal to `value`.
pub fn count_activities(
    population: &Population,
    key: Option<&str>,
    value: Option<&str>,
) -> Result<IndexMap<String, Num>> {
    Ok(SummaryBuilder::of(population, key)?.counts(value, &|g| &g.activities))
}

/// Weighted counts of legs by mode, optionally for the people with attribute
/// `key` equal to `value`.
pub fn count_modes(population: &Population, key: Option<&str>, value: Option<&str>) -> Result<IndexMap<String, Num>> {
    Ok(SummaryBuilder::of(population, key)?.counts(value, &|g| &g.modes))
}

/// The number of activities of each type, optionally split by a person attribute.
pub fn activities_summary(population: &Population, key: Option<&str>) -> Result<PrettyTable> {
    Ok(SummaryBuilder::of(population, key)?.activities_table())
}

/// The number of legs by each mode, optionally split by a person attribute.
pub fn modes_summary(population: &Population, key: Option<&str>) -> Result<PrettyTable> {
    Ok(SummaryBuilder::of(population, key)?.modes_table())
}

/// Summary text with terminal colours.
pub fn pretty_summary(population: &Population, key: Option<&str>) -> Result<String> {
    summary_text(population, key, true)
}

/// Plain summary text.
pub fn plain_summary(population: &Population, key: Option<&str>) -> Result<String> {
    summary_text(population, key, false)
}

/// Print the summary to the terminal with boxed tables.
pub fn pretty_print_summary(population: &Population, key: Option<&str>) -> Result<()> {
    println!("{}", pretty_summary(population, key)?);
    Ok(())
}

/// Print the summary as plain text.
pub fn print_summary(population: &Population, key: Option<&str>) -> Result<()> {
    println!("{}", plain_summary(population, key)?);
    Ok(())
}
