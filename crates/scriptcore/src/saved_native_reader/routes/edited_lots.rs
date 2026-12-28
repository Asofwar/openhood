//! Lot portal tables that no longer fit the rooms and objects of a save.
//!
//! The original writes the portal tables of every lot with each save.
//! OpenHood writes the walls, rooms, floors and stairs of an edited lot, but
//! leaves its tables as the original wrote them, so in its own saves they
//! describe the lot before the edit.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, Context, Result};

use super::{
    super::{
        manager_of_object, motion,
        terrain::{prepare_lot, prepare_lot_without},
        Reader, SavedNativeReader, READERS,
    },
    built_lots, deck_owners, door_portals,
    obstruction::query_world,
};
use crate::{
    route_plan::Unsupported,
    route_search::{planner::connectivity::LotConnectivity, world::RouteFilter},
};

use oh_formats::lot_routing::PortalCost;

/// What the load did about the tables that did not fit.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct EditedLots {
    /// Lots whose walls and floors have other shapes than the saved ones.
    pub(crate) built: Vec<u64>,
    /// The lot and owner of the passages that were taken out, in order.
    pub(crate) removed: BTreeSet<(u64, u64)>,
    pub(crate) rebuilt: Vec<u64>,
    /// The lot and owner of the doors that got other passages, in order.
    pub(crate) doors: BTreeSet<(u64, u64)>,
    /// Lots whose tables could not be checked or built. They keep the saved
    /// ones, with the passages that should have gone.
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

    /// Builds the areas of the pools and platforms that a world of the original
    /// keeps without a shape.
    pub(crate) fn shape_decks(&self) {
        let start = std::time::Instant::now();
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let active = readers.active.as_mut();
        let Some(reader) = active.filter(|reader| reader.handle == self.handle) else {
            return;
        };
        let built = shape_decks(reader);
        if built != EditedLots::default() {
            eprintln!(
                "Built the shapes of pools and platforms in {:.0?}: lots {:016X?}, refused {:016X?}",
                start.elapsed(),
                built.rebuilt,
                built.refused
            );
        }
    }
}

/// The original builds the areas of the pools and platforms of every lot that it
/// loads. A saved shape shows them, but Hidden Springs came without those of its
/// pools: as long as one is unknown, nothing can be placed on its lot.
pub(in crate::saved_native_reader) fn shape_decks(reader: &mut Reader) -> EditedLots {
    let mut built = EditedLots::default();
    settle_decks(reader, &mut built, deck_owners::shape);
    built
}

pub(in crate::saved_native_reader) fn rebuild(reader: &mut Reader, moved: &[u64]) -> EditedLots {
    let mut edited = EditedLots {
        built: built_lots::find(reader),
        ..EditedLots::default()
    };
    let Some(routing) = reader.routing.as_ref() else {
        return edited;
    };
    let mut stale = BTreeMap::<u64, BTreeSet<u64>>::new();
    for (lot, owner) in routing.object_portals() {
        if outdated(reader, lot, owner, moved) {
            stale.entry(lot).or_default().insert(owner);
        }
    }

    // One lot that cannot be built would refuse the routes of the whole world,
    // so nothing changes before its new table is there.
    let lots: BTreeSet<u64> = routing.lots.iter().map(|lot| lot.id()).collect();
    let built: BTreeSet<u64> = edited.built.iter().copied().collect();
    let none = BTreeSet::new();
    let tables = query_world(reader, RouteFilter::default(), |world| {
        let mut tables = BTreeMap::new();
        for &id in &lots {
            let owners = stale.get(&id).unwrap_or(&none);
            let fits = world.lot_portals(id, None).map(|map| map.fits_rooms());
            match fits {
                // A lot without routing data has no table either.
                None if owners.is_empty() => {}
                // New walls or ground can part a room that kept its number.
                Some(Ok(true)) if owners.is_empty() && !built.contains(&id) => {}
                Some(Ok(_)) => {
                    tables.insert(id, prepare_lot_without(world, id, owners));
                }
                None | Some(Err(_)) => {
                    tables.insert(id, Err(Unsupported));
                }
            }
        }
        Ok(tables)
    });
    let Ok(tables) = tables else {
        edited.refused.extend(lots);
        return edited;
    };
    for (id, table) in tables {
        let Ok(table) = table else {
            edited.refused.push(id);
            continue;
        };
        let owners = stale.get(&id).unwrap_or(&none);
        publish(reader, id, owners, table);
        edited
            .removed
            .extend(owners.iter().map(|&owner| (id, owner)));
        edited.rebuilt.push(id);
    }
    edited.refused.extend(close_shapes(reader, &edited.removed));
    follow_doors(reader, moved, &mut edited);
    settle_decks(reader, &mut edited, deck_owners::restore);
    edited
}

