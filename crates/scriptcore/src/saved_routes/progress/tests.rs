use super::*;
use crate::route_search::planner::path::RoutingPath;

fn line(a: f32, b: f32) -> RoutingPath {
    let mut path = RoutingPath::from_points(&[[a, 0., 0.]]);
    path.nodes[0].length = b - a;
    path.nodes[0].direction = [1., 0., 0., 0.];
    path.finalize();
    path
}

#[test]
fn notifications_measure_travel_between_reported_positions_and_project_the_remainder() {
    let mut route = super::super::tests::fixture(None);
    route.plan.active = true;
    route.plan.subpaths = std::sync::Arc::from([line(0., 10.), line(10., 12.)]);
    assert_eq!(route.last_completed_segment(), u32::MAX);
    let event = route
        .notification(17, Notice::Segment(u32::MAX, 0), [1., 0., 0.])
        .unwrap();
    assert_eq!(event.kind, 15);
    assert_eq!(event.data, [u32::MAX, 0]);
    assert_eq!(event.travelled, 0.);
    assert!((event.remaining - 11.).abs() < 0.0001);
    assert!(route.is_active());

    let event = route
        .notification(17, Notice::Travel([1., 0., 0.]), [4., 4., 0.])
        .unwrap();
    assert_eq!(event.kind, 4);
    assert_eq!(event.direction, [1., 0., 0.]);
    assert_eq!(event.travelled, 5.);
    assert!((event.remaining - 8.).abs() < 0.0001);
    assert_eq!(route.distance_remaining(), event.remaining);
    assert!(route.is_active());

    let observation = route
        .notification(17, Notice::Obstructed, [5., 7., 14.])
        .unwrap();
    assert_eq!(observation.kind, 18);
    assert_eq!(observation.data, [0; 2]);
    assert_eq!(observation.position, [5., 7., 14.]);
    assert_eq!(observation.travelled, 5.);
    assert_eq!(observation.remaining, event.remaining);
    assert!(route.is_active());

    let event = route
        .notification(17, Notice::Stopped(3), [10., 4., 0.])
        .unwrap();
    assert_eq!(event.kind, 3);
    assert_eq!(event.data, [3, 0]);
    assert_eq!(event.travelled, 11.);
    assert!(!route.is_active());
    let event = route
        .notification(17, Notice::Destination, [10., 4., 0.])
        .unwrap();
    assert_eq!(event.kind, 5);
    assert_eq!(event.position, [10., 4., 0.]);
    assert_eq!(event.travelled, 11.);
    assert!((event.remaining - 2.).abs() < 0.0001);
}

#[test]
fn an_empty_replan_does_not_hide_the_old_followers_stop() {
    let mut route = super::super::tests::fixture(None);
    route.route.routing_words[2] = 9.25f32.to_bits();
    assert_eq!(route.distance_remaining(), 9.25);
    route.plan.active = true;
    assert_eq!(route.last_completed_segment(), 0);
    let event = route
        .notification(23, Notice::Stopped(2), [3., 1., 4.])
        .unwrap();
    assert!(!route.is_active());
    assert_eq!(event.data, [2, 0]);
    assert_eq!(event.follower, 23);
    assert_eq!(event.remaining, 0.);
}
