//! Population sampling.
use super::basic::freq_sample;
use crate::core::{Household, Population};
use crate::error::{PamError, Result};
use crate::random::Random;
use crate::text::float_str;
use crate::value::Num;

/// The sampled copies of one household: its frequency is scaled by the
/// sample size (with probabilistic rounding) and each copy gets new ids.
pub fn sample_household(hh: &Household, sample: f64, rng: &mut Random) -> Result<Vec<Household>> {
    let sample_freq = Num::weight_of_sample(sample);
    let freq = hh.freq().ok_or_else(|| {
        PamError::WrongKind("Cannot sample a population with unknown (None) household frequencies.".into())
    })?;
    let sampled_count = freq_sample(freq.as_f64(), sample, rng);
    let mut out = Vec::with_capacity(sampled_count.max(0) as usize);
    for n in 0..sampled_count {
        let mut sampled_hh = hh.clone();
        sampled_hh.hid = format!("{}-{n}", hh.hid);
        sampled_hh.hid_attribute = None;
        sampled_hh.people.clear();
        sampled_hh.hh_freq = Some(sample_freq);
        for (pid, person) in &hh.people {
            let mut sampled_person = person.clone();
            sampled_person.pid = format!("{pid}-{n}");
            sampled_person.pid_attribute = None;
            sampled_person.person_freq = Some(sample_freq);
            sampled_hh.add(sampled_person);
        }
        out.push(sampled_hh);
    }
    Ok(out)
}

/// Progress messages of the sampler.
pub struct SampleProgress {
    size: f64,
    sampled: i64,
}

impl SampleProgress {
    /// `size` is the target number of households (weighted size × sample).
    pub fn new(size: f64) -> Self {
        SampleProgress { size, sampled: 0 }
    }
    /// Count the households just sampled.
    pub fn add(&mut self, sampled_count: usize) {
        self.sampled += sampled_count as i64;
        let progress = self.sampled as f64 / self.size;
        if progress % 0.01 == 0.0 {
            println!("Sampled approx. {}%", float_str(progress * 100.0));
        }
    }
    /// Report the final count.
    pub fn finish(&self) {
        println!(
            "Population sampler completed: {} households from target of {} sampled",
            self.sampled,
            float_str(self.size)
        );
    }
}

/// Sample a new population from an existing one using a sample size.
///
/// The frequency of the returned households and persons is set to
/// `1 / sample` (0.1 → 10, 0.3 → 3.33…). Input frequencies are discovered from
/// household, person and leg weights, in that order.
pub fn sample(population: &Population, sample: f64, rng: &mut Random, verbose: bool) -> Result<Population> {
    let mut sampled_population = Population::new();
    let missing =
        || PamError::WrongKind("Cannot sample a population with unknown (None) household frequencies.".into());
    let mut progress = SampleProgress::new(population.size().ok_or_else(missing)?.as_f64() * sample);
    for hh in population.households.values() {
        let copies = sample_household(hh, sample, rng)?;
        let n = copies.len();
        for c in copies {
            sampled_population.add(c);
        }
        if verbose {
            progress.add(n);
        }
    }
    if verbose {
        progress.finish();
    }
    Ok(sampled_population)
}
