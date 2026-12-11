//! Checking a population before it is used.
//!
//! [`check`] reads a population once, a household at a time, and reports
//! what would break or distort a run: people sharing an id, plans that are
//! not a proper chain of activities and legs, activities with nowhere to
//! be, missing weights. It also notes things that are legitimate but worth
//! knowing: scattered households, plans that do not fill the day, points at
//! (0, 0), the extent of the coordinates, and what activities, modes and
//! attributes are present.
use crate::activity::PlanComponent;
use crate::error::Result;
use crate::pipeline::HouseholdSource;
use crate::stream::{SeenIds, hash_of};
use indexmap::IndexMap;
use std::fmt;

/// Findings by description.
pub type Findings = IndexMap<String, Finding>;
/// Counts by name.
pub type Counts = IndexMap<String, usize>;

/// What [`check`] found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckReport {
    /// Number of households.
    pub households: usize,
    /// Number of people.
    pub people: usize,
    /// Number of activities in selected plans.
    pub activities: usize,
    /// Number of legs in selected plans.
    pub legs: usize,
    /// Things that are wrong, with the number of times each was found and an example.
    pub problems: IndexMap<String, Finding>,
    /// Things that are allowed but worth knowing.
    pub notes: IndexMap<String, Finding>,
    /// The smallest and largest x and y of any activity: `(min x, min y, max x, max y)`.
    pub extent: Option<(f64, f64, f64, f64)>,
    /// Activity types with the number of activities of each.
    pub activity_types: IndexMap<String, usize>,
    /// Modes with the number of legs by each.
    pub modes: IndexMap<String, usize>,
    /// Person attributes with the number of people who have each.
    pub attributes: IndexMap<String, usize>,
}

/// How often something was found, and where first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Finding {
    /// The number of times it was found.
    pub count: usize,
    /// The first person (or household) it was found for.
    pub example: String,
}

impl CheckReport {
    /// True if nothing wrong was found (there may still be notes).
    pub fn is_clean(&self) -> bool {
        self.problems.is_empty()
    }
    fn problem(&mut self, what: &str, example: &str) {
        note(&mut self.problems, what, example);
    }
    fn note(&mut self, what: &str, example: &str) {
        note(&mut self.notes, what, example);
    }
}

fn note(findings: &mut IndexMap<String, Finding>, what: &str, example: &str) {
    let finding = findings.entry(what.to_string()).or_default();
    if finding.count == 0 {
        finding.example = example.to_string();
    }
    finding.count += 1;
}

