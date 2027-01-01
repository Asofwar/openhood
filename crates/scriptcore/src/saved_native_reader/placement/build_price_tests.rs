//! What the family pays for each building tool on a lot of the save, with the
//! prices of the installed catalog.

use super::*;
use crate::{
    catalog_products::object_price,
    design::swap,
    saved_native_reader::{location_events::tests as scripts, set_object_forward},
};
use oh_formats::catalog_wall;

const RICH: i32 = 1_000_000;
const MOVE_WALL: u32 = 25;

fn price(key: Tgi) -> f32 {
    object_price(key).unwrap()
}

/// Two coverings of a wall (kind 2) or a floor (kind 1) that cost something.
fn coverings(kind: u32) -> [Tgi; 2] {
    let index = crate::resources::catalog_index().unwrap();
    let keys = index
        .iter_type(catalog_wall::FINISH_TYPE)
        .map(|entry| entry.tgi());
    let mut keys = keys.filter(|&key| {
        let data = crate::resources::read_installed_resource(key).unwrap();
        let finish = catalog_wall::parse_finish(&data);
        finish.is_ok_and(|finish| finish.kind == kind)
            && object_price(key).is_some_and(|price| price > 0.)
            && swap::preset(kind + 1, key, u32::MAX).is_some()
    });
    let first = keys.next().unwrap();
    let other = keys.find(|&key| price(key) != price(first)).unwrap();
    [first, other]
}

fn on_places(run: impl FnOnce(&mut std::vec::IntoIter<Place>)) {
    let source = std::env::var_os("OPENHOOD_BOOT_SAVE").unwrap();
    with_save(Path::new(&source), |_| {
        user_tools::init_manager();
        run(&mut Place::find().into_iter());
        user_tools::shutdown_manager();
        scripts::family(None);
    });
}

/// Paints the wall from `[1, 3]` to `[2, 3]`, over the ground.
fn paint(place: Place, key: Tgi) -> bool {
    paint_at(place, key, 0.5).is_ok()
}

fn paint_at(place: Place, key: Tgi, height: f32) -> anyhow::Result<()> {
    let [x, y, z] = stand_on(place, [1.5, 3.05], 0).unwrap();
    let keys = [key, NO_KEY, NO_KEY];
    swap::paint(3, [x, y + height, z], keys, None, false)
}

