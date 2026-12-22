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
        motion,
        terrain::{prepare_lot, prepare_lot_without},
        Reader, SavedNativeReader, READERS,
    },
    built_lots,
    obstruction::query_world,
};
use crate::{
    route_plan::Unsupported,
    route_search::{planner::connectivity::LotConnectivity, world::RouteFilter},
};

/// What the load did about the tables that did not fit.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct EditedLots {
    /// Lots whose walls and floors have other shapes than the saved ones.
    pub(crate) built: Vec<u64>,
    /// The lot and owner of the passages that were taken out, in order.
    pub(crate) removed: BTreeSet<(u64, u64)>,
    pub(crate) rebuilt: Vec<u64>,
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
    let none = BTreeSet::new();
    let tables = query_world(reader, RouteFilter::default(), |world| {
        let mut tables = BTreeMap::new();
        for &id in &lots {
            let owners = stale.get(&id).unwrap_or(&none);
            let fits = world.lot_portals(id, None).map(|map| map.fits_rooms());
            match fits {
                // A lot without routing data has no table either.
                None if owners.is_empty() => {}
                Some(Ok(true)) if owners.is_empty() => {}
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
