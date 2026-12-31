//! Platforms and pools that are built, changed and taken away in play.

use std::collections::{BTreeMap, BTreeSet};

use oh_formats::{
    catalog_foundation::FOUNTAIN,
    lot::{floors, managers},
};

use super::*;
use crate::user_tools::PlayMode;
use crate::{
    catalog_products::lists,
    display_levels,
    object_factory::test_proxies,
    route_search::{world::FULL_READS, world_candidate::OtherAreas},
    save_resource_scope::active_package,
    saved_native_reader::{
        display_level, finish_editor_routing,
        footprints::{self, ObjectFootprint, ENABLE_CHANGED, ENABLE_UNCHANGED},
        rooms::features,
        routes::{deck_owners, edited_lots},
        tool_edit::structure::{self, pools::POOL},
    },
};
use created_shapes::{scratch_slot, write_to};

extern "system" fn made(_: u64, _: *const u8, _: usize) -> i32 {
    1
}

extern "system" fn removed(_: u64) -> i32 {
    1
}

fn resource(key: Tgi) -> Option<Vec<u8>> {
    let package = active_package().unwrap().unwrap();
    let mut entries = package.entries().iter();
    let entry = entries.find(|entry| entry.tgi == key && entry.has_stream())?;
    Some(package.read(entry).unwrap().into_owned())
}

fn listed(lot: u64, type_id: u32) -> Option<Vec<u8>> {
    resource(Tgi {
        type_id,
        group: 0,
        instance: lot,
    })
}

/// The owners of the platforms of a lot, in the order of its list.
fn owners(lot: u64) -> Vec<u64> {
    managers::platform_owners(&listed(lot, managers::PLATFORMS_TYPE).unwrap()).unwrap()
}

/// The owners of the pools and built fountains of a lot.
fn pools(lot: u64) -> Vec<u64> {
    listed(lot, managers::POOLS_TYPE).map_or(Vec::new(), |raw| managers::pool_owners(&raw).unwrap())
}

fn passages(lot: u64, owner: u64) -> usize {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    routing.portals_for_owner(lot, owner).count()
}

/// How many obstacles the shape of the owner has around its sides.
fn rims(owner: u64) -> usize {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get(&owner) else {
        panic!("no areas");
    };
    let routing = reader.routing.as_ref().unwrap();
    assert!(!routing.stale_shapes().contains(&owner));
    state.shape_outlines(false, 0)[0].len()
}

fn refusals() -> Vec<(&'static str, u64)> {
    let readers = READERS.lock().unwrap();
    let calls = &readers.active.as_ref().unwrap().unimplemented;
    calls.iter().map(|(&n, &count)| (n, count as u64)).collect()
}

fn exists(owner: u64) -> bool {
    let readers = READERS.lock().unwrap();
    let world = &readers.active.as_ref().unwrap().world;
    world.handle_for_guid(owner).is_some()
}

fn lane(side: &str, lane: usize) -> u32 {
    lane_of("Platform", side, lane)
}

fn lane_of(kind: &str, side: &str, lane: usize) -> u32 {
    crate::object_factory::override_id(&format!("RoutingSlot_{kind}_{side}{lane}"))
}

/// Opens and closes both areas of every lane of the owner.
fn switch_lanes(owner: u64, lanes: usize) {
    switch_lanes_of("Platform", owner, lanes);
}

fn switch_lanes_of(kind: &str, owner: u64, lanes: usize) {
    for at in 0..lanes {
        for side in ["Outside", "Inside"] {
            for to in [true, false] {
                let answer = footprints::enable(owner, lane_of(kind, side, at), to);
                assert_eq!(answer, ENABLE_CHANGED, "{side}{at}");
            }
        }
    }
    let beyond = footprints::enable(owner, lane_of(kind, "Outside", lanes), true);
    assert_eq!(beyond, ENABLE_UNCHANGED);
}

/// The first tile of 7 by 3 free tiles on the ground of a lot, away from its
/// edges, decks, walls and rooms.
fn place() -> (u64, [u32; 2]) {
    place_over(0)
}

/// Such a place with as many free levels below it.
fn place_over(depth: u32) -> (u64, [u32; 2]) {
    place_on(&lots(), depth).expect("a free place")
}

