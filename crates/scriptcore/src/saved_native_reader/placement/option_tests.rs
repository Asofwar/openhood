//! The option bits of a placement test on a lot, asked for an object with
//! the catalog words and the area of the game's turn-in-place jigs.

use super::*;
use crate::route_search::{height::foundation::TEST_KINDS, world::SavedSearchWorld};
use crate::{footprints::FootprintState, saved_native_reader::footprints::ObjectFootprint};
use oh_formats::{
    footprint::{Area, Footprint},
    lot::floors,
};

#[path = "carried_tests.rs"]
mod carried;

/// What the scripts ask before an animal turns on the spot.
const TURN: u32 = 0x5_a240;
const IN_FRONT_OF_DOORS: u32 = 0x200;
const TUNNELS: u32 = 0x2000;
const IGNORE_DISCOURAGED: u32 = 0x8000;
const STAIR_LANDINGS: u32 = 0x1_0000;
const PLATFORM_WALLS: u32 = 0x10_0000;
const SEA: u32 = 0x200_0000;
/// A fence product. No package has to hold it: the key type is enough.
pub(super) const FENCE: Tgi = Tgi {
    type_id: 0x0418_fe2a,
    group: 0,
    instance: 1,
};
pub(super) const FRAME: [f32; 4] = [0., 5., 0., 0.];

fn square(half: f32) -> Vec<[f32; 2]> {
    vec![[-half, -half], [half, -half], [half, half], [-half, half]]
}

pub(super) fn area(flags: u32, half: f32, surface_type: u32) -> Area {
    Area {
        name: 0xB1,
        priority: 0,
        flags,
        intersection: 0,
        surface_type,
        extra_mask: None,
        surface_attributes: 3,
        level_offset: 0,
        height: None,
        bounds: [-half, -half, half, half],
        points: square(half),
    }
}

pub(super) fn with_areas(object: u64, areas: Vec<Area>) {
    let resource = Footprint {
        version: 6,
        areas,
        slots: vec![],
    };
    let state = FootprintState::created([None; 2], [Some(&resource), None]).unwrap();
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader
        .footprints
        .insert(object, ObjectFootprint::Loaded(state));
}

/// A jig with one enabled area of half size 0.4 and no model geometry.
pub(super) fn jig(catalog: Tgi) -> u64 {
    let object = footprint_request(catalog, Some([None; 2])).object;
    with_areas(object, vec![area(7, 0.4, 3)]);
    set_model_box(object, [[f32::MAX; 3], [f32::MIN; 3]]);
    human_sims();
    object
}

pub(super) const YES: (i8, Option<String>) = (1, None);
pub(super) const NO: (i8, Option<String>) = (0, None);

/// Places an object without a script on tile (1, 0) with one area.
fn neighbour(catalog: Tgi, flags: u32) -> u64 {
    let object = scripted_neighbour(catalog, [1., 0.], 0.3);
    placed_areas(object, vec![area(flags | 4, 0.3, 1)]);
    object
}

/// Gives a placed object without a script these areas.
pub(super) fn placed_areas(object: u64, areas: Vec<Area>) {
    let resource = Footprint {
        version: 6,
        areas,
        slots: vec![],
    };
    let mut state = FootprintState::created([None; 2], [Some(&resource), None]).unwrap();
    state.registered = true;
    state.angle = Some(0.);
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader
        .footprints
        .insert(object, ObjectFootprint::Loaded(state));
    reader.components.get_mut(&object).unwrap().script_class = None;
}

/// Turns a placed object on its lot, as its Footprint component keeps it.
fn turn_areas(object: u64, angle: f32) {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&object) else {
        panic!("no loaded footprint");
    };
    state.angle = Some(angle);
}

#[test]
fn every_option_of_the_scripts_answers_on_a_free_spot() {
    with_lot(|_| {
        let jig = jig(FREE_MODEL);
        for flags in [
            0,
            0x10,
            0x40,
            IN_FRONT_OF_DOORS,
            0x240,
            TUNNELS,
            0x2010,
            IGNORE_DISCOURAGED,
            STAIR_LANDINGS,
            0x4_0010,
            PLATFORM_WALLS,
            0x10_2010,
            TURN,
            0x25_a240,
            0x35_a240,
            SEA,
        ] {
            assert_eq!(pose_answer(jig, flags, FREE_SPOT), YES, "{flags:#x}");
            // The Sim's own octagon takes the same options.
            assert_eq!(pose_answer(7, flags, FREE_SPOT), YES, "Sim {flags:#x}");
        }
    });
}

#[test]
fn an_object_in_a_doorway_is_skipped_only_in_front_of_doors() {
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    with_lot(|_| {
        let jig = jig(FREE_MODEL);
        neighbour(DOOR_MODEL, 1);
        for object in [jig, 7] {
            assert_eq!(pose_answer(object, 0, SPOT), NO);
            // The door keeps its placement areas under TemporaryPlacement.
            assert_eq!(pose_answer(object, 0x40, SPOT), NO);
            assert_eq!(pose_answer(object, IN_FRONT_OF_DOORS, SPOT), YES);
        }
    });
    with_lot(|_| {
        let jig = jig(FREE_MODEL);
        neighbour(FREE_MODEL, 1);
        for object in [jig, 7] {
            assert_eq!(pose_answer(object, IN_FRONT_OF_DOORS, SPOT), NO);
            // It has no routing area, which TemporaryPlacement asks for.
            assert_eq!(pose_answer(object, 0x40, SPOT), YES);
        }
    });
}

/// A plant has no model, but its Tree component has a box all the same.
#[test]
fn a_tree_keeps_its_tile() {
    use crate::saved_native_reader::placement::{
        areas::placed_box,
        subject::{joined_box, missing_plant},
    };
    use crate::saved_native_reader::plant_bounds::GroupBounds;
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    const CROWN: [[f32; 3]; 2] = [[-2., -0.5, -2.], [2., 3., 2.]];
    with_lot(|_| {
        let jig = jig(FREE_MODEL);
        let tree = component_request(FREE_MODEL, Some([None; 2]), false).object;
        furnish_tile(tree, [1., 0.], 0.3);
        placed_areas(tree, vec![area(5, 0.3, 1)]);
        // What has neither a model nor plants is in nobody's way.
        assert_eq!(pose_answer(jig, 0, SPOT), YES);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let handle = reader.world.handle_for_guid(tree).unwrap();
            let world = &mut reader.world;
            assert!(world.configure_dynamic_receivers(handle, false, false, true, false));
            // Without its template it has no box, which the check names.
            let named = missing_plant(reader, reader.world.get(handle).unwrap());
            let named = named.expect("a plant without a box");
            assert!(named.contains(&format!("object={tree:016X}")), "{named}");
            let crown = GroupBounds::of_box(CROWN);
            reader.tree_bounds.insert(tree, crown);
            assert_eq!(
                missing_plant(reader, reader.world.get(handle).unwrap()),
                None
            );
            assert!(reader.world.set_dynamic_position(handle, SPOT));
            let object = reader.world.get(handle).unwrap();
            assert_eq!(joined_box(reader, object), Ok(Some(CROWN)));
            let high = [[-0.5, 4.5, -1.5], [3.5, 8., 2.5]];
            assert_eq!(placed_box(reader, object), Some(high));
        }
        for object in [jig, 7] {
            assert_eq!(pose_answer(object, 0, SPOT), NO);
        }
    });
}

#[test]
fn a_discouraging_area_is_skipped_only_on_request() {
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    with_lot(|_| {
        let jig = jig(FREE_MODEL);
        neighbour(FREE_MODEL, 9);
        for object in [jig, 7] {
            assert_eq!(pose_answer(object, 0, SPOT), NO);
            assert_eq!(pose_answer(object, IGNORE_DISCOURAGED, SPOT), YES);
        }
    });
    with_lot(|_| {
        let jig = jig(FREE_MODEL);
        neighbour(FREE_MODEL, 1);
        assert_eq!(pose_answer(jig, IGNORE_DISCOURAGED, SPOT), NO);
    });
}

/// Worlds place products that no package has. The original leaves such an
/// object out of the test, whatever its areas say.
#[test]
fn an_object_whose_product_is_missing_takes_no_place() {
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    for intersection in [0, 0x100, 0x200] {
        with_lot(|_| {
            let jig = jig(FREE_MODEL);
            let other = scripted_neighbour(MOVABLE_MODEL, [1., 0.], 0.3);
            let mut own = area(5, 0.3, 1);
            own.intersection = intersection;
            placed_areas(other, vec![own]);
            for object in [jig, 7] {
                assert_eq!(pose_answer(object, 0, SPOT), NO);
            }
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let mut catalogs = reader.resources().catalogs.borrow_mut();
            catalogs.insert(MOVABLE_MODEL, None);
            drop(catalogs);
            drop(readers);
            for object in [jig, 7] {
                assert_eq!(pose_answer(object, 0, SPOT), YES, "{intersection:#x}");
            }
        });
    }
}

/// Saved steps within level 0 over x..x + 1 and z 0..3.
fn level_flight(x: f32) -> Vec<u8> {
    let mut bytes = words(&[6, 1, 42]);
    bytes.extend([7u16, 3, 5, 9].into_iter().flat_map(u16::to_le_bytes));
    bytes.extend(123u64.to_le_bytes());
    bytes.extend(words(&[4]));
    let [near, far] = [x, x + 1.].map(f32::to_bits);
    bytes.extend(words(&[near, 0, 0, far, 3f32.to_bits(), 0]));
    bytes.extend(words(&[0, 0]));
    bytes
}

#[test]
fn stair_landings_count_unless_the_option_allows_them() {
    for (x, landing, body) in [(1.5, true, false), (0.7, true, true), (2.5, false, false)] {
        let stairs = level_flight(x);
        let scene = Scene {
            stairs: Some(&stairs),
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            let named = |near| if near { NO } else { YES };
            assert_eq!(pose_answer(jig, 0, FREE_SPOT), named(landing), "{x}");
            assert_eq!(
                pose_answer(jig, STAIR_LANDINGS, FREE_SPOT),
                named(body),
                "{x}"
            );
        });
    }
}

#[test]
fn tunnel_portals_block_routable_areas_unless_the_option_allows_them() {
    for (selector, allowed) in [(19, true), (24, true), (18, false)] {
        let scene = Scene {
            cover: Some(selector),
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            for object in [jig, 7] {
                assert_eq!(pose_answer(object, 0x10, FREE_SPOT), NO, "{selector}");
                let open = if allowed { YES } else { NO };
                assert_eq!(
                    pose_answer(object, 0x10 | TUNNELS, FREE_SPOT),
                    open,
                    "{selector}"
                );
                // Without Routable the routing shapes are not read at all.
                assert_eq!(pose_answer(object, 0, FREE_SPOT), YES);
            }
        });
    }
}

#[test]
fn an_area_stays_on_the_platform_of_its_centre() {
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(41, 5));
    with_lot(|_| {
        let jig = jig(FREE_MODEL);
        // Tile (3, 2) is a platform.
        assert_eq!(pose_answer(jig, 0, [3.5, 5., 2.5]), YES);
        for x in [3.2, 2.8] {
            assert_eq!(pose_answer(jig, 0, [x, 5., 2.5]), NO, "{x}");
            assert_eq!(pose_answer(jig, PLATFORM_WALLS, [x, 5., 2.5]), YES, "{x}");
        }
    });
}

/// Object flag 30, as on bookcases, keeps an object off platforms. Only the
/// tested point counts, with or without own areas.
#[test]
fn a_catalog_flag_keeps_an_object_off_platforms() {
    const PLATFORM: [f32; 3] = [3.5, 5., 2.5];
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(41, 5));
    for (flags, on_platform) in [(0, YES), (0x4000_0000, NO)] {
        for areas in [true, false] {
            with_catalog([flags, 0, 0, 0, 0, 0], |object| {
                if !areas {
                    with_areas(object, vec![]);
                }
                for (options, spot, answer) in [
                    (0, FREE_SPOT, YES),
                    (0, PLATFORM, on_platform.clone()),
                    (PLATFORM_WALLS, PLATFORM, on_platform.clone()),
                    (PLATFORM_WALLS, [2.8, 5., 2.5], YES),
                ] {
                    let got = pose_answer(object, options, spot);
                    assert_eq!(got, answer, "{flags:#x} {areas} {options:#x} {spot:?}");
                }
            });
        }
    }
}

#[test]
fn a_floor_object_needs_a_flat_floor() {
    const SPOT: [f32; 3] = [0.5, 5., 2.5];
    for (height, answer) in [(0.04_f32, YES), (0.06, NO)] {
        let mut heights = words(&[1, 7, 5, 1]);
        for x in 0..7 {
            for z in 0..5 {
                let raised = x == 0 && z == 2;
                heights.extend(if raised { height } else { 0. }.to_le_bytes());
            }
        }
        let scene = Scene {
            replaced: vec![(floors::height_grid_key(LOT), heights)],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            assert_eq!(pose_answer(jig(FREE_MODEL), 0, SPOT), answer, "{height}");
            // Object flag 17 exempts the catalog.
            assert_eq!(pose_answer(jig(JIG_MODEL), 0, SPOT), YES, "{height}");
        });
    }
}

/// The lot whose only wall segment is of product `key`.
/// The lot with a wall of this product, which is entry 5 of its key table.
pub(super) fn walled(key: Tgi) -> Scene<'static> {
    let mut attributes = words(&[4, 1, 1, 5]);
    attributes.extend([0; 2]);
    let mut keys = vec![3, 0, 0];
    keys.extend(words(&[1, key.type_id, key.group]));
    keys.extend(key.instance.to_le_bytes());
    keys.extend(5_u16.to_le_bytes());
    let key = |type_id, group| Tgi {
        type_id,
        group,
        instance: LOT,
    };
    Scene {
        replaced: vec![
            (key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf), attributes),
            (key(types::LOT_KEYS, 0), keys),
        ],
        ..Scene::default()
    }
}

/// A wall product of version 1 with this word at `+0x8C`.
fn wall_product(kind: u32) -> Vec<u8> {
    let mut data = words(&[1, 2, 12]);
    data.extend([0; 16 + 2 + 13 + 8 + 1 + 4 + 4 + 1 + 1 + 4]);
    data.extend(words(&[10, kind, 0, 0, 0, 0, 0, 0]));
    data
}

#[test]
fn a_known_wall_or_fence_under_the_area_is_an_established_failure() {
    // The fixture's wall runs from (2, 1) to (3, 2).
    const ON_WALL: [f32; 3] = [2.5, 5., 1.5];
    with_lot_scene(FRAME, false, &walled(FENCE), |_| {
        let jig = jig(FREE_MODEL);
        assert_eq!(pose_answer(jig, 0, ON_WALL), NO);
        assert_eq!(pose_answer(jig, 0, [1.5, 5., 2.5]), YES);
    });
    // Only the two solid kinds of wall stop an area.
    let wall = Tgi {
        type_id: oh_formats::catalog_wall::TYPE,
        ..FENCE
    };
    for (kind, answer) in [(0, NO), (1, NO), (2, YES), (3, YES)] {
        let mut scene = walled(wall);
        scene.replaced.push((wall, wall_product(kind)));
        with_lot_scene(FRAME, false, &scene, |_| {
            assert_eq!(pose_answer(jig(FREE_MODEL), 0, ON_WALL), answer, "{kind}");
        });
    }
    // Without the saved wall kinds the crossing has no answer.
    with_lot(|_| {
        let unread = (0, Some("area_wall".to_owned()));
        assert_eq!(pose_answer(jig(FREE_MODEL), 0, ON_WALL), unread);
    });
}

/// A wall product key.
pub(super) const WALL: Tgi = Tgi {
    type_id: oh_formats::catalog_wall::TYPE,
    ..FENCE
};

/// The lot with this product, of a wall with the flags, on its one segment
/// and a jig that keeps the `sides` free. The segment runs from (2, 1) to
/// (3, 2), or along the front of tile (1, 1), from (1, 2) to (2, 2).
pub(super) fn free_side_scene(
    product: Option<(Tgi, u32)>,
    sides: u32,
    straight: bool,
) -> Scene<'static> {
    let mut scene = match product {
        Some((key, _)) => walled(key),
        None => Scene::default(),
    };
    if let Some((WALL, flags)) = product {
        let mut data = wall_product(1);
        let at = data.len() - 24;
        data[at..at + 4].copy_from_slice(&flags.to_le_bytes());
        scene.replaced.push((WALL, data));
    }
    if straight {
        let query = Tgi {
            type_id: types::LOT_WALL,
            group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
            instance: LOT,
        };
        let [one, two] = [1_f32, 2.].map(f32::to_bits);
        let graph = words(&[
            1, 0, 7, 5, 0, 0, 0, 2, 1, one, two, 0, 2, two, two, 0, 1, 0, 1, 1, 1, 0, 2, 0,
        ]);
        scene.replaced.push((query, graph));
    }
    let catalog = catalog_definition(0x1a, &[0, 0, sides, 0x1c, 0, 0]);
    scene.replaced.push((JIG_MODEL, catalog));
    scene
}

/// The answer and the code of the error list for the object at this pose.
pub(super) fn coded_answer(object: u64, point: [f32; 3], angle: f32) -> (i8, Option<Vec<u64>>) {
    let (answer, codes, _) = reported_answer(object, point, angle);
    (answer, codes)
}

/// The answer with the codes and the objects of the error list.
fn reported_answer(
    object: u64,
    point: [f32; 3],
    angle: f32,
) -> (i8, Option<Vec<u64>>, Option<Vec<u64>>) {
    flagged_answer(object, 0, point, angle)
}

/// As [`reported_answer`], with the option flags of the call.
#[allow(unsafe_code)]
fn flagged_answer(
    object: u64,
    flags: u32,
    point: [f32; 3],
    angle: f32,
) -> (i8, Option<Vec<u64>>, Option<Vec<u64>>) {
    use crate::{native::safearray, saved_native_reader::placement_pqi};
    use std::ptr::{addr_of_mut, null_mut};
    let (sin, cos) = (angle * 0.5).sin_cos();
    let rotation = [0., sin, 0., cos];
    let (mut count, mut kinds) = (0_u32, null_mut::<std::ffi::c_void>());
    let mut owners = null_mut::<std::ffi::c_void>();
    // SAFETY: the arguments and the three outputs live through the call.
    unsafe {
        let outputs = placement_pqi::errors::Outputs::new(
            1,
            addr_of_mut!(count).cast(),
            addr_of_mut!(kinds).cast(),
            addr_of_mut!(owners).cast(),
            false,
        );
        let answer = placement_pqi::diagnose_automation(
            "World_TestObjectPlacementPQEI",
            object,
            flags,
            null_mut(),
            point.as_ptr().cast(),
            rotation.as_ptr().cast(),
            outputs,
        );
        let codes = safearray::read::<u64>(kinds).flatten();
        let blockers = safearray::read::<u64>(owners).flatten();
        for descriptor in [kinds, owners] {
            if !descriptor.is_null() {
                safearray::destroy(descriptor);
            }
        }
        (answer, codes, blockers)
    }
}

/// The front of a cookie maker takes no wall or fence along its tile.
#[test]
fn a_side_that_must_stay_free_takes_no_wall() {
    const FRONT: u32 = 0x200;
    let unread = (0, Some("whole_wall".to_owned()));
    let answers = |product, sides, spot: [f32; 3]| {
        let mut answer = None;
        with_lot_scene(FRAME, false, &free_side_scene(product, sides, true), |_| {
            let jig = jig(JIG_MODEL);
            with_areas(jig, vec![area(7, 0.4, 3)]);
            answer = Some(pose_answer(jig, 0, spot));
        });
        answer.unwrap()
    };
    let [behind, before] = [[1.5, 5., 1.5], [1.5, 5., 2.5]];
    // The rim of a platform has a product without the flag.
    for (product, with_front) in [
        (Some((FENCE, 0)), NO),
        (Some((WALL, 0x100)), NO),
        (Some((WALL, 0)), YES),
        (None, unread),
    ] {
        assert_eq!(answers(product, FRONT, behind), with_front, "{product:?}");
        assert_eq!(answers(product, 0, behind), YES, "{product:?}");
        // The other sides of that tile, and the wall at the back.
        assert_eq!(answers(product, 0x1c0, behind), YES, "{product:?}");
        assert_eq!(answers(product, FRONT, before), YES, "{product:?}");
    }
    assert_eq!(answers(Some((FENCE, 0)), 0x80, before), NO);
}

/// The content that a wall of the save is from can be gone. The wall stands
/// all the same, and nothing is known against a picture on it.
#[test]
fn a_wall_without_its_product_holds_a_picture() {
    use crate::saved_native_reader::{lot_queries, placement::wall_fit::WallObject};
    const BEHIND: u32 = 2;
    let refusal = |product: Option<(Tgi, u32)>, gone: bool, octant: u8| {
        let mut scene = free_side_scene(product, BEHIND, true);
        scene.replaced.retain(|(key, _)| !gone || *key != WALL);
        for (_, data) in scene.replaced.iter_mut().filter(|(key, _)| *key == WALL) {
            // A wall that does not count as a fence.
            let at = data.len() - 32 + 4;
            data[at..at + 4].fill(0);
        }
        let mut found = None;
        with_lot_scene(FRAME, false, &scene, |package| {
            let jig = jig(JIG_MODEL);
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let areas = crate::saved_native_reader::footprints::pair::state(reader, jig).unwrap();
            let own = WallObject::read(reader, areas.as_deref(), jig);
            let own = own.unwrap().unwrap();
            let angle = f32::from(octant) * std::f32::consts::FRAC_PI_4;
            found = Some(lot_queries::with_world(reader, Some(package), |world| {
                own.unmet(world, LOT, 0, [1.5, 2.5], angle)
            }));
        });
        found.unwrap()
    };
    let none = Ok(Some("no wall holds the object there"));
    assert_eq!(refusal(Some((WALL, 0x102)), false, 0), Ok(None));
    assert_eq!(refusal(Some((WALL, 0x102)), false, 2), none);
    let unfit = Ok(Some("the wall there holds no such object"));
    assert_eq!(refusal(Some((WALL, 0x100)), false, 0), unfit);
    assert_eq!(refusal(Some((WALL, 0x102)), true, 0), Ok(None));
    // The save can lack the row of the wall too.
    assert_eq!(refusal(None, true, 0), Ok(None));
    assert_eq!(refusal(None, true, 2), none);
}

