//! Statistical tests of everything random: do draws have the shares, means
//! and independence they should?
//!
//! Each test uses fixed seeds, so it gives the same answer every run. The
//! tolerances are five standard deviations of what is being measured: wide
//! enough that a correct sampler passes for essentially any seed, tight
//! enough that a biased one (off by a few percent) fails.
use pam::core::{Household, Population};
use pam::random::Random;
use pam::read::{ReadMatsimOptions, read_matsim};
use pam::samplers::basic::freq_sample;
use pam::samplers::population::sample;

/// A population of `n` households of weight `freq`, made by copying the
/// test households under new ids.
fn population(n: usize, freq: f64) -> Population {
    let path = format!("{}/tests/data/plans_full.xml", env!("CARGO_MANIFEST_DIR"));
    let base = read_matsim(&path, &ReadMatsimOptions::default().household_key("hid")).unwrap();
    let models: Vec<&Household> = base.households.values().collect();
    let mut population = Population::new();
    for i in 0..n {
        let mut household = models[i % models.len()].clone();
        household.reindex(&format!("{i}_")).unwrap();
        household.set_freq(freq);
        for person in household.people.values_mut() {
            person.set_freq(freq);
        }
        population.add(household);
    }
    population
}

/// `observed` successes in `n` tries should be within five standard
/// deviations of `n * p`.
fn assert_share(what: &str, observed: usize, n: usize, p: f64) {
    let expected = n as f64 * p;
    let allowed = 5.0 * (n as f64 * p * (1.0 - p)).sqrt().max(1.0);
    assert!(
        (observed as f64 - expected).abs() <= allowed,
        "{what}: {observed} of {n}, expected {expected:.0} give or take {allowed:.0}"
    );
}

#[test]
fn uniform_draws_are_uniform() {
    let mut rng = Random::seeded(11);
    let n = 200_000;
    let draws: Vec<f64> = (0..n).map(|_| rng.unit()).collect();
    assert!(draws.iter().all(|u| (0.0..1.0).contains(u)));
    let mean = draws.iter().sum::<f64>() / n as f64;
    let variance = draws.iter().map(|u| (u - mean).powi(2)).sum::<f64>() / n as f64;
    // a uniform number has mean 1/2 and variance 1/12
    assert!((mean - 0.5).abs() < 5.0 * (1.0 / 12.0 / n as f64).sqrt(), "mean {mean}");
    assert!((variance - 1.0 / 12.0).abs() < 0.002, "variance {variance}");
    // one draw says nothing about the next
    let lagged = draws.windows(2).map(|w| (w[0] - 0.5) * (w[1] - 0.5)).sum::<f64>() / (n - 1) as f64 / variance;
    assert!(lagged.abs() < 5.0 / (n as f64).sqrt(), "correlation between neighbouring draws {lagged}");
    let mut bins = [0usize; 20];
    draws.iter().for_each(|u| bins[(u * 20.0) as usize] += 1);
    for (i, count) in bins.iter().enumerate() {
        assert_share(&format!("draws in twentieth {i}"), *count, n, 0.05);
    }
}

#[test]
fn positions_and_weighted_positions_have_the_right_shares() {
    let mut rng = Random::seeded(12);
    let n = 120_000;
    let mut counts = [0usize; 6];
    (0..n).for_each(|_| counts[rng.index(6)] += 1);
    for (i, count) in counts.iter().enumerate() {
        assert_share(&format!("position {i} of 6"), *count, n, 1.0 / 6.0);
    }
    let weights = [0.5, 0.0, 2.0, 1.5, 6.0];
    let total: f64 = weights.iter().sum();
    let mut counts = [0usize; 5];
    (0..n).for_each(|_| counts[rng.weighted_index(&weights)] += 1);
    for (i, count) in counts.iter().enumerate() {
        assert_share(&format!("weighted position {i}"), *count, n, weights[i] / total);
    }
    assert_eq!(counts[1], 0, "a weight of zero must never be drawn");
}

