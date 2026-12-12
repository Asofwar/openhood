//! The search world over OpenHood's saved world: native objects, saved lots
//! and the world water. Implements [`RadialWorld`] and [`SearchWorld`].
//!
//! The radial queries cannot fail by signature, so a query that would need
//! data OpenHood does not model records the failure and answers a neutral
//! value; [`SearchWorld::world_failure`] then turns the whole search into
//! [`Unsupported`]. The parts that belong to the candidate test (`0x759B20`),
//! the goal filter and the planner answer [`Unsupported`] until they are
//! ported. The Russian specification is the "Мир поиска" section of
//! `docs/scriptcore/RouteSearch.md`.

use std::cell::Cell;

use oh_dbpf::{Package, Tgi};
use oh_formats::types;
use oh_world::native_objects::{NativeGroupFrame, NativeObjects};

use super::{
    goal_lot::LotGoalPoints,
    point::RoutePoint,
    radial::{CandidateCheck, LotProbe, RadialWorld},
    world_lot::LotView,
    world_lot_goals,
    world_portals::{LotPortalWorld, LotPortals},
    world_space, FilteredGoals, SearchWorld,
};
use crate::route_plan::{GoalCandidate, PathPlan, SearchRequest, Unsupported};

/// `0x1078624`: the world water height without a water object.
const NO_WATER_HEIGHT: f32 = -100.0;

/// Ground height of `0xC6A250(x, z, 0, 1, 0, 0, 0, 0, 1)`: the floor of the
/// lot under the point, else the terrain; `None` where OpenHood cannot give it.
pub(crate) type GroundHeight<'a> = &'a dyn Fn(f32, f32) -> Option<f32>;

/// World rotation quaternion and position of a Transform.
type Pose = ([f32; 4], [f32; 4]);

/// The saved world as the route search sees it.
pub(crate) struct SavedSearchWorld<'a> {
    objects: &'a NativeObjects,
    lots: Vec<LotView>,
    /// The saved portal tables of the lots that have readable ones.
    portals: Vec<(u64, LotPortals)>,
    /// World water `+0x60`, field `+0x14`.
    sea_level: Option<f32>,
    ground: GroundHeight<'a>,
    failed: Cell<bool>,
}

impl<'a> SavedSearchWorld<'a> {
    /// The world of the active save: its native objects, the saved lots in
    /// `lot_ids` read from `package`, the sea level and the ground height.
    /// `None` when a lot description cannot be read, since every lot
    /// lookup would then be uncertain.
    pub(crate) fn new(
        objects: &'a NativeObjects,
        package: &Package,
        lot_ids: impl IntoIterator<Item = u64>,
        sea_level: Option<f32>,
        ground: GroundHeight<'a>,
    ) -> Option<Self> {
        let lots = lot_ids
            .into_iter()
            .map(|id| LotView::read(package, id))
            .collect::<Option<Vec<_>>>()?;
        let portals = lots
            .iter()
            .filter_map(|lot| {
                let key = Tgi {
                    type_id: types::LOT_LOCATION,
                    group: 0,
                    instance: lot.id,
                };
                let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
                let bytes = package.read(entry).ok()?;
                Some((lot.id, LotPortals::read(&bytes, lot.special)?))
            })
            .collect();
        Some(Self {
            objects,
            lots,
            portals,
            sea_level,
            ground,
            failed: Cell::new(false),
        })
    }

    /// The world of a mounted reader: its objects, its routing lots and sea
    /// level, and the reader's ground height.
    #[cfg(native_stubs)]
    pub(crate) fn from_routing(
        objects: &'a NativeObjects,
        package: &Package,
        routing: &crate::saved_world_routing::SavedWorldRouting,
        ground: GroundHeight<'a>,
    ) -> Option<Self> {
        Self::new(
            objects,
            package,
            routing.lots.iter().map(|lot| lot.id()),
            routing.sea_level,
            ground,
        )
    }

