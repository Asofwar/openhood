//! Retains the explicitly selected slot until the compatibility probe releases it.

use std::{
    io::{self, Write},
    path::Path,
    sync::Mutex,
};

use crate::save_slot::IndexedSaveSlot;

const SLOT_ID: &str = "openhood-explicit-slot";

struct SaveHandles {
    last_id: u32,
    selected: Option<(u32, IndexedSaveSlot)>,
}

static SAVES: Mutex<SaveHandles> = Mutex::new(SaveHandles {
    last_id: 0,
    selected: None,
});

pub(crate) fn create(id: Option<&str>) -> u32 {
    if id != Some(SLOT_ID) {
        return 0;
    }
    let Some(path) = std::env::var_os("OPENHOOD_BOOT_SAVE") else {
        return 0;
    };
    let Ok(mut saves) = SAVES.lock() else {
        return 0;
    };
    if saves.selected.is_some() {
        return 0;
    }
    let Some(next_id) = saves.last_id.checked_add(1) else {
        return 0;
    };
    let Ok(slot) = IndexedSaveSlot::open(Path::new(&path)) else {
        let _ = writeln!(io::stderr().lock(), "Cannot index the selected save slot.");
        return 0;
    };
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tIndexed local save ({} world containers, {} DBPF containers, {} entries)",
        slot.world_count(),
        slot.package_count(),
        slot.entry_count()
    );
    saves.last_id = next_id;
    saves.selected = Some((next_id, slot));
    next_id
}

pub(crate) fn release(id: u32) -> i8 {
    let Ok(mut saves) = SAVES.lock() else {
        return 0;
    };
    if saves
        .selected
        .as_ref()
        .is_none_or(|(active, _)| *active != id)
    {
        return 0;
    }
    saves.selected = None;
    1
}