/// Each side turns with the object, in steps of an eighth, and the error
/// list names the wall.
#[test]
fn the_free_sides_turn_with_the_object() {
    use std::f32::consts::FRAC_PI_4;
    const SIDES: [u32; 4] = [0x200, 0x40, 0x80, 0x100];
    // The side of this tile at the larger Z, then the two sides that the
    // turned box has along the diagonal of the default wall.
    let quarters = (0..4).map(|n| (true, [1.5, 5., 1.5], 2 * n, SIDES[n]));
    let eighths = (0..4).flat_map(|n| {
        let next = SIDES[(n + 1) % 4];
        [
            (false, [2.677, 5., 1.323], 2 * n + 1, next),
            (false, [2.323, 5., 1.677], 2 * n + 1, SIDES[(n + 3) % 4]),
        ]
    });
    for (straight, spot, eighth, blocked) in quarters.chain(eighths) {
        for side in SIDES {
            let scene = free_side_scene(Some((FENCE, 0)), side, straight);
            with_lot_scene(FRAME, false, &scene, |_| {
                let jig = jig(JIG_MODEL);
                with_areas(jig, vec![area(7, 0.2, 3)]);
                // The angle of the box is the nearest eighth.
                for lean in [-0.1, 0., 0.1] {
                    let answer = coded_answer(jig, spot, eighth as f32 * FRAC_PI_4 + lean);
                    let expected = if side == blocked {
                        (0, Some(vec![0x46]))
                    } else {
                        (1, None)
                    };
                    assert_eq!(answer, expected, "{side:#x} {eighth} {lean} {spot:?}");
                }
            });
        }
    }
}

/// An outline that a script set is an area of its own, but it does not move
/// the sides of the object.
#[test]
fn a_contour_from_a_script_does_not_widen_the_free_sides() {
    let spot = [1.5, 5., 1.2];
    let mut scene = free_side_scene(Some((FENCE, 0)), 0x200, true);
    // Moving an object reads one more room grid.
    let mut rooms = words(&[1, 6, 4, 1]);
    rooms.extend([0; 6 * 4 * 4 * 2]);
    let key = oh_formats::lot::rooms::definition_key(LOT, 1);
    scene.replaced.push((key, rooms));
    for (half, answer) in [(0.2, YES), (0.5, NO)] {
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(JIG_MODEL);
            with_areas(jig, vec![area(7, half, 3)]);
            crate::saved_native_reader::set_object_position(jig, spot);
            assert!(script_contour(jig, spot, 0.5, true));
            assert_eq!(pose_answer(jig, 0, spot), answer, "{half}");
        });
    }
}

/// A fence product of version 8 without models. Its key 0 is a wall, which a
/// fence with a half wall names.
fn fence_product(half_wall: bool) -> Vec<u8> {
    let mut body = words(&[0, 15]);
    body.extend([0; 16 + 2 + 12 + 1 + 29]);
    body.extend(words(&[u32::MAX, u32::MAX, u32::MAX, 1]));
    body.extend([0, 0]);
    body.extend(words(&[if half_wall { 0 } else { u32::MAX }]));
    let mut data = words(&[8, 4 + body.len() as u32, 20]);
    data.extend(body);
    data.extend(words(&[1, WALL.type_id, WALL.group, 1, 0]));
    data
}

/// The error list tells a wall, a fence and a fence with a half wall apart.
#[test]
fn a_wall_under_the_area_has_the_code_of_its_kind() {
    const ON_WALL: [f32; 3] = [2.5, 5., 1.5];
    for (key, kind, code) in [
        (WALL, 0, 0x46),
        (WALL, 1, 0x47),
        (FENCE, 0, 0x47),
        (FENCE, 1, 0x48),
    ] {
        let mut scene = walled(key);
        let product = if key == WALL {
            wall_product(kind)
        } else {
            fence_product(kind == 1)
        };
        scene.replaced.push((key, product));
        with_lot_scene(FRAME, false, &scene, |_| {
            let answer = coded_answer(jig(FREE_MODEL), ON_WALL, 0.);
            assert_eq!(answer, (0, Some(vec![code])), "{key:?} {kind}");
        });
    }
}

/// Two segments that cross at (2.5, 1.5): the one of [`walled`] and one of
/// this product. The original names the kind it meets first, and its order is
/// not known.
#[test]
fn walls_of_two_kinds_under_the_area_leave_its_code_open() {
    const ON_WALL: [f32; 3] = [2.5, 5., 1.5];
    for (second, code) in [(FENCE, Some(vec![0x47])), (WALL, None)] {
        let mut scene = walled(FENCE);
        let mut attributes = words(&[4, 2, 1]);
        attributes.extend([5, 0, 0, 0, 0, 0, 2, 0, 0, 0, 6, 0, 0, 0, 0, 0]);
        scene.replaced[0].1 = attributes;
        let keys = &mut scene.replaced[1].1;
        keys[3..7].copy_from_slice(&2_u32.to_le_bytes());
        keys.extend(words(&[second.type_id, second.group]));
        keys.extend(second.instance.to_le_bytes());
        keys.extend(6_u16.to_le_bytes());
        scene.replaced.push((WALL, wall_product(0)));
        let query = Tgi {
            type_id: types::LOT_WALL,
            group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
            instance: LOT,
        };
        let [one, two, three] = [1_f32, 2., 3.].map(f32::to_bits);
        let mut graph = words(&[1, 0, 7, 5, 0, 0, 0, 4]);
        graph.extend(words(&[1, two, one, 0, 2, three, two, 0]));
        graph.extend(words(&[3, two, two, 0, 4, three, one, 0]));
        graph.extend(words(&[1, 0, 2, 1, 1, 0, 2, 0, 2, 3, 0, 4, 0]));
        scene.replaced.push((query, graph));
        with_lot_scene(FRAME, false, &scene, |_| {
            let answer = coded_answer(jig(FREE_MODEL), ON_WALL, 0.);
            assert_eq!(answer, (0, code), "{second:?}");
        });
    }
}

/// An object with one area of half size `half` on this kind of ground.
fn on_ground(surface: u32, half: f32) -> u64 {
    on_ground_of(FREE_MODEL, surface, half)
}

fn on_ground_of(catalog: Tgi, surface: u32, half: f32) -> u64 {
    let object = jig(catalog);
    with_areas(object, vec![area(7, half, surface)]);
    object
}

/// A pond half a metre deep over the whole lot, whose ground lies at 5.0.
fn pond() -> Scene<'static> {
    let depths = [1, 7, 5].map(u32::to_le_bytes).concat();
    let depths = [depths, 0.5_f32.to_le_bytes().repeat(35)].concat();
    Scene {
        replaced: vec![(floors::terrain_grid_key(LOT), depths)],
        ..Scene::default()
    }
}

fn set_sea(level: f32) {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.routing.as_mut().unwrap().sea_level = Some(level);
}

/// Skaters spin on a pond, swimmers and divers play in the sea, a float
/// drifts in a pool and a jetpack flies over all of them. An area that names
/// several kinds of ground takes a mix of them. The script asks for the
/// skaters with an error list.
#[test]
fn water_takes_only_the_areas_that_name_it() {
    const WATER: [f32; 3] = [4.5, 5., 1.5];
    let dry = Scene::default;
    let pool = Scene {
        basement: true,
        physics: true,
        ..dry()
    };
    // A pool and the sea are open to what flies, a pond is not.
    for (scene, sea, spot, taken) in [
        (dry(), None, FREE_SPOT, 0x1),
        (pond(), None, FREE_SPOT, 0x8),
        (dry(), Some(5.5), FREE_SPOT, 0x4000 | 0x40),
        (dry(), Some(5.75), FREE_SPOT, 0x4000 | 0x8000 | 0x40),
        (pool, None, WATER, 0x4 | 0x40),
    ] {
        with_lot_scene(FRAME, false, &scene, |_| {
            if let Some(sea) = sea {
                set_sea(sea);
            }
            for surface in [
                0x4, 0x8, 0xc, 0x40, 0x41, 0x43, 0x4000, 0x8000, 0x4001, 0x4003, 0xc009,
            ] {
                let answer = if surface & taken != 0 { YES } else { NO };
                let object = on_ground(surface, 0.4);
                let place = format!("{surface:#x} {taken:#x}");
                assert_eq!(pose_answer(object, 0, spot), answer, "{place}");
            }
            for (surface, code) in [
                (0x1, 0x2c),
                (0x2, 0x2e),
                (0x3, 0x30),
                (0x4, 0x34),
                (0x8, 0x37),
                (0xc, 0x3d),
                (0x4000, 0x39),
            ] {
                if surface & taken == 0 {
                    let answer = coded_answer(on_ground(surface, 0.4), spot, 0.);
                    assert_eq!(answer, (0, Some(vec![code])), "{surface:#x} {taken:#x}");
                }
            }
        });
    }
}

/// A float stays wholly within its pool. An object for water does too, while
/// a jetpack may hang over the rim.
#[test]
fn a_float_does_not_drift_over_the_rim_of_its_pool() {
    let scene = Scene {
        basement: true,
        physics: true,
        replaced: vec![(
            JIG_MODEL,
            catalog_definition(0x1a, &[0x8_0000, 0, 0, 0x1c, 0, 0]),
        )],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        for (x, inside) in [(4.5, YES), (4.2, NO)] {
            let spot = [x, 5., 1.5];
            assert_eq!(pose_answer(on_ground(0x4, 0.4), 0, spot), inside, "{x}");
            let floats = on_ground_of(JIG_MODEL, 0, 0.4);
            assert_eq!(pose_answer(floats, 0, spot), inside, "{x}");
            assert_eq!(pose_answer(on_ground(0x41, 0.4), 0, spot), YES, "{x}");
        }
    });
}

/// Divers meet on the bottom of a diving lot. The storey above its ground is
/// in the sea as well.
#[test]
fn a_diving_lot_is_in_the_sea_on_two_levels() {
    const ABOVE: [f32; 3] = [0.5, 8., 2.5];
    for (class, levels) in [(1_u32, [YES, YES]), (0, [YES, NO])] {
        let mut replaced = upper_storey();
        let (_, description) = replaced.last_mut().unwrap();
        description[98..102].copy_from_slice(&class.to_le_bytes());
        description[102..106].copy_from_slice(&0x50_u32.to_le_bytes());
        // Nothing is painted, so that no level has a floor.
        for (key, data) in &mut replaced {
            if *key == floors::floor_pattern_key(LOT) {
                data[16..].fill(0);
            }
        }
        let scene = Scene {
            replaced,
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            set_sea(20.);
            let divers = on_ground(0x4003, 0.4);
            for (spot, answer) in [FREE_SPOT, ABOVE].into_iter().zip(levels.clone()) {
                assert_eq!(pose_answer(divers, 0, spot), answer, "{class} {spot:?}");
            }
            assert_eq!(pose_answer(on_ground(0x3, 0.4), 0, FREE_SPOT), NO);
            // A diver comes up to the storey without a floor. The script asks
            // for a temporary place in the sea.
            const SURFACE: u32 = SEA | 0x40;
            assert_eq!(pose_answer(7, SURFACE, ABOVE), levels[1], "{class}");
            assert_eq!(pose_answer(7, 0x40, ABOVE), NO, "{class}");
        });
    }
}

/// A jig with one enabled area that does not count what `exempts` names.
fn exempting(catalog: Tgi, exempts: u32) -> u64 {
    let object = jig(catalog);
    let mut own = area(7, 0.4, 3);
    own.intersection = exempts;
    with_areas(object, vec![own]);
    object
}

/// The meteor falls on objects and Sims, on any ground without water and
/// outside of rooms, whatever the slope.
#[test]
fn a_meteor_falls_on_what_stands_there() {
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    with_lot(|_| {
        neighbour(FREE_MODEL, 1);
        for (exempts, answer) in [(0, NO), (0x8, NO), (0x84, YES), (0x8c, YES)] {
            let object = exempting(FREE_MODEL, exempts);
            let mut own = area(7, 0.4, 3);
            (own.intersection, own.surface_attributes) = (exempts, 6);
            with_areas(object, vec![own]);
            let options = 0x40 | 0x80 | 0x100;
            assert_eq!(pose_answer(object, 0, SPOT), answer, "{exempts:#x}");
            assert_eq!(pose_answer(object, options, FREE_SPOT), YES);
        }
    });
    with_lot_scene(FRAME, false, &pond(), |_| {
        assert_eq!(pose_answer(exempting(FREE_MODEL, 0x8c), 0, FREE_SPOT), NO);
    });
}

/// Jigs of one kind may lie on each other. Kinds are told apart by the two
/// flag words of the catalog alone.
#[test]
fn objects_with_the_same_catalog_flags_do_not_count_for_an_area_that_says_so() {
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    let words = |flags, secondary| catalog_definition(0x1a, &[flags, secondary, 0, 0x1c, 0, 0]);
    for (own, answer) in [([0x2, 0x100], YES), ([0x2, 0], NO), ([0x42, 0x100], NO)] {
        let scene = Scene {
            replaced: vec![
                (JIG_MODEL, words(own[0], own[1])),
                (MOVABLE_MODEL, words(0x2, 0x100)),
            ],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            neighbour(MOVABLE_MODEL, 1);
            let brawl = exempting(JIG_MODEL, 0x80);
            assert_eq!(pose_answer(brawl, 0, SPOT), answer, "{own:x?}");
            assert_eq!(pose_answer(exempting(JIG_MODEL, 0), 0, SPOT), NO);
        });
    }
}

/// The area of the placed object can name its like as well. It counts for
/// all others, and for its like unless both stack and stand in one pose.
#[test]
fn an_area_that_leaves_out_its_like_counts_for_the_others() {
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    const ASIDE: [f32; 3] = [1.6, 5., 0.5];
    const STACKS: u32 = 0x2_0000;
    // What the unturned rotation of a pose test comes to.
    const UNTURNED: f32 = f32::from_bits(0x3a35_04f3);
    let words = |flags, build: u32| {
        let mut catalog = catalog_definition(0x1a, &[flags, 0x100, 0, 0x1c, 0, 0]);
        // The last word before the floor fields holds the build categories.
        let end = catalog.len() - 36 - 28;
        catalog[end - 4..end].copy_from_slice(&build.to_le_bytes());
        catalog
    };
    let unread = (0, Some("area_object".to_owned()));
    for (own, build, turn, at_one) in [
        (0x2, STACKS, UNTURNED, YES),
        (0x2, STACKS, UNTURNED + 0.01, NO),
        (0x2, STACKS, UNTURNED + 1e-5, unread),
        (0x2, 0, UNTURNED, NO),
        (0x42, STACKS, UNTURNED, NO),
    ] {
        let scene = Scene {
            replaced: vec![
                (JIG_MODEL, words(own, 0)),
                (MOVABLE_MODEL, words(0x2, build)),
            ],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let placed = neighbour(MOVABLE_MODEL, 1);
            let mut like = area(5, 0.3, 1);
            like.intersection = 0x88;
            placed_areas(placed, vec![like]);
            turn_areas(placed, turn);
            let object = exempting(JIG_MODEL, 0);
            let about = format!("{own:#x} {build:#x} {turn}");
            assert_eq!(pose_answer(object, 0, SPOT), at_one, "{about}");
            assert_eq!(pose_answer(object, 0, ASIDE), NO, "{about}");
            // The tested area leaves out its like without a look at the other.
            if build == 0 {
                assert_eq!(pose_answer(exempting(JIG_MODEL, 0x80), 0, SPOT), YES);
            }
        });
    }
}

/// The component of a placed object keeps the angle of its last placement. A
/// turn in place asks for a new one, so the areas turn along.
#[test]
fn the_areas_of_an_object_turned_in_place_turn_along() {
    const BESIDE: [f32; 3] = [1.5, 5., 1.5];
    with_lot(|_| {
        let placed = neighbour(MOVABLE_MODEL, 1);
        let mut long = area(5, 0.9, 1);
        long.bounds = [-0.9, -0.05, 0.9, 0.05];
        long.points = vec![[-0.9, -0.05], [0.9, -0.05], [0.9, 0.05], [-0.9, 0.05]];
        placed_areas(placed, vec![long]);
        let jig = jig(FREE_MODEL);
        assert_eq!(pose_answer(jig, 0, BESIDE), YES);
        crate::saved_native_reader::set_object_rotation(placed, std::f32::consts::FRAC_PI_2);
        assert_eq!(pose_answer(jig, 0, BESIDE), NO);
    });
}

#[test]
fn an_area_can_leave_out_counters_and_windows() {
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    // Object flag 20 is a counter, flag 4 names a window.
    for (flags, exempt) in [(0x10_0000, 0x100), (0x10, 0x200), (0, 0)] {
        let catalog = catalog_definition(0x1a, &[flags, 0, 0, 0x1c, 0, 0]);
        let scene = Scene {
            replaced: vec![(MOVABLE_MODEL, catalog)],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            neighbour(MOVABLE_MODEL, 1);
            for bit in [0x100, 0x200] {
                let answer = if bit == exempt { YES } else { NO };
                let object = exempting(FREE_MODEL, bit);
                assert_eq!(pose_answer(object, 0, SPOT), answer, "{flags:#x} {bit:#x}");
            }
        });
    }
}

/// An area names walls and fences apart. One that names both still counts
/// them when it lies wholly to one side of the middle of the object.
#[test]
fn an_area_can_leave_out_walls_and_fences() {
    const ON_WALL: [f32; 3] = [2.5, 5., 1.5];
    for (key, own) in [(WALL, 0x2), (FENCE, 0x20)] {
        let mut scene = walled(key);
        if key == WALL {
            scene.replaced.push((WALL, wall_product(0)));
        }
        with_lot_scene(FRAME, false, &scene, |_| {
            for exempts in [0, 0x2, 0x20, 0x22, 0xf6] {
                let answer = if exempts & own != 0 { YES } else { NO };
                let object = exempting(FREE_MODEL, exempts);
                assert_eq!(pose_answer(object, 0, ON_WALL), answer, "{exempts:#x}");
            }
            for (exempts, answer) in [(own, YES), (0x22, NO)] {
                let object = jig(FREE_MODEL);
                let mut aside = area(7, 0.3, 3);
                aside.intersection = exempts;
                for [x, _] in &mut aside.points {
                    *x += 0.5;
                }
                with_areas(object, vec![aside]);
                let spot = [2., 5., 1.5];
                assert_eq!(pose_answer(object, 0, spot), answer, "{exempts:#x} aside");
            }
        });
    }
}

/// A fountain jet names a point where a fence can stand, and with it no
/// stairs and no uneven floor count for any of its areas.
#[test]
fn an_area_can_leave_out_stairs_and_the_height_above() {
    let stairs = level_flight(1.5);
    let scene = Scene {
        stairs: Some(&stairs),
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        assert_eq!(pose_answer(exempting(FREE_MODEL, 0), 0, FREE_SPOT), NO);
        assert_eq!(pose_answer(exempting(FREE_MODEL, 0x40), 0, FREE_SPOT), YES);
        assert_eq!(pose_answer(on_ground(0x20, 0.4), 0, FREE_SPOT), NO);
        assert_eq!(pose_answer(on_ground(0x3f, 0.4), 0, FREE_SPOT), YES);
    });
    let slope = Scene {
        replaced: vec![special_lot::heights(|x, _| 5. + x as f32 * 0.5)],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &slope, |_| {
        assert_eq!(pose_answer(on_ground(0x20, 0.4), 0, FREE_SPOT), NO);
        assert_eq!(pose_answer(on_ground(0x3f, 0.4), 0, FREE_SPOT), YES);
        // A script that asks for the reason hears about the floor.
        let reported = reported_answer(on_ground(0x20, 0.4), FREE_SPOT, 0.);
        assert_eq!(reported, (0, Some(vec![0x3f]), Some(vec![0])));
    });
    let scene = Scene {
        replaced: basement::roof(0, 1.),
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        for (exempts, answer) in [(0, NO), (0x10, YES), (0x90, YES)] {
            let object = exempting(FREE_MODEL, exempts);
            set_model_box(object, [[-0.2, 0., -0.2], [0.2, 1.8, 0.2]]);
            let under = [3.5, 5., 1.5];
            assert_eq!(pose_answer(object, 0, under), answer, "{exempts:#x}");
        }
    });
}

/// What the area words of the installed game do not say stays refused.
#[test]
fn an_area_with_an_unknown_word_is_refused_by_name() {
    let refused = (0, Some("subject_area".to_owned()));
    with_lot(|_| {
        for surface in [0x103, 0x10003] {
            let answer = pose_answer(on_ground(surface, 0.4), 0, FREE_SPOT);
            assert_eq!(answer, refused, "{surface:#x}");
        }
        for exempts in [0x1, 0x400] {
            let answer = pose_answer(exempting(FREE_MODEL, exempts), 0, FREE_SPOT);
            assert_eq!(answer, refused, "{exempts:#x}");
        }
    });
}

/// The scripts let Sims build a snowman and an igloo wherever it snows.
#[test]
fn a_snowman_stands_under_the_open_sky() {
    const UNDER: [f32; 3] = [3.5, 5., 1.5];
    const OPEN: u32 = 0x1003;
    with_lot_scene(FRAME, false, &Scene::default(), |_| {
        assert_eq!(pose_answer(on_ground(OPEN, 0.4), 0, UNDER), YES);
    });
    for (level, upper) in [(0, false), (1, true)] {
        let mut replaced = basement::roof(level, 1.);
        if upper {
            replaced.extend(upper_storey());
        }
        let scene = Scene {
            replaced,
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let snowman = on_ground(OPEN, 0.4);
            assert_eq!(pose_answer(snowman, 0, UNDER), NO, "{level}");
            // The floor of a storey covers the whole lot, a roof its tiles.
            let beside = if upper { NO } else { YES };
            assert_eq!(pose_answer(snowman, 0, FREE_SPOT), beside, "{level}");
            assert_eq!(pose_answer(on_ground(3, 0.4), 0, UNDER), YES, "{level}");
        });
    }
}