    /// The planner's portal tables of a lot (`LotRouting+0x90`) for a plan
    /// with `path_type`; `None` when the lot has no readable LOT_LOCATION.
    /// Failures of the tables land in [`SearchWorld::world_failure`].
    pub(crate) fn lot_portals(
        &self,
        lot: u64,
        path_type: Option<u32>,
    ) -> Option<LotPortalWorld<'_>> {
        let (_, lot) = self.portals.iter().find(|(id, _)| *id == lot)?;
        Some(LotPortalWorld {
            lot,
            path_type,
            failed: &self.failed,
        })
    }

    /// [`world_space::point_class`] on a lot's tables; unsupported for a
    /// lot without readable tables.
    pub(crate) fn point_class(
        &self,
        lot: u64,
        x: f32,
        z: f32,
        level: i32,
    ) -> Result<Option<i8>, Unsupported> {
        let (_, portals) = self
            .portals
            .iter()
            .find(|(id, _)| *id == lot)
            .ok_or(Unsupported)?;
        world_space::point_class(portals, x, z, level)
    }

    fn fail<T>(&self, value: T) -> T {
        self.failed.set(true);
        value
    }

    fn settle<T>(&self, result: Result<T, Unsupported>, value: T) -> T {
        result.unwrap_or_else(|Unsupported| self.fail(value))
    }

    fn lot(&self, id: u64) -> Option<&LotView> {
        self.lots.iter().find(|lot| lot.id == id)
    }

    /// `0xC68990`: the first lot of the point's grid bucket whose closed
    /// bounds hold it. OpenHood does not keep the bucket order, so a point
    /// on two lots is unsupported.
    fn lot_containing(&self, x: f32, z: f32) -> Result<Option<&LotView>, Unsupported> {
        let mut found = None;
        for lot in &self.lots {
            if lot.contains(lot.local([x, 0.0, z])) && found.replace(lot).is_some() {
                return Err(Unsupported);
            }
        }
        Ok(found)
    }

    /// `0x74BE50`: the level of the lot under the point, 0 off every lot.
    fn level_of_point(&self, position: [f32; 3]) -> Result<i32, Unsupported> {
        match self.lot_containing(position[0], position[2])? {
            Some(lot) => lot.point_level(position),
            None => Ok(0),
        }
    }

    /// `0x74BF10`/`0x74BFB0` for an existing object: the Location level
    /// (`0x11ECF08`, `+0x18`, `INT_MAX` read as 0), else the level under the
    /// Transform position, else 0.
    fn level_of_object(&self, object: u64) -> Result<i32, Unsupported> {
        let state = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
            .ok_or(Unsupported)?;
        if let Some(location) = state.location {
            return Ok(if location.level == i32::MAX {
                0
            } else {
                location.level
            });
        }
        match self.transform(object)? {
            Some((_, position)) => self.level_of_point([position[0], position[1], position[2]]),
            None => Ok(0),
        }
    }

    /// `0x935770(0x11E9158)` and `0x958EE0`: the world rotation and position
    /// of the object's Transform, `None` without one. A detached Transform
    /// reports its stored quaternion and position; an attached one composes
    /// with its parent, which OpenHood does not reproduce, and a placement
    /// whose group was moved is not reproduced either.
    fn transform(&self, object: u64) -> Result<Option<Pose>, Unsupported> {
        let Some(state) = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
        else {
            return Ok(None);
        };
        let Some(transform) = state.transform else {
            return Ok(None);
        };
        let saved_frame = NativeGroupFrame {
            origin: state.group_origin,
            heading: state.group_heading,
        };
        if transform.parent.is_some() || state.destination_frame != Some(saved_frame) {
            return Err(Unsupported);
        }
        let [x, y, z] = transform.position;
        Ok(Some((transform.rotation, [x, y, z, 0.0])))
    }
}

