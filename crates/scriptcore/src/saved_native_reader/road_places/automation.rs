//! Original ref SAFEARRAY signatures. The road caller owns fixed buffers,
//! whereas shoreline callers let the engine allocate the actual result size.

use super::{record_unimplemented, RoadPlace, ENTRY};
use crate::{native::safearray, saved_native_reader::shore_places};
use anyhow::{ensure, Result};
use core::ffi::c_void;

type Slot = *mut c_void;

/// Check both capacities before writing either array, including cases where
/// a caller lends a larger buffer and expects its unused tail to survive.
fn fill(places: &[RoadPlace], positions: &mut [f32], rotations: &mut [f32]) -> bool {
    if positions.len() / 3 < places.len() || rotations.len() / 4 < places.len() {
        return false;
    }
    for ((place, xyz), xyzw) in places
        .iter()
        .zip(positions.chunks_exact_mut(3))
        .zip(rotations.chunks_exact_mut(4))
    {
        xyz.copy_from_slice(&place.position);
        xyzw.copy_from_slice(&place.rotation);
    }
    true
}

unsafe fn update(places: &[RoadPlace], positions: Slot, rotations: Slot) -> bool {
    if places.is_empty() {
        return true;
    }
    // SAFETY: these are the two initialized SAFEARRAY** variables supplied
    // by the road caller. Both locks are held for the entire copy.
    let xyz = unsafe { positions.cast::<Slot>().read_unaligned() };
    let xyzw = unsafe { rotations.cast::<Slot>().read_unaligned() };
    if xyz == xyzw {
        return false;
    }
    let copied = unsafe {
        safearray::with_mut::<f32, _>(xyz, |a| {
            safearray::with_mut::<f32, _>(xyzw, |b| fill(places, a, b))
        })
    };
    copied == Some(Some(true))
}

/// # Safety
/// The caller lends one Vector3, an optional UI8 array and two distinct ref
/// slots whose R4 data is exclusively borrowed and cannot overlap.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn road(
    object: u64,
    ignored: Slot,
    start: *const c_void,
    kind: u32,
    count: u32,
    spacing: f32,
    positions: Slot,
    rotations: Slot,
) -> i8 {
    if positions.is_null() || rotations.is_null() || positions == rotations {
        return 0;
    }
    // The original entry borrows the list but its road search never consults it.
    if !ignored.is_null() && unsafe { safearray::with_ref::<u64, _>(ignored, |_| ()) }.is_none() {
        record_unimplemented(ENTRY);
        return 0;
    }
    unsafe {
        super::emit(object, start, kind, count, spacing, |places| {
            if update(places, positions, rotations) {
                1
            } else {
                record_unimplemented(ENTRY);
                0
            }
        })
    }
}

unsafe fn replace(places: &[RoadPlace], positions: Slot, rotations: Slot) -> Result<()> {
    ensure!(positions != rotations, "aliased shoreline result slots");
    let xyz: Vec<_> = places.iter().flat_map(|p| p.position).collect();
    let xyzw: Vec<_> = places.iter().flat_map(|p| p.rotation).collect();
    let a = safearray::allocate_allow_empty(&xyz)?;
    let b = match safearray::allocate_allow_empty(&xyzw) {
        Ok(array) => array,
        Err(error) => {
            unsafe { safearray::release(a) }?;
            return Err(error);
        }
    };
    // SAFETY: the caller owns these initialized slots. Both fresh descriptors
    // are consumed, including on a failure to replace a previous value.
    unsafe { safearray::adopt_all([(positions, a), (rotations, b)]) }
}

/// # Safety
/// The caller lends a Vector3 and two writable, initialized SAFEARRAY** refs.
pub(crate) unsafe fn shore(
    object: u64,
    start: *const c_void,
    count: u32,
    raised: Option<bool>,
    positions: Slot,
    rotations: Slot,
) -> i8 {
    if positions.is_null() || rotations.is_null() || positions == rotations {
        return 0;
    }
    unsafe {
        shore_places::emit(object, start, count, raised, |entry, places| {
            if replace(places, positions, rotations).is_ok() {
                1
            } else {
                record_unimplemented(entry);
                0
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{addr_of_mut, null_mut};

    const PLACE: RoadPlace = RoadPlace {
        position: [1., 2., 3.],
        rotation: [-0.5, 0.5, 0.5, 0.5],
    };

    #[test]
    fn road_keeps_the_descriptors_and_rejects_a_short_second_array_before_writing() {
        let mut xyz = safearray::allocate(&[9_f32; 4]).unwrap();
        let mut xyzw = safearray::allocate(&[8_f32; 3]).unwrap();
        let a = addr_of_mut!(xyz).cast();
        let b = addr_of_mut!(xyzw).cast();
        unsafe {
            assert!(!update(&[PLACE], a, b));
            assert_eq!(safearray::read::<f32>(xyz), Some(Some(vec![9.; 4])));
            safearray::replace(b, &[8_f32; 5]).unwrap();
            let before = [xyz, xyzw];
            assert!(update(&[PLACE], a, b));
            assert_eq!(before, [xyz, xyzw]);
            assert_eq!(
                safearray::read::<f32>(xyz),
                Some(Some(vec![1., 2., 3., 9.]))
            );
            assert_eq!(
                safearray::read::<f32>(xyzw),
                Some(Some(vec![-0.5, 0.5, 0.5, 0.5, 8.]))
            );
            safearray::destroy(xyz);
            safearray::destroy(xyzw);
        }
    }

    #[test]
    fn both_shoreline_overloads_return_arrays_sized_for_the_actual_places() {
        let mut xyz = null_mut::<c_void>();
        let mut xyzw = safearray::allocate(&[9_f32]).unwrap();
        let a = addr_of_mut!(xyz).cast();
        let b = addr_of_mut!(xyzw).cast();
        let other = RoadPlace {
            position: [4., 5., 6.],
            rotation: [0., 0., 0., 1.],
        };
        unsafe {
            replace(&[PLACE, other], a, b).unwrap();
            assert_eq!(
                safearray::read::<f32>(xyz),
                Some(Some(vec![1., 2., 3., 4., 5., 6.]))
            );
            assert_eq!(
                safearray::read::<f32>(xyzw),
                Some(Some(vec![-0.5, 0.5, 0.5, 0.5, 0., 0., 0., 1.]))
            );
            safearray::destroy(xyz);
            safearray::destroy(xyzw);
        }
    }
}
