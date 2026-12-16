//! Windows room exports keep their original SAFEARRAY result. The Mono
//! aliases pass the same words directly to the counted-buffer allocator.

use crate::native::safearray;
use anyhow::{ensure, Result};
use core::ffi::c_void;

pub(crate) type Writer = fn(&[u32]) -> Result<*mut c_void>;

pub(crate) fn ids(words: &[u32]) -> Result<*mut c_void> {
    let signed: Vec<_> = words.iter().map(|&value| value as i32).collect();
    safearray::allocate(&signed)
}

pub(crate) fn tiles(words: &[u32]) -> Result<*mut c_void> {
    ensure!(words.len() % 2 == 0, "incomplete floor tile");
    let tiles: Vec<_> = words
        .chunks_exact(2)
        .map(|pair| u64::from(pair[0]) | (u64::from(pair[1]) << 32))
        .collect();
    safearray::allocate(&tiles)
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;

    #[test]
    fn signed_room_ids_and_packed_tiles_keep_their_declared_types() -> Result<()> {
        let rooms = ids(&[u32::MAX, 0, 10])?;
        // SAFETY: each handle is exclusively owned from creation to destroy.
        unsafe {
            assert_eq!(safearray::read::<i32>(rooms), Some(Some(vec![-1, 0, 10])));
            safearray::destroy(rooms);
        }
        let locations = tiles(&[0x0002_0001, 0x8000_ffff, 5, 0])?;
        unsafe {
            assert_eq!(
                safearray::read::<u64>(locations),
                Some(Some(vec![0x8000_ffff_0002_0001, 5]))
            );
            safearray::destroy(locations);
        }
        assert!(tiles(&[1]).is_err());
        assert!(ids(&[])?.is_null());
        assert!(tiles(&[])?.is_null());
        Ok(())
    }
}
