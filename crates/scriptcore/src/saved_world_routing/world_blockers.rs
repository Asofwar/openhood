//! Join registered lot shapes to the saved objects that place them.

use std::collections::{HashMap, HashSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::lot_routing::{Geometry, LotPlacement};
use oh_formats::{lot, types};

use super::{settled::Footing, LotShapeSpaces, SavedWorldObject, SavedWorldRouting, WorldBlockers};
use crate::route_search::planner::world_blockers::ShapeOwner;
#[cfg(native_stubs)]
use crate::route_search::planner::world_blockers::WaterLinks;

pub(super) struct OwnerShapes {
    pub(super) lot: u64,
    pub(super) owner_kind: ShapeOwner,
    /// Register IDs on the lot. A created object has no saved shapes.
    pub(super) indices: Vec<u32>,
    /// The level the shapes were saved on.
    pub(super) level: i32,
}

/// A saved object whose shapes may be on a lot.
#[derive(Clone, Copy)]
pub(super) struct Placed {
    guid: u64,
    /// The lot whose object manager holds it.
    group: u64,
    kind: ShapeOwner,
    level: i32,
}

impl Placed {
    pub(super) fn new(object: &SavedWorldObject) -> Option<Self> {
        Some(Self {
            guid: object.guid,
            group: object.group_id,
            kind: if object.sim_component {
                ShapeOwner::Sim
            } else {
                ShapeOwner::Object
            },
            level: object.location?.level,
        })
    }
}

type Registered = (
    WorldBlockers,
    HashMap<u64, OwnerShapes>,
    HashMap<u64, Footing>,
);

fn level_owner([x, _, z]: [f32; 3], level: i32) -> u64 {
    let coord = |value| (f64::from(value) * 3.0) as i64 as u16 as u64;
    0x1705 | (coord(x) << 16) | (coord(z) << 32) | ((level as u8 as u64) << 48)
}

pub(super) fn read(
    package: &Package,
    lots: &[LotPlacement],
    spaces: &HashMap<u64, LotShapeSpaces>,
    objects: &[Placed],
    extents: [f32; 4],
    size: [usize; 2],
) -> Result<Registered> {
    let [x, z, far_x, far_z] = extents;
    ensure!(
        [far_x - x, far_z - z] == size.map(|s| s as f32),
        "world footprint extents disagree with terrain"
    );
    let mut blockers = WorldBlockers::new(extents)
        .map_err(|_| anyhow::anyhow!("invalid world footprint extents"))?;
    let mut owners = HashMap::new();
    let mut footings = HashMap::new();
    let mut groups = HashMap::<_, Vec<_>>::new();
    for object in objects {
        groups.entry(object.group).or_default().push(object);
    }
    let by_guid: HashMap<_, _> = objects.iter().map(|object| (object.guid, object)).collect();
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
        let dimensions = desc.dimensions;
        footings.insert(lot, Footing { dimensions, base });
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
        let on_lot = groups.get(&lot).into_iter().flatten();
        let on_lot = on_lot.map(|object| (object.guid, object.kind, object.level));
        for (owner, owner_kind, level) in on_lot.chain([(aggregate, ShapeOwner::Other, base)]) {
            let Some(indices) = ids.remove(&owner) else {
                continue;
            };
            // The load of a world sends out all shapes of an owner on the base
            // level. Only a later registration asks each for its own level.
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
                        owner_kind,
                        indices,
                        level,
                    },
                );
            }
        }
        // The manager of another lot, such as her home for a visiting Sim,
        // holds the other owners. They join the world when they register again.
        for (owner, indices) in ids {
            if let Some(object) = by_guid.get(&owner) {
                owners.entry(owner).or_insert(OwnerShapes {
                    lot,
                    owner_kind: object.kind,
                    indices,
                    level: object.level,
                });
            }
        }
    }
    Ok((blockers, owners, footings))
}

/// The shape of an owner on `level` is on the level `base` of the lot. The
/// original asks each shape for its level, which need not be the owner's.
fn stands_on(geometry: &Geometry, index: u32, level: i32, base: i32) -> bool {
    let shape = geometry.shape(index);
    shape.is_some_and(|shape| level.checked_add(i32::from(shape.level_offset)) == Some(base))
}

impl SavedWorldRouting {
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn register_exterior(
        &mut self,
        owner: u64,
        kind: (bool, i8),
        contours: Vec<Vec<[f32; 2]>>,
        water: &WaterLinks,
    ) -> bool {
        self.register_exterior_for(owner, kind, 0, contours, water)
    }

