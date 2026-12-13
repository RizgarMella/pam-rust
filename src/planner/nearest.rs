//! The nearest place of a kind.
//!
//! Some activities are not chosen among zones but go to the nearest place
//! that will do: the nearest primary school for a child of that age, the
//! nearest hospital, the nearest depot of an operator. [`Places`] holds
//! points, each of a kind, and finds the nearest of a kind to a point.
//! [`assign_nearest`] puts the activities of a population that are in scope
//! at the nearest place, to the person's home, of the kind a formula gives
//! for each.
//!
//! ```text
//! scope: activity.type == "education"
//! kind:  if(person.age < 11, "primary", "secondary")
//! ```
//!
//! Nearest is by straight line, in the units of the points. Where two places
//! are equally near, the one given first is taken, so that the answer does
//! not depend on how the places are indexed.
use crate::core::{Household, Households};
use crate::error::{PamError, Result};
use crate::location::{Location, Point};
use crate::operations::cropping::link_households;
use crate::planner::expr::{Context, Expression, Val};
use indexmap::IndexMap;

/// A place with its position among the places given.
type IndexedPoint = rstar::primitives::GeomWithData<[f64; 2], usize>;

/// Points, each of a kind and optionally in a zone, indexed for finding the
/// nearest of a kind; see the [module](self).
pub struct Places {
    of_kind: IndexMap<String, rstar::RTree<IndexedPoint>>,
    points: Vec<[f64; 2]>,
    zones: Vec<Option<crate::Sym>>,
}

impl Places {
    /// Places from the kind, x and y of each, and the zone each is in if that is known.
    /// A zone given is the zone an activity put there takes.
    pub fn new(kinds: &[String], x: &[f64], y: &[f64], zones: Option<&[String]>) -> Result<Places> {
        let count = kinds.len();
        if x.len() != count || y.len() != count || zones.is_some_and(|z| z.len() != count) {
            return Err(PamError::InvalidValue("Places need a kind, an x and a y for each, and a zone if any".into()));
        }
        if x.iter().chain(y).any(|value| !value.is_finite()) {
            return Err(PamError::InvalidValue("Every place needs a point".into()));
        }
        let mut by_kind: IndexMap<String, Vec<IndexedPoint>> = IndexMap::new();
        for (position, kind) in kinds.iter().enumerate() {
            by_kind.entry(kind.clone()).or_default().push(IndexedPoint::new([x[position], y[position]], position));
        }
        let of_kind = by_kind.into_iter().map(|(kind, points)| (kind, rstar::RTree::bulk_load(points))).collect();
        let points = x.iter().zip(y).map(|(x, y)| [*x, *y]).collect();
        let zones = match zones {
            Some(names) => names.iter().map(|name| Some(crate::Sym::from(name.as_str()))).collect(),
            None => vec![None; count],
        };
        Ok(Places { of_kind, points, zones })
    }
    /// The number of places.
    pub fn len(&self) -> usize {
        self.points.len()
    }
    /// True if there are no places.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
    /// The kinds there are, in the order they were first given.
    pub fn kinds(&self) -> Vec<&str> {
        self.of_kind.keys().map(String::as_str).collect()
    }
    /// The position, among the places given, of the nearest of a kind to a point; `None`
    /// if there is no place of the kind. Of places equally near, the first given.
    pub fn nearest(&self, kind: &str, x: f64, y: f64) -> Option<usize> {
        let mut candidates = self.of_kind.get(kind)?.nearest_neighbor_iter_with_distance_2([x, y]);
        let (first, distance) = candidates.next()?;
        let mut best = first.data;
        for (other, further) in candidates {
            if further > distance {
                break;
            }
            best = best.min(other.data);
        }
        Some(best)
    }
    /// The x and y of the place at a position.
    pub fn point(&self, position: usize) -> Option<[f64; 2]> {
        self.points.get(position).copied()
    }
    /// The zone of the place at a position, if it was given one.
    pub fn zone(&self, position: usize) -> Option<crate::Sym> {
        self.zones.get(position).copied().flatten()
    }
}

