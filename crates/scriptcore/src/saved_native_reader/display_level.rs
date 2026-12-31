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

/// Takes the levels of the building that has replaced the one of the lot.
#[cfg(native_stubs)]
pub(super) fn renew(lot: u64) {
    let Ok(Some(package)) = crate::save_resource_scope::active_package() else {
        return;
    };
    if let Some(new) = load(&package, lot) {
        display_levels::with_lot(lot, || Some(new), |levels| *levels = new);
    }
}

/// Follows an edit of the building: the player's level stays while the lot
/// still has it.
pub(super) fn follow_edit(package: &Package, lot: u64) {
    if let Some(fresh) = load(package, lot) {
        display_levels::with_lot(
            lot,
            || Some(fresh),
            |levels| {
                levels.min = fresh.min;
                levels.max = fresh.max;
                levels.roof_on_top = fresh.roof_on_top;
                levels.set(levels.current);
            },
        );
    }
}

/// World event `OnLotLevelInfoChange`. Its handlers read the lot's levels, so
/// it follows a finished query. The HUD floor buttons refresh on it.
fn level_changed(lot: u64) {
    crate::script_events::lot_event(68, lot, 0);
}

/// `World_LotSetDisplayLevelImpl`.
pub(crate) fn set_display_level(lot: u64, level: i32) {
    if with_lot(lot, |levels| levels.set(level)) == Some(true) {
        level_changed(lot);
    }
}

/// `World_LotRoofUpImpl` requests one level above the highest and applies
/// the `World_LotSetDisplayLevelImpl` clamp. It shows everything when the top level
/// has a roof and otherwise shows the top level.
pub(crate) fn roof_up(lot: u64) {
    let top = |levels: &mut DisplayLevels| levels.set(levels.max.saturating_add(1));
    if with_lot(lot, top) == Some(true) {
        level_changed(lot);
    }
}

/// `World_LotChangeDisplayLevelImpl`. A step is announced even when the clamp
/// leaves the level where it was.
pub(crate) fn change_display_level(lot: u64, up: bool) {
    if with_lot(lot, |levels| levels.change(up)).is_some() {
        level_changed(lot);
    }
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

/// On a `World_SetActiveLotImpl` change, objects on the previous lot lose
/// VisualState bit `0x40` and objects on the new lot gain it.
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
    super::lot_state::modes::refresh_entrance();
    crate::user_tools::active_lot_changed();
}

/// The live view of the active lot: the world's user tool and the lot's
/// display level. `None` when no world is mounted.
#[cfg(native_stubs)]
pub(crate) fn live_view() -> Option<crate::lot_focus::LiveViewV1> {
    let lot = display_levels::active().unwrap_or(0);
    // Read the levels before the reader lock, in the order of the weather snapshot.
    let levels = (lot != 0)
        .then(|| {
            // Polled every frame: a save without levels is parsed once.
            display_levels::with_cached_lot(
                lot,
                || {
                    let package = crate::save_resource_scope::active_package().ok()??;
                    Some(load(&package, lot))
                },
                |levels| *levels,
            )
        })
        .flatten();
    let tool = super::READERS.lock().ok()?.active.as_ref()?.tool;
    Some(live_view_of(lot, tool, levels))
}

#[cfg_attr(not(native_stubs), allow(dead_code))]
fn live_view_of(
    lot: u64,
    tool: u32,
    levels: Option<DisplayLevels>,
) -> crate::lot_focus::LiveViewV1 {
    let levels = levels.filter(|_| lot != 0);
    crate::lot_focus::LiveViewV1 {
        lot,
        tool,
        has_levels: u32::from(levels.is_some()),
        current: levels.map_or(0, |levels| levels.current),
        min: levels.map_or(0, |levels| levels.min),
        max: levels.map_or(0, |levels| levels.max),
    }
}

/// The lot that an editing mode keeps in full detail wherever the camera looks.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn openhood_edited_lot_v1() -> u64 {
    super::tool_edit::play_mode()
        .filter(|mode| mode.editor())
        .and_then(|_| display_levels::active())
        .unwrap_or(0)
}

/// Whether the world is in Build mode.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn openhood_build_mode_v1() -> i32 {
    i32::from(super::tool_edit::play_mode() == Some(crate::user_tools::PlayMode::Build))
}

/// # Safety
///
/// A non-null output must be writable for one `LiveViewV1`.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_get_live_view_v1(out: *mut crate::lot_focus::LiveViewV1) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Some(view) = live_view() else {
        return 0;
    };
    // SAFETY: the caller provides output storage for a complete snapshot.
    unsafe { out.write_unaligned(view) };
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_view_reports_levels_only_for_an_active_lot() {
        let levels = DisplayLevels::loaded(1, [-1, 2], true);
        let view = live_view_of(9, 301, Some(levels));
        assert_eq!(
            (view.lot, view.tool, view.has_levels),
            (9, 301, 1),
            "{view:?}"
        );
        assert_eq!([view.current, view.min, view.max], [1, -1, 2]);
        let none = live_view_of(0, 300, Some(levels));
        assert_eq!((none.lot, none.tool, none.has_levels), (0, 300, 0));
        assert_eq!(live_view_of(9, 302, None).has_levels, 0);
    }

    #[cfg(native_stubs)]
    #[test]
    fn live_view_follows_the_hud_wall_tool_and_the_active_level() -> anyhow::Result<()> {
        use super::super::{SavedNativeReader, TEST_WORLD};
        use crate::lot_focus::{ShownLevel, WallMode};
        let _guard = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
        crate::user_tools::shutdown_manager();
        let _mounted = SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        display_levels::reset();
        let view = live_view().expect("a mounted world reports its view");
        assert_eq!(view.wall_mode(), Some(WallMode::Cutaway));
        assert_eq!(view.shown_level(), None);
        display_levels::with_lot(9, || Some(DisplayLevels::loaded(1, [0, 1], true)), |_| ());
        display_levels::set_active(9);
        // Only an editing mode holds the active lot.
        let set_mode = |mode| {
            let mut readers = super::super::READERS.lock().unwrap();
            readers.active.as_mut().unwrap().play_mode = mode;
        };
        assert_eq!(openhood_edited_lot_v1(), 0);
        set_mode(crate::user_tools::PlayMode::Build);
        assert_eq!(openhood_edited_lot_v1(), 9);
        assert_eq!(openhood_build_mode_v1(), 1);
        set_mode(crate::user_tools::PlayMode::Buy);
        assert_eq!(openhood_edited_lot_v1(), 9);
        assert_eq!(openhood_build_mode_v1(), 0);
        set_mode(crate::user_tools::PlayMode::Live);
        crate::user_tools::init_manager();
        crate::user_tools::generic(301);
        let view = live_view().expect("a mounted world reports its view");
        assert_eq!(view.wall_mode(), Some(WallMode::Down));
        assert_eq!(view.shown_level(), Some(ShownLevel::Floor(1)));
        display_levels::with_lot(9, || None, |levels| levels.change(true));
        crate::user_tools::generic(300);
        let view = live_view().expect("a mounted world reports its view");
        assert_eq!(view.wall_mode(), Some(WallMode::Up));
        assert_eq!(view.shown_level(), Some(ShownLevel::Roof));
        crate::user_tools::shutdown_manager();
        display_levels::reset();
        Ok(())
    }
}
