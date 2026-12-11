//! # pam — Population Activity Modeller
//!
//! A Rust port of [PAM](https://github.com/arup-group/pam) (`cml-pam`), the
//! City Modelling Lab's library for building, modifying and reporting on
//! populations of activity plans.
//!
//! ```no_run
//! use pam::read::{read_matsim, ReadMatsimOptions};
//! use pam::write::{write_matsim, WriteMatsimOptions};
//!
//! # fn main() -> pam::Result<()> {
//! let mut population = read_matsim("plans.xml", &ReadMatsimOptions::default())?;
//! println!("{}", population.stats());
//! write_matsim(&mut population, "out/plans.xml", &WriteMatsimOptions::default())?;
//! # Ok(()) }
//! ```
#![warn(missing_docs)]
pub mod activity;
pub mod check;
pub mod core;
pub mod error;
pub mod formats;
pub mod geoformats;
pub mod geom;
pub mod location;
pub mod random;
pub mod read;
pub mod store;
pub mod stream;
pub mod sym;
pub mod table;
pub mod text;
pub mod time;
pub mod validate;
pub mod value;
pub mod variables;
pub mod vehicles;
pub mod write;
pub mod xml;

pub use crate::activity::{Activity, Leg, Plan, PlanComponent, Route, Trip};
pub use crate::core::{Household, Person, Population};
pub use crate::error::{PamError, Result};
pub use crate::location::{Location, Point};
pub use crate::sym::Sym;
pub use crate::time::{Delta, Time};
pub use crate::value::{Num, Value};
pub mod array;
pub mod operations;
pub mod optimise;
#[cfg(feature = "parquet")]
pub mod parquet_tables;
pub mod pipeline;
pub mod planner;
pub mod plot;
pub mod policy;
pub mod report;
pub mod runfile;
pub mod samplers;
pub mod scoring;

/// Set how many threads read and write plans. By default every core is
/// used. Each thread adds about 3 MB of memory; one thread uses the least.
/// This can be set once, before any work is done.
pub fn set_threads(threads: usize) -> Result<()> {
    rayon::ThreadPoolBuilder::new().num_threads(threads.max(1)).build_global().map_err(|_| {
        PamError::InvalidInput("the number of threads is already fixed: set it before any work is done".into())
    })
}