/// Such a place on one of these lots.
fn place_on(lots: &[u64], depth: u32) -> Option<(u64, [u32; 2])> {
    for &lot in lots {
        let Some(description) = resource(Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot,
        }) else {
            continue;
        };
        let description = lot::parse_description(&description).unwrap();
        if !description.build_buy_enabled {
            continue;
        }
        let ground = u32::try_from(-description.level_range[0]).unwrap();
        if ground < depth {
            continue;
        }
        let deck = resource(floors::deck_foundation_key(lot)).unwrap();
        let deck = floors::DeckFoundationLayer::parse(&deck).unwrap();
        let grids = [0, 2].map(|d| resource(lot::rooms::definition_key(lot, d)).unwrap());
        let grids = grids.each_ref().map(|g| lot::rooms::parse(g).unwrap());
        let free = |x: u32, z: u32| {
            let at = [x as f32 + 0.5, z as f32 + 0.5];
            (ground - depth..=ground).all(|layer| {
                deck.products([x as i32, z as i32], layer) == Some([-1; 4])
                    && grids.iter().all(|grid| grid.room(at, layer) == Some(0))
            })
        };
        let [width, depth] = description.dimensions;
        for x in 2..width.saturating_sub(11) {
            for z in 2..depth.saturating_sub(7) {
                let mut around = (x - 2..x + 9).flat_map(|x| (z - 2..z + 5).map(move |z| (x, z)));
                if around.all(|(x, z)| free(x, z)) {
                    return Some((lot, [x, z]));
                }
            }
        }
    }
    None
}

fn lots() -> Vec<u64> {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    routing.lots.iter().map(|lot| lot.id()).collect()
}

fn edit(lot: u64, tiles: &[[u32; 2]], build: bool) -> impl Fn(bool) {
    let change = structure::deck_in(lot, tiles, 0, build.then_some(FOUNTAIN));
    settle(lot, true);
    move |redo| {
        change(redo);
        settle(lot, true);
    }
}

fn settle(lot: u64, movable: bool) {
    assert!(deck_owners::settle(lot, |_| movable));
}

fn mode(editing: bool, lot: u64) {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.portal_edits.mode(editing, lot);
}

/// The passages and areas that this engine builds are those of the original.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_deck_owners_of_an_original_save_need_no_change() {
    options::with_p01(|_| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let ids = reader.routing.as_ref().unwrap().lots.iter();
        for lot in ids.map(|lot| lot.id()).collect::<Vec<_>>() {
            assert!(!deck_owners::restore(reader, lot).unwrap(), "{lot:016X}");
        }
        drop(readers);
        // Every owner was compared.
        let found = lots()
            .into_iter()
            .map(|lot| deck_owners::unmatched(lot).unwrap());
        let [rows, lost] = found.fold([0; 2], |[a, b], [c, d]| [a + c, b + d]);
        assert!(rows > 0);
        assert_eq!(lost, 0);
    });
}

/// Leaves the lists of a lot with a version and no rows, as in the library.
fn place_anew(lot: u64) {
    let package = active_package().unwrap().unwrap();
    let lists = deck_owners::lists_without_owners(lot).map(|(key, bytes)| (key, Some(bytes)));
    let changed = lists.iter().map(|list| list.0).collect();
    let next = package.with_overlay(lists).unwrap();
    crate::save_resource_scope::install_lot(&package, next, &changed, || Some(())).unwrap();
}

/// The first tile and room of each row of both lists, and the owners.
fn rows(lot: u64) -> (Vec<Vec<u8>>, BTreeSet<u64>) {
    let lists = [managers::PLATFORMS_TYPE, managers::POOLS_TYPE].map(|list| listed(lot, list));
    let rows = lists
        .iter()
        .flatten()
        .flat_map(|raw| raw[8..].chunks_exact(14));
    let owner = |row: &[u8]| u64::from_le_bytes(row[6..].try_into().unwrap());
    rows.map(|row| (row[..6].to_vec(), owner(row))).unzip()
}

/// The lots of the save whose platforms, pools and fountains all have owners.
fn owned_lots() -> Vec<u64> {
    let mut lots = lots();
    lots.retain(|&lot| {
        let [rows, lost] = deck_owners::unmatched(lot).unwrap();
        rows > 0 && lost == 0
    });
    assert!(!lots.is_empty());
    lots
}

/// The owners that came with the lot belong to the world it came from.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_lot_placed_from_the_library_gets_new_owners() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|_| {
        {
            let mut readers = READERS.lock().unwrap();
            readers.active.as_mut().unwrap().pending_adds_started = true;
        }
        let mut fountains = 0;
        for lot in owned_lots() {
            let of_fountains = |owners: &BTreeSet<u64>| {
                let kept = |owner: &&u64| deck_owners::is_fountain(**owner);
                owners.iter().filter(kept).copied().collect::<Vec<_>>()
            };
            let laid = |owners: &BTreeSet<u64>| -> usize {
                owners.iter().map(|&owner| passages(lot, owner)).sum()
            };
            let (places, old) = rows(lot);
            let before = laid(&old);
            let old_fountains = of_fountains(&old);
            place_anew(lot);
            settle(lot, true);
            let (found, new) = rows(lot);
            assert_eq!(found, places, "{lot:016X}");
            assert!(old.is_disjoint(&new), "{lot:016X}");
            for owner in &old {
                assert_eq!(
                    exists(*owner),
                    old_fountains.contains(owner),
                    "{owner:016X}"
                );
            }
            assert_eq!(laid(&new), before, "{lot:016X}");
            assert_eq!(of_fountains(&new).len(), old_fountains.len());
            fountains += old_fountains.len();
            // The next edit is an ordinary one.
            settle(lot, true);
            assert_eq!(rows(lot).1, new, "{lot:016X}");
        }
        assert!(fountains > 0);
        assert_eq!(refusals(), []);
    });
}

