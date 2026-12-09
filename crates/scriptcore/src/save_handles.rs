//! Retains the explicitly selected slot until the compatibility probe releases it.

use std::{
    io::{self, Write},
    path::Path,
    sync::Mutex,
};

use anyhow::{anyhow, ensure, Context, Result};
use oh_formats::save_objects;

use crate::{
    resources, save_resource_scope, save_slot::IndexedSaveSlot, save_stream::SaveStream,
    save_stream_bridge, world_load::index_lots,
};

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
    if !matches!(&saves.selected, Some((active, _)) if *active == id) {
        return 0;
    }
    saves.selected = None;
    1
}

pub(crate) fn load(id: u32) -> i8 {
    if let Err(error) = read_saved_objects(id) {
        let _ = writeln!(
            io::stderr().lock(),
            "Could not restore the selected save: {error:#}"
        );
    }
    // The managed probe does not provide active world or native object state.
    0
}

fn read_saved_objects(id: u32) -> Result<()> {
    let saves = SAVES
        .lock()
        .map_err(|_| anyhow!("save lock was poisoned"))?;
    let (_, slot) = saves
        .selected
        .as_ref()
        .filter(|(active, _)| *active == id)
        .context("invalid selected save handle")?;
    let household = slot
        .active_household()
        .context("read active household metadata")?;
    let lot_key = slot
        .active_lot_key(household.lot_id)
        .filter(|_| household.household_id != 0 && household.lot_id != 0)
        .context("no active household or matching active lot")?;
    let package = slot.active_world_package();
    let objects = slot.active_world_objects()?;
    let graph = save_objects::parse(&objects).context("index saved script objects")?;
    let saved_household = save_objects::household::read_active_household(&graph, household)
        .context("match active household in saved script objects")?;
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tMatched active household in saved script object graph ({} records, {} classes, {} resource keys, {} members)",
        graph.record_count(),
        graph.class_count(),
        graph.resource_key_count(),
        saved_household.member_ids.len(),
    );
    let stream = SaveStream::open(objects.into_owned())
        .map_err(|status| anyhow!("could not open the saved object stream ({status})"))?;
    save_resource_scope::with_saved_world(package, || {
        resources::read_saved_lot(lot_key).context("read active lot from the mounted save")?;
        // The stream and mount retain their data throughout managed reentry.
        drop(saves);
        let status = save_stream_bridge::read_objects(&stream, household, &saved_household)?;
        ensure!(status == 1, "managed saved object reader stopped");
        anyhow::bail!("managed object reader returned before native objects were restored")
    })
}
