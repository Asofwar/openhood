//! Lots that were rebuilt in play, saved by OpenHood and loaded again.

use super::*;
use crate::{
    route_search::{planner::job::PlanPoint, world::RouteFilter},
    saved_native_reader::{
        add_object_to_managers, destroy_saved, finish_editor_routing, footprints, motion,
        publish_object, remove_portals, route_replay,
        routes::{door_portals, edited_lots, obstruction::query_world},
        set_object_position, stage_catalog_object, tool_edit, CatalogModel, SavedPlacedLocation,
    },
};
use created_shapes::{scratch_slot, write_to};
use oh_world::native_objects::appearance::Appearance;
use std::collections::BTreeSet;

/// What a route search knows about the passages of a lot. The numbers of the
/// passages are left out, since a rebuild may give new ones.
#[derive(Debug, PartialEq)]
struct Table {
    areas: usize,
    /// Owner, ends and areas of each passage, sorted.
    passages: Vec<String>,
    /// How many passages each area has, and its links.
    links: Vec<String>,
}

fn table(lot: u64) -> Table {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let read = query_world(reader, RouteFilter::default(), |world| {
        let map = world.lot_portals(lot, None).ok_or(Unsupported)?;
        let lot = &map.lot.connectivity;
        let mut passages: Vec<_> = lot
            .portal_list
            .iter()
            .map(|p| format!("{:016X} {:?} {:?}", p.owner, p.ends, p.sides))
            .collect();
        passages.sort_unstable();
        let links = lot.areas.iter();
        let links = links.map(|a| format!("{} {:?} {:?}", a.portals.len(), a.components, a.links));
        Ok(Table {
            areas: lot.areas.len(),
            passages,
            links: links.collect(),
        })
    });
    read.unwrap()
}

fn refusals() -> Vec<&'static str> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    reader.unimplemented.keys().copied().collect()
}

pub(super) fn rebuild() -> edited_lots::EditedLots {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let moved = footprints::outdated::register(reader);
    drop(readers);
    rebuild_after(&moved)
}

pub(super) fn rebuild_after(moved: &[u64]) -> edited_lots::EditedLots {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let start = std::time::Instant::now();
    let edited = edited_lots::rebuild(reader, moved);
    eprintln!("EDITED {:?} {edited:016X?}", start.elapsed());
    edited
}

/// The lots that the check on loading built again: these, and those whose walls
/// and floors have other shapes.
fn with_built(edited: &edited_lots::EditedLots, lots: &[u64]) -> Vec<u64> {
    let lots = lots.iter().chain(&edited.built).copied();
    lots.collect::<BTreeSet<_>>().into_iter().collect()
}

/// Nothing was edited in a save of the original. The game itself left one
/// quarter of a tile of one lot out of date. A moved ladder shows that the
/// check does run.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_passages_of_an_original_save_fit_its_lots() {
    options::with_p01(|_| {
        let mut edited = rebuild();
        assert!(edited.built.len() <= 1, "{edited:016X?}");
        assert_eq!(edited.rebuilt, edited.built);
        edited.built.clear();
        edited.rebuilt.clear();
        assert_eq!(edited, edited_lots::EditedLots::default());

        let (lot, owner) = scripted()[0];
        let edited = rebuild_after(&[owner]);
        assert_eq!(edited.removed, [(lot, owner)].into());
        assert_eq!(edited.rebuilt, with_built(&edited, &[lot]));
        assert_eq!(edited.refused, [0; 0]);
        assert_eq!(passages(lot, owner), 0);
    });
}