/// A game that OpenHood saved before it made these owners: no script can make
/// one while the world loads.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_saved_library_lot_lists_the_owners_that_came_with_it() {
    options::with_p01(|_| {
        for lot in owned_lots() {
            let before = rows(lot);
            place_anew(lot);
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                deck_owners::restore(reader, lot).unwrap();
            }
            // Of two helpers in one place either will do.
            let (places, owners) = rows(lot);
            assert_eq!(places, before.0, "{lot:016X}");
            assert_eq!(owners.len(), places.len(), "{lot:016X}");
            assert_eq!(deck_owners::unmatched(lot).unwrap()[1], 0, "{lot:016X}");
        }
        assert_eq!(refusals(), []);
    });
}

/// An edit elsewhere on a lot leaves its saved owners alone.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_wall_elsewhere_keeps_the_saved_owners() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|_| {
        let lists = |lot| {
            [managers::PLATFORMS_TYPE, managers::POOLS_TYPE].map(|type_id| listed(lot, type_id))
        };
        let mut walled = BTreeSet::new();
        for lot in lots() {
            let before = lists(lot);
            if deck_owners::unmatched(lot).unwrap()[0] == 0 {
                continue;
            }
            settle(lot, true);
            assert_eq!(lists(lot), before, "{lot:016X}");
            let Some((_, [x, z])) = place_on(&[lot], 0) else {
                continue;
            };
            mode(true, lot);
            let [x, z] = [x as i32, z as i32];
            let reads = FULL_READS.get();
            let wall = structure::wall_side(lot, [x, z], [x + 1, z], 0);
            settle(lot, true);
            assert_eq!(lists(lot), before, "{lot:016X}");
            wall(false);
            settle(lot, true);
            assert_eq!(lists(lot), before, "{lot:016X}");
            // The other lots of the world are not read again for it.
            assert_eq!(FULL_READS.get(), reads, "{lot:016X}");
            finish_editor_routing();
            mode(false, lot);
            walled.insert(lot);
        }
        assert!(walled.contains(&0xAE66_0050_4969_0880));
        assert_eq!(refusals(), []);
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn one_owner_that_fails_does_not_keep_the_others_from_their_edit() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|_| {
        let (lot, [x, z]) = place();
        mode(true, lot);
        let mut known = owners(lot);
        let mut build = |tiles: &[[u32; 2]]| {
            let _ = edit(lot, tiles, true);
            let owner = owners(lot).into_iter().find(|o| !known.contains(o));
            known.push(owner.unwrap());
            owner.unwrap()
        };
        let gone = build(&[[x, z]]);
        let broken = build(&[[x + 2, z]]);
        // The first tile has the lowest Z, although another one has a lower X.
        let whole = build(&[[x + 5, z], [x + 4, z + 1], [x + 5, z + 1]]);
        let raw = listed(lot, managers::PLATFORMS_TYPE).unwrap();
        let mut rows = raw[8..].chunks_exact(14);
        let row = rows.find(|row| row[6..] == whole.to_le_bytes()).unwrap();
        assert_eq!(row[2..4], [(x + 5) as u8, z as u8]);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.locations.remove(&broken).unwrap();
        }
        let _ = structure::deck_in(lot, &[[x, z]], 0, None);
        let _ = structure::deck_in(lot, &[[x + 5, z + 2]], 0, Some(FOUNTAIN));
        assert!(!deck_owners::settle(lot, |_| true));
        // The game goes on.
        assert_eq!(refusals(), []);
        assert!(!exists(gone));
        assert_eq!((passages(lot, gone), rims(whole)), (0, 10));
        assert_eq!(passages(lot, whole), 10);
    });
}

