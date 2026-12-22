//! Lot portal tables that no longer fit the rooms and objects of a save.
//!
//! The original writes the portal tables of every lot with each save.
//! OpenHood writes the walls, rooms, floors and stairs of an edited lot, but
//! leaves its tables as the original wrote them, so in its own saves they
//! describe the lot before the edit.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, Context, Result};
use oh_dbpf::Tgi;

use super::{
    super::{terrain::prepare_lot, Reader, SavedNativeReader, READERS},
    built_lots,
    obstruction::query_world,
    portal_fill, slot_portals,
};
use crate::route_search::world::RouteFilter;

/// What the load did about the tables that did not fit.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct EditedLots {
    /// Lots whose walls and floors have other shapes than the saved ones.
    pub(crate) built: Vec<u64>,
    /// The lot and owner of the passages that were taken out, in order.
    pub(crate) removed: BTreeSet<(u64, u64)>,
    pub(crate) rebuilt: Vec<u64>,
    /// Lots whose tables could not be built. They keep the saved ones.
    pub(crate) refused: Vec<u64>,
}

impl SavedNativeReader {
    /// Brings the portal tables up to date in a save that OpenHood wrote.
    /// `moved` are the objects whose shapes did not fit either.
    pub(crate) fn rebuild_edited_lots(&self, moved: &[u64]) -> Result<EditedLots> {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        let reader = readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == self.handle)
            .context("saved native reader was unmounted")?;
        Ok(rebuild(reader, moved))
    }
}

pub(in crate::saved_native_reader) fn rebuild(reader: &mut Reader, moved: &[u64]) -> EditedLots {
    let mut edited = EditedLots {
        built: built_lots::find(reader),
        ..EditedLots::default()
    };
    let Some(routing) = reader.routing.as_ref() else {
        return edited;
    };
    for (lot, owner) in routing.object_portals() {
        if outdated(reader, lot, owner, moved) {
            edited.removed.insert((lot, owner));
        }
    }
    if let Some(routing) = reader.routing.as_mut() {
        for &(lot, owner) in &edited.removed {
            routing.remove_portals(lot, owner);
            reader.portal_edits.remove(lot, owner);
        }
    }

    // The shapes of a sold object wait for its passages to go.
    if let Some(routing) = reader.routing.as_mut() {
        for &(_, owner) in &edited.removed {
            if reader.world.handle_for_guid(owner).is_none() {
                routing.remove_owner_shapes(owner);
            }
        }
    }

    let emptied: BTreeSet<u64> = edited.removed.iter().map(|&(lot, _)| lot).collect();
    let lots: BTreeSet<u64> = reader
        .routing
        .iter()
        .flat_map(|routing| routing.lots.iter().map(|lot| lot.id()))
        .collect();
    let tables = query_world(reader, RouteFilter::default(), |world| {
        let mut tables = BTreeMap::new();
        for &id in &lots {
            let Some(map) = world.lot_portals(id, None) else {
                continue;
            };
            // Rooms that cannot be read leave the saved tables in use.
            if emptied.contains(&id) || matches!(map.fits_rooms(), Ok(false)) {
                tables.insert(id, prepare_lot(world, id, true));
            }
        }
        Ok(tables)
    });
    let Ok(tables) = tables else {
        edited.refused.extend(emptied);
        return edited;
    };
    for (id, table) in tables {
        match table {
            Ok(table) => {
                reader.portal_edits.mark_lot(id, table.areas.len());
                reader.portal_edits.publish(id, table);
                edited.rebuilt.push(id);
            }
            Err(_) => edited.refused.push(id),
        }
    }
    edited
}

/// Whether the saved passages of the owner are not where it is now.
fn outdated(reader: &Reader, lot: u64, owner: u64, moved: &[u64]) -> bool {
    let object = reader.world.handle_for_guid(owner);
    let Some(object) = object.and_then(|handle| reader.world.get(handle)) else {
        return true;
    };
    if reader.lot_ids.contains(&object.group) && object.group != lot {
        return true;
    }
    moved.binary_search(&owner).is_ok() && adder(object.catalog) == Adder::Script
}

/// Who adds the passages of an object when it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::saved_native_reader) enum Adder {
    /// The scripts of ladders, spiral stairs and the like.
    Script,
    /// OpenHood corrects those of the engine's helpers.
    Helper,
    /// Nothing does that for a door, so a moved one keeps what it has.
    Door,
}

pub(in crate::saved_native_reader) fn adder(catalog: Option<Tgi>) -> Adder {
    if slot_portals::Kind::of_helper(catalog).is_some() {
        Adder::Helper
    } else if portal_fill::may_be_door(catalog) {
        Adder::Door
    } else {
        Adder::Script
    }
}