/// One lot without readable rooms keeps its passages and stops nothing. On the
/// others the passages of a ladder that is on another level now, and of a door
/// that went into an inventory, are taken out.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_lot_that_cannot_be_built_does_not_stop_the_others() {
    options::with_p01(|_| {
        let door = door();
        let owners = scripted();
        eprintln!("SCRIPTED {owners:016X?}");
        let broken = *owners.iter().find(|&&(lot, _)| lot != door.lot).unwrap();
        let raised = *owners.iter().find(|&&(lot, _)| lot != broken.0).unwrap();
        let kept = passages(broken.0, broken.1);
        assert_ne!(kept, 0);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let (lot, level) = motion::standing_place(reader, raised.1);
            assert_eq!(lot, Some(raised.0));
            let place = |lot, level| SavedPlacedLocation {
                lot,
                level,
                room: None,
            };
            let up = place(raised.0, level.unwrap() + 1);
            reader.locations.insert(raised.1, up);
            reader.locations.insert(door.owner, place(0, i32::MAX));
        }
        let package = crate::save_resource_scope::active_package()
            .unwrap()
            .unwrap();
        let rooms = lot::rooms::definition_key(broken.0, 2);
        let mut entries = package.entries().iter();
        let entry = entries.find(|entry| entry.tgi == rooms).unwrap();
        let blank = vec![0; package.read(entry).unwrap().len()];
        crate::save_resource_scope::replace_grids(&package, [(rooms, blank)]).unwrap();

        let edited = rebuild_after(&[broken.1]);
        assert_eq!(edited.refused, [broken.0]);
        assert_eq!(
            edited.removed,
            [raised, (door.lot, door.owner)].into_iter().collect()
        );
        let lots = [raised.0, door.lot];
        assert_eq!(edited.rebuilt, with_built(&edited, &lots));
        // Every search reads the tables of all lots.
        assert_eq!(passages(broken.0, broken.1), kept);
        assert_eq!(passages(raised.0, raised.1), 0);
        assert_eq!(passages(door.lot, door.owner), 0);
        assert_eq!(refusals(), [""; 0]);
    });
}

/// A door that leads from a room into the open, on the ground.
struct Door {
    lot: u64,
    owner: u64,
    /// The tile in front of it in the room.
    tile: [i32; 2],
    outside: PlanPoint,
    inside: PlanPoint,
}

/// The first such door of the world, with nothing else in its room's tile.
fn door() -> Door {
    let lots = {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        routing.lots.iter().map(|lot| lot.id()).collect()
    };
    door_on(lots).expect("a door into the open")
}

fn door_on(ids: Vec<u64>) -> Option<Door> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let found = query_world(reader, RouteFilter::default(), |world| {
        for id in ids {
            let Some(map) = world.lot_portals(id, None) else {
                continue;
            };
            let plot = lot_placement(reader, id);
            for portal in &map.lot.connectivity.portal_list {
                let parts = reader.components.get(&portal.owner);
                let class = parts.and_then(|parts| parts.script_class.as_deref());
                let door = class.is_some_and(|class| class.contains(".Door"));
                let ground = portal.ends.iter().all(|end| end.level == 0);
                let Some(inner) = portal.sides.iter().position(|&side| side > 16) else {
                    continue;
                };
                if !door || !ground || portal.sides[1 - inner] != 4 {
                    continue;
                }
                let world = |i: usize| {
                    let [x, _, z] = plot.local_to_world([portal.ends[i].x, 0., portal.ends[i].z]);
                    PlanPoint { x, z, level: 0 }
                };
                return Ok(Some(Door {
                    lot: id,
                    owner: portal.owner,
                    tile: [portal.ends[inner].x, portal.ends[inner].z].map(|v| v.floor() as i32),
                    outside: world(1 - inner),
                    inside: world(inner),
                }));
            }
        }
        Ok(None)
    });
    found.unwrap()
}

fn lot_placement(
    reader: &crate::saved_native_reader::Reader,
    id: u64,
) -> lot_routing::LotPlacement {
    let lots = &reader.routing.as_ref().unwrap().lots;
    *lots.iter().find(|lot| lot.id() == id).unwrap()
}

/// Status and passages of a walk through the door.
fn walk(door: &Door) -> (Result<u32, &'static str>, Vec<u64>) {
    let plan = route_replay::TracedPlan {
        start: door.outside,
        goal: door.inside,
        flags: 0x0100_8000,
        mode: 3,
    };
    let mut answer = None;
    route_replay::replay(&[plan], |_, done| {
        let owners = done
            .nodes
            .iter()
            .map(|node| node.2)
            .filter(|&owner| owner != 0);
        answer = Some((done.status, owners.collect()));
    });
    answer.unwrap()
}

/// Ladders, spiral stairs and others whose scripts add their passages at start.
fn scripted() -> Vec<(u64, u64)> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let mut found: Vec<_> = reader.routing.as_ref().unwrap().object_portals().collect();
    found.retain(|&(_, owner)| {
        edited_lots::adds_at_start(reader, owner) && reader.world.children(owner).next().is_none()
    });
    found.sort_unstable();
    found.dedup();
    found
}

