//! ScriptCore queries backed by the same ordered lot views as the planner.

use crate::{
    route_plan::Unsupported,
    route_search::{world::SavedSearchWorld, world_lot::LotView},
    saved_camera::WallCutawayFocus,
};

pub(crate) mod pools;
#[cfg(native_stubs)]
pub(crate) mod tiles;

#[cfg(native_stubs)]
pub(super) fn with_world<T>(
    reader: &super::Reader,
    package: Option<&oh_dbpf::Package>,
    query: impl FnOnce(&SavedSearchWorld<'_>) -> Result<T, Unsupported>,
) -> Result<T, Unsupported> {
    let package = package.ok_or(Unsupported)?;
    let ground = |x, z| super::ground_height(reader, package, x, z);
    let world = SavedSearchWorld::for_lot_queries(reader, package, &reader.routes.cache, &ground)
        .ok_or(Unsupported)?;
    query(&world)
}

/// The level nearest to a world point on this lot. Beside the lot the levels
/// lie over the world terrain.
#[cfg(native_stubs)]
pub(super) fn nearest_level(
    reader: &super::Reader,
    package: &oh_dbpf::Package,
    lot: &LotView,
    position: [f32; 3],
) -> Result<i32, Unsupported> {
    let point = lot.local(position);
    if lot.contains(point) {
        return lot.nearest_level(point, false);
    }
    with_world(reader, Some(package), |world| {
        let [x, _, z] = position;
        let ground = world.ground_sample([x, z], 0, false, false, false)?;
        lot.nearest_level_over_terrain(point, ground)
    })
}

#[cfg(native_stubs)]
fn lot_query<T: Default>(
    id: u64,
    entry: &'static str,
    query: impl FnOnce(&SavedSearchWorld<'_>, &LotView) -> Result<T, Unsupported>,
) -> T {
    let read = || {
        let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
        let readers = super::READERS.lock().map_err(|_| Unsupported)?;
        let Some(reader) = readers.active.as_ref().filter(|r| r.lot_ids.contains(&id)) else {
            return Ok(T::default());
        };
        with_world(reader, package.as_deref(), |world| {
            query(world, world.lot(id).ok_or(Unsupported)?)
        })
    };
    read().unwrap_or_else(|_| {
        super::record_unimplemented(entry);
        T::default()
    })
}

#[cfg(native_stubs)]
pub(crate) fn nearest_swim(start: [f32; 3]) -> Option<[[f32; 3]; 2]> {
    query_world("World_GetNearestSwimmingPoint", |reader, world| {
        world.nearest_swim(start, &reader.discovery)
    })
}

fn interior_point(world: &SavedSearchWorld<'_>, lot: &LotView) -> Result<[f32; 3], Unsupported> {
    let [a, b, c, d] = lot.corners();
    // Average the stored corners in reverse boundary order before sampling
    // level zero. The corner heights themselves do not enter the average.
    let [x, z] = [0, 1].map(|i| (d[i] + c[i] + b[i] + a[i]) * 0.25);
    Ok([x, world.floor_height_at(x, z, 0, false)?, z])
}

#[cfg(native_stubs)]
pub(crate) fn nearby_swim([x, _, z]: [f32; 3], distance: f32, minimum: f32) -> Option<[f32; 3]> {
    query_world("World_FindNearbyPointToSwimTo", |_, world| {
        world.nearby_swim([x, z], distance, minimum)
    })
}

#[cfg(native_stubs)]
fn query_world<T: Default>(
    name: &'static str,
    query: impl FnOnce(&super::Reader, &SavedSearchWorld<'_>) -> Result<T, Unsupported>,
) -> T {
    let read = || {
        let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
        let readers = super::READERS.lock().map_err(|_| Unsupported)?;
        let Some(reader) = readers.active.as_ref() else {
            return Ok(T::default());
        };
        with_world(reader, package.as_deref(), |world| query(reader, world))
    };
    read().unwrap_or_else(|_| {
        super::record_unimplemented(name);
        T::default()
    })
}

#[cfg(native_stubs)]
pub(crate) fn near_shore(id: u64, to: [f32; 3]) -> bool {
    query_world("World_IsSimNearShoreline", |reader, world| {
        let Some(pose) = reader.world.current_rigid_transform(id) else {
            return Ok(false);
        };
        world.near_shore(pose.position, to, super::steering_flags(id)?)
    })
}

#[cfg(native_stubs)]
pub(crate) fn on_hill(id: u64) -> bool {
    use super::{offscreen_road::slope, placement::mounted};
    query_world("World_IsSimOnHill", |reader, world| {
        let Some(subject) = reader
            .world
            .handle_for_guid(id)
            .and_then(|h| reader.world.get(h))
        else {
            return Ok(false);
        };
        let Some(pose) = reader.world.current_rigid_transform(id) else {
            return Ok(false);
        };
        // This query uses the model rectangle even for sims which would
        // be exempt from slope checks during object placement.
        let bounds = mounted::model_bounds(reader, subject)?;
        slope::flat(
            pose.position,
            pose.rotation,
            bounds,
            slope::mounted_limit()?,
            |p| world.ground_sample(p, 0, true, false, false),
        )
        .map(|flat| !flat)
    })
}

#[cfg(native_stubs)]
pub(crate) fn sim_routable(x: f32, z: f32) -> bool {
    routable(x, z, true)
}

#[cfg(native_stubs)]
pub(crate) fn camera_routable(x: f32, z: f32) -> bool {
    routable(x, z, false)
}

#[cfg(native_stubs)]
fn routable(x: f32, z: f32, sim: bool) -> bool {
    let read = || {
        let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
        let readers = super::READERS.lock().map_err(|_| Unsupported)?;
        let Some(reader) = readers.active.as_ref() else {
            return Ok(false);
        };
        let routing = reader.routing.as_ref().ok_or(Unsupported)?;
        let [left, near, right, far] = routing.extents.ok_or(Unsupported)?;
        let far = if sim && crate::resources::installed_product_flags() & 0x40000 != 0 {
            far + 2048.
        } else {
            far
        };
        if !(left..right).contains(&x) || !(near..far).contains(&z) {
            return Ok(false);
        }
        // The mask uses absolute cell indices. Out-of-mask points are allowed
        // inside the world, even when the world starts at a negative coordinate.
        if x < 0.
            || z < 0.
            || routing
                .bounds
                .value([x.floor() as usize, z.floor() as usize])
                .map_or(true, |mark| mark < if sim { 128 } else { 255 })
        {
            return Ok(true);
        }
        with_world(reader, package.as_deref(), |world| {
            Ok(world.lot_containing(x, z)?.is_some())
        })
    };
    read().unwrap_or_else(|_| {
        super::record_unimplemented(if sim {
            "World_IsSimRoutableImpl"
        } else {
            "World_IsCameraRoutableImpl"
        });
        false
    })
}

#[cfg(native_stubs)]
pub(crate) fn level_height(x: f32, z: f32, level: i32) -> f32 {
    let read = || {
        let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
        let readers = super::READERS.lock().map_err(|_| Unsupported)?;
        let Some(reader) = readers.active.as_ref() else {
            return Ok(0.);
        };
        with_world(reader, package.as_deref(), |world| {
            world.floor_height_at(x, z, level, false)
        })
    };
    read().unwrap_or_else(|_| {
        super::record_unimplemented("World_GetLevelHeightImpl");
        super::OUTSIDE_WORLD_HEIGHT
    })
}

#[cfg(native_stubs)]
pub(crate) fn point_inside(id: u64) -> [f32; 3] {
    lot_query(id, "World_LotGetPtInsideImpl", interior_point)
}

#[cfg(native_stubs)]
pub(crate) fn is_deck(id: u64, point: [f32; 2], level: i32) -> bool {
    lot_query(id, "World_IsDeckFoundationAtLotLocImpl", |_, lot| {
        lot.is_deck(point, level)
    })
}

fn outside_focus(world: [f32; 3]) -> WallCutawayFocus {
    WallCutawayFocus {
        world,
        lot: 0,
        local: [-1.; 2],
        level: 0,
    }
}

fn wall_focus(
    world: &SavedSearchWorld<'_>,
    point: [f32; 3],
) -> Result<WallCutawayFocus, Unsupported> {
    let Some(lot) = world.lot_containing(point[0], point[2])? else {
        return Ok(outside_focus(point));
    };
    let local = lot.local(point);
    Ok(WallCutawayFocus {
        world: point,
        lot: lot.id,
        local: [local.x, local.z],
        level: lot.floor_level(local)?,
    })
}

fn update_focus(
    current: Option<WallCutawayFocus>,
    point: [f32; 3],
    resolve: impl FnOnce() -> Result<WallCutawayFocus, Unsupported>,
) -> Result<WallCutawayFocus, Unsupported> {
    match current {
        Some(focus) if focus.world == point => Ok(focus),
        _ => resolve(),
    }
}

#[cfg(native_stubs)]
pub(crate) fn set_wall_focus(point: [f32; 3]) {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let Ok(mut readers) = super::READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    match update_focus(reader.wall_focus, point, || {
        with_world(reader, package.as_deref(), |world| wall_focus(world, point))
    }) {
        Ok(focus) => reader.wall_focus = Some(focus),
        Err(Unsupported) => {
            reader.wall_focus = None;
            super::record_unimplemented_in(reader, "World_SetWallCutawayFocusPosImpl");
        }
    }
}

#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_get_wall_cutaway_focus_v1() -> WallCutawayFocus {
    super::READERS
        .lock()
        .ok()
        .and_then(|readers| readers.active.as_ref()?.wall_focus)
        .unwrap_or_else(|| outside_focus([0.; 3]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::world_lot::tests::lot_package;
    use oh_world::native_objects::NativeObjects;

    #[cfg(native_stubs)]
    fn routing_with_lot() -> anyhow::Result<crate::saved_world_routing::SavedWorldRouting> {
        use crate::{
            route_search::{geometry::tests::Fixture, height::terrain::Terrain},
            saved_native_reader::routes::direct_test::flat_ground,
            saved_world_routing::routing_fixture,
        };

        let mut routing = routing_fixture(0, false);
        let mut location = Fixture::on_floor(0).bytes();
        // Match the lot id in the synthetic height package.
        location[20..28].copy_from_slice(&0x77_u64.to_le_bytes());
        routing
            .lots
            .push(oh_formats::lot_routing::parse(&location)?.placement());
        let (ground, map) = flat_ground();
        routing.terrain = Terrain::read(&ground, &ground, &map)?;
        routing.heightmap = map;
        routing.extents = Some([0., 0., 16., 16.]);
        routing.sea_level = Some(99.);
        Ok(routing)
    }

    #[cfg(native_stubs)]
    #[test]
    fn camera_routability_uses_world_cells_and_closed_lot_edges() -> anyhow::Result<()> {
        use crate::{
            save_resource_scope::mount_saved_world,
            saved_native_reader::{SavedNativeReader, TEST_WORLD},
        };
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(!camera_routable(1., 1.));
        let _resources = mount_saved_world(lot_package(1.25, [0; 2]).into(), None, None)?;
        let mut routing = routing_with_lot()?;
        routing.extents = Some([-1., 0., 15., 16.]);
        let mut mask = vec![0, 3, 0xff, 0xa5];
        for word in [16_u32, 16, 16, 16, 1, 4 + 1 + 3 + 256, 1] {
            mask.extend(word.to_le_bytes());
        }
        mask.extend([0; 4]);
        let mut cells = [0; 256];
        cells[16] = 255;
        cells[16 + 2] = 255;
        cells[16 + 3] = 128;
        cells[16 + 4] = 255;
        mask.extend(cells);
        routing.bounds = oh_formats::world_bounds::parse(&mask)?;
        let _reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            Some(routing),
        )?;
        assert!(camera_routable(-1., 1.));
        assert!(camera_routable(0., 0.));
        assert!(camera_routable(2., 1.));
        assert!(!camera_routable(2.01, 1.));
        assert!(camera_routable(3.99, 1.99));
        assert!(!sim_routable(3.99, 1.99));
        assert!(sim_routable(2., 1.));
        assert!(!sim_routable(2.01, 1.));
        assert!(!camera_routable(4., 1.));
        assert!(camera_routable(4., 2.));
        for (x, z) in [
            (-1.01, 1.),
            (15., 1.),
            (1., 16.),
            (1., -0.01),
            (f32::NAN, 1.),
            (1., f32::INFINITY),
        ] {
            assert!(!camera_routable(x, z));
        }
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn level_height_uses_the_signed_floor_then_bare_terrain() -> anyhow::Result<()> {
        use crate::{
            save_resource_scope::mount_saved_world,
            saved_native_reader::{SavedNativeReader, TEST_WORLD},
        };
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(level_height(1., 1., 1), 0.);

        let _resources = mount_saved_world(lot_package(1.25, [0; 2]).into(), None, None)?;
        let routing = routing_with_lot()?;
        let _reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            Some(routing),
        )?;

        for (level, height) in [(-1, 3.25), (0, 6.25), (1, 8.), (3, 14.)] {
            assert_eq!(level_height(1., 1., level), height, "level {level}");
        }
        assert_eq!(level_height(2.005, 1., 1), 8.);
        assert_eq!(level_height(2.02, 1., 1), 1.);
        assert_eq!(level_height(16., 1., 1), -100.);

        // A print lies on the floor of the storey it is made on.
        let readers = crate::saved_native_reader::READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        for (point, height) in [
            ([1., 6.3, 1.], 6.25),
            ([1., 8.1, 1.], 8.),
            ([3., 1., 1.], 1.),
        ] {
            let ground = crate::saved_native_reader::swarm::snow_ground(reader, point)?;
            assert_eq!(ground, height, "{point:?}");
        }
        Ok(())
    }

    #[test]
    fn wall_focus_caches_the_world_point_and_the_containing_lot_floor() {
        let package = lot_package(1.25, [0; 2]);
        let objects = NativeObjects::from_saved([]).unwrap();
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| None).unwrap();
        let point = [1., 7.95, 1.];
        let focus = update_focus(None, point, || wall_focus(&world, point)).unwrap();
        assert_eq!(
            focus,
            WallCutawayFocus {
                world: point,
                lot: 0x77,
                local: [1., 1.],
                level: 1,
            }
        );
        assert_eq!(
            update_focus(Some(focus), point, || panic!("duplicate focus")),
            Ok(focus)
        );
        let lower = [1., 7.90, 1.];
        let focus = update_focus(Some(focus), lower, || wall_focus(&world, lower)).unwrap();
        assert_eq!(focus.level, 0);
        let outside = [-1., 8., 1.];
        let focus = update_focus(Some(focus), outside, || wall_focus(&world, outside)).unwrap();
        assert_eq!(
            focus,
            WallCutawayFocus {
                world: outside,
                lot: 0,
                local: [-1., -1.],
                level: 0,
            }
        );
    }

    #[test]
    fn inside_point_uses_the_centre_floor_even_below_sea_level() {
        let package = lot_package(1.25, [0; 2]);
        let objects = NativeObjects::from_saved([]).unwrap();
        let world =
            SavedSearchWorld::new(&objects, &package, [0x77], Some(99.), &|_, _| None).unwrap();
        let lot = world.lot(0x77).unwrap();
        assert_eq!(interior_point(&world, lot), Ok([1., 6.25, 1.]));
        assert_eq!(lot.is_deck([1., 1.], 0), Ok(false));
    }
}
