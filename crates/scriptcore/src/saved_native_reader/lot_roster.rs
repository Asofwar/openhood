//! The local manager and the global manager have different room predicates.

use std::collections::{HashMap, HashSet};

use super::{
    check_cached, excluded_from_lot, global_room_matches, location_root, lot_exclusion,
    query_cache_mode, with_query_cache, LotExclusion, NativeObjectState, QueryCacheMode,
    QueryCandidates, QueryKind, Reader,
};

pub(super) fn lot_query_candidates(
    lot: u64,
    room: i32,
    kind: QueryKind,
) -> Option<QueryCandidates> {
    QueryCandidates::from_roster(kind, |reader, candidates| match query_cache_mode() {
        QueryCacheMode::Off => lot_candidates_reference(reader, lot, room, candidates),
        QueryCacheMode::On => lot_candidates_cached(reader, lot, room, candidates),
        QueryCacheMode::Check => {
            let mut reference = candidates.clone();
            lot_candidates_reference(reader, lot, room, &mut reference);
            lot_candidates_cached(reader, lot, room, candidates);
            check_cached(candidates, reference, || {
                let entry = match kind {
                    QueryKind::Collect => "Query_GetObjectsOnLot",
                    QueryKind::Count => "Query_CountObjectsOnLot",
                };
                format!("{entry} lot={lot:016X} room={room}")
            });
        }
    })
}

/// Keep a join order even when an item rejoins its saved group. Dropping
/// the override would put it back at its original position in the list.
pub(super) fn transfer_saved(reader: &mut Reader, guid: u64, destination: u64) {
    reader.object_tuning.forget(guid);
    reader.manager_adds += 1;
    reader
        .joined_managers
        .insert(guid, (destination, reader.manager_adds));
    reader.locations.moved(guid);
    #[cfg(native_stubs)]
    {
        reader.list_again(guid);
        super::motion::register_returned(reader, guid);
    }
    reader.touch(guid);
}

/// The same change for a created item. One that no manager held only joins.
#[cfg(native_stubs)]
pub(super) fn transfer_created(reader: &mut Reader, guid: u64, destination: u64) -> bool {
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return false;
    };
    if super::register_created_object(reader, handle, guid, destination, None).is_none() {
        return false;
    }
    reader.object_tuning.forget(guid);
    reader.locations.moved(guid);
    super::motion::place_created(reader, guid);
    super::routes::door_portals::follow(reader, guid, false);
    reader.touch(guid);
    true
}

/// A child in a slot of a moved item takes the lot of the new manager too.
#[cfg(native_stubs)]
pub(super) fn transfer_child(reader: &mut Reader, guid: u64, destination: u64) {
    if let Some(&super::SavedPlacedLocation { level, room, .. }) = reader.locations.get(&guid) {
        let placed = if destination == reader.global_object_group {
            super::SavedPlacedLocation::outside(level)
        } else {
            super::SavedPlacedLocation {
                lot: destination,
                level,
                room,
            }
        };
        reader.locations.insert(guid, placed);
    }
    if !reader.dynamic.contains_key(&guid) {
        transfer_saved(reader, guid, destination);
    } else if !transfer_created(reader, guid, destination) {
        super::record_unimplemented_in(reader, "World_MoveObjectToObjectManager");
    }
}