/// Read every household of `source` and report on the population.
/// Temporary files, if a very large population needs them, go in `scratch`.
pub fn check(source: &mut HouseholdSource, scratch: &std::path::Path) -> Result<CheckReport> {
    let mut report = CheckReport::default();
    if source.regrouped || source.found.as_ref().is_some_and(|f| !f.streamable) {
        report.note("the people of some households are not next to each other in the file (handled, at a cost in time: see `pam regroup`)", "");
    }
    let mut person_ids = SeenIds::new(scratch);
    source.for_each(|household| {
        report.households += 1;
        if household.people.is_empty() {
            report.problem("households with nobody in them", &household.hid);
        }
        if !household.freq().is_some_and(|f| f.as_f64() > 0.0) {
            report.problem("households with no weight, or a weight that is not positive", &household.hid);
        }
        for (pid, person) in &household.people {
            report.people += 1;
            person_ids.push(hash_of(pid))?;
            if !person.freq().is_some_and(|f| f.as_f64() > 0.0) {
                report.problem("people with no weight, or a weight that is not positive", pid);
            }
            for (key, _) in person.attributes.iter() {
                *report.attributes.entry(key.to_string()).or_default() += 1;
            }
            let plan = &person.plan;
            if plan.is_empty() {
                report.problem("people with no plan", pid);
                continue;
            }
            if !plan.valid_sequence() {
                report.problem(
                    "plans that are not activity, leg, activity, ... starting and ending with an activity",
                    pid,
                );
            }
            if !plan.valid_start_of_day_time() {
                report.note("plans that do not start at 00:00:00", pid);
            }
            if !plan.valid_end_of_day_time() {
                report.note("plans that do not end at 24:00:00", pid);
            }
            if !plan.valid_time_sequence() {
                report.problem("plans with a gap or an overlap between one activity or leg and the next", pid);
            }
            for component in &plan.day {
                if component.end_time() < component.start_time() {
                    report.problem("activities or legs that end before they start", pid);
                }
                match component {
                    PlanComponent::Activity(activity) => {
                        report.activities += 1;
                        *report.activity_types.entry(activity.act_str().to_string()).or_default() += 1;
                        if activity.act.is_none() {
                            report.problem("activities with no type", pid);
                        }
                        let place = &activity.location;
                        if place.loc.is_none() && place.link.is_none() && place.area.is_none() {
                            report.problem("activities with no location (no point, link or zone)", pid);
                        }
                        if let Some(point) = place.loc {
                            if point.x == 0.0 && point.y == 0.0 {
                                report.note("activities at the point (0, 0)", pid);
                            }
                            let e = report.extent.get_or_insert((point.x, point.y, point.x, point.y));
                            *e = (e.0.min(point.x), e.1.min(point.y), e.2.max(point.x), e.3.max(point.y));
                        }
                    }
                    PlanComponent::Leg(leg) => {
                        report.legs += 1;
                        *report.modes.entry(leg.mode_str().to_string()).or_default() += 1;
                        if leg.mode.is_none() {
                            report.problem("legs with no mode", pid);
                        }
                    }
                }
            }
        }
        Ok(())
    })?;
    let (distinct, _) = person_ids.finish()?;
    if distinct < report.people {
        let repeats = Finding { count: report.people - distinct, example: String::new() };
        report.problems.insert("people whose id is also used by someone else".to_string(), repeats);
    }
    report.activity_types.sort_by(|_, a, _, b| b.cmp(a));
    report.modes.sort_by(|_, a, _, b| b.cmp(a));
    Ok(report)
}

impl fmt::Display for CheckReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{} households, {} people, {} activities, {} legs",
            self.households, self.people, self.activities, self.legs
        )?;
        let list = |f: &mut fmt::Formatter<'_>, heading: &str, findings: &IndexMap<String, Finding>| -> fmt::Result {
            writeln!(f, "\n{heading}")?;
            for (what, finding) in findings {
                match (finding.count, finding.example.as_str()) {
                    (_, "") if finding.count <= 1 => writeln!(f, "  - {what}")?,
                    (n, "") => writeln!(f, "  - {n}: {what}")?,
                    (n, example) => writeln!(f, "  - {n}: {what} (first: {example})")?,
                }
            }
            Ok(())
        };
        if self.problems.is_empty() {
            writeln!(f, "\nNo problems found.")?;
        } else {
            list(f, "Problems:", &self.problems)?;
        }
        if !self.notes.is_empty() {
            list(f, "Worth knowing:", &self.notes)?;
        }
        if let Some((min_x, min_y, max_x, max_y)) = self.extent {
            writeln!(f, "\nCoordinates run from ({min_x}, {min_y}) to ({max_x}, {max_y}).")?;
        }
        let counts = |f: &mut fmt::Formatter<'_>, heading: &str, counts: &IndexMap<String, usize>| -> fmt::Result {
            if counts.is_empty() {
                return Ok(());
            }
            let shown: Vec<String> = counts.iter().take(20).map(|(k, n)| format!("{k} {n}")).collect();
            let more = if counts.len() > 20 { format!(", and {} more", counts.len() - 20) } else { String::new() };
            writeln!(f, "{heading}: {}{more}", shown.join(", "))
        };
        counts(f, "Activities", &self.activity_types)?;
        counts(f, "Modes", &self.modes)?;
        counts(f, "Attributes (people who have each)", &self.attributes)
    }
}