/// The areas of a birthday cake name no ground, so the search for a place on
/// the floor goes on past every point instead of ending unanswered.
#[test]
fn a_cake_has_no_place_on_the_ground() {
    with_lot(|_| {
        let cake = on_ground(0, 0.4);
        assert_eq!(pose_answer(cake, 0, FREE_SPOT), NO);
        assert_eq!(coded_answer(cake, FREE_SPOT, 0.), (0, Some(vec![0xe9])));
    });
}

/// A laptop takes any ground, here water as well.
#[test]
fn a_laptop_is_put_down_on_any_ground() {
    for (scene, dry) in [(Scene::default(), YES), (pond(), NO)] {
        with_lot_scene(FRAME, false, &scene, |_| {
            assert_eq!(pose_answer(on_ground(3, 0.4), 0, FREE_SPOT), dry);
            assert_eq!(pose_answer(on_ground(0x20, 0.4), 0, FREE_SPOT), YES);
        });
    }
}

/// OBJD of an object that cuts a square of this side out of the floor
/// `storey` levels above its own.
fn cutting_catalog(storey: u32, side: f32) -> Vec<u8> {
    let mut data = catalog_definition(0x1a, &[0x200_0000, 0, 0, 0x1c, 0, 0]);
    // Before the shell list, a key, a word and the 36 bytes of the key table.
    let end = data.len() - 36 - 12;
    data[end - 8..end - 4].copy_from_slice(&storey.to_le_bytes());
    data[end - 4..end].copy_from_slice(&side.to_le_bytes());
    data
}

/// A Sim that lies in the snow leaves a hollow in the ground, one metre wide
/// here. It needs whole ground of its own.
#[test]
fn a_snow_angel_needs_ground_that_nothing_has_cut() {
    let scene = |storey| Scene {
        replaced: vec![
            (FREE_MODEL, cutting_catalog(storey, 1.)),
            (JIG_MODEL, cutting_catalog(0, 1.)),
        ],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene(1), |_| {
        let refused = (0, Some("subject_area".to_owned()));
        assert_eq!(pose_answer(on_ground(3, 0.05), 0, FREE_SPOT), refused);
    });
    with_lot_scene(FRAME, false, &scene(0), |_| {
        let angel = on_ground(3, 0.05);
        assert_eq!(pose_answer(angel, 0, FREE_SPOT), YES);
        // The floor mask leaves tile (2, 0) out.
        assert_eq!(pose_answer(angel, 0, [1.45, 5., 0.5]), YES);
        assert_eq!(
            coded_answer(angel, [1.6, 5., 0.5], 0.),
            (0, Some(vec![0x11]))
        );
        let wide = on_ground(3, 0.45);
        assert_eq!(
            coded_answer(wide, [1.6, 5., 0.5], 0.),
            (0, Some(vec![0x2e]))
        );
        // Its area ends at 1.2, its cut covers the tile from 1 to 2.
        let other = neighbour(JIG_MODEL, 1);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.lot_ids.insert(LOT);
            reader.dynamic.get_mut(&other).unwrap().manager = Some(LOT);
        }
        const BESIDE: [f32; 3] = [0.7, 5., 0.5];
        assert_eq!(coded_answer(angel, BESIDE, 0.), (0, Some(vec![0x11])));
        assert_eq!(pose_answer(angel, 0, [0.45, 5., 0.5]), YES);
        {
            let mut readers = READERS.lock().unwrap();
            let world = &mut readers.active.as_mut().unwrap().world;
            let handle = world.handle_for_guid(other).unwrap();
            world.set_floor_cutout_enabled(handle, false);
        }
        assert_eq!(pose_answer(angel, 0, BESIDE), YES);
    });
}

/// Other objects stand on a rug, a hollow in the snow does not.
#[test]
fn a_snow_angel_does_not_lie_on_a_rug() {
    for (secondary, category, rug) in [(0x40, 0, true), (0, 0x1000, true), (0, 0, false)] {
        let mut laid = catalog_definition(0x1a, &[0, secondary, 0, 0x1c, 0, 0]);
        // The last word before the floor fields holds the build categories.
        let end = laid.len() - 36 - 28;
        laid[end - 4..end].copy_from_slice(&u32::to_le_bytes(category));
        let scene = Scene {
            replaced: vec![(FREE_MODEL, cutting_catalog(0, 0.2)), (JIG_MODEL, laid)],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let under = neighbour(JIG_MODEL, 1);
            let mut stacking = area(5, 0.3, 1);
            stacking.intersection = 4;
            placed_areas(under, vec![stacking]);
            let angel = on_ground(3, 0.1);
            let answer = if rug { NO } else { YES };
            assert_eq!(
                pose_answer(angel, 0, [1.5, 5., 0.5]),
                answer,
                "{secondary:#x} {category:#x}"
            );
            assert_eq!(
                pose_answer(on_ground_of(MOVABLE_MODEL, 3, 0.1), 0, [1.5, 5., 0.5]),
                YES
            );
        });
    }
}

/// The tile of a door is taken whole, not only the area of the door.
#[test]
fn a_child_makes_no_snow_angel_on_the_tile_of_a_door() {
    // The door's area ends at 1.2 and 0.2.
    const AT_DOOR: [f32; 3] = [1.1, 5., 0.1];
    const BESIDE: [f32; 3] = [0.9, 5., 0.1];
    for (flags, secondary, door) in [
        (0x8, 0, true),
        (0x20, 0, true),
        (0, 0x1000, true),
        (0, 0, false),
    ] {
        let catalog = catalog_definition(0x1a, &[flags, secondary, 0, 0x1c, 0, 0]);
        let scene = Scene {
            replaced: vec![(JIG_MODEL, catalog)],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            // An area for routes alone counts as well.
            let other = neighbour(JIG_MODEL, 2);
            let angel = on_ground(0x3003, 0.05);
            let taken = if door { NO } else { YES };
            let at_door = || pose_answer(angel, 0, AT_DOOR);
            assert_eq!(at_door(), taken, "{flags:#x} {secondary:#x}");
            placed_areas(other, vec![area(5, 0.3, 1)]);
            assert_eq!(at_door(), taken, "{flags:#x} {secondary:#x}");
            assert_eq!(pose_answer(angel, 0, BESIDE), YES);
            assert_eq!(pose_answer(on_ground(0x1003, 0.05), 0, AT_DOOR), YES);
            let show = |shown| {
                let mut readers = READERS.lock().unwrap();
                let world = &mut readers.active.as_mut().unwrap().world;
                assert!(world.set_object_visible(other, shown));
            };
            show(false);
            assert_eq!(at_door(), YES, "{flags:#x} {secondary:#x}");
            show(true);
            assert_eq!(at_door(), taken, "{flags:#x} {secondary:#x}");
            // No object stands in its own way.
            if flags == 0 {
                placed_areas(other, vec![area(5, 0.05, 0x3003)]);
                assert_eq!(pose_answer(other, 0, AT_DOOR), YES, "{secondary:#x}");
            }
        });
    }
}

#[test]
fn a_sim_on_the_area_is_left_to_managed_code() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    for (sim, touched) in [([0.9, 5., 2.5], true), ([1.6, 5., 2.5], false)] {
        let scene = Scene {
            sim,
            ..Scene::default()
        };
        for allowed in [0, 1] {
            with_lot_scene(FRAME, false, &scene, |_| {
                let jig = jig(FREE_MODEL);
                *OVERLAP_ANSWER.lock().unwrap() = (allowed, Vec::new());
                let answer = pose_answer(jig, TURN, FREE_SPOT).0;
                let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
                let open = i8::from(!touched || allowed == 1);
                assert_eq!((answer, unsupported_pqi()), (open, None), "{sim:?}");
                assert_eq!(!asked.is_empty(), touched, "{sim:?}");
                assert!(asked
                    .iter()
                    .all(|&(a, b, _)| a == jig && [7, 9].contains(&b)));
            });
        }
    }
}

/// The report names a Sim or an object in the way of an own area. A unicorn
/// beside the turning place of a horse once ended a live session. An object
/// comes before every Sim, and of two Sims at one place the one that moved
/// last. The code of some pairs of catalogs is not known.
#[test]
fn the_report_names_an_object_before_a_sim_on_the_area() {
    use crate::saved_native_reader::set_object_position;
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    const FAR: [f32; 3] = [9., 5., 6.];
    const MASKS: u64 = 1 << 4;
    let none = (0, None, None);
    let named = |code, id| (0, Some(vec![code]), Some(vec![id]));
    for (sims, object, masks) in [
        (&[7][..], false, 0),
        (&[7], false, MASKS),
        (&[7, 9], false, 0),
        (&[], true, 0),
        (&[], true, 1),
        (&[], true, MASKS),
        (&[7], true, 0),
        (&[7, 9], true, 0),
    ] {
        let mut catalog = catalog_definition(0x1a, &[0, 0, 0, 0x1c, 0, 0]);
        // Before the build categories, seven words and two keys.
        let at = catalog.len() - 36 - 28 - 4 - 8;
        catalog[at..at + 8].copy_from_slice(&masks.to_le_bytes());
        let scene = Scene {
            sim: [0.9, 5., 2.5],
            replaced: vec![(JIG_MODEL, catalog)],
            physics: true,
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
            let jig = jig(JIG_MODEL);
            for sim in [7, 9].into_iter().filter(|sim| !sims.contains(sim)) {
                set_object_position(sim, FAR);
            }
            let other = object.then(|| scripted_neighbour(FREE_MODEL, [0., 2.], 0.3));
            let answer = reported_answer(jig, FREE_SPOT, 0.);
            let wanted = match (sims, other) {
                (&[.., last], None) => named(0x10, last),
                (_, Some(other)) if masks != MASKS => named(0x11, other),
                _ => none.clone(),
            };
            assert_eq!(answer, wanted, "{sims:?} {object} {masks:#x}");
        });
    }
}

/// Of two Sims in the way the report names the one the spatial index gives
/// first. A Sim near the edge of a leaf stays in the node above it, which comes
/// before the leaf; in one node the Sim that moved last comes first.
#[test]
fn the_report_names_the_first_of_two_sims_on_the_area() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    const LEAF: [f32; 3] = [0.9, 5., 2.5];
    const EDGE: [f32; 3] = [0.2, 5., 2.5];
    // Two moves in their order, whether the index has the Sims, and the one to
    // name.
    for (moves, physics, first) in [
        ([(7, LEAF), (9, LEAF)], true, Some(9)),
        ([(9, LEAF), (7, LEAF)], true, Some(7)),
        ([(7, EDGE), (9, LEAF)], true, Some(7)),
        ([(9, LEAF), (7, EDGE)], true, Some(7)),
        ([(7, LEAF), (9, EDGE)], true, Some(9)),
        ([(9, EDGE), (7, LEAF)], true, Some(9)),
        ([(7, LEAF), (9, LEAF)], false, None),
    ] {
        let scene = Scene {
            replaced: vec![(JIG_MODEL, catalog_definition(0x1a, &[0, 0, 0, 0x1c, 0, 0]))],
            physics,
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
            let jig = jig(JIG_MODEL);
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                for (sim, position) in moves {
                    let upright = [0., 0., 0., 1.];
                    let walked = reader
                        .world
                        .set_route_pose(sim, position, upright, |sim, _| {
                            Some((sim.group, sim.location.unwrap()))
                        });
                    assert_eq!(walked, Some(true));
                    crate::saved_native_reader::motion::reindex(reader, sim);
                }
            }
            let wanted = (0, first.map(|_| vec![0x10]), first.map(|sim| vec![sim]));
            assert_eq!(reported_answer(jig, FREE_SPOT, 0.), wanted, "{moves:?}");
        });
    }
}

/// Of two objects in the way the report names the one on the earlier tile,
/// row after row, and on one tile the one that was put there first.
#[test]
fn the_report_names_the_first_of_two_objects_on_the_area() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    // The area reaches from the middle of tile (0, 1) to that of (1, 2).
    const SPOT: [f32; 3] = [1., 5., 2.];
    // Tiles of the two, and whether the second one is set down last.
    for (tiles, last, first) in [
        ([[0., 1.], [1., 1.]], true, 0),
        ([[1., 1.], [0., 1.]], true, 1),
        ([[1., 1.], [0., 2.]], true, 0),
        ([[0., 2.], [1., 1.]], true, 1),
        ([[0., 1.], [0., 1.]], true, 0),
        ([[0., 1.], [0., 1.]], false, 1),
    ] {
        let scene = Scene {
            sim: [9., 5., 6.],
            replaced: vec![(JIG_MODEL, catalog_definition(0x1a, &[0, 0, 0, 0x1c, 0, 0]))],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
            crate::saved_native_reader::set_object_position(9, [9., 5., 6.]);
            let jig = jig(JIG_MODEL);
            let objects = tiles.map(|tile| scripted_neighbour(FREE_MODEL, tile, 0.45));
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                let mut order = objects;
                if !last {
                    order.reverse();
                }
                for id in order {
                    reader.list_again(id);
                }
            }
            let wanted = (0, Some(vec![0x11]), Some(vec![objects[first]]));
            assert_eq!(reported_answer(jig, SPOT, 0.), wanted, "{tiles:?} {last}");
        });
    }
}

/// A body that leans or lies counts with what it covers seen from above. A
/// paddling Sim leans with the boat, and such a Sim beside a lot once ended
/// a live session.
#[test]
fn a_sim_that_leans_or_lies_covers_the_ground_under_its_whole_body() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    // A turn about z: a positive one lays the head towards smaller x.
    let lean = |degrees: f32| {
        let (sin, cos) = (degrees.to_radians() / 2.).sin_cos();
        [0., 0., sin, cos]
    };
    for (x, degrees, touched) in [
        (1.6, 0., false),
        (1.6, 2., false),
        (1.6, -20., false),
        (1.6, 20., true),
        (2.7, 90., true),
        (3.1, 90., false),
        (1.6, -90., false),
        (0.9, 180., true),
    ] {
        let up = if degrees == 180. { 6.8 } else { 5. };
        let scene = Scene {
            sim: [x, up, 2.5],
            sim_rotation: lean(degrees),
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            let refused = pose_answer(jig, TURN, FREE_SPOT).1;
            let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
            let sims = asked.iter().any(|&(_, other, _)| other == 7);
            assert_eq!(
                (unsupported_pqi(), sims),
                (None, touched),
                "{x} {degrees} {refused:?}"
            );
        });
    }
}

/// A Sim on the pavement reaches over the edge of the lot. Its level comes
/// from the world terrain there.
#[test]
fn a_sim_beside_the_lot_counts_where_it_reaches_the_area() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    const EDGE: [f32; 3] = [0.5, 5., 3.5];
    for (z, touched) in [(3.95, true), (4.1, true), (4.6, false)] {
        let scene = Scene {
            sim: [0.5, 5., z],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            assert_eq!(pose_answer(jig, 0, EDGE).0, i8::from(!touched), "{z}");
            let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
            assert_eq!((unsupported_pqi(), !asked.is_empty()), (None, touched));
        });
    }
}

/// The level of a Sim is the highest floor under it. A Sim in the air more
/// than halfway up to the next floor still counts below.
#[test]
fn a_lifted_sim_counts_on_the_floor_under_it() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    for (y, touched) in [(6.4, true), (6.6, true), (7.93, false)] {
        let scene = Scene {
            sim: [3.5, y, 1.5],
            replaced: upper_storey(),
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            pose_answer(jig, 0, [3.5, 5., 1.5]);
            let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
            let sims = asked.iter().any(|&(_, other, _)| other == 7);
            assert_eq!((unsupported_pqi(), sims), (None, touched), "{y}");
        });
    }
}

/// Beside the lot the floors lie three metres apart from the world terrain,
/// here at 1 m, whatever the height of the lot.
#[test]
fn the_terrain_beside_the_lot_gives_a_sim_its_level() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    for (y, readable, touched) in [
        (8., true, Some(true)),
        (5., true, Some(false)),
        (8., false, None),
    ] {
        let scene = Scene {
            sim: [3.5, y, 4.1],
            replaced: upper_storey(),
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            if !readable {
                let mut readers = READERS.lock().unwrap();
                let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
                routing.terrain = crate::route_search::height::terrain::Terrain::unreadable();
            }
            // The floor of the area is as high as the Sim's feet.
            let refused = pose_answer(jig, 0, [3.5, y, 3.5]).1;
            let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
            let sims = asked.iter().any(|&(_, other, _)| other == 7);
            assert_eq!(sims, touched == Some(true), "{y}");
            assert_eq!(
                unsupported_pqi().is_none(),
                touched.is_some(),
                "{refused:?}"
            );
        });
    }
}

/// A body without a known shape matters only where the largest one reaches.
#[test]
fn a_sim_of_unknown_shape_leaves_distant_areas_answered() {
    // The distance counts from the place in the world, also when the pose was
    // stored before its group moved.
    for (x, origin, known) in [(5.9, 0., true), (3., 0., false), (3., 20., false)] {
        let scene = Scene {
            sim: [x, 5., 2.5],
            sim_origin: [origin, 0., 0.],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            let mut readers = READERS.lock().unwrap();
            let shapes = &mut readers.active.as_mut().unwrap().spatial_shapes;
            assert!(shapes.remove(&7).is_some());
            drop(readers);
            pose_answer(jig, 0, FREE_SPOT);
            assert_eq!(unsupported_pqi().is_none(), known, "{x}");
        });
    }
}

/// The pose tested on the upper half of a flight still belongs to the storey
/// below it.
#[test]
fn a_lifted_pose_is_tested_on_the_floor_under_it() {
    let scene = Scene {
        replaced: upper_storey(),
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let jig = jig(FREE_MODEL);
        // The area of an object in the way on the ground.
        neighbour(MOVABLE_MODEL, 1);
        for (y, answer) in [(5., NO), (6.6, NO), (7.93, YES)] {
            assert_eq!(pose_answer(jig, 0, [1.5, y, 0.5]).0, answer.0, "{y}");
        }
    });
}

/// Of two flights over each other the design tool takes the one of the storey
/// under the picked point, also from its upper half.
#[test]
fn a_stair_picked_near_its_top_is_not_the_flight_above() {
    use crate::saved_native_reader::rooms::design::{locate, Piece};
    use oh_formats::lot::MODULAR_STAIRS_TYPE;
    let key = |type_id| Tgi {
        type_id,
        group: 0,
        instance: LOT,
    };
    // Version 3 keeps only the catalog ordinal of a style.
    let mut stairs = words(&[3, 2]);
    for (owner, level) in [(92, 1), (91, 0)] {
        stairs.extend(words(&[owner]));
        stairs.extend(7_u16.to_le_bytes());
        stairs.extend(u64::from(owner).to_le_bytes());
        let ends = [1_f32, 1.].map(f32::to_bits);
        let last = [2_f32, 3.].map(f32::to_bits);
        stairs.extend(words(&[0, ends[0], ends[1], level]));
        stairs.extend(words(&[last[0], last[1], level + 1, 0]));
    }
    let mut keys = 3_u16.to_le_bytes().to_vec();
    keys.push(0);
    keys.extend(words(&[1, types::STAIR_STYLE, 0, 9, 0]));
    keys.extend(7_u16.to_le_bytes());
    let mut replaced = upper_storey();
    replaced.push((key(MODULAR_STAIRS_TYPE), stairs));
    replaced.push((key(types::LOT_KEYS), keys));
    let scene = Scene {
        replaced,
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        for (y, flight) in [(5., 91), (6.6, 91), (8., 92)] {
            let picked = locate(5, [1.5, y, 2.], false, false).unwrap();
            let owner = match picked.target.piece {
                Piece::Flight { owner, .. } => owner,
                piece => panic!("{piece:?}"),
            };
            assert_eq!(owner, flight, "{y}");
        }
    });
}

/// `World_TestIfObjectsIntersect` finds a Sim that stands beside the lot, or
/// more than halfway up to the next floor.
#[test]
fn a_pair_meets_the_body_of_a_sim_beside_the_lot_and_in_the_air() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    for (sim, place, touched) in [
        ([0.5, 5., 4.1], [0.5, 5., 3.5], true),
        ([0.5, 5., 4.6], [0.5, 5., 3.5], false),
        ([3.5, 6.6, 1.5], [3.5, 5., 1.5], true),
        ([3.5, 7.93, 1.5], [3.5, 5., 1.5], false),
    ] {
        let lifted = sim[1] > 5.;
        let scene = Scene {
            sim,
            replaced: if lifted { upper_storey() } else { vec![] },
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            assert_eq!(pair_meets(jig, 7, place), touched, "{sim:?}");
        });
    }
}

/// Whether the jig at an unturned pose meets a body, whose script then says no.
fn pair_meets(jig: u64, other: u64, [x, y, z]: [f32; 3]) -> bool {
    let mut matrix = [0.; 16];
    for (at, value) in [
        (0, 1.),
        (5, 1.),
        (10, 1.),
        (12, x),
        (13, y),
        (14, z),
        (15, 1.),
    ] {
        matrix[at] = value;
    }
    crate::display_levels::set_active(LOT);
    let met = crate::saved_native_reader::footprints::pair::test(jig, other, Some(matrix));
    crate::display_levels::reset();
    let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
    assert_eq!(asked.len(), usize::from(met == 1));
    met == 1
}

/// An animated bone shows a held Sim on the next storey. Its body stays at the
/// static frame of the link, and so does its level.
#[test]
fn a_pair_takes_the_level_of_a_held_sim_from_its_transform() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    let scene = Scene {
        replaced: upper_storey(),
        ..Scene::default()
    };
    for (own, shown, touched) in [(0.4, 3.4, true), (3.4, 0.4, false)] {
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            let holder = slot_holder(None);
            stand(holder, [3.5, 5., 1.5]);
            let dog = small_dog();
            hold(dog, holder, true, [0., shown, 0.], Some([0., own, 0.]));
            assert_eq!(pair_meets(jig, dog, [3.5, 5., 1.5]), touched, "{own}");
        });
    }
}

