//! Focus changes notify the scene and the lot routing manager independently.

use anyhow::Context;

use super::{Reader, READERS};
use crate::lot_focus::LotFocusV1;

pub(super) struct Focus {
    lot: Option<u64>,
    object_hiding: bool,
}

impl Focus {
    pub(super) fn forget(&mut self, id: u64) {
        if self.lot == Some(id) {
            self.lot = Some(0);
        }
    }

    pub(super) fn new() -> Self {
        Self {
            lot: None,
            object_hiding: crate::device_config::get_property(Some("ObjectHiding".into()), 1) != 0,
        }
    }

    fn change(&mut self, lot: u64) -> bool {
        if self.lot.unwrap_or(0) == lot {
            return false;
        }
        self.lot = Some(lot);
        true
    }

    fn snapshot(&self) -> Option<LotFocusV1> {
        let active = crate::display_levels::active_notification();
        active.or(self.lot)?;
        Some(LotFocusV1 {
            active: active.unwrap_or(0),
            focus: self.lot.unwrap_or(0),
            object_hiding: u32::from(self.object_hiding),
        })
    }
}

/// Only a loaded, ordinary lot with a ground floor can need the material pass.
fn excluded_from_terrain(lot: u64) -> Option<bool> {
    let package = crate::save_resource_scope::active_package().ok()??;
    let key = oh_dbpf::Tgi {
        type_id: oh_formats::types::LDES,
        group: 0,
        instance: lot,
    };
    let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
    let bytes = package.read(entry).ok()?;
    let desc = oh_formats::lot::parse_description(&bytes).ok()?;
    let [min, max] = desc.level_range;
    Some(
        desc.houseboat
            || (desc.class == 1 && desc.subtype == Some(0x50))
            || !(min..=max).contains(&0),
    )
}

fn notify_routing(reader: &mut Reader, lot: u64) {
    if lot == 0 || !reader.lot_ids.contains(&lot) {
        return;
    }
    let Some(placement) = reader
        .routing
        .as_ref()
        .and_then(|routing| routing.lots.iter().find(|p| p.id() == lot))
    else {
        return;
    };
    if placement.terrain_footprints_ready(0)
        || excluded_from_terrain(lot) == Some(true)
        || reader
            .routing
            .as_ref()
            .is_some_and(|r| r.grounds().contains_key(&lot))
    {
        return;
    }
    // The game draws the ground of a lot by material when it first needs it,
    // and a record saved before that lacks it.
    let ground = crate::save_resource_scope::active_package()
        .and_then(|package| package.context("no saved world"))
        .and_then(|package| super::rooms::terrain_surface::field::draw(reader, &package, lot));
    match ground {
        Ok(ground) => {
            if let Some(routing) = &mut reader.routing {
                routing.draw_ground(lot, ground);
            }
        }
        Err(error) => {
            if super::sacs::query_trace() {
                eprintln!("FOCUS_FAIL lot={lot:016X} check=ground_contours error={error:#}");
            }
            super::record_unimplemented_in(reader, "World_SetFocusLotImpl");
        }
    }
}

/// The world compares the full id before resolving it to any loaded lot.
pub(crate) fn set_focus_lot(lot: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader.lot_focus.change(lot) {
        notify_routing(reader, lot);
    }
}

/// Moves the focus over every lot. Returns them, and those whose ground was
/// drawn for it.
#[cfg(test)]
pub(crate) fn visit_all() -> anyhow::Result<(usize, usize)> {
    let lots = {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().context("no reader")?;
        reader.lot_ids.iter().copied().collect::<Vec<_>>()
    };
    for &lot in &lots {
        set_focus_lot(lot);
    }
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().context("no reader")?;
    let routing = reader.routing.as_ref().context("no routing")?;
    Ok((lots.len(), routing.grounds().len()))
}

/// # Safety
///
/// A non-null output must be writable for one `LotFocusV1`.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_get_lot_focus_v1(out: *mut LotFocusV1) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Ok(readers) = READERS.lock() else {
        return -1;
    };
    let Some(state) = readers
        .active
        .as_ref()
        .and_then(|reader| reader.lot_focus.snapshot())
    else {
        return 0;
    };
    // SAFETY: the caller provides output storage for a complete snapshot.
    unsafe { out.write_unaligned(state) };
    1
}

#[cfg(test)]
mod tests {
    use super::super::{SavedNativeReader, TEST_WORLD};
    use super::*;

    #[test]
    fn repeated_notifications_compare_both_halves_of_the_lot_id() {
        let mut state = Focus {
            lot: None,
            object_hiding: false,
        };
        assert!(!state.change(0));
        assert!(state.change(1));
        assert!(!state.change(1));
        assert!(state.change(0x100000001));
        assert!(state.change(0));
        assert!(!state.change(0));
    }

    #[test]
    #[allow(unsafe_code)]
    fn focus_roundtrips_without_moving_the_active_lot() -> anyhow::Result<()> {
        let _guard = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = LotFocusV1::default();
        set_focus_lot(7);
        let mounted = SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        assert_eq!(unsafe { openhood_get_lot_focus_v1(&mut state) }, 0);
        super::super::display_level::set_active_lot(8);
        set_focus_lot(u64::MAX);
        assert_eq!(unsafe { openhood_get_lot_focus_v1(&mut state) }, 1);
        assert_eq!((state.active, state.focus), (8, u64::MAX));
        set_focus_lot(0);
        assert_eq!(unsafe { openhood_get_lot_focus_v1(&mut state) }, 1);
        assert_eq!((state.active, state.focus), (8, 0));
        assert_eq!(crate::display_levels::active(), Some(8));
        super::super::display_level::set_active_lot(0);
        assert_eq!(unsafe { openhood_get_lot_focus_v1(&mut state) }, 1);
        assert_eq!((state.active, state.focus), (0, 0));
        assert_eq!(crate::display_levels::active(), None);
        assert!(super::super::can_post_load(mounted.handle()));
        drop(mounted);
        assert_eq!(unsafe { openhood_get_lot_focus_v1(&mut state) }, 0);
        Ok(())
    }
}
