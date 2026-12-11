//! Behavioural tests of the core model.
use pam::activity::{MoveTarget, Search};
use pam::variables::{END_OF_DAY, START_OF_DAY};
use pam::vehicles::{EvSpec, Vehicle, VehicleType};
use pam::{Activity, Household, Leg, PamError, Person, Plan, Point, Population, Time};

fn t(h: i64, m: i64) -> Time {
    Time::from_hms(h, m, 0)
}

fn commuter(pid: &str) -> Person {
    let mut p = Person::new(pid).with_freq(10i64).with_attribute("subpopulation", "a").with_home_area("h");
    p.add(Activity::new(1, "home", "h", START_OF_DAY, t(8, 0))).unwrap();
    p.add(Leg::new(1, "car", "h", "w", t(8, 0), t(8, 30)).with_purp("work")).unwrap();
    p.add(Activity::new(2, "work", "w", t(8, 30), t(12, 0))).unwrap();
    p.add(Leg::new(2, "walk", "w", "s", t(12, 0), t(12, 10)).with_purp("shop")).unwrap();
    p.add(Activity::new(3, "shop", "s", t(12, 10), t(13, 0))).unwrap();
    p.add(Leg::new(3, "car", "s", "h", t(13, 0), t(13, 30)).with_purp("home")).unwrap();
    p.add(Activity::new(4, "home", "h", t(13, 30), END_OF_DAY)).unwrap();
    p
}

#[test]
fn plans_enforce_activity_leg_sequence() {
    let mut plan = Plan::new();
    let leg = Leg::new(1, "car", "a", "b", t(8, 0), t(9, 0));
    assert!(matches!(plan.add(leg.clone()), Err(PamError::SequenceValidation(_))));
    plan.add(Activity::new(1, "home", "a", START_OF_DAY, t(8, 0))).unwrap();
    assert!(matches!(
        plan.add(Activity::new(2, "work", "b", t(9, 0), END_OF_DAY)),
        Err(PamError::SequenceValidation(_))
    ));
    plan.add(leg.clone()).unwrap();
    assert!(matches!(plan.add(leg), Err(PamError::SequenceValidation(_))));
    assert!(!plan.valid_sequence());
    plan.add(Activity::new(2, "work", "b", t(9, 0), END_OF_DAY)).unwrap();
    assert!(plan.is_valid());
    assert!(!plan.closed());
}

#[test]
fn valid_plan_properties() {
    let p = commuter("1");
    assert!(p.has_valid_plan());
    assert!(p.closed_plan() && p.home_based());
    assert_eq!(p.num_activities(), 4);
    assert_eq!(p.num_legs(), 3);
    assert_eq!(p.plan.position_of("home", Search::First), Some(0));
    assert_eq!(p.plan.position_of("home", Search::Last), Some(6));
    assert_eq!(p.plan.activity_tours().len(), 1);
    assert_eq!(p.plan.activity_classes().len(), 3);
    assert_eq!(p.plan.get_home_duration().hours(), 18.5);
    assert_eq!(p.plan.get(-1).unwrap().act(), "home");
}

#[test]
fn crop_trims_plans_to_the_day() {
    let mut plan = Plan::new();
    plan.add(Activity::new(1, "home", "a", START_OF_DAY, t(20, 0))).unwrap();
    plan.add(Leg::new(1, "car", "a", "b", t(20, 0), t(23, 0))).unwrap();
    plan.add(Activity::new(2, "work", "b", t(23, 0), t(25, 0))).unwrap();
    plan.add(Leg::new(2, "car", "b", "a", t(25, 0), t(26, 0))).unwrap();
    plan.add(Activity::new(3, "home", "a", t(26, 0), t(30, 0))).unwrap();
    plan.crop();
    assert_eq!(plan.len(), 3);
    assert_eq!(plan.day[2].end_time(), END_OF_DAY);
    assert!(plan.valid_time_sequence());
}