/// A Sim in the basement counts there and not on the ground above, also when
/// it stands a little below the floor.
#[test]
fn a_sim_below_the_ground_counts_in_the_basement() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    for (y, below, touched) in [
        (2., true, true),
        (1.95, true, true),
        (3.6, true, true),
        (3.6, false, false),
        (5., true, false),
    ] {
        let scene = Scene {
            sim: [0.5, y, 2.5],
            basement: true,
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            let mut inside = area(7, 0.4, 3);
            inside.surface_attributes = if below { 1 } else { 3 };
            with_areas(jig, vec![inside]);
            pose_answer(jig, 0, [0.5, if below { 2. } else { 5. }, 2.5]);
            let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
            let sims = asked.iter().any(|&(_, other, _)| other == 7);
            assert_eq!((unsupported_pqi(), sims), (None, touched), "{y} {below}");
        });
    }
}

#[test]
fn the_lot_search_takes_the_options_it_ignores_and_applies_the_rest() {
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(41, 5));
    let first = |object, flags| {
        let mut found = None;
        with_lot(|package| {
            let object = if object == 7 { 7 } else { jig(FREE_MODEL) };
            neighbour(FREE_MODEL, 9);
            let mut query = request();
            (query.object, query.flags) = (object, flags);
            query.lot.facings = 255;
            // The neighbour's tile alone, clear of the fixture's wall.
            let target = [1.5, 5., 0.5];
            (query.start, query.radius) = ([1., 5., 0.], 0.);
            let answer = mounted::find(query, Some(package), |point, _| Ok(point == target));
            found = Some(answer.map(|hit| hit.is_some()));
        });
        found.unwrap()
    };
    for object in [7, 0] {
        // The search passes these bits to no check.
        let ignored = IN_FRONT_OF_DOORS | TUNNELS | 0x4000 | PLATFORM_WALLS | 0x20_0000;
        assert_eq!(first(object, ignored), Ok(false));
        assert_eq!(first(object, ignored | IGNORE_DISCOURAGED), Ok(true));
    }
}

/// A lot whose `JIG_MODEL` has these six placement words of OBJD 0x1a.
fn with_catalog(words: [u32; 6], test: impl FnOnce(u64)) {
    let scene = Scene {
        replaced: vec![(JIG_MODEL, catalog_definition(0x1a, &words))],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| test(jig(JIG_MODEL)));
}

#[test]
fn catalog_words_without_a_placement_rule_do_not_refuse_own_areas() {
    let refused = (0, Some("subject_area".to_owned()));
    for flags in [0x2, 0x40, 0x200, 0x8000, 0x1_0000, 0x4_0000, 0x20_0000] {
        with_catalog([flags, 0x3100, 0, 0x1c, 0, 0], |jig| {
            assert_eq!(pose_answer(jig, TURN, FREE_SPOT), YES, "{flags:#x}");
        });
    }
    // Flags with a rule that this spot meets, and one that asks for a floor
    // above.
    for (flags, answer) in [
        (0x8, YES),
        (0x80, YES),
        (0x400, NO),
        (0x2000, YES),
        (0x10_0000, YES),
        (0x100_0000, YES),
        (0x2000_0000, YES),
    ] {
        with_catalog([flags, 0, 0, 0, 0, 0], |jig| {
            assert_eq!(pose_answer(jig, TURN, FREE_SPOT), answer, "{flags:#x}");
        });
    }
    // Stairs and a building shell have rules that are not analysed.
    for flags in [0x200_0000, 0x400_0000] {
        with_catalog([flags, 0, 0, 0, 0, 0], |jig| {
            assert_eq!(pose_answer(jig, TURN, FREE_SPOT), refused, "{flags:#x}");
        });
    }
}

/// A dug hole takes bare terrain only. Its search leaves the painted floor.
#[test]
fn an_area_for_bare_terrain_is_an_answered_subject() {
    with_lot(|_| {
        for (surface, answer) in [(1, YES), (2, NO), (3, YES)] {
            let jig = jig(JIG_MODEL);
            with_areas(jig, vec![area(7, 0.4, surface)]);
            assert_eq!(pose_answer(jig, 0, FREE_SPOT), answer, "{surface}");
        }
    });
}

/// An effect in an effect slot asks for no placement test of its own.
#[test]
fn an_attached_effect_leaves_own_areas_answered() {
    use crate::saved_native_reader::slot_links;
    with_lot(|_| {
        let jig = slot_holder(None);
        with_areas(jig, vec![area(7, 0.4, 3)]);
        set_model_box(jig, [[f32::MAX; 3], [f32::MIN; 3]]);
        human_sims();
        assert_eq!(slot_links::attach_to_slot(10, jig, 45, 0, 0), 0);
        assert_eq!(pose_answer(jig, 0, FREE_SPOT), YES);
    });
}

#[test]
fn a_disabled_own_area_leaves_the_ordinary_catalog_rule() {
    use crate::saved_native_reader::footprints;
    for (flags, answer) in [
        (0x1_8000, YES),
        // A lamp under a ceiling, which this spot does not have.
        (0x400, NO),
    ] {
        with_catalog([flags, 0, 0, 0x1c, 0, 0], |jig| {
            footprints::enable(jig, 0xB1, false);
            assert_eq!(pose_answer(jig, 0, FREE_SPOT), answer, "{flags:#x}");
        });
    }
}

#[test]
fn a_water_object_also_stands_on_the_sea() {
    for (flags, answer) in [(0, NO), (0x8_0000, YES)] {
        with_catalog([flags, 0, 0, 0, 0, 0], |jig| {
            set_sea(6.);
            assert_eq!(pose_answer(jig, 0, FREE_SPOT), answer, "{flags:#x}");
        });
    }
}

#[test]
fn an_object_of_ordinary_height_needs_no_roof_when_none_covers_it() {
    with_lot(|_| {
        let object = jig(FREE_MODEL);
        set_model_box(object, [[-0.2, 0., -0.2], [0.2, 1.8, 0.2]]);
        assert_eq!(pose_answer(object, 0, FREE_SPOT), YES);
    });
}

#[test]
fn an_object_taken_into_a_slot_frees_its_old_spot() {
    use crate::saved_native_reader::{slot_links, SavedPlacedLocation};
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    const HOLDER: u64 = 9;
    let scene = Scene {
        sim: [1.35, 5., 2.5],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let object = scripted_neighbour(MOVABLE_MODEL, [1., 0.], 0.9);
        let holder = {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let placed = SavedPlacedLocation {
                lot: LOT,
                level: 0,
                room: None,
            };
            reader.locations.insert(HOLDER, placed);
            let handle = reader.world.handle_for_guid(HOLDER).unwrap();
            let state = reader.world.get(handle).unwrap();
            state.world_position().unwrap()
        };
        assert_eq!(pose_answer(7, 0, SPOT), NO);
        assert_eq!(slot_links::attach_to_slot(object, HOLDER, 45, 0, 0), 0);
        assert_eq!(pose_answer(7, 0, SPOT), YES);
        // Its area now covers this spot, but in a slot without the placement
        // flags it blocks nobody.
        let jig = jig(FREE_MODEL);
        for subject in [7, jig] {
            assert_eq!(pose_answer(subject, 0, FREE_SPOT), YES, "{subject:#x}");
        }
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let handle = reader.world.handle_for_guid(object).unwrap();
        let location = reader.world.get(handle).unwrap().location.unwrap();
        let local = reader.routing.as_ref().unwrap().lots[0].world_to_local(holder);
        assert_eq!([location.x, location.z], [local[0], local[2]]);
        assert_eq!((location.level, location.flags & 0x80), (0, 0));
    });
}

/// The Location of a carried object is under its static place, not where the
/// animated hand shows it.
#[test]
fn an_object_on_a_tray_in_a_hand_is_located_at_its_static_place() {
    use crate::saved_native_reader::{object_position, slot_links};
    with_lot_scene(FRAME, false, &Scene::default(), |_| {
        let object = lot_object();
        let tray = slot_holder(Some(LOT));
        let holder = slot_holder(Some(LOT));
        stand(holder, FREE_SPOT);
        hold(tray, holder, false, [2., 0.4, 0.], Some([0., 0.4, 0.]));
        assert_eq!(slot_links::attach_to_slot(object, tray, 45, 0, 0), 0);
        let place = object_position(object);
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert_ne!(reader.world.world_pose(object).unwrap().position, place);
        let handle = reader.world.handle_for_guid(object).unwrap();
        let location = reader.world.get(handle).unwrap().location.unwrap();
        let local = reader.routing.as_ref().unwrap().lots[0].world_to_local(place);
        assert_eq!([location.x, location.z], [local[0], local[2]]);
    });
}

/// A created object with the scene's slot table, on the lot or nowhere yet.
pub(super) fn slot_holder(lot: Option<u64>) -> u64 {
    use crate::saved_native_reader::{
        add_object_to_managers, publish_object, stage_object, SavedPlacedLocation,
        DETACHED_POSITION,
    };
    use oh_world::native_objects::appearance::Appearance;
    let look = Appearance::from_catalog(true, true);
    let slots = Some(Some(SLOTS));
    let holder = stage_object(MOVABLE_MODEL, None, slots, None, true, look).unwrap();
    assert!(publish_object(holder));
    let managed = add_object_to_managers(holder.guid, 0, DETACHED_POSITION, [0., 0., 1.]);
    assert_eq!(managed, 1);
    if let Some(lot) = lot {
        let placed = SavedPlacedLocation {
            lot,
            level: 0,
            room: None,
        };
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.locations.insert(holder.guid, placed);
    }
    holder.guid
}

/// An object over tile (1, 0) that the lot's own manager holds.
fn lot_object() -> u64 {
    let object = scripted_neighbour(MOVABLE_MODEL, [1., 0.], 0.9);
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.lot_ids.insert(LOT);
    let handle = reader.world.handle_for_guid(object).unwrap();
    let location = reader.world.get(handle).unwrap().location.unwrap();
    reader.world.set_placement(object, LOT, location).unwrap();
    object
}

/// A script makes a plant or a meal out of the world, where only the global
/// manager is. The slot brings it, and what is in its own slots, to the
/// manager of the holder, and a save writes it into the table of that lot.
#[test]
fn an_object_in_a_slot_joins_the_manager_of_its_holder() {
    use crate::saved_native_reader::{
        detach_from_parent, move_object_to_manager, object_manager_id, slot_links,
    };
    with_lot(|_| {
        let [soil, tray, fruit] = [(); 3].map(|()| slot_holder(None));
        let mut readers = READERS.lock().unwrap();
        readers.active.as_mut().unwrap().lot_ids.insert(LOT);
        drop(readers);
        move_object_to_manager(soil, LOT);
        assert_eq!(slot_links::attach_to_slot(fruit, tray, 45, 0, 0), 0);
        let global = object_manager_id(tray);
        assert_ne!(global, LOT);
        assert_eq!([soil, fruit].map(object_manager_id), [LOT, global]);
        assert_eq!(slot_links::attach_to_slot(tray, soil, 45, 0, 0), 0);
        assert_eq!([soil, tray, fruit].map(object_manager_id), [LOT; 3]);
        // Taking it out changes nothing until it is put somewhere.
        assert_eq!(detach_from_parent(tray), 1);
        assert_eq!([tray, fruit].map(object_manager_id), [LOT; 2]);
    });
}

/// An effect that a script has just made, and an object that a script took out
/// of its manager, are in none until they are hung on something.
#[test]
fn an_object_in_no_manager_joins_that_of_its_holder() {
    use crate::saved_native_reader::{
        move_object_to_manager, object_manager_id, remove_object_from_manager, slot_links, swarm,
        writer,
    };
    with_lot(|_| {
        let [holder, removed] = [(); 2].map(|()| slot_holder(None));
        let effect = swarm::create(Some("clothesChangeChild".to_owned()));
        let mut readers = READERS.lock().unwrap();
        readers.active.as_mut().unwrap().lot_ids.insert(LOT);
        drop(readers);
        move_object_to_manager(holder, LOT);
        remove_object_from_manager(removed);
        for object in [effect, removed] {
            assert_eq!(object_manager_id(object), 0);
            assert_eq!(slot_links::attach_to_slot(object, holder, 45, 0, 0), 0);
            assert_eq!(object_manager_id(object), LOT);
        }
        // The script makes its effect anew after a load, so a save has none.
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let written = |guid| {
            let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
            writer::placements::writing_manager(reader, object)
        };
        assert_eq!(written(effect), None);
        assert_eq!(written(removed).map(|(manager, _)| manager), Some(LOT));
    });
}

/// Whether the lot search takes the empty tile (1, 0) for the Sim.
fn tile_is_empty(package: &Package) -> bool {
    let mut query = request();
    (query.flags, query.start, query.radius) = (0x4, [1., 5., 0.], 0.);
    query.lot.facings = 255;
    let hit = mounted::find(query, Some(package), |point, _| Ok(point == [1.5, 5., 0.5]));
    hit.unwrap().is_some()
}

#[test]
fn an_object_taken_by_a_holder_that_stands_nowhere_frees_its_old_spot() {
    use crate::saved_native_reader::slot_links;
    // Lot 0 is the world outside every lot.
    for lot in [None, Some(0)] {
        with_lot(|package| {
            let object = lot_object();
            let holder = slot_holder(lot);
            assert!(!tile_is_empty(package));
            assert_eq!(slot_links::attach_to_slot(object, holder, 45, 0, 0), 0);
            assert!(tile_is_empty(package), "{lot:?}");
        });
    }
}

#[test]
fn a_nested_holder_takes_its_objects_along_and_a_put_down_object_blocks_again() {
    use crate::saved_native_reader::{detach_from_parent, set_object_position, slot_links};
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    // Putting an object down reads one more room grid.
    let mut rooms = words(&[1, 6, 4, 1]);
    rooms.extend([0; 6 * 4 * 4 * 2]);
    let scene = Scene {
        replaced: vec![(oh_formats::lot::rooms::definition_key(LOT, 1), rooms)],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let object = lot_object();
        let [tray, holder] = [Some(LOT), None].map(slot_holder);
        assert_eq!(slot_links::attach_to_slot(object, tray, 45, 0, 0), 0);
        // The holder takes the tray with the object on it.
        assert_eq!(slot_links::attach_to_slot(tray, holder, 45, 0, 0), 0);
        assert_eq!(pose_answer(7, 0, SPOT), YES);
        assert_eq!(pose_answer(7, 0, FREE_SPOT), YES);
        assert_eq!(detach_from_parent(object), 1);
        set_object_position(object, FREE_SPOT);
        assert_eq!(pose_answer(7, 0, FREE_SPOT), NO);
        assert_eq!(pose_answer(7, 0, SPOT), YES);
    });
}

/// A plate that counts in its slot stands where the table has brought it, and
/// the spot it was taken from is free.
#[test]
fn an_object_on_a_moved_table_blocks_only_its_new_spot() {
    use crate::saved_native_reader::{object_position, set_object_position, slot_links};
    let mut marked = catalog_definition(0x1a, &[0; 6]);
    let at = marked.len() - 40;
    marked[at..at + 4].copy_from_slice(&0x800_0000_u32.to_le_bytes());
    let mut rooms = words(&[1, 6, 4, 1]);
    rooms.extend([0; 6 * 4 * 4 * 2]);
    let scene = Scene {
        replaced: vec![
            (JIG_MODEL, marked),
            (oh_formats::lot::rooms::definition_key(LOT, 1), rooms),
        ],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let table = slot_holder(Some(LOT));
        stand(table, [1.5, 5., 0.5]);
        let plate = neighbour(JIG_MODEL, 1);
        assert_eq!(slot_links::attach_to_slot(plate, table, 45, 0, 0), 0);
        let [plate_at, table_at] = [plate, table].map(object_position);
        let spots = [[1.5, 5., 0.5], FREE_SPOT];
        let shows = |spot: [f32; 3]| {
            let to = std::array::from_fn(|i| spot[i] + table_at[i] - plate_at[i]);
            set_object_position(table, to);
            spots.map(|spot| pose_answer(7, 0, spot))
        };
        assert_eq!(shows(spots[0]), [NO, YES]);
        assert_eq!(shows(spots[1]), [YES, NO]);
    });
}

/// Sets the Location flag of an object that stands on a roof.
fn put_on_roof(object: u64) {
    let mut readers = READERS.lock().unwrap();
    let world = &mut readers.active.as_mut().unwrap().world;
    let state = world.get(world.handle_for_guid(object).unwrap()).unwrap();
    let (group, mut location) = (state.group, state.location.unwrap());
    location.flags |= 0x20;
    world.set_placement(object, group, location).unwrap();
}

#[test]
fn an_object_on_a_roof_skips_the_sims_and_the_height_above() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    let scene = Scene {
        sim: [0.9, 5., 2.5],
        ..Scene::default()
    };
    for (roof, answer) in [(false, 0), (true, 1)] {
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = jig(FREE_MODEL);
            *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
            if roof {
                put_on_roof(jig);
            }
            assert_eq!(pose_answer(jig, TURN, FREE_SPOT).0, answer);
            let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
            assert_eq!(asked.is_empty(), roof);
        });
    }
    // Only the height check reads the lot's roofs, broken here.
    let roofs = Tgi {
        type_id: types::LOT_ROOF,
        group: 0,
        instance: LOT,
    };
    let scene = Scene {
        replaced: vec![(roofs, vec![0xff])],
        ..Scene::default()
    };
    let height = (0, Some("area_clearance_roofs".to_owned()));
    for (roof, answer) in [(false, height), (true, YES)] {
        with_lot_scene(FRAME, false, &scene, |_| {
            let object = jig(FREE_MODEL);
            set_model_box(object, [[-0.2, 0., -0.2], [0.2, 1.8, 0.2]]);
            if roof {
                put_on_roof(object);
            }
            assert_eq!(pose_answer(object, 0, FREE_SPOT), answer);
        });
    }
}

/// Moves the model of a created object, whose Location is already set.
pub(super) fn stand(object: u64, position: [f32; 3]) {
    let mut readers = READERS.lock().unwrap();
    let world = &mut readers.active.as_mut().unwrap().world;
    let handle = world.handle_for_guid(object).unwrap();
    assert!(world.set_dynamic_position(handle, position));
}

#[test]
fn a_roof_flag_leaves_a_pair_whose_boxes_meet() {
    for (own, other) in [(false, false), (true, false), (false, true), (true, true)] {
        with_lot(|_| {
            let object = jig(FREE_MODEL);
            set_model_box(object, [[-0.2, 0., -0.2], [0.2, 0.1, 0.2]]);
            let neighbour = scripted_neighbour(MOVABLE_MODEL, [0., 2.], 0.4);
            stand(neighbour, FREE_SPOT);
            for (id, _) in [(object, own), (neighbour, other)]
                .into_iter()
                .filter(|&(_, roof)| roof)
            {
                put_on_roof(id);
            }
            assert_eq!(pose_answer(object, 0, FREE_SPOT), NO, "{own} {other}");
        });
    }
}

#[test]
fn a_raised_object_counts_only_when_the_model_boxes_meet() {
    // Overhead, through the subject, beside it, and touching its side. The
    // area of the lamp covers the spot every time.
    for (left, bottom, answer) in [
        (-0.1, 2.4, YES),
        (-0.1, 0.05, NO),
        (0.25, 0.05, YES),
        (0.2, 0.05, NO),
    ] {
        with_lot(|_| {
            let object = jig(FREE_MODEL);
            set_model_box(object, [[-0.2, 0., -0.2], [0.2, 0.1, 0.2]]);
            let lamp = scripted_neighbour(MOVABLE_MODEL, [0., 2.], 0.4);
            stand(lamp, FREE_SPOT);
            let far = [left + 0.2, bottom + 0.4, 0.1];
            set_model_box(lamp, [[left, bottom, -0.1], far]);
            put_on_roof(lamp);
            assert_eq!(pose_answer(object, 0, FREE_SPOT), answer, "{left} {bottom}");
        });
    }
}

/// The original leaves out an object without a Model component before it
/// compares any heights.
#[test]
fn a_raised_object_without_a_model_is_no_obstacle() {
    use crate::saved_native_reader::{
        add_object_to_managers, publish_object, stage_object, DETACHED_POSITION,
    };
    use oh_world::native_objects::appearance::Appearance;
    with_lot(|_| {
        let object = jig(FREE_MODEL);
        set_model_box(object, [[-0.2, 0., -0.2], [0.2, 0.1, 0.2]]);
        let look = Appearance::from_catalog(false, true);
        let bare = stage_object(MOVABLE_MODEL, None, None, Some([None; 2]), true, look).unwrap();
        assert!(publish_object(bare));
        let managed = add_object_to_managers(bare.guid, 0, DETACHED_POSITION, [0., 0., 1.]);
        assert_eq!(managed, 1);
        furnish_tile(bare.guid, [0., 2.], 0.4);
        put_on_roof(bare.guid);
        assert_eq!(pose_answer(object, 0, FREE_SPOT), YES);
    });
}

/// Under a roof its surface decides, not the storey above. A piece of the
/// subject's own storey stops what reaches through it.
#[test]
fn a_roof_stops_a_model_that_reaches_through_it() {
    // The piece begins at x = 2.9 and rises a metre per metre.
    const UNDER: [f32; 3] = [3.5, 5., 1.5];
    let scene = Scene {
        replaced: basement::roof(0, 1.),
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let object = jig(JIG_MODEL);
        for (low, high, answer) in [
            (0., 1.8, NO),
            // Too low to be stopped, and wholly above the surface.
            (0., 0.15, YES),
            (1.5, 2.5, YES),
        ] {
            set_model_box(object, [[-0.2, low, -0.2], [0.2, high, 0.2]]);
            assert_eq!(pose_answer(object, 0, UNDER), answer, "{low}..{high}");
            assert_eq!(pose_answer(object, 0, FREE_SPOT), YES, "{low}..{high}");
        }
    });
}

