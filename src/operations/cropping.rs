//! Methods for cropping plans outside core areas.
use crate::activity::{Activity, Leg, Plan, PlanComponent};
use crate::core::{Household, Households, Population};
use crate::error::Result;
use crate::location::{Location, Point};
use crate::variables::{END_OF_DAY, START_OF_DAY};
use geo::{Contains, Intersects, MultiPolygon};

fn segment(a: Point, b: Point) -> geo::Line<f64> {
    geo::Line::new(geo::coord! {x: a.x, y: a.y}, geo::coord! {x: b.x, y: b.y})
}

/// Simplify external plans across a population, then remove persons left
/// with only an "external" activity and households left empty.
pub fn simplify_population(
    population: &mut Population,
    boundary: &MultiPolygon<f64>,
    snap_to_boundary: bool,
    rename_external_activities: bool,
) {
    for person in population.people_mut() {
        simplify_external_plans(&mut person.plan, boundary, snap_to_boundary, rename_external_activities);
    }
    for hh in population.households.values_mut() {
        hh.people.retain(|_, p| !(p.plan.len() == 1 && p.plan.day[0].act() == "external"));
    }
    population.households.retain(|_, hh| !hh.people.is_empty());
}

/// Simplify any activities happening outside the boundary area.
///
/// 1. Identify which legs touch the boundary area.
/// 2. Keep the relevant legs/activities and drop the remaining components.
/// 3. Infill: create new legs between external activities as necessary.
/// 4. Ensure plan consistency: start/end times.
/// 5. Optionally rename activities outside the boundary to "external".
/// 6. Optionally crop leg geometries to start/stop at the boundary.
pub fn simplify_external_plans(
    plan: &mut Plan,
    boundary: &MultiPolygon<f64>,
    snap_to_boundary: bool,
    rename_external_activities: bool,
) {
    link_plan(plan);
    let kept = get_kept_activities(plan, boundary);
    crop_plan(plan, &kept);
    infill_legs(plan);
    stretch_times(plan);
    link_plan(plan);
    if rename_external_activities {
        rename_external(plan, boundary);
    }
    if snap_to_boundary {
        for i in 0..plan.len() {
            if plan.day[i].is_leg() {
                crop_leg(plan, i, boundary);
            }
        }
        link_plan(plan);
    }
}

fn leg_points(leg: &Leg) -> Option<(Point, Point)> {
    match (leg.start_location.loc, leg.end_location.loc) {
        (Some(a), Some(b)) => Some((a, b)),
        _ => None,
    }
}

/// Check whether a leg's straight line path touches the boundary.
pub fn leg_intersects(leg: &Leg, boundary: &MultiPolygon<f64>) -> bool {
    match leg_points(leg) {
        Some((a, b)) => segment(a, b).intersects(boundary),
        None => false,
    }
}

/// Portion of the segment a→b inside the boundary (its first inside stretch).
fn clip_segment(a: Point, b: Point, boundary: &MultiPolygon<f64>) -> Option<(Point, Point)> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let mut ts = vec![0.0, 1.0];
    for poly in boundary {
        for ring in std::iter::once(poly.exterior()).chain(poly.interiors().iter()) {
            for edge in ring.lines() {
                let (ex, ey) = (edge.end.x - edge.start.x, edge.end.y - edge.start.y);
                let denom = dx * ey - dy * ex;
                if denom == 0.0 {
                    continue;
                }
                let t = ((edge.start.x - a.x) * ey - (edge.start.y - a.y) * ex) / denom;
                let u = ((edge.start.x - a.x) * dy - (edge.start.y - a.y) * dx) / denom;
                if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                    ts.push(t);
                }
            }
        }
    }
    ts.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    ts.dedup();
    let at = |t: f64| Point::new(a.x + dx * t, a.y + dy * t);
    let inside = |t0: f64, t1: f64| {
        let m = at((t0 + t1) / 2.0);
        boundary.contains(&m.to_geo()) || boundary.intersects(&m.to_geo())
    };
    let mut start: Option<f64> = None;
    let mut end = 0.0;
    for w in ts.windows(2) {
        if inside(w[0], w[1]) {
            if start.is_none() {
                start = Some(w[0]);
            }
            end = w[1];
        } else if start.is_some() {
            break;
        }
    }
    start.map(|s| (at(s), at(end)))
}

/// Crop the leg at index `idx` to the boundary, moving the adjacent activities.
pub fn crop_leg(plan: &mut Plan, idx: usize, boundary: &MultiPolygon<f64>) {
    if idx == 0 || idx + 1 >= plan.len() {
        return;
    }
    let (Some(a), Some(b)) = (
        plan.day[idx - 1].as_activity().and_then(|x| x.location.loc),
        plan.day[idx + 1].as_activity().and_then(|x| x.location.loc),
    ) else {
        return;
    };
    if let Some((start, end)) = clip_segment(a, b, boundary) {
        if let Some(act) = plan.day[idx - 1].as_activity_mut() {
            act.location.loc = Some(start);
        }
        if let Some(act) = plan.day[idx + 1].as_activity_mut() {
            act.location.loc = Some(end);
        }
        if let Some(leg) = plan.day[idx].as_leg_mut() {
            leg.start_location.loc = Some(start);
            leg.end_location.loc = Some(end);
        }
    }
}