#[test]
fn shuffling_favours_no_position() {
    let mut rng = Random::seeded(13);
    let n = 60_000;
    // where does the first of five items end up?
    let mut landed = [0usize; 5];
    for _ in 0..n {
        let mut items = [0, 1, 2, 3, 4];
        rng.shuffle(&mut items);
        landed[items.iter().position(|x| *x == 0).unwrap()] += 1;
    }
    for (i, count) in landed.iter().enumerate() {
        assert_share(&format!("item landing at {i}"), *count, n, 0.2);
    }
}

#[test]
fn rounding_a_weight_at_random_keeps_its_average() {
    let mut rng = Random::seeded(14);
    let n = 200_000;
    for (freq, size) in [(2.3, 1.0), (1.0, 0.1), (0.7, 0.5), (10.0, 0.33), (1.0, 2.5)] {
        let expected: f64 = freq * size;
        let draws: Vec<i64> = (0..n).map(|_| freq_sample(freq, size, &mut rng)).collect();
        // only the whole numbers either side of the expected value can come up
        assert!(draws.iter().all(|d| *d == expected.floor() as i64 || *d == expected.ceil() as i64));
        let mean = draws.iter().sum::<i64>() as f64 / n as f64;
        let part = expected.fract();
        let allowed = 5.0 * (part * (1.0 - part) / n as f64).sqrt() + 1e-12;
        assert!(
            (mean - expected).abs() <= allowed,
            "weight {freq} sampled at {size}: mean {mean}, expected {expected}"
        );
    }
}

#[test]
fn a_sample_still_stands_for_the_whole_population() {
    for (freq, size, seed) in [(1.0, 0.1, 21u64), (1.0, 0.3, 22), (2.5, 0.2, 23), (10.0, 0.05, 24), (1.0, 2.0, 25)] {
        let households = 30_000;
        let original = population(households, freq);
        let before = original.size().unwrap().as_f64();
        let sampled = sample(&original, size, &mut Random::seeded(seed), false).unwrap();
        // the number of households kept
        let expected: f64 = households as f64 * freq * size;
        let part = (freq * size).fract();
        let allowed = 5.0 * (households as f64 * part * (1.0 - part)).sqrt() + 1.0;
        let kept = sampled.households.len() as f64;
        assert!(
            (kept - expected).abs() <= allowed,
            "freq {freq} size {size}: {kept} households, expected {expected:.0}"
        );
        // and their total weight against the weight of the original
        let after = sampled.size().unwrap().as_f64();
        let allowed = allowed / expected * before + 1.0;
        assert!((after - before).abs() <= allowed, "freq {freq} size {size}: weight {after}, was {before}");
    }
}

#[test]
fn different_seeds_give_unrelated_samples() {
    let households = 40_000;
    let original = population(households, 1.0);
    let ids = |seed: u64| -> std::collections::HashSet<String> {
        let sampled = sample(&original, 0.2, &mut Random::seeded(seed), false).unwrap();
        // sampled households are named after the one they copy: "<id>-<copy>"
        sampled.households.keys().map(|k| k.rsplit_once('-').map_or(k.as_str(), |(id, _)| id).to_string()).collect()
    };
    let (a, b, again) = (ids(31), ids(32), ids(31));
    assert_eq!(a, again, "the same seed must give the same sample");
    // unrelated 20% samples share about 4% of the households
    let shared = a.intersection(&b).count();
    assert_share("households in both samples", shared, households, 0.04);
}

#[test]
fn a_policy_reaches_the_share_of_people_it_should() {
    use pam::policy::{PersonStayAtHome, apply_policies};
    let mut population = population(20_000, 1.0);
    let travelling =
        |p: &Population| p.households.values().flat_map(|h| h.people.values()).filter(|p| p.num_legs() > 0).count();
    let before = travelling(&population);
    let policy = PersonStayAtHome::new(0.3).unwrap();
    apply_policies(&mut population, &[&policy], &mut Random::seeded(41)).unwrap();
    let stopped = before - travelling(&population);
    assert!(before > 10_000, "most of the test population travels to begin with");
    assert_share("people kept at home", stopped, before, 0.3);
}