fn passages(lot: u64, owner: u64) -> usize {
    let owner = format!("{owner:016X}");
    let all = table(lot).passages;
    all.iter().filter(|row| row.starts_with(&owner)).count()
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn a_lot_edited_before_a_save_has_its_rooms_and_passages_after_it() {
    let slot = scratch_slot("edited-lot");
    let mut saved = None;
    options::with_p01(|_| {
        let door = door();
        let untouched = table(door.lot);
        let route = walk(&door);
        assert!(route.1.contains(&door.owner), "{route:?}");

        let mode = |editing| {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.portal_edits.mode(editing, door.lot);
        };
        mode(true);
        tool_edit::wall_in(door.lot, door.tile, 0).unwrap();
        finish_editor_routing();
        mode(false);
        let edited = table(door.lot);
        assert_ne!(edited, untouched);

        let owners = scripted();
        eprintln!("SCRIPTED {owners:016X?}");
        let others = owners.iter().filter(|&&(lot, _)| lot != door.lot);
        let mut others = others.copied();
        let (moved, sold) = (others.next().unwrap(), others.next().unwrap());
        // The script takes the passages out before the object moves or goes.
        assert_eq!(remove_portals(moved.1), 1);
        let [x, y, z] = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            reader.world.world_pose(moved.1).unwrap().position
        };
        set_object_position(moved.1, [x + 1., y, z]);
        assert_eq!(remove_portals(sold.1), 1);
        // Only a world that finished loading gives up its objects.
        let started = |started| {
            let mut readers = READERS.lock().unwrap();
            readers.active.as_mut().unwrap().pending_adds_started = started;
        };
        started(true);
        assert!(destroy_saved(sold.1).unwrap().is_some());
        started(false);
        let route = walk(&door);
        let rooms = rooms_of(door.lot);
        assert_eq!(refusals(), [""; 0]);
        write_to(&slot);
        saved = Some((door, untouched, edited, route, rooms, moved, sold));
    });
    let (door, untouched, edited, route, rooms, moved, sold) = saved.unwrap();
    options::with_save(&slot, |_| {
        assert_eq!(rooms_of(door.lot), rooms);
        // This is what the routing data of the first save says.
        assert_eq!(table(door.lot), untouched);
        assert_ne!(passages(moved.0, moved.1), 0);
        assert_ne!(passages(sold.0, sold.1), 0);

        let found = rebuild();
        assert_eq!(table(door.lot), edited);
        assert_eq!(walk(&door), route);
        assert_eq!(passages(moved.0, moved.1), 0);
        assert_eq!(passages(sold.0, sold.1), 0);
        assert_eq!(found.removed, [moved, sold].into());
        assert_eq!(found.refused, [0; 0]);
        let lots = [door.lot, moved.0, sold.0];
        assert_eq!(found.rebuilt, with_built(&found, &lots));
        // A later edit starts from the new tables, not from the saved ones.
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.portal_edits.remove(door.lot, 0x77);
        }
        assert_eq!(table(door.lot).passages, edited.passages);
        assert_eq!(refusals(), [""; 0]);
    });
    std::fs::remove_dir_all(&slot).unwrap();
}

/// An object that was sold, but can still come back by undo, is not in the save.
/// Its passages are in the routing data all the same.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn a_save_between_sale_and_undo_brings_no_passage_back() {
    let slot = scratch_slot("suspended");
    let mut saved = None;
    options::with_p01(|_| {
        let sold = scripted()[0];
        let before = table(sold.0);
        let suspended = tool_edit::suspend(sold.1);
        assert_eq!(passages(sold.0, sold.1), 0);
        write_to(&slot);
        tool_edit::restore_suspended(suspended);
        assert_eq!(table(sold.0), before);
        assert_ne!(passages(sold.0, sold.1), 0);
        assert_eq!(refusals(), [""; 0]);
        saved = Some(sold);
    });
    let sold = saved.unwrap();
    options::with_save(&slot, |_| {
        {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            assert!(reader.world.handle_for_guid(sold.1).is_none());
        }
        assert_ne!(passages(sold.0, sold.1), 0);
        let found = rebuild();
        assert_eq!(found.removed, [sold].into());
        assert_eq!(found.rebuilt, with_built(&found, &[sold.0]));
        assert_eq!(found.refused, [0; 0]);
        assert_eq!(passages(sold.0, sold.1), 0);
        assert_eq!(refusals(), [""; 0]);
    });
    std::fs::remove_dir_all(&slot).unwrap();
}

