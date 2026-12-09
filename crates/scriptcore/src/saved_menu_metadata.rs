//! Metadata requested by the original main menu for an explicitly selected save.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::null_mut;

use anyhow::{ensure, Context, Result};

use crate::{
    resources::task_string, save_handles::configured_slot_matches, save_slot::IndexedSaveSlot,
};

/// Returns the save metadata string allocated for the original LPWStr marshaller.
///
/// # Safety
/// Each non-null output must be writable as one `u32`.
pub(crate) unsafe fn get(
    slot: &std::ffi::OsStr,
    household_thumbnail: *mut u32,
    lot_thumbnail: *mut u32,
) -> *mut c_void {
    // Zero is the original UI contract for an absent thumbnail.
    for output in [household_thumbnail, lot_thumbnail] {
        if !output.is_null() {
            unsafe { output.write(0) };
        }
    }
    if !configured_slot_matches(slot) {
        return null_mut();
    }
    let Some(path) = std::env::var_os("OPENHOOD_BOOT_SAVE") else {
        return null_mut();
    };
    match metadata_string(Path::new(&path)) {
        Ok(metadata) => metadata.cast(),
        Err(error) => {
            eprintln!("Cannot read selected save menu metadata: {error:#}");
            null_mut()
        }
    }
}

pub(crate) fn is_valid_slot(slot: &std::ffi::OsStr) -> i8 {
    i8::from(
        configured_slot_matches(slot)
            && IndexedSaveSlot::open(Path::new(slot))
                .is_ok_and(|save| save.household_metadata().is_ok()),
    )
}

fn metadata_string(path: &Path) -> Result<*mut u16> {
    let metadata = IndexedSaveSlot::open(path)?
        .household_metadata()
        .context("read selected save menu metadata")?;
    ensure!(
        !metadata.world_name.contains(['|', '\0'])
            && !metadata.household_name.contains(['|', '\0']),
        "save metadata contains an unsupported string separator"
    );
    // The original parser supplies defaults for fields beyond the verified prefix.
    let units: Vec<u16> = metadata
        .world_name
        .encode_utf16()
        .chain([u16::from(b'|')])
        .chain(metadata.household_name.encode_utf16())
        .collect();
    task_string(&units, 0)
}
