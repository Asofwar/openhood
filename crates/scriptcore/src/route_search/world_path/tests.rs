use std::sync::Arc;

use super::*;
use crate::route_search::{
    planner::{portal_cost::PortalObject, portal_search::NodePoint},
    world_lot::tests::lot_package,
    world_portals::LotPortals,
};
use oh_world::native_objects::NativeObjects;

fn exterior() -> LotPortals {
    let mut tables = LotPortals {
        lot_area: 4,
        ..LotPortals::default()
    };
    let lot = Arc::make_mut(&mut tables.connectivity);
    lot.lot_id = 0x77;
    lot.tunnels_built = true;
    lot.resize_areas(5);
    lot.areas[4].connected = true;
    lot.edge_count = 1;
    // Tile and vertex each occupy a full halfword in this table.
    lot.edge_waypoints.insert((3 << 16) | 17, 0);
    lot.edge_waypoints.insert((3 << 16) | 18, 1);
    lot.matrices[0][3] = [-10., 0., -20., 1.];
    lot.matrices[1][3] = [10., 0., 20., 1.];
    tables.local_to_world = std::array::from_fn(|i| lot.matrices[1][i / 4][i % 4]);
    let portal = Arc::new(PortalObject {
        flags: 2,
        ends: [
            NodePoint {
                x: 2.0,
                z: 3.0,
                level: 0,
            },
            NodePoint {
                x: 0.0,
                z: 4.0,
                level: 0,
            },
        ],
        sides: [4, u16::MAX],
        ..PortalObject::default()
    });
    lot.areas[4].portals = vec![Some(Arc::clone(&portal)), Some(Arc::clone(&portal))];
    lot.portal_list.push(portal);
    tables
}

#[test]
fn exits_use_the_first_end_and_only_fall_back_for_missing_keys() {
    let package = lot_package(0., [0, 0]);
    let objects = NativeObjects::from_saved([]).unwrap();
    let mut routing = crate::saved_world_routing::routing_fixture(7, false);
    routing.graph.nodes[0].usage = 0x82;
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    world.routing = Some(&routing);
    world.portals = Arc::from([(0x77, exterior())]);
    let at = |key, global| world.exit_point(0x77, key, global);
    assert_eq!(at([3, 17], false), Ok(Some([2., 3.])));
    assert_eq!(at([3, 17], true), Ok(Some([12., 23.])));
    assert_eq!(at([3, 18], true), Ok(None));
    assert_eq!(at([0, 0], true), Ok(Some([2., 1.])));
    assert_eq!(at([0, 0], false), Ok(Some([-8., -19.])));
    assert_eq!(at([0, 1], false), Ok(None));
    assert_eq!(at([1, 0], true), Err(Unsupported));
}

#[test]
fn street_candidates_and_boundary_points_use_the_same_byte_limit() {
    let package = lot_package(0., [0, 0]);
    let objects = NativeObjects::from_saved([]).unwrap();
    let mut routing = crate::saved_world_routing::routing_fixture(7, false);
    routing.extents = Some([0., 0., 16., 16.]);
    routing.graph.nodes[0].usage = 2;
    let centre = &mut routing.graph.nodes[1];
    centre.usage = 1;
    centre.point = [8, 8];
    centre.edges.clear();
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
    world.routing = Some(&routing);
    for count in [0x100, 0x101] {
        let mut tables = exterior();
        tables.connectivity_mut().edge_waypoints.insert(0, 0);
        tables.connectivity_mut().edge_count = count;
        world.portals = Arc::from([(0x77, tables)]);
        let at = world.exit_point(0x77, [0, 0], true).unwrap();
        let keys = world
            .waypoints(
                [1., 1.],
                [1., 1.],
                None,
                false,
                0x101,
                &PlanParams::default(),
                true,
                1,
            )
            .unwrap();
        assert_eq!(at.is_some(), count == 0x101);
        assert_eq!(keys.first().copied(), at.map(|_| [0, 0]));
    }
}

#[test]
fn waypoints_respect_the_world_border_and_the_restriction_mask() {
    let package = lot_package(0., [0, 0]);
    let objects = NativeObjects::from_saved([]).unwrap();
    let routing = crate::saved_world_routing::routing_fixture(7, true);
    let mut world = SavedSearchWorld::new(&objects, &package, [], None, &|_, _| Some(0.)).unwrap();
    world.routing = Some(&routing);
    world.candidate.sources.extents = Some([0., 0., 16., 16.]);
    assert_eq!(world.waypoint_allowed([0., 0.]), Ok(true));
    assert_eq!(world.waypoint_allowed([16., 0.]), Ok(false));
    assert_eq!(world.waypoint_allowed([0., 16.]), Ok(false));
    assert_eq!(world.waypoint_allowed([7.99, 1.01]), Ok(false));
    assert_eq!(world.waypoint_allowed([8., 1.]), Ok(true));
    assert!(matches!(world.grid(), Err(Unsupported)));
}

#[cfg(native_stubs)]
#[test]
fn the_trace_names_only_the_first_refused_segment() {
    let mut trace = String::new();
    let from = [604.5, 1335.0];
    let to = [609.25, 1485.0];
    let refusal = SegmentRefusal::UnknownOwner {
        owner: 0x42,
        site: std::panic::Location::caller(),
    };
    let site = refusal.to_string();
    write_segment_refused(&mut trace, refusal, from, to, false);
    write_segment_refused(&mut trace, SegmentRefusal::NonFinite, to, from, true);
    assert!(site.starts_with("stale_owner:0000000000000042@"));
    assert_eq!(
        trace,
        format!(" segment_refused={site},from:604.5,1335,to:609.25,1485,water:false")
    );
}
