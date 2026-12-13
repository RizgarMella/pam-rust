//! Random numbers.
//!
//! Nothing here is shared or hidden: whatever draws random numbers is given
//! the generator to draw from, or owns one. Seed a generator and the same
//! calls give the same results on every run and every machine; that is the
//! only promise. Results may change between major versions of this crate.
use rand::seq::SliceRandom;
use rand::{RngExt, SeedableRng};

/// A random number generator (ChaCha with 8 rounds: fast, well tested, and
/// with output that is fixed for a given seed).
#[derive(Debug, Clone)]
pub struct Random(rand_chacha::ChaCha8Rng);

impl Random {
    /// A generator that gives the same sequence every time for a seed.
    pub fn seeded(seed: u64) -> Random {
        Random(rand_chacha::ChaCha8Rng::seed_from_u64(seed))
    }
    /// A generator started from the operating system's randomness: a
    /// different sequence every time.
    pub fn unseeded() -> Random {
        Random(rand_chacha::ChaCha8Rng::from_rng(&mut rand::rng()))
    }
    /// [`Random::seeded`] if a seed is given, otherwise [`Random::unseeded`].
    pub fn new(seed: Option<u64>) -> Random {
        seed.map(Random::seeded).unwrap_or_else(Random::unseeded)
    }
    /// A generator from a seed given as text. Whole numbers are used as they
    /// are; any other text is turned into a number in a fixed way, so that a
    /// word can be used as a seed.
    pub fn from_text(seed: &str) -> Random {
        let number = seed.trim().parse::<u64>().unwrap_or_else(|_| {
            // FNV-1a: simple, and the same on every machine
            seed.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
        });
        Random::seeded(number)
    }
    /// A generator for one thing among many: the same sequence every time
    /// for a seed and a key, and unrelated sequences for different keys.
    ///
    /// Where each person (or household, or activity) draws from a generator
    /// keyed by its own id, what it draws does not depend on what else is
    /// drawn or in what order. A population can then be taken in any order,
    /// in parts, or on several threads, and every draw stays the same.
    pub fn keyed(seed: u64, key: &str) -> Random {
        // FNV-1a of the key, then both numbers mixed (the finishing step of
        // SplitMix64) so that keys or seeds that are close give seeds that are not
        let mix = |mut z: u64| {
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            z ^ (z >> 31)
        };
        let key = key.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
        Random::seeded(mix(mix(seed).wrapping_add(0x9e3779b97f4a7c15) ^ mix(key)))
    }
    /// A number from 0 up to (not including) 1.
    pub fn unit(&mut self) -> f64 {
        self.0.random()
    }
    /// A number from `low` up to (not including) `high`.
    pub fn uniform(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.unit()
    }
    /// A whole number from 0 up to (not including) `n`. `n` must not be 0.
    pub fn below(&mut self, n: u64) -> u64 {
        self.0.random_range(0..n)
    }
    /// A position in a list of `len` items. `len` must not be 0.
    pub fn index(&mut self, len: usize) -> usize {
        self.0.random_range(0..len)
    }
    /// One of `items`, each equally likely. `items` must not be empty.
    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.index(items.len())]
    }
    /// Put `items` in a random order.
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        items.shuffle(&mut self.0);
    }
    /// A position drawn with probability proportional to its weight.
    /// Weights must not be negative; if they are all zero the last position
    /// is returned.
    pub fn weighted_index(&mut self, weights: &[f64]) -> usize {
        let total: f64 = weights.iter().sum();
        let target = self.unit() * total;
        let mut running = 0.0;
        for (i, w) in weights.iter().enumerate() {
            running += w;
            if target < running {
                return i;
            }
        }
        weights.len().saturating_sub(1)
    }
    /// `k` positions in a list of `n` items, drawn independently (so the
    /// same position can come up more than once), in proportion to
    /// `weights` if given and equally likely otherwise.
    pub fn weighted_indices(&mut self, n: usize, weights: Option<&[f64]>, k: usize) -> Vec<usize> {
        match weights {
            None => (0..k).map(|_| self.index(n)).collect(),
            Some(w) => (0..k).map(|_| self.weighted_index(&w[..n.min(w.len())])).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_fixes_the_sequence() {
        let draws = |seed| {
            let mut r = Random::seeded(seed);
            (0..5).map(|_| r.unit()).collect::<Vec<_>>()
        };
        assert_eq!(draws(7), draws(7));
        assert_ne!(draws(7), draws(8));
        assert!(draws(7).iter().all(|u| (0.0..1.0).contains(u)));
    }

    #[test]
    fn a_seed_and_a_key_fix_the_sequence() {
        let draws = |seed, key: &str| {
            let mut r = Random::keyed(seed, key);
            (0..5).map(|_| r.unit()).collect::<Vec<_>>()
        };
        assert_eq!(draws(7, "person 1"), draws(7, "person 1"));
        assert_ne!(draws(7, "person 1"), draws(7, "person 2"));
        assert_ne!(draws(7, "person 1"), draws(8, "person 1"));
        assert_ne!(draws(7, ""), draws(8, ""));
        // first draws for many keys are spread over 0 to 1
        let firsts: Vec<f64> = (0..2000).map(|i| Random::keyed(1, &i.to_string()).unit()).collect();
        let mean = firsts.iter().sum::<f64>() / firsts.len() as f64;
        assert!((mean - 0.5).abs() < 0.03, "mean of first draws {mean}");
        assert!(firsts.iter().filter(|u| **u < 0.1).count() > 140);
        assert!(firsts.iter().filter(|u| **u >= 0.9).count() > 140);
    }

    #[test]
    fn weights_decide_how_often_a_position_is_drawn() {
        let mut r = Random::seeded(1);
        let mut counts = [0usize; 3];
        for _ in 0..30_000 {
            counts[r.weighted_index(&[1.0, 0.0, 3.0])] += 1;
        }
        assert_eq!(counts[1], 0);
        let share = counts[2] as f64 / 30_000.0;
        assert!((share - 0.75).abs() < 0.02, "{share}");
    }
}
