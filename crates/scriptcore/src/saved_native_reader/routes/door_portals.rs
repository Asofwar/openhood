//! Passages of doors, arches and gates.
//!
//! No script asks for them. The original compares them with the door's
//! routing slots each time it registers the footprint of such an object.
use super::{
    super::{footprints::ObjectFootprint, manager_of_object, Reader},
    portal_fill::{catalog_record, has_horse_entries},
    slot_portals::{self, Generated, Marks},
};
use crate::{
    object_factory::override_id, route_plan::Unsupported, route_search::world_slots::local_matrix,
    saved_world_routing::SavedWorldRouting,
};
use oh_dbpf::Tgi;
use oh_formats::{
    lot::{parse_routing_slots, StaticSlot},
    lot_routing::{PortalCost, PortalEndpoint},
    objd, types,
};
use std::{collections::HashMap, sync::Mutex};

/// Logged when the passages of a door cannot be told.
const PASSAGES: &str = "RouteManager.DoorPortals";
/// Logged when a door also has entries for horses.
const HORSES: &str = "RouteManager.DoorHorseEntries";

/// What the engine remembers about doors while the world is mounted.
#[derive(Default)]
pub(crate) struct Doors {
    /// The catalog records read so far, `None` for what is no door.
    records: Mutex<HashMap<Tgi, Option<objd::Routing>>>,
    /// A door that is moved and turned in one step, until it is turned.
    turning: Option<u64>,
}

/// Whether the engine makes passages where such an object stands. Not so for
/// garage doors and the like (bit 20): their script adds them when it opens.
/// [`super::portal_fill`] asks another question, which includes these.
fn has_passages(record: &objd::Routing) -> bool {
    record.object_flags & (1 << 20) == 0 && record.build_categories & 0x4000_010a != 0
}

fn record(reader: &Reader, owner: u64) -> Option<objd::Routing> {
    let object = reader.world.get(reader.world.handle_for_guid(owner)?)?;
    // Every moved Sim asks, so the catalog is read last.
    if object.spatial.sim || object.slot_resource.is_none() {
        return None;
    }
    let key = object.catalog.filter(|key| key.type_id == types::OBJD)?;
    let read = || catalog_record(key).filter(has_passages);
    let mut records = reader.routing.as_ref()?.doors.records.lock().ok()?;
    *records.entry(key).or_insert_with(read)
}

/// Whether the engine makes the passages of this object.
pub(in crate::saved_native_reader) fn owns(reader: &Reader, owner: u64) -> bool {
    record(reader, owner).is_some()
}

/// The footprint of the object was registered where the object stands now.
///
/// A footprint that is merely shown again keeps passages that no longer
/// match a slot (`shown`); after a move they are removed. The original never
/// compares levels. Here a move does, or a door put right above its old place
/// would keep the passage of the old level.
pub(in crate::saved_native_reader) fn follow(reader: &mut Reader, owner: u64, shown: bool) {
    let turning = |routing: &SavedWorldRouting| routing.doors.turning == Some(owner);
    if reader.routing.as_ref().map_or(true, turning) {
        return;
    }
    let routes = match reader.footprints.get(&owner) {
        Some(ObjectFootprint::Loaded(state)) => {
            state.registered && state.routing_areas(false).next().is_some()
        }
        Some(ObjectFootprint::Saved(state)) => state.registered && state.routes(),
        _ => false,
    };
    if !routes {
        return;
    }
    let Some(record) = record(reader, owner) else {
        return;
    };
    let lot = manager_of_object(reader, owner)
        .filter(|&lot| lot != 0 && lot != reader.global_object_group);
    leave_all_but(reader, owner, lot);
    let Some(lot) = lot.filter(|lot| {
        let routing = reader.routing.as_ref();
        routing.is_some_and(|routing| routing.portal_locks.contains_key(lot))
    }) else {
        return;
    };
    let marks = Marks {
        tag: 0xb828,
        one_way: false,
        unmoved: shown,
    };
    let made = passages(reader, owner, lot, &record)
        .and_then(|made| slot_portals::apply(reader, owner, lot, marks, made));
    if made.is_err() {
        refuse(
            reader,
            owner,
            PASSAGES,
            "unknown passages, it keeps its old ones",
        );
    }
}

/// Run `edit`, which moves and then turns the object, and compare its
/// passages only at the end.
pub(in crate::saved_native_reader) fn follow_once<T>(
    reader: &mut Reader,
    owner: u64,
    edit: impl FnOnce(&mut Reader) -> T,
) -> T {
    let turning = |reader: &mut Reader, owner| {
        if let Some(routing) = reader.routing.as_mut() {
            routing.doors.turning = owner;
        }
    };
    turning(reader, Some(owner));
    let result = edit(reader);
    turning(reader, None);
    follow(reader, owner, false);
    result
}