/// A deck that was enlarged while a Sim stood on its lane gets its new
/// passages when that Sim has left.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn an_owner_in_use_gets_its_passages_when_it_is_free() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|_| {
        let (lot, [x, z]) = place();
        let play = |next| {
            mode(next == PlayMode::Build, lot);
            let mut readers = READERS.lock().unwrap();
            readers.active.as_mut().unwrap().play_mode = next;
        };
        play(PlayMode::Build);
        let known = owners(lot);
        let _build = edit(lot, &[[x, z], [x + 1, z]], true);
        let owner = owners(lot).into_iter().find(|o| !known.contains(o));
        let owner = owner.unwrap();
        let grow = structure::deck_in(lot, &[[x + 2, z]], 0, Some(FOUNTAIN));
        settle(lot, false);
        deck_owners::settle_busy(|_| false);
        assert_eq!(passages(lot, owner), 6);
        deck_owners::settle_busy(|_| true);
        assert_eq!(passages(lot, owner), 8);
        // Once is enough.
        deck_owners::settle_busy(|_| panic!("asked again"));

        grow(false);
        let slot = lane("Outside", 0);
        assert_eq!(footprints::enable(owner, slot, true), ENABLE_CHANGED);
        settle(lot, false);
        finish_editor_routing();
        play(PlayMode::Live);
        // In play the script never lets an object be moved.
        deck_owners::settle_busy(|_| false);
        assert_eq!(passages(lot, owner), 8);
        assert_eq!(footprints::enable(owner, slot, false), ENABLE_CHANGED);
        deck_owners::settle_busy(|_| false);
        assert_eq!((passages(lot, owner), rims(owner)), (6, 6));
        assert_eq!(refusals(), []);
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_built_platform_has_an_owner_with_lanes_through_every_edit() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|package| {
        let (lot, [x, z]) = place();
        mode(true, lot);
        let known = owners(lot);
        let new = || -> Vec<u64> {
            let owners = owners(lot).into_iter();
            owners.filter(|owner| !known.contains(owner)).collect()
        };

        // Two by two tiles.
        let square = [[x, z], [x + 1, z], [x, z + 1], [x + 1, z + 1]];
        let build = edit(lot, &square, true);
        let [first] = new()[..] else {
            panic!("{:X?}", new())
        };
        assert_eq!((passages(lot, first), rims(first)), (8, 8));
        switch_lanes(first, 8);

        // An open lane keeps the place in front of it.
        let covered = |level| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let cache = &reader.routes.cache;
            let world = crate::route_search::world::SavedSearchWorld::for_lot_queries(
                reader,
                package,
                cache,
                &|_, _| None,
            );
            let portals = reader.routing.as_ref().unwrap();
            let start = portals.portals_for_owner(lot, first).next().unwrap().start;
            let near = [(0., 0.), (0.1, 0.), (0.1, 0.1), (0., 0.1)];
            let square = near.map(|(x, z)| [start.x + x, start.z + z]);
            let none = Default::default();
            let hits = world.unwrap().area_placement_hits(
                lot,
                &square,
                level,
                OtherAreas::Placement,
                none,
                |_| false,
            );
            hits.unwrap().contains(&first)
        };
        assert!(!covered(0));
        assert_eq!(
            footprints::enable(first, lane("Outside", 0), true),
            ENABLE_CHANGED
        );
        assert!(covered(0));
        // An edit elsewhere leaves it open.
        settle(lot, true);
        assert!(covered(0));

        // Four more tiles beyond it: the same first tile, the same owner.
        let more: Vec<_> = (2..6).map(|by| [x + by, z]).collect();
        let enlarge = edit(lot, &more, true);
        assert_eq!(new(), [first]);
        assert_eq!((passages(lot, first), rims(first)), (16, 16));
        assert!(!covered(0));
        switch_lanes(first, 16);

        // Cut in two: the part with the first tile keeps the owner.
        let cut = edit(lot, &[[x + 3, z]], false);
        let parts = new();
        let [second] = parts
            .iter()
            .copied()
            .filter(|&o| o != first)
            .collect::<Vec<_>>()[..]
        else {
            panic!("{parts:X?}")
        };
        assert_eq!((passages(lot, first), passages(lot, second)), (10, 6));
        switch_lanes(second, 6);
        cut(false);
        assert_eq!(new(), [first]);
        assert!(!exists(second));
        assert_eq!((passages(lot, first), passages(lot, second)), (16, 0));
        cut(true);
        assert_eq!(new().len(), 2);
        cut(false);
        enlarge(false);
        assert_eq!((new(), passages(lot, first)), (vec![first], 8));

        // Without the first tile it is another platform.
        let shrink = edit(lot, &[[x, z]], false);
        let [other] = new()[..] else {
            panic!("{:X?}", new())
        };
        assert_ne!(other, first);
        assert!(!exists(first));
        assert_eq!(passages(lot, other), 8);
        // A Sim that is still on a lane of the old one closes nothing.
        assert_eq!(
            footprints::enable(first, lane("Outside", 0), false),
            footprints::ENABLE_ABSENT
        );
        shrink(false);
        assert!(!exists(other));

        build(false);
        assert_eq!(owners(lot), known);
        build(true);
        let [last] = new()[..] else {
            panic!("{:X?}", new())
        };
        switch_lanes(last, 8);

        // While a script uses the owner, it keeps its passages.
        let grow = structure::deck_in(lot, &more, 0, Some(FOUNTAIN));
        settle(lot, false);
        assert_eq!((new(), passages(lot, last)), (vec![last], 8));
        settle(lot, true);
        assert_eq!(passages(lot, last), 16);
        grow(false);
        settle(lot, true);
        assert_eq!(passages(lot, last), 8);

        finish_editor_routing();
        mode(false, lot);
        assert_eq!(refusals(), []);
    });
}

