//! Lot placement below ground: a basement on tiles x 0..=2 (room 5) and a
//! pool on tiles (4, 1) and (4, 2) of the standard fixture. The rest of the
//! level is solid earth.

use super::*;
use crate::route_search::height::foundation::TEST_KINDS;
use crate::saved_native_reader::placement::Step;
use oh_formats::lot::{floors, rooms};

const POOL: i32 = 42;

fn scene() -> Scene<'static> {
    Scene {
        basement: true,
        physics: true,
        ..Scene::default()
    }
}

fn dug([x, _]: [i32; 2]) -> bool {
    x < 3
}

fn pool([x, z]: [i32; 2]) -> bool {
    x == 4 && (1..=2).contains(&z)
}

/// Adds level -1, three metres below the ground, to the lot's grids.
pub(super) fn dig(base: Package) -> Package {
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(POOL, 3));
    let tiles = || (0..6).flat_map(|x| (0..4).map(move |z| [x, z]));
    let vertices = || (0..7).flat_map(|x| (0..5).map(move |z| [x, z]));
    let mut resources = Vec::new();
    let mut heights = words(&[1, 7, 5, 2]);
    heights.extend((-3_f32).to_le_bytes().repeat(35));
    heights.extend([0; 35 * 4]);
    resources.push((floors::height_grid_key(LOT), heights));
    let mut mask = words(&[1, 6, 4, 2]);
    mask.extend(tiles().map(|t| if dug(t) || pool(t) { 15 } else { 0 }));
    mask.extend(tiles().map(|t| if pool(t) { 0 } else { 15 }));
    resources.push((floors::floor_mask_key(LOT), mask));
    let mut below = words(&[1, 6, 4, 1]);
    below.extend(tiles().map(|t| if dug(t) { 15 } else { 0 }));
    resources.push((floors::basement_mask_key(LOT), below));
    let mut patterns = words(&[1, 7, 5, 2]);
    for tile in vertices() {
        let finish = if dug(tile) || pool(tile) { 3_u16 } else { 0 };
        patterns.extend(finish.to_le_bytes().repeat(4));
    }
    patterns.extend([0; 35 * 8]);
    resources.push((floors::floor_pattern_key(LOT), patterns));
    let mut deck = words(&[1, 6, 4, 2]);
    for tile in tiles() {
        deck.extend(words(&[if pool(tile) { POOL as u32 } else { u32::MAX }; 4]));
    }
    deck.extend([0xff; 24 * 16]);
    resources.push((floors::deck_foundation_key(LOT), deck));
    for kind in [0, 2, 3] {
        let mut grid = words(&[1, 6, 4, 2]);
        for tile in tiles() {
            grid.extend((if dug(tile) { 5_i16 } else { 0 }).to_le_bytes().repeat(4));
        }
        grid.extend([0; 24 * 8]);
        resources.push((rooms::definition_key(LOT, kind), grid));
    }
    let ldes = Tgi {
        type_id: types::LDES,
        group: 0,
        instance: LOT,
    };
    let read = |key| base.read(base.entries().iter().find(|e| e.tgi == key).unwrap());
    let mut description = read(ldes).unwrap().into_owned();
    // The lowest level follows the frame and the dimensions.
    description[62..66].copy_from_slice(&(-1_i32).to_le_bytes());
    resources.push((ldes, description));
    replace(base, None, resources)
}

/// Every tile the search offers with the height of its answer.
fn offered(
    package: &Package,
    object: u64,
    start: [f32; 3],
    flags: u32,
) -> Result<Vec<([i32; 2], f32)>, Vec<Step>> {
    let mut query = request();
    (query.object, query.start, query.flags) = (object, start, flags);
    query.lot.facings = 255;
    query.radius = f32::MAX;
    refused_steps();
    let mut points = std::collections::BTreeMap::new();
    let answer = mounted::find(query, Some(package), |[x, y, z], _| {
        if (0. ..6.).contains(&x) && (0. ..4.).contains(&z) {
            points.insert([x as i32, z as i32], y);
        }
        Ok(false)
    });
    // The validator rejects everything, so an answer cannot be found.
    let refused = refused_steps();
    match answer {
        Ok(None) => Ok(points.into_iter().collect()),
        _ => Err(refused),
    }
}

fn expected(level: impl Fn([i32; 2]) -> Option<f32>) -> Vec<([i32; 2], f32)> {
    (0..6)
        .flat_map(|x| (0..4).map(move |z| [x, z]))
        .filter_map(|tile| Some((tile, level(tile)?)))
        .collect()
}

const STAY_IN_ROOM: u32 = 2;
const EMPTY: u32 = 4;
const ROUTABLE: u32 = 0x10;

