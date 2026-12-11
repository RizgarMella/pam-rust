//! Readers for MATSim xml and tabular travel diary data.
pub mod diary;
pub mod frame;
pub mod matsim;

pub use diary::{DiaryOptions, load_travel_diary, load_travel_diary_from_paths};
pub use frame::Frame;
pub use matsim::{
    ReadMatsimOptions, load_attributes_map, load_attributes_map_from_v12, read_matsim, selected_plans,
    stream_matsim_persons,
};
