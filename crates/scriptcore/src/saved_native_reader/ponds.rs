//! World pond natives over the mounted save.

use std::{collections::BTreeSet, ffi::c_void};

use oh_dbpf::Package;
use oh_formats::world_pond::WorldPond;

use super::{manager_for_position, READERS};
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

/// A saved lot that the mounted save knows, with its package.
fn with_lot<T>(lot: u64, query: impl FnOnce(&Package) -> Option<T>) -> Option<T> {
    let package = crate::save_resource_scope::active_package().ok()??;
    let known = READERS
        .lock()
        .ok()?
        .active
        .as_ref()
        .is_some_and(|reader| reader.lot_ids.contains(&lot));
    known.then(|| query(&package)).flatten()
}

/// The ponds of a known lot, in file order; empty when it has none.
fn lot_ponds(lot: u64) -> Option<Vec<oh_formats::lot::ponds::LotPond>> {
    with_lot(lot, |package| {
        crate::save_handles::lot_ponds(package, lot)
            .ok()
            .map(Option::unwrap_or_default)
    })
}

/// `World_GetNumPonds`: the world's pond count for lot id 0, otherwise the
/// lot's record count; 0 for an unknown lot.
pub(crate) fn pond_count(lot: u64) -> u32 {
    if lot == 0 {
        return with_water(|water| water.ponds().len() as u32).unwrap_or(0);
    }
    lot_ponds(lot).map_or(0, |ponds| ponds.len() as u32)
}

/// `World_GetPondAtPoint`: for lot id 0 the world pond under the point as
/// its index plus one, bridges left out; for a lot the pond id at the
/// nearest lattice vertex. 0 where there is none.
pub(crate) fn pond_at_point(lot: u64, [x, _, z]: [f32; 3]) -> u32 {
    if lot == 0 {
        return with_water(|water| pond_water::pond_at(water, [x, z], true))
            .flatten()
            .map_or(0, |pond| pond as u32 + 1);
    }
    with_lot(lot, |package| {
        crate::save_handles::lot_pond_at(package, lot, [x, z]).ok()
    })
    .unwrap_or(0)
}

/// Pond ids for `World_GetAllPondIds`: the world's 1..=N for lot id 0, the
/// lot's record ids in file order otherwise; `None` for an unknown lot.
pub(crate) fn pond_ids(lot: u64) -> Option<Vec<u32>> {
    if lot == 0 {
        return with_water(|water| (1..=water.ponds().len() as u32).collect());
    }
    lot_ponds(lot).map(|ponds| ponds.iter().map(|pond| pond.id).collect())
}

/// Representative positions for `World_FindPondRepresentativePositions`:
/// x, y, z of each lot pond in file order; `None` for the world, an unknown
/// lot or a lot without ponds.
pub(crate) fn pond_positions(lot: u64) -> Option<Vec<f32>> {
    if lot == 0 {
        return None;
    }
    let ponds = lot_ponds(lot)?;
    (!ponds.is_empty()).then(|| ponds.iter().flat_map(|pond| pond.position).collect())
}

/// Bridge for the managed `World_GetAllPondIds` wrapper: a buffer of words
/// whose first is the id count, or null for an unknown lot.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_world_pond_ids(lot: u64) -> *mut c_void {
    let Some(ids) = pond_ids(lot) else {
        return std::ptr::null_mut();
    };
    let words: Vec<u32> = std::iter::once(ids.len() as u32).chain(ids).collect();
    crate::slots::allocate_words(&words).unwrap_or(std::ptr::null_mut())
}

/// Bridge for the managed `World_FindPondRepresentativePositions` wrapper:
/// a count-prefixed buffer of x, y, z triples, or null.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_world_pond_positions(lot: u64) -> *mut c_void {
    let Some(positions) = pond_positions(lot) else {
        return std::ptr::null_mut();
    };
    let bits: Vec<u32> = positions.iter().map(|value| value.to_bits()).collect();
    crate::slots::allocate_words(&bits).unwrap_or(std::ptr::null_mut())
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