/// A wall or a fence on a side takes its lane away.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_wall_on_the_side_of_a_platform_closes_its_lane() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|_| {
        let (lot, [x, z]) = place();
        mode(true, lot);
        let known = owners(lot);
        let _build = edit(lot, &[[x, z], [x + 1, z]], true);
        let owner = owners(lot)
            .into_iter()
            .find(|o| !known.contains(o))
            .unwrap();
        assert_eq!(passages(lot, owner), 6);
        for (movable, passages_left) in [(true, 5), (false, 5)] {
            let wall = structure::wall_side(lot, [x as i32, z as i32], [x as i32 + 1, z as i32], 0);
            settle(lot, movable);
            assert_eq!(passages(lot, owner), passages_left);
            wall(false);
            settle(lot, true);
            assert_eq!(passages(lot, owner), 6);
        }
        assert_eq!(rims(owner), 6);
        assert_eq!(refusals(), []);
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn built_platforms_come_back_from_a_save() {
    let _proxies = test_proxies::bind(made, removed);
    let slot = scratch_slot("built-platforms");
    let mut saved = None;
    options::with_p01(|_| {
        let (lot, [x, z]) = place();
        mode(true, lot);
        let known = owners(lot);
        let _build = edit(lot, &[[x, z], [x + 1, z]], true);
        finish_editor_routing();
        mode(false, lot);
        let owner = owners(lot)
            .into_iter()
            .find(|o| !known.contains(o))
            .unwrap();
        switch_lanes(owner, 6);
        free_a_record(owner);
        write_to(&slot);
        saved = Some((lot, owner, owners(lot)));
    });
    let (lot, owner, all) = saved.unwrap();
    options::with_save(&slot, |_| {
        assert_eq!(owners(lot), all);
        assert_eq!(passages(lot, owner), 0);
        let found = {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let moved = footprints::outdated::register(reader);
            edited_lots::rebuild(reader, &moved)
        };
        assert!(found.rebuilt.contains(&lot));
        assert!(found.refused.is_empty());
        assert_eq!((passages(lot, owner), rims(owner)), (6, 6));
        switch_lanes(owner, 6);
        assert_eq!(refusals(), []);
    });
    std::fs::remove_dir_all(&slot).unwrap();
}

/// Takes away a saved object of the product of `owner`. Without scripts a new
/// object is saved with the script record of one that is gone.
fn free_a_record(owner: u64) {
    let spare = {
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        let catalog = |guid: u64| world.get(world.handle_for_guid(guid)?)?.catalog;
        let product = catalog(owner);
        let mut saved = world.iter().filter(|object| object.guid != owner);
        saved.find(|object| object.catalog == product).unwrap().guid
    };
    // Only a world that finished loading gives up its objects.
    let started = |started| {
        let mut readers = READERS.lock().unwrap();
        readers.active.as_mut().unwrap().pending_adds_started = started;
    };
    started(true);
    crate::saved_native_reader::remove_portals(spare);
    crate::object_factory::destroy(spare);
    started(false);
    assert!(!exists(spare));
}

fn dig(lot: u64, tiles: &[[u32; 2]], build: bool) -> impl Fn(bool) {
    let change = structure::deck_in(lot, tiles, -1, build.then_some(POOL));
    settle(lot, true);
    move |redo| {
        change(redo);
        settle(lot, true);
    }
}

fn block([x, z]: [u32; 2], width: u32, depth: u32) -> Vec<[u32; 2]> {
    let row = move |x| (z..z + depth).map(move |z| [x, z]);
    (x..x + width).flat_map(row).collect()
}