/// Puts the new table of a lot in place, with the edits that led to it.
fn publish(reader: &mut Reader, lot: u64, owners: &BTreeSet<u64>, table: LotConnectivity) {
    for &owner in owners {
        if let Some(routing) = reader.routing.as_mut() {
            routing.remove_portals(lot, owner);
        }
        reader.portal_edits.remove(lot, owner);
    }
    reader.portal_edits.mark_lot(lot, table.areas.len());
    reader.portal_edits.publish(lot, table);
}

/// The shapes of a sold object wait for its passages to go. Then the edge of
/// its lot may be free, so that lot is connected once more. Returns the lots
/// where that failed: they keep the table that has the shapes.
fn close_shapes(reader: &mut Reader, removed: &BTreeSet<(u64, u64)>) -> Vec<u64> {
    let mut lots = BTreeSet::new();
    for &(lot, owner) in removed {
        let sold = reader.world.handle_for_guid(owner).is_none();
        let routing = reader.routing.as_mut();
        if sold && routing.is_some_and(|routing| routing.remove_owner_shapes(owner)) {
            lots.insert(lot);
        }
    }
    let mut refused = Vec::new();
    for lot in lots {
        let table = query_world(reader, RouteFilter::default(), |world| {
            prepare_lot(world, lot, true)
        });
        match table {
            Ok(table) => reader.portal_edits.publish(lot, table),
            Err(Unsupported) => refused.push(lot),
        }
    }
    refused
}

/// Gives the doors that were built or moved in play their passages, as the
/// engine did when they were put there. A lot that cannot be built with them
/// goes back to what it had.
fn follow_doors(reader: &mut Reader, moved: &[u64], edited: &mut EditedLots) {
    let mut doors = BTreeMap::<u64, Vec<u64>>::new();
    for &owner in moved {
        if !door_portals::owns(reader, owner) {
            continue;
        }
        let Some(routing) = reader.routing.as_ref() else {
            return;
        };
        let lot = manager_of_object(reader, owner).filter(|lot| reader.lot_ids.contains(lot));
        let mut touched = routing.portal_lots(owner);
        touched.extend(lot);
        if let Some(lot) = lot.filter(|_| touched.iter().all(|id| !edited.refused.contains(id))) {
            doors.entry(lot).or_default().push(owner);
        }
    }
    for (lot, owners) in doors {
        let Some(portals) = reader.routing.as_ref().map(|r| r.portals_on(lot)) else {
            return;
        };
        let edits = reader.portal_edits.lot_edits(lot);
        let passages = |reader: &Reader, owner| -> Vec<PortalCost> {
            let routing = reader.routing.as_ref();
            let owned = routing.map(|r| r.portals_for_owner(lot, owner).copied());
            owned.into_iter().flatten().collect()
        };
        let mut changed = Vec::new();
        for owner in owners {
            let before = passages(reader, owner);
            door_portals::follow(reader, owner, false);
            if passages(reader, owner) != before {
                changed.push((lot, owner));
            }
        }
        if changed.is_empty() {
            continue;
        }
        let table = query_world(reader, RouteFilter::default(), |world| {
            prepare_lot(world, lot, false)
        });
        match table {
            Ok(table) => {
                reader.portal_edits.publish(lot, table);
                edited.doors.extend(changed);
                if let Err(at) = edited.rebuilt.binary_search(&lot) {
                    edited.rebuilt.insert(at, lot);
                }
            }
            Err(Unsupported) => {
                reader.portal_edits.take_back(lot, edits);
                if let Some(routing) = reader.routing.as_mut() {
                    routing.take_back_portals(lot, portals);
                }
                edited.refused.push(lot);
            }
        }
    }
}

