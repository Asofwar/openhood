//! World pond natives over the mounted save.

use std::collections::BTreeSet;

use oh_dbpf::Package;
use oh_formats::world_pond::WorldPond;

use super::{manager_for_position, record_unimplemented, READERS};
use crate::pond_water::{self, WaterWorld};
use crate::saved_world_routing::SavedWorldRouting;

/// The saved world as the water queries see it.
pub(crate) struct SavedWater<'a> {
    pub(crate) global: u64,
    pub(crate) lots: &'a BTreeSet<u64>,
    pub(crate) routing: &'a SavedWorldRouting,
    pub(crate) package: Option<&'a Package>,
}

impl WaterWorld for SavedWater<'_> {
    fn ponds(&self) -> &[WorldPond] {
        &self.routing.ponds
    }

    fn sea_level(&self) -> Option<f32> {
        self.routing.sea_level
    }

    fn ground(&self, [x, z]: [f32; 2]) -> Option<f32> {
        let lot = manager_for_position(self.global, self.lots, Some(self.routing), 0, [x, 0., z])
            .filter(|&lot| lot != self.global);
        if let (Some(lot), Some(package)) = (lot, self.package) {
            if let Ok(ground) = crate::save_handles::lot_ground(package, lot, [x, z]) {
                return Some(ground);
            }
        }
        self.routing.heightmap.sample_height(x, z)
    }

    fn under_bridge(&self, _: [f32; 2]) -> bool {
        // Road bridges come from the world road network, which is not read yet.
        false
    }
}

/// Runs a query against the mounted save's water.
fn with_water<T>(query: impl FnOnce(&SavedWater<'_>) -> T) -> Option<T> {
    let package = crate::save_resource_scope::active_package().ok()?;
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let water = SavedWater {
        global: reader.global_object_group,
        lots: &reader.lot_ids,
        routing: reader.routing.as_ref()?,
        package: package.as_deref(),
    };
    Some(query(&water))
}

/// `World_GetNumPonds`: the world's pond count for lot id 0.
pub(crate) fn pond_count(lot: u64) -> u32 {
    if lot != 0 {
        record_unimplemented("World_GetNumPonds");
        return 0;
    }
    with_water(|water| water.ponds().len() as u32).unwrap_or(0)
}

/// `World_GetPondAtPoint`: for lot id 0 the world pond under the point as
/// its index plus one, bridges left out; 0 where there is none.
pub(crate) fn pond_at_point(lot: u64, [x, _, z]: [f32; 3]) -> u32 {
    if lot != 0 {
        record_unimplemented("World_GetPondAtPoint");
        return 0;
    }
    with_water(|water| pond_water::pond_at(water, [x, z], true))
        .flatten()
        .map_or(0, |pond| pond as u32 + 1)
}

/// `World_GetPondLevelImpl`: the level of the world pond under the point,
/// bridges left out; -100 and `false` where there is none.
///
/// # Safety
///
/// A non-null `level` must be the writable float supplied by Mono.
#[allow(unsafe_code)]
pub(crate) unsafe fn pond_level(x: f32, z: f32, level: *mut core::ffi::c_void) -> i8 {
    let found = with_water(|water| pond_water::pond_level(water, [x, z])).flatten();
    if !level.is_null() {
        let value = found.unwrap_or(pond_water::NO_WATER);
        unsafe { level.cast::<f32>().write_unaligned(value) };
    }
    i8::from(found.is_some())
}