impl RadialWorld for SavedSearchWorld<'_> {
    fn object_transform(&self, object: u64) -> Option<([f32; 4], [f32; 4])> {
        let result = self.transform(object);
        self.settle(result, None)
    }

    fn object_exists(&self, object: u64) -> bool {
        self.objects.handle_for_guid(object).is_some()
    }

    fn object_level(&self, object: u64) -> i32 {
        let result = self.level_of_object(object);
        self.settle(result, 0)
    }

    fn point_level(&self, position: [f32; 4]) -> i32 {
        let result = self.level_of_point([position[0], position[1], position[2]]);
        self.settle(result, 0)
    }

    fn lot_at(&self, x: f32, z: f32) -> Option<u64> {
        let result = self.lot_containing(x, z).map(|lot| lot.map(|lot| lot.id));
        self.settle(result, None)
    }

    fn lot_probe(&self, lot: u64, position: [f32; 4]) -> LotProbe {
        let probe = || -> Result<LotProbe, Unsupported> {
            let view = self.lot(lot).ok_or(Unsupported)?;
            let point = view.local([position[0], position[1], position[2]]);
            // `0xADD7A0`: the nearest level with the floor test.
            let level = view.nearest_level(point, true)?;
            Ok(LotProbe {
                level,
                on_grid: view.basement_tile(level)?,
                level_above: view.in_pool(point, level)?,
                special_kind: view.special,
            })
        };
        let result = probe();
        self.settle(result, LotProbe::default())
    }

    /// `0x829470`: without the second flag `0xC6A250(x, z, level, 1, 0, 0,
    /// 0, 0, 1)`, which OpenHood answers on level 0 only; with it `0xC6A540`
    /// (lot floors with pools and fountains, bridge decks, the sea, world
    /// ponds), which is not ported.
    fn routing_height(&self, x: f32, z: f32, level: i32, _water: bool, objects: bool) -> f32 {
        if objects || level != 0 {
            return self.fail(0.0);
        }
        (self.ground)(x, z).unwrap_or_else(|| self.fail(0.0))
    }

    /// `0xC61670`.
    fn water_height(&self) -> f32 {
        self.sea_level.unwrap_or(NO_WATER_HEIGHT)
    }

    /// `0x759B20` belongs to the candidate filter port.
    fn check_candidate(&self, _: &RoutePoint, _: bool) -> Result<CandidateCheck, Unsupported> {
        Err(Unsupported)
    }
}

impl SearchWorld for SavedSearchWorld<'_> {
    /// `0x74BFB0`: a missing follower answers 0 like a null object.
    fn follower_level(&self, follower: u64) -> Result<i32, Unsupported> {
        if self.objects.handle_for_guid(follower).is_none() {
            return Ok(0);
        }
        self.level_of_object(follower)
    }

    fn filter_goals(
        &self,
        _: &SearchRequest<'_>,
        _: &[RoutePoint],
    ) -> Result<FilteredGoals, Unsupported> {
        Err(Unsupported)
    }

    fn plan(&self, _: &SearchRequest<'_>, _: &[GoalCandidate]) -> Result<PathPlan, Unsupported> {
        Err(Unsupported)
    }

    fn world_failure(&self) -> Result<(), Unsupported> {
        if self.failed.replace(false) {
            Err(Unsupported)
        } else {
            Ok(())
        }
    }

    fn lot_point_in_pool(&self, lot: u64, position: [f32; 4]) -> Result<bool, Unsupported> {
        self.lot(lot)
            .ok_or(Unsupported)?
            .point_in_pool([position[0], position[1], position[2]])
    }

    fn lot_is_special(&self, lot: u64) -> Result<bool, Unsupported> {
        Ok(self.lot(lot).ok_or(Unsupported)?.special)
    }

    fn ground_height(&self, x: f32, z: f32) -> Result<f32, Unsupported> {
        (self.ground)(x, z).ok_or(Unsupported)
    }

    /// `0xC62D40` finds no lot for an unknown id; for a saved lot the goal
    /// points need the lot's portal regions (`0x63D880`), which are not ported.
    /// `0x63D880`: a lot without a routing record has no points; a lot
    /// whose LOT_LOCATION OpenHood cannot read is unsupported.
    fn lot_goal_points(
        &self,
        lot: u64,
        on_land: bool,
    ) -> Result<Option<LotGoalPoints>, Unsupported> {
        let Some(view) = self.lot(lot) else {
            return Ok(None);
        };
        let (_, portals) = self
            .portals
            .iter()
            .find(|(id, _)| *id == lot)
            .ok_or(Unsupported)?;
        world_lot_goals::goal_points(portals, view.special, on_land)
    }

    /// `0x935770(0x11E9114)`: an object with a slot table has the component;
    /// for any other the component is unknown.
    fn has_slots(&self, object: u64) -> Result<bool, Unsupported> {
        let state = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
            .ok_or(Unsupported)?;
        if state.slot_resource.is_some() {
            Ok(true)
        } else {
            Err(Unsupported)
        }
    }
}

