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
pub(crate) const GREENHOUSE_RADIUS: f32 = 23.;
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

pub(super) use super::roof_above::greenhouse_center;

pub(super) fn in_greenhouse(reader: &Reader, lot: u64, [x, _, z]: [f32; 3]) -> bool {
    greenhouse_center(reader, lot).is_some_and(|[cx, _, cz]| {
        (x - cx).powi(2) + (z - cz).powi(2) < GREENHOUSE_RADIUS * GREENHOUSE_RADIUS
    })
}

/// Whether snow can lie at a world point. On a lot the greenhouse circle and
/// the lot's shelter decide; off lots roads always hold snow, then ground within
/// a metre of the sea and world ponds (bridges left out) hold none.
fn holds_snow(
    reader: &Reader,
    package: Option<std::sync::Arc<oh_dbpf::Package>>,
    position: [f32; 3],
) -> Option<bool> {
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
        return crate::save_handles::snow_on_lot(package?, lot, position, routing.sea_level).ok();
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
}

/// The renderer draws snow flat. Turn this on together with raised snow, or
/// prints hang above the ground that is drawn.
#[cfg(native_stubs)]
const RAISED_SNOW: bool = false;

/// Depth of the snow for a snow setting: none up to a half, then to 0.175.
#[cfg(native_stubs)]
fn depth_of(snow: f32) -> f32 {
    (2. * snow - 1.).clamp(0., 1.) * 0.175
}

/// Depth of the snow at a world point.
#[cfg(native_stubs)]
pub(super) fn depth(
    reader: &Reader,
    package: Option<std::sync::Arc<oh_dbpf::Package>>,
    position: [f32; 3],
) -> Option<f32> {
    let depth = crate::weather::with(|settings| depth_of(settings.values()[index::SNOW]));
    if depth == 0. || !snowy() || !holds_snow(reader, package, position)? {
        return Some(0.);
    }
    Some(depth)
}

/// How far the snow is drawn above the ground at a world point.
#[cfg(native_stubs)]
pub(super) fn drawn_depth(
    reader: &Reader,
    package: Option<std::sync::Arc<oh_dbpf::Package>>,
    position: [f32; 3],
) -> Option<f32> {
    if RAISED_SNOW {
        depth(reader, package, position)
    } else {
        Some(0.)
    }
}

/// `World_HasAnySnowAtPoint`: whether snow lies at a world point. Without
/// snowy weather nowhere.
pub(crate) fn has_any_snow(position: [f32; 3]) -> i8 {
    match lies_at(position) {
        Some(snow) => i8::from(snow),
        None => {
            record_unimplemented("World_HasAnySnowAtPoint");
            0
        }
    }
}

/// `None` when the place cannot be judged.
pub(super) fn lies_at(position: [f32; 3]) -> Option<bool> {
    if !snowy() {
        return Some(false);
    }
    let classify = || -> Option<bool> {
        let package = crate::save_resource_scope::active_package().ok()?;
        let readers = READERS.lock().ok()?;
        holds_snow(readers.active.as_ref()?, package, position)
    };
    classify()
}

#[cfg(all(test, native_stubs))]
mod tests {
    #[test]
    fn snow_gets_deep_above_half_of_its_setting() {
        let depths = [-1., 0., 0.5, 0.75, 1., 2.].map(super::depth_of);
        assert_eq!(depths, [0., 0., 0., 0.0875, 0.175, 0.175]);
    }
}