/// Put each activity in scope at the nearest place, to the person's home point, of the
/// kind `kind` gives for it, and link the plans (legs take the locations of the
/// activities either side). Returns the number of activities placed.
///
/// `scope` and `kind` are formulas over the household, the person and the activity (see
/// [`formula`](crate::planner::formula)); `kind` gives a text, or a whole number, which is
/// read as its digits. A person in scope with no home point, or a kind there is no place
/// of, is an error that names the person: nobody is left where they were without saying.
pub fn assign_nearest<P: Households + ?Sized>(
    population: &mut P,
    places: &Places,
    scope: &Expression,
    kind: &Expression,
) -> Result<usize> {
    let mut placed = 0;
    population.each_mut(&mut |_: usize, household: &mut Household| -> Result<()> {
        let mut found: Vec<(String, usize, usize)> = Vec::new();
        let hh: &Household = household;
        for (pid, person) in &hh.people {
            for (i, act) in person.activities().enumerate() {
                let ctx = Context {
                    hh: Some(hh),
                    person: Some(person),
                    act: Some(act),
                    od: None,
                    zones: None,
                    mode: None,
                    zone_columns: false,
                    i: Some(i),
                    start: None,
                    previous: None,
                    anchor: None,
                    last_mode: None,
                    stop_number: None,
                };
                if !scope.eval_bool(&ctx)? {
                    continue;
                }
                let wanted = match kind.eval(&ctx)? {
                    Val::Str(text) => text,
                    Val::Num(number) if number.fract() == 0.0 => format!("{number:.0}"),
                    other => {
                        return Err(PamError::WrongKind(format!(
                            "The kind of place for person '{pid}' is {other:?}, which is not a text"
                        )));
                    }
                };
                let Some(home) = person.home().loc else {
                    return Err(PamError::NotFound(format!("Person '{pid}' has no home point to be nearest to")));
                };
                let Some(place) = places.nearest(&wanted, home.x, home.y) else {
                    return Err(PamError::NotFound(format!(
                        "There is no place of kind '{wanted}', for person '{pid}'"
                    )));
                };
                found.push((pid.clone(), i, place));
            }
        }
        for (pid, i, place) in found {
            let [x, y] = places.points[place];
            if let Some(act) = household.people.get_mut(&pid).and_then(|person| person.activities_mut().nth(i)) {
                act.location = Location::new(Some(Point::new(x, y)), None, places.zones[place]);
                placed += 1;
            }
        }
        Ok(())
    })?;
    link_households(population)?;
    Ok(placed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_of_a_kind_and_the_first_given_of_equals() {
        let kinds: Vec<String> = ["school", "school", "clinic", "school", "school"].map(String::from).to_vec();
        let (x, y) = ([0.0, 10.0, 1.0, 10.0, -5.0], [0.0, 0.0, 0.0, 0.0, 0.0]);
        let zones: Vec<String> = ["a", "b", "a", "c", "d"].map(String::from).to_vec();
        let places = Places::new(&kinds, &x, &y, Some(&zones)).unwrap();
        assert_eq!((places.len(), places.kinds()), (5, vec!["school", "clinic"]));
        assert_eq!(places.nearest("school", 1.0, 0.0), Some(0));
        assert_eq!(places.nearest("clinic", 9.0, 0.0), Some(2));
        assert_eq!(places.nearest("school", 9.0, 3.0), Some(1)); // 1 and 3 are at one point: the first given
        assert_eq!(places.nearest("school", 5.0, 0.0), Some(0)); // 0, 1 and 3 are equally near
        assert_eq!(places.nearest("school", -2.5, 0.0), Some(0)); // 0 and 4 are equally near
        assert_eq!(places.nearest("depot", 0.0, 0.0), None);
        assert_eq!(places.point(3), Some([10.0, 0.0]));
        assert_eq!(places.zone(3).map(|zone| zone.to_string()), Some("c".to_string()));
        assert!(Places::new(&kinds, &x[1..], &y, None).is_err());
        assert!(Places::new(&kinds, &[f64::NAN; 5], &y, None).is_err());
        assert!(Places::new(&kinds, &x, &y, None).unwrap().zone(0).is_none());
    }
}
