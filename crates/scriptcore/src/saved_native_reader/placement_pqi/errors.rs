//! Optional managed placement diagnostics. Types are 32-bit values widened
//! to 64 bits. The data field carries the entire blocking object ID.

use super::{Refusal, Unsupported};
use crate::{native::safearray, slots::allocate_counted_words};
use std::ffi::c_void;

extern "system" {
    fn CoTaskMemFree(block: *mut c_void);
}

/// The retail error set keeps the first entry for the requested position.
/// The additional indexes by type, position and object are not enumerated.
/// An own-area failure without an established pair cannot be reported.
fn pair(reason: Refusal) -> Result<Option<(u64, u64)>, Unsupported> {
    Ok(Some(match reason {
        Refusal::Material => return Ok(None),
        Refusal::Area { code, .. } => return code.map(Some).ok_or(Unsupported),
        Refusal::Pond => (0x3d, 0),
        Refusal::InvalidInput => (0, 0),
        Refusal::Outside => (2, 0),
        Refusal::MissingLevel => (3, 0),
        Refusal::Slope => (0x3f, 0),
        Refusal::Follower(id) | Refusal::Overlap(id) => (0x11, id),
        Refusal::MissingFloor(owner) => (0x34, owner),
        Refusal::NoRoute => (0xe8, 0),
    }))
}

pub(crate) struct Outputs {
    count: *mut u32,
    types: *mut *mut c_void,
    data: *mut *mut c_void,
}

impl Outputs {
    /// The PE entry supplies its first array to both writes. The second
    /// write wins and the caller's data reference is left untouched.
    pub(crate) fn new(
        max: u32,
        count: *mut c_void,
        types: *mut c_void,
        data: *mut c_void,
        pe: bool,
    ) -> Option<Self> {
        let data = if pe { types } else { data };
        if max == 0 || count.is_null() || types.is_null() || data.is_null() {
            return None;
        }
        Some(Self {
            count: count.cast(),
            types: types.cast(),
            data: data.cast(),
        })
    }

    pub(super) unsafe fn write(self, reason: Refusal) -> Result<(), Unsupported> {
        let value = pair(reason)?;
        let block = |id: Option<u64>| {
            let words = id.map(|n| [n as u32, (n >> 32) as u32]);
            allocate_counted_words(words.as_ref().map_or(&[][..], |v| &v[..]))
                .map_err(|_| Unsupported)
        };
        // Allocate both results before modifying the caller's variables.
        let data = block(value.map(|(_, id)| id))?;
        if self.types != self.data {
            let Ok(types) = block(value.map(|(code, _)| code)) else {
                // SAFETY: the freshly allocated data has not escaped.
                unsafe { CoTaskMemFree(data) };
                return Err(Unsupported);
            };
            // SAFETY: the bridge passes a writable, initially null pointer.
            unsafe { self.types.write_unaligned(types) };
        }
        // SAFETY: the count and data slots belong to this managed call.
        unsafe {
            self.data.write_unaligned(data);
            self.count.write_unaligned(u32::from(value.is_some()));
        }
        Ok(())
    }

