//! MustHaveLineOfSightToCenter (`0x1`) of the lot search.

use super::*;
use crate::route_search::height::foundation::TEST_KINDS;
use std::collections::BTreeSet;

const IN_SIGHT: u32 = 1;

/// A wall graph of the room walls with these edges.
fn room_walls(walls: &[[(f32, f32, i32); 2]]) -> (Tgi, Vec<u8>) {
    let mut graph = words(&[1, 0, 7, 5, 0, 0, 0, 2 * walls.len() as u32]);
    for (id, (x, z, floor)) in walls.iter().flatten().enumerate() {
        graph.extend(words(&[id as u32, x.to_bits(), z.to_bits(), *floor as u32]));
    }
    graph.extend(words(&[1, 0, walls.len() as u32]));
    for id in 0..walls.len() as u32 {
        graph.extend(words(&[id, 2 * id, 0, 2 * id + 1, 0]));
    }
    let key = Tgi {
        type_id: types::LOT_WALL,
        group: 0x002e_7b1c,
        instance: LOT,
    };
    (key, graph)
}

fn walled(walls: &[[(f32, f32, i32); 2]]) -> Scene<'static> {
    Scene {
        replaced: vec![room_walls(walls)],
        ..Scene::default()
    }
}

/// The points a search offers, in its order.
fn offers(package: &Package, query: mounted::Request) -> Vec<[f32; 3]> {
    let mut points = Vec::new();
    let answer = mounted::find(query, Some(package), |point, _| {
        points.push(point);
        Ok(false)
    });
    assert_eq!(answer, Ok(None));
    points
}

#[test]
fn a_candidate_behind_a_wall_of_the_start_level_is_out_of_sight() {
    // The product of the fixture's foundation is a fountain.
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(41, 5));
    let walls = [
        // Up to its far end this wall hides what lies behind it.
        [(2., 0., 0), (2., 2., 0)],
        // Walls of another level hide nothing.
        [(1., 0., 1), (1., 4., 1)],
        // The level of the first end decides.
        [(4., 4., 1), (4., 0., 0)],
    ];
    with_lot_scene([0., 5., 0., 0.], false, &walled(&walls), |package| {
        let model = model_request(FREE_MODEL);
        let search = |start, flags| {
            let query = mounted::Request {
                start,
                flags,
                radius: f32::MAX,
                lot: mounted::LotOptions {
                    facings: 1,
                    ..Default::default()
                },
                ..model
            };
            let points = offers(package, query);
            let tiles = points.iter().map(|[x, _, z]| [*x as i32, *z as i32]);
            tiles.collect::<BTreeSet<_>>()
        };
        for start in [[1.5, 5., 1.5], [1.875, 5., 1.5]] {
            let all = search(start, 0);
            assert!(all.contains(&[2, 3]) && all.contains(&[3, 1]));
            // The line starts at the exact point, not at the tile centre.
            // Meeting the end of a wall counts as crossing it.
            let seen = |&[x, z]: &[i32; 2]| {
                let [x, z] = [x as f32 + 0.5, z as f32 + 0.5];
                let at = start[2] + (2. - start[0]) * (z - start[2]) / (x - start[0]);
                x < 2. || at > 2.
            };
            let visible = all.iter().copied().filter(seen).collect::<BTreeSet<_>>();
            assert_eq!(visible.contains(&[2, 3]), start[0] == 1.5);
            assert_eq!(search(start, IN_SIGHT), visible, "{start:?}");
        }
        // From beside the wall's line a wall ahead hides nothing behind it.
        let on_the_line = search([2., 5., 3.5], IN_SIGHT);
        assert_eq!(on_the_line, search([2., 5., 3.5], 0));
    });
}

#[test]
fn a_lot_without_the_wall_graph_refuses_only_the_sight_test() {
    with_lot(|package| {
        let mut query = request();
        query.flags |= IN_SIGHT;
        refused_steps();
        let answer = mounted::find(query, Some(package), |_, _| Ok(true));
        assert_eq!(answer, Err(Unsupported));
        let step = crate::saved_native_reader::placement::Step::LotSight;
        assert_eq!(refused_steps(), [step]);
        assert!(mounted::find(request(), Some(package), |_, _| Ok(true)).is_ok());
    });
}

#[test]
fn the_world_walk_ignores_sight_and_a_crossed_lot_looks_from_the_crossing() {
    let walls = [[(1., 0., 0), (1., 4., 0)]];
    with_lot_scene([6., 1., 8., 0.], false, &walled(&walls), |package| {
        let search = |world_only, flags| {
            let mut query = request();
            query.start = [5.75, 20., 9.25];
            query.flags = flags;
            query.radius = 2.;
            query.world_only = world_only;
            offers(package, query)
        };
        let world = search(true, 0);
        assert_eq!(search(true, IN_SIGHT), world);
        let on_lot = |points: Vec<[f32; 3]>| {
            let mut xs = points
                .into_iter()
                .filter(|p| p[0].fract() == 0.5)
                .map(|p| p[0])
                .collect::<Vec<_>>();
            xs.sort_unstable_by(f32::total_cmp);
            xs.dedup();
            xs
        };
        assert!(on_lot(search(false, 0)).contains(&7.5));
        // The walk enters at 0.75 m, on the near side of the wall.
        assert_eq!(on_lot(search(false, IN_SIGHT)), [6.5]);
    });
}

#[test]
fn the_first_direction_of_the_script_starts_the_rings_on_a_lot() {
    with_lot(|package| {
        let second = |initial| {
            let mut query = model_request(FREE_MODEL);
            (query.initial, query.radius) = (initial, 1.);
            // The corners of the tiles are measured from the start point.
            query.start = [1., 5., 2.];
            let points = offers(package, query);
            assert_eq!(points[0], [1.5, 5., 2.5]);
            [points[1][0], points[1][2]]
        };
        assert_eq!(second(-1), second(0));
        assert_eq!(second(0), [2.5, 2.5]);
        assert_eq!(second(2), [1.5, 1.5]);
        assert_eq!(second(4), [0.5, 2.5]);
        assert_eq!(second(6), [1.5, 3.5]);
        // Only the last three bits count.
        assert_eq!(second(12), second(4));
    });
}
