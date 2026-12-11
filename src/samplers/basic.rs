//! Basic frequency sampling.
use crate::random::Random;

/// Down or up sample a frequency based on a sample size. Sub unit
/// frequencies are rounded probabilistically.
///
/// A frequency of 2.3 gives 2 seven times in ten and 3 three times in ten,
/// so the expected result is the frequency itself.
pub fn freq_sample(freq: f64, sample: f64, rng: &mut Random) -> i64 {
    let new_freq = freq * sample;
    let remainder = new_freq - new_freq.trunc();
    let extra = (rng.unit() < remainder) as i64;
    new_freq.trunc() as i64 + extra
}
