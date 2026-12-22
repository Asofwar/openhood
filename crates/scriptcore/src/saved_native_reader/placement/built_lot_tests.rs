//! Routes over walls and floors that were built or removed in play.

use super::*;
use crate::{
    route_search::{
        planner::{job::PlanPoint, point_check::open_class},
        world::{RouteFilter, SavedSearchWorld},
    },
    saved_native_reader::{
        finish_editor_routing, route_replay,
        routes::obstruction::query_world,
        tool_edit::{build_parts, Part},
    },
};
use oh_formats::{catalog_wall, objd::build::FENCE};

/// Side of the open place that the tests build on, in tiles.
const SIDE: i32 = 7;

/// An open square of ground without a floor above it.
#[derive(Clone, Copy)]
struct Place {
    lot: u64,
    at: [i32; 2],
}

fn in_world<T>(check: impl FnOnce(&SavedSearchWorld<'_>) -> Result<T, Unsupported>) -> T {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    query_world(reader, RouteFilter::default(), check).unwrap()
}

fn opens(world: &SavedSearchWorld<'_>, lot: u64, [x, z]: [f32; 2], level: i32) -> bool {
    let class = world.point_class(lot, x, z, level);
    class.is_ok_and(|class| class.is_some_and(open_class))
}

/// The level is there and the point on it is closed.
fn shut(world: &SavedSearchWorld<'_>, lot: u64, [x, z]: [f32; 2], level: i32) -> bool {
    let class = world.point_class(lot, x, z, level);
    class.is_ok_and(|class| class.is_some_and(|class| !open_class(class)))
}

impl Place {
    fn with(product: u32) -> Self {
        Self::having(product, Self::find())
    }

    /// The first place on a lot that has a product of that type.
    fn having(product: u32, places: Vec<Self>) -> Self {
        let mut places = places.into_iter();
        places.find(|place| place.has(product)).expect("such a lot")
    }

    fn has(&self, product: u32) -> bool {
        let package = crate::save_resource_scope::active_package()
            .unwrap()
            .unwrap();
        let key = Tgi {
            type_id: types::LOT_KEYS,
            group: 0,
            instance: self.lot,
        };
        let entry = package.entries().iter().find(|e| e.tgi == key).unwrap();
        let table = package.read(entry).unwrap();
        let keys = lot::parse_key_table(&table).unwrap().keys;
        keys.values().any(|key| key.type_id == product)
    }

    /// Places of the lots that have an upper level, at most one for each.
    fn find() -> Vec<Self> {
        Self::squares(SIDE, |world, lot, at| {
            opens(world, lot, at, 0) && shut(world, lot, at, 1)
        })
    }

    /// The first square of each lot where every point passes.
    fn squares(
        side: i32,
        pass: impl Fn(&SavedSearchWorld<'_>, u64, [f32; 2]) -> bool,
    ) -> Vec<Self> {
        let lots: Vec<_> = {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            let lots = routing.lots.iter();
            lots.map(|lot| (lot.id(), lot.local_bounds())).collect()
        };
        in_world(|world| {
            let mut found = Vec::new();
            for (id, [.., width, depth]) in lots {
                let sides = [width, depth].map(|length| length as i32 - side);
                let spots = (1..sides[0]).flat_map(|x| (1..sides[1]).map(move |z| [x, z]));
                let mut free = spots.filter(|&[x, z]| {
                    // Every edge of a tile too, where a wall may stand.
                    (1..4 * side).all(|i| {
                        (1..4 * side).all(|k| {
                            let at = [x as f32 + 0.25 * i as f32, z as f32 + 0.25 * k as f32];
                            pass(world, id, at)
                        })
                    })
                });
                if let Some(at) = free.next() {
                    found.push(Self { lot: id, at });
                }
            }
            Ok(found)
        })
    }

    /// The saved height of the ground at a corner.
    fn ground(self, at: [i32; 2]) -> f32 {
        let package = crate::save_resource_scope::active_package().unwrap();
        let package = package.unwrap();
        let read = |key: Tgi| {
            let mut entries = package.entries().iter();
            let entry = entries.find(|entry| entry.tgi == key).unwrap();
            package.read(entry).unwrap()
        };
        let desc = read(Tgi {
            type_id: types::LDES,
            group: 0,
            instance: self.lot,
        });
        let desc = lot::parse_description(&desc).unwrap();
        let grid = read(lot::floors::height_grid_key(self.lot));
        let grid = lot::floors::HeightGrid::parse(&grid).unwrap();
        let layer = -desc.level_range[0] as u32;
        grid.vertex(self.tile(at), layer).unwrap() + desc.origin[1]
    }

    fn point(self, [x, z]: [f32; 2]) -> [f32; 2] {
        [self.at[0] as f32 + x, self.at[1] as f32 + z]
    }

    fn corner(self, [x, z]: [i32; 2]) -> [i32; 2] {
        [self.at[0] + x, self.at[1] + z]
    }

    fn tile(self, at: [i32; 2]) -> [u32; 2] {
        self.corner(at).map(|n| n as u32)
    }

    fn open(self, at: [f32; 2], level: i32) -> bool {
        in_world(|world| Ok(opens(world, self.lot, self.point(at), level)))
    }

    /// The status and the length of a walk over the place.
    fn walk(self, from: [f32; 2], to: [f32; 2], level: i32) -> (Result<u32, &'static str>, f32) {
        self.way([(from, level), (to, level)])
    }

    /// The same from the ground to the floor above.
    fn climb(self, from: [f32; 2], to: [f32; 2]) -> (Result<u32, &'static str>, f32) {
        self.way([(from, 0), (to, 1)])
    }

    fn way(self, ends: [([f32; 2], i32); 2]) -> (Result<u32, &'static str>, f32) {
        let ends = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let lots = &reader.routing.as_ref().unwrap().lots;
            let plot = lots.iter().find(|lot| lot.id() == self.lot).unwrap();
            ends.map(|(at, level)| {
                let [x, z] = self.point(at);
                let [x, _, z] = plot.local_to_world([x, 0., z]);
                PlanPoint { x, z, level }
            })
        };
        let plan = route_replay::TracedPlan {
            start: ends[0],
            goal: ends[1],
            flags: 0x0100_8000,
            mode: 3,
        };
        let mut answer = None;
        route_replay::replay(&[plan], |_, done| {
            let points: Vec<[f32; 2]> = done
                .nodes
                .iter()
                .map(|node| [node.0[0], node.0[2]])
                .collect();
            let steps = points.windows(2);
            let length = steps.map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]));
            answer = Some((done.status, length.sum()));
        });
        answer.unwrap()
    }
}