/// The grids of the lot with a floored storey three metres above the ground.
pub(super) fn upper_storey() -> Vec<(Tgi, Vec<u8>)> {
    use oh_formats::lot::rooms;
    let grid = |[width, depth]: [u32; 2], ground: &[u8], upper: &[u8]| {
        let mut data = words(&[1, width, depth, 2]);
        let cells = (width * depth) as usize;
        data.extend(ground.repeat(cells));
        data.extend(upper.repeat(cells));
        data
    };
    let heights = grid([7, 5], &[0; 4], &3_f32.to_le_bytes());
    let mut resources = vec![
        (floors::height_grid_key(LOT), heights),
        (floors::floor_mask_key(LOT), grid([6, 4], &[15], &[15])),
        (
            floors::deck_foundation_key(LOT),
            grid([6, 4], &[0xff; 16], &[0xff; 16]),
        ),
    ];
    let painted = [3, 0].repeat(4);
    resources.push((
        floors::floor_pattern_key(LOT),
        grid([7, 5], &[0; 8], &painted),
    ));
    for kind in [0, 2, 3] {
        resources.push((
            rooms::definition_key(LOT, kind),
            grid([6, 4], &[0; 8], &[0; 8]),
        ));
    }
    let mut description = 69_u16.to_le_bytes().to_vec();
    description.extend([0; 36]);
    description.extend(FRAME.iter().flat_map(|v| v.to_le_bytes()));
    description.extend(words(&[6, 4, 0, 1]));
    description.extend([0; 63]);
    let key = Tgi {
        type_id: types::LDES,
        group: 0,
        instance: LOT,
    };
    resources.push((key, description));
    resources
}

fn level_after_move(guid: u64, elevation: f32, position: [f32; 3]) -> i32 {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.components.entry(guid).or_default().elevation = elevation;
    drop(readers);
    crate::saved_native_reader::set_object_position(guid, position);
    let readers = READERS.lock().unwrap();
    readers.active.as_ref().unwrap().locations[&guid].level
}

/// A Sim or a chair that was saved on a platform keeps the height that it had
/// over the ground there. Its storey is still the one under its own point.
/// Only what hangs on a wall is measured from the floor under it.
#[test]
fn a_height_from_another_place_does_not_change_the_storey() {
    use oh_formats::lot::rooms;
    const PLATFORM: f32 = 0.1875;
    const CHAIR: Tgi = Tgi {
        instance: 141,
        ..DEFINITION
    };
    const PICTURE: Tgi = Tgi {
        instance: 142,
        ..DEFINITION
    };
    let definition = |wall| catalog_definition(0x15, &[0, wall, 0, 1, 1]);
    let mut replaced = upper_storey();
    let rooms = replaced
        .iter()
        .find(|(key, _)| *key == rooms::location_key(LOT));
    let enclosure = rooms.unwrap().1.clone();
    replaced.push((rooms::definition_key(LOT, 1), enclosure));
    replaced.extend([(CHAIR, definition(0)), (PICTURE, definition(0xc002))]);
    let scene = Scene {
        replaced,
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let mut readers = READERS.lock().unwrap();
        readers.active.as_mut().unwrap().lot_ids.insert(LOT);
        drop(readers);
        let [chair, picture] = [CHAIR, PICTURE].map(|key| model_request(key).object);
        const UPSTAIRS: [f32; 3] = [0.5, 8., 2.5];
        for object in [7, chair] {
            assert_eq!(level_after_move(object, PLATFORM, UPSTAIRS), 1);
            assert_eq!(level_after_move(object, PLATFORM, FREE_SPOT), 0);
        }
        // Lowered on its wall, it is under the floor of its storey.
        assert_eq!(level_after_move(picture, -0.2, [0.5, 7.8, 2.5]), 1);
    });
}

/// The two Sims of the save that stood on a platform. The seat in the park
/// that the first one got up from is on level 0, and the way out of the office
/// that the second one left is on level 1.
#[test]
#[ignore = "requires OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_sim_saved_on_a_platform_stands_on_the_floor_where_it_goes() {
    let save = std::env::var_os("OPENHOOD_BOOT_SAVE").unwrap();
    with_save(save.as_ref(), |_| {
        for (guid, position, level) in [
            (0x8B09_0051_4BB8_3C10, [1386.5068, 11.02, 1548.6924], 0),
            (0x8B09_0051_4BB8_3C30, [1639.0057, 11.723, 1490.5106], 1),
        ] {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let elevation = reader.components[&guid].elevation;
            drop(readers);
            assert!((elevation - 0.1875).abs() < 1e-3, "{guid:016X} {elevation}");
            assert_eq!(level_after_move(guid, elevation, position), level);
        }
    });
}

/// A roof two storeys up leaves the storey between to stop the model.
#[test]
fn a_roof_above_the_next_storey_does_not_hide_that_storey() {
    const UNDER: [f32; 3] = [3.5, 5., 1.5];
    for (level, answer) in [(0, YES), (1, NO)] {
        let mut scene = Scene {
            replaced: basement::roof(level, 1.),
            ..Scene::default()
        };
        scene.replaced.extend(upper_storey());
        with_lot_scene(FRAME, false, &scene, |_| {
            let object = jig(JIG_MODEL);
            // Above the lower roof, or below the upper one.
            set_model_box(object, [[-0.2, 1.5, -0.2], [0.2, 3.2, 0.2]]);
            assert_eq!(pose_answer(object, 0, UNDER), answer, "{level}");
        });
    }
}

/// Below ground the storey above is three metres up.
#[test]
fn the_ground_stops_a_model_taller_than_the_basement() {
    let scene = Scene {
        basement: true,
        physics: true,
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let object = jig(FREE_MODEL);
        let mut inside = area(7, 0.4, 3);
        inside.surface_attributes = 1;
        with_areas(object, vec![inside]);
        for (high, answer) in [(2.9, YES), (3., YES), (3.5, NO)] {
            set_model_box(object, [[-0.2, 0., -0.2], [0.2, high, 0.2]]);
            let below = [0.5, 2., 2.5];
            assert_eq!(pose_answer(object, 0, below), answer, "{high}");
        }
    });
}

/// An area over a pool is stopped only by a curved edge below it, not by
/// the straight pool.
#[test]
fn a_curved_pool_edge_below_an_area_over_water_stops_it() {
    const WATER: [f32; 3] = [4.5, 5., 1.5];
    // The quarter of a circle of two metres, with its corner here.
    let curve = |[x, z]: [f32; 2]| {
        let mut table = words(&[1, 1, x.to_bits(), z.to_bits(), u32::MAX, 2, 2, 0]);
        table.extend([0, 0, 1]);
        table
    };
    for (corner, answer) in [(None, YES), (Some([4., 1.]), NO), (Some([0., 0.]), YES)] {
        let mut scene = Scene {
            basement: true,
            physics: true,
            ..Scene::default()
        };
        if let Some(corner) = corner {
            let key = oh_formats::lot::pools::resource_key(LOT);
            scene.replaced.push((key, curve(corner)));
        }
        with_lot_scene(FRAME, false, &scene, |_| {
            let object = jig(FREE_MODEL);
            with_areas(object, vec![area(7, 0.4, 0x40)]);
            assert_eq!(pose_answer(object, 0, WATER), answer, "{corner:?}");
        });
    }
}

/// What lies in an ordinary slot moves with its holder and asks for no test
/// of its own, and neither does what an effect slot holds.
#[test]
fn an_object_in_an_effect_slot_of_the_subject_has_no_test_of_its_own() {
    use crate::saved_native_reader::slot_links;
    // The slot placement flags end the record before the 36 bytes of keys.
    let mut marked = catalog_definition(0x1a, &[0; 6]);
    let at = marked.len() - 40;
    marked[at..at + 4].copy_from_slice(&0x800_0000_u32.to_le_bytes());
    assert_eq!(
        oh_formats::objd::slot_placement_flags(&marked).ok(),
        Some(0x800_0000)
    );
    let scene = Scene {
        replaced: vec![(JIG_MODEL, marked)],
        ..Scene::default()
    };
    for catalog in [MOVABLE_MODEL, JIG_MODEL] {
        with_lot_scene(FRAME, false, &scene, |_| {
            let jig = slot_holder(None);
            with_areas(jig, vec![area(7, 0.4, 3)]);
            set_model_box(jig, [[f32::MAX; 3], [f32::MIN; 3]]);
            human_sims();
            let child = model_request(catalog).object;
            assert_eq!(slot_links::attach_to_slot(child, jig, 45, 0, 0), 0);
            assert_eq!(pose_answer(jig, 0, FREE_SPOT), YES);
        });
    }
}

/// What the subject holds, at any depth, is no obstacle to it: here a Sim in
/// its slot, and an object on a carried tray that would count by itself.
#[test]
fn the_contents_of_a_subject_never_stand_in_its_way() {
    use crate::saved_native_reader::slot_links::attach_to_slot;
    let mut marked = catalog_definition(0x1a, &[0; 6]);
    let at = marked.len() - 40;
    marked[at..at + 4].copy_from_slice(&0x800_0000_u32.to_le_bytes());
    let scene = Scene {
        replaced: vec![(JIG_MODEL, marked)],
        ..Scene::default()
    };
    for (plate, held) in [(false, true), (true, true), (false, false), (true, false)] {
        with_lot_scene(FRAME, false, &scene, |_| {
            let [subject, tray, other] = [Some(LOT); 3].map(slot_holder);
            with_areas(subject, vec![area(7, 0.4, 3)]);
            set_model_box(subject, [[f32::MAX; 3], [f32::MIN; 3]]);
            human_sims();
            let holder = if held { subject } else { other };
            stand(holder, FREE_SPOT);
            if plate {
                assert_eq!(attach_to_slot(tray, holder, 45, 0, 0), 0);
                let plate = neighbour(JIG_MODEL, 1);
                assert_eq!(attach_to_slot(plate, tray, 45, 0, 0), 0);
            } else {
                hold(small_dog(), holder, false, [0., 0.4, 0.], None);
            }
            let answer = pose_answer(subject, 0, FREE_SPOT).0;
            assert_eq!(answer, i8::from(held), "{plate} {held}");
        });
    }
}

/// The original looks for Sims once, around all tiles of the area, and not
/// around each of them. At the end of a narrow area a body can cover a part of
/// it out of reach of that search.
#[test]
fn a_long_body_beyond_the_search_around_a_narrow_area_is_not_in_the_way() {
    for (height, answer) in [(0.9, NO), (0.974, YES)] {
        with_lot(|_| {
            let object = jig(FREE_MODEL);
            let mut strip = area(7, 0.4, 3);
            strip.bounds = [-0.4, -0.95, 0.4, 0.95];
            strip.points = vec![[-0.4, -0.95], [0.4, -0.95], [0.4, 0.95], [-0.4, 0.95]];
            with_areas(object, vec![strip]);
            let body = oh_formats::species_definitions::SpeciesBox {
                centre: [0., height, 0.],
                half: [0.2, 0.05, 0.9],
            };
            let shape = crate::saved_native_reader::SavedSpatialShape::Species(body);
            let dog = as_sim(model_request(MOVABLE_MODEL).object, shape);
            stand(dog, [0.5, 5., 2.8]);
            assert_eq!(
                pose_answer(object, 0, [0.5, 5., 1.]).0,
                answer.0,
                "{height}"
            );
        });
    }
}

/// Gives the object a contour around a world point for its placement test.
fn script_contour(object: u64, [x, y, z]: [f32; 3], half: f32, placement: bool) -> bool {
    use oh_world::native_objects::DynamicFootprintKind::Discourage;
    let kind = Discourage {
        high_impassable: true,
        placement,
    };
    let corners = square(half).into_iter();
    let corners = corners.map(|[dx, dz]| [x + dx, y, z + dz]).collect();
    crate::saved_native_reader::change_dynamic_footprint(object, kind, Some((corners, true)))
}

/// Scripts test the lane of a platform for a dog or a horse with an object
/// that has no areas of its own and gets the outline of the animal.
#[test]
fn a_contour_from_a_script_is_tested_as_an_own_area() {
    use crate::saved_native_reader::{change_dynamic_footprint, set_object_position};
    const BESIDE: [f32; 3] = [1.5, 5., 0.5];
    const OPTIONS: [u32; 2] = [0x2010, 0x10_2010];
    // Moving an object reads one more room grid.
    let mut rooms = words(&[1, 6, 4, 1]);
    rooms.extend([0; 6 * 4 * 4 * 2]);
    let rooms = (oh_formats::lot::rooms::definition_key(LOT, 1), rooms);
    let scene = Scene {
        replaced: vec![rooms.clone()],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        neighbour(FREE_MODEL, 1);
        human_sims();
        let slot = footprint_request(FREE_MODEL, Some([None; 2])).object;
        set_model_box(slot, [[f32::MAX; 3], [f32::MIN; 3]]);
        for flags in OPTIONS {
            for (spot, placement, answer) in [
                (FREE_SPOT, true, YES),
                (BESIDE, true, NO),
                (BESIDE, false, YES),
            ] {
                set_object_position(slot, spot);
                assert!(script_contour(slot, spot, 0.4, placement));
                assert_eq!(pose_answer(slot, flags, spot), answer, "{flags:#x}");
            }
        }
        assert!(script_contour(slot, BESIDE, 0.4, true));
        let kind = oh_world::native_objects::DynamicFootprintKind::Discourage {
            high_impassable: false,
            placement: false,
        };
        assert!(change_dynamic_footprint(slot, kind, None));
        assert_eq!(pose_answer(slot, 0x2010, BESIDE), YES);
    });
}

/// A sprinkler or a barking dog: an object on tile (1, 0) keeps others off
/// `half` metres around itself. The first vertex is the farthest one from
/// the corner of the lot.
fn keep_away(object: u64, half: f32, placement: bool) {
    use oh_world::native_objects::DynamicFootprintKind::Discourage;
    let kind = Discourage {
        high_impassable: true,
        placement,
    };
    // The contour is kept in the frame of its owner.
    stand(object, NEAR_OWNER);
    let [x, y, z] = NEAR_OWNER;
    let corners = square(half).into_iter();
    let corners = corners.map(|[dx, dz]| [x - dx, y, z - dz]).collect();
    let added =
        crate::saved_native_reader::change_dynamic_footprint(object, kind, Some((corners, true)));
    assert!(added);
}

const NEAR_OWNER: [f32; 3] = [1.5, 5., 0.5];
const TEMPORARY: u32 = 0x40;

/// The game compares a contour only for an object it lists on a tile under
/// the tested area, and an ordinary contour adds no tiles to that list. A
/// contour may reach past the edge of the lot.
#[test]
fn a_contour_counts_only_beside_its_owner() {
    /// Its own tile, a spot that reaches into it, the tile beside it.
    const SPOTS: [[f32; 3]; 4] = [NEAR_OWNER, [0.9, 5., 0.5], [0.5, 5., 0.5], FREE_SPOT];
    let empty = [[f32::MAX; 3], [f32::MIN; 3]];
    let point = [[-0.1, 0., -0.1], [0.1, 0.1, 0.1]];
    let wide = [[-1.2, 0., -0.1], [0.1, 0.1, 0.1]];
    for (corners, own_areas, near) in [
        (point, false, [NO, NO, YES, YES]),
        (wide, false, [NO, NO, NO, YES]),
        // A model without geometry lists nothing, but its areas do.
        (empty, true, [NO, NO, YES, YES]),
        (empty, false, [YES; 4]),
    ] {
        // The second contour starts beside the lot.
        for half in [3., 4.] {
            with_lot(|_| {
                let subject = jig(FREE_MODEL);
                let other = neighbour(FREE_MODEL, 1);
                set_model_box(other, corners);
                if !own_areas {
                    with_areas(other, vec![]);
                }
                let answers = |options| SPOTS.map(|spot| pose_answer(subject, options, spot));
                assert_eq!(answers(TEMPORARY), [YES; 4]);
                keep_away(other, half, false);
                let case = format!("{corners:?} areas={own_areas} {half}");
                assert_eq!(answers(TEMPORARY), near, "{case}");
                // Without the option only placement areas count.
                let own = pose_answer(subject, 0, SPOTS[3]);
                assert_eq!((own, pose_answer(subject, 0, SPOTS[2])), (YES, YES));
            });
        }
    }
}

/// A contour for placement lists its owner on all of its tiles and counts
/// with every option. The body of a Sim counts instead of its contour.
#[test]
fn a_contour_for_placement_counts_everywhere_unless_a_sim_has_it() {
    use crate::saved_native_reader::SavedSpatialShape;
    for (sim, answer) in [(false, NO), (true, YES)] {
        with_lot(|_| {
            let subject = jig(FREE_MODEL);
            let other = neighbour(FREE_MODEL, 1);
            if sim {
                as_sim(other, SavedSpatialShape::Human);
            }
            keep_away(other, 3., true);
            for options in [0, TEMPORARY] {
                assert_eq!(pose_answer(subject, options, FREE_SPOT), answer, "{sim}");
            }
        });
    }
}

/// PreferEmptyTiles with TemporaryPlacement: a contour takes the tile of its
/// owner and no other. A placement area may exempt its owner from that test,
/// although the test asks for routing areas.
#[test]
fn a_contour_takes_only_the_tile_of_its_owner() {
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(41, 5));
    for (intersection, taken) in [(0, true), (4, false)] {
        with_lot(|package| {
            let other = neighbour(FREE_MODEL, 1);
            set_model_box(other, [[-0.1, 0., -0.1], [0.1, 0.1, 0.1]]);
            let mut own = area(5, 0.3, 1);
            own.intersection = intersection;
            with_areas(other, vec![own]);
            keep_away(other, 3., false);
            for (target, free) in [(NEAR_OWNER, !taken), ([0.5, 5., 0.5], true)] {
                let mut query = model_request(MOVABLE_MODEL);
                query.flags = 0x44;
                let found = mounted::find(query, Some(package), |point, _| Ok(point == target));
                let found = found.map(|found| found.is_some());
                assert_eq!(found, Ok(free), "{intersection} {target:?}");
            }
        });
    }
}

/// A search keeps what it read of the lot between two answers of the script,
/// but the script may have changed the objects meanwhile. The rest of the
/// search has to answer like a new one.
#[test]
fn a_search_sees_what_its_script_changed() {
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(41, 5));
    use crate::saved_native_reader::{destroy_dynamic, footprints, set_object_position};
    type Change = fn(u64, [f32; 3]);
    let changes: [(&str, Change, bool); 6] = [
        (
            "move",
            |other, last| set_object_position(other, last),
            false,
        ),
        (
            "create",
            |_, last| {
                let new = neighbour(FREE_MODEL, 1);
                set_object_position(new, last);
            },
            false,
        ),
        (
            "destroy",
            |other, _| assert!(destroy_dynamic(other).is_some()),
            true,
        ),
        (
            "switch off",
            |other, _| assert_eq!(footprints::enable(other, 0xB1, false), 2),
            true,
        ),
        (
            "contour",
            |other, last| assert!(script_contour(other, last, 0.4, true)),
            false,
        ),
        ("nothing", |_, _| {}, true),
    ];
    for (name, change, last_free) in changes {
        // Moving an object reads one more room grid.
        let mut rooms = words(&[1, 6, 4, 1]);
        rooms.extend([0; 6 * 4 * 4 * 2]);
        let scene = Scene {
            replaced: vec![(oh_formats::lot::rooms::definition_key(LOT, 1), rooms)],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |package| {
            let subject = jig(FREE_MODEL);
            let other = neighbour(FREE_MODEL, 1);
            // A contour is kept in the frame of its owner.
            stand(other, NEAR_OWNER);
            let offered = |change: &dyn Fn()| {
                let mut query = request();
                (query.object, query.flags) = (subject, 0x4);
                (query.lot.facings, query.radius) = (1, 1e7);
                let mut spots = Vec::new();
                let found = mounted::find(query, Some(package), |spot, _| {
                    if spots.is_empty() {
                        change();
                    }
                    spots.push(spot);
                    Ok(false)
                });
                assert_eq!(found, Ok(None));
                spots
            };
            let before = offered(&|| {});
            assert!(before.len() > 2, "{before:?}");
            let last = *before.last().unwrap();
            let during = offered(&|| change(other, last));
            let after = offered(&|| {});
            assert_eq!(during[0], before[0], "{name}");
            let rest = |spots: &[[f32; 3]]| -> Vec<_> {
                spots
                    .iter()
                    .filter(|&&spot| spot != before[0])
                    .copied()
                    .collect()
            };
            assert_eq!(rest(&during), rest(&after), "{name}");
            assert_eq!(during.contains(&last), last_free, "{name}");
            assert_eq!(during == before, name == "nothing", "{name}");
        });
    }
}

/// The objects of tile (1, 0) in a world of the search that keeps `learned`.
fn shared_hits(
    package: &Package,
    learned: &mut crate::route_search::world_candidate::Learned,
    mode: crate::saved_native_reader::QueryCacheMode,
) -> Vec<u64> {
    use crate::route_search::world_candidate::{OtherAreas, Skip};
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let cache = &reader.routes.cache;
    let world = SavedSearchWorld::for_lot_queries(reader, package, cache, &|_, _| None);
    let mut world = world.unwrap();
    world.share_as(learned, mode);
    let tile = [[1.1, 0.1], [1.9, 0.1], [1.9, 0.9], [1.1, 0.9]];
    let other = OtherAreas::Placement;
    let hits = world.area_placement_hits(LOT, &tile, 0, other, Skip::default(), |_| false);
    hits.unwrap()
}

/// The areas of an object change without a word to any counter.
#[test]
fn the_check_of_the_query_cache_finds_stale_areas_and_off_keeps_none() {
    use crate::saved_native_reader::QueryCacheMode::{Check, Off, On};
    for (mode, noticed) in [(On, false), (Check, true), (Off, true)] {
        with_lot(|package| {
            let object = neighbour(FREE_MODEL, 1);
            let learned = &mut Default::default();
            let before = shared_hits(package, learned, mode);
            assert!(before.contains(&object), "{mode:?}");
            with_areas(object, vec![]);
            let after = shared_hits(package, learned, mode);
            assert_eq!(!after.contains(&object), noticed, "{mode:?}");
        });
    }
}

