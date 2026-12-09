//! Retains the explicitly selected slot until the compatibility probe releases it.

use std::{
    io::{self, Write},
    path::Path,
    sync::Mutex,
};

use oh_formats::save_objects;

use crate::{resources, save_resource_scope, save_slot::IndexedSaveSlot, world_load::index_lots};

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
    let slot = match IndexedSaveSlot::open(Path::new(&path)) {
        Ok(slot) => slot,
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot index the selected save slot: {error:#}"
            );
            return 0;
        }
    };
    let Ok(lots) = index_lots(slot.active_world()) else {
        let _ = writeln!(
            io::stderr().lock(),
            "Cannot parse lot descriptions in the selected save world."
        );
        return 0;
    };
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tIndexed local save ({} world containers, {} DBPF containers, {} entries; selected world: {} lot locations, {} lot descriptions)",
        slot.world_count(),
        slot.package_count(),
        slot.entry_count(),
        lots.lot_locations,
        lots.lot_descriptions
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

pub(crate) fn load(id: u32) -> i8 {
    let Ok(saves) = SAVES.lock() else {
        return 0;
    };
    let Some((active, slot)) = &saves.selected else {
        return 0;
    };
    if *active != id {
        return 0;
    }
    let household = match slot.active_household() {
        Ok(household) => household,
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot read active-household metadata: {error:#}"
            );
            return 0;
        }
    };
    let lot_key = slot
        .active_lot_key(household.lot_id)
        .filter(|_| household.household_id != 0 && household.lot_id != 0);
    let Some(lot_key) = lot_key else {
        let _ = writeln!(
            io::stderr().lock(),
            "The selected save has no resolvable active household and lot references."
        );
        return 0;
    };
    let package = slot.active_world_package();
    // Keep the handle live until the scoped, native-only reads finish.
    let checked =
        save_resource_scope::with_saved_world(package, || resources::read_saved_lot(lot_key));
    if let Err(error) = checked {
        let _ = writeln!(
            io::stderr().lock(),
            "Cannot read the active lot from the saved world: {error:#}"
        );
        return 0;
    }
    let objects = match slot.active_world_objects() {
        Ok(objects) => objects,
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot open saved script objects: {error:#}"
            );
            return 0;
        }
    };
    let graph = match save_objects::parse(&objects) {
        Ok(graph) => graph,
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot index saved script objects: {error}"
            );
            return 0;
        }
    };
    let saved_household = match save_objects::household::read_active_household(&graph, household) {
        Ok(saved_household) => saved_household,
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot match active household in saved script objects: {error}"
            );
            return 0;
        }
    };
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tMatched active household in saved script object graph ({} records, {} classes, {} resource keys, {} members)",
        graph.record_count(),
        graph.class_count(),
        graph.resource_key_count(),
        saved_household.member_count,
    );
    let _ = writeln!(
        io::stderr().lock(),
        "Matched the active household, its members and lot in the selected save. Live world and household state were not restored."
    );
    // The graph is still persisted data until the managed loader restores it.
    0
}