const WALL: u32 = catalog_wall::TYPE;

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_built_wall_turns_a_route_and_a_removed_one_lets_it_through() {
    options::with_p01(|_| {
        let place = Place::with(WALL);
        let ends = [[3.5, 0.5], [3.5, 6.5]];
        let free = place.walk(ends[0], ends[1], 0);
        let across = [place.corner([1, 3]), place.corner([6, 3])];
        let edit = build_parts(place.lot, &[Part::Wall(WALL, across[0], across[1], 0)]);
        finish_editor_routing();
        assert!(!place.open([3.5, 3.], 0));
        assert!(place.open([3.5, 2.5], 0) && place.open([3.5, 3.5], 0));
        let round = place.walk(ends[0], ends[1], 0);
        assert_eq!(round.0, free.0);
        assert!(round.1 > free.1 + 0.5, "{free:?} {round:?}");
        edit(false);
        finish_editor_routing();
        assert_eq!(place.walk(ends[0], ends[1], 0), free);
        edit(true);
        finish_editor_routing();
        assert_eq!(place.walk(ends[0], ends[1], 0), round);
        // One edge gone is a gap a Sim walks through.
        let gap = [place.corner([3, 3]), place.corner([4, 3])];
        let _ = build_parts(place.lot, &[Part::NoWall(gap[0], gap[1], 0)]);
        finish_editor_routing();
        assert!(place.open([3.5, 3.], 0));
        assert_eq!(place.walk(ends[0], ends[1], 0), free);
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_room_without_a_door_cannot_be_entered() {
    options::with_p01(|_| {
        let place = Place::with(WALL);
        let free = place.walk([3.5, 0.5], [3.5, 4.5], 0);
        let [a, b, c, d] = [[2, 3], [5, 3], [5, 6], [2, 6]].map(|at| place.corner(at));
        let walls = [(a, b), (b, c), (c, d), (d, a)].map(|(a, b)| Part::Wall(WALL, a, b, 0));
        let edit = build_parts(place.lot, &walls);
        finish_editor_routing();
        assert!(place.open([3.5, 4.5], 0));
        let shut = place.walk([3.5, 0.5], [3.5, 4.5], 0);
        assert_ne!(shut.0, free.0);
        edit(false);
        finish_editor_routing();
        assert_eq!(place.walk([3.5, 0.5], [3.5, 4.5], 0), free);
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_built_fence_closes_its_edge() {
    options::with_p01(|_| {
        let place = Place::with(FENCE);
        let ends = [place.corner([1, 3]), place.corner([6, 3])];
        let _ = build_parts(place.lot, &[Part::Wall(FENCE, ends[0], ends[1], 0)]);
        finish_editor_routing();
        assert!(!place.open([3.5, 3.], 0));
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_built_upper_floor_can_be_walked_on_and_a_hole_in_it_cannot() {
    options::with_p01(|_| {
        let place = Place::with(WALL);
        assert!(!place.open([2.5, 2.5], 1));
        let tiles = (0..SIDE).flat_map(|x| (0..SIDE).map(move |z| [x, z]));
        let floor: Vec<_> = tiles.map(|at| Part::Floor(place.tile(at), 1)).collect();
        let edit = build_parts(place.lot, &floor);
        finish_editor_routing();
        let ends = [[3.5, 0.5], [3.5, 6.5]];
        assert!(place.open([3.5, 3.5], 1) && place.open([3., 3.], 1));
        let free = place.walk(ends[0], ends[1], 1);
        let hole: Vec<_> = (1..SIDE - 1)
            .map(|x| Part::NoFloor(place.tile([x, 3]), 1))
            .collect();
        let cut = build_parts(place.lot, &hole);
        finish_editor_routing();
        assert!(!place.open([3.5, 3.5], 1));
        assert!(place.open([0.5, 3.5], 1));
        let round = place.walk(ends[0], ends[1], 1);
        assert_eq!(round.0, free.0);
        assert!(round.1 > free.1 + 0.5, "{free:?} {round:?}");
        cut(false);
        finish_editor_routing();
        assert_eq!(place.walk(ends[0], ends[1], 1), free);
        edit(false);
        finish_editor_routing();
        assert!(!place.open([3.5, 3.5], 1));
    });
}

/// The saved shape of a floor has a wider copy, which has to lose the tile too.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn a_hole_in_a_saved_upper_floor_cannot_be_walked_on() {
    let slot = created_shapes::scratch_slot("cut-floor");
    let inside = [[1.5, 1.5], [1.25, 1.5], [1.5, 1.75]];
    let mut saved = None;
    options::with_p01(|_| {
        let places = Place::squares(3, |world, lot, at| opens(world, lot, at, 1));
        let place = *places.first().expect("a saved upper floor");
        let cut = build_parts(place.lot, &[Part::NoFloor(place.tile([1, 1]), 1)]);
        finish_editor_routing();
        assert!(inside.iter().all(|&at| !place.open(at, 1)));
        assert!(place.open([0.5, 1.5], 1) && place.open([2.5, 1.5], 1));
        cut(false);
        finish_editor_routing();
        assert!(inside.iter().all(|&at| place.open(at, 1)));
        cut(true);
        finish_editor_routing();
        created_shapes::write_to(&slot);
        saved = Some(place);
    });
    let place = saved.unwrap();
    options::with_save(&slot, |_| {
        edited_lots::rebuild();
        assert!(inside.iter().all(|&at| !place.open(at, 1)));
        assert!(place.open([0.5, 1.5], 1) && place.open([2.5, 1.5], 1));
    });
    std::fs::remove_dir_all(&slot).unwrap();
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_wall_in_a_basement_closes_its_edge() {
    options::with_p01(|_| {
        let below = Place::squares(4, |world, lot, at| opens(world, lot, at, -1));
        let place = Place::having(WALL, below);
        let ends = [[2.5, 0.5], [2.5, 3.5]];
        let free = place.walk(ends[0], ends[1], -1);
        let across = [place.corner([1, 2]), place.corner([4, 2])];
        let edit = build_parts(place.lot, &[Part::Wall(WALL, across[0], across[1], -1)]);
        finish_editor_routing();
        assert!(!place.open([2.5, 2.], -1) && place.open([2.5, 1.5], -1));
        let round = place.walk(ends[0], ends[1], -1);
        assert!(
            round.0 != free.0 || round.1 > free.1 + 0.3,
            "{free:?} {round:?}"
        );
        edit(false);
        finish_editor_routing();
        assert_eq!(place.walk(ends[0], ends[1], -1), free);
    });
}

/// A wall across the way to a staircase. The way round it still leads up.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn stairs_beside_a_new_wall_can_still_be_climbed() {
    options::with_p01(|_| {
        let lots: Vec<u64> = {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            routing.lots.iter().map(|lot| lot.id()).collect()
        };
        // The start, the end upstairs and the ends of the wall.
        let ways: Vec<(u64, [f32; 2], [f32; 2], [[i32; 2]; 2])> = in_world(|world| {
            let mut ways = Vec::new();
            for id in lots {
                let Some(map) = world.lot_portals(id, None) else {
                    continue;
                };
                for portal in &map.lot.connectivity.portal_list {
                    let end = |level| portal.ends.iter().find(|end| end.level == level);
                    let (Some(low), Some(high)) = (end(0), end(1)) else {
                        continue;
                    };
                    let (low, high) = ([low.x, low.z], [high.x, high.z]);
                    let run = [low[0] - high[0], low[1] - high[1]];
                    let axis = usize::from(run[1].abs() > run[0].abs());
                    let away = run[axis].signum();
                    let line = (low[axis] + 1.5 * away).round();
                    let middle = low[1 - axis].floor();
                    let spot = |along: f32, across: f32| {
                        let mut at = [along; 2];
                        at[1 - axis] = across;
                        at
                    };
                    let clear = (-8..=8).all(|across| {
                        (-2..=6).all(|along| {
                            let along = line + 0.25 * away * along as f32;
                            let at = spot(along, middle + 0.5 + 0.375 * across as f32);
                            opens(world, id, at, 0)
                        })
                    });
                    if clear {
                        let start = spot(line + away, middle + 0.5);
                        let ends = [-1., 2.].map(|by| spot(line, middle + by).map(|n| n as i32));
                        ways.push((id, start, high, ends));
                    }
                }
            }
            Ok(ways)
        });
        assert!(!ways.is_empty());
        let (place, start, high, ends) = ways
            .into_iter()
            .map(|(lot, start, high, ends)| (Place { lot, at: [0; 2] }, start, high, ends))
            .filter(|(place, ..)| place.has(WALL))
            .find(|&(place, start, high, _)| place.climb(start, high).0.is_ok())
            .expect("stairs that can be climbed");
        let free = place.climb(start, high);
        let edit = build_parts(place.lot, &[Part::Wall(WALL, ends[0], ends[1], 0)]);
        finish_editor_routing();
        let round = place.climb(start, high);
        assert_eq!(round.0, free.0);
        assert!(round.1 > free.1 + 0.2, "{free:?} {round:?}");
        edit(false);
        finish_editor_routing();
        assert_eq!(place.climb(start, high), free);
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_hole_in_the_ground_cannot_be_walked_on() {
    options::with_p01(|_| {
        let place = Place::with(WALL);
        let cut = build_parts(place.lot, &[Part::NoFloor(place.tile([3, 3]), 0)]);
        finish_editor_routing();
        assert!(!place.open([3.5, 3.5], 0));
        assert!(place.open([2.5, 3.5], 0));
        cut(false);
        finish_editor_routing();
        assert!(place.open([3.5, 3.5], 0));
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_slope_that_is_too_steep_cannot_be_walked_on() {
    options::with_p01(|_| {
        let place = Place::with(WALL);
        let ground = place.ground([3, 3]);
        let set = |height| {
            let [x, z] = place.point([3., 3.]);
            crate::saved_native_reader::lot_terrain::set_height(place.lot, x, z, height);
        };
        let free = place.walk([1.5, 2.5], [4.5, 2.5], 0);
        set(ground + 2.);
        assert!(!place.open([2.5, 2.5], 0) && place.open([1.5, 2.5], 0));
        let round = place.walk([1.5, 2.5], [4.5, 2.5], 0);
        assert!(round.1 > free.1 + 0.2, "{free:?} {round:?}");
        set(ground);
        assert_eq!(place.walk([1.5, 2.5], [4.5, 2.5], 0), free);
    });
}

/// An edit reads one lot again and keeps the tables of the others. They have
/// to be those of a full read, with the edits of objects on top.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_tables_after_each_edit_are_those_of_a_full_read() {
    options::with_p01(|_| {
        let place = Place::with(WALL);
        let current = || {
            finish_editor_routing();
            let _ = place.open([3.5, 3.], 0);
            let package = crate::save_resource_scope::active_package().unwrap();
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let routing = reader.routing.as_ref().unwrap();
            reader.routes.cache.is_current(&package.unwrap(), routing)
        };
        let owners: Vec<u64> = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let routing = reader.routing.as_ref().unwrap();
            let on = |lot: u64| {
                let objects = reader.world.iter();
                let mut owners: Vec<u64> = objects
                    .filter(|object| object.group == lot && routing.has_owner(object.guid))
                    .map(|object| object.guid)
                    .collect();
                owners.sort_unstable();
                owners.into_iter().next()
            };
            let lots = routing.lots.iter().map(|lot| lot.id());
            let other = lots.filter(|&lot| lot != place.lot).find_map(on);
            on(place.lot).into_iter().chain(other).collect()
        };
        assert_eq!(owners.len(), 2);
        let hide = |owner, shown| {
            let mut readers = READERS.lock().unwrap();
            let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
            routing.set_footprint_registration(owner, shown);
        };
        for &owner in &owners {
            hide(owner, false);
        }
        assert!(current());
        let across = [place.corner([1, 3]), place.corner([6, 3])];
        let edit = build_parts(place.lot, &[Part::Wall(WALL, across[0], across[1], 0)]);
        assert!(current());
        hide(owners[0], true);
        assert!(current());
        edit(false);
        assert!(current());
        let [x, z] = place.point([3., 3.]);
        crate::saved_native_reader::lot_terrain::set_height(
            place.lot,
            x,
            z,
            place.ground([3, 3]) + 2.,
        );
        assert!(!place.open([2.5, 2.5], 0));
        assert!(current());
        edit(true);
        assert!(current());
        hide(owners[1], true);
        assert!(current());
    });
}

/// The route data in our saves is that of the original, so the walls and
/// floors built before one have to come from the grids.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn walls_and_floors_built_before_a_save_count_after_it() {
    let slot = created_shapes::scratch_slot("built-lot");
    let ends = [[3.5, 0.5], [3.5, 6.5]];
    let mut saved = None;
    options::with_p01(|_| {
        let place = Place::with(WALL);
        let across = [place.corner([1, 3]), place.corner([6, 3])];
        let tiles = (0..SIDE).flat_map(|x| (0..SIDE).map(move |z| [x, z]));
        let mut parts: Vec<_> = tiles.map(|at| Part::Floor(place.tile(at), 1)).collect();
        parts.push(Part::Wall(WALL, across[0], across[1], 0));
        let _ = build_parts(place.lot, &parts);
        finish_editor_routing();
        let walks = [0, 1].map(|level| place.walk(ends[0], ends[1], level));
        created_shapes::write_to(&slot);
        saved = Some((place, walks));
    });
    let (place, walks) = saved.unwrap();
    options::with_save(&slot, |_| {
        assert!(place.open([3.5, 3.], 0) && !place.open([3.5, 3.5], 1));
        let edited = edited_lots::rebuild();
        assert!(edited.built.contains(&place.lot) && edited.built.len() <= 2);
        assert!(!place.open([3.5, 3.], 0) && place.open([3.5, 3.5], 1));
        for (level, walk) in walks.into_iter().enumerate() {
            assert_eq!(place.walk(ends[0], ends[1], level as i32), walk);
        }
    });
    std::fs::remove_dir_all(&slot).unwrap();
}

/// The time from an edit to the next answer, on the lot with the most tiles.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_time_of_an_edit_on_the_largest_lot() {
    options::with_p01(|_| {
        let lot = {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            let area = |lot: &lot_routing::LotPlacement| {
                let [left, bottom, right, top] = lot.local_bounds();
                (right - left) * (top - bottom)
            };
            let lots = routing.lots.iter();
            let largest = lots.max_by(|a, b| area(a).total_cmp(&area(b)));
            largest.unwrap().id()
        };
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.portal_edits.mode(true, lot);
        }
        let ask = || {
            let start = std::time::Instant::now();
            in_world(|world| Ok(opens(world, lot, [2.5, 2.5], 0)));
            start.elapsed()
        };
        eprintln!("EDIT lot={lot:016X} first={:?} again={:?}", ask(), ask());
        let start = std::time::Instant::now();
        let edit = build_parts(lot, &[Part::Wall(WALL, [2, 3], [5, 3], 0)]);
        eprintln!(
            "EDIT build={:?} next={:?} again={:?}",
            start.elapsed(),
            ask(),
            ask()
        );
        for _ in 0..3 {
            for redo in [false, true] {
                let start = std::time::Instant::now();
                edit(redo);
                eprintln!("EDIT redo={redo} {:?} next={:?}", start.elapsed(), ask());
                let start = std::time::Instant::now();
                finish_editor_routing();
                eprintln!("EDIT close={:?} next={:?}", start.elapsed(), ask());
            }
        }
    });
}
