//! Products by their kind: what hangs on a wall or under a ceiling, opens a
//! wall, lies on a floor or belongs in a slot.

use super::options::{
    area, coded_answer, free_side_scene, jig, upper_storey, with_areas, FRAME, NO, WALL, YES,
};
use super::*;
use crate::{
    route_search::world::SavedSearchWorld,
    saved_native_reader::{
        lot_queries,
        motion::set_object_rotation,
        placement::{PlacementSubject, PlacementTest, Rejected},
    },
};
use oh_formats::lot::floors::height_grid_key;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

/// The words of a catalog record of [`JIG_MODEL`] after its six placement
/// words.
#[derive(Clone, Copy, Default)]
struct Rest {
    subcategories: u32,
    masks: u32,
    categories: u32,
    slots: u32,
}

fn product(words: [u32; 6], rest: Rest) -> (Tgi, Vec<u8>) {
    let mut data = catalog_definition(0x1a, &words);
    let end = data.len();
    let mut put = |back: usize, word: u32| {
        data[end - back..end - back + 4].copy_from_slice(&word.to_le_bytes());
    };
    put(40, rest.slots);
    put(68, rest.categories);
    put(76, rest.masks);
    put(84, rest.subcategories);
    let read = oh_formats::objd::parse(&data).unwrap();
    assert_eq!(read.build_categories, rest.categories);
    assert_eq!(read.placement_masks, u64::from(rest.masks));
    assert_eq!(read.first_subcategories, u64::from(rest.subcategories));
    let slots = oh_formats::objd::slot_placement_flags(&data).unwrap();
    assert_eq!(slots, rest.slots);
    (JIG_MODEL, data)
}

fn with_product(
    words: [u32; 6],
    rest: Rest,
    mut replaced: Vec<(Tgi, Vec<u8>)>,
    test: impl FnOnce(u64),
) {
    replaced.push(product(words, rest));
    let scene = Scene {
        replaced,
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| test(jig(JIG_MODEL)));
}

/// The wall stands along z = 2 from x = 1 to 2.
const IN_FRONT: [f32; 3] = [1.5, 5., 2.5];
const BEHIND: [f32; 3] = [1.5, 5., 1.5];
/// Objects may use the wall and it takes its edge.
const HOLDS: u32 = 0x102;

/// The lot with a wall that has these flags, and this product.
fn walled(flags: u32, (key, data): (Tgi, Vec<u8>)) -> Scene<'static> {
    let mut scene = free_side_scene(Some((WALL, flags)), 0, true);
    scene.replaced.retain(|(other, _)| *other != key);
    let wall = scene.replaced.iter_mut().find(|(key, _)| *key == WALL);
    let (_, wall) = wall.unwrap();
    // The word that makes a fence of it.
    let at = wall.len() - 28;
    assert_eq!(wall[at..at + 4], 1_u32.to_le_bytes());
    wall[at] = 0;
    scene.replaced.push((key, data));
    scene
}

#[test]
fn a_picture_has_a_wall_behind_it() {
    const PICTURE: u32 = 0x2;
    let fits = |flags, half, spot, angle| {
        let mut answer = 0;
        let picture = product([0, 0, PICTURE, 0x1c, 0, 0], Rest::default());
        let scene = walled(flags, picture);
        with_lot_scene(FRAME, false, &scene, |_| {
            let picture = jig(JIG_MODEL);
            with_areas(picture, vec![area(7, half, 3)]);
            answer = coded_answer(picture, spot, angle).0;
        });
        answer == 1
    };
    assert!(fits(HOLDS, 0.4, IN_FRONT, 0.));
    assert!(fits(HOLDS, 0.4, BEHIND, PI));
    // The wall is at a side of it, or before it.
    assert!(!fits(HOLDS, 0.4, IN_FRONT, FRAC_PI_2));
    assert!(!fits(HOLDS, 0.4, BEHIND, 0.));
    // The wall of a foundation holds nothing.
    assert!(!fits(0x100, 0.4, IN_FRONT, 0.));
    // A small one in the middle of the tile does not reach the wall, and
    // between the half tiles there is no place at all.
    assert!(!fits(HOLDS, 0.25, IN_FRONT, 0.));
    assert!(!fits(HOLDS, 0.4, [1.6, 5., 2.5], 0.));
}