/// A door bought in play has no passage in the routing data of the first save,
/// and a moved one has that of its old place.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn doors_placed_before_a_save_have_their_passages_after_it() {
    let made = |lot, owner| {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let owned = routing.portals_for_owner(lot, owner);
        // The save rounds the poses.
        let round = |p: &lot_routing::PortalCost| {
            let ends = [p.start, p.end].map(|end| {
                let place = [end.x, end.z].map(|v| (v * 100.).round() as i32);
                (place, end.level)
            });
            ends
        };
        let mut owned: Vec<_> = owned.map(round).collect();
        owned.sort_unstable();
        owned
    };
    let slot = scratch_slot("placed-doors");
    let mut saved = None;
    options::with_p01(|_| {
        let doors: Vec<_> = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let mut owned: Vec<_> = reader.routing.as_ref().unwrap().object_portals().collect();
            owned.sort_unstable();
            owned.dedup();
            owned.retain(|&(_, owner)| {
                door_portals::owns(reader, owner) && reader.world.children(owner).next().is_none()
            });
            owned
        };
        let (model, moved) = (doors[0], doors[1]);
        let old = made(moved.0, moved.1);
        let (staged, home) = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let handle = reader.world.handle_for_guid(model.1).unwrap();
            let object = reader.world.get(handle).unwrap();
            let footprint = match reader.footprints.get(&model.1) {
                Some(footprints::ObjectFootprint::Saved(saved)) => saved.resources,
                Some(footprints::ObjectFootprint::Loaded(state)) => state.resources,
                _ => panic!("{:016X} has no saved footprint", model.1),
            };
            let copy = CatalogModel {
                visual: object.visual,
                slots: Some(object.slot_resource),
                footprint: Some(footprint),
                has_transform: true,
                appearance: Appearance::from_catalog(true, true),
                steering: None,
                lighting: None,
            };
            let home = reader.world.world_pose(model.1).unwrap().position;
            ((object.catalog.unwrap(), copy), home)
        };
        let staged = stage_catalog_object(staged.0, staged.1, Default::default()).unwrap();
        let bought = staged.guid;
        assert!(publish_object(staged));
        let at = [home[0] + 1., home[1], home[2]];
        assert_eq!(add_object_to_managers(bought, 0, at, [0., 0., 1.]), 1);
        set_object_position(bought, at);
        let [x, y, z] = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            reader.world.world_pose(moved.1).unwrap().position
        };
        set_object_position(moved.1, [x + 1., y, z]);
        let bought = (model.0, bought);
        let new = [bought, moved].map(|door| made(door.0, door.1));
        assert!(new.iter().all(|new| !new.is_empty()));
        assert_ne!(new[1], old);
        assert_eq!(refusals(), [""; 0]);
        write_to(&slot);
        saved = Some((bought, moved, old, new));
    });
    let (bought, moved, old, new) = saved.unwrap();
    options::with_save(&slot, |_| {
        assert!(made(bought.0, bought.1).is_empty());
        assert_eq!(made(moved.0, moved.1), old);
        let found = rebuild();
        assert_eq!([bought, moved].map(|door| made(door.0, door.1)), new);
        for (door, new) in [bought, moved].into_iter().zip(&new) {
            assert_eq!(passages(door.0, door.1), new.len());
        }
        assert_eq!(found.doors, [bought, moved].into());
        assert_eq!(found.refused, [0; 0]);
        assert_eq!(refusals(), [""; 0]);
    });
    std::fs::remove_dir_all(&slot).unwrap();
}

/// The room grids and the walls of a lot.
fn rooms_of(lot: u64) -> Vec<Vec<u8>> {
    let package = crate::save_resource_scope::active_package()
        .unwrap()
        .unwrap();
    let grids = (0..3).map(|definition| lot::rooms::definition_key(lot, definition));
    let walls = Tgi {
        type_id: types::LOT_WALL,
        group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
        instance: lot,
    };
    let read = |key: Tgi| {
        let mut entries = package.entries().iter();
        let entry = entries.find(|entry| entry.tgi == key).unwrap();
        package.read(entry).unwrap().into_owned()
    };
    grids.chain([walls]).map(read).collect()
}

/// The whole table of a lot as a search sees it.
fn whole_table(lot: u64) -> crate::route_search::planner::connectivity::LotConnectivity {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let read = query_world(reader, RouteFilter::default(), |world| {
        let map = world.lot_portals(lot, None).ok_or(Unsupported)?;
        Ok((*map.lot.connectivity).clone())
    });
    read.unwrap()
}

/// Whether the next search has to build anything on the lot.
fn waits(lot: u64) -> bool {
    let readers = READERS.lock().unwrap();
    let edits = &readers.active.as_ref().unwrap().portal_edits;
    let waits = edits.pending().any(|id| id == lot);
    waits
}

/// Forgets the table, so that the next search builds every area again.
fn forget_table(lot: u64) {
    let areas = whole_table(lot).areas.len();
    let mut readers = READERS.lock().unwrap();
    let edits = &mut readers.active.as_mut().unwrap().portal_edits;
    edits.mark_lot(lot, areas);
}

