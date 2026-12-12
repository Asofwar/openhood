//! The local manager and the global manager have different room predicates.

use std::collections::HashMap;

use super::{
    check_cached, excluded_from_lot, global_room_matches, location_root, lot_exclusion,
    query_cache_mode, with_query_cache, LotExclusion, NativeObjectState, QueryCacheMode,
    QueryCandidates, Reader,
};

#[derive(Clone, Copy)]
pub(super) enum LotQuery {
    Count,
    Collect,
}

pub(super) fn lot_query_candidates(lot: u64, room: i32, kind: LotQuery) -> Option<QueryCandidates> {
    QueryCandidates::from_reader(|reader, candidates| {
        match query_cache_mode() {
            QueryCacheMode::Off => lot_candidates_reference(reader, lot, room, candidates),
            QueryCacheMode::On => lot_candidates_cached(reader, lot, room, candidates),
            QueryCacheMode::Check => {
                let mut reference = candidates.clone();
                lot_candidates_reference(reader, lot, room, &mut reference);
                lot_candidates_cached(reader, lot, room, candidates);
                check_cached("lot query", candidates, reference);
            }
        }
        // Publication and removal can change without any placement changing.
        // Check the live table after the roster walk, outside the spatial cache.
        let pending = matches!(kind, LotQuery::Collect);
        let available = crate::simulator_table::with(reader.handle, |tables| {
            candidates
                .confirmed
                .retain(|&id| tables.queryable(id, pending));
            candidates
                .uncertain
                .retain(|&id| tables.queryable(id, pending));
        });
        if available.is_none() && !pending {
            if reader.pending_adds_started {
                // Publication has begun but has not supplied the table yet.
                candidates.uncertain.append(&mut candidates.confirmed);
            } else {
                // The published table starts empty, even for registered proxies.
                candidates.confirmed.clear();
                candidates.uncertain.clear();
            }
        }
    })
}

/// Keep a join order even when an item rejoins its saved group. Dropping
/// the override would put it back at its original position in the list.
pub(super) fn transfer_inventory(reader: &mut Reader, guid: u64, destination: u64) {
    reader.manager_adds += 1;
    reader
        .inventory_managers
        .insert(guid, (destination, reader.manager_adds));
    reader.query_revision = reader.query_revision.wrapping_add(1);
}

pub(super) fn return_to_global(reader: &mut Reader, guid: u64) -> bool {
    let Some(&(manager, _)) = reader.inventory_managers.get(&guid) else {
        return false;
    };
    let global = reader.global_object_group;
    if global == 0
        || manager == global
        || !reader.lot_ids.contains(&manager)
        || super::manager_of_object(reader, guid) != Some(manager)
    {
        return false;
    }
    transfer_inventory(reader, guid, global);
    true
}

fn saved_members(reader: &Reader) -> impl Iterator<Item = (u64, &NativeObjectState)> {
    reader.world.iter().filter_map(|object| {
        let guid = object.guid;
        (object.managed_record.is_some()
            && !reader.dynamic.contains_key(&guid)
            && !reader.inventory_managers.contains_key(&guid)
            && !reader.unmanaged.contains_key(&guid))
        .then_some((object.group, object))
    })
}

fn additions(reader: &Reader) -> impl Iterator<Item = (u64, u64, u64)> + '_ {
    let created = reader
        .dynamic
        .iter()
        .filter_map(|(&id, dynamic)| Some((dynamic.manager_order, id, dynamic.manager?)));
    let moved = reader
        .inventory_managers
        .iter()
        .map(|(&id, &(manager, order))| (order, id, manager));
    created
        .chain(moved)
        .filter(|&(_, id, _)| !reader.unmanaged.contains_key(&id))
}

pub(super) fn global_members(reader: &Reader) -> Vec<u64> {
    let global = reader.global_object_group;
    let saved = saved_members(reader)
        .filter_map(|(manager, object)| (manager == global).then_some(object.guid));
    let added = additions(reader)
        .filter_map(|(order, id, manager)| (manager == global).then_some((order, id)));
    super::manager_list(saved, added)
}

/// A manager appends objects in the order they join. World iteration retains
/// the original save order, but newly added objects can change managers.
fn manager_members(reader: &Reader) -> impl Iterator<Item = (u64, &NativeObjectState)> {
    let mut joined: Vec<_> = additions(reader).collect();
    joined.sort_unstable();
    saved_members(reader).chain(joined.into_iter().filter_map(|(_, id, manager)| {
        Some((
            manager,
            reader.world.get(reader.world.handle_for_guid(id)?)?,
        ))
    }))
}