#[test]
fn a_wall_of_an_unknown_product_leaves_a_picture_unanswered() {
    let scene = free_side_scene(None, 2, true);
    with_lot_scene(FRAME, false, &scene, |_| {
        let picture = jig(JIG_MODEL);
        let unread = (0, Some("whole_wall".to_owned()));
        assert_eq!(pose_answer(picture, 0, IN_FRONT), unread);
        // No wall at all is an answer.
        assert_eq!(pose_answer(picture, 0, FREE_SPOT), NO);
    });
}

#[test]
fn what_stands_or_hangs_is_placed_on_the_floor() {
    for (flags, answer) in [(0, NO), (0x100_0000, YES)] {
        with_product([flags, 0, 0x4000, 0, 0, 0], Rest::default(), vec![], |id| {
            assert_eq!(pose_answer(id, 0, FREE_SPOT), answer, "{flags:#x}");
        });
    }
}

#[test]
fn a_ceiling_lamp_needs_a_floor_above() {
    for (above, answer) in [(vec![], NO), (upper_storey(), YES)] {
        with_product([0x400, 0, 0, 0, 0, 0], Rest::default(), above, |lamp| {
            assert_eq!(pose_answer(lamp, 0, FREE_SPOT), answer);
        });
    }
}

#[test]
fn a_counter_sink_belongs_in_its_slot() {
    for (masks, slots, answer) in [
        (0x200_0000, 0x400, NO),
        (4, 0x2000, NO),
        // The mask of one with the slot of the other.
        (4, 0x400, YES),
        (0x200_0000, 0, YES),
    ] {
        let rest = Rest {
            masks,
            slots,
            ..Rest::default()
        };
        with_product([0; 6], rest, vec![], |sink| {
            let got = pose_answer(sink, 0, FREE_SPOT);
            assert_eq!(got, answer, "{masks:#x} {slots:#x}");
        });
    }
}

#[test]
fn some_objects_do_not_stand_on_a_diagonal() {
    let gate = Rest {
        categories: 8,
        ..Rest::default()
    };
    for (secondary, rest, code) in [
        (0, Rest::default(), None),
        (0x20, Rest::default(), Some(0x1b)),
        (0, gate, Some(0x66)),
    ] {
        with_product([0, secondary, 0, 0, 0, 0], rest, vec![], |id| {
            let eighth = FRAC_PI_2 / 2.;
            assert_eq!(coded_answer(id, IN_FRONT, 0.).0, 1);
            let (answer, codes) = coded_answer(id, IN_FRONT, eighth);
            assert_eq!(answer == 1, code.is_none(), "{code:?}");
            if let Some(code) = code {
                assert_eq!(codes, Some(vec![code]));
            }
        });
    }
}

fn exterior_rooms(rooms: &[u16]) -> Vec<u8> {
    let mut data = 13_u16.to_le_bytes().to_vec();
    data.extend(words(&[rooms.len() as u32]));
    data.extend(rooms.iter().flat_map(|room| room.to_le_bytes()));
    data.extend(words(&[0]));
    data
}

/// A potted plant for the open also stands in a room that counts as outside.
#[test]
fn a_plant_stands_in_an_exterior_room() {
    use oh_formats::lot::rooms;
    // Every sector of the lot belongs to room 1.
    let mut enclosure = words(&[1, 6, 4, 1]);
    enclosure.extend(1_u16.to_le_bytes().repeat(6 * 4 * 4));
    let exterior = exterior_rooms(&[1]);
    for (subcategories, listed, answer) in [
        (0x8000_0000, true, YES),
        (0x8000_0000, false, NO),
        (0, true, NO),
    ] {
        let rest = Rest {
            subcategories,
            ..Rest::default()
        };
        let rooms = if listed {
            exterior.clone()
        } else {
            exterior_rooms(&[2])
        };
        let replaced = vec![
            (rooms::definition_key(LOT, 0), enclosure.clone()),
            (rooms::classification_key(LOT), rooms),
        ];
        with_product([0; 6], rest, replaced, |plant| {
            let mut open = area(7, 0.4, 3);
            open.surface_attributes = 2;
            with_areas(plant, vec![open]);
            let got = pose_answer(plant, 0, FREE_SPOT);
            assert_eq!(got, answer, "{subcategories:#x} {listed}");
        });
    }
}

/// A rug covers whole floors only, whatever its areas say.
#[test]
fn a_rug_lies_on_a_whole_floor() {
    // The floor of tile (2, 0) is a hole.
    const HOLE: [f32; 3] = [2.5, 5., 0.5];
    let rug = Rest {
        categories: 0x1000,
        ..Rest::default()
    };
    for (rest, answer) in [(Rest::default(), YES), (rug, NO)] {
        with_product([0; 6], rest, vec![], |id| {
            with_areas(id, vec![area(7, 0.4, 0x20)]);
            assert_eq!(pose_answer(id, 0, FREE_SPOT), YES);
            assert_eq!(pose_answer(id, 0, HOLE), answer);
        });
    }
}

