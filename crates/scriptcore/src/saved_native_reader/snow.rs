//! Object snow gates and ground snow over the mounted save.

use super::{manager_for_position, ponds::SavedWater, record_unimplemented, Reader, READERS};
use crate::weather::index;

/// The getter tests capability even on a dry day. A missing VisualState
/// ends the chain with no exclusion. A restored object need not have had
/// its first SetObjectSnow call yet, so consult its OBJD as well.
pub(crate) fn object_allowed(owner: u64, script_only: bool) -> bool {
    let Ok(readers) = READERS.lock() else {
        return true;
    };
    let Some(reader) = readers.active.as_ref() else {
        return true;
    };
    allows(&reader.world, owner, script_only, |key| {
        crate::object_factory::saved_or_catalog(key)
            .ok()
            .flatten()
            .is_some_and(|data| oh_formats::objd::catalog_blocks_snow(&data).unwrap_or(false))
    })
}

pub(super) fn allows(
    world: &oh_world::native_objects::NativeObjects,
    mut owner: u64,
    script_only: bool,
    mut catalog_blocks: impl FnMut(oh_dbpf::Tgi) -> bool,
) -> bool {
    for _ in 0..world.len() {
        let Some(visual) = world.inventory_appearance(owner).and_then(|a| a.visual) else {
            break;
        };
        if script_only {
            return visual.inventory_flags() & (1 << 19) == 0;
        }
        if world.snow_blocked(owner) == Some(true) {
            return false;
        }
        let Some(object) = world.handle_for_guid(owner).and_then(|h| world.get(h)) else {
            break;
        };
        if object
            .catalog
            .filter(|k| k.type_id == oh_formats::types::OBJD)
            .is_some_and(&mut catalog_blocks)
        {
            return false;
        }
        let Some(parent) = object.transform.and_then(|pose| pose.parent) else {
            break;
        };
        owner = parent.guid;
    }
    true
}

/// Radius of the snow-free circle around a lot's greenhouse.
pub(super) const GREENHOUSE_RADIUS: f32 = 23.;
/// Snow amounts at or below this leave the ground bare.
const SNOW_EPSILON: f32 = 1.2e-7;
/// Frost above this counts as snow cover.
const FROST_THRESHOLD: f32 = 0.5;

/// One gate for point queries, object surfaces and the ground mask.
pub(super) fn snow_amount(values: &[f32; crate::weather::SETTINGS]) -> f32 {
    let terrain = values[index::WEATHER_TERRAIN] as u16;
    if !matches!(terrain, 1 | 2) {
        return 0.;
    }
    let frost = values[index::FROST];
    let snow = values[index::SNOW].abs();
    let amount = if frost > FROST_THRESHOLD {
        snow.max(frost)
    } else {
        snow
    };
    if amount > SNOW_EPSILON {
        amount.min(1.)
    } else {
        0.
    }
}

/// The weather leaves snow or frost on the ground at all.
fn snowy() -> bool {
    crate::weather::with(|settings| snow_amount(&settings.values()) > 0.)
}

/// The lot's greenhouse centre in world space. A lot keeps one circle,
/// around the greenhouse added to it last: saved objects join in save
/// order when the world loads, objects created since then after them in
/// the order they joined their lot.
pub(super) fn greenhouse_center(reader: &Reader, lot: u64) -> Option<[f32; 3]> {
    let mut last: Option<((u8, u64), u64)> = None;
    for (index, object) in reader.world.iter().enumerate() {
        let dynamic = reader.dynamic.get(&object.guid);
        let on_lot = match dynamic {
            Some(dynamic) => dynamic.manager == Some(lot),
            None => object.group == lot,
        };
        let Some(catalog) = object
            .catalog
            .filter(|catalog| on_lot && catalog.type_id == oh_formats::types::OBJD)
        else {
            continue;
        };
        let marked = crate::object_factory::saved_or_catalog(catalog)
            .ok()
            .flatten()
            .is_some_and(|bytes| {
                oh_formats::objd::catalog_marks_greenhouse(&bytes).unwrap_or(false)
            });
        let order = dynamic.map_or((0, index as u64), |dynamic| (1, dynamic.manager_order));
        if marked && !last.is_some_and(|(best, _)| order <= best) {
            last = Some((order, object.guid));
        }
    }
    last.and_then(|(_, guid)| reader.world.world_pose(guid))
        .map(|pose| pose.position)
}

fn in_greenhouse(reader: &Reader, lot: u64, [x, _, z]: [f32; 3]) -> bool {
    greenhouse_center(reader, lot).is_some_and(|[cx, _, cz]| {
        (x - cx).powi(2) + (z - cz).powi(2) < GREENHOUSE_RADIUS * GREENHOUSE_RADIUS
    })
}

/// `World_HasAnySnowAtPoint`: whether snow lies at a world point. Without
/// snowy weather nowhere. On a lot the greenhouse circle and the lot's
/// shelter decide; off lots roads always hold snow, then ground within a
/// metre of the sea and world ponds (bridges left out) hold none.
pub(crate) fn has_any_snow(position: [f32; 3]) -> i8 {
    if !snowy() {
        return 0;
    }
    let classify = || -> Option<bool> {
        let package = crate::save_resource_scope::active_package().ok()?;
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        let routing = reader.routing.as_ref()?;
        let lot = manager_for_position(
            reader.global_object_group,
            &reader.lot_ids,
            Some(routing),
            0,
            position,
        )?;
        if lot != reader.global_object_group {
            if in_greenhouse(reader, lot, position) {
                return Some(false);
            }
            return crate::save_handles::snow_on_lot(package?, lot, position, routing.sea_level)
                .ok();
        }
        let point = [position[0], position[2]];
        if routing
            .roads
            .as_ref()
            .is_some_and(|roads| roads.on_road(point))
        {
            return Some(true);
        }
        let terrain = routing
            .heightmap
            .sample_height(point[0], point[1])
            .unwrap_or(crate::pond_water::NO_WATER);
        let sea = routing.sea_level.unwrap_or(crate::pond_water::NO_WATER);
        if sea >= terrain - 1. {
            return Some(false);
        }
        let water = SavedWater {
            global: reader.global_object_group,
            lots: &reader.lot_ids,
            routing,
            package: package.as_deref(),
            objects: &reader.world,
            footprints: &reader.footprints,
        };
        Some(crate::pond_water::pond_at(&water, point, true).is_none())
    };
    match classify() {
        Some(snow) => i8::from(snow),
        None => {
            record_unimplemented("World_HasAnySnowAtPoint");
            0
        }
    }
}
