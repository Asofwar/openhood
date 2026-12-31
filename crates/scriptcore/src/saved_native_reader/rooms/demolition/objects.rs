//! A group can include both saved and newly registered objects.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::Ordering,
};

use anyhow::{anyhow, ensure, Context, Result};

use super::{lot_roster, lot_state, Reader};
use crate::{
    saved_native_reader::{
        destroy_dynamic_in, destroy_saved_in,
        location_events::{finish_removed, pending_destruction, restore_survivors},
        INITIALIZING_READER, READERS,
    },
    saved_world_routing::ClearedLot,
};

pub(super) struct Removal {
    owners: BTreeSet<u64>,
    order: Vec<u64>,
}

// A slot child must disappear first. Never follow parents out of this manager.
fn children_first(parents: &BTreeMap<u64, u64>) -> Result<Vec<u64>> {
    let mut remaining = BTreeMap::<u64, usize>::new();
    for &owner in parents
        .values()
        .filter(|owner| parents.contains_key(*owner))
    {
        *remaining.entry(owner).or_default() += 1;
    }
    let mut order: Vec<_> = parents
        .keys()
        .copied()
        .filter(|guid| !remaining.contains_key(guid))
        .collect();
    let mut index = 0;
    while let Some(guid) = order.get(index) {
        let owner = parents[guid];
        if let Some(count) = remaining.get_mut(&owner) {
            *count -= 1;
            if *count == 0 {
                order.push(owner);
            }
        }
        index += 1;
    }
    ensure!(order.len() == parents.len(), "cyclic lot object slots");
    Ok(order)
}

impl Removal {
    pub(super) fn prepare(reader: &Reader, id: u64) -> Result<Self> {
        let mut protected = BTreeSet::new();
        let mut stack: Vec<_> = reader
            .world
            .iter()
            .filter(|o| o.spatial.sim)
            .map(|o| o.guid)
            .collect();
        while let Some(sim) = stack.pop() {
            if protected.insert(sim) {
                stack.extend(reader.world.children(sim).map(|o| o.guid));
            }
        }
        let mut parents = BTreeMap::new();
        for guid in lot_roster::contents(reader, id) {
            if guid == id || guid == 0 || protected.contains(&guid) {
                continue;
            }
            let object = reader
                .world
                .handle_for_guid(guid)
                .and_then(|h| reader.world.get(h))
                .context("missing lot object")?;
            let parent = object
                .transform
                .and_then(|t| t.parent)
                .map_or(0, |p| p.guid);
            parents.insert(guid, parent);
        }
        ensure!(
            reader.pending_adds_started
                || INITIALIZING_READER.load(Ordering::Acquire) == reader.handle
                || parents.keys().all(|guid| reader.dynamic.contains_key(guid)),
            "unpublished lot objects"
        );
        let order = children_first(&parents)?;
        Ok(Self {
            owners: parents.into_keys().collect(),
            order,
        })
    }

    /// Announce every object while it still exists. The caller must hold no
    /// reader lock, and prepare again: a handler can change the lot.
    pub(super) fn announce(self) -> Vec<u64> {
        for &guid in &self.order {
            pending_destruction(guid);
        }
        self.order
    }

    /// An object that a handler brought to the lot meanwhile was not announced
    /// and stays.
    pub(super) fn announced(mut self, announced: &[u64]) -> Self {
        self.owners.retain(|guid| announced.contains(guid));
        self.order.retain(|guid| announced.contains(guid));
        self
    }

    pub(super) fn apply(
        self,
        reader: &mut Reader,
        id: u64,
        replacement: Option<ClearedLot>,
        proxies: &mut Vec<u64>,
    ) -> Result<()> {
        if let Some(routing) = reader.routing.as_mut() {
            routing.clear_building(id, &self.owners, replacement);
        }
        reader.room_markers.clear_building(id, &self.owners);
        reader.portal_edits.clear_building(id);
        reader.floor_features.get_mut().remove(&id);
        reader.map_tag_lots.remove(&id);
        reader.routes.cache = Default::default();
        reader.terrain_surfaces = Default::default();
        reader.build_changes.bulldozed(id);
        reader.query_revision = reader.query_revision.wrapping_add(1);
        lot_state::worth::invalidate(reader, id);
        for guid in self.order {
            let remove = if reader.dynamic.contains_key(&guid) {
                destroy_dynamic_in(reader, guid)
            } else {
                destroy_saved_in(reader, guid)?
            }
            .context("could not release lot object")?;
            if remove {
                proxies.push(guid);
            }
        }
        Ok(())
    }
}

pub(super) fn notify(removed: &[u64], announced: &[u64]) {
    finish_removed(removed, "World_BulldozeLotImpl");
    restore_survivors(announced);
}

pub(crate) fn clear_objects(id: u64) -> Result<()> {
    fn with<T>(id: u64, f: impl FnOnce(&mut Reader) -> Result<T>) -> Result<T> {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("saved reader lock poisoned"))?;
        f(readers
            .active
            .as_mut()
            .filter(|r| r.lot_ids.contains(&id))
            .context("missing lot")?)
    }
    let announced = with(id, |reader| Removal::prepare(reader, id))?.announce();
    let mut proxies = Vec::new();
    let result = with(id, |reader| {
        Removal::prepare(reader, id)?
            .announced(&announced)
            .apply(reader, id, None, &mut proxies)
    });
    notify(&proxies, &announced);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_nested_items_before_their_owner_without_following_outside_links() {
        let parents = BTreeMap::from([(1, 42), (2, 1), (3, 2), (4, 1)]);
        assert_eq!(children_first(&parents).unwrap(), [3, 4, 2, 1]);
        assert!(children_first(&BTreeMap::from([(1, 2), (2, 1)])).is_err());
    }
}
