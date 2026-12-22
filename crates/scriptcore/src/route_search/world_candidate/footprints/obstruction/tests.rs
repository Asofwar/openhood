use crate::route_search::{
    geometry::tests::Fixture, world::SavedSearchWorld, world_lot::tests::lot_package,
};
use oh_world::native_objects::NativeObjects;

const SQUARE: [[f32; 2]; 4] = [[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]];
const HERE: [f32; 3] = [0.5, 5., 0.5];

fn check(lot: Fixture, test: impl FnOnce(&mut SavedSearchWorld<'_>)) {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    world.portals = vec![(0x77, lot.lot())].into();
    test(&mut world);
}

#[test]
fn changing_the_profile_accumulates_crossings_once_per_path() {
    use crate::route_search::planner::path::{PathNode, RoutingPath};
    let mut lot = Fixture::on_floor(0);
    let sim = lot.outlined_shape(20, &SQUARE);
    let shape = lot.outlined_shape(1, &SQUARE);
    let skip = lot.outlined_shape(9, &SQUARE);
    lot.leaf(0, &[sim, shape, skip].map(|id| (id, u64::MAX)));
    check(lot, |world| {
        let mut path = RoutingPath {
            nodes: vec![
                PathNode {
                    point: [0., 5., 0.5, 0.],
                    direction: [1., 0., 0., 1.],
                    length: 1.,
                    ..Default::default()
                };
                2
            ],
            profile_obstacles: vec![33],
            ..Default::default()
        };
        let crossed = world.profile_obstacles(&path, 0x101).unwrap();
        assert_eq!(crossed, [33, 102]);
        path.profile_obstacles = crossed;
        assert_eq!(world.profile_obstacles(&path, 0x101).unwrap(), [33, 102]);
    });
}

#[test]
fn point_query_filters_both_owner_types_and_distinguishes_an_empty_lot_from_outside() {
    let mut lot = Fixture::on_floor(0);
    let other = lot.outlined_shape(9, &SQUARE);
    let object = lot.outlined_shape(1, &SQUARE);
    let sim = lot.outlined_shape(20, &SQUARE);
    lot.leaf(0, &[sim, object, other].map(|id| (id, u64::MAX)));
    check(lot, |world| {
        assert_eq!(world.lot_obstruction(HERE, 0, 0), Ok(Some(102)));
        world.filter.end_turn_ignored = vec![103];
        assert_eq!(world.lot_obstruction(HERE, 102, 0), Ok(Some(103)));
        world.filter.ignored = vec![103];
        assert_eq!(world.lot_obstruction(HERE, 102, 0), Ok(Some(0)));
        assert_eq!(world.lot_obstruction([20., 5., 0.5], 0, 0), Ok(None));
    });
}

#[test]
fn sim_occupation_checks_contours_on_the_supporting_floor() {
    let mut lot = Fixture::on_floor(0);
    let sim = lot.outlined_shape(20, &SQUARE);
    lot.leaf(0, &[(sim, u64::MAX)]);
    check(lot, |world| {
        assert_eq!(world.sim_obstruction(HERE, 0, 0), Ok(101));
        assert_eq!(world.sim_obstruction([1., 5., 0.5], 0, 0), Ok(101));
        assert_eq!(world.sim_obstruction([1.001, 5., 0.5], 0, 0), Ok(0));
        assert_eq!(world.sim_obstruction([0.5, 7., 0.5], 0, 0), Ok(101));
        assert_eq!(world.sim_obstruction([0.5, 8., 0.5], 0, 0), Ok(0));
        assert_eq!(world.sim_obstruction([20., 5., 0.5], 0, 0), Ok(0));
    });
}

#[test]
fn the_first_matching_non_ignored_sim_wins_in_register_order() {
    let mut lot = Fixture::on_floor(0);
    let object = lot.outlined_shape(9, &SQUARE);
    let self_shape = lot.outlined_shape(20, &SQUARE);
    let ignored = lot.outlined_shape(20, &SQUARE);
    let next = lot.outlined_shape(20, &SQUARE);
    let last = lot.outlined_shape(20, &SQUARE);
    lot.leaf(
        0,
        &[last, next, ignored, self_shape, object].map(|id| (id, u64::MAX)),
    );
    check(lot, |world| {
        world.filter.ignored = vec![103];
        world.filter.end_turn_ignored = vec![104];
        assert_eq!(world.sim_obstruction(HERE, 102, 0), Ok(104));
        assert_eq!(world.sim_obstruction(HERE, 0, 0), Ok(102));
    });
}

#[test]
fn an_overlapping_proxy_alone_is_not_a_sim_contour() {
    let mut lot = Fixture::on_floor(0);
    lot.outlined_shape(20, &SQUARE);
    let link = lot.proxy(1, u64::MAX, true);
    lot.leaf(0, &[(link, u64::MAX)]);
    check(lot, |world| {
        assert_eq!(world.sim_obstruction(HERE, 0, 0), Ok(0))
    });
}

#[test]
fn a_destination_checks_the_point_and_all_its_exclusions_in_register_order() {
    let mut lot = Fixture::on_floor(0);
    let sim = lot.outlined_shape(20, &SQUARE);
    let first = lot.outlined_shape(9, &SQUARE);
    let second = lot.outlined_shape(9, &SQUARE);
    let ignored = lot.outlined_shape(9, &SQUARE);
    let turn = lot.outlined_shape(9, &SQUARE);
    let next = lot.outlined_shape(9, &SQUARE);
    lot.leaf(
        0,
        &[next, turn, ignored, second, first, sim].map(|id| (id, u64::MAX)),
    );
    check(lot, |world| {
        assert_eq!(world.destination_object(HERE, &[], 0x100), Ok(102));
        assert_eq!(world.destination_object(HERE, &[102, 103], 0x100), Ok(104));
        world.filter.ignored = vec![104];
        world.filter.end_turn_ignored = vec![105];
        let query = |at| world.destination_object(at, &[102, 103], 0x100);
        assert_eq!(query(HERE), Ok(106));
        assert_eq!(query([0.8, 5., 0.5]), Ok(0));
        assert_eq!(query([0.5, 7., 0.5]), Ok(0));
        assert_eq!(query([20., 5., 0.5]), Ok(0));
    });
}

/// A visitor whose own shape could not be registered arrives at her goal, and
/// another one stands beside it.
#[test]
fn a_destination_does_not_ask_where_an_excluded_owner_stands() {
    let mut lot = Fixture::on_floor(0);
    let table = lot.outlined_shape(9, &SQUARE);
    lot.leaf(0, &[(table, u64::MAX)]);
    check(lot, |world| {
        let clean = world.portals.clone();
        let stand = |world: &mut SavedSearchWorld<'_>, owners: &[u64]| {
            let mut tables = clean.clone();
            let lot = &mut std::sync::Arc::make_mut(&mut tables)[0].1;
            let unknown: Vec<_> = owners
                .iter()
                .map(|&id| (id, Some(([0.5, 0.5], 0.3)), None))
                .collect();
            lot.geometry.as_mut().unwrap().mark_unknown(&unknown);
            world.portals = tables;
        };
        // Off the corner of a cell, where a bare point touches no cell.
        let inside = [0.51, 5., 0.52];
        stand(world, &[900]);
        assert_eq!(world.destination_object(inside, &[900], 0x100), Ok(101));
        assert_eq!(world.sim_obstruction(HERE, 900, 0x100), Ok(0));
        assert_eq!(world.lot_obstruction(HERE, 900, 0x100), Ok(Some(0)));
        assert!(world.destination_object(inside, &[7], 0x100).is_err());
        assert!(world.destination_object(HERE, &[7], 0x100).is_err());
        // A bystander at the goal stays a refusal, and one farther off does not.
        stand(world, &[900, 901]);
        assert!(world.destination_object(HERE, &[900], 0x100).is_err());
        assert_eq!(
            world.destination_object([1.5, 5., 1.5], &[900], 0x100),
            Ok(0)
        );
    });
}