/// Every pass of a route call builds a world of its own. An area that changes
/// without a word to any counter shows that the next pass kept what it read,
/// and a counted change ends that.
#[test]
fn the_passes_of_a_route_call_keep_the_objects_until_the_world_changes() {
    use crate::route_search::{
        world::RouteFilter, world_callbacks::PortalCalls, world_candidate::WorldSources,
    };
    with_lot(|package| {
        let object = neighbour(FREE_MODEL, 1);
        let placed = |calls: &PortalCalls| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let world = SavedSearchWorld::from_routing(
                reader,
                package,
                &reader.routes.cache,
                &|_, _| None,
                WorldSources::default(),
                RouteFilter::default(),
                Some(calls),
            );
            let tile = [[1.1, 0.1], [1.9, 0.1], [1.9, 0.9], [1.1, 0.9]];
            let found = world.unwrap().lot_placement_ids(LOT, &tile, 0).unwrap();
            found.contains(&object)
        };
        let calls = PortalCalls::new(1);
        assert!(placed(&calls));
        with_areas(object, vec![]);
        assert!(placed(&calls), "the next pass read the floor again");
        assert!(!placed(&PortalCalls::new(1)), "kept for another call");
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.query_revision += 1;
        drop(readers);
        assert!(!placed(&calls), "kept after a change");
    });
}

/// The body of a Sim is read once for the worlds of a search. A move reaches
/// the next world, a change without a word to any counter only the check.
#[test]
fn a_search_keeps_the_body_of_a_sim_until_the_sim_moves() {
    use crate::saved_native_reader::{QueryCacheMode, SavedSpatialShape};
    use QueryCacheMode::{Check, Off, On};
    const SIM: u64 = 7;
    let read = |package: &Package, learned: &mut _, mode| {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let cache = &reader.routes.cache;
        let world = SavedSearchWorld::for_lot_queries(reader, package, cache, &|_, _| None);
        let mut world = world.unwrap();
        world.share_as(learned, mode);
        world.sim_body(reader, SIM)
    };
    let body = |package: &Package, learned: &mut _, mode| read(package, learned, mode).unwrap();
    let change = |step: &dyn Fn(&mut crate::saved_native_reader::Reader)| {
        step(READERS.lock().unwrap().active.as_mut().unwrap());
    };
    for (mode, noticed) in [(On, false), (Check, true), (Off, true)] {
        with_lot(|package| {
            let learned = &mut Default::default();
            assert!(read(package, learned, mode).is_err(), "no shape yet");
            change(&|reader| {
                let human = SavedSpatialShape::Human;
                reader.spatial_shapes.insert(SIM, human);
            });
            // What was not known is read again.
            let before = body(package, learned, mode);
            assert!(
                matches!(
                    *before,
                    crate::saved_native_reader::placement::SimBody::At(..)
                ),
                "{before:?}"
            );
            change(&|reader| {
                let dog = oh_formats::species_definitions::SpeciesBox {
                    centre: [0., 0.3, 0.],
                    half: [0.1, 0.3, 0.4],
                };
                let shape = SavedSpatialShape::Species(dog);
                reader.spatial_shapes.insert(SIM, shape);
            });
            let after = body(package, learned, mode);
            assert_eq!(after != before, noticed, "{mode:?}");
        });
    }
    with_lot(|package| {
        let learned = &mut Default::default();
        change(&|reader| {
            let human = SavedSpatialShape::Human;
            reader.spatial_shapes.insert(SIM, human);
        });
        let before = body(package, learned, On);
        change(&|reader| {
            let moved = reader.world.set_saved_position(SIM, [1.6, 5., 2.5]);
            assert_eq!(moved, Some(true));
        });
        let after = body(package, learned, On);
        assert_ne!(after, before);
    });
}

/// Every counter of `placement_state` on its own drops what a search kept.
#[test]
fn each_counter_of_the_placement_state_drops_the_kept_areas() {
    use crate::saved_native_reader::{QueryCacheMode::On, Reader, SavedPlacedLocation};
    type Step = fn(&mut Reader, &Arc<Package>);
    let steps: [(&str, Step, bool); 6] = [
        ("nothing", |_, _| {}, false),
        (
            "registry",
            |reader, _| {
                let handle = reader.world.handle_for_guid(10).unwrap();
                assert!(reader.world.remove_saved_leaf(handle));
            },
            true,
        ),
        ("query", |reader, _| reader.query_revision += 1, true),
        (
            "locations",
            |reader, _| {
                let lot = SavedPlacedLocation {
                    lot: LOT,
                    level: 0,
                    room: Some(0),
                };
                reader.locations.insert(7, lot);
            },
            true,
        ),
        ("package", |_, package| edit(package, FREE_MODEL), true),
        (
            "shapes",
            |reader, _| {
                let routing = reader.routing.as_mut().unwrap();
                routing.set_footprint_registration(8, false);
            },
            true,
        ),
    ];
    for (name, step, noticed) in steps {
        with_lot(|_| {
            let object = neighbour(FREE_MODEL, 1);
            let package = crate::save_resource_scope::active_package();
            let package = package.unwrap().unwrap();
            let learned = &mut Default::default();
            assert!(shared_hits(&package, learned, On).contains(&object));
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                let (_, before) = reader.placement_state();
                step(reader, &package);
                let (_, after) = reader.placement_state();
                let changed = (0..4).filter(|&i| before.0[i] != after.0[i]).count();
                let changed = changed + usize::from(before.1 != after.1);
                assert_eq!(changed, usize::from(noticed), "{name}");
            }
            // The kept areas would still hold the object.
            with_areas(object, vec![]);
            let hits = shared_hits(&package, learned, On);
            assert_eq!(!hits.contains(&object), noticed, "{name}");
        });
    }
}

/// Publishes the package with `key` cut out and written again.
fn edit(package: &Arc<Package>, key: Tgi) {
    let entry = package.entries().iter().find(|entry| entry.tgi == key);
    let bytes = package.read(entry.unwrap()).unwrap().into_owned();
    publish(package, key, bytes);
}

fn publish(package: &Arc<Package>, key: Tgi, bytes: Vec<u8>) {
    let next = package.with_overlay([(key, Some(bytes))]).unwrap();
    let changed = [key].into();
    crate::save_resource_scope::install_lot(package, next, &changed, || Some(())).unwrap();
}

#[test]
fn an_edit_of_the_package_makes_its_catalogs_and_footprints_read_again() {
    use crate::footprints::{load_from, SavedFootprint};
    let scene = Scene {
        replaced: vec![(JIG_MODEL, catalog_definition(0x1a, &[0; 6]))],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let object = jig(JIG_MODEL);
        let active = || {
            crate::save_resource_scope::active_package()
                .unwrap()
                .unwrap()
        };
        let read = |package: &Package| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let cache = &reader.routes.cache;
            let world = SavedSearchWorld::for_lot_queries(reader, package, cache, &|_, _| None);
            let flags = world
                .unwrap()
                .catalog(object)
                .unwrap()
                .unwrap()
                .object_flags;
            let saved = SavedFootprint {
                registered: true,
                angle: Some(0.),
                resources: [Some(FOOTPRINT), None],
                states: [vec![1], vec![]],
            };
            let state = load_from(&reader.resources().footprints, saved);
            let mut state = state.unwrap().unwrap();
            (flags, [1, 9].map(|name| state.enable(name, true)))
        };
        let package = active();
        assert_eq!(read(&package), (0, [true, false]));
        let catalog = catalog_definition(0x1a, &[0x4000_0000, 0, 0, 0, 0, 0]);
        publish(&package, JIG_MODEL, catalog);
        let package = active();
        let entry = package.entries().iter().find(|e| e.tgi == FOOTPRINT);
        let mut footprint = package.read(entry.unwrap()).unwrap().into_owned();
        // The name follows the tag, the version and the count of the areas.
        let block = footprint.windows(4).position(|word| word == b"FTPT");
        footprint[block.unwrap() + 9] = 9;
        publish(&package, FOOTPRINT, footprint);
        assert_eq!(read(&active()), (0x4000_0000, [false, true]));
    });
}

/// A pose test reads the newest package for each of its runs.
#[test]
fn a_wall_edited_while_a_script_answers_counts_in_the_next_run() {
    use crate::saved_native_reader::QueryCacheMode::On;
    let learned = &mut Default::default();
    with_lot(|_| {
        let mut crossed = |fresh: bool| {
            let package = crate::save_resource_scope::active_package();
            let package = package.unwrap().unwrap();
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let cache = &reader.routes.cache;
            let world = SavedSearchWorld::for_lot_queries(reader, &package, cache, &|_, _| None);
            let mut world = world.unwrap();
            if !fresh {
                world.share_as(learned, On);
            }
            let lot = [[0., 0.], [6., 0.], [6., 4.], [0., 4.]];
            world.area_wall(LOT, &lot, 0, [false; 2]).unwrap()
        };
        let before = crossed(false);
        for (key, bytes) in walled(FENCE).replaced {
            let package = crate::save_resource_scope::active_package();
            publish(&package.unwrap().unwrap(), key, bytes);
        }
        let after = crossed(false);
        assert_ne!(after, before);
        assert_eq!(after, crossed(true));
    });
}

/// What a search keeps about the sectors of a lot reads as the lot itself,
/// also after an edit of the lot.
#[test]
fn the_kept_sectors_of_a_lot_follow_an_edit_of_the_lot() {
    use crate::saved_native_reader::QueryCacheMode::On;
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(41, 5));
    let learned = &mut Default::default();
    with_lot(|_| {
        let mut platforms = || {
            let package = crate::save_resource_scope::active_package();
            let package = package.unwrap().unwrap();
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let cache = &reader.routes.cache;
            let world = SavedSearchWorld::for_lot_queries(reader, &package, cache, &|_, _| None);
            let mut world = world.unwrap();
            world.share_as(learned, On);
            let (lot, sea) = (world.lot(LOT).unwrap(), world.sea_height());
            let tiles = (0..4).flat_map(|z| (0..6).map(move |x| [x, z]));
            let all: Vec<_> = tiles.flat_map(|t| (0..4).map(move |s| (t, s))).collect();
            let direct = all
                .iter()
                .map(|&(t, s)| lot.area_sector(t, 0, s, sea).unwrap());
            let direct: Vec<_> = direct.collect();
            for _ in 0..2 {
                assert_eq!(world.area_sectors(lot, 0, &all).unwrap(), direct);
            }
            let outside = ([6, 0], 1);
            let asked = [all[0], outside, all[1]];
            assert_eq!(world.area_sectors(lot, 0, &asked), Err(outside));
            let room = |&(t, s): &([i32; 2], usize)| world.sector_room(LOT, t, 0, s, 0);
            if let Ok(rooms) = world.sector_rooms(LOT, 0, 0) {
                assert!(asked.iter().all(|at| room(at) == Ok(rooms(at.0, at.1))));
                assert!(all.iter().all(|at| room(at) == Ok(rooms(at.0, at.1))));
            } else {
                assert!(all.iter().all(|at| room(at).is_err()));
            }
            for _ in 0..2 {
                for from in 0..all.len() {
                    let uneven =
                        |&&(t, s): &&([i32; 2], usize)| lot.flat_sector(t, 0, s) != Ok(true);
                    let first = all[from..].iter().find(uneven).map(|&(t, s)| {
                        lot.flat_sector(t, 0, s).map(|_| (t, s)).map_err(|_| (t, s))
                    });
                    assert_eq!(world.uneven_sector(lot, 0, &all[from..]), first.transpose());
                }
            }
            direct.iter().filter(|s| s.sector_kind == Some(5)).count()
        };
        assert_eq!(platforms(), 4);
        let package = crate::save_resource_scope::active_package();
        let mut deck = words(&[1, 6, 4, 1]);
        deck.extend([0xff; 6 * 4 * 16]);
        publish(
            &package.unwrap().unwrap(),
            floors::deck_foundation_key(LOT),
            deck,
        );
        let mut readers = READERS.lock().unwrap();
        crate::saved_native_reader::routes::built_lots::mark(readers.active.as_mut().unwrap(), LOT);
        drop(readers);
        assert_eq!(platforms(), 0);
    });
}

/// The lot with a room below tile (0, 0), and a catalog with `flags`.
fn over_a_basement(flags: u32, test: impl FnOnce()) {
    // Moving an object reads one more room grid.
    let mut rooms = words(&[1, 6, 4, 2]);
    rooms.extend([0; 2 * 6 * 4 * 4 * 2]);
    let rooms = (oh_formats::lot::rooms::definition_key(LOT, 1), rooms);
    let catalog = (JIG_MODEL, catalog_definition(0x1a, &[flags, 0, 0, 0, 0, 0]));
    let scene = Scene {
        basement: true,
        physics: true,
        replaced: vec![rooms, catalog],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| test());
}

const UPSTAIRS: [f32; 3] = [0.5, 5., 0.5];
const DOWNSTAIRS: [f32; 3] = [0.5, 2., 0.5];

/// A contour on another level than its owner counts only when an area of the
/// owner lists it there. The area itself need not be enabled.
#[test]
fn a_contour_counts_only_on_a_level_its_owner_is_listed_on() {
    use crate::saved_native_reader::set_object_position;
    for (listing, answer) in [(false, YES), (true, NO)] {
        over_a_basement(0, || {
            let subject = jig(FREE_MODEL);
            let other = neighbour(FREE_MODEL, 1);
            set_model_box(other, [[-0.1, 0., -0.1], [0.1, 0.1, 0.1]]);
            let mut below = area(1, 0.3, 1);
            below.level_offset = -1;
            with_areas(other, if listing { vec![below] } else { vec![] });
            set_object_position(other, UPSTAIRS);
            assert_eq!(pose_answer(subject, TEMPORARY, DOWNSTAIRS), YES);
            assert!(script_contour(other, DOWNSTAIRS, 0.4, false));
            let got = pose_answer(subject, TEMPORARY, DOWNSTAIRS);
            assert_eq!(got, answer, "{listing}");
            assert_eq!(pose_answer(subject, TEMPORARY, UPSTAIRS), YES);
        });
    }
}

/// Object flag 26 lists an object on more levels above, by a number that is
/// not read. Only a test that meets the contour goes without an answer.
#[test]
fn a_contour_with_an_unread_listing_refuses_only_the_places_it_covers() {
    use crate::saved_native_reader::set_object_position;
    let refused = (0, Some("area_object".to_owned()));
    for (flags, answer) in [(0, YES), (0x400_0000, refused)] {
        over_a_basement(flags, || {
            let subject = jig(FREE_MODEL);
            let other = neighbour(JIG_MODEL, 1);
            with_areas(other, vec![]);
            set_object_position(other, DOWNSTAIRS);
            assert!(script_contour(other, UPSTAIRS, 0.4, false));
            let answers = [UPSTAIRS, FREE_SPOT].map(|spot| pose_answer(subject, TEMPORARY, spot));
            assert_eq!(answers, [answer, YES], "{flags:#x}");
        });
    }
}

/// The queries that take the outlines themselves, for the neighbours of an
/// object and for a pair, get no answer from a contour of unknown level. The
/// larger square that stands for it could name objects it does not touch.
#[test]
fn a_contour_that_was_not_worked_out_has_no_outline() {
    use crate::saved_native_reader::lot_queries::with_world;
    use oh_world::native_objects::DynamicFootprintKind::Discourage;
    let kind = Discourage {
        high_impassable: true,
        placement: true,
    };
    for (offset, count) in [(Some(0), Ok(1)), (None, Err(Unsupported))] {
        with_lot(|package| {
            let other = neighbour(FREE_MODEL, 1);
            with_areas(other, vec![]);
            stand(other, NEAR_OWNER);
            let [x, y, z] = NEAR_OWNER;
            let corners = square(0.4)
                .into_iter()
                .map(|[dx, dz]| [x + dx, y, z + dz])
                .collect::<Vec<_>>();
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let world = &mut reader.world;
            assert!(world.add_dynamic_footprint(other, kind, &corners, offset));
            let counts = with_world(reader, Some(package), |world| {
                Ok([
                    world.pair_outlines(other, 0).map(|found| found.len()),
                    world
                        .placement_outlines(other, 0, 5)
                        .map(|found| found.len()),
                ])
            });
            assert_eq!(counts, Ok([count; 2]), "{offset:?}");
        });
    }
}

/// The contour lies on the level of its first vertex, here in a basement.
#[test]
fn a_contour_from_a_script_keeps_its_own_level() {
    use crate::saved_native_reader::set_object_position;
    // Moving an object reads one more room grid.
    let mut rooms = words(&[1, 6, 4, 2]);
    rooms.extend([0; 2 * 6 * 4 * 4 * 2]);
    let rooms = (oh_formats::lot::rooms::definition_key(LOT, 1), rooms);
    let scene = Scene {
        basement: true,
        physics: true,
        replaced: vec![rooms],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        human_sims();
        let slot = footprint_request(FREE_MODEL, Some([None; 2])).object;
        set_model_box(slot, [[f32::MAX; 3], [f32::MIN; 3]]);
        // Below the first point is a room, below the second one is earth.
        for (x, below) in [(0.5, YES), (3.5, NO)] {
            let spot = [x, 5., 0.5];
            set_object_position(slot, spot);
            for (height, answer) in [(5., YES), (2., below.clone())] {
                assert!(script_contour(slot, [x, height, 0.5], 0.4, true));
                assert_eq!(pose_answer(slot, 0, spot), answer, "{x} {height}");
            }
        }
    });
}

/// A flight stops a subject on a roof by the model box alone, however flat.
#[test]
fn a_subject_on_a_roof_may_not_touch_a_flight() {
    let flat = [[-0.2, 0., -0.2], [0.2, 0.05, 0.2]];
    let empty = [[f32::MAX; 3], [f32::MIN; 3]];
    let unread = (0, Some("area_stairs".to_owned()));
    for (corners, x, answer) in [(flat, 0.6, NO), (flat, 1., YES), (empty, 1., unread)] {
        let stairs = level_flight(x);
        let scene = Scene {
            stairs: Some(&stairs),
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let object = jig(FREE_MODEL);
            set_model_box(object, corners);
            put_on_roof(object);
            assert_eq!(
                pose_answer(object, STAIR_LANDINGS, FREE_SPOT),
                answer,
                "{x}"
            );
        });
    }
}

/// A Sim the game resets while loading looks for a free tile beside the front
/// door with a created tile. Its script may reject every spot, so the search
/// has to answer for all of them.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_saved_front_doors_answer_a_search_with_a_created_tile() {
    // The OBJD of `ReservedTile`.
    const TILE: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 1986,
    };
    with_p01(|package| {
        let tile = installed(TILE);
        // Its model is a point on the floor, unlike the box of 1 m that an
        // object without a model starts with.
        let bounds = crate::saved_native_reader::map_tag::measured_box(tile).unwrap();
        assert!(bounds[1][1] - bounds[0][1] < 0.001, "{bounds:?}");
        for start in [
            [1496.9291, 11.73172, 1428.979],
            [1484.0243, 11.73172, 1420.4744],
            [1457.5121, 10.9832, 1418.7137],
            [1219.8784, 11.77063, 1458.9647],
            [1022.7499, 11.736145, 1638.4001],
            [1535.0645, 11.713806, 1504.1477],
        ] {
            for flags in [0x14, 0] {
                for accept in [true, false] {
                    let mut query = request();
                    (query.object, query.start, query.flags) = (tile, start, flags);
                    (query.lot.facings, query.radius) = (0xff, 1e7);
                    let mut asked = 0;
                    let found = mounted::find(query, Some(package), |_, _| {
                        asked += 1;
                        Ok(accept)
                    });
                    let found = found.map(|hit| hit.is_some());
                    assert_eq!(found, Ok(accept), "{start:?} {flags:#x}");
                    assert!(asked > 0);
                }
            }
        }
    });
}

/// A clip puts a laptop on a kitchen counter. Neither a range query nor the
/// search for a free place may then lose track of where it stands.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_laptop_on_a_counter_leaves_queries_and_searches_answered() {
    use crate::saved_native_reader::{range_query_candidates, slot_links, QueryKind};
    use oh_world::native_objects::NativeTransform;
    const LAPTOP: u64 = 0x880F_00E0_8440_2F50;
    const COUNTER: u64 = 0x880F_00E0_8440_7090;
    const SIM: u64 = 0x8B09_0051_4BB8_3B90;
    with_p01(|package| {
        let place = {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let counter = reader.world.handle_for_guid(COUNTER).unwrap();
            let key = reader.world.get(counter).unwrap().slot_resource.unwrap();
            let table = crate::slots::find_slot_resource(key, |bytes| {
                Ok(oh_formats::lot::parse_slot_table(bytes)?)
            });
            let table = table.unwrap().unwrap();
            // A slot on the worktop.
            let mut slots = table.containment.iter();
            let slot = slots.find(|slot| slot.bone_hash != 0 && slot.matrix[1][3] > 0.5);
            let slot = slot.unwrap();
            let still = NativeTransform {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                parent: None,
            };
            let bone = slot.bone_hash;
            let code = slot_links::attach_to_joint(reader, LAPTOP, COUNTER, bone, still, false);
            assert_eq!(code.unwrap(), 0);
            assert!(reader.world.set_object_visible(LAPTOP, true));
            let at = slot.matrix.map(|row| row[3]);
            let counter = reader.world.world_pose(COUNTER).unwrap();
            counter.transform_point(at)
        };
        const STREET: [f32; 3] = [1422.764, 10.98175, 1575.4402];
        for (centre, near) in [(place, true), (STREET, false)] {
            let found = range_query_candidates(centre, 0.5, QueryKind::Collect).unwrap();
            assert_eq!(found.uncertain, [0; 0], "{centre:?}");
            assert_eq!(found.confirmed.contains(&LAPTOP), near, "{centre:?}");
        }
        // Two refused calls of a played session.
        const PAVEMENT: [f32; 3] = [1323.1195, 11.064148, 1630.3325];
        for (start, flags, world_only) in [(STREET, 0x594, true), (PAVEMENT, 0, false)] {
            let mut query = request();
            (query.object, query.start, query.flags) = (SIM, start, flags);
            (query.world_only, query.radius) = (world_only, 1e7);
            query.lot.facings = 0xff;
            let found = mounted::find(query, Some(package), |_, _| Ok(true));
            assert!(found.is_ok(), "{start:?} {flags:#x} {:?}", found.err());
        }
    });
}