fn walls_below(lot: u64) -> usize {
    let graph = resource(Tgi {
        type_id: types::LOT_WALL,
        group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
        instance: lot,
    });
    let graph = lot::parse_walls(&graph.unwrap()).unwrap();
    let below = |id: &u32| graph.vertices[id].floor == -1;
    let edges = graph.edges.iter();
    edges.filter(|edge| edge.vertices.iter().all(below)).count()
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_built_pool_has_an_owner_with_lanes_through_every_edit() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|_| {
        let (lot, [x, z]) = place_over(1);
        mode(true, lot);
        let known = pools(lot);
        let walls = walls_below(lot);
        let new = || -> Vec<u64> {
            let pools = pools(lot).into_iter();
            pools.filter(|owner| !known.contains(owner)).collect()
        };
        let only = || {
            let [owner] = new()[..] else {
                panic!("{:X?}", new())
            };
            owner
        };

        let build = dig(lot, &block([x, z], 3, 3), true);
        let first = only();
        assert_eq!(walls_below(lot), walls + 12);
        assert_eq!((passages(lot, first), rims(first)), (12, 0));
        switch_lanes_of("Pool", first, 12);

        // The same first tile, the same owner.
        let enlarge = dig(lot, &block([x + 3, z], 3, 3), true);
        assert_eq!((only(), passages(lot, first)), (first, 18));
        assert_eq!(walls_below(lot), walls + 18);
        switch_lanes_of("Pool", first, 18);

        // Cut in two parts of four columns and of one. The latter has no water
        // behind its long sides, so only its ends can be crossed.
        let cut = dig(lot, &block([x + 4, z], 1, 3), false);
        assert_eq!(new().len(), 2);
        assert_eq!(passages(lot, first), 14);
        let second = new().into_iter().find(|&owner| owner != first).unwrap();
        assert_eq!(passages(lot, second), 2);
        cut(false);
        assert_eq!((only(), passages(lot, first)), (first, 18));
        assert!(!exists(second));
        enlarge(false);
        assert_eq!((only(), passages(lot, first)), (first, 12));

        // What stands beside the pool on the ground closes a side.
        for movable in [true, false] {
            let [x, z] = [x as i32, z as i32];
            let wall = structure::wall_side(lot, [x, z], [x + 1, z], 0);
            settle(lot, movable);
            assert_eq!(passages(lot, first), 11);
            wall(false);
            settle(lot, true);
            assert_eq!(passages(lot, first), 12);
        }

        build(false);
        assert_eq!((new(), walls_below(lot)), (vec![], walls));
        assert!(!exists(first));
        build(true);
        switch_lanes_of("Pool", only(), 12);
        build(false);
        assert_eq!(refusals(), []);
    });
}

/// Until built fountains get owners, one from the save outlives its water.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_saved_fountain_keeps_its_owner_through_an_undone_edit() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|_| {
        let (lot, owner, tiles, level) = deck_owners::saved_fountain(&lots()).unwrap();
        mode(true, lot);
        let list = listed(lot, managers::POOLS_TYPE);
        let all = pools(lot);
        let before = passages(lot, owner);
        assert_ne!(before, 0);
        for tiles in [&tiles[..1], &tiles] {
            let change = structure::deck_in(lot, tiles, level, None);
            settle(lot, true);
            assert!(exists(owner));
            assert_eq!(passages(lot, owner), 0);
            change(false);
            settle(lot, true);
            assert_eq!(listed(lot, managers::POOLS_TYPE), list);
            assert_eq!((pools(lot), passages(lot, owner)), (all.clone(), before));
        }
        assert_eq!(refusals(), []);
    });
}

/// A fountain that waits for its water has the first tile of the pool there.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn a_pool_in_the_place_of_a_saved_fountain_keeps_its_own_owner() {
    let _proxies = test_proxies::bind(made, removed);
    let slot = scratch_slot("pool-over-fountain");
    let mut saved = None;
    options::with_p01(|_| {
        let (lot, fountain, tiles, level) = deck_owners::saved_fountain(&lots()).unwrap();
        let (_, [x, z]) = place_on(&[lot], 0).expect("a free place on the lot");
        mode(true, lot);
        let known = pools(lot);
        let _ = structure::deck_in(lot, &tiles, level, Some(POOL));
        settle(lot, true);
        let owner = pools(lot).into_iter().find(|o| !known.contains(o)).unwrap();
        let laid = passages(lot, owner);
        assert_ne!(laid, 0);
        let first = |owner: u64| {
            let raw = listed(lot, managers::POOLS_TYPE).unwrap();
            let mut rows = raw[8..].chunks_exact(14);
            let row = rows.find(|row| row[6..] == owner.to_le_bytes()).unwrap();
            row[2..6].to_vec()
        };
        assert_eq!(first(owner), first(fountain));

        let list = listed(lot, managers::POOLS_TYPE);
        let [x, z] = [x as i32, z as i32];
        let _ = structure::wall_side(lot, [x, z], [x + 1, z], 0);
        settle(lot, true);
        assert_eq!(listed(lot, managers::POOLS_TYPE), list);
        assert!(exists(owner) && exists(fountain));
        assert_eq!((passages(lot, owner), passages(lot, fountain)), (laid, 0));

        finish_editor_routing();
        mode(false, lot);
        free_a_record(owner);
        write_to(&slot);
        saved = Some((lot, owner, fountain, laid));
    });
    let (lot, owner, fountain, laid) = saved.unwrap();
    options::with_save(&slot, |_| {
        let found = {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let moved = footprints::outdated::register(reader);
            edited_lots::rebuild(reader, &moved)
        };
        assert!(found.rebuilt.contains(&lot));
        assert!(found.refused.is_empty());
        assert_eq!((passages(lot, owner), passages(lot, fountain)), (laid, 0));
        switch_lanes_of("Pool", owner, laid);
        assert_eq!(refusals(), []);
    });
    std::fs::remove_dir_all(&slot).unwrap();
}

