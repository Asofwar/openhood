//! Windows Automation input buffers. Mono decodes its own counted arrays
//! and shares only the assembly of companion records with this ABI.
use super::safearray;
use core::ffi::c_void;
use oh_world::native_objects::vehicle::RouteMember;

pub(super) fn companions(words: &[u32], ids: &[u64]) -> Option<Vec<RouteMember>> {
    let specs = words.chunks_exact(4);
    if specs.len() > ids.len() {
        return None;
    }
    Some(
        specs
            .zip(ids)
            .map(|(spec, &guid)| RouteMember {
                guid,
                spec: [spec[0], spec[1], spec[2], spec[3]],
            })
            .collect(),
    )
}

/// # Safety
/// Both pointers are null or borrowed one-dimensional SAFEARRAY descriptors.
/// No access or reference to their storage survives this call.
pub(crate) unsafe fn members(words: *mut c_void, ids: *mut c_void) -> Option<Vec<RouteMember>> {
    let words = unsafe { safearray::read::<u32>(words) }?.unwrap_or_default();
    let ids = unsafe { safearray::read::<u64>(ids) }?.unwrap_or_default();
    companions(&words, &ids)
}

/// # Safety
/// A non-null slot contains a borrowed SAFEARRAY pointer. The stock wrapper
/// passes the address of its local Single[] even though the method is a reader.
pub(crate) unsafe fn points(slot: *mut c_void) -> Option<Vec<f32>> {
    if slot.is_null() {
        return None;
    }
    let input = unsafe { slot.cast::<*mut c_void>().read_unaligned() };
    match unsafe { safearray::read::<f32>(input) } {
        Some(values) => values,
        None => {
            crate::saved_native_reader::record_unimplemented("Route_InsertCustomPathAtIndex");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr::{from_mut, null_mut};

    #[test]
    fn independent_arrays_keep_sparse_companion_slots_and_drop_partial_words() {
        let packed = safearray::allocate(&[1u32, 2, 3, 4, 5, 6, 7, 8, 9]).unwrap();
        let ids = safearray::allocate(&[0u64, 0xabcd_ffff_1234_5678, 1]).unwrap();
        let short = safearray::allocate(&[1u64]).unwrap();
        // SAFETY: each input remains owned by this test, including on rejection.
        unsafe {
            let result = members(packed, ids).unwrap();
            assert_eq!(result.len(), 2);
            assert_eq!(result[0].guid, 0);
            assert_eq!(result[1].guid, 0xabcd_ffff_1234_5678);
            assert_eq!(result[1].spec, [5, 6, 7, 8]);
            assert!(members(packed, short).is_none());
            assert!(members(ids, packed).is_none());
            assert!(members(null_mut(), null_mut()).unwrap().is_empty());
            assert!(members(packed, null_mut()).is_none());
            safearray::destroy(short);
            safearray::destroy(ids);
            safearray::destroy(packed);
        }
    }

    #[test]
    fn custom_points_borrow_a_single_reference_without_replacing_it() {
        let path = [1f32, 2., -3., 4., 5., 6.];
        let mut input = safearray::allocate(&path).unwrap();
        let original = input;
        // SAFETY: the local slot and the descriptor outlive all reads.
        unsafe {
            assert_eq!(points(from_mut(&mut input).cast()).unwrap(), path);
            assert_eq!(input, original);
            assert_eq!(safearray::read::<f32>(input), Some(Some(path.to_vec())));
            safearray::destroy(input);
            input = null_mut();
            assert!(points(from_mut(&mut input).cast()).is_none());
            assert!(points(null_mut()).is_none());
        }
    }
}
