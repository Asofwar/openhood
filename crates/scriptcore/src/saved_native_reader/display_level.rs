//! Lot display level natives and the active lot over the mounted save.

use oh_dbpf::Package;

use crate::display_levels::{self, DisplayLevels};

/// A lot's display state as its save holds it.
pub(crate) fn load(package: &Package, lot: u64) -> Option<DisplayLevels> {
    crate::save_handles::lot_display_levels(package, lot).ok()
}

fn with_lot<T>(lot: u64, query: impl FnOnce(&mut DisplayLevels) -> T) -> Option<T> {
    let package = crate::save_resource_scope::active_package().ok()??;
    display_levels::with_lot(lot, || load(&package, lot), query)
}

/// `World_LotSetDisplayLevelImpl`.
pub(crate) fn set_display_level(lot: u64, level: i32) {
    with_lot(lot, |levels| levels.set(level));
}

/// `World_LotRoofUpImpl` (`0x786480` → `0xAC2190`): the same clamp and apply
/// as Set (`0xAC0570`) for one level above the highest, so a lot with a roof
/// on its top level shows everything and any other lot shows its top level.
pub(crate) fn roof_up(lot: u64) {
    with_lot(lot, |levels| levels.set(levels.max.saturating_add(1)));
}

/// `World_LotChangeDisplayLevelImpl`.
pub(crate) fn change_display_level(lot: u64, up: bool) {
    with_lot(lot, |levels| levels.change(up));
}

/// `World_LotGetDisplayLevelInfoImpl`: six little-endian ints; zeros for a
/// lot the save does not hold.
pub(crate) fn display_level_info(lot: u64) -> [u8; 24] {
    let info = with_lot(lot, |levels| levels.info()).unwrap_or_default();
    let mut bytes = [0; 24];
    for (chunk, value) in bytes.chunks_exact_mut(4).zip(info) {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// `World_SetActiveLotImpl` (`0x786B90` -> `0xC63040`): on a change the
/// previous lot's objects lose VisualState bit `0x40` and the new lot's
/// objects gain it (`0xACBBA0`).
pub(crate) fn set_active_lot(lot: u64) {
    let previous = display_levels::active().unwrap_or(0);
    if previous == lot {
        return;
    }
    if previous != 0 {
        super::mark_active_lot_objects(previous, false);
    }
    display_levels::set_active(lot);
    if lot != 0 {
        super::mark_active_lot_objects(lot, true);
    }
}
