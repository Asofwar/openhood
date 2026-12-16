use super::*;
use crate::{
    route_search::planner::path::{InterestPoint, PathNode},
    saved_routes::tests::fixture,
};
use std::sync::Arc;

fn route() -> SavedRoute {
    let mut route = fixture(None);
    let mut path = RoutingPath {
        hash: 137,
        fields: [0x0331_3223, 0x8944_5544],
        vector: [3.5, 2.25, 7.25, -2.],
        nodes: vec![
            PathNode {
                point: [1., 0., 0., 1.],
                direction: [0., 0., 1., 0.],
                length: 1.,
                ..Default::default()
            },
            PathNode {
                point: [1., 0., 1., 1.],
                direction: [0., 0., 1., 0.],
                length: 3.,
                ..Default::default()
            },
            PathNode {
                point: [1., 0., 4., 1.],
                direction: [1., 0., 0., 1.],
                length: 2.,
                segment: 1,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    path.finalize();
    let mut second = path.clone();
    second.hash = 42;
    second.rotation = [0., 1., 0., 0.];
    route.plan.subpaths = Arc::from([path, second, RoutingPath::default()]);
    route
}

#[test]
fn append_projects_before_connecting_and_preserves_requested_groups() {
    let mut source = route();
    let path = &mut Arc::make_mut(&mut source.plan.subpaths)[0];
    for (i, node) in path.nodes.iter_mut().enumerate() {
        node.point = [i as f32 * 2., 0., 4., i as f32 * 2.];
        node.direction = [1., 0., 0., 1.];
        node.length = 2.;
    }
    path.interests = vec![InterestPoint::on(0), InterestPoint::on(1)];
    path.rotation = [0., 1., 0., 0.];
    path.finalize();
    let source = source.continuation(Some([3., 0., 4.])).unwrap();
    for preserve in [true, false] {
        let mut dst = route();
        assert!(dst.append_path(&source, preserve, Some([1., 0., 0.])));
        assert_eq!(dst.num_nodes(), 5);
        assert_eq!(dst.path_length(0), 9.);
        assert_eq!(dst.path_length(1), 6.);
        assert_eq!(dst.num_segments(), if preserve { 4 } else { 3 });
        assert_eq!(dst.interest_count(), 2);
        let path = dst.current_path().unwrap();
        assert_eq!(path.nodes[3].point, [3., 0., 4., 3.]);
        assert_eq!(path.nodes[3].length, 1.);
        assert_eq!(path.end_point(), Some([6., 0., 4.]));
        assert_eq!(path.rotation, [0., 1., 0., 0.]);
        assert_eq!(path.interests[1].segment, if preserve { 3 } else { 2 });
        assert_eq!(dst.route.routing_words[1], 15f32.to_bits());
        assert_eq!(dst.route.routing_words[2], 15f32.to_bits());
    }
}

#[test]
fn append_at_the_same_tip_skips_the_duplicate_node() {
    let mut r = route();
    let tail = r.continuation(Some([3., 0., 4.])).unwrap();
    assert!(r.append_path(&tail, true, None));
    assert_eq!(r.num_nodes(), 3);
    assert_eq!(r.path_length(0), 6.);
}

#[test]
fn replacement_preserves_group_flags_and_uses_the_goal_only_at_the_end() {
    let mut receiver = route();
    let path = &mut Arc::make_mut(&mut receiver.plan.subpaths)[0];
    path.nodes[0].flags = 0x24;
    path.nodes[2].flags = 0x48;
    let mut src = route();
    let part = &mut Arc::make_mut(&mut src.plan.subpaths)[0];
    part.nodes.truncate(2);
    part.nodes[0].flags = 0x80;
    part.rotation = [0., 1., 0., 0.];
    part.finalize();
    let goal = crate::route_plan::RouteEnd {
        position: [7., 0., 7.],
        forward: Some([0., 0., 1.]),
    };
    src.plan.end = Some(goal);
    let (middle, new_goal) = src.replacement(0, path.clone()).unwrap();
    assert_eq!(new_goal, None);
    assert_eq!(middle.nodes.len(), 3);
    assert_eq!(middle.nodes[0].flags, 0x24);
    assert_eq!(middle.nodes[1].flags, 0x24);
    assert_eq!(middle.nodes[2].flags, 0x48);
    assert_eq!(middle.rotation, [0.; 4]);
    let (terminal, new_goal) = src.replacement(1, path.clone()).unwrap();
    assert_eq!(new_goal, Some(goal));
    assert_eq!(terminal.rotation, [0., 1., 0., 0.]);
    assert_eq!(terminal.nodes.len(), 3);
    assert_eq!(terminal.nodes[2].flags, 0x48);
    assert_eq!(terminal.nodes[2].segment, 1);
    receiver.install_current(terminal);
    assert_eq!(receiver.num_paths(), 3);
    assert_eq!(receiver.path_length(1), 6.);
}

#[test]
fn changing_profile_keeps_goal_and_user_exclusions_separate() {
    let mut r = route();
    let end = r.plan.end;
    let original = r.set_profile(0x2210);
    r.set_profile_obstacles(vec![vec![8, 9], vec![12], vec![]]);
    assert_eq!(r.plan.path_type, 0x2210);
    assert_eq!(r.plan.end, end);
    assert_eq!(r.plan.subpaths[1].profile_obstacles, [12]);
    assert!(original[1].profile_obstacles.is_empty());
    assert!(!r.filter_copy().ignored.contains(&12));
    assert!(!r.filter_copy().end_turn_ignored.contains(&12));
}

#[test]
fn editing_segment_groups_keeps_other_legs_and_existing_vertices() {
    let mut r = route();
    assert_eq!(r.edit_segment(Edit::Split(1)), 1);
    assert_eq!(r.edit_segment(Edit::Split(1)), 1);
    assert_eq!(r.edit_segment(Edit::Split(u32::MAX)), 0);
    assert_eq!(r.num_segments(), 3);
    assert_eq!(r.edit_segment(Edit::Append([3., 0., 4.])), 0);
    assert_eq!(r.edit_segment(Edit::Append([3., 0., 9.])), 3);
    assert_eq!(r.path_length(0), 11.);
    assert_eq!(r.path_length(1), 6.);
    r.edit_segment(Edit::Merge(0, 1));
    assert_eq!(r.num_segments(), 3);
    assert_eq!(r.num_nodes(), 4);
    r.edit_segment(Edit::Truncate(1));
    assert_eq!(r.num_segments(), 1);
    assert_eq!(r.num_nodes(), 2);
    assert_eq!(r.path_length(0), 4.);
    r.edit_segment(Edit::Truncate(99));
    assert_eq!(r.num_nodes(), 0);
    assert_eq!(r.path_length(0), 0.);
}

#[test]
fn tessellation_includes_the_limit_and_preserves_long_edges() {
    let mut r = route();
    r.edit_segment(Edit::Tessellate(4.));
    let path = r.current_path().unwrap();
    assert_eq!(path.nodes.len(), 3);
    assert_eq!(path.nodes[0].segment, 0);
    assert_eq!(path.nodes[1].segment, 1);
    assert_eq!(path.nodes[2].segment, 2);
    assert_eq!(path.nodes[1].flags & 12, 4);
    assert_eq!(path.nodes[2].flags & 12, 8);
    r.edit_segment(Edit::Tessellate(0.1));
    assert_eq!(r.num_nodes(), 3);
    assert_eq!(r.num_segments(), 3);
    assert_eq!(r.path_length(0), 6.);
}

#[test]
fn interest_queries_select_the_current_leg_and_pack_without_vector_padding() {
    let mut route = route();
    let point = InterestPoint {
        kind: 12,
        location: [1., 2., 3.],
        source: [4., 5., 6.],
        direction: [7., 8., 9.],
        object: 0x8765_4321_1234_5678,
        data: [10, 11],
        segment: u32::MAX,
        distance: 7.75,
    };
    Arc::make_mut(&mut route.plan.subpaths)[1].interests = vec![InterestPoint::on(5), point];
    assert_eq!(route.interest_count(), 0);
    assert_eq!(route.interest_point(0), [0; 64]);
    route.set_loop_start(0);
    route.plan.following = Some(1);
    assert_eq!(route.interest_count(), 2);
    let record = route.interest_point(1);
    let expected = [
        12u32,
        1f32.to_bits(),
        2f32.to_bits(),
        3f32.to_bits(),
        4f32.to_bits(),
        5f32.to_bits(),
        6f32.to_bits(),
        7f32.to_bits(),
        8f32.to_bits(),
        9f32.to_bits(),
        0x1234_5678,
        0x8765_4321,
        10,
        11,
        u32::MAX,
        7.75f32.to_bits(),
    ];
    for (out, word) in record.chunks_exact(4).zip(expected) {
        assert_eq!(out, word.to_le_bytes());
    }
    assert_eq!(route.interest_point(2), [0; 64]);
    route.plan.following = None;
    assert_eq!(route.interest_count(), 0);
}

#[test]
fn metadata_is_applied_to_every_path_but_rotation_belongs_to_one_leg() {
    let mut route = route();
    let original = Arc::clone(&route.plan.subpaths);
    route.set_path_end_orientation(3, [0.; 4]);
    assert!(Arc::ptr_eq(&original, &route.plan.subpaths));
    let owner = [u32::MAX, 0x8273_4501];
    route.set_path_data(123, owner, [-1., 2., 3.]);
    let rotation = [1., 0., 0., 0.];
    route.set_path_end_orientation(1, rotation);
    for (i, path) in route.plan.subpaths.iter().enumerate() {
        assert_eq!(path.hash, 123);
        assert_eq!(path.fields, owner);
        assert_eq!(path.vector, [-1., 2., 3., -1.]);
        assert_eq!(path.nodes, original[i].nodes);
        assert_eq!(
            path.rotation,
            if i == 1 {
                rotation
            } else {
                original[i].rotation
            }
        );
    }
    assert_eq!(original[1].hash, 42);
    assert_eq!(route.path_data(0), route.path_data(2));
}

#[test]
fn distances_use_node_lengths_and_stop_before_the_target_group() {
    let mut route = route();
    assert_eq!(route.num_nodes(), 3);
    assert_eq!(route.distance_between(0, 1), 4.);
    assert_eq!(route.distance_between(1, 1), 0.);
    assert_eq!(route.distance_between(1, 0), 0.);
    assert_eq!(route.distance_between(0, 88), 0.);
    assert_eq!(route.distance_between(88, 1), 4.);
    route.segment_before(None, 2., true);
    assert_eq!(route.distance_between(1, 2), 3.);
    assert_eq!(route.num_nodes(), 3);
    route.plan.subpaths = Arc::default();
    assert_eq!(route.num_nodes(), 0);
    assert_eq!(route.distance_between(1, 2), 0.);
}

#[test]
fn sample_current_path_preserves_the_preferred_side_of_a_junction() {
    let mut route = route();
    let pose = |r: &mut SavedRoute, d| r.sample_at(d, false).unwrap().unwrap();
    assert_eq!(pose(&mut route, -1.).position, [1., 0., 0.]);
    assert_eq!(pose(&mut route, 3.).index, 1);
    let before = pose(&mut route, 4.);
    assert_eq!(before.index, 1);
    assert_eq!(before.direction, [0., 0., 1.]);
    assert_eq!(pose(&mut route, 5.).position, [2., 0., 4.]);
    let after = pose(&mut route, 4.);
    assert_eq!(after.index, 2);
    assert_eq!(after.direction, [1., 0., 0.]);
    assert_eq!(before.position, after.position);
    assert_eq!(pose(&mut route, 7.).position, [3., 0., 4.]);
}

#[test]
fn sample_route_uses_local_indices_including_turns_and_cyclic_paths() {
    let mut route = route();
    let second = &mut Arc::make_mut(&mut route.plan.subpaths)[1];
    for node in &mut second.nodes {
        node.point[0] += 10.;
    }
    let pose = |r: &mut SavedRoute, d| r.sample_at(d, true).unwrap().unwrap();
    assert_eq!(pose(&mut route, 6.).position, [3., 0., 4.]);
    assert_eq!(pose(&mut route, 6. + 1. / 65536.).position, [3., 0., 4.]);
    assert_eq!(pose(&mut route, 6. + 2. / 65536.).index, 0);
    assert_eq!(pose(&mut route, 7.).position, [11., 0., 1.]);
    assert_eq!(pose(&mut route, 20.).position, [13., 0., 4.]);
    route.set_loop_start(0);
    route.plan.following = Some(1);
    assert_eq!(pose(&mut route, 7.).position, [1., 0., 1.]);
    route.plan.following = Some(2);
    let empty = route.sample_at(0., false).unwrap().unwrap();
    assert_eq!(empty.index, usize::MAX);
    assert_eq!(empty.position, [0.; 3]);
    route.plan.following = None;
    assert_eq!(route.sample_at(0., true), Ok(None));
}

#[test]
fn split_before_route_end_skips_shorter_tail_paths_without_moving_the_cursor() {
    let mut route = route();
    route.create_segment_before_route_end(18.);
    assert_eq!(route.num_segments(), 2);
    route.create_segment_before_route_end(9.);
    assert_eq!(route.num_segments(), 3);
    assert_eq!(route.plan.subpaths[1].nodes[1].segment, 0);
    route.create_segment_before_route_end(3.);
    assert_eq!(route.plan.subpaths[1].nodes[1].segment, 1);
    assert_eq!(route.plan.current_index(), Some(0));
    assert_eq!(route.route_length(), 12.);
}

#[test]
fn group_before_end_counts_back_from_the_last_node_and_only_splits_on_request() {
    let mut route = route();
    let path = &mut Arc::make_mut(&mut route.plan.subpaths)[0];
    path.interests = vec![InterestPoint::on(0), InterestPoint::on(1)];
    for node in &mut path.nodes {
        node.flags = 0x3c;
    }
    let original = Arc::clone(&route.plan.subpaths);
    assert_eq!(route.segment_before(None, 3., false), 0);
    assert_eq!(route.segment_before(None, 3.1, true), 0);
    assert!(Arc::ptr_eq(&route.plan.subpaths, &original));
    assert_eq!(route.segment_before(None, 3., true), 1);
    assert_eq!(route.segment_before(None, 2., true), 1);
    assert_eq!(route.num_segments(), 3);
    let path = &route.plan.subpaths[0];
    assert_eq!(path.interests, [0, 2].map(InterestPoint::on));
    assert_eq!(path.length, original[0].length);
    assert_eq!(
        path.nodes
            .iter()
            .map(|node| (node.segment, node.flags))
            .collect::<Vec<_>>(),
        [(0, 0x30), (1, 0x34), (2, 0x38)]
    );
    assert_eq!(route.plan.subpaths[1], original[1]);
    assert_eq!(original[0].nodes[1].segment, 0);
}

#[test]
fn distance_before_group_starts_at_its_first_node_and_handles_empty_paths() {
    let mut route = route();
    assert_eq!(route.segment_before(Some(0), 0., true), 0);
    assert_eq!(route.segment_before(Some(99), 0., true), 0);
    assert_eq!(route.segment_before(Some(1), 2., true), 1);
    assert_eq!(route.segment_before(Some(2), 3., false), 1);
    assert_eq!(route.segment_before(Some(2), 3.1, false), 0);
    assert_eq!(route.segment_before(Some(2), 0., true), 1);
    assert_eq!(route.num_segments(), 3);
    route.set_loop_start(0);
    route.plan.following = Some(2);
    assert_eq!(route.segment_before(None, 0., true), 0);
    assert_eq!(route.segment_before(Some(0), 0., true), u32::MAX);
    route.plan.subpaths = Arc::default();
    assert_eq!(route.segment_before(Some(0), 0., true), 0);
}

#[test]
fn indexed_data_keeps_both_halves_of_the_object_and_the_three_portal_coordinates() {
    let route = route();
    assert_eq!(route.num_paths(), 3);
    assert_eq!(route.route_length(), 12.);
    assert_eq!(route.path_length(1), 6.);
    assert_eq!(route.path_length(u32::MAX), 0.);
    let data = route.path_data(0);
    assert_eq!(&data[0..4], &137u32.to_le_bytes());
    assert_eq!(&data[4..8], &[0; 4]);
    assert_eq!(&data[8..16], &0x8944_5544_0331_3223u64.to_le_bytes());
    for (i, v) in [3.5f32, 2.25, 7.25].into_iter().enumerate() {
        assert_eq!(&data[16 + 4 * i..20 + 4 * i], &v.to_le_bytes());
    }
    assert_eq!(&data[28..], &[0; 4]);
    assert_eq!(route.path_data(3), [0; 32]);
}

#[test]
fn group_endpoint_looks_forward_at_a_turn_but_path_orientation_wins_at_the_end() {
    use Vector::*;
    let route = route();
    assert_eq!(route.num_segments(), 2);
    assert_eq!(route.segment_id(1), Ok(0));
    assert_eq!(route.segment_id(2), Ok(1));
    assert_eq!(route.segment_id(3), Err(Unsupported));
    assert_eq!(route.vector(PathStart, 0), Some([1., 0., 0.]));
    assert_eq!(route.vector(PathEnd, 0), Some([3., 0., 4.]));
    assert_eq!(route.vector(PathStartDirection, 0), Some([0., 0., 1.]));
    assert_eq!(route.vector(PathEndDirection, 0), Some([1., 0., 0.]));
    assert_eq!(route.vector(PathEndDirection, 1), Some([0., 0., -1.]));
    assert_eq!(route.vector(SegmentStart, 1), Some([1., 0., 4.]));
    assert_eq!(route.vector(SegmentEnd, 0), Some([1., 0., 4.]));
    assert_eq!(route.vector(SegmentStartDirection, 0), Some([0., 0., 1.]));
    assert_eq!(route.vector(SegmentEndDirection, 0), Some([1., 0., 0.]));
    assert_eq!(route.vector(SegmentEnd, 1), Some([3., 0., 4.]));
    assert_eq!(route.vector(SegmentStart, 15), Some([1., 0., 0.]));
    assert_eq!(route.vector(SegmentEnd, 15), Some([1., 0., 1.]));
    assert_eq!(route.vector(PathEnd, 2), None);
    assert_eq!(route.vector(PathStartDirection, 3), None);
}

#[test]
fn no_current_path_leaves_segment_vectors_unwritten() {
    let route = fixture(None);
    assert_eq!(route.num_paths(), 0);
    assert_eq!(route.num_segments(), 0);
    assert_eq!(route.segment_id(1), Ok(0));
    assert_eq!(route.vector(Vector::SegmentEndDirection, 0), None);
    assert!(!Vector::SegmentEndDirection.clears_missing());
    assert!(Vector::PathEnd.clears_missing());
}