/// The streams of a lot, but for the lists of owners, which follow an edit.
fn streams(lot: u64) -> BTreeMap<Tgi, Vec<u8>> {
    let package = active_package().unwrap().unwrap();
    let entries = package.entries().iter().filter(|entry| {
        let key = entry.tgi;
        let list = matches!(key.type_id, managers::POOLS_TYPE | managers::PLATFORMS_TYPE);
        key.instance == lot && entry.has_stream() && !list
    });
    let streams = entries.map(|e| (e.tgi, package.read(e).unwrap().into_owned()));
    streams.collect()
}

fn shown_levels(lot: u64) -> [i32; 2] {
    let levels = |levels: &mut display_levels::DisplayLevels| [levels.min, levels.current];
    display_levels::with_lot(lot, || None, levels).unwrap()
}

fn description(lot: u64) -> Vec<u8> {
    listed(lot, types::LDES).unwrap()
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn a_lot_without_a_level_below_the_ground_gets_it_with_its_pool() {
    use crate::design::swap::{floor_product, lay_floor};
    let _proxies = test_proxies::bind(made, removed);
    let slot = scratch_slot("pool-on-a-flat-lot");
    let levels = |lot| {
        let raw = description(lot);
        lot::parse_description(&raw).unwrap().level_range
    };
    let mut saved = None;
    options::with_p01(|_| {
        // A lot that has the level only gets the pool.
        let (dug, [x, z]) = place_over(1);
        mode(true, dug);
        let before = description(dug);
        let pool = structure::pool_in(dug, &block([x, z], 3, 3));
        assert_eq!(description(dug), before);
        pool(false);
        mode(false, dug);

        let mut flat = lots();
        flat.retain(|&lot| levels(lot)[0] == 0 && levels(lot)[1] > 0);
        let (lot, [x, z]) = place_on(&flat, 0).unwrap();
        mode(true, lot);
        let top = levels(lot)[1];
        let (known, walls) = (pools(lot), walls_below(lot));
        let new = || pools(lot).into_iter().find(|owner| !known.contains(owner));
        let before = streams(lot);
        let height = |streams: &BTreeMap<Tgi, Vec<u8>>, layer| {
            let raw = &streams[&floors::height_grid_key(lot)];
            let grid = floors::HeightGrid::parse(raw).unwrap();
            grid.vertex([x, z], layer).unwrap()
        };
        // A floor of this session is known by its layer.
        let product = lists::tool_default(0).unwrap();
        let tile = [x as i32 + 5, z as i32];
        lay_floor(lot, 0, tile, 0, Some((product, None)));
        let floor = || [0, 1].map(|layer| floor_product(lot, layer, tile, 0));

        // So are its puddles, by the level. Some lie in the rooms of the house.
        const PUDDLE: i32 = 1;
        let at = |[x, z]: [u32; 2], level: i32| {
            let mut location = [0; 12];
            for (to, n) in location.chunks_mut(4).zip([x as i32, z as i32, level]) {
                to.copy_from_slice(&n.to_le_bytes());
            }
            location
        };
        let [width, depth] = lot::parse_description(&description(lot))
            .unwrap()
            .dimensions;
        for tile in block([0, 0], width, depth) {
            features::set(lot, at(tile, 0), PUDDLE, true, u16::MAX);
        }
        let puddles = features::listed(lot, PUDDLE);
        assert_eq!(puddles.len() as u32, 2 * width * depth);
        assert!(puddles.chunks(2).any(|tile| tile[1] >> 16 != 0));
        let deep = || features::has(lot, at([x, z], -1), PUDDLE, u16::MAX);
        // The lowest and the shown level.
        let show = |level| {
            display_level::set_display_level(lot, level);
            shown_levels(lot)
        };
        assert_eq!(show(-1), [0, 0]);

        let build = structure::pool_in(lot, &block([x, z], 3, 3));
        assert_eq!(show(-1), [-1, -1]);
        assert_eq!(features::listed(lot, PUDDLE), puddles);
        features::set(lot, at([x, z], -1), PUDDLE, true, u16::MAX);
        assert_eq!(deep(), 1);
        settle(lot, true);
        assert_eq!(levels(lot), [-1, top]);
        assert_eq!(floor(), [None, Some(product)]);
        let after = streams(lot);
        assert_eq!(height(&after, 1), height(&before, 0));
        assert_eq!(height(&after, 0), height(&before, 0) - 3.);
        assert_eq!(walls_below(lot), walls + 12);
        let owner = new().unwrap();
        assert_eq!(passages(lot, owner), 12);
        switch_lanes_of("Pool", owner, 12);

        build(false);
        assert_eq!(shown_levels(lot), [0, 0]);
        assert_eq!(features::listed(lot, PUDDLE), puddles);
        assert_eq!(deep(), 0);
        settle(lot, true);
        assert!(streams(lot) == before);
        assert_eq!(floor(), [Some(product), None]);
        assert_eq!(new(), None);
        build(true);
        assert_eq!(show(-1), [-1, -1]);
        assert_eq!(deep(), 1);
        features::set(lot, at([x, z], -1), PUDDLE, false, u16::MAX);
        assert_eq!(features::listed(lot, PUDDLE), puddles);
        settle(lot, true);
        assert!(streams(lot) == after);
        assert_eq!(floor(), [None, Some(product)]);
        lay_floor(lot, 1, tile, 0, None);
        let owner = new().unwrap();
        assert_eq!(refusals(), []);

        finish_editor_routing();
        mode(false, lot);
        free_a_record(owner);
        write_to(&slot);
        let mut edited = after;
        edited.retain(|key, stream| before.get(key) != Some(stream));
        // The description, six graphs, twelve grids and more.
        assert!(edited.len() > 18, "{}", edited.len());
        saved = Some((lot, owner, top, edited));
    });
    let (lot, owner, top, edited) = saved.unwrap();
    options::with_save(&slot, |_| {
        assert_eq!(levels(lot), [-1, top]);
        let read = streams(lot);
        for (key, stream) in &edited {
            assert!(read.get(key) == Some(stream), "{key} is another");
        }
        let found = {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let moved = footprints::outdated::register(reader);
            edited_lots::rebuild(reader, &moved)
        };
        assert!(found.rebuilt.contains(&lot));
        assert!(found.refused.is_empty());
        assert!(pools(lot).contains(&owner));
        assert_eq!(passages(lot, owner), 12);
        switch_lanes_of("Pool", owner, 12);
        assert_eq!(refusals(), []);
    });
    std::fs::remove_dir_all(&slot).unwrap();
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_curved_pool_is_crossed_along_its_curve() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|_| {
        let (lot, at) = place_over(1);
        mode(true, lot);
        let known = pools(lot);
        let curves = || {
            let raw = resource(lot::pools::resource_key(lot));
            raw.map_or(0, |raw| lot::pools::parse(&raw).unwrap().len())
        };
        // The floor around a curve is drawn from the tiles over it.
        let open = || {
            let raw = resource(floors::floor_mask_key(lot)).unwrap();
            let mask = floors::FloorMask::parse(&raw).unwrap();
            let tiles = block(at, 3, 3)
                .into_iter()
                .map(|tile| tile.map(|n| n as i32));
            tiles
                .filter(|&tile| mask.sectors(tile, 1) == Some(0))
                .count()
        };
        assert_eq!(open(), 0);
        let before = curves();
        let build = structure::curved_pool_in(lot, at, 3, -1);
        settle(lot, true);
        let owner = pools(lot).into_iter().find(|o| !known.contains(o)).unwrap();
        // Two sides stay straight. Both ends of the curve are too close to
        // them. The ground beside the curve has four obstacles.
        assert_eq!((passages(lot, owner), rims(owner)), (10, 4));
        switch_lanes_of("Pool", owner, 10);
        assert_eq!((curves(), open()), (before + 1, 0));

        // Without one of its tiles the corner is no longer curved.
        let [x, z] = at;
        let cut = dig(lot, &[[x + 2, z + 2]], false);
        assert_eq!((curves(), open()), (before, 8));
        assert_eq!(rims(owner), 0);
        cut(false);
        assert_eq!((curves(), rims(owner), open()), (before + 1, 4, 0));
        build(false);
        settle(lot, true);
        assert_eq!((pools(lot), curves()), (known, before));
        assert_eq!(refusals(), []);
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn built_pools_come_back_from_a_save() {
    let _proxies = test_proxies::bind(made, removed);
    let slot = scratch_slot("built-pools");
    let mut saved = None;
    options::with_p01(|_| {
        let (lot, at) = place_over(1);
        mode(true, lot);
        let known = pools(lot);
        let _build = dig(lot, &block(at, 3, 3), true);
        finish_editor_routing();
        mode(false, lot);
        let owner = pools(lot).into_iter().find(|o| !known.contains(o)).unwrap();
        free_a_record(owner);
        write_to(&slot);
        saved = Some((lot, owner, pools(lot)));
    });
    let (lot, owner, all) = saved.unwrap();
    options::with_save(&slot, |_| {
        assert_eq!(pools(lot), all);
        let found = {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let moved = footprints::outdated::register(reader);
            edited_lots::rebuild(reader, &moved)
        };
        assert!(found.rebuilt.contains(&lot));
        assert!(found.refused.is_empty());
        assert_eq!(passages(lot, owner), 12);
        switch_lanes_of("Pool", owner, 12);
        assert_eq!(refusals(), []);
    });
    std::fs::remove_dir_all(&slot).unwrap();
}
