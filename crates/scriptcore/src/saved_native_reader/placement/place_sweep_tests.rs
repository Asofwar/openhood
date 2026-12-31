//! Every place that an object can be moved to has a lot, a level and a room,
//! whichever way it gets there.

use super::*;
use crate::{
    route_search::world_lot::LotView,
    save_handles::{lot_location_on_lot, RoomLocator},
    saved_native_reader::manager_at,
};
use std::collections::BTreeMap;

/// Counts what was refused under its name, with the first place it happened.
#[derive(Default)]
struct Refusals(BTreeMap<String, (usize, String)>);

impl Refusals {
    fn add(&mut self, name: String, place: impl FnOnce() -> String) {
        self.0.entry(name).or_insert_with(|| (0, place())).0 += 1;
    }
}

/// Lot coordinates along one side: just outside, on and just inside the edge,
/// and on the borders, the diagonals and between the diagonals of the tiles.
fn along(size: u32) -> Vec<f32> {
    let end = size as f32;
    let near = [-2., -0.5, -0.001, -0.000_1, -0.000_03, 0.];
    let mut all: Vec<f32> = near.iter().flat_map(|&off| [off, end - off]).collect();
    all.extend(
        [0.000_03, 0.000_1, 0.001]
            .iter()
            .flat_map(|&d| [d, end - d]),
    );
    let step = (size / 8).max(1);
    for tile in (0..size).step_by(step as usize) {
        let tile = tile as f32;
        all.extend([0., 0.25, 0.5, 0.75].map(|part| tile + part));
    }
    all
}

/// Heights in the lot from below its lowest floor to above its roof.
fn heights(lot: &LotView, x: f32, z: f32) -> Vec<f32> {
    let [lowest, highest] = lot.level_range();
    let [width, depth] = lot.dimensions();
    let point = crate::route_search::world_lot::LotPoint {
        x: x.clamp(0., width),
        y: 0.,
        z: z.clamp(0., depth),
    };
    let mut all = vec![-100., 500.];
    for level in lowest..=highest {
        if let Ok(floor) = lot.floor(point, level) {
            all.extend([-0.08, -0.028, 0., 1.2, 1.6].map(|above| floor as f32 + above));
        }
    }
    all
}

#[test]
#[ignore = "requires a save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn every_place_of_a_saved_world_has_a_lot_a_level_and_a_room() {
    options::with_p01(|package| {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let routing = reader.routing.as_ref().unwrap();
        let global = reader.global_object_group;
        let cache = &reader.routes.cache;
        cache.fill(routing, || Some(Arc::clone(package)));
        let mut refused = Refusals::default();
        let (mut places, mut kinds) = ([0_usize; 2], BTreeMap::<&str, usize>::new());
        let mut check =
            |point: [f32; 3], locators: &BTreeMap<u64, RoomLocator<'_>>, query: bool| {
                let at = || format!("{point:?}");
                // A step of a route.
                let walked = match cache.movement_location(routing.extents, point) {
                    Ok(None) => Some(None),
                    Ok(Some(found)) => {
                        if found.room.is_none() {
                            refused.add("walk room".into(), at);
                        }
                        Some(found.room.map(|room| (found.lot, found.level, room)))
                    }
                    Err(failure) => {
                        refused.add(format!("walk step={}", failure.step), at);
                        None
                    }
                };
                // A pose set by a script.
                let set = match manager_at(global, Some(routing), point) {
                    Err(name) => {
                        let name = name.split(' ').next().unwrap_or_default().to_owned();
                        refused.add(format!("set manager {name}"), at);
                        None
                    }
                    Ok(lot) if lot == global => Some(None),
                    Ok(lot) => {
                        let empty = NativeLocation {
                            flags: 0,
                            x: 0.,
                            z: 0.,
                            level: 0,
                        };
                        match locators[&lot].locate(point, empty) {
                            Ok((place, room)) => Some(Some((lot, place.level, room))),
                            Err(error) => {
                                refused.add(format!("set {error:#}"), at);
                                None
                            }
                        }
                    }
                };
                if let (Some(walked), Some(set)) = (walked, set) {
                    if walked != set {
                        refused.add("walk and set differ".into(), || {
                            format!("{point:?} {walked:?} {set:?}")
                        });
                    }
                }
                if let Some(Some((lot, level, _))) = set {
                    // Reads the lot anew each time, so only a few places ask.
                    if query {
                        if let Err(error) = lot_location_on_lot(package, lot, point, 2) {
                            refused.add(format!("query {error:#}"), at);
                        }
                    }
                    let kind = match level {
                        ..=-1 => "basement",
                        0 => "ground",
                        _ => "upper",
                    };
                    *kinds.entry(kind).or_default() += 1;
                }
                places[usize::from(set == Some(None))] += 1;
            };
        let locators: BTreeMap<_, _> = routing
            .lots
            .iter()
            .map(|lot| match RoomLocator::read(package, lot.id()) {
                Ok(locator) => (lot.id(), locator),
                Err(error) => panic!("lot {:016X}: {error:#}", lot.id()),
            })
            .collect();
        for lot in &routing.lots {
            let view = LotView::read(package, lot.id()).unwrap();
            let [width, depth] = view.dimensions().map(|size| size as u32);
            let corner = |at: f32, size: u32| [0., 0.5, 1.].map(|p| p * size as f32).contains(&at);
            for x in along(width) {
                for z in along(depth) {
                    let query = corner(x, width) && corner(z, depth);
                    let [world_x, world_z] = view.world_xz([x, z]);
                    for y in heights(&view, x, z) {
                        check([world_x, y + view.origin[1], world_z], &locators, query);
                    }
                }
            }
        }
        // Streets, water and the ground past the border of the world.
        let [west, north, east, south] = routing.extents.unwrap().map(|side| side as i32);
        for x in (west - 64..=east + 64).step_by(8) {
            for z in (north - 64..=south + 64).step_by(8) {
                for y in [-50., 0., 11., 300.] {
                    check([x as f32, y, z as f32 + 0.5], &locators, false);
                }
            }
        }
        eprintln!(
            "PLACES lots={} on_lots={} outside={} levels={kinds:?} refused={:#?}",
            routing.lots.len(),
            places[0],
            places[1],
            refused.0
        );
        // The far edge of a lot, where a walking Sim stopped a game.
        let stop = 0xAE66_0050_4969_0B30;
        if locators.contains_key(&stop) {
            let at = [722.000_06, 11.434_686, 1_576.266_8];
            let edge = cache.movement_location(routing.extents, at);
            let edge = edge.unwrap().unwrap();
            assert_eq!(
                (edge.lot, edge.point[0], edge.level, edge.room),
                (stop, 30., 0, Some(0))
            );
        }
        assert!(refused.0.is_empty());
    });
}

