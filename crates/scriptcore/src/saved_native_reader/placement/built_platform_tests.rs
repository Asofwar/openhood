//! Platforms that are built, changed and taken away in play.

use std::collections::BTreeSet;

use oh_formats::lot::{floors, managers};

use super::*;
use crate::{
    object_factory::test_proxies,
    route_search::world_candidate::OtherAreas,
    save_resource_scope::active_package,
    saved_native_reader::{
        finish_editor_routing,
        footprints::{self, ObjectFootprint, ENABLE_CHANGED, ENABLE_UNCHANGED},
        routes::{edited_lots, platforms},
        tool_edit::structure,
    },
    user_tools::PlayMode,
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
    crate::object_factory::override_id(&format!("RoutingSlot_Platform_{side}{lane}"))
}

/// Opens and closes both areas of every lane of the owner.
fn switch_lanes(owner: u64, lanes: usize) {
    for at in 0..lanes {
        for side in ["Outside", "Inside"] {
            for to in [true, false] {
                let answer = footprints::enable(owner, lane(side, at), to);
                assert_eq!(answer, ENABLE_CHANGED, "{side}{at}");
            }
        }
    }
    let beyond = footprints::enable(owner, lane("Outside", lanes), true);
    assert_eq!(beyond, ENABLE_UNCHANGED);
}

/// The first tile of 7 by 3 free tiles on the ground of a lot, away from its
/// edges, decks, walls and rooms.
fn place() -> (u64, [u32; 2]) {
    place_on(&lots()).expect("a free place")
}

/// Such a place on one of these lots.
fn place_on(lots: &[u64]) -> Option<(u64, [u32; 2])> {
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
        let deck = resource(floors::deck_foundation_key(lot)).unwrap();
        let deck = floors::DeckFoundationLayer::parse(&deck).unwrap();
        let grids = [0, 2].map(|d| resource(lot::rooms::definition_key(lot, d)).unwrap());
        let grids = grids.each_ref().map(|g| lot::rooms::parse(g).unwrap());
        let free = |x: u32, z: u32| {
            let at = [x as f32 + 0.5, z as f32 + 0.5];
            deck.products([x as i32, z as i32], ground) == Some([-1; 4])
                && grids.iter().all(|grid| grid.room(at, ground) == Some(0))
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
    let change = structure::deck_in(lot, tiles, 0, build);
    settle(lot, true);
    move |redo| {
        change(redo);
        settle(lot, true);
    }
}

fn settle(lot: u64, movable: bool) {
    platforms::settle(lot, |_| movable).unwrap();
}

fn mode(editing: bool, lot: u64) {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.portal_edits.mode(editing, lot);
}

/// The passages and areas that this engine builds are those of the original.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_platforms_of_an_original_save_need_no_change() {
    options::with_p01(|_| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let ids = reader.routing.as_ref().unwrap().lots.iter();
        for lot in ids.map(|lot| lot.id()).collect::<Vec<_>>() {
            assert!(!platforms::restore(reader, lot).unwrap(), "{lot:016X}");
        }
        drop(readers);
        // Every owner was compared.
        let found = lots()
            .into_iter()
            .map(|lot| platforms::unmatched(lot).unwrap());
        let [rows, lost] = found.fold([0; 2], |[a, b], [c, d]| [a + c, b + d]);
        assert!(rows > 0);
        assert_eq!(lost, 0);
    });
}

/// An edit elsewhere on a lot leaves its saved owners alone.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_wall_elsewhere_keeps_the_saved_owners() {
    let _proxies = test_proxies::bind(made, removed);
    options::with_p01(|_| {
        let lists = |lot| [managers::PLATFORMS_TYPE].map(|type_id| listed(lot, type_id));
        let mut walled = BTreeSet::new();
        for lot in lots() {
            let before = lists(lot);
            if platforms::unmatched(lot).unwrap()[0] == 0 {
                continue;
            }
            settle(lot, true);
            assert_eq!(lists(lot), before, "{lot:016X}");
            let Some((_, [x, z])) = place_on(&[lot]) else {
                continue;
            };
            mode(true, lot);
            let [x, z] = [x as i32, z as i32];
            let wall = structure::wall_side(lot, [x, z], [x + 1, z], 0);
            settle(lot, true);
            assert_eq!(lists(lot), before, "{lot:016X}");
            wall(false);
            settle(lot, true);
            assert_eq!(lists(lot), before, "{lot:016X}");
            finish_editor_routing();
            mode(false, lot);
            walled.insert(lot);
        }
        assert!(!walled.is_empty());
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
        let _ = structure::deck_in(lot, &[[x, z]], 0, false);
        let _ = structure::deck_in(lot, &[[x + 5, z + 2]], 0, true);
        let failed = platforms::settle(lot, |_| true).unwrap_err().to_string();
        assert!(failed.contains(&format!("{broken:016X}")), "{failed}");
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
        let grow = structure::deck_in(lot, &[[x + 2, z]], 0, true);
        settle(lot, false);
        platforms::settle_busy(|_| false);
        assert_eq!(passages(lot, owner), 6);
        platforms::settle_busy(|_| true);
        assert_eq!(passages(lot, owner), 8);
        // Once is enough.
        platforms::settle_busy(|_| panic!("asked again"));

        grow(false);
        let slot = lane("Outside", 0);
        assert_eq!(footprints::enable(owner, slot, true), ENABLE_CHANGED);
        settle(lot, false);
        finish_editor_routing();
        play(PlayMode::Live);
        // In play the script never lets an object be moved.
        platforms::settle_busy(|_| false);
        assert_eq!(passages(lot, owner), 8);
        assert_eq!(footprints::enable(owner, slot, false), ENABLE_CHANGED);
        platforms::settle_busy(|_| false);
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
        let grow = structure::deck_in(lot, &more, 0, true);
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