/// The matrix of the routing data can put a point just outside a lot onto its
/// edge. The original goes by the lot's own frame, so the point is on no lot
/// and both calls have an answer.
#[test]
fn an_object_just_outside_the_edge_of_a_lot_stands_on_no_lot() {
    use crate::saved_native_reader::{
        component_queries::tomb_room, manager_for_position, object_height_above_floor,
    };
    let mut water = words(&[1, 7, 5]);
    water.extend(words(&[0; 35]));
    let water = (oh_formats::lot::floors::terrain_grid_key(LOT), water);
    // The matrix of the fixture has its origin at zero.
    for (x, height, room) in [(0., 0., -1), (0.001, 1., 0)] {
        let scene = Scene {
            sim: [x, 6., 1.],
            replaced: vec![water.clone()],
            ..Scene::default()
        };
        with_lot_scene([1e-4, 5., 0., 0.], false, &scene, |_| {
            let answer = (object_height_above_floor(7), tomb_room(7));
            assert_eq!(answer, (height, room), "{x}");
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let routing = reader.routing.as_ref();
            let global = reader.global_object_group;
            let manager = manager_for_position(global, &reader.lot_ids, routing, 0, [x, 6., 1.]);
            assert_eq!(manager, Some(if room == 0 { LOT } else { global }), "{x}");
            let refused = &reader.unimplemented;
            assert_eq!(refused.len(), 0, "{x} {refused:?}");
        });
    }
}

/// The manager of a point is the one lot whose own frame holds it, in every
/// installed world: at the middle of each lot and on both sides of its
/// borders, within the centimetre where the frame decides and beyond it.
#[test]
#[ignore = "requires an installed game in OPENHOOD_GAME_DIR"]
fn the_lots_of_every_installed_world_are_found_by_their_own_frames() {
    use crate::saved_native_reader::manager_for_position;
    use std::path::{Path, PathBuf};
    const GLOBAL: u64 = 1;
    fn worlds(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|kind| kind == "world") {
                found.push(path);
            }
        }
    }
    let game = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
    let mut files = Vec::new();
    for root in std::fs::read_dir(&game).unwrap().flatten() {
        let shared = root.path().join("GameData/Shared/NonPackaged/Worlds");
        worlds(&shared, &mut files);
    }
    worlds(&game.join("GameData/Shared/NonPackaged/Worlds"), &mut files);
    files.sort();
    assert!(!files.is_empty());
    let mut wrong = Vec::new();
    for file in files {
        let package = std::sync::Arc::new(Package::open(&file).unwrap());
        let mount = crate::save_resource_scope::mount_saved_world(package.clone(), None, None);
        let _mount = mount.unwrap();
        let mut routing =
            crate::saved_world_routing::SavedWorldRouting::shoreline_fixture_on(0).unwrap();
        routing.lots = Vec::from_iter(
            package
                .entries()
                .iter()
                .filter(|entry| entry.tgi.type_id == types::LOT_LOCATION)
                .map(|entry| {
                    let bytes = package.read(entry).unwrap();
                    oh_formats::lot_routing::parse(&bytes).unwrap().placement()
                }),
        );
        let (mut odd, mut shared, mut points) = (0, 0, 0);
        for lot in &routing.lots {
            let id = lot.id();
            let [min_x, min_z, max_x, max_z] = lot.local_bounds();
            if [min_x, min_z] != [-0.5; 2] {
                odd += 1;
                println!("{id:016X} {:?}", lot.local_bounds());
            }
            let (width, depth) = (max_x.floor(), max_z.floor());
            let middle = [width / 2., depth / 2.];
            let mut asked = vec![middle];
            for off in [-0.3, -0.02, -0.005, 0., 0.005, 0.02] {
                asked.extend([
                    [off, middle[1]],
                    [width - off, middle[1]],
                    [middle[0], off],
                    [middle[0], depth - off],
                ]);
            }
            for [x, z] in asked {
                let point = lot.local_to_world([x, 0., z]);
                let near = routing.lots.iter().filter(|other| {
                    let [x, _, z] = other.world_to_local(point);
                    let [.., max_x, max_z] = other.local_bounds();
                    x > -2. && z > -2. && x < max_x + 2. && z < max_z + 2.
                });
                let holding = Vec::from_iter(near.map(|lot| lot.id()).filter(|&id| {
                    crate::save_handles::lot_frame_holds(&package, id, point).unwrap()
                }));
                let expected = match holding[..] {
                    [] => Some(GLOBAL),
                    [lot] => Some(lot),
                    _ => None,
                };
                points += 1;
                shared += usize::from(holding.len() > 1);
                let known = std::collections::BTreeSet::new();
                let found = manager_for_position(GLOBAL, &known, Some(&routing), 0, point);
                if found != expected {
                    wrong.push(format!("{id:016X} {x} {z}: {found:X?}, not {expected:X?}"));
                }
            }
        }
        let name = file.file_stem().unwrap().to_string_lossy();
        let lots = routing.lots.len();
        println!("{name}: lots={lots} odd={odd} points={points} on_two_lots={shared}");
    }
    assert!(
        wrong.is_empty(),
        "{} {:#?}",
        wrong.len(),
        wrong.iter().take(20)
    );
}

/// A Sim takes a book from a shelf and puts it back: once let go, the book
/// stands on the lot, though the global manager still holds it.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_book_let_go_by_a_sim_is_an_object_of_the_lot() {
    use crate::saved_native_reader::{
        detach_from_parent, lot_roster, object_location, object_manager_id, set_object_position,
        slot_links, QueryKind,
    };
    use oh_world::native_objects::NativeTransform;
    const BOOK: u64 = 0x880F_00E0_9462_A990;
    const HOME: u64 = 0xAE66_0050_4969_0AF0;
    /// The bone of the right hand of the slot table.
    const HAND: u32 = 0x9AAF_EDC7;
    let on_lot = |room| {
        let found = lot_roster::lot_query_candidates(HOME, room, QueryKind::Collect).unwrap();
        assert_eq!(found.uncertain, [0; 0], "{room}");
        found.confirmed.contains(&BOOK)
    };
    with_p01(|_| {
        let global = object_manager_id(BOOK);
        set_object_position(ACTIVE_SIM, [969.278, 11.722_595, 1692.3269]);
        assert!(!on_lot(-1));
        let still = NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: None,
        };
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let code = slot_links::attach_to_joint(reader, BOOK, ACTIVE_SIM, HAND, still, false);
            assert_eq!(code.unwrap(), 0);
        }
        assert!(on_lot(-1));
        let held = object_location(BOOK);
        assert_eq!(detach_from_parent(BOOK), 1);
        assert_eq!(object_location(BOOK), held);
        assert_eq!(held.unwrap().0, HOME);
        assert_eq!(object_manager_id(BOOK), global);
        // The global manager compares only whether the room is the asked one.
        assert_eq!([-1, 0, 1, 26].map(on_lot), [true, true, false, false]);
    });
}

/// The place is that of the own world point: none on the street, also for an
/// object of the lot's own manager, and the floor of the carrier for a Sim.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_released_object_or_sim_is_where_it_stands() {
    use crate::saved_native_reader::{
        detach_from_parent, lot_roster, move_object_to_manager, object_location, object_manager_id,
        set_object_position, slot_links, QueryKind,
    };
    const BOOK: u64 = 0x880F_00E0_9462_A990;
    const CHILD: u64 = 0x8B09_0051_4BB8_1540;
    const HOME: u64 = 0xAE66_0050_4969_0AF0;
    const CARRY: u32 = 0x2688_AAC9;
    const INSIDE: [f32; 3] = [969.278, 11.722_595, 1692.3269];
    const STREET: [f32; 3] = [1422.764, 10.98175, 1575.4402];
    with_p01(|_| {
        move_object_to_manager(BOOK, HOME);
        assert_eq!(object_manager_id(BOOK), HOME);
        for id in [BOOK, CHILD] {
            for (point, place) in [
                (INSIDE, (HOME, 1, 26)),
                (STREET, (0, i32::MAX, -1)),
                (INSIDE, (HOME, 1, 26)),
            ] {
                detach_from_parent(id);
                set_object_position(ACTIVE_SIM, INSIDE);
                assert_eq!(slot_links::attach_to_slot(id, ACTIVE_SIM, CARRY, 0, 0), 0);
                set_object_position(ACTIVE_SIM, point);
                let manager = object_manager_id(id);
                assert_eq!(detach_from_parent(id), 1);
                assert_eq!(object_location(id), Some(place), "{id:X} {point:?}");
                assert_eq!(object_manager_id(id), manager);
                let listed = |room| {
                    let kind = QueryKind::Collect;
                    let found = lot_roster::lot_query_candidates(HOME, room, kind).unwrap();
                    assert_eq!(found.uncertain, [0; 0], "{room}");
                    found.confirmed.contains(&id)
                };
                // The lot's manager lists all it holds, wherever it stands,
                // unless a room is asked for.
                let (home, own) = (place.0 == HOME, manager == HOME);
                let lists = [-1, 26].map(listed);
                assert_eq!(lists, [home || own, home && own], "{id:X} {point:?}");
            }
        }
    });
}

/// A lot whose floors cannot be read leaves a released object the place it
/// had with its holder and counts the refusal.
#[test]
fn a_release_on_an_unreadable_lot_is_refused_by_name() {
    use crate::saved_native_reader::{detach_from_parent, SavedPlacedLocation};
    let mut rooms = words(&[1, 6, 4, 1]);
    rooms.extend([0; 6 * 4 * 8]);
    let rooms = (oh_formats::lot::rooms::definition_key(LOT, 1), rooms);
    for missing in [None, Some(oh_formats::lot::floors::height_grid_key(LOT))] {
        let refused = usize::from(missing.is_some());
        let scene = Scene {
            sim: [2., 5., 1.],
            missing,
            replaced: vec![rooms.clone()],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            hold(8, 9, false, [0.; 3], None);
            let old = SavedPlacedLocation {
                lot: LOT,
                level: 1,
                room: Some(3),
            };
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                reader.locations.insert(8, old);
            }
            assert_eq!(detach_from_parent(8), 1);
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let counted = reader.unimplemented.get("OnObjectLotUpdate_Floor");
            assert_eq!(counted.copied().unwrap_or(0), refused);
            let placed = &reader.locations[&8];
            assert_eq!((placed.lot, placed.level), (LOT, refused as i32));
        });
    }
}

/// A point has one lot, whoever asks: at every edge of every saved lot the
/// manager of a point is the lot that the lot's own frame gives.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_manager_of_a_point_is_the_lot_of_the_frame_at_every_edge() {
    use crate::saved_native_reader::{manager_for_position, saved_frame_lot};
    with_p01(|_| {
        let points: Vec<[f32; 3]> = {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            let lots = routing.lots.iter().flat_map(|lot| {
                let [_, _, width, depth] = lot.local_bounds().map(|v| v - 0.5);
                (-60..=60_i16).flat_map(move |i| {
                    let step = f32::from(i);
                    let off = step.signum() * (step.abs() / 60.).powi(3) * 0.4;
                    let along = (step + 60.) / 120.;
                    let [x, z] = [along * width, along * depth];
                    [[off, z], [width + off, z], [x, off], [x, depth + off]]
                        .map(|[x, z]| lot.local_to_world([x, 0., z]))
                })
            });
            lots.collect()
        };
        let mut matrix_differs = 0;
        for &point in &points {
            let frame = saved_frame_lot(point)
                .ok()
                .map(|lot| lot.map(|(_, lot)| lot));
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let global = reader.global_object_group;
            let routing = reader.routing.as_ref();
            let manager = manager_for_position(global, &reader.lot_ids, routing, 0, point);
            let manager = manager.map(|lot| Some(lot).filter(|&lot| lot != global));
            assert_eq!(manager, frame, "{point:?}");
            let by_matrix = routing.unwrap().lots.iter().find(|lot| {
                let [x, _, z] = lot.world_to_local(point);
                let [_, _, width, depth] = lot.local_bounds().map(|v| v - 0.5);
                (0.0..=width).contains(&x) && (0.0..=depth).contains(&z)
            });
            matrix_differs += usize::from(Some(by_matrix.map(|lot| lot.id())) != frame);
        }
        assert!(matrix_differs > 0);
    });
}

/// Gives a created object the body of a shown Sim.
fn as_sim(object: u64, shape: crate::saved_native_reader::SavedSpatialShape) -> u64 {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let handle = reader.world.handle_for_guid(object).unwrap();
    let body = oh_world::native_objects::NativeSpatialComponents {
        sim: true,
        query_visible: true,
        ..Default::default()
    };
    assert!(reader.world.configure_dynamic_sim(handle, body, false));
    reader.spatial_shapes.insert(object, shape);
    object
}

/// A created Sim with the body of a small dog.
fn small_dog() -> u64 {
    let dog = oh_formats::species_definitions::SpeciesBox {
        centre: [0., 0.15, 0.],
        half: [0.1, 0.15, 0.2],
    };
    let shape = crate::saved_native_reader::SavedSpatialShape::Species(dog);
    as_sim(model_request(MOVABLE_MODEL).object, shape)
}

/// A slot frame without a turn.
fn moved([x, y, z]: [f32; 3]) -> [[f32; 4]; 3] {
    [[1., 0., 0., x], [0., 1., 0., y], [0., 0., 1., z]]
}

/// Puts `child` into a slot, or onto a bone, of `holder`: shown at `frame`,
/// with the body at `record`.
pub(super) fn hold(child: u64, holder: u64, bone: bool, frame: [f32; 3], record: Option<[f32; 3]>) {
    use oh_world::native_objects::{NativeParent, NativeTransform, SlotAttachment};
    let local = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: holder,
            slot_hash: 45,
            flags: [0, u8::from(bone)],
        }),
    };
    let mut readers = READERS.lock().unwrap();
    let world = &mut readers.active.as_mut().unwrap().world;
    let status = match record {
        Some(record) => {
            world.attach_with_record(child, local, moved(frame), moved(record), !bone, false)
        }
        None => world.attach_with_offset(child, local, moved(frame), !bone),
    };
    assert_eq!(status, Some(SlotAttachment::Attached));
}

/// The answer for the free spot; `None` when the call stays unsupported.
/// Without a script the question about a body found there answers no.
fn beside_sims(jig: u64) -> Option<bool> {
    let before = unsupported_pqi();
    let (code, _) = pose_answer(jig, 0, FREE_SPOT);
    (unsupported_pqi() == before).then_some(code == 1)
}

/// The original asks about a held Sim with the Sim's own body. The slot's
/// static frame poses it, not the animated hand it is shown in.
#[test]
fn a_held_sim_counts_with_its_own_body_at_the_static_slot_frame() {
    const HAND: [f32; 3] = [0., 0.4, 0.];
    const AWAY: [f32; 3] = [20., 0.4, 0.];
    // The carry slot is above the sphere of the original's Sim query.
    const CARRIED: [f32; 3] = [0., 1.2912, 0.];
    for (frame, record, answer) in [
        (HAND, None, Some(false)),
        (AWAY, None, Some(true)),
        (AWAY, Some(HAND), Some(false)),
        (HAND, Some(AWAY), Some(true)),
        (HAND, Some(CARRIED), Some(true)),
    ] {
        with_lot_scene(FRAME, false, &Scene::default(), |_| {
            let jig = jig(FREE_MODEL);
            let holder = slot_holder(None);
            stand(holder, FREE_SPOT);
            hold(small_dog(), holder, false, frame, record);
            let found = beside_sims(jig);
            assert_eq!(found, answer, "{frame:?} {record:?}");
        });
    }
}

/// A holder that moves takes the body along, and a hidden body is not in the
/// index the original asks.
#[test]
fn a_held_sim_follows_its_holder_and_counts_only_while_shown() {
    with_lot_scene(FRAME, false, &Scene::default(), |_| {
        let jig = jig(FREE_MODEL);
        let holder = slot_holder(None);
        let dog = small_dog();
        hold(dog, holder, false, [20., 0., 0.], Some([0., 0.4, 0.]));
        assert_eq!(beside_sims(jig), Some(true));
        stand(holder, FREE_SPOT);
        assert_eq!(beside_sims(jig), Some(false));
        {
            let mut readers = READERS.lock().unwrap();
            let world = &mut readers.active.as_mut().unwrap().world;
            assert!(world.set_object_visible(dog, false));
        }
        assert_eq!(beside_sims(jig), Some(true));
    });
}

/// A dog looks for a place to dig. The area of its hole takes bare terrain
/// only, outside every room.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_dug_hole_finds_bare_ground_beside_the_dog() {
    // The OBJD of `DogDigHole`.
    const HOLE: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0x4800_0000,
        instance: 0x98_A84F,
    };
    with_p01(|package| {
        let hole = installed(HOLE);
        let start = [953.1709, 10.972_595, 1687.2867];
        for flags in [0x1016, 0x1014, 0] {
            let mut query = request();
            (query.object, query.start, query.flags) = (hole, start, flags);
            (query.lot.facings, query.radius) = (0xff, 1e7);
            let found = mounted::find(query, Some(package), |_, _| Ok(true));
            assert!(matches!(found, Ok(Some(_))), "{flags:#x}");
        }
    });
}

/// A cookie maker from a scrap heap takes no wall along its front.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_broken_cookie_maker_finds_a_place_on_the_scrap_yard() {
    // The OBJD of `fortuneCookieMaker`.
    const MAKER: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0x0800_0000,
        instance: 0x98_975A,
    };
    with_p01(|package| {
        let maker = installed(MAKER);
        let mut query = request();
        (query.object, query.start) = (maker, [1497.3578, 10.60672, 1400.1254]);
        (query.lot.facings, query.radius) = (0xff, 1e7);
        let found = mounted::find(query, Some(package), |_, _| Ok(true));
        assert!(matches!(found, Ok(Some(_))));
    });
}

/// A ceiling lamp of a saved lot hangs over a place a live run asked for.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_saved_lamp_overhead_does_not_count_for_a_created_tile() {
    use crate::route_search::world_lot::{LotPoint, LotView};
    // The OBJD of `ReservedTile`.
    const TILE: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 1986,
    };
    with_p01(|package| {
        let tile = installed(TILE);
        let lot = LotView::read(package, 0xAE66_0050_4969_0680).unwrap();
        let [x, z] = [15.5, 7.5];
        let y = lot.floor_at(LotPoint { x, y: 0., z }, 1, false).unwrap();
        let [x, z] = lot.world_xz([x, z]);
        crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
        // The script lets the tile stand on the objects of the floor.
        *OVERLAP_ANSWER.lock().unwrap() = (1, Vec::new());
        assert_eq!(pose_answer(tile, 0x10, [x, y, z]).0, 1);
        let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
        assert!(asked.iter().all(|pair| pair.1 != 0x880F_00E0_8440_4CD0));
    });
}

/// The stereo the scripts put on a lot plays its effect while they look.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_stereo_with_an_effect_finds_the_place_it_finds_without() {
    use crate::saved_native_reader::slot_links;
    // The OBJD of `StereoMediocre`.
    const STEREO: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 0x5C0,
    };
    with_p01(|package| {
        let stereo = installed(STEREO);
        let search = || {
            let mut query = request();
            (query.object, query.start) = (stereo, [953.1709, 10.972_595, 1687.2867]);
            (query.lot.facings, query.radius) = (0xff, 1e7);
            mounted::find(query, Some(package), |_, _| Ok(true)).map(|hit| hit.is_some())
        };
        assert_eq!(search(), Ok(true));
        let (effect, slot) = {
            let readers = READERS.lock().unwrap();
            let world = &readers.active.as_ref().unwrap().world;
            let mut objects = world.iter();
            let effect = objects
                .find(|o| o.spatial.effect && o.transform.is_some_and(|t| t.parent.is_none()));
            let state = world.get(world.handle_for_guid(stereo).unwrap()).unwrap();
            let slots = crate::slots::read_slot_resource(state.slot_resource.unwrap(), |bytes| {
                Ok(oh_formats::lot::parse_slot_table(bytes)?)
            });
            (effect.unwrap().guid, slots.unwrap().effects[0].name_hash)
        };
        assert_eq!(slot_links::attach_to_slot(effect, stereo, slot, 0, 0), 0);
        assert_eq!(search(), Ok(true));
    });
}

/// A Sim carries a puppy and looks for a place to put it down where both
/// stand, with the jig, the lot and the pose of a live run.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_carried_puppy_lets_the_saved_lot_answer_where_to_put_it_down() {
    use crate::saved_native_reader::{shape_for_flags, SavedSpatialShape};
    // The OBJD of `SocialJigTwoPersonPuppyKitten`.
    const JIG: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0x4800_0000,
        instance: 0x98_A935,
    };
    const PLACE: [f32; 3] = [1536.8223, 10.963_806, 1499.5385];
    with_p01(|package| {
        let jig = installed(JIG);
        let sim = as_sim(slot_holder(None), SavedSpatialShape::Human);
        // The age and species flags of the outfit of a puppy.
        let shape = shape_for_flags(Some(0x404)).unwrap();
        assert!(matches!(shape, SavedSpatialShape::Species(_)));
        let puppy = as_sim(model_request(MOVABLE_MODEL).object, shape);
        stand(sim, PLACE);
        // The hand it is shown in and the static frame of the carry slot.
        let slot = {
            let readers = READERS.lock().unwrap();
            let world = &readers.active.as_ref().unwrap().world;
            let saved = world.get(world.handle_for_guid(ACTIVE_SIM).unwrap());
            let table =
                crate::slots::read_slot_resource(saved.unwrap().slot_resource.unwrap(), |bytes| {
                    Ok(oh_formats::lot::parse_slot_table(bytes)?)
                });
            let matrix = table.unwrap().named_slot(CARRY).unwrap().matrix;
            let slot = matrix.map(|row| row[3]);
            for (row, still) in matrix.iter().zip(&moved(slot)) {
                assert!(row.iter().zip(still).all(|(a, b)| (a - b).abs() < 1e-5));
            }
            slot
        };
        hold(puppy, sim, false, [0.1, 1.2, 0.2], Some(slot));
        crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
        for allowed in [0, 1] {
            *OVERLAP_ANSWER.lock().unwrap() = (allowed, Vec::new());
            for accept in [true, false] {
                let mut query = request();
                (query.object, query.start, query.flags) = (jig, PLACE, 0x10);
                (query.lot.facings, query.radius) = (0xff, 1e7);
                let found = mounted::find(query, Some(package), |_, _| Ok(accept));
                let found = found.map(|hit| hit.is_some());
                assert_eq!(found, Ok(accept), "{allowed}");
            }
            let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
            // The jig is long enough for the wide sphere to reach the arms,
            // so the script hears about both and no body stays undecided.
            for held in [sim, puppy] {
                assert!(asked.iter().any(|pair| pair.1 == held), "{held:#x}");
            }
        }
    });
}

