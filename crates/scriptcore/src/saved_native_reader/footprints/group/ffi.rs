//! Caller-owned arrays for the original and redirected group placement calls.
use super::{place, Circle, ENTRY};
use crate::saved_native_reader::record_unimplemented;
use std::ffi::c_void;

/// # Safety
/// The two reference slots contain live, independently writable SAFEARRAYs.
/// Acquire and validate both spans before changing any result. The managed
/// wrapper owns the buffers, including any unused trailing triples.
unsafe fn write_circle(circle: &Circle, positions: *mut c_void, headings: *mut c_void) -> bool {
    use crate::native::safearray;
    if positions.is_null() || headings.is_null() || positions == headings {
        return false;
    }
    // SAFETY: the input slots contain borrowed descriptors for this call.
    let positions = unsafe { positions.cast::<*mut c_void>().read_unaligned() };
    let headings = unsafe { headings.cast::<*mut c_void>().read_unaligned() };
    if positions.is_null() || headings.is_null() || positions == headings {
        return false;
    }
    let (p, q) = circle.pack(std::convert::identity);
    // SAFETY: neither visitor releases or replaces a descriptor. Distinct
    // caller-owned output arrays remain exclusively borrowed throughout.
    unsafe {
        safearray::with_mut(positions, |a: &mut [f32]| {
            safearray::with_mut(headings, |b: &mut [f32]| {
                if a.len() < p.len() || b.len() < q.len() {
                    return false;
                }
                a[..p.len()].copy_from_slice(&p);
                b[..q.len()].copy_from_slice(&q);
                true
            })
        }) == Some(Some(true))
    }
}

/// # Safety
/// The first pair contains borrowed UI8 array pointers. The last pair
/// contains the addresses of the wrapper's two preallocated R4 arrays.
pub(crate) unsafe fn native_arrays(
    group: *mut c_void,
    free: *mut c_void,
    positions: *mut c_void,
    headings: *mut c_void,
    separation: f32,
) -> i8 {
    use crate::native::safearray;
    // SAFETY: both reads copy the input and release the access locks.
    let first = unsafe { safearray::read::<u64>(group) };
    let second = unsafe { safearray::read::<u64>(free) };
    let (Some(first), Some(second)) = (first, second) else {
        record_unimplemented(ENTRY);
        return 0;
    };
    let (Some(first), Some(second)) = (first, second) else {
        return 0;
    };
    let circle = match place(&first, &second, separation) {
        Ok(Some(circle)) => circle,
        Ok(None) => return 0,
        Err(_) => {
            record_unimplemented(ENTRY);
            return 0;
        }
    };
    // SAFETY: only the output slots are accessed, without reallocating.
    if unsafe { write_circle(&circle, positions, headings) } {
        1
    } else {
        record_unimplemented(ENTRY);
        0
    }
}

/// The inputs are two counted GUID lists. The managed wrapper adopts both
/// counted float buffers after a successful call, in the selected circle order.
///
/// # Safety
/// The input lists must remain readable for their declared counts. Non-null
/// outputs must refer to independent writable pointer slots.
pub(crate) unsafe fn arrays(
    group: *const c_void,
    free: *const c_void,
    positions: *mut c_void,
    headings: *mut c_void,
    separation: f32,
) -> i8 {
    if positions.is_null() || headings.is_null() || positions == headings {
        return 0;
    }
    // SAFETY: copy both counted lists before accessing either output slot.
    let (Some(Some(first)), Some(Some(second))) =
        (unsafe { crate::native::object_ids(group) }, unsafe {
            crate::native::object_ids(free)
        })
    else {
        return 0;
    };
    let circle = match place(&first, &second, separation) {
        Ok(Some(circle)) => circle,
        Ok(None) => return 0,
        Err(_) => {
            record_unimplemented(ENTRY);
            return 0;
        }
    };
    let (p, q) = circle.pack(f32::to_bits);
    let Ok((p, q)) = crate::slots::allocate_word_pair(&p, &q) else {
        return 0;
    };
    // SAFETY: both outputs were checked and the buffers now belong to the caller.
    unsafe {
        positions.cast::<*mut c_void>().write_unaligned(p);
        headings.cast::<*mut c_void>().write_unaligned(q);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::super::tests::at;
    use super::*;

    #[test]
    fn social_arrays_are_paired_in_place_and_keep_unused_triples() {
        use crate::native::safearray;
        let circle = Circle::build(&[at(1., 1.)], &[at(1., 10.)], 0.75).unwrap();
        let mut a = safearray::allocate(&[12f32; 9]).unwrap();
        let mut b = safearray::allocate(&[15f32; 9]).unwrap();
        let mut short = safearray::allocate(&[2f32; 5]).unwrap();
        let mut wrong = safearray::allocate(&[7u32; 9]).unwrap();
        let initial = [a, b];
        let slot = |value: &mut *mut c_void| std::ptr::from_mut(value).cast::<c_void>();
        // SAFETY: no pointer is released until all visitors have returned.
        unsafe {
            assert!(!write_circle(&circle, slot(&mut a), slot(&mut short)));
            assert!(!write_circle(&circle, slot(&mut a), slot(&mut wrong)));
            let mut other = a;
            assert!(!write_circle(&circle, slot(&mut a), slot(&mut other)));
            assert_eq!(safearray::read::<f32>(a), Some(Some(vec![12.; 9])));
            assert!(write_circle(&circle, slot(&mut a), slot(&mut b)));
            assert_eq!([a, b], initial);
            assert_eq!(
                safearray::read::<f32>(a).unwrap().unwrap(),
                [1., 3., 1., 1., 3., 2.5, 12., 12., 12.]
            );
            assert_eq!(
                safearray::read::<f32>(b).unwrap().unwrap(),
                [0., 0., 1., 0., 0., -1., 15., 15., 15.]
            );
            for array in [a, b, short, wrong] {
                safearray::destroy(array);
            }
        }
    }
}
