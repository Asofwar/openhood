//! World pond natives over the mounted save.

use std::{
    collections::{BTreeSet, HashMap},
    ffi::c_void,
};

use oh_dbpf::Package;
use oh_formats::world_pond::WorldPond;
use oh_world::native_objects::{NativeObjects, NativeWorldPose};

use super::{footprints::ObjectFootprint, manager_for_position, READERS};
use crate::pond_water::{self, WaterWorld};
use crate::saved_world_routing::SavedWorldRouting;

/// The saved world as the water queries see it.
pub(crate) struct SavedWater<'a> {
    pub(crate) global: u64,
    pub(crate) lots: &'a BTreeSet<u64>,
    pub(crate) routing: &'a SavedWorldRouting,
    pub(crate) package: Option<&'a Package>,
    pub(crate) objects: &'a NativeObjects,
    pub(crate) footprints: &'a HashMap<u64, ObjectFootprint>,
}

impl<'a> SavedWater<'a> {
    pub(super) fn new(
        reader: &'a super::Reader,
        routing: &'a SavedWorldRouting,
        package: Option<&'a Package>,
    ) -> Self {
        Self {
            global: reader.global_object_group,
            lots: &reader.lot_ids,
            routing,
            package,
            objects: &reader.world,
            footprints: &reader.footprints,
        }
    }

    /// Whether the bridge object's footprint, placed at the object's pose,
    /// holds the point; `false` when the object or its footprint is missing.
    fn footprint_holds(&self, guid: u64, [x, z]: [f32; 2]) -> bool {
        let has_component = self
            .objects
            .handle_for_guid(guid)
            .and_then(|handle| self.objects.get(handle))
            .is_some_and(|object| object.spatial.footprint);
        let Some(pose) = self.objects.world_pose(guid).filter(|_| has_component) else {
            return false;
        };
        let loaded;
        let state = match self.footprints.get(&guid) {
            Some(ObjectFootprint::Loaded(state)) => state,
            Some(ObjectFootprint::Saved(saved)) => match crate::footprints::load(saved.clone()) {
                Ok(Some(state)) => {
                    loaded = state;
                    &loaded
                }
                _ => return false,
            },
            _ => return false,
        };
        outline_holds(state, &pose, [x, z])
    }
}

/// Check live routing outlines using the same tolerance for ponds and roads.
pub(crate) fn outline_holds(
    state: &crate::footprints::FootprintState,
    pose: &NativeWorldPose,
    point: [f32; 2],
) -> bool {
    state
        .routing_areas(false)
        .any(|outline| polygon_holds(outline, pose, point))
}

/// Edge tolerance of the bridge footprint test.
const FOOTPRINT_TOLERANCE: f32 = 0.001_337;

/// Whether a point lies inside a polygon or within the tolerance of an edge.
fn polygon_holds(polygon: &[[f32; 2]], pose: &NativeWorldPose, [x, z]: [f32; 2]) -> bool {
    let Some((&first, rest)) = polygon.split_first() else {
        return false;
    };
    let project = |[px, pz]: [f32; 2]| {
        let [wx, _, wz] = pose.transform_point([px, 0., pz]);
        [wx, wz]
    };
    let start = project(first);
    let mut a = start;
    let mut inside = false;
    for b in rest
        .iter()
        .copied()
        .map(project)
        .chain(std::iter::once(start))
    {
        let edge = [b[0] - a[0], b[1] - a[1]];
        let length = edge[0] * edge[0] + edge[1] * edge[1];
        let k = if length > 0. {
            (((x - a[0]) * edge[0] + (z - a[1]) * edge[1]) / length).clamp(0., 1.)
        } else {
            0.
        };
        let near = [a[0] + k * edge[0] - x, a[1] + k * edge[1] - z];
        if near[0] * near[0] + near[1] * near[1] <= FOOTPRINT_TOLERANCE * FOOTPRINT_TOLERANCE {
            return true;
        }
        if (a[1] > z) != (b[1] > z) && x < a[0] + (z - a[1]) * edge[0] / edge[1] {
            inside = !inside;
        }
        a = b;
    }
    inside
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

    fn under_bridge(&self, point: [f32; 2]) -> bool {
        self.routing.roads.as_ref().is_some_and(|roads| {
            roads.under_bridge(point, |check| self.footprint_holds(check.object, point))
        })
    }
}

/// An absent world and a world without a sea have distinct return values.
pub(crate) fn sea_level() -> f32 {
    with_water(|world| world.sea_level().unwrap_or(pond_water::NO_WATER)).unwrap_or(0.)
}

pub(crate) fn same_water_body(a: [f32; 3], b: [f32; 3]) -> bool {
    let Ok(readers) = READERS.lock() else {
        return false;
    };
    readers
        .active
        .as_ref()
        .and_then(|r| r.routing.as_ref())
        .is_some_and(|r| r.grid.same_water_body(a, b))
}

