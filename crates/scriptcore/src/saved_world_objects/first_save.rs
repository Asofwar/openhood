//! The first save of a new game starts from the installed world. This gives
//! that world the form of a save, and the writer of all saves does the rest.
//!
//! A save of the original holds the containers that a manager list names and
//! most records of their lots, a few records of the whole world and the Sim
//! service. The rest is read from the installed world:
//! docs/formats/save-world-file.md.

use std::collections::HashSet;

use anyhow::{ensure, Context, Result};
use oh_dbpf::{IndexEntry, Package, PackageWriter, Tgi};
use oh_formats::{
    lot,
    save_metadata::WORLD_FILE_KEY,
    save_native::{
        self,
        route::{ROUTE_GOAL_TYPE, ROUTE_TYPE},
        sacs::DRIVER_TYPE,
        NATIVE_PAYLOAD_KEY,
    },
    saved_outfits,
};

use super::{manager_order, OBJN};
use crate::{household_thumbnails, save_slot::SAVE_OBJECTS_KEY};

/// Records of the whole world that a save holds: the list of the managers, the
/// global layer, the key table of the Sim service, the script graph and one
/// more of the original's.
const WORLD_RECORDS: [Tgi; 5] = [
    manager_order::ROOT_LIST,
    manager_order::GLOBAL_LAYER,
    saved_outfits::KEY_TABLE,
    SAVE_OBJECTS_KEY,
    Tgi {
        type_id: 0x06ce_4804,
        group: 0,
        instance: 1,
    },
];

/// Whether a save leaves this record of a lot in the installed world: its
/// pictures and its look from afar.
fn stays_in_the_world(key: Tgi) -> bool {
    const IMAGE: u32 = 0x00b2_d882;
    const MODEL: u32 = 0x0166_1233;
    const MODEL_LOD: u32 = 0x06dc_847e;
    household_thumbnails::is_image(key)
        || matches!(
            (key.type_id, key.group),
            (IMAGE | oh_formats::types::LOT_OBJECT_TUNING, _)
                | (MODEL, 0x001d_a7e9 | 0x00b0_c507 | 0x7c10_64ca)
                | (MODEL_LOD, 0x0dc2_67b3)
        )
}

/// The running world as a save would hold it, with a `header` and the joined
/// `natives` of all containers. The objects are still those of the file.
pub(crate) fn as_save(world: &Package, header: &[u8], natives: &[u8]) -> Result<Package> {
    check_natives(natives)?;
    let listed: HashSet<_> = manager_order::read(world)?.placements.into_iter().collect();
    let kept = |entry: &IndexEntry| {
        let key = entry.tgi;
        entry.has_stream()
            && (WORLD_RECORDS.contains(&key)
                || key.type_id == saved_outfits::STREAM_TYPE
                || (listed.contains(&key.instance)
                    && (world.is_edited(entry) || !stays_in_the_world(key))))
    };
    let mut output = PackageWriter::new();
    output.add(WORLD_FILE_KEY, header, false)?;
    for (index, entry) in world.entries().iter().enumerate() {
        if !kept(entry) {
            continue;
        }
        let key = entry.tgi;
        ensure!(
            key != NATIVE_PAYLOAD_KEY && key != WORLD_FILE_KEY,
            "the installed world has the record {key} of a save"
        );
        if (key.type_id, key.group) == (OBJN, 0) {
            let bytes = lot::without_trailer(&world.read(entry)?)
                .with_context(|| format!("convert container {:016X}", key.instance))?;
            output.add(key, &bytes, false)?;
        } else {
            output.copy_entry(world, index)?;
        }
    }
    output.add(NATIVE_PAYLOAD_KEY, natives, false)?;
    Ok(Package::from_bytes(output.finish()?)?)
}

/// The writer encodes these kinds anew with the numbers of the joined list.
/// Another one can refer to its own container and is refused.
fn check_natives(natives: &[u8]) -> Result<()> {
    let table = save_native::parse(natives)?;
    for slot in 0..table.len() {
        if let Some(payload) = table.get(slot) {
            ensure!(
                matches!(
                    payload.type_id,
                    ROUTE_TYPE | ROUTE_GOAL_TYPE | DRIVER_TYPE
                ),
                "native object {slot} of the installed world has the type {:08X} and cannot be saved",
                payload.type_id
            );
        }
    }
    Ok(())
}
