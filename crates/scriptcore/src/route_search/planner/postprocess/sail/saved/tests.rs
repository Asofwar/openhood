use super::*;
use crate::route_search::{geometry::tests::Fixture, world_lot::tests::lot_package};
use oh_world::native_objects::NativeObjects;

#[test]
fn saved_lot_uses_the_connectivity_grid_at_the_requested_level() {
    let package = lot_package(0.0, [23, 42]);
    let objects = NativeObjects::from_saved([]).unwrap();
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], Some(1.0), &|_, _| Some(0.0)).unwrap();
    let at = PlanPoint {
        x: 0.5,
        z: 0.25,
        level: 1,
    };
    let outside = PlanPoint { x: 4.0, ..at };
    assert_eq!(world.sail_lot(at), Ok(Some((0x77, false))));
    assert_eq!(world.sail_lot(outside), Ok(None));
    assert_eq!(world.sail_room(0x77, at), Err(Unsupported));
    let rooms = &mut std::sync::Arc::make_mut(&mut world.candidate.lots)[0].rooms;
    rooms[2] = rooms[0].take();
    assert_eq!(world.sail_room(0x77, at), Ok(42));
    assert_eq!(world.sail_room(0x77, PlanPoint { level: 0, ..at }), Ok(23));
    assert_eq!(
        world.sail_open(at, Some(0x77), &PlanParams::default()),
        Err(Unsupported)
    );
}

#[cfg(native_stubs)]
#[test]
fn mounted_grid_checks_the_boat_bit_before_querying_the_world_index() {
    let package = lot_package(0.0, [0; 2]);
    let objects = NativeObjects::from_saved([]).unwrap();
    let mut routing = crate::saved_world_routing::routing_fixture(0, false);
    routing.grid.width = 3;
    routing.grid.height = 1;
    routing.grid.cells = vec![[7, 4], [7, 2], [7, 0]];
    routing.blockers.invalidate(99, |_, _, _| unreachable!());
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], Some(1.0), &|_, _| Some(0.0)).unwrap();
    world.routing = Some(&routing);
    let at = PlanPoint {
        x: 0.5,
        z: 0.25,
        level: 1,
    };
    let outside = PlanPoint { x: 4.0, ..at };
    let sea = PlanPoint { x: 8.0, ..at };
    let mut params = PlanParams {
        path_type: 0x4100,
        ..Default::default()
    };
    world.portals = vec![(0x77, Fixture::default().lot())].into();
    assert_eq!(world.sail_open(at, Some(0x77), &params), Ok(true));
    assert_eq!(world.sail_open(outside, None, &params), Ok(false));
    assert_eq!(world.sail_open(sea, None, &params), Err(Unsupported));
    params.follower = 99;
    assert_eq!(world.sail_open(sea, None, &params), Ok(true));
}

#[test]
fn selected_lot_footprints_are_rechecked_with_the_filter_and_follower() {
    let package = lot_package(0.0, [0; 2]);
    let objects = NativeObjects::from_saved([]).unwrap();
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], Some(1.0), &|_, _| Some(0.0)).unwrap();
    let mut fixture = Fixture::default();
    let free = fixture.shape(3, 1, 13, 1.0, 0);
    let actor = fixture.shape(5, 1, 8, 1.0, 0);
    let filtered = fixture.shape(6, 26, 8, 1.0, 0);
    fixture.leaf(0, &[(free, 1 << 9), (actor, 1 << 9), (filtered, 1 << 9)]);
    world.portals = vec![(0x77, fixture.lot())].into();
    let point = RoutePoint::at([0.5, 0., 0.5], -1);
    let mut params = PlanParams {
        path_type: BOAT_PATH,
        ..Default::default()
    };
    assert_eq!(lot_clear(&world, &point, &params), Ok(false));
    params.follower = 102;
    assert_eq!(lot_clear(&world, &point, &params), Ok(false));
    world.filter.options[0] = 1 << 61;
    assert_eq!(lot_clear(&world, &point, &params), Ok(true));
    params.follower = 101;
    assert_eq!(lot_clear(&world, &point, &params), Ok(false));
}

#[test]
fn off_lot_lookups_do_not_expand_lot_owners_as_world_objects() {
    assert_eq!(outside_clear(&[]), Ok(true));
    assert_eq!(outside_clear(&[(77, 1), (99, 2)]), Ok(true));
    assert_eq!(outside_clear(&[(77, 1), (0, 3)]), Err(Unsupported));
}