#[cfg(native_stubs)]
#[test]
fn idle_agents_use_reverse_registration_order_and_only_the_main_ignore_list() {
    use crate::route_search::world::tests::object;
    let objects = [(9, 4), (7, 1), (3, 1), (5, 3)].map(|(guid, kind)| {
        let mut obj = object(guid, HERE, Some(0));
        obj.spatial.steering = true;
        obj.spatial.steering_kind = kind;
        obj
    });
    let objects = NativeObjects::from_saved(objects).unwrap();
    let package = lot_package(0., [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    world.filter.end_turn_ignored = vec![3];
    assert_eq!(world.idle_agent(HERE, &[], None, |_| false, || None), Ok(3));
    assert_eq!(
        world.idle_agent(HERE, &[3], None, |_| false, || None),
        Ok(7)
    );
    world.filter.ignored = vec![7];
    assert_eq!(
        world.idle_agent(HERE, &[], None, |guid| guid == 3, || None),
        Ok(9)
    );
    assert_eq!(
        world.idle_agent(HERE, &[], Some((8, HERE)), |_| false, || None),
        Ok(0)
    );
}

#[cfg(native_stubs)]
#[test]
fn an_unknown_body_is_skipped_only_beyond_every_known_reach() {
    use crate::route_plan::Unsupported;
    use crate::route_search::world::tests::object;
    use crate::saved_native_reader::{forget_sim_flags, set_sim_flags, take_unsized_agent};
    const AGENT: u64 = 0xF000_0000_0032_6720;
    let mut agent = object(AGENT, [0.; 3], Some(0));
    agent.spatial.steering = true;
    agent.spatial.steering_kind = 1;
    let objects = NativeObjects::from_saved([agent]).unwrap();
    let package = lot_package(0., [0, 0]);
    let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    // A non-human body whose species sides do not resolve: unit tests
    // install no species table, so its size is unknown.
    set_sim_flags(AGENT, Some(0x520));
    // The widest body below reaches 0.5 squared: ((0.4 + 0.6)² + 0) / 2.
    let bodies = || Some(vec![[0.25; 4], [0.4, 0., 0.6, 0.]]);
    let check = |z: f32, bodies: &dyn Fn() -> Option<Vec<[f32; 4]>>| {
        let _ = take_unsized_agent();
        let answer = world.idle_agent([0., 0., z], &[], None, |_| false, bodies);
        (answer, take_unsized_agent())
    };
    assert_eq!(check(0.71, &bodies), (Ok(0), None));
    assert_eq!(check(0.7, &bodies), (Err(Unsupported), Some(AGENT)));
    assert_eq!(check(5., &|| None), (Err(Unsupported), Some(AGENT)));
    assert_eq!(
        check(5., &|| Some(vec![[f32::NAN; 4]])),
        (Err(Unsupported), Some(AGENT))
    );
    forget_sim_flags(AGENT);
}

#[cfg(native_stubs)]
#[test]
fn the_idle_agent_boundary_uses_the_scaled_quaternion_products() {
    use crate::route_search::world::tests::object;
    let mut agent = object(3, [0.; 3], Some(0));
    agent.spatial.steering = true;
    agent.spatial.steering_kind = 1;
    agent.transform.as_mut().unwrap().rotation = [0., 1., 0., 0.];
    let objects = NativeObjects::from_saved([agent]).unwrap();
    let package = lot_package(0., [0, 0]);
    let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    let hit = |z| world.idle_agent([0., 0., z], &[], None, |_| false, || None);
    assert_eq!(hit(0.299_999_98), Ok(3));
    assert_eq!(hit(0.3), Ok(0));
}

#[cfg(native_stubs)]
#[test]
fn only_a_moving_source_checks_the_parent_of_an_idle_agent() {
    use crate::route_search::world::tests::object;
    use oh_world::native_objects::NativeParent;
    let holder = object(1, HERE, Some(0));
    let mut child = object(2, [0.; 3], None);
    child.spatial.steering = true;
    child.spatial.steering_kind = 1;
    child.transform.as_mut().unwrap().parent = Some(NativeParent {
        guid: 1,
        slot_hash: 5,
        flags: [1, 0],
    });
    let identity = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
    let objects =
        NativeObjects::from_saved_with_slots([holder, child], [((1, 5), identity)]).unwrap();
    let package = lot_package(0., [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    let source = |id| Some((id, [2., 5., 2.]));
    assert_eq!(
        world.idle_agent(HERE, &[], source(1), |_| false, || None),
        Ok(0)
    );
    assert_eq!(
        world.idle_agent(HERE, &[], source(3), |_| false, || None),
        Ok(2)
    );
    world.filter.end_turn_ignored = vec![1];
    assert_eq!(
        world.idle_agent(HERE, &[], source(3), |_| false, || None),
        Ok(0)
    );
    assert_eq!(world.idle_agent(HERE, &[], None, |_| false, || None), Ok(2));
}

#[test]
fn idle_chooses_the_first_blocking_shape_and_never_excludes_walls_or_furniture() {
    for (selector, expected) in [(1, 16), (12, 8), (23, 8), (20, 0)] {
        let mut lot = Fixture::on_floor(0);
        let walkable = lot.shape(3, 1, 0, 1., 0);
        let shape = lot.shape(3, selector, 3, 1., 0);
        lot.leaf(0, &[(walkable, u64::MAX), (shape, u64::MAX)]);
        check(lot, |world| {
            let query =
                |position| world.idle_rejection(position, Some((0, 0)), &[101, 102], 0.25, 0x2110);
            assert_eq!(query(HERE), Ok(expected), "selector {selector}");
            assert_eq!(query([20., 5., 0.5]), Ok(0));
        });
    }
}

#[test]
fn idle_names_the_footprint_register_it_cannot_read() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0, 0]);
    let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    assert_eq!(
        world.idle_rejection(HERE, Some((0x77, 0)), &[], 0.25, 0x2110),
        Err("footprints")
    );
}

#[test]
fn idle_skips_the_room_of_a_lot_without_portals() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    // Neither the room nor the door table can be resolved. The door step is
    // skipped without the room; the lot's footprint register is missing too.
    world.candidate.lots = Vec::new().into();
    assert_eq!(
        world.idle_rejection(HERE, Some((0x77, 0)), &[], 0.25, 0x2110),
        Err("footprints")
    );
}