#[test]
fn a_search_in_a_basement_offers_the_free_tiles_of_its_room_and_level() {
    for furniture_level in [0, -1] {
        let scene = Scene {
            furniture_level,
            ..scene()
        };
        with_lot_scene([0., 5., 0., 0.], false, &scene, |package| {
            human_sims();
            furnish(&[(3, 0)]);
            let model = model_request(MOVABLE_MODEL).object;
            // The diagonal wall across (2, 1) stands on the ground floor,
            // the routing shape on (1, 1) in the basement.
            let free = |[x, z]: [i32; 2]| {
                dug([x, z]) && [x, z] != [1, 1] && ([x, z] != [1, 0] || furniture_level == 0)
            };
            for object in [model, 7] {
                let flags = STAY_IN_ROOM | EMPTY | ROUTABLE;
                assert_eq!(
                    offered(package, object, [0.5, 2., 2.5], flags),
                    Ok(expected(|t| free(t).then_some(2.))),
                    "object {object:X}, furniture on {furniture_level}"
                );
            }
        });
    }
}

#[test]
fn a_sim_search_that_leaves_the_room_keeps_to_basement_floors() {
    with_lot_scene([0., 5., 0., 0.], false, &scene(), |package| {
        human_sims();
        assert_eq!(
            offered(package, 7, [0.5, 2., 2.5], EMPTY | ROUTABLE),
            Ok(expected(|t| (dug(t) && t != [1, 1]).then_some(2.)))
        );
    });
}

#[test]
fn a_search_from_a_pool_takes_the_ground_where_the_level_below_has_no_floor() {
    with_lot_scene([0., 5., 0., 0.], false, &scene(), |package| {
        human_sims();
        let start = [4.5, 2., 1.5];
        let height = |t| if dug(t) { 2. } else { 5. };
        assert_eq!(
            offered(package, 7, start, 0),
            Ok(expected(|t| (!pool(t)).then_some(height(t))))
        );
        // StayInRoom keeps every candidate on the starting level.
        assert_eq!(offered(package, 7, start, STAY_IN_ROOM), Ok(vec![]));
        let model = model_request(MOVABLE_MODEL).object;
        assert_eq!(
            offered(package, model, start, 0),
            Ok(expected(|t| Some(if pool(t) { 2. } else { height(t) })))
        );
    });
}

#[test]
fn a_supplied_pose_below_ground_needs_a_basement_floor() {
    use crate::{footprints::FootprintState, saved_native_reader::footprints::ObjectFootprint};
    use oh_formats::footprint::{Area, Footprint, AREA_ENABLED};
    with_lot_scene([0., 5., 0., 0.], false, &scene(), |_| {
        human_sims();
        let jig = jig_request();
        flat_jig(jig);
        for object in [7, jig] {
            // Earth, then the pool: neither carries a floor.
            assert_eq!(routable_answer(object, [3.5, 2., 0.5]).0, 0);
            assert_eq!(routable_answer(object, [4.5, 2., 1.5]).0, 0);
            assert_eq!(unsupported_pqi(), None);
        }
        assert_eq!(routable_answer(7, [0.5, 2., 2.5]), (1, None));
        // The jig wants open air over outdoor ground.
        assert_eq!(routable_answer(jig, [0.5, 2., 2.5]), (0, None));
        let indoors = Footprint {
            version: 6,
            areas: vec![Area {
                name: 0xA3,
                priority: 0,
                flags: 1 | AREA_ENABLED,
                intersection: 8,
                surface_type: 3,
                extra_mask: None,
                surface_attributes: 1,
                level_offset: 0,
                height: None,
                bounds: [-0.4, -0.4, 0.4, 0.4],
                points: vec![[-0.4, -0.4], [0.4, -0.4], [0.4, 0.4], [-0.4, 0.4]],
            }],
            slots: vec![],
        };
        let state = FootprintState::created([None; 2], [Some(&indoors), None]).unwrap();
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .footprints
            .insert(jig, ObjectFootprint::Loaded(state));
        assert_eq!(routable_answer(jig, [0.5, 2., 2.5]), (1, None));
        // The outline crosses the basement wall into the earth.
        assert_eq!(routable_answer(jig, [2.8, 2., 2.5]), (0, None));
        assert_eq!(unsupported_pqi(), None);
    });
}

/// Adds one roof piece of `level` over the corners (2.9, 1.1) and (3.9, 2.9).
/// The half-metre eaves reach the tile centres at x = 2.5.
fn roofed(base: &Package, level: u32) -> Package {
    let mut writer = PackageWriter::new();
    for entry in base.entries() {
        writer
            .add(entry.tgi, &base.read(entry).unwrap(), false)
            .unwrap();
    }
    for (key, bytes) in roof(level, 0.25) {
        writer.add(key, &bytes, false).unwrap();
    }
    Package::from_bytes(writer.finish().unwrap()).unwrap()
}