/// Runs a query against the mounted save's water.
pub(crate) fn with_water<T>(query: impl FnOnce(&SavedWater<'_>) -> T) -> Option<T> {
    let package = crate::save_resource_scope::active_package().ok()?;
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let water = SavedWater::new(reader, reader.routing.as_ref()?, package.as_deref());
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
    lot_ponds(lot).map(|ponds| ponds.iter().map(|pond| positive_id(pond.id)).collect())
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

fn positive_id(stored: u32) -> u32 {
    (stored as i32).max(0) as u32
}

/// Only a known pond list can be published with zero length. Missing
/// positions and unknown lots leave the caller's previous array alone.
///
/// # Safety
/// A non-null output points to a writable ref SAFEARRAY argument.
#[allow(unsafe_code)]
pub(crate) unsafe fn publish_automation<T: crate::native::safearray::Element>(
    output: *mut c_void,
    values: Option<Vec<T>>,
    entry: &'static str,
) -> i8 {
    if output.is_null() {
        return 0;
    }
    let Some(values) = values else {
        return 0;
    };
    // SAFETY: the caller owns the original descriptor in this pointer slot.
    if unsafe { crate::native::safearray::replace_allow_empty(output, &values) }.is_err() {
        super::record_unimplemented(entry);
        return 0;
    }
    1
}

/// A rewritten ref array points to one temporary native pointer. A miss
/// leaves the managed reference alone. A successful call transfers a
/// CoTaskMem buffer to the corresponding array consumer.
///
/// # Safety
/// A non-null output must be the writable pointer slot created by the bridge.
#[allow(unsafe_code)]
pub(crate) unsafe fn publish_array(
    lot: u64,
    output: *mut c_void,
    read: extern "system" fn(u64) -> *mut c_void,
) -> i8 {
    if output.is_null() {
        return 0;
    }
    let block = read(lot);
    if block.is_null() {
        return 0;
    }
    unsafe { output.cast::<*mut c_void>().write_unaligned(block) };
    1
}

#[cfg(test)]
#[test]
#[allow(unsafe_code)]
fn arrays_keep_the_old_value_on_a_miss_and_publish_real_empty_pond_ids() {
    use crate::native::safearray;
    let mut array = safearray::allocate(&[11u32]).unwrap();
    let original = array;
    let slot = (&mut array as *mut *mut c_void).cast::<c_void>();
    let entry = "World_GetAllPondIds";
    // SAFETY: this test owns both the descriptor and its pointer slot.
    unsafe {
        assert_eq!(publish_automation::<u32>(slot, None, entry), 0);
        assert_eq!(array, original);
        assert_eq!(publish_automation(slot, Some(Vec::<u32>::new()), entry), 1);
        assert_eq!(safearray::read::<u32>(array), Some(Some(Vec::new())));
        assert_eq!(publish_automation(slot, Some(vec![6u32, 21]), entry), 1);
        assert_eq!(safearray::read::<u32>(array), Some(Some(vec![6, 21])));
        safearray::destroy(array);
    }
}

#[cfg(test)]
#[test]
fn lot_ids_use_signed_nonnegative_values() {
    assert_eq!(
        [0, 7, 0x7fff_ffff, 0x8000_0000, u32::MAX].map(positive_id),
        [0, 7, 0x7fff_ffff, 0, 0]
    );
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

/// Byte offsets within the managed pond info.
mod info {
    pub(super) const POSITION: usize = 0x00;
    pub(super) const FRAME: usize = 0x0C;
    pub(super) const BEST: usize = 0x3C;
    pub(super) const LEVEL: usize = 0x6C;
    pub(super) const ID: usize = 0x70;
    pub(super) const OBJECT: usize = 0x78;
}

/// `World_GetPondInfo`: fills the pond info of a world pond (lot id 0, pond
/// ids from 1: its frame corners at the water level, the level and the id)
/// or of a lot pond (every field). `false` leaves the info untouched.
///
/// # Safety
///
/// A non-null `output` must be the writable 0x80-byte pond info supplied by
/// Mono.
#[allow(unsafe_code)]
pub(crate) unsafe fn pond_info(id: u32, lot: u64, output: *mut c_void) -> i8 {
    if output.is_null() {
        return 0;
    }
    let bytes = output.cast::<u8>();
    let write = |offset: usize, values: &[f32]| {
        for (index, value) in values.iter().enumerate() {
            unsafe {
                bytes
                    .add(offset + index * 4)
                    .cast::<f32>()
                    .write_unaligned(*value)
            };
        }
    };
    let write_id = |value: u32| unsafe { bytes.add(info::ID).cast::<u32>().write_unaligned(value) };
    if lot == 0 {
        let found = with_water(|water| {
            let pond = water.ponds().get((id as usize).checked_sub(1)?)?;
            Some((pond_water::pond_corners(pond), pond.water_level))
        })
        .flatten();
        let Some((corners, level)) = found else {
            return 0;
        };
        for (index, [x, z]) in corners.into_iter().enumerate() {
            write(info::FRAME + index * 12, &[x, level, z]);
        }
        write(info::LEVEL, &[level]);
        write_id(id);
        return 1;
    }
    let Some(found) = with_lot(lot, |package| {
        crate::save_handles::lot_pond_info(package, lot, id)
            .ok()
            .flatten()
    }) else {
        return 0;
    };
    write(info::POSITION, &found.position);
    for (index, corner) in found.frame.iter().enumerate() {
        write(info::FRAME + index * 12, corner);
    }
    for (index, corner) in found.best.iter().enumerate() {
        write(info::BEST + index * 12, corner);
    }
    write(info::LEVEL, &[found.level]);
    write_id(found.id);
    unsafe {
        bytes
            .add(info::OBJECT)
            .cast::<u64>()
            .write_unaligned(found.object)
    };
    1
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

#[test]
fn sea_level_distinguishes_no_manager_dry_world_and_water() {
    let _guard = super::TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(sea_level(), 0.);
    for level in [None, Some(-4.25), Some(0.), Some(17.125)] {
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        routing.sea_level = level;
        let _world = super::SavedNativeReader::mount(
            NativeObjects::from_saved([]).unwrap(),
            [],
            Vec::new(),
            0x99,
            Vec::new(),
            Default::default(),
            Some(routing),
        )
        .unwrap();
        assert_eq!(sea_level(), level.unwrap_or(-100.));
    }
    assert_eq!(sea_level(), 0.);
}