#[test]
fn a_door_opens_the_wall_behind_its_tile() {
    for (flags, spot, answer) in [
        (HOLDS, IN_FRONT, 1),
        (HOLDS, FREE_SPOT, 0),
        (0x100, IN_FRONT, 0),
    ] {
        let scene = walled(flags, (JIG_MODEL, super::cuts::door_definition()));
        with_lot_scene(FRAME, false, &scene, |_| {
            let door = jig(JIG_MODEL);
            assert_eq!(
                coded_answer(door, spot, 0.).0,
                answer,
                "{flags:#x} {spot:?}"
            );
        });
    }
}

#[test]
fn a_fence_lamp_stands_on_a_post() {
    use oh_formats::lot::fence_posts::{self, Post};
    let post = Post {
        floor: 0,
        position: [1., 1.],
        preset: 5,
        finish: 0,
    };
    let key = Tgi {
        type_id: fence_posts::TYPE,
        group: 0,
        instance: LOT,
    };
    let mut scene = super::options::walled(super::options::FENCE);
    scene.replaced.push((key, fence_posts::encode(&[post])));
    scene.replaced.push(product([0; 6], Rest::default()));
    with_lot_scene(FRAME, false, &scene, |_| {
        let lamp = jig(JIG_MODEL);
        with_areas(lamp, vec![area(7, 0.1, 0x10)]);
        assert_eq!(pose_answer(lamp, 0, [1., 5., 1.]), YES);
        // Another corner has no post, and beside the post there is only floor.
        assert_eq!(pose_answer(lamp, 0, [2., 5., 1.]), NO);
        assert_eq!(pose_answer(lamp, 0, [1.5, 5., 1.]), NO);
    });
}

/// Asks the placement rules about a pose on the lot.
fn asked<T>(
    package: &Package,
    object: u64,
    (level, local, angle): (i32, [f32; 2], f32),
    ask: impl FnOnce(&SavedSearchWorld<'_>, &PlacementSubject, PlacementTest<'_>) -> T,
) -> T {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let answer = lot_queries::with_world(reader, Some(package), |world| {
        let subject = PlacementSubject::new(reader, object, level)?;
        let test = PlacementTest {
            lot: LOT,
            local,
            angle,
            options: 0,
            height: 0.,
            ignored: &[],
        };
        Ok(ask(world, &subject, test))
    });
    answer.map_err(|_| "no subject").unwrap()
}

/// The rule that refuses the pose, "fits" or "unknown".
fn rule(package: &Package, object: u64, pose: (i32, [f32; 2], f32)) -> &'static str {
    asked(package, object, pose, |world, subject, test| {
        let mut rejected = Rejected::default();
        match rejected.during(|| subject.refusal(world, test)) {
            Ok(None) => "fits",
            Ok(Some(_)) => rejected.counts.keys().next().unwrap(),
            Err(_) => "unknown",
        }
    })
}

/// How far over the floor a search puts the object, `None` when that is not
/// known.
fn lift(package: &Package, object: u64, pose: (i32, [f32; 2], f32)) -> Option<f32> {
    asked(package, object, pose, |world, subject, test| {
        let lot = world.lot(LOT).unwrap();
        subject.lift(world, lot, &test).ok()
    })
}

fn near(got: Option<f32>, wanted: f32) -> bool {
    got.is_some_and(|got| (got - wanted).abs() < 1e-5)
}

/// The floor rises by a tenth of a metre along X and a quarter along Z.
fn slope() -> (Tgi, Vec<u8>) {
    let mut heights = words(&[1, 7, 5, 1]);
    for x in 0..7 {
        for z in 0..5 {
            heights.extend((x as f32 * 0.1 + z as f32 * 0.25).to_le_bytes());
        }
    }
    (height_grid_key(LOT), heights)
}

const MIDDLE: [f32; 2] = [1.5, 2.5];

fn set_elevation(object: u64, elevation: f32) {
    let mut readers = READERS.lock().unwrap();
    let components = &mut readers.active.as_mut().unwrap().components;
    components.entry(object).or_default().elevation = elevation;
}