fn refuse(reader: &mut Reader, owner: u64, call: &'static str, reason: &str) {
    if let Some(routing) = reader.routing.as_mut() {
        routing.refuse_once(call, owner, reason);
    }
}

/// The object left its lot and may return. A door loses its passages, those
/// of another object wait for [`enter`].
pub(in crate::saved_native_reader) fn leave(reader: &mut Reader, owner: u64) {
    if owns(reader, owner) {
        leave_all_but(reader, owner, None);
    } else if let Some(routing) = &reader.routing {
        for lot in routing.portal_lots(owner) {
            reader.portal_edits.hide(lot, owner);
        }
    }
}

/// The object returned to its lot.
pub(in crate::saved_native_reader) fn enter(reader: &mut Reader, owner: u64) {
    reader.portal_edits.show(owner);
    follow(reader, owner, false);
}

fn leave_all_but(reader: &mut Reader, owner: u64, stay: Option<u64>) {
    let Some(routing) = reader.routing.as_mut() else {
        return;
    };
    for lot in routing.portal_lots(owner) {
        if Some(lot) != stay && routing.remove_portals(lot, owner) {
            reader.portal_edits.remove(lot, owner);
        }
    }
}

/// The saved doors that have a passage, with their lots, in a fixed order.
#[cfg(test)]
pub(super) fn saved_doors(reader: &Reader) -> Vec<(u64, u64)> {
    let owners = reader.routing.as_ref().unwrap().portal_owners();
    owners
        .into_iter()
        .filter(|&(_, owner)| owns(reader, owner))
        .collect()
}

#[cfg(test)]
pub(super) fn passages_of(
    reader: &mut Reader,
    owner: u64,
    lot: u64,
) -> Result<Vec<Generated>, Unsupported> {
    let record = record(reader, owner).ok_or(Unsupported)?;
    passages(reader, owner, lot, &record)
}

/// One passage for each pair of front and rear slots, counted from zero.
fn passages(
    reader: &mut Reader,
    owner: u64,
    lot: u64,
    record: &objd::Routing,
) -> Result<Vec<Generated>, Unsupported> {
    let object = reader.world.handle_for_guid(owner);
    let object = object.and_then(|handle| reader.world.get(handle));
    let Some(key) = object.ok_or(Unsupported)?.slot_resource else {
        return Ok(Vec::new());
    };
    let slots = crate::slots::find_slot_resource(key, |bytes| Ok(parse_routing_slots(bytes)?))
        .map_err(|_| Unsupported)?
        .unwrap_or_default();
    let pose = reader.world.world_pose(owner).ok_or(Unsupported)?;
    let made: Vec<_> = super::obstruction::query_lots(reader, |world| {
        let view = world.lot(lot).ok_or(Unsupported)?;
        let end = |slot: &StaticSlot| -> Result<PortalEndpoint, Unsupported> {
            let [x, y, z, _] = local_matrix(slot)[3];
            let position = pose.transform_point([x, y, z]);
            let point = view.local(position);
            let level = if view.contains(point) {
                view.nearest_level(point, false)?
            } else {
                let [x, _, z] = position;
                let terrain = world.ground_sample([x, z], 0, false, false, false)?;
                view.nearest_level_over_terrain(point, terrain)?
            };
            Ok(PortalEndpoint {
                x: point.x,
                z: point.z,
                level,
            })
        };
        door_slots(&slots)
            .map(|[front, rear]| {
                let pair = PortalCost {
                    owner,
                    start: end(front)?,
                    end: end(rear)?,
                    cost: 1.,
                };
                Ok(Generated::door(pair, record, record.passage_width >= 2))
            })
            .collect()
    })?;
    if (0..made.len() as u32).any(|door| has_horse_entries(Some(key), door)) {
        refuse(reader, owner, HORSES, "no entries for horses");
    }
    Ok(made)
}

fn door_slots(slots: &[StaticSlot]) -> impl Iterator<Item = [&StaticSlot; 2]> {
    let named = move |door: u32, side: &str| {
        let hash = override_id(&format!("RoutingSlot_Door{door}_{side}"));
        slots.iter().find(|slot| slot.name_hash == hash)
    };
    (0..).map_while(move |door| Some([named(door, "Front")?, named(door, "Rear")?]))
}