#[test]
fn idle_checks_the_social_owner_only_for_a_nonempty_ignore_list() {
    use crate::route_search::world::tests::object;
    let mut lot = Fixture::on_floor(0);
    let social = lot.shape(5, 1, 3, 1., 0);
    let wall = lot.shape(3, 12, 3, 1., 0);
    lot.leaf(0, &[(wall, u64::MAX), (social, u64::MAX)]);
    let mut sim = object(101, HERE, Some(0));
    sim.spatial.sim = true;
    let objects = NativeObjects::from_saved([sim]).unwrap();
    let package = lot_package(0., [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    world.portals = vec![(0x77, lot.lot())].into();
    let query = |ids: &[u64]| world.idle_rejection(HERE, Some((0, 0)), ids, 0.25, 0x2110);
    assert_eq!(query(&[]), Ok(32));
    assert_eq!(query(&[7]), Ok(4));
    assert_eq!(query(&[7, 101, 102]), Ok(8));

    check(lot, |without_owner| {
        assert_eq!(
            without_owner.idle_rejection(HERE, None, &[7], 0.25, 0x2110),
            Ok(32)
        );
    });
}

#[test]
fn idle_checks_the_near_side_and_both_internal_ends_strictly_inside_the_radius() {
    use super::waiting::in_doorway;
    use crate::route_search::planner::{
        connectivity::LotConnectivity, portal_cost::PortalObject, portal_search::NodePoint,
    };
    use std::sync::Arc;
    let mut lot = LotConnectivity::default();
    lot.matrices[0][3][0] = 1.;
    lot.areas.resize(18, Default::default());
    let portal = Arc::new(PortalObject {
        ends: [
            NodePoint {
                x: 1.5,
                z: 0.75,
                level: 1,
            },
            NodePoint {
                x: 1.5,
                z: 0.5,
                level: 1,
            },
        ],
        sides: [4, 17],
        flags: 2,
        ..Default::default()
    });
    lot.areas[4].portals.push(Some(portal.clone()));
    lot.areas[17].portals.push(Some(portal.clone()));
    let near =
        |lot: &LotConnectivity, room, level, radius| in_doorway(lot, room, level, HERE, radius);
    assert!(!near(&lot, 0, 0, 0.5));
    assert!(near(&lot, 1, 0, 0.25));
    assert!(!near(&lot, 1, 0, 0.));
    assert!(!near(&lot, u16::MAX, 0, 0.5));
    Arc::make_mut(lot.areas[4].portals[0].as_mut().unwrap()).flags = 0;
    assert!(!near(&lot, 0, 0, 0.25));
    assert!(near(&lot, 0, 0, 0.251));
    assert!(!near(&lot, 0, 1, 0.5));
    lot.areas[4].internal.push(portal);
    assert!(near(&lot, 0, 0, 0.25));
}

#[test]
fn idle_uses_the_current_room_before_the_shape_under_the_point() {
    use crate::route_search::planner::{portal_cost::PortalObject, portal_search::NodePoint};
    use std::sync::Arc;

    let mut lot = Fixture::on_floor(0);
    let shape = lot.shape(3, 1, 3, 1., 0);
    lot.leaf(0, &[(shape, u64::MAX)]);
    check(lot, |world| {
        let table = Arc::make_mut(&mut world.portals)[0].1.connectivity_mut();
        table.areas.resize(5, Default::default());
        table.areas[4].portals.push(Some(Arc::new(PortalObject {
            sides: [4, 17],
            ends: [
                NodePoint {
                    x: HERE[0],
                    z: HERE[2],
                    level: 0,
                },
                NodePoint::default(),
            ],
            owner: 101,
            ..Default::default()
        })));
        let query = |location| world.idle_rejection(HERE, location, &[101], 0.25, 0x2110);
        assert_eq!(query(Some((0x77, 0))), Ok(64));
        assert_eq!(query(Some((0x77, i32::MAX))), Ok(64));
        assert_eq!(query(None), Ok(64));
        assert_eq!(query(Some((0, 0))), Ok(16));
    });
}

#[cfg(native_stubs)]
#[test]
fn an_idle_agent_outside_the_world_does_not_fail_the_point_check() {
    use crate::route_search::world::tests::object;
    let objects = [(3, true), (5, false)].map(|(guid, placed)| {
        let mut obj = object(guid, HERE, Some(0));
        obj.spatial.steering = true;
        obj.spatial.steering_kind = 1;
        if !placed {
            obj.transform = None;
        }
        obj
    });
    let objects = NativeObjects::from_saved(objects).unwrap();
    let package = lot_package(0., [0, 0]);
    let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    assert_eq!(world.idle_agent(HERE, &[], None, |_| false, || None), Ok(3));
}
