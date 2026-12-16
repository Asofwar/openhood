//! Tiles use the low signed byte of each word in a managed LotLocation.
//! Both imports request all four tile sectors with placement and enabled set.
use std::{ffi::c_void, ptr};

fn square(location: [u8; 12]) -> ([[f32; 2]; 4], i32) {
    let [x, z] = [0, 4].map(|i| f32::from(location[i] as i8));
    (
        [[x, z], [x, z + 1.], [x + 1., z + 1.], [x + 1., z]],
        i32::from(location[8] as i8),
    )
}

fn ids(lot: u64, location: [u8; 12], entry: &'static str) -> Option<Vec<u64>> {
    let (polygon, level) = square(location);
    super::lot_query(lot, entry, |world, _| {
        world.lot_placement_ids(lot, &polygon, level).map(Some)
    })
}

pub(crate) fn count(lot: u64, location: [u8; 12]) -> u32 {
    ids(lot, location, "World_GetObjectCountImpl").map_or(0, |v| v.len() as u32)
}

pub(crate) fn objects(lot: u64, location: [u8; 12]) -> *mut c_void {
    let Some(owners) = ids(lot, location, "World_GetObjectsImpl") else {
        return ptr::null_mut();
    };
    let words: Vec<u32> = owners
        .into_iter()
        .flat_map(|id| [id as u32, (id >> 32) as u32])
        .collect();
    // A valid empty tile has a zero count. Only a missing lot has no result.
    crate::slots::allocate_counted_words(&words).unwrap_or_else(|_| {
        super::super::record_unimplemented("World_GetObjectsImpl");
        ptr::null_mut()
    })
}

#[cfg(test)]
#[test]
fn coordinates_narrow_before_the_tile_and_basement_lookup() {
    let (quad, level) = square([3, 1, 0, 0, 128, 0, 0, 0, 254, 0, 0, 0]);
    assert_eq!(level, -2);
    assert_eq!(quad, [[3., -128.], [3., -127.], [4., -127.], [4., -128.]]);
}