/// The search counts from the floor under the point, so what hangs gets the
/// way to the floor at its wall, half a metre behind it, up or down.
#[test]
fn a_picture_hangs_over_the_floor_at_its_wall() {
    // The second one can be moved up and down its wall.
    for (wall, own) in [(0x4002, 0.), (0x2_4002, 0.7)] {
        let picture = product([0, 0, wall, 0, 0, 0], Rest::default());
        let scene = Scene {
            replaced: vec![slope(), picture],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |package| {
            let picture = jig(JIG_MODEL);
            set_elevation(picture, 0.7);
            for (angle, wanted) in [
                (0., -0.125),
                (FRAC_PI_2, -0.05),
                (PI, 0.125),
                (-FRAC_PI_2, 0.05),
                // On a diagonal its own point is at the wall.
                (FRAC_PI_4, 0.),
            ] {
                let got = lift(package, picture, (0, MIDDLE, angle));
                assert!(near(got, wanted + own), "{wall:#x} {angle} {got:?}");
            }
        });
    }
}

#[test]
fn a_door_stands_on_the_floor_where_its_opening_starts() {
    let scene = Scene {
        replaced: vec![slope(), (JIG_MODEL, super::cuts::door_definition())],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |package| {
        let door = jig(JIG_MODEL);
        // The floor under it is at 0.775. The opening starts at corner
        // (1, 2), and at (2, 3) when the door is turned round.
        for (angle, wanted) in [(0., -0.175), (PI, 0.175)] {
            let got = lift(package, door, (0, MIDDLE, angle));
            assert!(near(got, wanted), "{angle} {got:?}");
        }
    });
}

#[test]
fn a_ceiling_lamp_goes_up_with_a_storey_over_three_metres() {
    for (storey, wanted) in [(3.25_f32, 0.25), (2.9, -0.1)] {
        let mut replaced = upper_storey();
        let grid = replaced
            .iter_mut()
            .find(|(key, _)| *key == height_grid_key(LOT));
        let (_, heights) = grid.unwrap();
        let ground = 16 + 4 * 7 * 5;
        heights.truncate(ground);
        heights.extend(storey.to_le_bytes().repeat(7 * 5));
        with_product_in([0x400, 0, 0, 0, 0, 0], replaced, |package, lamp| {
            let got = lift(package, lamp, (0, MIDDLE, 0.));
            assert!(near(got, wanted), "{storey} {got:?}");
        });
    }
}

fn with_product_in(
    words: [u32; 6],
    mut replaced: Vec<(Tgi, Vec<u8>)>,
    test: impl FnOnce(&Package, u64),
) {
    replaced.push(product(words, Rest::default()));
    let scene = Scene {
        replaced,
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |package| {
        test(package, jig(JIG_MODEL))
    });
}

#[test]
fn a_platform_raises_what_stands_on_it() {
    use crate::route_search::height::foundation::TEST_KINDS;
    // Tile (3, 2) is a platform.
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(41, 5));
    // What hangs at a height of its own stays there.
    for (wall, raised) in [(0, 0.1875), (0x2_4002, 0.)] {
        with_product_in([0, 0, wall, 0, 0, 0], vec![], |package, object| {
            for (local, wanted) in [([3.5, 2.5], raised), (MIDDLE, 0.)] {
                let got = lift(package, object, (0, local, 0.));
                assert!(near(got, wanted), "{wall:#x} {local:?} {got:?}");
            }
        });
    }
}

/// A plant goes into the ground by the depth of its first model.
#[test]
fn a_plant_goes_down_into_the_ground() {
    use crate::saved_native_reader::plant_bounds::GroupBounds;
    with_product_in([0; 6], vec![], |package, plant| {
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let handle = reader.world.handle_for_guid(plant).unwrap();
            let world = &mut reader.world;
            assert!(world.configure_dynamic_receivers(handle, false, false, true, false));
        }
        let pose = (0, MIDDLE, 0.);
        assert_eq!(lift(package, plant, pose), None);
        let bounds = GroupBounds::of_depth(0.3);
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.tree_bounds.insert(plant, bounds);
        drop(readers);
        assert!(near(lift(package, plant, pose), -0.3));
    });
}

/// A wall of the lot between two corners, both on this level.
type Wall = ([i32; 2], [i32; 2], i32);

