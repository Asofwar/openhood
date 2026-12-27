//! The way from a catalogue item to a placed object and a drawn wall. The
//! scripts forward the mouse of the scene window with these same calls.
use super::*;
use crate::{
    saved_native_reader::{lot_state::hand, object_manager_id, object_position},
    scene_pick::kind,
    user_tools::input::mouse,
    windows::pick::point_at,
};
use std::sync::atomic::{AtomicI64, Ordering};

const DOWN: u32 = 0;
const UP: u32 = 1;
const MOVE: u32 = 2;
const OBJECT_TOOL: u32 = 4;
const WALL_TOOL: u32 = 0;
/// `UserToolGeneric` of the undo and redo buttons.
const UNDO: u32 = 100;
const REDO: u32 = 101;

static FUNDS: AtomicI64 = AtomicI64::new(0);

extern "system" fn ignore(_: usize) {}
extern "system" fn ignore_notice(_: u32, _: u32, _: u32) {}

/// A family with money whose objects accept every place on the edited lot, as
/// the scripts of the game do.
extern "system" fn family(event: u32, target: u64, value: u64, _: *const u8) -> i32 {
    match event {
        26 => i32::from(Some(super::super::object_lot_id(target)) == lot()),
        51 => 1,
        49 => FUNDS.load(Ordering::Relaxed) as i32,
        50 => {
            FUNDS.fetch_add(value as i64, Ordering::Relaxed);
            1
        }
        _ => 0,
    }
}

fn point(event: u32, world: [f32; 3]) {
    let [x, y] = point_at(kind::FLOOR, 0, world);
    mouse(event, x, y, if event == MOVE { 0 } else { 1000 }, 0);
}

fn button(operation: u32) {
    user_tools::generic_with_product(operation, 0, 0, 0, 0);
}

fn select(tool: u32, key: Tgi) {
    user_tools::generic_with_product(tool, key.instance, key.group, key.type_id, 0);
}

/// Buys a copy of an object of the lot, then draws a wall there, each with
/// undo and redo. Returns what the object and the wall cost.
pub(crate) fn buy_and_draw(lot: u64) -> [i64; 2] {
    events::oh_user_tool_callbacks_v1(Some(ignore), Some(ignore_notice), Some(family));
    FUNDS.store(1_000_000, Ordering::Relaxed);
    // The catalogue of the products itself is not loaded here.
    funds::TEST_PRICES.set(Some((250., 200)));
    display_levels::set_active(lot);
    user_tools::init_manager();
    let own = {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.pending_adds_started = true;
        lot_roster::contents(reader, lot)
    };
    let mut bought = None;
    let mut open_ground = None;
    for source in own.into_iter().filter_map(subject) {
        let Some(key) = source.key.filter(|_| source.script && !source.sim) else {
            continue;
        };
        select(OBJECT_TOOL, key);
        let id = hand::hand_object();
        if id == 0 {
            continue;
        }
        assert_eq!(object_manager_id(id), 0, "a held purchase is on no lot");
        let [x, y, z] = object_position(source.id);
        let target = (-6..=6)
            .flat_map(|dx| (-6..=6).map(move |dz| [x + dx as f32, y, z + dz as f32]))
            .find(|&at| can_place(id, grid::aim(id, at, false), true, 0, false));
        if let Some(target) = target {
            open_ground = Some(target);
            bought = Some((id, target));
            break;
        }
    }
    let (id, target) = bought.expect("an object with a free place");
    let before = FUNDS.load(Ordering::Relaxed);
    point(MOVE, target);
    assert!(user_tools::input::preview_target().is_some());
    point(DOWN, target);
    point(UP, target);
    assert_eq!(object_manager_id(id), lot);
    assert_eq!(hand::hand_object(), 0);
    let price = before - FUNDS.load(Ordering::Relaxed);
    assert_eq!(price, 250);
    button(UNDO);
    assert_ne!(object_manager_id(id), lot);
    assert_eq!(FUNDS.load(Ordering::Relaxed), before);
    button(REDO);
    assert_eq!(FUNDS.load(Ordering::Relaxed), before - price);
    button(UNDO);

    // An empty key takes the default wall, as the wall button does.
    let [x, y, z] = open_ground.unwrap();
    let wall_at = |at: [f32; 3]| {
        let work = structure::Workspace::open(lot).unwrap();
        let level = work.level_at(at).unwrap();
        let [x, _, z] = local(lot, at).unwrap();
        work.nearest_wall([x, z], level).is_ok()
    };
    let before = FUNDS.load(Ordering::Relaxed);
    let drawn = (-8..=8)
        .flat_map(|dx| (-8..=8).map(move |dz| [x + dx as f32, y, z + dz as f32]))
        .find(|&start| {
            let [end, middle] = [3., 1.5].map(|along| [start[0] + along, y, start[2]]);
            if [start, middle, end]
                .iter()
                .any(|&at| local(lot, at).is_none())
                || wall_at(middle)
            {
                return false;
            }
            select(
                WALL_TOOL,
                Tgi {
                    type_id: 0,
                    group: 0,
                    instance: 0,
                },
            );
            point(MOVE, start);
            point(DOWN, start);
            point(MOVE, middle);
            point(MOVE, end);
            assert!(user_tools::input::busy(), "the drag has begun");
            point(UP, end);
            if !wall_at(middle) {
                return false;
            }
            button(UNDO);
            assert!(!wall_at(middle));
            button(REDO);
            assert!(wall_at(middle));
            true
        });
    assert!(drawn.is_some(), "no wall could be drawn");
    let wall = before - FUNDS.load(Ordering::Relaxed);
    assert!(wall > 0, "a wall costs money");
    user_tools::shutdown_manager();
    display_levels::set_active(0);
    [price, wall]
}

/// Entering build mode splits the groups of trees on the lot and leaving it
/// joins them again. Returns the trees before, in between and after, each
/// with the number of objects that the radius query cannot decide and of the
/// plants that the files of the lot do not have and the scene draws.
pub(crate) fn trees_through_build_mode(lot: u64) -> [(usize, usize, usize); 3] {
    use crate::saved_native_reader::{lot_state::trees, range_query_candidates, QueryKind};
    let count = || {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let mut places = Vec::new();
        for guid in lot_roster::contents(reader, lot) {
            let object = reader.world.handle_for_guid(guid);
            let object = object.and_then(|handle| reader.world.get(handle)).unwrap();
            if object.spatial.tree {
                places.push(reader.world.world_pose(guid).unwrap().position);
            }
        }
        drop(readers);
        let mut open = std::collections::BTreeSet::new();
        for &place in &places {
            let found = range_query_candidates(place, 10., QueryKind::Collect).unwrap();
            open.extend(found.uncertain);
        }
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        world.advance_material_blends(0.);
        drop(readers);
        let nodes = crate::saved_native_reader::scene_entry::frame(lot).unwrap();
        (places.len(), open.len(), nodes.len())
    };
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .pending_adds_started = true;
    let before = count();
    let reads = &crate::saved_native_reader::plant_bounds::TEMPLATE_READS;
    reads.set(0);
    trees::cluster(lot, false);
    println!("{} plant templates read to split", reads.get());
    let split = count();
    trees::cluster(lot, true);
    [before, split, count()]
}
