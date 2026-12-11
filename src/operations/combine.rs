//! Combine populations.
use crate::core::Population;
use crate::error::Result;
use crate::read::{ReadMatsimOptions, read_matsim};

/// Combine two or more MATSim populations (e.g. household, freight...).
/// Identifiers are assumed unique across the inputs; later ones replace earlier.
pub fn pop_combine(inpaths: &[String], opts: &ReadMatsimOptions) -> Result<Population> {
    println!("==================================================");
    println!("Combining input populations");
    let mut combined = Population::new();
    let mut opts = opts.clone();
    opts.weight = crate::value::Num::Int(1);
    for inpath in inpaths {
        let population = read_matsim(inpath, &opts)?;
        println!("population: {}", population.stats());
        combined.absorb(population);
    }
    Ok(combined)
}