    /// Both ref variables are initialized on entry. The position-only
    /// overload aliases them, so only the final (data) value is observable.
    pub(super) unsafe fn write_automation(self, reason: Refusal) -> Result<(), Unsupported> {
        let value = pair(reason)?;
        let data = value.map(|(_, owner)| owner);
        if self.types == self.data {
            unsafe { safearray::replace_allow_empty(self.data.cast(), data.as_slice()) }
                .map_err(|_| Unsupported)?;
        } else {
            let codes = value.map(|(code, _)| code);
            let kinds =
                safearray::allocate_allow_empty(codes.as_slice()).map_err(|_| Unsupported)?;
            let Ok(owners) = safearray::allocate_allow_empty(data.as_slice()) else {
                // SAFETY: the first allocation has not escaped.
                unsafe { safearray::release(kinds) }.map_err(|_| Unsupported)?;
                return Err(Unsupported);
            };
            // SAFETY: both allocations are fresh, and the caller owns the
            // two live ref variables. Publish only once both arrays exist.
            unsafe {
                safearray::adopt_all([(self.types.cast(), kinds), (self.data.cast(), owners)])
            }
            .map_err(|_| Unsupported)?;
        }
        unsafe { self.count.write_unaligned(u32::from(value.is_some())) };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{addr_of_mut, null_mut};

    unsafe fn take(block: *mut c_void) -> u64 {
        assert!(!block.is_null());
        let result = unsafe {
            assert_eq!(block.cast::<u32>().read_unaligned(), 2);
            block.cast::<u32>().add(1).cast::<u64>().read_unaligned()
        };
        unsafe { CoTaskMemFree(block) };
        result
    }

    #[test]
    fn missing_inputs_and_geometry_errors_have_no_obstructing_object() {
        assert_eq!(pair(Refusal::InvalidInput).unwrap(), Some((0, 0)));
        assert_eq!(pair(Refusal::MissingFloor(75)).unwrap(), Some((52, 75)));
        assert_eq!(pair(Refusal::Overlap(99)).unwrap(), Some((17, 99)));
        assert_eq!(pair(Refusal::NoRoute).unwrap(), Some((232, 0)));
        assert_eq!(pair(Refusal::Outside).unwrap(), Some((2, 0)));
        assert_eq!(pair(Refusal::MissingLevel).unwrap(), Some((3, 0)));
        assert_eq!(pair(Refusal::Slope).unwrap(), Some((63, 0)));
        assert_eq!(pair(Refusal::Pond).unwrap(), Some((61, 0)));
        assert_eq!(pair(Refusal::Material).unwrap(), None);
        let area = |code| Refusal::Area { code, owner: 5 };
        assert_eq!(pair(area(Some((0x11, 8)))).unwrap(), Some((0x11, 8)));
        assert!(pair(area(None)).is_err());
    }

    #[test]
    fn error_buffers_are_optional_and_alias_only_in_the_position_overload() {
        let guid = 0xdead_0000_0123_fedc;
        let mut count = u32::MAX;
        let mut types = null_mut::<c_void>();
        let mut data = null_mut::<c_void>();
        let n = addr_of_mut!(count).cast();
        let t = addr_of_mut!(types).cast();
        let d = addr_of_mut!(data).cast();
        assert!(Outputs::new(0, n, t, d, false).is_none());
        assert!(Outputs::new(1, n, t, null_mut(), false).is_none());
        assert_eq!(count, u32::MAX);
        // SAFETY: the three slots remain live across each call, and each
        // non-null buffer is freed once by take.
        unsafe {
            Outputs::new(2, n, t, d, true)
                .unwrap()
                .write(Refusal::Follower(guid))
                .unwrap();
            assert_eq!(count, 1);
            assert_eq!(take(types), guid);
            assert!(data.is_null());
            types = null_mut();
            assert!(types.is_null());
            Outputs::new(2, n, t, d, false)
                .unwrap()
                .write(Refusal::Follower(guid))
                .unwrap();
            assert_eq!(count, 1);
            assert_eq!(take(types), 0x11);
            assert_eq!(take(data), guid);
        }
    }

    #[test]
    fn automation_preserves_the_unused_pe_slot_and_publishes_empty_material_errors() {
        let owner = 0xbeef_cafe_0000_0007;
        let mut count = u32::MAX;
        let mut codes = safearray::allocate(&[90_u64]).unwrap();
        let mut data = safearray::allocate(&[91_u64]).unwrap();
        let (n, t, d) = (
            addr_of_mut!(count).cast(),
            addr_of_mut!(codes).cast(),
            addr_of_mut!(data).cast(),
        );
        let untouched = data;
        unsafe {
            Outputs::new(1, n, t, d, true)
                .unwrap()
                .write_automation(Refusal::Follower(owner))
                .unwrap();
            assert_eq!(count, 1);
            assert_eq!(safearray::read::<u64>(codes), Some(Some(vec![owner])));
            assert_eq!(data, untouched);
            Outputs::new(1, n, t, d, false)
                .unwrap()
                .write_automation(Refusal::Overlap(owner))
                .unwrap();
            assert_eq!(safearray::read::<u64>(codes), Some(Some(vec![0x11])));
            assert_eq!(safearray::read::<u64>(data), Some(Some(vec![owner])));
            Outputs::new(1, n, t, d, false)
                .unwrap()
                .write_automation(Refusal::Material)
                .unwrap();
            assert_eq!(count, 0);
            assert_eq!(safearray::read::<u64>(codes), Some(Some(vec![])));
            assert_eq!(safearray::read::<u64>(data), Some(Some(vec![])));
            safearray::destroy(codes);
            safearray::destroy(data);
        }
    }
}
