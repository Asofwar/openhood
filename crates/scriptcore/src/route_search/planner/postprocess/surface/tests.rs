use super::water::cases::{node, Coast, Probe};
use super::*;

impl SurfaceWorld for Coast {
    fn basement(&self, p: PlanPoint) -> Result<bool, Unsupported> {
        Ok(p.level < 0 && p.x == 1.0)
    }
    fn special_lot(&self, p: PlanPoint) -> Result<bool, Unsupported> {
        Ok(p.z == 100.0)
    }
}

#[test]
fn node_flags_and_basements_choose_distinct_surface_queries() {
    let t = Coast::default();
    // Keep the abrupt first height change below the horizontal sampling threshold.
    let mut nodes = vec![
        node(0.0, 0x1080),
        node(0.04, 0x600),
        node(0.2, 0x300),
        node(0.3, 0x900),
        node(1.0, 0),
    ];
    nodes[4].level = -1;
    assert_eq!(apply(&t, &mut nodes, 5.0, 1.25, true), Ok(true));
    assert_eq!(
        nodes.iter().map(|n| n.position[1]).collect::<Vec<_>>(),
        [3.75, 7.0, 7.0, 7.0, 0.0]
    );
    let p = |x| point([x, 0.0], 0);
    assert_eq!(
        t.probes.borrow().as_slice(),
        [
            Probe::Ground(p(0.0), true, false),
            Probe::Surface(p(0.04), true, true),
            Probe::Surface(p(0.2), false, true),
            Probe::Surface(p(0.3), false, true),
            Probe::Ground(point([1.0, 0.0], -1), true, false),
        ]
    );
}

#[test]
fn a_midpoint_inherits_only_the_selected_fields_from_its_destination() {
    let t = Coast {
        pond: |p| Some(if p.x == 0.75 { 7.125 } else { 7.0 }),
        ..Coast::default()
    };
    let mut goal = node(1.5, 0x6048);
    goal.kind = 7;
    goal.cost = 5.0;
    goal.height = 9.0;
    goal.weight = 0.25;
    goal.object = 0x555;
    goal.data = 4;
    goal.tag = 0x678;
    goal.indices = [1, 2, 3];
    let mut nodes = vec![node(0.0, 0), goal];
    assert_eq!(apply(&t, &mut nodes, 0.0, 0.5, true), Ok(true));
    assert_eq!(nodes.len(), 3);
    assert_eq!(
        nodes[1],
        PlanNode {
            position: [0.75, 7.125, 0.0],
            flags: 2,
            cost: 5.0,
            height: 9.0,
            weight: 0.25,
            tag: 0x678,
            ..PlanNode::default()
        }
    );
    assert_eq!(nodes[2].object, 0x555);
}

#[test]
fn the_error_threshold_is_strict_and_a_two_unit_span_uses_one_midpoint() {
    let t = Coast {
        pond: |p| Some(if p.x == 1.0 { 7.0625 } else { 7.0 }),
        ..Coast::default()
    };
    let mut nodes = vec![node(0.0, 0), node(2.0, 0)];
    assert_eq!(apply(&t, &mut nodes, 0.0, 0.5, true), Ok(true));
    assert_eq!(nodes.len(), 2);
    assert_eq!(t.probes.borrow().len(), 3);
}

#[test]
fn long_spans_are_subdivided_before_testing_their_halves() {
    let t = Coast {
        pond: |p| Some(if p.x == 1.5 { 7.125 } else { 7.0 }),
        ..Coast::default()
    };
    let mut nodes = vec![node(0.0, 0), node(3.0, 0)];
    assert_eq!(apply(&t, &mut nodes, 0.0, 0.5, true), Ok(true));
    assert_eq!(nodes.len(), 3);
    assert_eq!(nodes[1].position, [1.5, 7.125, 0.0]);
    let probes = t.probes.borrow();
    let tested: Vec<_> = probes
        .iter()
        .filter_map(|p| match p {
            Probe::Surface(p, _, _) => Some(p.x),
            _ => None,
        })
        .collect();
    assert_eq!(tested, [0.0, 3.0, 1.5, 0.75, 2.25]);
}

#[test]
fn portal_and_boat_transitions_do_not_admit_intermediate_samples() {
    for (from, to, flag, z) in [
        (2, 0, 0, 0.0),
        (0, 3, 0, 0.0),
        (0, 0, 0x800, 0.0),
        (0, 0, 0, 100.0),
    ] {
        let t = Coast::default();
        let mut nodes = vec![node(0.0, 0), node(10.0, flag)];
        nodes[0].kind = from;
        nodes[1].kind = to;
        nodes[0].position[2] = z;
        nodes[1].position[2] = z;
        assert_eq!(apply(&t, &mut nodes, 0.0, 0.5, true), Ok(true));
        assert_eq!(t.probes.borrow().len(), 2);
    }
}

#[test]
fn shallow_water_uses_the_ground_at_the_inserted_point() {
    let t = Coast::default();
    let mut nodes = vec![node(0.0, 0x80), node(1.5, 0x80)];
    assert_eq!(apply(&t, &mut nodes, 0.75, 0.5, true), Ok(true));
    assert_eq!(nodes[0].position[1], 0.25);
    assert_eq!(nodes[1].position, [0.75, 0.0, 0.0]);
    assert_eq!(nodes[1].flags, 0x82);
}

#[test]
fn exhausted_refinement_retains_only_projected_original_points() {
    let t = Coast::default();
    let mut nodes = vec![node(0.0, 0), node(8192.0, 0)];
    assert_eq!(apply(&t, &mut nodes, 0.0, 0.5, true), Ok(false));
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0].position[1], 7.0);
    assert_eq!(nodes[1].position[1], 7.0);
}

#[test]
fn an_unavailable_floor_is_distinct_from_a_refinement_failure() {
    let t = Coast {
        broken: true,
        ..Coast::default()
    };
    let mut nodes = vec![node(0.0, 0)];
    assert_eq!(apply(&t, &mut nodes, 0.0, 0.5, false), Err(Unsupported));
}
