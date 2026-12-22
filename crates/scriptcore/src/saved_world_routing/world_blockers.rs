//! Join registered lot shapes to the saved objects that place them.

use std::collections::{HashMap, HashSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{lot, lot_routing::LotPlacement, types};

use super::{LotShapeSpaces, SavedWorldObject, SavedWorldRouting, WorldBlockers};
use crate::route_search::planner::world_blockers::ShapeOwner;

pub(super) struct OwnerShapes {
    lot: u64,
    dimensions: [u32; 2],
    owner_kind: ShapeOwner,
    indices: Vec<u32>,
    /// The level whose shapes reach out of the lot, and the object's own.
    base: i32,
    level: i32,
}

impl OwnerShapes {
    pub(super) fn set_level(&mut self, level: i32) {
        self.level = level;
    }

    fn on_base(&self) -> bool {
        self.level == self.base
    }
}

fn level_owner([x, _, z]: [f32; 3], level: i32) -> u64 {
    let coord = |value| (f64::from(value) * 3.0) as i64 as u16 as u64;
    0x1705 | (coord(x) << 16) | (coord(z) << 32) | ((level as u8 as u64) << 48)
}

pub(super) fn read(
    package: &Package,
    lots: &[LotPlacement],
    spaces: &HashMap<u64, LotShapeSpaces>,
    objects: &[SavedWorldObject],
    extents: [f32; 4],
    size: [usize; 2],
) -> Result<(WorldBlockers, HashMap<u64, OwnerShapes>)> {
    let [x, z, far_x, far_z] = extents;
    ensure!(
        [far_x - x, far_z - z] == size.map(|s| s as f32),
        "world footprint extents disagree with terrain"
    );
    let mut blockers = WorldBlockers::new(extents)
        .map_err(|_| anyhow::anyhow!("invalid world footprint extents"))?;
    let mut owners = HashMap::new();
    let mut groups = HashMap::<_, Vec<_>>::new();
    for object in objects {
        groups.entry(object.group_id).or_default().push(object);
    }
    let descriptions: HashMap<_, _> = package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES)
        .map(|entry| (entry.tgi.instance, entry))
        .collect();
    for &placement in lots {
        let lot = placement.id();
        let desc = descriptions
            .get(&lot)
            .context("missing lot footprint description")?;
        let bytes = package.read(desc)?;
        let desc = lot::parse_description(&bytes)?;
        let base = i32::from(desc.class == 1 && desc.subtype == Some(80));
        let aggregate = level_owner(desc.origin, base);
        let space = spaces
            .get(&lot)
            .with_context(|| format!("missing lot shapes for {lot:016x}"))?;
        let mut ids = HashMap::<_, Vec<_>>::new();
        let mut seen = HashSet::new();
        for entry in space.levels.iter().flat_map(|level| &level.entries) {
            let id = entry.geometry_id;
            if !seen.insert(id) {
                continue;
            }
            if let Some(shape) = space.geometry.shape(id) {
                ids.entry(shape.owner).or_default().push(id);
            }
        }
        let on_lot = groups.get(&lot).into_iter().flatten().filter_map(|object| {
            let level = object.location?.level;
            let kind = if object.sim_component {
                ShapeOwner::Sim
            } else {
                ShapeOwner::Object
            };
            Some((object.guid, kind, level))
        });
        for (owner, owner_kind, level) in on_lot.chain([(aggregate, ShapeOwner::Other, base)]) {
            let Some(indices) = ids.remove(&owner) else {
                continue;
            };
            for &index in indices.iter().filter(|_| level == base) {
                blockers
                    .add_lot_shape(
                        placement,
                        desc.dimensions,
                        &space.geometry,
                        index,
                        owner_kind,
                        None,
                    )
                    .map_err(|_| {
                        anyhow::anyhow!("unresolved world footprint {lot:016x}/{index}")
                    })?;
            }
            if owner != aggregate {
                owners.insert(
                    owner,
                    OwnerShapes {
                        lot,
                        dimensions: desc.dimensions,
                        owner_kind,
                        indices,
                        base,
                        level,
                    },
                );
            }
        }
    }
    Ok((blockers, owners))
}

