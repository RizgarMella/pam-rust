//! Plot activity plans as coloured text in the terminal.
use crate::array::encode::PlansToCategorical;
use crate::error::Result;
use crate::random::Random;
use crate::read::{ReadMatsimOptions, stream_matsim_persons};
use crate::samplers::time::apply_jitter_to_plan;
use crate::time::Delta;
use crate::vehicles::VehicleManager;
use indexmap::IndexMap;

const COL_QUEUE: [u8; 15] = [21, 202, 8, 9, 10, 11, 12, 13, 14, 15, 196, 202, 208, 214, 220];
const BW_QUEUE: [u8; 11] = [255, 234, 253, 236, 251, 238, 249, 240, 247, 242, 245];

/// Assigns a terminal colour to each activity type.
pub struct ActColour {
    mapping: IndexMap<String, u8>,
    queue: &'static [u8],
    next: usize,
}

impl ActColour {
    /// A colourer using colours, or shades of grey if `colour` is false.
    pub fn new(colour: bool) -> Self {
        let mut mapping = IndexMap::new();
        mapping.insert("travel".to_string(), 232);
        ActColour { mapping, queue: if colour { &COL_QUEUE } else { &BW_QUEUE }, next: 0 }
    }
    /// Wrap `text` in the terminal colour code of an activity type, choosing a colour for a type
    /// not seen before.
    pub fn paint(&mut self, act: &str, text: &str) -> String {
        if !self.mapping.contains_key(act) {
            self.mapping.insert(act.to_string(), self.queue[self.next % self.queue.len()]);
            self.next += 1;
        }
        format!("\x1b[38;5;{}m{text}\x1b[0m", self.mapping[act])
    }
}

/// A plan, encoded as an activity index per time bin, as a row of coloured blocks.
pub fn stringify_plan(plan_array: &[usize], mapping: &IndexMap<usize, String>, colourer: &mut ActColour) -> String {
    plan_array.iter().map(|i| colourer.paint(mapping.get(i).map(|s| s.as_str()).unwrap_or(""), "▇")).collect()
}

/// Print each person's plan as a row of coloured blocks, with a key.
/// Activity durations are jittered (by up to 30 minutes) before plotting.
pub fn stringify_plans(
    plans_path: &str,
    simplify_pt_trips: bool,
    crop: bool,
    colour: bool,
    width: usize,
) -> Result<()> {
    println!("Loading plan sequences from {plans_path}.");
    let mut encoder = PlansToCategorical::new((86400 / width.max(1)) as i64, 86400);
    let mut colourer = ActColour::new(colour);
    let opts = ReadMatsimOptions { simplify_pt_trips, crop, ..Default::default() };
    let mut manager = VehicleManager::new();
    let mut rng = Random::unseeded();
    stream_matsim_persons(plans_path, &opts, &IndexMap::new(), &mut manager, |mut person| {
        apply_jitter_to_plan(&mut person.plan, Delta::from_minutes(30), Delta::from_minutes(5), &mut rng)?;
        let encoded = encoder.encode(&person.plan);
        let string = stringify_plan(&encoded, &encoder.index_to_act, &mut colourer);
        println!("{} {string}", person.pid);
        Ok(())
    })?;
    println!();
    println!("Key:");
    for act in encoder.act_to_index.keys() {
        println!("{}: {act}", colourer.paint(act, "▇▇▇▇▇▇▇▇▇▇"));
    }
    Ok(())
}