/// Above its middle a wall is nearer to the next storey, but not on it.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_whole_height_of_a_wall_takes_a_covering() {
    on_places(|places| {
        let [first, other] = coverings(2);
        let wall = lists::tool_default(0).unwrap();
        let wall = Use::new(0, wall, [1., 3.], [6., 3.]);
        scripts::family(Some(RICH));
        let place = places.find(|&place| {
            editing(place.lot, true);
            wall.run(place)
        });
        let place = place.unwrap();
        let heights = [0.1, 1.4, 1.6, 2.8, 2.96];
        for (key, height) in [first, other].into_iter().cycle().zip(heights) {
            let painted = paint_at(place, key, height);
            assert!(painted.is_ok(), "{height}: {painted:?}");
        }
        for _ in 0..6 {
            tool_edit::change_history(false);
        }
        editing(place.lot, false);
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_family_pays_for_each_building_tool_and_gets_it_back() {
    on_places(|places| {
        let key = |tool| lists::tool_default(tool).unwrap();
        let deck = |kind| lists::foundation_product(kind).unwrap();
        let [tiles, other] = coverings(1);
        let wall = Use::new(0, key(0), [1., 3.], [6., 3.]);
        let fence = Use::new(8, key(8), [1., 3.], [6., 3.]);
        let floor = Use::new(2, tiles, [1.5, 1.5], [4.5, 4.5]).on(1);
        let base = Use::new(3, deck(FOUNDATION), [1.5, 1.5], [4.5, 4.5]);
        let pool = Use {
            key: deck(POOL),
            ..base
        };
        let platform = Use {
            key: deck(PLATFORM),
            ..base
        };
        let roof = Use::new(6, key(6), [1., 1.], [5., 5.]);
        let unroof = Use {
            from: [3., 3.],
            to: [3., 3.],
            ..roof
        }
        .ctrl();
        let moved = Use::new(MOVE_WALL, NO_KEY, [1.5, 3.], [1.5, 5.]);
        let [wall_price, fence_price, floor_price, base_price] =
            [key(0), key(8), tiles, deck(FOUNDATION)].map(price);
        assert_eq!(wall_price, 70.);
        // Five edges, sixteen tiles. Taking away returns eight tenths.
        let cases: Vec<(&str, Vec<Use>, f32)> = vec![
            ("wall", vec![wall], 5. * wall_price),
            ("wall removed", vec![wall, wall.ctrl()], -4. * wall_price),
            ("wall moved", vec![wall, moved], 0.),
            (
                "room",
                vec![Use {
                    to: [5., 7.],
                    ..wall
                }
                .mode(2)],
                16. * wall_price,
            ),
            ("fence", vec![fence], 5. * fence_price),
            ("floor", vec![floor], 16. * floor_price),
            (
                "other floor",
                vec![
                    floor,
                    Use {
                        key: other,
                        ..floor
                    },
                ],
                16. * price(other),
            ),
            (
                "floor removed",
                vec![floor, floor.ctrl()],
                -12.8 * floor_price,
            ),
            ("foundation", vec![base], 16. * base_price),
            (
                "foundation removed",
                vec![base, base.ctrl()],
                -12.8 * base_price,
            ),
            ("pool", vec![pool], 16. * price(deck(POOL))),
            ("platform", vec![platform], 16. * price(deck(PLATFORM))),
            ("roof", vec![roof], 16. * price(key(6))),
            ("roof removed", vec![roof, unroof], -12.8 * price(key(6))),
        ];
        let mut problems = Vec::new();
        for (name, uses, expected) in cases {
            let (last, earlier) = uses.split_last().unwrap();
            scripts::family(None);
            let place = places.find(|&place| {
                editing(place.lot, true);
                let done = earlier.iter().all(|step| step.run(place)) && last.run(place);
                if !done {
                    editing(place.lot, false);
                }
                done
            });
            let place = place.unwrap_or_else(|| panic!("no place takes the edit: {name}"));
            tool_edit::change_history(false);
            let expected = expected.round_ties_even() as i32;
            let mut check = |step: &str, funds: i32| {
                if scripts::family_funds() != Some(funds) {
                    let found = scripts::family_funds();
                    problems.push(format!("{name} {step}: {found:?} is not {funds}"));
                }
            };
            scripts::family(Some(RICH));
            assert!(last.run(place));
            check("bought", RICH - expected);
            tool_edit::change_history(false);
            check("undone", RICH);
            tool_edit::change_history(true);
            check("redone", RICH - expected);
            tool_edit::change_history(false);
            check("undone again", RICH);
            if expected > 0 {
                scripts::family(Some(expected - 1));
                let refused = !last.run(place) && scripts::told().contains(&63);
                check("refused", expected - 1);
                assert!(refused, "{name} is sold for less than it costs");
                scripts::family(Some(expected));
                assert!(last.run(place), "{name} is refused for its exact price");
                check("last money", 0);
            }
            eprintln!("PRICE {name} {expected}");
            editing(place.lot, false);
        }
        assert!(problems.is_empty(), "\n{}", problems.join("\n"));
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_wall_side_pays_for_a_new_covering_and_returns_only_an_erased_one() {
    on_places(|places| {
        let [first, other] = coverings(2);
        let wall = lists::tool_default(0).unwrap();
        // The wall names the covering that its sides have from the start.
        let bare = crate::resources::read_installed_resource(wall).unwrap();
        let bare = catalog_wall::default_finish(&bare).unwrap().unwrap();
        let drawn = swap::preset(3, bare, u32::MAX).is_some();
        eprintln!("PRICE bare side {bare} {} design {drawn}", price(bare));
        let wall = Use::new(0, wall, [1., 3.], [6., 3.]);
        scripts::family(None);
        let place = places.find(|&place| {
            editing(place.lot, true);
            wall.run(place)
        });
        let place = place.unwrap();
        let mut funds = RICH as f32;
        scripts::family(Some(RICH));
        for (key, cost) in [
            (first, price(first)),
            (first, 0.),
            (other, price(other)),
            (NO_KEY, price(bare) - 0.8 * price(other)),
        ] {
            paint(place, key);
            funds -= cost;
            let left = scripts::family_funds().unwrap() as f32;
            assert!((left - funds).abs() <= 1., "{key}: {left} is not {funds}");
        }
        for _ in 0..4 {
            tool_edit::change_history(false);
        }
        assert_eq!(scripts::family_funds(), Some(RICH));
        scripts::family(Some(price(first) as i32 - 1));
        assert!(!paint(place, first));
        assert!(scripts::told().contains(&63));
        editing(place.lot, false);
    });
}

/// A plan whose furniture the family can pay, but not its walls, stays.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_room_plan_waits_until_the_family_can_pay_for_its_walls_too() {
    on_places(|places| {
        // Three objects in a room of 18 walls, for just the price in the
        // catalog. The sides of a pool of 21 tiles are free, or they would
        // cost 1400 more. Its tiles cover some of each other.
        for (product, below, little, enough) in [
            // This lot has no level for the pool yet.
            (0x98_B51D, false, 2822, 2823),
            (0x98_B1B8, true, 1892, 1893),
            (0x98_B51D, true, 2800, 2931),
        ] {
            let place = places.find(|&place| stand_on(place, [3.5; 2], -1).is_some() == below);
            let place = place.unwrap();
            editing(place.lot, true);
            let plan = installed(installed_object(product));
            // A plan looks along an axis of its lot.
            let [point, ahead] = [3.5, 4.5].map(|z| stand_on(place, [3.5, z], 0).unwrap());
            set_object_position(plan, point);
            set_object_forward(plan, [ahead[0] - point[0], 0., ahead[2] - point[2]]);
            assert!(tool_edit::has_blueprint());
            let world = || {
                let package = crate::save_resource_scope::active_package();
                package.unwrap().unwrap()
            };
            let before = world();
            let all = |package: &oh_dbpf::Package| {
                let entries = package.entries().iter();
                let own = entries.filter(|e| e.tgi.instance == place.lot && e.has_stream());
                own.map(|e| (e.tgi, package.read(e).unwrap().into_owned()))
                    .collect::<std::collections::BTreeMap<_, _>>()
            };
            scripts::family(Some(little));
            assert!(!tool_edit::realize(place.lot));
            assert_eq!(scripts::told(), [51, 49, 63], "{product:X}");
            assert_eq!(scripts::family_funds(), Some(little));
            assert!(std::sync::Arc::ptr_eq(&before, &world()));
            assert!(tool_edit::has_blueprint());
            // This test has no script host to create the furniture, so the
            // room fails after the money was found.
            scripts::family(Some(enough));
            tool_edit::realize(place.lot);
            assert!(!scripts::told().contains(&63), "{product:X}");
            assert_eq!(scripts::family_funds(), Some(enough));
            // The level of the pool went with the room that failed.
            assert_eq!(stand_on(place, [3.5; 2], -1).is_some(), below);
            assert!(all(&world()) == all(&before));
            editing(place.lot, false);
        }
    });
}

/// The level under the ground comes with a pool or a basement, not with an
/// edit that takes nothing away.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_pool_or_a_basement_brings_its_level_to_a_flat_lot() {
    use tool_edit::preview;
    on_places(|places| {
        let deck = lists::foundation_product(POOL).unwrap();
        let pool = Use::new(3, deck, [1.5, 1.5], [4.5, 4.5]);
        let cellar = Use::new(26, NO_KEY, [1.5, 1.5], [4.5, 4.5]);
        let below = |place| stand_on(place, [3.5; 2], -1).is_some();
        let place = places.find(|&place| !below(place)).unwrap();
        editing(place.lot, true);
        for (used, cost) in [(pool, 16. * price(deck)), (cellar, 16. * 25.)] {
            scripts::family(Some(RICH));
            preview::show(&used.ctrl().gesture(place)).unwrap();
            assert_eq!(preview::lift(place.lot), 0);
            preview::show(&used.gesture(place)).unwrap();
            assert_eq!(preview::lift(place.lot), 1);
            assert!(!below(place));
            preview::clear();
            assert_eq!(preview::lift(place.lot), 0);

            used.ctrl().run(place);
            assert!(!below(place));
            assert!(used.run(place));
            assert!(below(place));
            assert_eq!(scripts::family_funds(), Some(RICH - cost as i32));
            tool_edit::change_history(false);
            assert!(!below(place));
            assert_eq!(scripts::family_funds(), Some(RICH));
            tool_edit::change_history(true);
            assert!(below(place));
            tool_edit::change_history(false);
        }

        // The tool once marked the tiles without a level under them.
        assert!(cellar.run(place));
        let world = || {
            let package = crate::save_resource_scope::active_package();
            package.unwrap().unwrap()
        };
        let mask = oh_formats::lot::floors::basement_mask_key(place.lot);
        let marked = edited(&world(), place.lot).into_iter();
        let marked: Vec<_> = marked.filter(|(key, _)| *key == mask).collect();
        assert_eq!(marked.len(), 1);
        tool_edit::change_history(false);
        let old = world();
        let next = old.with_overlay(marked).unwrap();
        crate::save_resource_scope::install_lot(&old, next, &[mask].into(), || Some(())).unwrap();
        assert!(!below(place));
        assert!(cellar.run(place));
        assert!(below(place));
        // It is there now, so the same basement changes nothing.
        assert!(!cellar.run(place));
        tool_edit::change_history(false);
        assert!(!below(place));
        editing(place.lot, false);
    });
}

/// The streams of a lot that an edit has changed.
fn edited(package: &oh_dbpf::Package, lot: u64) -> Vec<(Tgi, Option<Vec<u8>>)> {
    let entries = package.entries().iter();
    let own = entries.filter(|e| e.tgi.instance == lot && package.is_edited(e));
    own.map(|e| {
        (
            e.tgi,
            e.has_stream()
                .then(|| package.read(e).unwrap().into_owned()),
        )
    })
    .collect()
}

/// The flight under a pointer that stays where it is turns and widens with
/// the keys, and it goes when the pointer leaves the lot for the sky. So does
/// a room when the tool gets another mode.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_key_changes_the_shown_flight_and_the_sky_hides_it() {
    use crate::{user_tools::input, windows::pick::point_at};
    use tool_edit::preview;
    const STAIRS: u32 = 16;
    const DOWN: u32 = 0x5ece_0000;
    let move_to = |at: [f32; 3]| {
        let [x, y] = point_at(kind::FLOOR, 0, at);
        input::mouse(2, x, y, 0, 0);
    };
    let take = |tool: u32| {
        let key = lists::tool_default(tool).unwrap();
        user_tools::generic_with_product(tool, key.instance, key.group, key.type_id, 0);
    };
    on_places(|places| {
        scripts::family(Some(RICH));
        let world = || {
            let package = crate::save_resource_scope::active_package();
            package.unwrap().unwrap()
        };
        let shown = |place: Place| {
            let base = world();
            preview::package(place.lot, &base).map(|shown| edited(&shown, place.lot))
        };
        let place = places.find(|&place| {
            editing(place.lot, true);
            take(STAIRS);
            move_to(stand_on(place, [3.5, 3.5], 0).unwrap());
            let fits = shown(place).is_some();
            if !fits {
                editing(place.lot, false);
            }
            fits
        });
        let place = place.expect("a place for a flight");
        let mut seen = vec![shown(place).unwrap()];
        for (name, key) in [
            ("turned", 0x0255_2003),
            ("wider", 0x0255_2000),
            ("with a railing", 0x0255_2002),
        ] {
            input::trigger(DOWN, key);
            let now = shown(place).unwrap_or_else(|| panic!("nothing is shown {name}"));
            assert!(!seen.contains(&now), "the flight is not {name}");
            seen.push(now);
        }
        // The pointer is on no surface that a frame has named.
        input::mouse(2, 639., 479., 0, 0);
        assert!(shown(place).is_none(), "a flight in the sky");

        take(0);
        input::mode(2);
        let [from, to] = [[1., 1.], [5., 5.]].map(|at| stand_on(place, at, 0).unwrap());
        move_to(from);
        let [x, y] = point_at(kind::FLOOR, 0, from);
        input::mouse(0, x, y, 1000, 0);
        move_to(to);
        assert!(shown(place).is_some(), "a room");
        input::mode(0);
        assert!(shown(place).is_none(), "the drag is over");

        editing(place.lot, false);
        crate::windows::pick::leave_scene();
    });
}

/// While the button is down the scene has the very wall, floor or foundation
/// that the release builds, and nothing else knows of it.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_drag_shows_the_edit_and_makes_none() {
    use tool_edit::preview;
    on_places(|places| {
        let key = |tool| lists::tool_default(tool).unwrap();
        let base = lists::foundation_product(FOUNDATION).unwrap();
        let world = || {
            let package = crate::save_resource_scope::active_package();
            package.unwrap().unwrap()
        };
        for (name, case) in [
            ("wall", Use::new(0, key(0), [1., 3.], [6., 3.])),
            ("room", Use::new(0, key(0), [1., 1.], [5., 5.]).mode(2)),
            ("floor", Use::new(2, key(2), [1.5, 1.5], [4.5, 4.5])),
            ("foundation", Use::new(3, base, [1.5, 1.5], [4.5, 4.5])),
        ] {
            scripts::family(None);
            let place = places.find(|&place| {
                editing(place.lot, true);
                let done = case.run(place);
                if !done {
                    editing(place.lot, false);
                }
                done
            });
            let place = place.unwrap_or_else(|| panic!("no place takes the edit: {name}"));
            let built = edited(&world(), place.lot);
            tool_edit::change_history(false);
            let before = world();
            scripts::family(Some(RICH));
            scripts::told();
            preview::show(&case.gesture(place)).unwrap();
            let shown = preview::package(place.lot, &before).unwrap();
            assert!(edited(&shown, place.lot) == built, "{name}");
            // The pointer has not left its place on the grid.
            preview::show(&case.gesture(place)).unwrap();
            let same = preview::package(place.lot, &before).unwrap();
            assert!(std::sync::Arc::ptr_eq(&shown, &same), "{name}");
            let nearer = Use {
                to: case.from,
                ..case
            };
            let _ = preview::show(&nearer.gesture(place));
            let other = preview::package(place.lot, &before);
            let still = other.is_some_and(|other| std::sync::Arc::ptr_eq(&shown, &other));
            assert!(!still, "{name}");
            preview::clear();
            assert!(preview::package(place.lot, &before).is_none());
            assert!(std::sync::Arc::ptr_eq(&before, &world()), "{name}");
            // The price depends on a question to the scripts.
            assert!(scripts::told().iter().all(|&event| event == 51), "{name}");
            assert_eq!(scripts::family_funds(), Some(RICH));
            editing(place.lot, false);
        }
    });
}

/// Writes what the renderer gets of the lot now, as its test
/// `a_pool_opens_the_ground_of_a_flat_lot` reads it.
#[allow(unsafe_code)]
fn hand_over(lot: u64, stage: u32) -> usize {
    unsafe extern "system" fn write(
        context: *mut std::ffi::c_void,
        kind: u32,
        group: u32,
        data: *const u8,
        length: usize,
    ) -> i32 {
        // SAFETY: the visitor returns the context and lends the stream.
        let (streams, data) = unsafe {
            let data = (!data.is_null()).then(|| std::slice::from_raw_parts(data, length));
            (&mut *context.cast::<Vec<_>>(), data)
        };
        streams.push((kind, group, data.map(<[u8]>::to_vec)));
        1
    }
    let mut streams = Vec::<(u32, u32, Option<Vec<u8>>)>::new();
    let context = std::ptr::from_mut(&mut streams).cast();
    // SAFETY: `write` takes the context that is passed here.
    let read = unsafe { tool_edit::scene::oh_saved_visit_lot_edits_v1(lot, context, Some(write)) };
    assert_eq!(read, 1);
    if let Some(directory) = std::env::var_os("OPENHOOD_TEST_EDITS") {
        for (kind, group, data) in &streams {
            let removed = if data.is_none() { ".removed" } else { "" };
            let name = format!("{stage:02}_{kind:08X}_{group:08X}_{lot:016X}{removed}");
            let path = Path::new(&directory).join(name);
            std::fs::write(path, data.as_deref().unwrap_or_default()).unwrap();
        }
    }
    streams.len()
}

/// The front yard of a house with nothing below the ground.
const YARD: Place = Place {
    lot: 0xAE66_0050_4969_09C0,
    at: [27, 2],
};

/// Water opens the ground and has a bottom, from the first tile of the drag on.
/// `OPENHOOD_TEST_EDITS` takes the stages for the renderer.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_dragged_pool_opens_the_ground_and_has_a_bottom() {
    use oh_formats::{lot, types};
    use tool_edit::preview;
    on_places(|places| {
        let deck = lists::foundation_product(POOL).unwrap();
        let pool = |to| Use::new(3, deck, [1.5, 1.5], [to, to]);
        let below = |place| stand_on(place, [3.5; 2], -1).is_some();
        let all: Vec<_> = places.collect();
        // The tiles with an open ground and those with a floor under it.
        let count = |package: &oh_dbpf::Package, id: u64| {
            let read = |type_id, group| {
                let key = Tgi {
                    type_id,
                    group,
                    instance: id,
                };
                let entry = package.entries().iter().find(|entry| entry.tgi == key);
                package.read(entry.unwrap()).unwrap().into_owned()
            };
            let range = lot::parse_description(&read(types::LDES, 0))
                .unwrap()
                .level_range;
            let mask = read(types::LOT_GRID, 0x0093_d6a5);
            let mask = lot::parse_floor_flags(&mask).unwrap();
            let coverings = read(types::LOT_GRID, 0x0093_deb7);
            let coverings = lot::parse_floor_patterns(&coverings).unwrap();
            let ground = range[0].unsigned_abs();
            let tiles = (0..mask.size[0]).flat_map(|x| (0..mask.size[1]).map(move |z| [x, z]));
            let (mut open, mut bottoms) = (0, 0);
            for [x, z] in tiles {
                open += usize::from(mask.sample(ground, x, z) == Some(0xf0));
                bottoms += usize::from(
                    ground > 0
                        && mask.sample(ground - 1, x, z) == Some(0xff)
                        && !coverings.sample(ground - 1, x, z).unwrap().contains(&0),
                );
            }
            [open, bottoms]
        };
        let world = || {
            let package = crate::save_resource_scope::active_package();
            package.unwrap().unwrap()
        };
        for flat in [true, false] {
            let place = if flat {
                YARD
            } else {
                *all.iter().find(|&&place| below(place)).unwrap()
            };
            assert_eq!(below(place), !flat);
            let id = place.lot;
            editing(id, true);
            scripts::family(Some(RICH));
            let before = count(&world(), id);
            let shown = |more: usize| {
                let package = preview::package(id, &world()).unwrap_or_else(world);
                assert_eq!(count(&package, id), before.map(|n| n + more), "{flat}");
            };
            let stage = |number: u32| {
                if flat {
                    assert!(hand_over(id, number) > 18);
                }
            };
            for (number, to, tiles) in [(1, 2.5, 4), (2, 4.5, 16)] {
                preview::show(&pool(to).gesture(place)).unwrap();
                shown(tiles);
                stage(number);
            }
            preview::clear();
            shown(0);
            // The bottom and both sides of each wall have a design.
            let designs = |count: usize| {
                let (_, rows) = swap::snapshot(id, u64::MAX);
                assert_eq!(rows.iter().filter(|row| row.type_id != 0).count(), count);
            };
            designs(0);
            assert!(pool(4.5).run(place));
            shown(16);
            designs(64 + 32);
            stage(3);
            // Water that is taken away leaves the ground whole.
            assert!(pool(2.5).ctrl().run(place));
            shown(12);
            tool_edit::change_history(false);
            shown(16);
            tool_edit::change_history(false);
            shown(0);
            designs(0);
            stage(4);
            tool_edit::change_history(true);
            shown(16);
            designs(64 + 32);
            stage(5);
            tool_edit::change_history(false);
            editing(id, false);
        }
    });
}