impl SavedWorldRouting {
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn register_exterior(
        &mut self,
        owner: u64,
        sim: bool,
        selector: i8,
        contours: Vec<Vec<[f32; 2]>>,
    ) -> bool {
        if self.owner_removed(owner) {
            return false;
        }
        self.invalidate_world_owner(owner);
        if self
            .blockers
            .add_exterior(owner, sim, selector, contours)
            .is_err()
        {
            self.stale_shapes.insert(owner);
            return false;
        }
        self.stale_shapes.remove(&owner);
        self.mark_world_grid(owner);
        true
    }

    #[track_caller]
    pub(super) fn invalidate_world_owner(&mut self, owner: u64) {
        if let Some(source) = self.world_shapes.get(&owner) {
            self.dirty_lots.insert(source.lot);
        }
        let on_base = self.world_shapes.get(&owner).is_some_and(|s| s.on_base());
        if on_base || self.blockers.exterior_info(owner).is_some() {
            for bounds in self.blockers.released_bounds(owner) {
                self.grid.clear_bounds(bounds);
            }
            self.blockers.invalidate(owner, |lot, key, mask| {
                self.grid.clear_outline(lot, key, mask)
            });
            // A hidden footprint registers no shapes, so nothing is unknown.
            if self.owner_removed(owner) {
                self.blockers.withdraw(owner);
            }
        }
    }

    #[track_caller]
    pub(super) fn refresh_world_owner(&mut self, owner: u64) -> bool {
        if self.owner_removed(owner) {
            return true;
        }
        let Some(source) = self.world_shapes.get(&owner) else {
            if self.blockers.exterior_info(owner).is_none() {
                self.blockers.resolved(owner);
            }
            return true;
        };
        self.dirty_lots.insert(source.lot);
        if !source.on_base() {
            self.blockers.resolved(owner);
            return true;
        }
        let Some(&placement) = self.lots.iter().find(|lot| lot.id() == source.lot) else {
            return false;
        };
        let Some(space) = self.shape_spaces.get(&source.lot) else {
            return false;
        };
        for &index in &source.indices {
            let outline = self.outlines.get(&(source.lot, index)).map(Vec::as_slice);
            if self
                .blockers
                .add_lot_shape(
                    placement,
                    source.dimensions,
                    &space.geometry,
                    index,
                    source.owner_kind,
                    outline,
                )
                .is_err()
            {
                self.blockers.invalidate(owner, |_, _, _| {});
                return false;
            }
        }
        self.mark_world_grid(owner);
        true
    }