/// The resources of a lot with these walls, all of the product [`WALL`].
fn wall_graph(walls: &[Wall]) -> Vec<(Tgi, Vec<u8>)> {
    let mut graph = vec![1, 0, 7, 5, 0, 0, 0, walls.len() as u32 * 2];
    let mut edges = vec![1, 0, walls.len() as u32];
    let mut products = words(&[4, walls.len() as u32]);
    for (&(from, to, level), id) in walls.iter().zip(1_u32..) {
        for (corner, vertex) in [(from, id * 2 - 1), (to, id * 2)] {
            let [x, z] = corner.map(|v| (v as f32).to_bits());
            graph.extend([vertex, x, z, level as u32]);
        }
        edges.extend([id, id * 2 - 1, 0, id * 2, 0]);
        products.extend(id.to_le_bytes());
        products.extend([5_u16, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
    }
    graph.extend(edges);
    let key = |type_id, group| Tgi {
        type_id,
        group,
        instance: LOT,
    };
    let group = crate::save_handles::WALL_QUERY_GRAPH_GROUP;
    vec![
        (key(types::LOT_WALL, group), words(&graph)),
        (key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf), products),
    ]
}

/// The scene with these walls, which hold objects and take openings.
fn with_walls(walls: &[Wall], product: (Tgi, Vec<u8>)) -> Scene<'static> {
    let mut scene = walled(HOLDS, product);
    let graph = wall_graph(walls);
    scene
        .replaced
        .retain(|(key, _)| graph.iter().all(|(other, _)| other != key));
    scene.replaced.extend(graph);
    scene
}

/// A product of the door category, over so many tiles along X.
fn passage(tiles: u8) -> (Tgi, Vec<u8>) {
    let door = super::cuts::door_of(tiles, 0x8);
    assert_eq!(oh_formats::objd::parse(&door).unwrap().object_flags, 0x8);
    (JIG_MODEL, door)
}

#[test]
fn a_wall_does_not_run_into_a_wide_door() {
    // The door in front of tiles (1, 2) and (2, 2) opens two edges, which
    // meet at (2, 2).
    let opened = [([1, 2], [2, 2], 0), ([2, 2], [3, 2], 0)];
    let door = |more: &[Wall]| {
        let walls = [&opened, more].concat();
        let scene = with_walls(&walls, passage(2));
        let mut answer = "";
        with_lot_scene(FRAME, false, &scene, |package| {
            let door = jig(JIG_MODEL);
            with_areas(door, vec![area(7, 0.3, 3)]);
            answer = rule(package, door, (0, MIDDLE, 0.));
        });
        answer
    };
    assert_eq!(door(&[]), "fits");
    // From behind, straight or at a slant.
    assert_eq!(door(&[([2, 2], [2, 1], 0)]), "whole_wall");
    assert_eq!(door(&[([1, 1], [2, 2], 0)]), "whole_wall");
    // At an end of the door, or on another storey, it stands free.
    assert_eq!(door(&[([1, 2], [1, 1], 0), ([0, 2], [1, 2], 0)]), "fits");
    assert_eq!(door(&[([3, 2], [3, 1], 0), ([3, 2], [4, 2], 0)]), "fits");
    assert_eq!(door(&[([2, 2], [2, 1], 1)]), "fits");
}

#[test]
fn a_door_above_the_ground_keeps_a_tile_from_the_edge_of_the_lot() {
    let asked = |product: &(Tgi, Vec<u8>), half: f32, level, [x, z]: [i32; 2]| {
        // The wall behind the tile.
        let mut scene = with_walls(&[([x, z], [x + 1, z], level)], product.clone());
        scene.replaced.extend(upper_storey());
        let mut answer = "";
        with_lot_scene(FRAME, false, &scene, |package| {
            let object = jig(JIG_MODEL);
            let mut wide = area(7, 0.4, 3);
            wide.points = vec![[-half, -0.4], [half, -0.4], [half, 0.4], [-half, 0.4]];
            wide.bounds = [-half, -0.4, half, 0.4];
            with_areas(object, vec![wide]);
            let middle = [x, z].map(|v| v as f32 + 0.5);
            answer = rule(package, object, (level, middle, 0.));
        });
        answer
    };
    let door = passage(1);
    for (tile, half, answer) in [
        ([1, 1], 0.5, "fits"),
        ([1, 1], 0.502, "area_outside"),
        ([4, 2], 0.5, "fits"),
        ([4, 2], 0.502, "area_outside"),
        ([0, 1], 0.4, "area_outside"),
        ([5, 1], 0.4, "area_outside"),
        ([1, 0], 0.4, "area_outside"),
        ([1, 3], 0.4, "area_outside"),
    ] {
        assert_eq!(asked(&door, half, 1, tile), answer, "{tile:?} {half}");
    }
    // Neither a door on the ground nor another object does.
    assert_eq!(asked(&door, 0.4, 0, [0, 1]), "fits");
    let chair = product([0; 6], Rest::default());
    assert_eq!(asked(&chair, 0.4, 1, [0, 1]), "fits");
}