fn editing(lot: u64, editing: bool) {
    let mut readers = READERS.lock().unwrap();
    let edits = &mut readers.active.as_mut().unwrap().portal_edits;
    edits.mode(editing, lot);
}

/// Leaves build mode after new ground, which builds every area once.
fn leave_new_ground(lot: u64) {
    editing(lot, true);
    {
        let mut readers = READERS.lock().unwrap();
        let routing = readers.active.as_mut().unwrap().routing.as_mut();
        routing.unwrap().dirty_lots.insert(lot);
    }
    finish_editor_routing();
}

/// When build mode ends, the scripts give every door its cost again. That and
/// other changes of a passage must not cost each later search the whole lot.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_changed_passage_leaves_the_table_of_its_lot_ready() {
    use crate::saved_native_reader::{
        rooms::changes::door_lock, set_portal_cost, set_portal_permissions,
    };
    options::with_p01(|_| {
        let door = door();
        // Its passage lies inside one area, so a tunnel has the cost as well.
        let inner = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let lots = reader.routing.as_ref().unwrap().lots.iter();
            let lots: Vec<_> = lots.map(|lot| lot.id()).collect();
            let found = query_world(reader, RouteFilter::default(), |world| {
                Ok(lots.into_iter().find_map(|id| {
                    let map = world.lot_portals(id, None)?;
                    let mut portals = map.lot.connectivity.portal_list.iter();
                    let inner = portals.find(|p| {
                        let object = reader.world.handle_for_guid(p.owner);
                        let object = object.and_then(|handle| reader.world.get(handle));
                        p.sides[0] == p.sides[1]
                            && p.sides[0] != u16::MAX
                            && object.is_some_and(|object| object.group == id)
                    })?;
                    Some((id, inner.owner))
                }))
            });
            found.unwrap().expect("a passage inside an area")
        };
        for (lot, owner) in [(door.lot, door.owner), inner] {
            leave_new_ground(lot);
            assert!(!waits(lot));
            let ready = |changed: &str| {
                assert!(!waits(lot), "{changed}");
                let kept = whole_table(lot);
                assert!(kept.tunnels_built && kept.areas.iter().all(|area| area.connected));
                let route = walk(&door);
                forget_table(lot);
                assert_eq!(whole_table(lot), kept, "{changed}");
                assert_eq!(walk(&door), route, "{changed}");
                assert!(!waits(lot), "{changed}");
                kept
            };
            let first = ready("ground");
            assert_eq!(set_portal_cost(owner, 77.), 1);
            let costly = ready("cost");
            assert_ne!(costly, first);
            let tunnels = |cost: f32| {
                let shapes = costly.footprints.iter();
                shapes.filter(|shape| shape.cost == cost).count()
            };
            assert_eq!(tunnels(77.) != 0, owner == inner.1);
            assert_eq!(set_portal_permissions(owner, 0x100), 1);
            assert_ne!(ready("permissions"), costly);
            // The first search after these builds the table and keeps it.
            door_lock(owner, true);
            assert!(waits(lot));
            whole_table(lot);
            ready("lock");
            assert_eq!(remove_portals(owner), 1);
            assert!(waits(lot));
            whole_table(lot);
            ready("removed");
        }
        assert_eq!(refusals(), [""; 0]);
    });
}

/// Prints what a route through a door costs once the door has another cost.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_time_of_a_route_after_a_door_changed_its_cost() {
    options::with_p01(|_| {
        let mut lots: Vec<_> = {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            let size = |[.., width, depth]: [f32; 4]| width * depth;
            let lots = routing.lots.iter();
            lots.map(|lot| (size(lot.local_bounds()), lot.id()))
                .collect()
        };
        lots.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut lots = lots.into_iter();
        let door = lots.find_map(|(_, lot)| door_on(vec![lot])).unwrap();
        let time = |what: &str| {
            for _ in 0..3 {
                let start = std::time::Instant::now();
                let route = walk(&door);
                eprintln!(
                    "COST lot={:016X} {what} {:?} {:?}",
                    door.lot,
                    start.elapsed(),
                    route.0
                );
            }
        };
        time("saved");
        leave_new_ground(door.lot);
        time("left");
        assert_eq!(
            crate::saved_native_reader::set_portal_cost(door.owner, 3.),
            1
        );
        time("cost");
        forget_table(door.lot);
        time("built once");
        // Build mode keeps no table, as every change did before.
        editing(door.lot, true);
        forget_table(door.lot);
        time("built each time");
        editing(door.lot, false);
    });
}