    /// Registers a contour in the world that only `guid` meets.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(super) fn register_private_exterior(
        &mut self,
        key: u64,
        guid: u64,
        contour: Vec<[f32; 2]>,
    ) -> bool {
        let dry = WaterLinks::default();
        self.register_exterior_for(key, (false, 25), guid, vec![contour], &dry)
    }

    #[track_caller]
    #[cfg(native_stubs)]
    fn register_exterior_for(
        &mut self,
        owner: u64,
        (sim, selector): (bool, i8),
        subject: u64,
        contours: Vec<Vec<[f32; 2]>>,
        water: &WaterLinks,
    ) -> bool {
        if self.owner_removed(owner) {
            return false;
        }
        self.invalidate_world_owner(owner);
        if self
            .blockers
            .add_exterior(owner, (sim, selector), subject, contours, water)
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
        if !self.closes_nothing(owner) {
            let saved = self.world_shapes.get(&owner).map(|source| source.lot);
            let settled = self.settled.get(&owner).map(|settled| settled.lot);
            self.dirty_lots.extend(saved.into_iter().chain(settled));
        }
        let on_base = self.loaded_on_base(owner)
            || self
                .shapes_on_base(owner)
                .is_some_and(|indices| !indices.is_empty());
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

    /// The owner has stayed on the base level since the load, which has sent
    /// out its shapes on every level.
    fn loaded_on_base(&self, owner: u64) -> bool {
        let source = self.world_shapes.get(&owner);
        !self.settled.contains_key(&owner)
            && source.is_some_and(|source| {
                let footing = self.footings.get(&source.lot);
                footing.is_some_and(|footing| footing.base == source.level)
            })
    }

    /// The owner's shapes on the level that reaches out of its lot, whatever
    /// level the owner is on. `None` when the shapes of the lot are missing.
    fn shapes_on_base(&self, owner: u64) -> Option<Vec<u32>> {
        let settled = self.settled.get(&owner);
        let (lot, level, geometry, mut indices) = match (settled, self.world_shapes.get(&owner)) {
            (Some(settled), _) => {
                let shapes = settled.geometry.object_shapes();
                let indices = shapes.map(|shape| shape.index).collect();
                let geometry = &settled.geometry;
                (settled.lot, settled.level, geometry, indices)
            }
            (None, Some(source)) => {
                let geometry = &self.shape_spaces.get(&source.lot)?.geometry;
                (source.lot, source.level, geometry, source.indices.clone())
            }
            (None, None) => return None,
        };
        let base = self.footings.get(&lot)?.base;
        indices.retain(|&index| stands_on(geometry, index, level, base));
        Some(indices)
    }

    #[track_caller]
    pub(super) fn refresh_world_owner(&mut self, owner: u64) -> bool {
        if self.owner_removed(owner) {
            return true;
        }
        let settled = self.settled.get(&owner);
        let Some(source) = self.world_shapes.get(&owner) else {
            // Without its kind the world cannot classify the shape.
            if settled.is_some() {
                return false;
            }
            if self.blockers.exterior_info(owner).is_none() {
                self.blockers.resolved(owner);
            }
            return true;
        };
        let lot = settled.map_or(source.lot, |settled| settled.lot);
        if !self.closes_nothing(owner) {
            self.dirty_lots.insert(lot);
        }
        let Some(footing) = self.footings.get(&lot) else {
            return false;
        };
        let Some(indices) = self.shapes_on_base(owner) else {
            return false;
        };
        if indices.is_empty() {
            self.blockers.resolved(owner);
            return true;
        }
        let Some(&placement) = self.lots.iter().find(|found| found.id() == lot) else {
            return false;
        };
        let geometry = match settled {
            Some(settled) => &settled.geometry,
            None => match self.shape_spaces.get(&lot) {
                Some(space) => &space.geometry,
                None => return false,
            },
        };
        for index in indices {
            let outline = match settled {
                Some(_) => None,
                None => self.outlines.get(&(lot, index)).map(Vec::as_slice),
            };
            if self
                .blockers
                .add_lot_shape(
                    placement,
                    footing.dimensions,
                    geometry,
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
                    owner_kind: ShapeOwner::Object,
                    indices: vec![1],
                    level: floor as i32,
                },
            );
            let footing = Footing {
                dimensions: [2, 2],
                base: 0,
            };
            routing.footings.insert(5, footing);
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

        /// Gives the owner of object shape `index` one more for the floor
        /// `level` above it, and returns its register ID.
        pub(crate) fn add_floor_shape(
            &mut self,
            lot: u64,
            index: u32,
            level: i8,
            contour: &[[f32; 2]],
        ) -> Option<u32> {
            let spaces = self.shape_spaces.get_mut(&lot)?;
            let (mut copy, _) = spaces.geometry.extract(index)?;
            let shape = copy.shape_mut(1)?;
            shape.level_offset = level;
            shape.groups[0].contours = vec![contour.to_vec()];
            let owner = shape.owner;
            let added = spaces.geometry.append(&copy) + 1;
            spaces.owned.entry(owner).or_default().push(added);
            Some(added)
        }

        /// Puts the areas of a shape in its second group, as toys have them.
        pub(crate) fn use_second_group(&mut self, lot: u64, index: u32) -> Option<()> {
            use oh_formats::lot_routing::ShapeGroup;
            let spaces = self.shape_spaces.get_mut(&lot)?;
            let shape = spaces.geometry.shape_mut(index)?;
            let areas = std::mem::take(&mut shape.groups.first_mut()?.contours);
            shape.groups = [vec![], areas, vec![]].map(ShapeGroup::new).into();
            Some(())
        }

        /// The saved shape belongs to another object.
        pub(crate) fn give_shape_to(&mut self, lot: u64, index: u32, owner: u64) -> Option<()> {
            let spaces = self.shape_spaces.get_mut(&lot)?;
            let shape = spaces.geometry.shape_mut(index)?;
            let before = std::mem::replace(&mut shape.owner, owner);
            let owned = spaces.owned.remove(&before)?;
            spaces.owned.insert(owner, owned);
            let source = self.world_shapes.remove(&before)?;
            self.world_shapes.insert(owner, source);
            Some(())
        }

        /// Another lot of the same kind with an owner of its own.
        pub(crate) fn add_fixture_lot(&mut self, ids: (u32, u32), origin: [f32; 2]) -> Result<()> {
            use crate::route_search::planner::world_blockers::tests::placement_data_at;

            let data = placement_data_at(0x80, 0, ids, origin);
            let lot = oh_formats::lot_routing::parse(&data)?;
            let id = lot.placement().id();
            self.lots.push(lot.placement());
            self.shape_spaces.insert(id, LotShapeSpaces::read(&lot)?);
            let footing = Footing {
                dimensions: [2, 2],
                base: 0,
            };
            self.footings.insert(id, footing);
            Ok(())
        }

        /// The lot keeps its place, but no shape can be registered on it.
        pub(crate) fn drop_fixture_spaces(&mut self, id: u64) {
            self.shape_spaces.remove(&id);
        }
    }

    /// A Sim stays in the manager of her home while her shape is on the lot
    /// she visits.
    #[test]
    fn a_shape_on_a_lot_knows_its_owner_from_another_manager() -> Result<()> {
        use crate::route_search::planner::world_blockers::tests::placement_data_on;

        let data = placement_data_on(0x80, 0);
        let lot = oh_formats::lot_routing::parse(&data)?;
        let package = crate::route_search::world_lot::tests::lot_package_at(
            5,
            [30., 0., 40.],
            0.,
            [0; 2],
            &[0, 1, 2],
        );
        let guest = Placed {
            guid: 17,
            group: 99,
            kind: ShapeOwner::Sim,
            level: 0,
        };
        let (world, owners, _) = read(
            &package,
            &[lot.placement()],
            &HashMap::from([(5, LotShapeSpaces::read(&lot)?)]),
            &[guest],
            [0., 0., 64., 64.],
            [64; 2],
        )?;
        let shapes = owners.get(&17).context("missing owner")?;
        assert_eq!(shapes.lot, 5);
        assert!(shapes.owner_kind == ShapeOwner::Sim);
        assert_eq!(world.outlines_for(Some(17)).count(), 0);
        Ok(())
    }

    #[test]
    #[cfg(native_stubs)]
    fn explicit_world_registration_can_be_replaced_and_hidden() -> Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        let shape = vec![vec![[30., 40.], [31., 40.], [31., 41.], [30., 41.]]];
        for _ in 0..2 {
            assert!(routing.register_exterior(
                99,
                (false, 1),
                shape.clone(),
                &WaterLinks::default()
            ));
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

    /// When the original loads a world, it sends out every shape of an object
    /// on the base level. Each is asked for its own level once the object
    /// registers again.
    #[test]
    fn a_saved_owner_on_the_base_level_has_all_its_shapes_in_the_world() -> Result<()> {
        use crate::route_search::planner::world_blockers::tests::placement_data_on;

        let data = placement_data_on(0x80, 0);
        let lot = oh_formats::lot_routing::parse(&data)?;
        let package = crate::route_search::world_lot::tests::lot_package_at(
            5,
            [30., 0., 40.],
            0.,
            [0; 2],
            &[0, 1, 2],
        );
        let blocked = |blockers: &WorldBlockers| {
            blockers
                .point_overlaps([29.7, 41.], 0.05, false, 0, 0, |_| Ok(true))
                .map(|found| found.iter().any(|&(_, owner)| owner == 17))
        };
        for (level, expected) in [(0, true), (-1, false), (1, false)] {
            let mut spaces = LotShapeSpaces::read(&lot)?;
            // Its shape upstairs hangs over the left edge of the lot.
            let (mut upper, _) = spaces.geometry.extract(1).context("no shape")?;
            let shape = upper.shape_mut(1).unwrap();
            shape.level_offset = 1;
            let square = vec![[-0.5, 0.5], [0.4, 0.5], [0.4, 1.4], [-0.5, 1.4]];
            shape.groups[0] = oh_formats::lot_routing::ShapeGroup::new(vec![square]);
            let geometry_id = spaces.geometry.append(&upper) + 1;
            let entries = vec![oh_formats::lot_routing::LevelGeometryRef {
                geometry_id,
                metadata: 0,
            }];
            spaces.levels.push(super::super::shape_spaces::ShapeSpace {
                floor: 1,
                entries,
                candidates: Vec::new(),
            });
            let spaces = HashMap::from([(5, spaces)]);
            let object = Placed {
                guid: 17,
                group: 5,
                kind: ShapeOwner::Object,
                level,
            };
            let (blockers, world_shapes, footings) = read(
                &package,
                &[lot.placement()],
                &spaces,
                &[object],
                [0., 0., 64., 64.],
                [64; 2],
            )?;
            assert_eq!(blocked(&blockers), Ok(expected), "{level}");

            let mut routing = SavedWorldRouting::shoreline_fixture()?;
            routing.blockers = blockers;
            routing.world_shapes = world_shapes;
            routing.footings = footings;
            routing.shape_spaces = spaces;
            routing.invalidate_world_owner(17);
            assert!(routing.refresh_world_owner(17));
            // The upper shape of an object in the basement is on the base.
            assert_eq!(blocked(&routing.blockers), Ok(level == -1), "{level}");
        }
        Ok(())
    }

    /// Only the lowest level of a lot has its shapes in the world outside it.
    #[test]
    #[cfg(native_stubs)]
    fn an_unregistered_owner_upstairs_leaves_the_world_below_open() -> Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        let mut known = |lot: Option<u64>, floors: Option<[i32; 2]>| {
            let reach = super::super::Reach {
                center: [1., 1.],
                floors,
                lot: 1.,
                world: 2.,
            };
            routing.suspend_created(99, lot, Some(reach));
            routing
                .blockers
                .point_overlaps([1., 1.], 0.5, false, 0, 0, |_| Ok(true))
                .is_ok()
        };
        assert!(!known(Some(5), Some([0, 0])));
        assert!(known(Some(5), Some([1, 1])));
        assert!(!known(Some(5), Some([0, 1])), "one shape is on the base");
        assert!(known(Some(5), Some([1, 2])));
        assert!(!known(Some(5), None), "it may be on the base");
        assert!(!known(None, Some([1, 1])), "the base is not known");
        assert!(!known(Some(6), Some([1, 1])), "the base is not known");
        Ok(())
    }

    /// The original sends out each shape by the floor of the shape, not of
    /// its object.
    #[test]
    #[cfg(native_stubs)]
    fn the_world_sees_the_shape_on_the_base_level_whatever_floor_its_owner_is_on() -> Result<()> {
        use crate::saved_world_routing::FirstShape;

        // World outlines on the lot from [30, 40] to [32, 42].
        let square = |x: f32| vec![vec![[x, 40.5], [x + 0.9, 40.5], [x + 0.9, 41.4], [x, 41.4]]];
        let shape = |level_offset, x| {
            let mut first = FirstShape {
                outlines: Default::default(),
                level_offset,
                selector: 0,
                options: 0,
                owner_kind: ShapeOwner::Object,
                water: None,
            };
            first.outlines[0] = square(x);
            first
        };
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        for floor in [-1, 1, 2] {
            routing.add_floor(5, floor);
        }
        let blocked = |routing: &SavedWorldRouting| {
            [32.3, 29.7].map(|x| {
                routing
                    .blockers
                    .point_overlaps([x, 41.], 0.05, false, 0, 0, |_| Ok(true))
                    .map(|found| found.iter().any(|&(_, owner)| owner == 99))
            })
        };
        // Over the right edge on the owner's floor, over the left one above it.
        let both = || vec![shape(0, 31.5), shape(1, 29.5)];
        for (level, expected) in [
            (0, [true, false]),
            (-1, [false, true]),
            (1, [false, false]),
            (0, [true, false]),
        ] {
            let done = routing.register_created(99, (5, level), both());
            assert!(done.is_ok(), "{level}");
            assert_eq!(blocked(&routing), expected.map(Ok), "{level}");
            // Every shape moves along to its new floor.
            let entries = routing.settled()[&99].entries.iter();
            let on: HashSet<_> = entries.map(|(floor, _)| *floor).collect();
            assert_eq!(on, [level, level + 1].into(), "{level}");
        }
        for level in [-1, 0] {
            let done = routing.register_created(99, (5, level), both());
            assert!(done.is_ok(), "{level}");
            routing.withdraw_created(99);
            assert_eq!(blocked(&routing), [Ok(false); 2], "{level}");
            assert!(!routing.settled().contains_key(&99));
        }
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
        let (world, owners, footings) = read(
            &package,
            &lots,
            &spaces,
            &saved
                .objects
                .iter()
                .filter_map(Placed::new)
                .collect::<Vec<_>>(),
            [0., 0., 2048., 2048.],
            [2048; 2],
        )?;
        assert_eq!(lots.len(), 84);
        let count = |keep: &dyn Fn(u64, &OwnerShapes) -> bool| -> usize {
            let kept = owners.iter().filter(|(&owner, shapes)| keep(owner, shapes));
            kept.map(|(_, shapes)| shapes.indices.len()).sum()
        };
        // Those that the world registers at load, and all known ones.
        let managers: HashMap<_, _> = saved.objects.iter().map(|o| (o.guid, o.group_id)).collect();
        let at_load = |owner: u64, shapes: &OwnerShapes| {
            managers[&owner] == shapes.lot && shapes.level == footings[&shapes.lot].base
        };
        assert_eq!(count(&at_load), 2959);
        assert_eq!(count(&|_, _| true), 8022);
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
            .filter(|(&guid, source)| {
                source.lot == id
                    && at_load(guid, source)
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
        routing.footings = footings;
        let cells = 512 * 512;
        routing.grid.width = 512;
        routing.grid.height = 512;
        routing.grid.cells = vec![[1, 0]; cells];
        routing.grid.layers = std::array::from_fn(|_| vec![1; cells]);
        routing.grid.classes = std::array::from_fn(|_| vec![0; cells]);
        let floor = |current: &Vec<_>| crate::saved_world_routing::FloorAreas {
            level: 0,
            areas: original.clone(),
            current: current.clone(),
        };
        assert!(routing.replace_owner_outline(guid, &[floor(&moved)]));
        assert!(routing.blockers.outlines_for(Some(guid)).next().is_some());
        let marks = routing.grid.marks[&(id, guid)].clone();
        assert!(!marks.is_empty());
        assert!(marks.iter().all(|&i| routing.grid.classes[0][i] == 1));
        routing.restore_saved_shapes(guid);
        assert!(routing.blockers.outlines_for(Some(guid)).next().is_none());
        assert!(!routing.grid.marks.contains_key(&(id, guid)));
        assert!(marks.iter().all(|&i| routing.grid.classes[0][i] == 0));
        assert!(routing.replace_owner_outline(guid, &[floor(&moved)]));
        assert!(routing.remove_owner_shapes(guid));
        assert!(routing.blockers.outlines_for(Some(guid)).next().is_none());
        assert!(!routing.grid.marks.contains_key(&(id, guid)));
        Ok(())
    }
}