/// The active Sim of the P01 save.
const ACTIVE_SIM: u64 = 0x880F_00E0_8440_7590;
/// The slot a Sim carries things in.
const CARRY: u32 = 0x2688_AAC9;

/// Poses of a live run that a height check or a pool left open.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn saved_roofs_and_pools_answer_the_poses_of_a_live_run() {
    use crate::route_search::world_lot::{LotPoint, LotView};
    let key = |group, instance| Tgi {
        type_id: types::OBJD,
        group,
        instance,
    };
    with_p01(|package| {
        crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
        *OVERLAP_ANSWER.lock().unwrap() = (1, Vec::new());
        let small = installed(key(0x1800_0000, 0x98_9EF3));
        let jig = installed(key(0x4800_0000, 0x98_AAB9));
        for (object, lot, level, [x, z], angle, flags) in [
            (
                small,
                0xAE66_0050_4969_0A30,
                0,
                [5.5, 1.5],
                std::f32::consts::FRAC_PI_4,
                0x16,
            ),
            (
                small,
                0xAE66_0050_4969_0710,
                3,
                [11.5, 14.5],
                3.141_592_5,
                0x16,
            ),
            (
                jig,
                0xAE66_0050_4969_0870,
                0,
                [19.333_408, 28.200_947],
                -3.094_009_4,
                TURN,
            ),
        ] {
            let view = LotView::read(package, lot).unwrap();
            let y = view.floor_at(LotPoint { x, y: 0., z }, level, false);
            let [x, z] = view.world_xz([x, z]);
            let answer = turned_answer(object, flags, [x, y.unwrap(), z], angle);
            assert_eq!(answer.1, None, "{lot:016X}");
        }
    });
}

/// `pose_answer` with a turn about Y.
#[allow(unsafe_code)]
fn turned_answer(object: u64, flags: u32, at: [f32; 3], angle: f32) -> (i8, Option<String>) {
    use crate::saved_native_reader::{placement::REFUSED, placement_pqi};
    REFUSED.with(|refused| refused.borrow_mut().take());
    let (sin, cos) = (angle * 0.5).sin_cos();
    let rotation = [0., sin, 0., cos];
    let answer = unsafe {
        placement_pqi::test(
            object,
            flags,
            std::ptr::null(),
            at.as_ptr().cast(),
            rotation.as_ptr().cast(),
        )
    };
    (answer, REFUSED.with(|refused| refused.borrow_mut().take()))
}

/// The active Sim carries a child and looks for a place, as in a live run.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_active_sim_with_a_child_in_its_arms_finds_a_place() {
    const CHILD: u64 = 0x8B09_0051_4BB8_1540;
    const PLACE: [f32; 3] = [969.4273, 11.722_595, 1706.4951];
    with_p01(|package| {
        {
            let readers = READERS.lock().unwrap();
            let world = &readers.active.as_ref().unwrap().world;
            let child = world.get(world.handle_for_guid(CHILD).unwrap()).unwrap();
            let parent = child.transform.unwrap().parent.unwrap();
            assert_eq!((parent.guid, parent.slot_hash), (ACTIVE_SIM, CARRY));
        }
        crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
        *OVERLAP_ANSWER.lock().unwrap() = (1, Vec::new());
        assert_eq!(pose_answer(ACTIVE_SIM, 0, PLACE).1, None);
        for accept in [true, false] {
            let mut query = request();
            (query.object, query.start, query.flags) = (ACTIVE_SIM, PLACE, 0x14);
            (query.lot.facings, query.radius) = (0xff, 1e7);
            let found = mounted::find(query, Some(package), |_, _| Ok(accept));
            assert_eq!(found.map(|hit| hit.is_some()), Ok(accept));
        }
    });
}

/// An adult dog on a platform: the script puts a `DynamicSlot` on the lane
/// and tests it with the outline of the dog.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_dynamic_slot_is_answered_at_the_edge_of_every_saved_platform() {
    use crate::route_search::world_lot::{LotPoint, LotView};
    use crate::saved_native_reader::set_object_position;
    /// The object of the platform itself is not in the way.
    const RUN: u32 = 0x35_A240;
    // Two installed OBJDs carry the name `DynamicSlot`.
    let slots = [0x37F, 0xDF1].map(|instance| Tgi {
        type_id: types::OBJD,
        group: 0,
        instance,
    });
    with_p01(|package| {
        crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
        *OVERLAP_ANSWER.lock().unwrap() = (1, Vec::new());
        let slots = slots.map(installed);
        let mut lots: Vec<_> = package.entries().iter().map(|entry| entry.tgi).collect();
        lots.retain(|key| key.type_id == types::LDES);
        let mut turns = [[0; 2]; 4];
        let mut reached = Vec::new();
        for key in lots {
            let Some(lot) = LotView::read(package, key.instance) else {
                continue;
            };
            let [width, depth] = lot.dimensions().map(|v| v as i32);
            let platform = |tile: [i32; 2]| matches!(lot.foundation_kind(tile, 0), Ok(Some(5)));
            let edges = (1..width).flat_map(|x| (0..depth).map(move |z| [x, z]));
            let edges = edges.filter(|&[x, z]| platform([x, z]) != platform([x - 1, z]));
            for [x, z] in edges.take(4) {
                for x in [x as f32 - 0.5, x as f32 + 0.5] {
                    let z = z as f32 + 0.5;
                    let y = lot.floor_at(LotPoint { x, y: 0., z }, 0, false).unwrap();
                    let [x, z] = lot.world_xz([x, z]);
                    let spot = [x, y, z];
                    let mut answers = Vec::new();
                    // The options of the portal, those of a turn in place
                    // and those of a run onto a platform.
                    for (slot, flags) in slots
                        .into_iter()
                        .flat_map(|s| [0x2010, 0x10_2010, TURN, RUN].map(|flags| (s, flags)))
                    {
                        set_object_position(slot, spot);
                        assert!(script_contour(slot, spot, 0.25, true));
                        let before = unsupported_pqi();
                        let answer = pose_answer(slot, flags, spot);
                        assert_eq!(unsupported_pqi(), before, "{:016X} {spot:?}", key.instance);
                        answers.push(answer);
                        // The next one meets no trace of it.
                        set_object_position(slot, [0., 0., 0.]);
                    }
                    assert_eq!(answers[..4], answers[4..]);
                    // A sprinkler two metres away covers the spot, but it is
                    // on no tile under the slot.
                    set_object_position(slots[1], [spot[0] + 2., spot[1], spot[2]]);
                    assert!(script_contour(slots[1], spot, 3., false));
                    set_object_position(slots[0], spot);
                    assert!(script_contour(slots[0], spot, 0.25, true));
                    let beside = pose_answer(slots[0], TURN, spot);
                    if beside != answers[2] {
                        reached.push((key.instance, spot, beside));
                    }
                    for slot in slots {
                        let kind = |placement| {
                            oh_world::native_objects::DynamicFootprintKind::Discourage {
                                high_impassable: true,
                                placement,
                            }
                        };
                        crate::saved_native_reader::change_dynamic_footprint(
                            slot,
                            kind(true),
                            None,
                        );
                        set_object_position(slot, [0., 0., 0.]);
                    }
                    for (count, answer) in turns.iter_mut().zip(&answers) {
                        count[usize::from(answer.0 == 1)] += 1;
                    }
                }
            }
        }
        // Taken and free places for each of the options.
        assert_eq!(turns, [[95, 41], [95, 41], [18, 118], [18, 118]]);
        assert!(reached.is_empty(), "{reached:?}");
    });
}

/// `AllowIntersectionWithPlatformWalls` leaves the object of a platform out,
/// so a slot in the middle of its routing areas is free.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_platform_object_is_left_out_with_its_option() {
    use crate::route_search::world_lot::{LotPoint, LotView};
    use crate::saved_native_reader::set_object_position;
    const RUNS: [u32; 2] = [0x25_A240, 0x35_A240];
    let slot = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 0x37F,
    };
    with_p01(|package| {
        crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
        // Scripts allow no overlap unless they say otherwise.
        *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
        let slot = installed(slot);
        let number = crate::resources::guid_by_name(Some("PlatformHelper"));
        let mut platforms = 0;
        let mut spots = Vec::new();
        {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            for object in reader.world.iter() {
                let Some(key) = object.catalog else { continue };
                if (key.type_id, key.group, key.instance) != (types::OBJD, 0, number) {
                    continue;
                }
                platforms += 1;
                let Some(ObjectFootprint::Saved(saved)) = reader.footprints.get(&object.guid)
                else {
                    continue;
                };
                let lot = reader
                    .locations
                    .get(&object.guid)
                    .map_or(object.group, |p| p.lot);
                let level = object.location.unwrap().level;
                let routing = reader.routing.as_ref().unwrap();
                let areas = routing.generated_areas(lot, object.guid, level, &saved.states[0]);
                for (points, _) in areas.unwrap() {
                    let middle = |axis: usize| {
                        points.iter().map(|point| point[axis]).sum::<f32>() / points.len() as f32
                    };
                    spots.push((lot, level, [middle(0), middle(1)]));
                }
            }
        }
        let mut counts = [[0; 2]; 2];
        for &(lot, level, [x, z]) in &spots {
            let lot = LotView::read(package, lot).unwrap();
            let y = lot
                .floor_at(LotPoint { x, y: 0., z }, level, false)
                .unwrap();
            let [wx, wz] = lot.world_xz([x, z]);
            let spot = [wx, y, wz];
            let answers = RUNS.map(|flags| {
                set_object_position(slot, spot);
                assert!(script_contour(slot, spot, 0.1, true));
                let answer = pose_answer(slot, flags, spot);
                set_object_position(slot, [0.; 3]);
                answer
            });
            for (count, answer) in counts.iter_mut().zip(answers) {
                count[usize::from(answer.0 == 1)] += 1;
            }
        }
        assert_eq!(
            (platforms, spots.len(), counts),
            (27, 736, [[736, 0], [445, 291]])
        );
    });
}

/// Creates an installed scripted object with the model, slots and areas of
/// its catalog entry.
pub(super) fn installed(catalog: Tgi) -> u64 {
    use crate::saved_native_reader::{
        add_object_to_managers, map_tag, publish_object, scene_entry, stage_catalog_object,
        DETACHED_POSITION, INITIAL_MODEL_BOUNDS,
    };
    let read = |key| {
        crate::object_factory::catalog_resource(key)
            .unwrap()
            .unwrap()
    };
    let link = oh_formats::objd::parse(&read(catalog)).unwrap().model_link;
    let parts = crate::object_factory::catalog_parts(&read(link.unwrap()), true, false, None);
    let (model, receivers, animation) = parts.unwrap();
    let object = stage_catalog_object(catalog, model, animation).unwrap();
    scene_entry::configure(object, receivers).unwrap();
    assert!(publish_object(object));
    let managed = add_object_to_managers(object.guid, 0, DETACHED_POSITION, [0., 0., 1.]);
    assert_eq!(managed, 1);
    let size = map_tag::measured_box(object.guid).unwrap();
    assert_ne!(size, INITIAL_MODEL_BOUNDS);
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let component = reader.components.entry(object.guid).or_default();
    component.script_class = Some("Script".into());
    object.guid
}

/// Mounts the save in `OPENHOOD_BOOT_SAVE` with its routing grid.
pub(in crate::saved_native_reader) fn with_p01(run: impl FnOnce(&Arc<Package>)) {
    let path = std::env::var_os("OPENHOOD_BOOT_SAVE").expect("missing save slot");
    with_save(std::path::Path::new(&path), run);
}

/// Loads the world of a save slot, without its managed objects.
pub(in crate::saved_native_reader) fn with_save(
    path: &std::path::Path,
    run: impl FnOnce(&Arc<Package>),
) {
    extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
        std::ptr::null_mut()
    }
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::resources::oh_xml_enable(Some(no_xml));
    let slot = crate::save_slot::IndexedSaveSlot::open(path).unwrap();
    let bytes = slot.active_world_objects().unwrap();
    let graph = oh_formats::save_objects::parse(&bytes).unwrap();
    let saved = crate::saved_world_objects::parse(slot.active_world(), &graph).unwrap();
    let identity = crate::world_name::for_save(&slot).ok();
    let package = slot.active_world_package();
    let _mount = mount_saved_world(package.clone(), identity, None).unwrap();
    let staged = crate::save_handles::stage_native_world(saved, &slot, &graph).unwrap();
    staged
        .reader
        .initialize_grid(slot.active_world(), identity)
        .unwrap();
    run(&package);
}

/// A Sim on a bone stands at the static frame of the link, wherever the
/// animated bone shows it.
#[test]
fn a_sim_on_a_bone_counts_at_the_static_frame() {
    const HERE: [f32; 3] = [0., 0.4, 0.];
    const AWAY: [f32; 3] = [20., 0.4, 0.];
    for (frame, record, answer) in [(AWAY, HERE, false), (HERE, AWAY, true)] {
        with_lot_scene(FRAME, false, &Scene::default(), |_| {
            let jig = jig(FREE_MODEL);
            let holder = slot_holder(None);
            stand(holder, FREE_SPOT);
            hold(small_dog(), holder, true, frame, Some(record));
            assert_eq!(beside_sims(jig), Some(answer), "{frame:?} {record:?}");
        });
    }
}

/// Two placements of live runs beside a Sim. A horse turned on the lot while
/// a Sim walked past on the street, and a Sim with a toddler on the arm
/// looked for a place to put it down.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_passer_by_and_a_carried_toddler_leave_the_places_of_live_runs_answered() {
    use crate::route_search::world_lot::{LotPoint, LotView};
    use crate::saved_native_reader::{detach_from_parent, set_object_position, slot_links};
    const WALKER: u64 = 0x8B09_0051_4BB8_3920;
    const TODDLER: u64 = 0x8B09_0051_4BB8_1540;
    let jig = |group, instance| {
        installed(Tgi {
            type_id: types::OBJD,
            group,
            instance,
        })
    };
    with_p01(|package| {
        crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
        *OVERLAP_ANSWER.lock().unwrap() = (1, Vec::new());
        set_object_position(WALKER, [1275.6963, 11.022_955, 1530.053]);
        let turn = 2. * (-0.623_717_25_f32).atan2(0.781_650_07);
        let place = [1274.5896, 11.027_879, 1529.0436];
        turned_answer(jig(0x4800_0000, 0x98_AAB9), 0x5_A240, place, turn);
        let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
        assert!(asked.iter().any(|pair| pair.1 == WALKER));
        assert_eq!(unsupported_pqi(), None);

        set_object_position(ACTIVE_SIM, [1446.9912, 11.059_647, 1731.1786]);
        detach_from_parent(TODDLER);
        let held = slot_links::attach_to_slot(TODDLER, ACTIVE_SIM, 0x2688_AAC9, 1, 0);
        assert_eq!(held, 0);
        let lot = LotView::read(package, 0xAE66_0050_4969_0820).unwrap();
        let [a, b] = [[0., 0.], [1., 0.]].map(|point| lot.world_xz(point));
        let heading = (a[1] - b[1]).atan2(b[0] - a[0]);
        for instance in [0x86A, 0x120F, 0x98_99D5] {
            let jig = jig(0, instance);
            for ([x, z], angle) in [
                ([14.5, 11.5], 0.),
                ([14.5, 8.5], 4.712_389),
                ([11.5, 9.5], std::f32::consts::FRAC_PI_2),
            ] {
                let y = lot.floor_at(LotPoint { x, y: 0., z }, 1, false).unwrap();
                let [x, z] = lot.world_xz([x, z]);
                turned_answer(jig, 0x16, [x, y, z], angle + heading);
                assert_eq!(unsupported_pqi(), None, "{instance:X} {x} {z}");
            }
        }
    });
}

/// A horse of Appaloosa Plains that wants to turn on a slope of its lot. The
/// script asks for the reason, and that is the uneven floor.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with Appaloosa Plains"]
fn a_horse_on_a_slope_of_appaloosa_plains_hears_about_the_floor() {
    use crate::route_search::world_lot::{LotPoint, LotView};
    const PLOT: u64 = 0x08F3_003C_EC42_7690;
    const LOCAL: [f32; 2] = [13.657_209, 38.092_27];
    const ANGLE: f32 = -0.392_677_93;
    // What the script allows a turning animal, with slopes and leaving the lot.
    const TURN: u32 = 0x25_A240;
    extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
        std::ptr::null_mut()
    }
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::resources::oh_xml_enable(Some(no_xml));
    let game = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
    let world = "EP5/GameData/Shared/NonPackaged/Worlds/AppaloosaPlains.world";
    let package = Arc::new(Package::open(game.join(world)).unwrap());
    let _world = mount_saved_world(package.clone(), None, None).unwrap();
    let mut routing =
        crate::saved_world_routing::SavedWorldRouting::shoreline_fixture_on(0).unwrap();
    routing.lots.clear();
    let plot = package
        .entries()
        .iter()
        .find(|e| e.tgi.type_id == types::LOT_LOCATION && e.tgi.instance == PLOT);
    routing
        .add_lot(&package.read(plot.unwrap()).unwrap())
        .unwrap();
    let _mount = SavedNativeReader::mount(
        NativeObjects::from_saved(vec![]).unwrap(),
        [],
        vec![],
        2,
        vec![],
        Default::default(),
        Some(routing),
    )
    .unwrap();
    // The OBJD of `horseRouteDestinationJig`.
    let jig = installed(Tgi {
        type_id: types::OBJD,
        group: 0x4800_0000,
        instance: 0x98_ABE8,
    });
    let lot = LotView::read(&package, PLOT).unwrap();
    assert_eq!(lot.flat_sector([13, 36], 0, 1), Ok(false));
    let [a, b] = [[0., 0.], [1., 0.]].map(|point| lot.world_xz(point));
    let heading = (a[1] - b[1]).atan2(b[0] - a[0]);
    let [x, z] = LOCAL;
    let y = lot.floor_at(LotPoint { x, y: 0., z }, 0, false).unwrap();
    let [x, z] = lot.world_xz(LOCAL);
    let answer = flagged_answer(jig, TURN, [x, y, z], ANGLE + heading);
    assert_eq!(answer, (0, Some(vec![0x3f]), Some(vec![0])));
}

/// A horse of the Render Farm in Appaloosa Plains wants to graze or to dig.
/// Grass is painted on four tiles of the lot and stacked hay bales stand on
/// them, so no search on grass finds a place. The bales left out, a jig fits
/// on each of the four: the lot is turned, and the centre of a tile must not
/// be judged by the paint of a sector beside it.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with Appaloosa Plains"]
fn only_the_hay_bales_keep_a_horse_of_appaloosa_plains_from_the_grass() {
    use crate::{route_search::world_lot::LotView, save_handles::new_game};
    const PLOT: u64 = 0x08F3_003C_E42A_A5C0;
    const BALES: u64 = 0x2859_003D_3718_6760;
    // LocatorMustBeOnGrass, with PreferEmptyTiles and Routable of the scripts.
    const ON_GRASS: u32 = 0x800;
    const ASKED: u32 = ON_GRASS | 0x14;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::resources::configure_for_tests().unwrap();
    let game = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
    let world = "EP5/GameData/Shared/NonPackaged/Worlds/AppaloosaPlains.world";
    let package = Arc::new(Package::open(game.join(world)).unwrap());
    let name = "AppaloosaPlains";
    let key = crate::save_slot::SAVE_OBJECTS_KEY;
    let entry = package.entries().iter().find(|e| e.tgi == key).unwrap();
    let bytes = package.read(entry).unwrap();
    let graph = oh_formats::save_objects::parse(&bytes).unwrap();
    let placed = new_game::stage(&package, Some(name), &graph).unwrap();
    let identity = Some(crate::world_name::for_world(&package, name).unwrap());
    let _mount = mount_saved_world(package.clone(), identity, None).unwrap();
    placed.reader.initialize_grid(&package, identity).unwrap();
    placed.reader.shape_decks();
    // The Sims of the world file have no body yet.
    let sims: Vec<u64> = {
        let readers = READERS.lock().unwrap();
        let objects = readers.active.as_ref().unwrap().world.iter();
        objects.filter(|o| o.spatial.sim).map(|o| o.guid).collect()
    };
    let lot = LotView::read(&package, PLOT).unwrap();
    let find = |object, flags, start, radius, bales: bool| {
        let mut query = request();
        (query.object, query.flags, query.start) = (object, flags, start);
        (query.direction, query.initial, query.radius) = (-1, 0, radius);
        (query.lot.facings, query.lot.ignored) = (255, sims.clone());
        if !bales {
            query.lot.ignored.push(BALES);
        }
        mounted::find(query, Some(&package), |_, _| Ok(true)).unwrap()
    };
    // `horseGrazeJig` and `SocialJigOnePerson`, which the digging horse uses.
    for (group, instance) in [(0x4800_0000, 0x98_AFCC), (0, 0x41A)] {
        let jig = installed(Tgi {
            type_id: types::OBJD,
            group,
            instance,
        });
        let start = [656.2082, 77.016_43, 450.854];
        assert_eq!(find(jig, ASKED, start, 1e7, true), None);
        if group != 0 {
            continue;
        }
        for tile in [[35., 4.], [36., 4.], [35., 5.], [36., 5.]] {
            // The corner of no other tile is so near.
            let [x, z] = lot.world_xz(tile.map(|v: f32| v + 0.25));
            let found = find(jig, ON_GRASS, [x, 77.016_45, z], 0.5, false);
            let [x, z] = lot.world_xz(tile.map(|v: f32| v + 0.5));
            let ([a, _, b], _) = found.unwrap_or_else(|| panic!("{tile:?}"));
            assert!((a - x).hypot(b - z) < 0.01, "{tile:?} {a} {b}");
        }
    }
}