    fn mark_world_grid(&mut self, owner: u64) {
        for bounds in self.blockers.shore_bounds(Some(owner)) {
            self.grid.block_bounds(bounds);
        }
        for (lot, key, mask, outline) in self.blockers.outlines_for(Some(owner)) {
            self.grid.mark_outline(lot, key, mask, outline);
        }
        self.blockers.resolved(owner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_key_packs_coordinates_then_level() {
        assert_eq!(level_owner([1.9, 7., 4.8], 1), 0x0001_000e_0005_1705);
        assert_eq!(level_owner([-0.8, 0., 0.], -1), 0x00ff_0000_fffe_1705);
    }

    impl SavedWorldRouting {
        /// A placement on lot 5 whose owner 17 obstructs shoreline link 42.
        pub(crate) fn shoreline_fixture() -> Result<Self> {
            Self::shoreline_fixture_on(0)
        }

        /// The same with the owner's shape registered on `floor`.
        pub(crate) fn shoreline_fixture_on(floor: u32) -> Result<Self> {
            use crate::route_search::planner::{
                world_blockers::tests::placement_data_on, world_grid::Shore,
            };

            let data = placement_data_on(0x80, floor);
            let lot = oh_formats::lot_routing::parse(&data)?;
            let mut routing = super::super::walk::tests::fixture(0, false);
            routing.lots.push(lot.placement());
            routing.shape_spaces.insert(5, LotShapeSpaces::read(&lot)?);
            routing.blockers = WorldBlockers::new([0., 0., 64., 64.]).unwrap();
            routing.world_shapes.insert(
                17,
                OwnerShapes {
                    lot: 5,
                    dimensions: [2, 2],
                    owner_kind: ShapeOwner::Object,
                    indices: vec![1],
                    base: 0,
                    level: floor as i32,
                },
            );
            let count = 17 * 16;
            routing.grid.width = 17;
            routing.grid.height = 16;
            routing.grid.cells = vec![[1, 0]; count];
            routing.grid.layers = std::array::from_fn(|_| vec![1; count]);
            routing.grid.classes = std::array::from_fn(|_| vec![0; count]);
            let cell = routing.grid.cell([30., 40.5]);
            routing.grid.shores.push(Shore {
                key: 42,
                region: 1,
                shallow: cell,
                deep: u32::MAX,
            });
            Ok(routing)
        }
    }

    #[test]
    #[cfg(native_stubs)]
    fn explicit_world_registration_can_be_replaced_and_hidden() -> Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        let shape = vec![vec![[30., 40.], [31., 40.], [31., 41.], [30., 41.]]];
        for _ in 0..2 {
            assert!(routing.register_exterior(99, false, 1, shape.clone()));
            assert_eq!(routing.blockers.outlines_for(Some(99)).count(), 1);
            assert!(routing.has_owner(99));
        }
        routing.set_footprint_registration(99, false);
        assert!(!routing.has_owner(99));
        assert_eq!(routing.blockers.outlines_for(Some(99)).count(), 0);
        Ok(())
    }

    #[test]
    fn restoring_and_removing_an_object_updates_its_shoreline_link() -> Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        let cell = routing.grid.cell([30., 40.5]);
        let link = |world: &SavedWorldRouting| world.grid.link(42, 1, false, false, false);
        assert_eq!(link(&routing), cell);
        routing.restore_saved_shapes(17);
        assert_eq!(link(&routing), u32::MAX);
        routing.set_footprint_registration(17, false);
        assert_eq!(link(&routing), cell);
        routing.restore_saved_shapes(17);
        assert_eq!(link(&routing), cell);
        routing.set_footprint_registration(17, true);
        assert_eq!(link(&routing), u32::MAX);
        routing.restore_saved_shapes(17);
        assert!(routing.remove_owner_shapes(17));
        assert_eq!(link(&routing), cell);
        Ok(())
    }

    #[test]
    fn a_hidden_owner_never_refuses_world_queries() -> Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        let known = |world: &SavedWorldRouting| {
            world
                .blockers
                .point_overlaps([1., 1.], 0.5, false, 0, 0, |_| Ok(true))
                .is_ok()
        };
        routing.restore_saved_shapes(17);
        assert!(known(&routing));
        routing.set_footprint_registration(17, false);
        routing.mark_shapes_stale(17);
        assert!(
            known(&routing),
            "a hidden footprint has no shapes to refuse with"
        );
        routing.restore_saved_shapes(17);
        assert!(known(&routing));
        routing.mark_shapes_stale(17);
        let line = line!() + 1;
        routing.set_footprint_registration(17, true);
        assert!(
            !known(&routing),
            "a shown footprint whose shapes are unknown refuses"
        );
        let params = crate::route_search::planner::job::PlanParams::default();
        let refusal = routing
            .blockers
            .segment_refusal([1., 1.], [2., 2.], &params, &[], None);
        assert_eq!(
            refusal.to_string(),
            format!("stale_owner:0000000000000011@saved_world_routing/world_blockers.rs:{line}")
        );
        assert!(routing.remove_owner_shapes(17));
        assert!(known(&routing));
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the Aurora Skies P01 save"]
    fn joins_placements_and_lot_aggregates_in_the_saved_package() -> Result<()> {
        let package =
            Package::open(std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("missing NHD")?)?;
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi.type_id == types::OBJS && e.tgi.group == 0 && e.tgi.instance == 1)
            .context("missing object graph")?;
        let bytes = package.read(entry)?;
        let graph = oh_formats::save_objects::parse(&bytes)?;
        let saved = crate::saved_world_objects::parse(&package, &graph)?;
        let mut lots = Vec::new();
        let mut spaces = HashMap::new();
        for entry in package
            .entries()
            .iter()
            .filter(|e| e.tgi.type_id == types::LOT_LOCATION)
        {
            let bytes = package.read(entry)?;
            let lot = oh_formats::lot_routing::parse(&bytes)?;
            lots.push(lot.placement());
            spaces.insert(lot.placement().id(), LotShapeSpaces::read(&lot)?);
        }
        let (world, owners) = read(
            &package,
            &lots,
            &spaces,
            &saved.objects,
            [0., 0., 2048., 2048.],
            [2048; 2],
        )?;
        assert_eq!(lots.len(), 84);
        assert_eq!(
            owners
                .values()
                .map(|shapes| shapes.indices.len())
                .sum::<usize>(),
            2959
        );
        let mut outlines = world.outlines();
        let (id, owner, mask, outline) = outlines.next().context("missing protruding footprint")?;
        let lot = lots
            .iter()
            .find(|lot| lot.id() == id)
            .context("missing source lot")?;
        assert_eq!(owner, level_owner(lot.local_to_world([0.; 3]), 0));
        assert_eq!(mask, u64::MAX);
        assert_eq!(outline.len(), 4);
        assert!(
            outlines.all(|(lot, key, permissions, _)| (lot, key, permissions) == (id, owner, mask))
        );
        drop(outlines);

