use super::segments::{close_route, fill_subpath};
use super::*;
use crate::route_search::planner::{job::SubPathRecord, RoutingJob};

fn plan(points: &[[f32; 3]]) -> PathPlan {
    PathPlan {
        nodes: points
            .iter()
            .map(|&position| PlanNode {
                position,
                ..PlanNode::default()
            })
            .collect(),
    }
}

fn build(plan: &PathPlan, previous: usize, record: &SubPathRecord) -> RoutingPath {
    let job = RoutingJob {
        starts: &[],
        goals: &[],
        options: [0; 2],
        follower: 0,
        path_type: 0,
    };
    let mut path = RoutingPath::default();
    assert_eq!(
        fill_subpath(&(), &job, plan, previous, record, 0, &mut path),
        Ok(true)
    );
    path
}

#[test]
fn segment_length_and_direction_share_the_radial_reciprocal() {
    let input = plan(&[[0.; 3], [0.0625, 0., 15.3125]]);
    let out = build(
        &input,
        0,
        &SubPathRecord {
            end: 2,
            ..Default::default()
        },
    );
    let [dx, dy, dz, inverse] = crate::route_search::radial::normalize([0.0625, 0., 15.3125, 1.]);
    assert_eq!(out.nodes[0].direction, [dx, dy, dz, dx]);
    assert_eq!(
        out.nodes[0].length,
        (15.3125 * 15.3125 + 0.0625 * 0.0625) * inverse
    );
    assert_eq!(out.nodes[1].start_distance, out.nodes[0].length);
}

#[test]
fn repeated_points_keep_their_flags_and_look_past_the_run() {
    let mut input = plan(&[
        [1.0, 0.0, 1.0],
        [4.0, 4.0, 1.0],
        [4.0, 4.0, 1.0],
        [4.0, 4.0, 7.0],
    ]);
    input.nodes[1].flags = 7;
    let record = SubPathRecord {
        end: 3,
        hash: 12,
        fields: [8, 7],
        vector: [2.0; 4],
        keep_value: true,
    };
    let out = build(&input, 0, &record);
    assert_eq!(out.nodes.len(), 3);
    assert_eq!(out.hash, 12);
    assert_eq!(out.fields, [8, 7]);
    assert_eq!(out.vector, [2.0; 4]);
    assert_eq!(out.nodes[0].point, [1.0, 0.0, 1.0, 1.0]);
    // The two reciprocal refinements can leave 25 * inverse one ULP below 5.
    let [dx, dy, _, inverse] = crate::route_search::radial::normalize([3., 4., 0., 1.]);
    let length = 25. * inverse;
    assert_eq!(out.nodes[0].length, length);
    assert_eq!(out.nodes[0].direction, [dx, dy, 0., dx]);
    assert_eq!(out.nodes[1].flags, 0x30);
    assert_eq!(out.nodes[1].start_distance, length);
    // Both copies look ahead to the same six-metre segment. Its normalized
    // Z can differ from the mathematical unit vector by one f32 step.
    let [_, _, dz, inverse_z] = crate::route_search::radial::normalize([0., 0., 6., 1.]);
    let extension = 36. * inverse_z;
    assert!((dz - 1.).abs() <= f32::EPSILON);
    assert!((extension - 6.).abs() <= 6. * f32::EPSILON);
    assert_eq!(out.nodes[1].direction, [0., 0., dz, 0.]);
    assert_eq!(out.nodes[1].length, 0.0);
    assert_eq!(out.nodes[2].direction, out.nodes[1].direction);
    assert_eq!(out.nodes[2].start_distance, length);
    assert_eq!(out.nodes[2].length, extension);
    assert_eq!(out.length, length + extension);
    // The horizontal tangent is normalized twice more for the quaternion.
    // Even on +Z its scalar can land on the f32 immediately below one.
    let [x, y, z, w] = out.rotation;
    assert_eq!([x, y, z], [0.; 3]);
    assert!(w == 1. || w.to_bits() == 1_f32.to_bits() - 1, "w = {w}");
    let no_extension = build(
        &input,
        1,
        &SubPathRecord {
            keep_value: false,
            ..record
        },
    );
    assert_eq!(no_extension.length, 0.0);
    assert_eq!(no_extension.nodes[0].point, [4.0, 4.0, 1.0, 4.0]);
}

