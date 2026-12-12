use super::super::tests::fixture;
use super::*;
use crate::route_search::planner::path::{PathNode, RoutingPath};
use std::sync::Arc;

fn make_route() -> SavedRoute {
    let mut route = fixture(None);
    route.plan.subpaths = (0..3)
        .map(|index| RoutingPath {
            hash: index,
            nodes: vec![PathNode {
                point: [index as f32, 0., 0., 0.],
                direction: [1., 0., 0., 1.],
                length: 1.,
                ..Default::default()
            }],
            length: 1.,
            ..Default::default()
        })
        .collect();
    route
}

#[test]
fn ordinary_pop_preserves_a_body_still_using_the_removed_path() {
    let mut route = make_route();
    route.reset_current_path();
    let held = Arc::clone(&route.plan.subpaths);
    route.publish_segment(&held, 0, 4);
    route.publish_distance(&held, 0, 0.25, Default::default());
    assert_eq!(route.last_completed_segment(), 4);
    assert_eq!(route.path_remaining(0), Ok(0.75));
    assert_eq!(route.path_remaining(1), Ok(1.));
    route.pop_path();
    assert_eq!(route.num_paths(), 2);
    assert_eq!(route.plan.subpaths[0].hash, 1);
    assert_eq!(route.plan.current_index(), Some(0));
    assert_eq!(route.last_completed_segment(), u32::MAX);
    assert_eq!(route.path_remaining(0), Ok(1.));
    route.publish_distance(&held, 0, 0.95, Default::default());
    assert_eq!(route.path_remaining(0), Ok(1.));
    assert_eq!(held.len(), 3);
    for _ in 0..3 {
        route.pop_path();
    }
    route.reset_current_path();
    assert_eq!(route.num_paths(), 0);
    assert_eq!(route.plan.current_index(), None);
    assert_eq!(route.path_remaining(u32::MAX), Ok(0.));
}

#[test]
fn prefix_is_consumed_once_and_only_the_cyclic_tail_is_reused() {
    let mut route = make_route();
    route.set_loop_start(3);
    assert!(!route.is_loop());
    route.set_loop_start(1);
    assert!(route.is_loop());
    assert_eq!(route.plan.current_index(), None);
    route.reset_current_path();
    assert_eq!(route.plan.current_index(), Some(0));
    route.pop_path();
    assert_eq!(route.num_paths(), 2);
    assert_eq!(route.plan.current_index(), Some(0));
    let paths = Arc::clone(&route.plan.subpaths);
    route.publish_segment(&paths, 0, 2);
    route.publish_distance(&paths, 0, 1.5, Default::default());
    assert_eq!(route.path_remaining(0), Ok(0.));
    route.pop_path();
    assert_eq!(route.plan.current_index(), Some(1));
    assert_eq!(route.path_remaining(0), Ok(0.));
    assert_eq!(route.last_completed_segment(), u32::MAX);
    route.publish_segment(&paths, 1, 7);
    route.reset_current_path();
    assert_eq!(route.last_completed_segment(), 2);
    route.pop_path();
    assert_eq!(route.last_completed_segment(), u32::MAX);
    route.pop_path();
    assert_eq!(route.plan.current_index(), Some(0));
    assert_eq!(route.path_remaining(0), Ok(1.));
    assert_eq!(route.num_paths(), 2);
    route.set_loop_start(-1);
    assert!(!route.is_loop());
    route.pop_path();
    assert_eq!(route.num_paths(), 1);
}
