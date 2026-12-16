//! The placement query is read-only, including for a child already in a slot.

use anyhow::{ensure, Context, Result};
use oh_formats::{
    lot::{self, SlotTable},
    objd, types,
};
use oh_world::native_objects::{NativeObjectState, NativeParent, NativeTransform, SlotAttachment};
use std::io::{self, Write};

use super::super::{record_unimplemented_in, Reader, READERS};
use super::attach::{BAD_CHILD, BAD_PARENT, MISSING_SLOT, NO_COMPONENT};
use super::clearance;

const NOT_CONTAINMENT: i32 = 5;
const TAKEN: i32 = 9;
const INTERSECTION: i32 = 10;
const INCOMPATIBLE: i32 = 11;
const DENIED: i32 = 12;

const APPROVE: u32 = 1;
const OVERRIDE_FLAGS: u32 = 8;
const OVERRIDE_INTERSECTION: u32 = 16;

enum Decision {
    Return(i32),
    Consult(u32),
}

pub(crate) fn can_attach(
    child: u64,
    owner: u64,
    name: u32,
    offset: Option<NativeTransform>,
) -> i32 {
    let entry = if offset.is_some() {
        "Slots_CanAttachToSlotWithOffsetImpl"
    } else {
        "Slots_CanAttachToSlotImpl"
    };
    let link = NativeParent {
        guid: owner,
        slot_hash: name,
        flags: [1, 0],
    };
    let mut reply = None;
    loop {
        let Ok(mut readers) = READERS.lock() else {
            return BAD_CHILD;
        };
        let Some(reader) = readers.active.as_mut() else {
            return BAD_CHILD;
        };
        let handle = match check(reader, child, link, offset, reply) {
            Ok(Decision::Return(status)) => return status,
            Ok(Decision::Consult(handle)) => handle,
            Err(error) => {
                record_unimplemented_in(reader, entry);
                let _ = writeln!(
                    io::stderr().lock(),
                    "Cannot check containment of {child:016X}: {error:#}"
                );
                return 2;
            }
        };
        // Gameplay may call back into the world, including changing the
        // occupants. Re-resolve both IDs and the slot on return.
        drop(readers);
        reply = Some((
            handle,
            crate::save_stream_bridge::slot_placement(child, owner, name),
        ));
    }
}

fn check(
    reader: &Reader,
    child: u64,
    link: NativeParent,
    offset: Option<NativeTransform>,
    reply: Option<(u32, Option<u32>)>,
) -> Result<Decision> {
    use Decision::Return;
    let world = &reader.world;
    let object = |id| world.handle_for_guid(id).and_then(|h| world.get(h));
    let Some(subject) = object(child).filter(|o| o.transform.is_some()) else {
        return Ok(Return(BAD_CHILD));
    };
    let Some(owner) = object(link.guid) else {
        return Ok(Return(BAD_PARENT));
    };
    if subject.spatial.sim || owner.spatial.sim {
        return Ok(Return(0));
    }
    if !owner.has_slots() {
        return Ok(Return(NO_COMPONENT));
    }
    let Some(key) = owner.slot_resource else {
        return Ok(Return(MISSING_SLOT));
    };
    let Some(table) =
        crate::slots::find_slot_resource(key, |bytes| Ok(lot::parse_slot_table(bytes)?))?
    else {
        return Ok(Return(MISSING_SLOT));
    };
    let Some(slot) = table.named_slot(link.slot_hash) else {
        return Ok(Return(MISSING_SLOT));
    };
    let Some(mask) = slot.flags else {
        return Ok(Return(NOT_CONTAINMENT));
    };
    let managed = |o: &NativeObjectState| {
        o.managed_record.is_some()
            || reader
                .dynamic
                .get(&o.guid)
                .is_some_and(|d| d.script.is_some())
    };
    let answer = match reply {
        Some((handle, result)) => {
            ensure!(
                handle == reader.handle,
                "world changed during slot placement"
            );
            result.context("managed slot placement failed")?
        }
        None if managed(subject) && managed(owner) => return Ok(Decision::Consult(reader.handle)),
        None => 0,
    };
    Ok(Return(decide(
        reader, subject, link, offset, &table, mask, answer,
    )?))
}

fn matches(slot: u32, item: u32) -> bool {
    const REQUIREMENTS: u32 = 0x000c_ff38;
    const VERTICAL: u32 = 0x0200_0000;
    let needed = item & REQUIREMENTS;
    (slot | item) & 1 == 0
        && needed != 0
        && (slot ^ item) & VERTICAL == 0
        && (slot & needed) == needed
}

fn item_mask(subject: &NativeObjectState) -> Result<u32> {
    let Some(key) = subject.catalog.filter(|k| k.type_id == types::OBJD) else {
        return Ok(0);
    };
    let Some(data) = crate::object_factory::saved_or_catalog(key)? else {
        return Ok(0);
    };
    Ok(objd::slot_placement_flags(&data)?)
}

fn decide(
    reader: &Reader,
    subject: &NativeObjectState,
    link: NativeParent,
    offset: Option<NativeTransform>,
    table: &SlotTable,
    mask: u32,
    answer: u32,
) -> Result<i32> {
    let world = &reader.world;
    if !world.slot_enabled(link.guid, link.slot_hash) {
        return Ok(MISSING_SLOT);
    }
    if world
        .slot_occupant(link.guid, link.slot_hash)
        .is_some_and(|id| id != subject.guid)
    {
        return Ok(TAKEN);
    }
    if answer & OVERRIDE_INTERSECTION == 0
        && clearance::intersects(reader, subject, link, offset, table)?
    {
        return Ok(INTERSECTION);
    }
    let flags = item_mask(subject)?;
    if answer & OVERRIDE_FLAGS == 0 && !matches(mask, flags) {
        return Ok(INCOMPATIBLE);
    }
    if world
        .slot_attachment_status(subject.guid, link, true)
        .context("broken attachment hierarchy")?
        == SlotAttachment::Cycle
    {
        return Ok(INCOMPATIBLE);
    }
    if answer & APPROVE == 0 {
        return Ok(DENIED);
    }
    // These categories perform an additional placement test in the lot
    // using a world pose and a different exclusion set from the siblings.
    if mask & 0x0c00_1a00 != 0 || flags & 0x0c00_0000 != 0 || subject.spatial.steering {
        clearance::lot(
            reader,
            subject,
            link,
            offset,
            table,
            answer & OVERRIDE_INTERSECTION != 0,
        )
    } else {
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placement_requires_all_selected_bits_and_the_same_vertical_mode() {
        let flags = 0x0200_0028;
        assert!(matches(flags | 0x4000, flags));
        assert!(!matches(flags, 0));
        assert!(!matches(flags | 1, flags));
        assert!(!matches(flags, flags | 1));
        assert!(!matches(flags & !8, flags));
        assert!(!matches(flags & !0x0200_0000, flags));
        assert!(!matches(flags, flags & !0x0200_0000));
    }
}