/// The resources of that piece with this slope.
pub(super) fn roof(level: u32, slope: f32) -> Vec<(Tgi, Vec<u8>)> {
    let key = |type_id| Tgi {
        type_id,
        group: 0,
        instance: LOT,
    };
    let mut keys = vec![3, 0, 0];
    keys.extend(words(&[1, types::ROOF_STYLE, 0, LOT as u32, 0]));
    keys.extend(2_u16.to_le_bytes());
    let style = words(&[2, 24, 0, 5, 0, 0, slope.to_bits(), 0]);
    let mut roof = words(&[5, 0, slope.to_bits(), 0, 0]);
    roof.push(1);
    let [x, z, u, v] = [2.9_f32, 1.1, 3.9, 2.9].map(f32::to_bits);
    roof.extend(words(&[1, 10, x, z, level, u, v, level]));
    roof.extend(2_u16.to_le_bytes());
    roof.extend(0.5_f32.to_le_bytes());
    vec![
        (key(types::LOT_KEYS), keys),
        (key(types::ROOF_STYLE), style),
        (key(types::LOT_ROOF), roof),
    ]
}

#[test]
fn a_roof_of_the_same_level_covers_its_tiles_and_eaves() {
    with_lot_scene([0., 5., 0., 0.], false, &scene(), |package| {
        let model = model_request(MOVABLE_MODEL).object;
        let search = |level, start| offered(&roofed(package, level), model, start, 0);
        let (ground, below) = ([0.5, 5., 2.5], [0.5, 2., 2.5]);
        let under = |[x, z]: [i32; 2]| (2..4).contains(&x) && (1..3).contains(&z);
        // The wall diagonal crosses (2, 1).
        let open = |t: [i32; 2]| (t != [2, 1]).then_some(5.);
        assert_eq!(search(1, ground), Ok(expected(open)));
        assert_eq!(
            search(0, ground),
            Ok(expected(|t| open(t).filter(|_| !under(t))))
        );
        // AllowPlacementInRoofs drops the test.
        let covered = roofed(package, 0);
        assert_eq!(offered(&covered, model, ground, 0x20), Ok(expected(open)));
        // The storey under the roof keeps its tiles.
        assert_eq!(search(0, below), Ok(expected(|_| Some(2.))));
    });
}

/// The standard fixture with a foundation of `kind` on the pool tiles of the
/// ground floor, under a floor pattern when `finish` is not zero.
fn raised_pool(kind: u32, finish: u16) -> Scene<'static> {
    const RAISED: i32 = 43;
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(RAISED, kind));
    let mut patterns = words(&[1, 7, 5, 1]);
    for tile in (0..7).flat_map(|x| (0..5).map(move |z| [x, z])) {
        let finish = if pool(tile) { finish } else { 0 };
        patterns.extend(finish.to_le_bytes().repeat(4));
    }
    let mut deck = words(&[1, 6, 4, 1]);
    for tile in (0..6).flat_map(|x| (0..4).map(move |z| [x, z])) {
        deck.extend(words(
            &[if pool(tile) { RAISED as u32 } else { u32::MAX }; 4],
        ));
    }
    Scene {
        replaced: vec![
            (floors::floor_pattern_key(LOT), patterns),
            (floors::deck_foundation_key(LOT), deck),
        ],
        ..Scene::default()
    }
}

#[test]
fn a_pool_bottom_on_the_ground_floor_is_no_floor_for_a_sim() {
    for kind in [3, 6] {
        let scene = raised_pool(kind, 3);
        with_lot_scene([0., 5., 0., 0.], false, &scene, |package| {
            human_sims();
            assert_eq!(plain_answer(7, [4.5, 5., 1.5]), (0, None), "kind {kind}");
            assert_eq!(
                offered(package, 7, [0.5, 5., 2.5], 0)
                    .map(|tiles| tiles.into_iter().filter(|&(tile, _)| pool(tile)).count()),
                Ok(0),
                "kind {kind}"
            );
        });
        // Without a pattern the sectors are terrain.
        with_lot_scene([0., 5., 0., 0.], false, &raised_pool(kind, 0), |_| {
            human_sims();
            assert_eq!(plain_answer(7, [4.5, 5., 1.5]), (1, None), "kind {kind}");
        });
    }
}

#[test]
fn a_sim_outline_must_not_reach_over_a_pool_edge() {
    // A pool on the ground floor, then one whose water lies a storey down.
    for scene in [raised_pool(3, 3), scene()] {
        with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
            human_sims();
            // The octagon reaches 0.25 m from its centre on tile (3, 1).
            assert_eq!(plain_answer(7, [3.7, 5., 1.5]), (1, None));
            assert_eq!(plain_answer(7, [3.9, 5., 1.5]), (0, None));
        });
    }
}
