//! Methods for snapping elements to the network or facilities.
use crate::core::{Person, Population};
use crate::error::{PamError, Result};
use crate::geom::GeoTable;
use crate::read::ReadMatsimOptions;
use crate::write::{WriteMatsimOptions, Writer};
use geo::{Centroid, Geometry};

/// A network point with its position in the network table.
type IndexedPoint = rstar::primitives::GeomWithData<[f64; 2], usize>;

/// Snaps activities to the nearest link of a network geometry.
pub struct NetworkSnapper {
    tree: rstar::RTree<IndexedPoint>,
    link_ids: Vec<crate::Sym>,
}

impl NetworkSnapper {
    /// Index the network: points are used as they are, other geometries by
    /// their centroid.
    pub fn new(network: &GeoTable, link_id_field: &str) -> Result<Self> {
        let coordinates: Vec<(f64, f64)> = network
            .features
            .iter()
            .map(|f| match &f.geometry {
                Geometry::Point(p) => Ok((p.x(), p.y())),
                g => g
                    .centroid()
                    .map(|c| (c.x(), c.y()))
                    .ok_or_else(|| PamError::InvalidValue("Network geometry has no centroid".into())),
            })
            .collect::<Result<_>>()?;
        if network.features.iter().any(|f| !f.properties.contains_key(link_id_field)) {
            return Err(PamError::NotFound(format!("'{link_id_field}'")));
        }
        let link_ids = network.ids(Some(link_id_field)).iter().map(|id| id.as_str().into()).collect();
        let points = coordinates.iter().enumerate().map(|(i, (x, y))| IndexedPoint::new([*x, *y], i)).collect();
        Ok(NetworkSnapper { tree: rstar::RTree::bulk_load(points), link_ids })
    }

    /// Position in the network table of the point nearest to `(x, y)`. Where
    /// several are equally near, the first in the table is taken.
    fn nearest(&self, x: f64, y: f64) -> Option<usize> {
        let mut candidates = self.tree.nearest_neighbor_iter_with_distance_2([x, y]);
        let (first, nearest_distance) = candidates.next()?;
        let ties = candidates.take_while(|(_, d)| *d == nearest_distance).map(|(p, _)| p.data);
        Some(ties.fold(first.data, usize::min))
    }

    /// Give each activity of the person's plan the id of its nearest link.
    pub fn snap_person(&self, person: &mut Person) -> Result<()> {
        for act in person.activities_mut() {
            let p = act
                .location
                .loc
                .ok_or_else(|| PamError::InvalidValue("Activity has no point location to snap".into()))?;
            if let Some(i) = self.nearest(p.x, p.y) {
                act.location.link = Some(self.link_ids[i]);
            }
        }
        Ok(())
    }
}

/// Snap activity facilities to a network geometry (in place): each activity
/// is given the link id of the nearest network point (or link centroid).
pub fn snap_facilities_to_network(population: &mut Population, network: &GeoTable, link_id_field: &str) -> Result<()> {
    let snapper = NetworkSnapper::new(network, link_id_field)?;
    population.people_mut().try_for_each(|person| snapper.snap_person(person))
}

/// Read a population, snap activity facilities to a network geometry, and
/// save the result. The population is streamed through one person at a time
/// (unless person ids repeat in the input, when it is held in memory).
pub fn run_facility_link_snapping(
    path_population_in: &str,
    path_population_out: &str,
    path_network_geometry: &str,
    link_id_field: &str,
) -> Result<()> {
    use crate::pipeline::{HouseholdSource, Snap, SourceOptions, run};
    let opts = ReadMatsimOptions::default();
    let network = GeoTable::read_file(path_network_geometry)?;
    let mut snap = Snap::new(NetworkSnapper::new(&network, link_id_field)?);
    let settings = SourceOptions { regroup: false, ..Default::default() };
    let mut source = HouseholdSource::open(&[path_population_in.to_string()], &opts, &settings)?;
    let mut writer =
        Writer::new(path_population_out, None, None, WriteMatsimOptions::default().keep_non_selected, None)?;
    let result = run(&mut source, &mut [&mut snap], &mut |household| writer.add_owned(household));
    writer.conclude(result)
}