        // Exercise a flag change on an in-memory copy. Start with a distinct
        // single-shape owner, move its outline across the lot's left edge,
        // and return the owner to its original footprint.
        let (&guid, source) = owners
            .iter()
            .filter(|(_, source)| {
                source.lot == id
                    && source.indices.len() == 1
                    && source.owner_kind == ShapeOwner::Object
            })
            .min_by_key(|(guid, _)| **guid)
            .context("missing single-shape owner")?;
        let shape = spaces[&id]
            .geometry
            .shape(source.indices[0])
            .context("missing shape")?;
        let transform = |&[x, z]: &[f32; 2]| {
            let [x, _, z] = lot.local_to_world([x, 0., z]);
            [x, z]
        };
        let original: Vec<Vec<_>> = shape.groups[0]
            .contours
            .iter()
            .map(|outline| outline.iter().map(transform).collect())
            .collect();
        let moved = vec![[[-1., 1.], [1., 1.], [1., 2.], [-1., 2.]]
            .iter()
            .map(transform)
            .collect()];
        let mut routing = super::super::walk::tests::fixture(0, false);
        routing.lots = lots;
        routing.shape_spaces = spaces;
        routing.blockers = world;
        routing.world_shapes = owners;
        let cells = 512 * 512;
        routing.grid.width = 512;
        routing.grid.height = 512;
        routing.grid.cells = vec![[1, 0]; cells];
        routing.grid.layers = std::array::from_fn(|_| vec![1; cells]);
        routing.grid.classes = std::array::from_fn(|_| vec![0; cells]);
        assert!(routing.replace_owner_outline(guid, &original, &moved));
        assert!(routing.blockers.outlines_for(Some(guid)).next().is_some());
        let marks = routing.grid.marks[&(id, guid)].clone();
        assert!(!marks.is_empty());
        assert!(marks.iter().all(|&i| routing.grid.classes[0][i] == 1));
        routing.restore_saved_shapes(guid);
        assert!(routing.blockers.outlines_for(Some(guid)).next().is_none());
        assert!(!routing.grid.marks.contains_key(&(id, guid)));
        assert!(marks.iter().all(|&i| routing.grid.classes[0][i] == 0));
        assert!(routing.replace_owner_outline(guid, &original, &moved));
        assert!(routing.remove_owner_shapes(guid));
        assert!(routing.blockers.outlines_for(Some(guid)).next().is_none());
        assert!(!routing.grid.marks.contains_key(&(id, guid)));
        Ok(())
    }
}
