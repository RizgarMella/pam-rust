//! Writers for MATSim xml, csv tables and OD matrices.
pub mod diary;
pub mod matrices;
pub mod matsim;

pub use diary::{to_csv, to_csv_with_format, write_population_csvs, write_population_csvs_with_format};
pub use matrices::{OdFilter, write_od_matrices};
pub use matsim::{WriteMatsimOptions, Writer, create_person_element, write_matsim};