#[test]
fn closed_path_marks_whole_groups_cut_three_metres_before_last_node() {
    let input = plan(&[[0.0; 3], [1.0, 0.0, 0.0], [3.0, 0.0, 0.0], [4.0, 0.0, 0.0]]);
    let mut path = build(
        &input,
        0,
        &SubPathRecord {
            end: 4,
            ..Default::default()
        },
    );
    assert_eq!(path.nodes[3].direction, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(path.nodes[3].length, 0.0);
    assert!((path.rotation[1] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    assert_eq!(close_route(&(), &mut path), Ok(()));
    assert_eq!(
        path.nodes
            .iter()
            .map(|n| (n.segment, n.flags))
            .collect::<Vec<_>>(),
        [(0, 4), (1, 8), (1, 8), (1, 8)]
    );
    assert_eq!(path.length, 4.0);
}

#[test]
fn empty_run_fails_and_singleton_has_default_forward_direction() {
    let input = plan(&[[0.0; 3]]);
    let mut path = build(
        &input,
        0,
        &SubPathRecord {
            end: 1,
            ..Default::default()
        },
    );
    assert_eq!(path.nodes[0].direction, [0.0, 0.0, 1.0, 0.0]);
    close_route(&(), &mut path).unwrap();
    assert_eq!(path.nodes[0].flags, 8);
    let job = RoutingJob {
        starts: &[],
        goals: &[],
        options: [0; 2],
        follower: 0,
        path_type: 0,
    };
    assert_eq!(
        fill_subpath(
            &(),
            &job,
            &input,
            1,
            &SubPathRecord {
                end: 1,
                ..Default::default()
            },
            0,
            &mut path
        ),
        Ok(false)
    );
}

fn split(input: &mut PathPlan, options: [u64; 2]) -> Vec<SubPathRecord> {
    super::split::runs(input, options, |_| Ok(None)).unwrap()
}

fn hashes(records: &[SubPathRecord]) -> Vec<(usize, u32, bool)> {
    records
        .iter()
        .map(|r| (r.end, r.hash, r.keep_value))
        .collect()
}

#[test]
fn normal_run_stops_before_the_marker_and_unsplit_uses_all_points() {
    let mut input = plan(&[[0.0; 3], [3.0, 0.0, 0.0], [3.0, 0.0, 0.0]]);
    assert_eq!(
        hashes(&split(&mut input, [0, 0])),
        [(2, 0xC660_0B67, false)]
    );
    assert_eq!(segments::first_node(&(), &input), 0);
    assert_eq!(segments::node_end(&(), &input), 3);
}

#[test]
fn vehicle_start_discards_leading_nodes_and_keeps_a_terminal_marker() {
    let mut input = plan(&[[0.0; 3], [1.0; 3], [2.0; 3], [3.0; 3], [4.0; 3]]);
    for n in &mut input.nodes[1..3] {
        n.kind = 1;
        n.tag = 0x347C;
    }
    let mut mixed = input.clone();
    assert_eq!(
        hashes(&split(&mut input, [0x20, 0])),
        [(2, 0xF00E_2192, false)]
    );
    assert_eq!(input.nodes.len(), 3);
    assert_eq!(input.nodes[0].position, [1.0; 3]);
    assert_eq!(input.nodes[2].position, [3.0; 3]);
    assert_eq!(
        hashes(&split(&mut mixed, [(1 << 59) | 0x10, 0])),
        [
            (1, 0xC660_0B67, false),
            (3, 0x8A86_3E32, false),
            (4, 0xC660_0B67, false)
        ]
    );
}

#[test]
fn water_runs_change_only_when_the_matching_option_is_enabled() {
    let mut input = plan(&[[0.0; 3]; 6]);
    input.nodes[0].kind = 6;
    input.nodes[0].flags = 0x100;
    input.nodes[1].flags = 0x100;
    input.nodes[2].flags = 0x80;
    input.nodes[2].kind = 13;
    input.nodes[3].flags = 0x200;
    input.nodes[4].kind = 7;
    assert_eq!(
        hashes(&split(&mut input, [0, 0])),
        [(5, 0xC660_0B67, false)]
    );
    assert_eq!(
        hashes(&split(&mut input, [(1 << 60) | (1 << 61), 0])),
        [
            (2, 0x9A00_B7CC, false),
            (3, 0xE99B_65D5, false),
            (4, 0x89A9_F6D7, false),
            (5, 0xC660_0B67, false)
        ]
    );
}

#[test]
fn ordinary_transition_marks_the_approach_and_carries_owner_and_point() {
    let mut input = plan(&[
        [0.0; 3],
        [1.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [6.0, 0.0, 0.0],
        [8.0, 0.0, 0.0],
        [8.0, 0.0, 0.0],
    ]);
    input.nodes[4].kind = 2;
    input.nodes[4].object = 0xBEEF_AAA1_8765_4321;
    input.nodes[5].kind = 3;
    let mut long = input.clone();
    let records = split(&mut input, [0; 2]);
    assert_eq!(
        hashes(&records),
        [
            (3, 0xC660_0B67, true),
            (4, 0x5066_0D52, true),
            (5, 0x443F_45CE, true),
            (7, 0xC660_0B67, false)
        ]
    );
    assert_eq!(records[1].fields, [0x8765_4321, 0xBEEF_AAA1]);
    assert_eq!(records[2].fields, records[1].fields);
    assert_eq!(records[2].vector, [4.0, 0.0, 0.0, 4.0]);
    let records = super::split::runs(&mut long, [0; 2], |_| Ok(Some((0x1_0000, false)))).unwrap();
    assert_eq!(records[0].end, 2);
}

#[test]
fn compact_transition_removes_inner_points() {
    let mut input = plan(&[[0.0; 3], [1.0; 3], [2.0; 3], [3.0; 3], [4.0; 3], [5.0; 3]]);
    input.nodes[1].kind = 2;
    input.nodes[1].tag = 0xB0C2;
    input.nodes[3].kind = 3;
    input.nodes[3].tag = 0xB0C2;
    let records = split(&mut input, [0; 2]);
    assert_eq!(
        hashes(&records),
        [(2, 0x5066_0D52, false), (4, 0xC660_0B67, false)]
    );
    assert_eq!(input.nodes.len(), 5);
    assert_eq!(input.nodes[2].position, [3.0; 3]);
}

#[test]
fn continuation_depends_on_both_current_and_next_path_type() {
    let [walk, approach, special, swim, surface, extra, sail, road, alternate, portal] = [
        0xC660_0B67,
        0x5066_0D52,
        0xE15C_AFC5,
        0x9A00_B7CC,
        0xE99B_65D5,
        0x89A9_F6D7,
        0x8D43_950A,
        0xF00E_2192,
        0x8A86_3E32,
        0x443F_45CE,
    ]
    .map(|hash| RoutingPath {
        hash,
        ..Default::default()
    });
    for path in [
        &walk, &approach, &special, &swim, &surface, &extra, &road, &alternate, &portal,
    ] {
        assert!(path.continues_to(&portal));
        for blocked in [&sail, &road, &alternate] {
            assert!(!path.continues_to(blocked));
        }
    }
    assert!(sail.continues_to(&sail));
    assert!(!sail.continues_to(&portal));
    assert!(walk.continues_to(&walk));
    assert!(walk.continues_to(&approach));
    assert!(!approach.continues_to(&walk));
    assert!(!approach.continues_to(&approach));
    assert!(!special.continues_to(&approach));
    assert!(!special.continues_to(&special));
    assert!(!special.continues_to(&walk));
    assert!(!swim.continues_to(&approach));
    assert!(swim.continues_to(&walk));
    assert!(!surface.continues_to(&approach));
    assert!(extra.continues_to(&approach));
    for blocked in [&special, &surface, &extra] {
        assert!(!walk.continues_to(blocked));
        assert!(!blocked.continues_to(&walk));
    }
}
