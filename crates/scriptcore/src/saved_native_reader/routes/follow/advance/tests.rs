use super::*;
use crate::{route_plan::RouteEnd, route_search::planner::path::PathNode, saved_routes};
use oh_world::native_objects::NativeObjects;

#[test]
fn interval_is_strict_and_consumed_only_once_per_frame() {
    let mut clock = TravelClock {
        interval: 0.25,
        elapsed: 0.,
    };
    assert!(!clock.due(0.25, 0.));
    assert!(!clock.due(0.25, 1.));
    assert!(clock.due(0.625, 1.));
    assert_eq!(clock.elapsed, 0.625);
    assert!(clock.due(0.125, 1.));
    assert_eq!(clock.elapsed, 0.5);
}

#[test]
fn segments_cover_skipped_groups_and_simple_endpoint_once() {
    let path = RoutingPath {
        nodes: (0..4)
            .map(|segment| PathNode {
                segment,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let mut s = Segments::new(false, None);
    let changes = s.changes(&path, 2, true).unwrap();
    assert_eq!(changes, [[u32::MAX, 0], [0, 1], [1, 2]]);
    for [from, _] in changes {
        s.accept(from);
    }
    assert!(s.changes(&path, 2, true).unwrap().is_empty());
    assert_eq!(s.changes(&path, 3, false).unwrap(), [[2, u32::MAX]]);
    assert_eq!(
        s.changes(&path, 3, true).unwrap(),
        [[2, u32::MAX], [3, u32::MAX]]
    );
}

fn bicycle_route(guid: u64) -> SavedPayload {
    let mut route = saved_routes::tests::fixture(None);
    saved_routes::tests::assign_follower(&mut route, guid);
    let plan = route.prepare_start([0; 16]).0;
    plan.subpaths = std::sync::Arc::from([RoutingPath {
        nodes: vec![PathNode {
            point: [1000., 0., 0., 1000.],
            direction: [0., 0., 1., 0.],
            length: 16.,
            ..Default::default()
        }],
        length: 16.,
        ..Default::default()
    }]);
    plan.end = Some(RouteEnd {
        position: [1000., 0., 16.],
        forward: None,
    });
    SavedPayload::Route(Box::new(route).into())
}

/// Exercise the real reader mutex and both aliases of the same payload.
pub(in crate::saved_native_reader) fn check_mounted_motion(handle: u32, guid: u64) {
    use super::super::{start_route, stop_route};
    use crate::saved_native_reader::with_route;
    let (world, payload, location, group, alias, slot, revision, rig) = {
        let mut readers = READERS.lock().unwrap();
        let r = readers.active.as_mut().unwrap();
        let slot = r.object_handles[&handle];
        let alias = *r
            .object_handles
            .iter()
            .find(|&(&h, &s)| h != handle && s == slot)
            .unwrap()
            .0;
        let mut bike = r
            .world
            .get(r.world.handle_for_guid(guid).unwrap())
            .unwrap()
            .clone();
        bike.spatial.sim = false;
        bike.spatial.steering = true;
        bike.spatial.steering_kind = 3;
        bike.destination_frame = Some(Default::default());
        bike.transform = Some(NativeTransform {
            position: [1000., 0., 0.],
            rotation: [0., 0., 0., 1.],
            parent: None,
        });
        let world = std::mem::replace(&mut r.world, NativeObjects::from_saved([bike]).unwrap());
        let group = std::mem::replace(&mut r.global_object_group, 99);
        assert!(r
            .routing
            .replace(crate::saved_world_routing::routing_fixture(7, false))
            .is_none());
        (
            world,
            r.payloads[slot].replace(bicycle_route(guid)),
            r.locations.remove(&guid),
            group,
            alias,
            slot,
            r.query_revision,
            r.animation_rigs.remove(&guid),
        )
    };

    assert!(start_route(handle, [0; 16], 0));
    crate::native::check_mounted_route_samples(handle, alias);
    assert_eq!(routing_motion(guid), Some([[1000., 0., 0.], [0.; 3]]));
    let mut calls = Vec::new();
    let mut capture = |e: Event| {
        assert_eq!(e.follower, guid);
        if e.kind == 15 {
            assert_eq!(with_route(alias, |route| route.is_active()), Some(true));
            assert_eq!(
                crate::saved_routes::selection::path_remaining(alias, 0),
                16.
            );
            assert!(stop_route(alias, 0));
        } else {
            assert_eq!(with_route(alias, |route| route.is_active()), Some(false));
            // An explicit stop preserves the center's pose but still
            // projects the front axle onto the path.
            assert_eq!(
                crate::saved_routes::selection::path_remaining(alias, 0),
                14.
            );
            assert_eq!(e.remaining, 16.);
        }
        calls.push((e.kind, e.data, e.position));
        Ok(())
    };
    runs().unwrap()[0].play(1, 1. / 30., &mut capture).unwrap();
    assert_eq!(
        calls,
        [
            (15, [u32::MAX, 0], [1000., 0., 0.]),
            (3, [2, 0], [1000., 0., 0.])
        ]
    );
    assert!(runs().unwrap().is_empty());
    assert!(!stop_route(alias, 2));
    assert!(routing_motion(guid).is_none());

    // A callback can replace the follower on exactly the same slot.
    assert!(start_route(handle, [0; 16], 0));
    assert!(stop_route(alias, 0));
    let old = runs().unwrap()[0];
    old.play(2, 1. / 30., &mut |e| {
        assert_eq!((e.kind, e.data), (3, [2, 0]));
        assert!(start_route(alias, [0; 16], 0));
        Ok(())
    })
    .unwrap();
    let current = runs().unwrap()[0];
    assert_ne!(current.id, old.id);
    assert_eq!(with_route(handle, |route| route.is_active()), Some(true));

    set_travel_interval(guid, 0.05);
    let mut events = Vec::new();
    for frame in 1..=180 {
        current
            .play(2 + frame * 3, 0.1, &mut |event| {
                assert_eq!(
                    with_route(alias, |r| r.distance_remaining()),
                    Some(event.remaining)
                );
                assert_eq!(with_route(handle, |r| r.is_active()), Some(event.kind == 4));
                if event.kind == 4 && events.is_empty() {
                    let [position, velocity] = routing_motion(guid).unwrap();
                    assert_eq!(position, event.position);
                    assert!((velocity[2] - 0.5).abs() < 1e-5);
                }
                if event.kind == 5 {
                    assert!(routing_motion(guid).is_none());
                    // The natural-arrival listener sees an already detached
                    // controller, even though the route payload still exists.
                    assert!(runs().unwrap().is_empty());
                    assert!(!stop_route(alias, 0));
                }
                events.push(event);
                Ok(())
            })
            .unwrap();
        if runs().unwrap().is_empty() {
            break;
        }
    }
    assert_eq!(events[0].kind, 4);
    assert!(events[0].position[2] > 0.);
    assert!(events[0].direction[2] > 0.99);
    assert_eq!(events[events.len() - 2].kind, 3);
    assert_eq!(events[events.len() - 2].data, [3, 0]);
    let end = events.last().unwrap();
    assert_eq!(end.kind, 5);
    assert_eq!(crate::saved_routes::selection::path_remaining(alias, 0), 0.);
    assert!((end.position[2] - 16.).abs() <= 0.0011);
    assert!(end.remaining <= 0.0011);
    assert!(runs().unwrap().is_empty());
    let mut readers = READERS.lock().unwrap();
    let r = readers.active.as_mut().unwrap();
    assert!(r.query_revision > revision);
    assert_eq!(r.world.world_pose(guid).unwrap().position, end.position);
    assert_eq!(r.locations[&guid].lot, 0);
    assert_eq!(r.locations[&guid].room, Some(-1));
    let level = r.locations[&guid].level;
    let manager_order = r.manager_adds;
    drop(readers);

    // Vehicle scripts correct the world transform after the final steering pass.
    // The group still owns the vehicle and its last resolved lot is zero.
    let corrected = [end.position[0] + 0.0006, -0.0013, end.position[2]];
    crate::saved_native_reader::set_object_position(guid, corrected);
    assert_eq!(crate::saved_native_reader::object_position(guid), corrected);
    assert_eq!(crate::saved_native_reader::object_manager_id(guid), 99);
    assert_eq!(
        crate::saved_native_reader::object_location(guid),
        Some((0, level, -1))
    );
    let mut readers = READERS.lock().unwrap();
    let r = readers.active.as_mut().unwrap();
    assert_eq!(r.manager_adds, manager_order);
    assert!(!r.unimplemented.contains_key("Objects_SetPosition"));
    r.world = world;
    r.payloads[slot] = payload;
    r.locations.remove(&guid);
    if let Some(location) = location {
        r.locations.insert(guid, location);
    }
    if let Some(rig) = rig {
        r.animation_rigs.insert(guid, rig);
    }
    r.global_object_group = group;
    r.routing = None;
    r.routes.intervals.remove(&guid);
    r.query_revision = revision;
}

mod animated;
mod boats;
mod outcomes;