#[test]
fn removing_an_activity_and_filling_the_plan() {
    let mut p = commuter("1");
    // remove "work": the legs either side are joined and the last home expands
    let (prev, next) = p.remove_activity(2).unwrap();
    assert_eq!((prev, next), (Some(0), Some(3)));
    p.fill_plan(prev, next).unwrap();
    let acts: Vec<&str> = p.activities().map(|a| a.act_str()).collect();
    assert_eq!(acts, ["home", "shop", "home"]);
    assert!(p.plan.valid_time_sequence());
    assert_eq!(p.plan.day[0].start_time(), START_OF_DAY);
    assert_eq!(p.plan.day.last().unwrap().end_time(), END_OF_DAY);
    // remove "shop": only home is left, so the plan becomes stay at home
    let (prev, next) = p.remove_activity(2).unwrap();
    p.fill_plan(prev, next).unwrap();
    assert_eq!(p.plan.len(), 1);
    assert_eq!(p.plan.day[0].duration().hours(), 24.0);
}

#[test]
fn moving_an_activity_home_switches_tour_mode() {
    let mut p = commuter("1");
    p.move_activity(2, &MoveTarget::Home, "walk").unwrap();
    assert_eq!(p.plan.day[2].as_activity().unwrap().location.area.as_deref(), Some("h"));
    assert!(p.legs().all(|l| l.mode_str() == "walk"));
}

#[test]
fn frequencies_fall_back_to_members_and_legs() {
    let mut p = Person::new("1");
    p.add(Activity::new(1, "home", "a", START_OF_DAY, t(8, 0))).unwrap();
    let mut leg = Leg::new(1, "car", "a", "b", t(8, 0), t(9, 0));
    leg.freq = Some(4i64.into());
    p.add(leg).unwrap();
    p.add(Activity::new(2, "work", "b", t(9, 0), END_OF_DAY)).unwrap();
    assert_eq!(p.freq().unwrap().to_text(), "4.0");
    let mut hh = Household::new("h");
    hh.add(p);
    hh.add(commuter("2"));
    assert_eq!(hh.freq().unwrap().as_f64(), 7.0);
    let mut pop = Population::new();
    pop.add(hh);
    assert_eq!(pop.size().unwrap().as_f64(), 7.0);
    pop.add(Household::new("empty"));
    assert!(pop.size().is_none());
}

#[test]
fn populations_compare_combine_and_reindex() {
    let mut a = Population::new();
    a.add_person(commuter("1"));
    let mut b = Population::new();
    b.add_person(commuter("2"));
    assert!(a == b, "identifiers are ignored when comparing");
    a.combine(b.clone(), "x_").unwrap();
    assert_eq!(a.len(), 2);
    assert!(a.households.contains_key("x_2"));
    assert!(a.households["x_2"].people.contains_key("x_2"));
    assert!(a.contains_person(&commuter("anyone")));
    let mut c = b.clone();
    c.people_mut().next().unwrap().plan.day[2].as_activity_mut().unwrap().act = Some("leisure".into());
    assert!(a.households["1"] != c.households["2"]);
    assert_eq!(a.stats().num_legs, 6);
}

#[test]
fn vehicles_are_checked_against_types() {
    let mut pop = Population::new();
    pop.add_person(commuter("1"));
    pop.add_person(commuter("2"));
    let car = Vehicle::new("car_1", "small");
    assert!(pop.add_veh("1", "1", "car", car.clone()).is_err(), "unknown type");
    pop.add_veh_type(VehicleType::new("small"));
    pop.add_veh("1", "1", "car", car.clone()).unwrap();
    assert!(pop.add_veh("2", "2", "car", car).is_err(), "duplicate id");
    pop.add_veh("2", "2", "car", Vehicle::electric("car_2", "small", EvSpec::default())).unwrap();
    assert!(pop.has_electric_vehicles());
    pop.rebuild_vehicles_manager().unwrap();
    assert_eq!(pop.vehicles_manager.len(), 2);
    assert_eq!(pop.vehicles_manager.charger_types().len(), 1);
}

#[test]
fn leg_distances() {
    let leg =
        Leg::new(1, "car", "a", "b", t(8, 0), t(9, 0)).with_locs(Point::new(0.0, 0.0), Point::new(3000.0, 4000.0));
    assert_eq!(leg.euclidean_distance(), Some(5.0));
    assert_eq!(leg.distance(), Some(5000.0));
    assert_eq!(Leg::new(1, "car", "a", "b", t(8, 0), t(9, 0)).distance(), None);
}
