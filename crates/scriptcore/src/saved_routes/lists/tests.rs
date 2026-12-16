use super::*;
use crate::route_search::planner::path::PathNode;

fn route(hashes: &[u32]) -> SavedRoute {
    let mut route = SavedRoute::create(17, 0x120);
    route.plan.subpaths = hashes
        .iter()
        .map(|&hash| RoutingPath {
            hash,
            nodes: vec![PathNode {
                direction: [1., 0., 0., 1.],
                length: 1.,
                ..Default::default()
            }],
            length: 1.,
            ..Default::default()
        })
        .collect::<Vec<_>>()
        .into();
    route.plan.end = Some(RouteEnd {
        position: [hashes.len() as f32, 0., 0.],
        forward: None,
    });
    route
}

#[test]
fn insertion_moves_the_loop_and_current_path_with_their_progress() {
    let mut dst = route(&[1, 4]);
    let mut src = route(&[2, 3]);
    dst.plan.loop_start = Some(1);
    dst.plan.following = Some(1);
    dst.plan.progress.resize(2, Default::default());
    dst.plan.progress[1].distance = 0.25;
    src.plan.end = None;
    dst.insert_paths(1, src.incoming(), None).unwrap();
    assert_eq!(dst.plan.loop_start, Some(3));
    assert_eq!(dst.plan.current_index(), Some(3));
    assert_eq!(dst.plan.progress[3].distance, 0.25);
    assert_eq!(dst.route_length(), 4.);
    assert!(dst.plan.end.is_some());
    assert_eq!(
        dst.plan.subpaths.iter().map(|p| p.hash).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    dst.insert_paths(99, src.incoming(), None).unwrap();
    assert!(dst.plan.end.is_none());
    assert_eq!(dst.num_paths(), 6);
}

#[test]
fn insertion_shares_leg_edits_but_replacement_and_clone_have_distinct_paths() {
    let mut src = route(&[1]);
    let mut dst = route(&[2]);
    let mut independent = route(&[]);
    dst.insert_paths(0, src.incoming(), None).unwrap();
    independent.replace_paths(&dst.plan);
    let mut clone = dst.duplicate(11, true);
    let before = Arc::clone(&src.plan.subpaths);
    src.set_path_data(3, [15, 0], [1.; 3]);
    assert!(dst.apply_shared_edits(&src.plan, &before));
    assert!(!independent.apply_shared_edits(&src.plan, &before));
    assert!(!clone.apply_shared_edits(&src.plan, &before));
    assert_eq!(dst.plan.subpaths[0].hash, 3);
    assert_eq!(independent.plan.subpaths[0].hash, 1);
    dst.pop_path();
    assert!(!dst.apply_shared_edits(&src.plan, &before));
    assert_eq!(dst.plan.subpaths[0].hash, 2);
}
