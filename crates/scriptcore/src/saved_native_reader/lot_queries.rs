//! ScriptCore queries backed by the same ordered lot views as the planner.

use crate::{
    route_plan::Unsupported,
    route_search::{world::SavedSearchWorld, world_lot::LotView},
    saved_camera::WallCutawayFocus,
};

#[cfg(native_stubs)]
fn with_world<T>(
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

fn interior_point(world: &SavedSearchWorld<'_>, lot: &LotView) -> Result<[f32; 3], Unsupported> {
    let [a, b, c, d] = lot.corners();
    // Average the stored corners in reverse boundary order before sampling
    // level zero. The corner heights themselves do not enter the average.
    let [x, z] = [0, 1].map(|i| (d[i] + c[i] + b[i] + a[i]) * 0.25);
    Ok([x, world.floor_height_at(x, z, 0, false)?, z])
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