/// The second lot begins half a tile past the first one, at X 6.5.
#[test]
fn a_building_stays_off_the_other_lots() {
    let building = |categories, high: f32, angle| {
        let rest = Rest {
            categories,
            ..Rest::default()
        };
        let mut answer = "";
        with_product([0; 6], rest, vec![], |object| {
            let package = crate::save_resource_scope::active_package().unwrap();
            let both = with_second_lot(&package.unwrap(), [6.5, 5., 0., 0.]);
            add_second_lot(READERS.lock().unwrap().active.as_mut().unwrap(), &both);
            set_model_box(object, [[-0.4, 0., -0.4], [high, 0., 0.4]]);
            answer = rule(&both, object, (0, [0.5, 2.5], angle));
        });
        answer
    };
    for categories in [0x20, 0x4000] {
        assert_eq!(building(categories, 6.5, 0.), "whole_lots");
        // Its box ends where the other lot begins, or points away from it.
        assert_eq!(building(categories, 6., 0.), "fits");
        assert_eq!(building(categories, 6.5, PI), "fits");
    }
    assert_eq!(building(0, 6.5, 0.), "fits");
}

const PICTURE_MODEL: Tgi = Tgi {
    instance: 0xB17,
    ..JIG_MODEL
};

/// A picture on the lot in the middle of a tile, `behind` deep to its back.
fn hung_picture(tile: [f32; 2], behind: f32, left: f32) -> u64 {
    let picture = scripted_neighbour(PICTURE_MODEL, tile, 0.3);
    let mut own = area(7, 0.3, 3);
    own.points = vec![[left, -behind], [0.3, -behind], [0.3, 0.3], [left, 0.3]];
    own.bounds = [left, -behind, 0.3, 0.3];
    super::options::placed_areas(picture, vec![own]);
    let [x, z] = tile.map(|v| v + 0.5);
    super::options::stand(picture, [x, 5., z]);
    set_model_box(picture, [[-0.3, 0., -0.3], [0.3, 1., 0.3]]);
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.lot_ids.insert(LOT);
    reader.dynamic.get_mut(&picture).unwrap().manager = Some(LOT);
    picture
}

/// Their areas do not touch, but both need the wall between their tiles.
#[test]
fn a_door_does_not_open_the_wall_of_a_picture() {
    let door = |tile, behind, left| {
        let mut scene = walled(HOLDS, passage(1));
        let (_, picture) = product([0, 0, 0x4002, 0, 0, 0], Rest::default());
        scene.replaced.push((PICTURE_MODEL, picture));
        let mut answer = "";
        with_lot_scene(FRAME, false, &scene, |package| {
            let door = jig(JIG_MODEL);
            with_areas(door, vec![area(7, 0.3, 3)]);
            set_model_box(door, [[-0.3, 0., -0.3], [0.3, 2., 0.3]]);
            hung_picture(tile, behind, left);
            // Behind the wall, which it opens from the other side.
            answer = rule(package, door, (0, [1.5, 1.5], PI));
        });
        answer
    };
    assert_eq!(door([1., 2.], 0.55, -0.3), "whole_shared_wall");
    // It ends before the tile of the door.
    assert_eq!(door([1., 2.], 0.45, -0.3), "fits");
    // It reaches into that tile, but the next edge holds it.
    assert_eq!(door([2., 2.], 0.55, -0.55), "fits");
}

/// Two pictures on one spot count for each other in the turn that the tested
/// one has now, whatever turn is tested.
#[test]
fn a_picture_that_stands_turned_does_not_meet_the_one_it_is_turned_to() {
    for (stood, answer) in [(0., "area_object"), (PI, "fits")] {
        let picture = [0, 0, 0xc002, 0, 0, 0];
        let mut scene = walled(HOLDS, product(picture, Rest::default()));
        let (_, other) = product(picture, Rest::default());
        scene.replaced.push((PICTURE_MODEL, other));
        with_lot_scene(FRAME, false, &scene, |package| {
            human_sims();
            hung_picture([1., 2.], 0.4, -0.3);
            let own = hung_picture([4., 2.], 0.4, -0.3);
            set_object_rotation(own, stood);
            assert_eq!(rule(package, own, (0, MIDDLE, 0.)), answer, "{stood}");
        });
    }
}