/// Prints what a search costs that finds no place on a crowded lot while a
/// script answers for each overlap. The places offered to the script and the
/// questions must stay the same whatever a search keeps.
#[test]
#[ignore = "requires a save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_time_of_a_search_that_the_scripts_refuse() {
    use std::{
        hash::{DefaultHasher, Hash, Hasher},
        sync::Mutex,
        time::{Duration, Instant},
    };
    static ASKED: Mutex<(u32, u64)> = Mutex::new((0, 0));
    extern "system" fn refuse(first: u64, second: u64, matrix: &[[f32; 4]; 4]) -> i32 {
        let mut asked = ASKED.lock().unwrap();
        let mut sum = DefaultHasher::new();
        (asked.1, first, second, matrix.map(|r| r.map(f32::to_bits))).hash(&mut sum);
        *asked = (asked.0 + 1, sum.finish());
        0
    }
    crate::script_events::oh_world_intersection_enable_v1(Some(refuse));
    options::with_p01(|package| {
        let subjects: Vec<_> = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let mut lots = BTreeMap::<u64, Vec<(u64, [f32; 3])>>::new();
            for (&id, place) in reader.locations.iter() {
                let script = reader.components.get(&id);
                if place.level == 0 && script.is_some_and(|c| c.script_class.is_some()) {
                    if let Some(pose) = reader.world.world_pose(id) {
                        lots.entry(place.lot).or_default().push((id, pose.position));
                    }
                }
            }
            lots.remove(&0);
            let mut lots: Vec<_> = lots.into_values().collect();
            lots.sort_by_key(|all| std::cmp::Reverse(all.len()));
            lots.iter_mut().for_each(|all| all.sort_by_key(|o| o.0));
            let few = lots.iter().take(3);
            few.flat_map(|all| all.iter().step_by(all.len() / 12 + 1).copied())
                .collect()
        };
        let mut all = Duration::ZERO;
        // Above the storeys most places have no ground at all.
        let high = |&(id, [x, y, z]): &(u64, [f32; 3])| (id, [x, y + 15., z]);
        let high: Vec<_> = subjects.iter().map(high).collect();
        for (object, start) in subjects.into_iter().chain(high) {
            *ASKED.lock().unwrap() = (0, 0);
            mounted::draw_again();
            let mut query = request();
            (query.object, query.flags, query.start) = (object, 0x814, start);
            (query.lot.facings, query.radius) = (0xff, 1e7);
            let (begin, mut offered) = (Instant::now(), 0);
            let mut places = DefaultHasher::new();
            let found = mounted::find(query, Some(package), |spot, angle| {
                offered += 1;
                (places.finish(), spot.map(f32::to_bits), angle.to_bits()).hash(&mut places);
                Ok(false)
            });
            let took = begin.elapsed();
            all += took;
            let (asked, sum) = *ASKED.lock().unwrap();
            eprintln!("SEARCH {object:016X} {took:?} asked={asked} offered={offered} {found:?} {sum:016X} {:016X}", places.finish());
        }
        eprintln!("SEARCH all {all:?}");
    });
}
