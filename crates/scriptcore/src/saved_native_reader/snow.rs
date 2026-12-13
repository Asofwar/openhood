//! `World_HasAnySnowAtPoint` over the mounted save.

use super::{manager_for_position, ponds::SavedWater, record_unimplemented, Reader, READERS};
use crate::weather::index;

/// Radius of the snow-free circle around a lot's greenhouse.
pub(super) const GREENHOUSE_RADIUS: f32 = 23.;
/// Snow amounts at or below this leave the ground bare.
const SNOW_EPSILON: f32 = 1.2e-7;
/// Frost above this counts as snow cover.
const FROST_THRESHOLD: f32 = 0.5;

/// The weather leaves snow or frost on the ground at all.
fn snowy() -> bool {
    let values = crate::weather::with(|settings| settings.values());
    let terrain = values[index::WEATHER_TERRAIN] as u16;
    matches!(terrain, 1 | 2)
        && (values[index::SNOW].abs() > SNOW_EPSILON || values[index::FROST] > FROST_THRESHOLD)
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