/// Activities to keep after cropping external-external movements.
pub fn get_kept_activities(plan: &Plan, boundary: &MultiPolygon<f64>) -> Vec<Activity> {
    let mut kept: Vec<Activity> = Vec::new();
    for (i, c) in plan.day.iter().enumerate() {
        if let PlanComponent::Leg(leg) = c
            && leg_intersects(leg, boundary)
        {
            for j in [i.wrapping_sub(1), i + 1] {
                if let Some(act) = plan.day.get(j).and_then(|c| c.as_activity())
                    && !kept.contains(act)
                {
                    kept.push(act.clone());
                }
            }
        }
    }
    kept
}

/// Crop a plan to exclude any external-external movement. If nothing is left
/// in scope the plan becomes a single "external" activity.
pub fn crop_plan(plan: &mut Plan, kept: &[Activity]) {
    if kept.is_empty() {
        plan.day = empty_day();
        return;
    }
    let keep: Vec<bool> = (0..plan.len())
        .map(|i| match &plan.day[i] {
            PlanComponent::Activity(a) => kept.contains(a),
            PlanComponent::Leg(_) => {
                let prev = i.checked_sub(1).and_then(|j| plan.day[j].as_activity());
                let next = plan.day.get(i + 1).and_then(|c| c.as_activity());
                prev.is_some_and(|a| kept.contains(a)) && next.is_some_and(|a| kept.contains(a))
            }
        })
        .collect();
    let mut it = keep.into_iter();
    plan.day.retain(|_| it.next().unwrap());
}

/// The plan of someone who never enters the core area: a single "external" activity lasting all
/// day.
pub fn empty_day() -> Vec<PlanComponent> {
    vec![PlanComponent::Activity(Activity::new(1, "external", "external", START_OF_DAY, END_OF_DAY))]
}

/// Create a leg between two activities.
pub fn create_leg(previous_act: &Activity, next_act: &Activity, travel_mode: &str) -> Leg {
    Leg {
        start_time: previous_act.end_time,
        end_time: next_act.start_time,
        mode: Some(travel_mode.into()),
        purp: next_act.act,
        start_location: previous_act.location.clone(),
        end_location: next_act.location.clone(),
        ..Default::default()
    }
}

/// Create a leg wherever two activities are adjacent.
pub fn infill_legs(plan: &mut Plan) {
    let mut i = 0;
    while i + 1 < plan.day.len() {
        if let (PlanComponent::Activity(a), PlanComponent::Activity(b)) = (&plan.day[i], &plan.day[i + 1]) {
            let leg = create_leg(a, b, "car");
            plan.day.insert(i + 1, PlanComponent::Leg(leg));
            i += 1;
        }
        i += 1;
    }
}

/// Extend start/end activity times to the start/end of day.
pub fn stretch_times(plan: &mut Plan) {
    if let Some(first) = plan.day.first_mut() {
        first.set_start_time(START_OF_DAY);
    }
    if let Some(last) = plan.day.last_mut() {
        last.set_end_time(END_OF_DAY);
    }
}

/// Rename all activities outside the boundary as "external".
pub fn rename_external(plan: &mut Plan, boundary: &MultiPolygon<f64>) {
    for act in plan.activities_mut() {
        let inside = act.location.loc.is_some_and(|p| boundary.contains(&p.to_geo()));
        if !inside {
            act.act = Some("external".into());
        }
    }
}

/// Link a plan: legs take the locations of their adjacent activities.
pub fn link_plan(plan: &mut Plan) {
    for i in 0..plan.len() {
        if !plan.day[i].is_leg() {
            continue;
        }
        let prev: Option<Location> =
            i.checked_sub(1).and_then(|j| plan.day[j].as_activity()).map(|a| a.location.clone());
        let next: Option<Location> = plan.day.get(i + 1).and_then(|c| c.as_activity()).map(|a| a.location.clone());
        if let PlanComponent::Leg(leg) = &mut plan.day[i] {
            if let Some(p) = prev {
                leg.start_location = p;
            }
            if let Some(n) = next {
                leg.end_location = n;
            }
        }
    }
}

/// Link the plan components of every agent, however the households are held.
pub fn link_households<P: Households + ?Sized>(population: &mut P) -> Result<()> {
    population.each_mut(&mut |_: usize, household: &mut Household| -> Result<()> {
        for person in household.people.values_mut() {
            link_plan(&mut person.plan);
        }
        Ok(())
    })
}

/// Link the plan components of every agent in the population.
pub fn link_population(population: &mut Population) {
    for person in population.people_mut() {
        link_plan(&mut person.plan);
    }
}