/// A room can be unknown on a known lot. Out-of-world objects have a
/// known room of -1, which cannot match an explicit room filter.
fn placement(reader: &Reader, object: &NativeObjectState) -> Option<(u64, Option<i32>)> {
    let root = location_root(reader, object)?;
    if let Some(placed) = reader.locations.get(&root.guid) {
        return Some((placed.lot, placed.room.map(i32::from)));
    }
    reader
        .resolved_location(root.guid, root.location?)
        .map(|(lot, _, room)| (lot, Some(room)))
}

/// The local manager already selected the lot. Only the room comes from Location.
fn member_room(reader: &Reader, object: &NativeObjectState) -> Option<i32> {
    placement(reader, object)?.1
}

pub(super) fn lot_candidates_reference(
    reader: &Reader,
    lot: u64,
    room: i32,
    candidates: &mut QueryCandidates,
) {
    if lot == 0 || lot == reader.global_object_group || !reader.lot_ids.contains(&lot) {
        return;
    }
    let mut global = Vec::new();
    for (manager, object) in manager_members(reader) {
        if manager == lot {
            match room {
                -1 => candidates.confirmed.push(object.guid),
                _ => match member_room(reader, object) {
                    Some(found) if found == room => candidates.confirmed.push(object.guid),
                    Some(_) => (),
                    None => candidates.uncertain.push(object.guid),
                },
            }
        } else if manager == reader.global_object_group && object.location.is_some() {
            global.push(object);
        }
    }
    if !(-1..=1).contains(&room) {
        return;
    }
    for object in global {
        match placement(reader, object) {
            Some((placed, _)) if placed != lot => (),
            Some(_) if room == -1 => candidates.confirmed.push(object.guid),
            Some((_, Some(saved))) => {
                if global_room_matches(saved, room) {
                    candidates.confirmed.push(object.guid);
                }
            }
            None if excluded_from_lot(reader, object, lot) => (),
            _ => candidates.uncertain.push(object.guid),
        }
    }
}

struct GlobalMember {
    id: u64,
    placed: Option<(u64, Option<i32>)>,
    exclusion: LotExclusion,
}

#[derive(Default)]
pub(super) struct LotCache {
    by_group: HashMap<u64, Vec<u64>>,
    global: Vec<GlobalMember>,
}

impl LotCache {
    pub(super) fn new(reader: &Reader) -> Self {
        let mut cache = Self::default();
        for (manager, object) in manager_members(reader) {
            if manager != reader.global_object_group {
                cache.by_group.entry(manager).or_default().push(object.guid);
            } else if object.location.is_some() {
                let placed = placement(reader, object);
                let exclusion = if placed.is_none() {
                    lot_exclusion(reader, object)
                } else {
                    LotExclusion::No
                };
                cache.global.push(GlobalMember {
                    id: object.guid,
                    placed,
                    exclusion,
                });
            }
        }
        cache
    }
}

pub(super) fn lot_candidates_cached(
    reader: &Reader,
    lot: u64,
    room: i32,
    candidates: &mut QueryCandidates,
) {
    if lot == 0 || lot == reader.global_object_group || !reader.lot_ids.contains(&lot) {
        return;
    }
    with_query_cache(reader, |cache| {
        let lots = cache.lots(reader);
        let members = lots.by_group.get(&lot).map_or(&[][..], Vec::as_slice);
        if room == -1 {
            candidates.confirmed.extend_from_slice(members);
        } else {
            for &id in members {
                let found = reader
                    .world
                    .handle_for_guid(id)
                    .and_then(|handle| reader.world.get(handle))
                    .and_then(|object| member_room(reader, object));
                match found {
                    Some(found) if found == room => candidates.confirmed.push(id),
                    Some(_) => (),
                    None => candidates.uncertain.push(id),
                }
            }
        }
        if !(-1..=1).contains(&room) {
            return;
        }
        for global in &lots.global {
            match global.placed {
                Some((placed_lot, _)) if placed_lot != lot => (),
                Some(_) if room == -1 => candidates.confirmed.push(global.id),
                Some((_, Some(saved))) => {
                    if global_room_matches(saved, room) {
                        candidates.confirmed.push(global.id);
                    }
                }
                None if global.exclusion.excludes(lot) => (),
                _ => candidates.uncertain.push(global.id),
            }
        }
    });
}