pub(super) fn return_to_global(reader: &mut Reader, guid: u64) -> bool {
    let Some(&(manager, _)) = reader.joined_managers.get(&guid) else {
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
    transfer_saved(reader, guid, global);
    true
}

fn saved_members(reader: &Reader) -> impl Iterator<Item = (u64, &NativeObjectState)> {
    reader.world.iter().filter_map(|object| {
        let guid = object.guid;
        (object.managed_record.is_some()
            && !reader.dynamic.contains_key(&guid)
            && !reader.joined_managers.contains_key(&guid)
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
        .joined_managers
        .iter()
        .map(|(&id, &(manager, order))| (order, id, manager));
    created
        .chain(moved)
        .filter(|&(_, id, _)| !reader.unmanaged.contains_key(&id))
}

/// All members, including native decorations with no managed proxy.
pub(super) fn contents(reader: &Reader, id: u64) -> Vec<u64> {
    let saved = reader.world.iter().filter_map(|object| {
        (object.group == id
            && !reader.dynamic.contains_key(&object.guid)
            && !reader.joined_managers.contains_key(&object.guid)
            && !reader.unmanaged.contains_key(&object.guid))
        .then_some(object.guid)
    });
    let added = additions(reader)
        .filter_map(|(order, guid, manager)| (manager == id).then_some((order, guid)));
    super::manager_list(saved, added)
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

/// Where an object stands in the order of [`manager_members`]: the saved ones
/// by native number, then those that joined later by their turn.
type Place = (bool, u64, u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GlobalMember {
    id: u64,
    placed: Option<(u64, Option<i32>)>,
    exclusion: LotExclusion,
}

/// The managers' lists, each in the order of the objects' places.
pub(super) struct LotCache {
    /// Reader revisions the lists belong to.
    key: (u64, u64),
    by_group: HashMap<u64, Vec<(Place, u64)>>,
    global: Vec<(Place, GlobalMember)>,
    /// Where each listed object is filed.
    filed: HashMap<u64, (u64, Place)>,
}

/// The manager that lists an object, and its place there.
fn membership(reader: &Reader, handle: u32, object: &NativeObjectState) -> Option<(u64, Place)> {
    let guid = object.guid;
    if reader.unmanaged.contains_key(&guid) {
        return None;
    }
    let (manager, place) = if let Some(dynamic) = reader.dynamic.get(&guid) {
        (dynamic.manager?, (true, dynamic.manager_order, guid))
    } else if let Some(&(manager, order)) = reader.joined_managers.get(&guid) {
        (manager, (true, order, guid))
    } else {
        object.managed_record?;
        (object.group, (false, u64::from(handle), guid))
    };
    (manager != reader.global_object_group || object.location.is_some()).then_some((manager, place))
}

fn global_member(reader: &Reader, object: &NativeObjectState) -> GlobalMember {
    let placed = placement(reader, object);
    let exclusion = if placed.is_none() {
        lot_exclusion(reader, object)
    } else {
        LotExclusion::No
    };
    GlobalMember {
        id: object.guid,
        placed,
        exclusion,
    }
}

fn remove<T>(list: &mut Vec<(Place, T)>, place: Place) {
    if let Ok(at) = list.binary_search_by_key(&place, |(other, _)| *other) {
        list.remove(at);
    }
}

impl LotCache {
    pub(super) fn new(reader: &Reader) -> Self {
        let mut cache = Self {
            key: reader.query_key(),
            by_group: HashMap::new(),
            global: Vec::new(),
            filed: HashMap::with_capacity(reader.world.len()),
        };
        for (handle, object) in reader.world.iter_from(0) {
            let guid = object.guid;
            let Some((manager, place)) = membership(reader, handle, object) else {
                continue;
            };
            cache.filed.insert(guid, (manager, place));
            if manager == reader.global_object_group {
                cache.global.push((place, global_member(reader, object)));
            } else {
                let list = cache.by_group.entry(manager).or_default();
                list.push((place, guid));
            }
        }
        cache.global.sort_unstable_by_key(|&(place, _)| place);
        for list in cache.by_group.values_mut() {
            list.sort_unstable();
        }
        cache
    }

    /// The lists brought up to the present revisions, or `None` when some
    /// change since did not name its object or most of them changed.
    pub(super) fn refreshed(mut self, reader: &Reader) -> Option<Self> {
        let key = reader.query_key();
        if self.key == key {
            return Some(self);
        }
        let changed = reader.changed_since(self.key, &HashSet::new())?;
        // Each change can shift a whole list.
        if changed.len() > 64 + self.filed.len() / 16 {
            return None;
        }
        for guid in changed {
            self.file(reader, guid);
        }
        self.key = key;
        #[cfg(test)]
        self.assert_rebuilt(reader);
        Some(self)
    }

    fn file(&mut self, reader: &Reader, guid: u64) {
        let global = reader.global_object_group;
        let present = reader.world.handle_for_guid(guid).and_then(|handle| {
            let object = reader.world.get(handle)?;
            Some((membership(reader, handle, object)?, object))
        });
        let new = present.map(|(filed, _)| filed);
        let old = self.filed.get(&guid).copied();
        if let Some((manager, place)) = old.filter(|_| old != new) {
            self.filed.remove(&guid);
            if manager == global {
                remove(&mut self.global, place);
            } else if let Some(list) = self.by_group.get_mut(&manager) {
                remove(list, place);
            }
        }
        let Some(((manager, place), object)) = present else {
            return;
        };
        if manager == global {
            // What it answers depends on its Location too.
            let member = global_member(reader, object);
            match self.global.binary_search_by_key(&place, |&(at, _)| at) {
                Ok(at) => self.global[at].1 = member,
                Err(at) => self.global.insert(at, (place, member)),
            }
        } else if old != new {
            let list = self.by_group.entry(manager).or_default();
            let at = list.partition_point(|&(other, _)| other < place);
            list.insert(at, (place, guid));
        }
        self.filed.insert(guid, (manager, place));
    }

    #[cfg(test)]
    pub(super) fn key(&self) -> (u64, u64) {
        self.key
    }

    /// Compares lists brought up to date in part with lists built afresh.
    #[cfg(test)]
    fn assert_rebuilt(&self, reader: &Reader) {
        if super::query_speed::timed() {
            return;
        }
        let fresh = Self::new(reader);
        assert_eq!(self.global, fresh.global, "a global member kept too long");
        let lists = |cache: &Self| {
            let lists = cache.by_group.iter().filter(|(_, list)| !list.is_empty());
            let lists = lists.map(|(&manager, list)| (manager, list.clone()));
            lists.collect::<std::collections::BTreeMap<_, _>>()
        };
        assert_eq!(lists(self), lists(&fresh), "a lot member kept too long");
        assert_eq!(self.filed, fresh.filed, "filed objects");
    }
}

/// Brings the lot lists up to date and compares answers with the reference.
/// `partly` tells whether only the changed objects may be filed again, and
/// `changed` which entries come, go or differ, by GUID.
#[cfg(test)]
pub(super) fn assert_lots_follow(what: &str, partly: bool, changed: &[u64]) {
    use std::collections::{BTreeMap, BTreeSet};

    let entries = |cache: &LotCache| -> BTreeMap<u64, String> {
        let global = cache.global.iter().map(|(_, member)| (member.id, member));
        let global: HashMap<_, _> = global.collect();
        let filed = cache.filed.iter();
        filed
            .map(|(guid, filed)| (*guid, format!("{filed:?} {:?}", global.get(guid))))
            .collect()
    };
    // A failed comparison must not poison the lock for the other tests.
    let (refreshed, before, after, answers) = {
        let readers = super::READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let (refreshed, before, after) = with_query_cache(reader, |cache| {
            let kept = cache.lots.take().expect("lot lists in use");
            let before = entries(&kept);
            let next = kept.refreshed(reader);
            let refreshed = next.is_some();
            let next = next.unwrap_or_else(|| LotCache::new(reader));
            let after = entries(&next);
            cache.lots = Some(next);
            (refreshed, before, after)
        });
        let lots: BTreeSet<_> = reader.lot_ids.iter().copied().collect();
        let asked = lots.into_iter().flat_map(|lot| {
            let rooms = [-1, 0, 1, 3, 15].into_iter();
            rooms.map(move |room| (lot, room))
        });
        let answers: Vec<_> = asked
            .map(|(lot, room)| {
                let answer = |lookup: fn(&Reader, u64, i32, &mut QueryCandidates)| {
                    let mut found = QueryCandidates::default();
                    lookup(reader, lot, room, &mut found);
                    (found.confirmed, found.uncertain)
                };
                let cached = answer(lot_candidates_cached);
                (lot, room, cached, answer(lot_candidates_reference))
            })
            .collect();
        (refreshed, before, after, answers)
    };
    assert_eq!(refreshed, partly, "{what}");
    let known: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let differ = known
        .into_iter()
        .filter(|&id| before.get(id) != after.get(id));
    assert_eq!(differ.copied().collect::<Vec<_>>(), changed, "{what}");
    for (lot, room, cached, reference) in answers {
        assert_eq!(cached, reference, "{what}: lot {lot:X}, room {room}");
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
            candidates
                .confirmed
                .extend(members.iter().map(|&(_, id)| id));
        } else {
            for &(_, id) in members {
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
        for (_, global) in &lots.global {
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