#[cfg(test)]
mod tests {
    use oh_world::native_objects::{NativeLocation, NativeObjectState, NativeTransform};

    use super::super::world_lot::tests::lot_package;
    use super::*;

    fn object(guid: u64, position: [f32; 3], level: Option<i32>) -> NativeObjectState {
        NativeObjectState {
            guid,
            group: 1,
            group_origin: [0.0; 3],
            group_heading: 0.0,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: Default::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: Some(NativeTransform {
                position,
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent: None,
            }),
            location: level.map(|level| NativeLocation {
                flags: 0,
                x: 0.0,
                z: 0.0,
                level,
            }),
        }
    }

    #[test]
    fn levels_come_from_locations_lots_and_the_terrain() {
        let objects = NativeObjects::from_saved([
            object(10, [1.0, 8.0, 1.0], None),
            object(11, [50.0, 0.0, 50.0], Some(i32::MAX)),
            object(12, [1.0, 5.0, 1.0], Some(-1)),
        ])
        .unwrap();
        let package = lot_package(0.0, [0, 0]);
        let ground = |_: f32, _: f32| Some(4.0);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &ground).unwrap();
        // Object 10 has no Location: the lot level under its position.
        assert_eq!(world.object_level(10), 1);
        assert_eq!(world.object_level(11), 0);
        assert_eq!(world.object_level(12), -1);
        assert_eq!(world.follower_level(99), Ok(0));
        assert_eq!(world.lot_at(1.0, 1.0), Some(0x77));
        assert_eq!(world.lot_at(3.0, 1.0), None);
        assert_eq!(world.point_level([30.0, 9.0, 30.0, 0.0]), 0);
        assert_eq!(world.water_height(), -100.0);
        assert_eq!(world.world_failure(), Ok(()));
        assert_eq!(
            world.object_transform(10),
            Some(([0.0, 0.0, 0.0, 1.0], [1.0, 8.0, 1.0, 0.0]))
        );
        assert_eq!(world.routing_height(9.0, 9.0, 0, true, false), 4.0);
        assert_eq!(world.world_failure(), Ok(()));
    }

    #[test]
    fn unmodeled_queries_fail_the_search_once() {
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [4, 0]);
        let ground = |_: f32, _: f32| None;
        let world = SavedSearchWorld::new(&objects, &package, [0x77], Some(2.0), &ground).unwrap();
        // A non-exterior room may be a pool, which OpenHood cannot tell.
        assert_eq!(world.point_level([0.5, 5.0, 0.5, 0.0]), 0);
        assert_eq!(world.world_failure(), Err(Unsupported));
        assert_eq!(world.world_failure(), Ok(()));
        // The routing surface with objects is not ported.
        world.routing_height(9.0, 9.0, 0, true, true);
        assert_eq!(world.world_failure(), Err(Unsupported));
        assert_eq!(world.water_height(), 2.0);
        assert_eq!(world.lot_goal_points(0x77, false), Err(Unsupported));
        assert_eq!(world.lot_goal_points(5, false), Ok(None));
        assert!(SavedSearchWorld::new(&objects, &package, [0x78], None, &ground).is_none());
    }
}