/// Brings the platforms and pools of each lot up to date with `settle`, which tells
/// whether something was not there yet. A lot that cannot be built with them gets its passages back.
fn settle_decks(
    reader: &mut Reader,
    edited: &mut EditedLots,
    settle: fn(&mut Reader, u64) -> Result<bool>,
) {
    let lots = deck_owners::lots(reader).unwrap_or_else(|error| {
        eprintln!("Cannot find the saved platforms and pools: {error:#}");
        Vec::new()
    });
    for lot in lots {
        let Some(routing) = reader.routing.as_ref() else {
            return;
        };
        if edited.refused.contains(&lot) {
            continue;
        }
        let portals = routing.portals_on(lot);
        let edits = reader.portal_edits.lot_edits(lot);
        let table = match settle(reader, lot) {
            Ok(false) => continue,
            Ok(true) => query_world(reader, RouteFilter::default(), |world| {
                prepare_lot(world, lot, true)
            }),
            Err(error) => {
                eprintln!("Cannot read the platforms and pools of lot {lot:016X}: {error:#}");
                continue;
            }
        };
        match table {
            Ok(table) => {
                publish(reader, lot, &BTreeSet::new(), table);
                if let Err(at) = edited.rebuilt.binary_search(&lot) {
                    edited.rebuilt.insert(at, lot);
                }
            }
            Err(Unsupported) => {
                reader.portal_edits.take_back(lot, edits);
                if let Some(routing) = reader.routing.as_mut() {
                    routing.take_back_portals(lot, portals);
                }
                edited.refused.push(lot);
            }
        }
    }
}

/// Whether the saved passages of the owner are not where it is now.
fn outdated(reader: &Reader, lot: u64, owner: u64, moved: &[u64]) -> bool {
    let object = reader.world.handle_for_guid(owner);
    let Some(object) = object.and_then(|handle| reader.world.get(handle)) else {
        return true;
    };
    // Something in an inventory is far outside the world.
    let (place, level) = motion::standing_place(reader, owner);
    if reader.lot_ids.contains(&object.group) && object.group != lot
        || place.is_some_and(|place| place != lot)
    {
        return true;
    }
    if !adds_at_start(reader, owner) {
        return false;
    }
    // Without a saved shape nothing tells whether it moved. The script adds
    // the passages again in any case.
    let level = level.map(|level| if level == i32::MAX { 0 } else { level });
    let routing = reader.routing.as_ref();
    moved.binary_search(&owner).is_ok()
        || !level.is_some_and(|level| routing.is_some_and(|r| r.saved_at(owner, lot, level)))
}

/// Whether the script of the object adds its passages each time it starts.
/// Others, such as doors, velvet ropes and the engine's helpers, do not, so
/// after a move they keep what they have.
pub(in crate::saved_native_reader) fn adds_at_start(reader: &Reader, owner: u64) -> bool {
    const CLASSES: [&str; 18] = [
        "Sims3.Gameplay.Abstracts.StaircaseSpiralClassic",
        "Sims3.Gameplay.Abstracts.StaircaseSpiralRailClassic",
        "Sims3.Gameplay.Objects.FirefighterPole",
        "Sims3.Gameplay.Objects.Ladder",
        "Sims3.Gameplay.Objects.HobbiesSkills.Cavaletti",
        "Sims3.Gameplay.Objects.HobbiesSkills.DuckyWaterJump",
        "Sims3.Gameplay.Objects.HobbiesSkills.FireRingJump",
        "Sims3.Gameplay.Objects.HobbiesSkills.FireWallJump",
        "Sims3.Gameplay.Objects.HobbiesSkills.GateJump",
        "Sims3.Gameplay.Objects.HobbiesSkills.OxerJump",
        "Sims3.Gameplay.Objects.HobbiesSkills.ScaryJump",
        "Sims3.Gameplay.Objects.HobbiesSkills.TrainingPosts",
        "Sims3.Gameplay.Objects.HobbiesSkills.TripleBarJump",
        "Sims3.Gameplay.Objects.HobbiesSkills.WallJump",
        "Sims3.Gameplay.Objects.HobbiesSkills.WaterJump",
        "Sims3.Gameplay.Objects.RabbitHoles.HoverTrainStation",
        "Sims3.Gameplay.Objects.RabbitHoles.Subway",
        "Sims3.Gameplay.Objects.TubeElevator",
    ];
    let parts = reader.components.get(&owner);
    let class = parts.and_then(|parts| parts.script_class.as_deref());
    let name = class.and_then(|class| class.split(',').next());
    name.is_some_and(|name| CLASSES.contains(&name.trim()))
}
