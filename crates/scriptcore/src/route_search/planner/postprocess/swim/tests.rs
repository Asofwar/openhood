use super::super::water::cases::{node, Coast, Probe};
use super::*;

fn flags(nodes: &[PlanNode]) -> Vec<u16> {
    nodes.iter().map(|n| n.flags).collect()
}

fn line(points: &[(f32, u16)]) -> Vec<PlanNode> {
    points.iter().map(|&(x, f)| node(x, f)).collect()
}

#[test]
fn only_short_boat_runs_get_marked_and_the_end_flags_are_independent() {
    let world = Coast {
        ground: |p| if p.x == 2.0 || p.x == 6.0 { 1.0 } else { 0.0 },
        manager: Some((2.0, 0)),
        ..Coast::default()
    };
    let run = |settings| {
        let mut nodes = line(&[
            (0.0, 1),
            (1.0, 0),
            (2.0, 0),
            (3.0, 0),
            (5.0, 0),
            (6.0, 0),
            (7.0, 2),
        ]);
        mark_runs(&world, &mut nodes, settings, 1.0).unwrap();
        flags(&nodes)
    };
    assert_eq!(run(0), [0x2001, 0x2000, 0, 0, 0, 0, 0x2002]);
    assert_eq!(run(1 << 30), [1, 0, 0, 0, 0, 0, 0x2002]);
    assert_eq!(run(1 << 31), [0x2001, 0x2000, 0, 0, 0, 0, 2]);
}

#[test]
fn marked_boat_nodes_do_not_probe_the_ground() {
    let world = Coast {
        broken: true,
        ..Coast::default()
    };
    let mut nodes = [node(0.0, 0), node(1.0, 0), node(2.0, 0)];
    for (n, number) in nodes.iter_mut().zip([19, 20, 21]) {
        n.data = number;
    }
    mark_runs(&world, &mut nodes, 0, 1.0).unwrap();
    assert_eq!(flags(&nodes), [0x2000; 3]);
    assert!(world.probes.borrow().is_empty());
    nodes[0].data = 18;
    assert!(mark_runs(&world, &mut nodes, 0, 1.0).is_err());
}

#[test]
fn crossing_from_dry_ground_to_swimming_inserts_two_borders_and_a_midpoint() {
    let world = Coast {
        ground: |p| {
            if p.x < 1.0 {
                2.0
            } else if p.x < 3.0 {
                1.0
            } else {
                0.0
            }
        },
        ..Coast::default()
    };
    let mut nodes = line(&[(0.0, 2), (4.0, 4)]);
    nodes[0].object = 21;
    nodes[1].object = 22;
    depth::classify(&world, &mut nodes, 0, 2.0, 1.5).unwrap();
    assert_eq!(
        nodes.iter().map(|n| n.position[0]).collect::<Vec<_>>(),
        [0.0, 0.9921875, 1.0, 1.9990234, 2.9980469, 3.0039063, 4.0]
    );
    assert_eq!(
        nodes.iter().map(|n| n.position[1]).collect::<Vec<_>>(),
        [9.0, 7.0, 1.0, 1.0, 1.0, 7.0, 9.0]
    );
    assert_eq!(flags(&nodes), [2, 0, 0x82, 0x82, 0x82, 0x104, 0x104]);
    assert_eq!(
        nodes.iter().map(|n| n.object).collect::<Vec<_>>(),
        [21, 21, 21, 21, 21, 22, 22]
    );
}

#[test]
fn a_water_start_disables_bridge_probes_and_pond_planning_uses_the_sea() {
    let world = Coast {
        pond: |_| Some(7.0),
        ..Coast::default()
    };
    let mut nodes = vec![node(1.0, 2)];
    depth::classify(&world, &mut nodes, 0x1800_0000, 0.5, 1.5).unwrap();
    assert_eq!(flags(&nodes), [0x1002]);
    assert!(matches!(
        world.probes.take()[0],
        Probe::Ground(_, true, false)
    ));
    nodes[0].kind = 13;
    depth::classify(&world, &mut nodes, 0, 0.0, 1.5).unwrap();
    assert!(world.probes.borrow().is_empty());
    assert_eq!(flags(&nodes), [0x1002]);
}

#[test]
fn regrouping_replaces_all_flags_and_keeps_the_distances_of_the_original_runs() {
    let mut path = line(&[
        (0.0, SWIM | 1),
        (1.0, WADE | 2),
        (5.0, WADE),
        (11.0, SWIM),
        (12.01, WADE),
    ]);
    depth::regroup(&mut path);
    assert_eq!(flags(&path), [WADE, SWIM, SWIM, SWIM, WADE]);
    let mut path = line(&[(0.0, WADE), (0.25, SWIM), (1.26, WADE), (11.27, SWIM)]);
    depth::regroup(&mut path);
    assert_eq!(flags(&path), [WADE, SWIM, WADE, SWIM]);
    let mut path = line(&[(0.0, 0), (0.25, SWIM), (0.5, WADE), (0.75, WADE)]);
    depth::regroup(&mut path);
    assert_eq!(flags(&path), [0, SWIM, WADE, WADE]);
}

#[test]
fn final_approach_interpolates_to_the_portal_and_rechecks_the_last_node() {
    let world = Coast {
        ground: |_| 4.0,
        ..Coast::default()
    };
    let mut path = line(&[(0.0, 1), (1.0, WADE), (2.0, WADE)]);
    path[2].kind = 2;
    assert_eq!(finish(&world, &mut path), Ok(true));
    assert_eq!(
        path.iter().map(|n| n.kind).collect::<Vec<_>>(),
        [0, 0, 12, 12, 12]
    );
    assert_eq!(path[1].position, [0.9, 4.0, 0.0]);
    assert_eq!(path[3].position, [1.9, 4.0, 0.0]);
    assert_eq!(flags(&path), [1, 1, WADE, WADE, WADE]);
    let mut path = line(&[(0.0, 1), (0.1, SWIM), (0.3, SWIM)]);
    path[2].kind = 2;
    path[2].position[1] = 7.25;
    world.probes.take();
    finish(&world, &mut path).unwrap();
    assert_eq!(path.len(), 4);
    assert_eq!(path[2].position[1], 7.25);
    assert!(world.probes.borrow().is_empty());
}

const OWNER: u64 = 0x1_0000_0042;

#[test]
fn deep_water_entry_uses_the_first_far_node_and_moves_the_approach() {
    let world = Coast::default();
    let mut plan = line(&[
        (0.0, WADE),
        (1.0, WADE),
        (1.1, SWIM),
        (1.5, SWIM),
        (3.1, SWIM),
    ]);
    plan[4].extra = 17;
    let path = portals::pair(&world, &plan, OWNER, 0.5, 0.75).unwrap();
    assert_eq!(
        path.iter().map(|n| n.kind).collect::<Vec<_>>(),
        [0, 0, 0, 2, 3, 0]
    );
    assert_eq!(path[1].position, [0.9_f32 - 0.1, 0.0, 0.0]);
    assert_eq!(path[2].position, [0.9, 0.0, 0.0]);
    assert_eq!(path[3].position, plan[1].position);
    assert_eq!(path[4].position, [1.6, 9.0, 0.0]);
    assert_eq!(path[4].extra, 17);
    assert!(path[3..5]
        .iter()
        .all(|n| n.object == OWNER && n.tag == 0xB0C2));
    assert_eq!(path[5], plan[4]);
}

#[test]
fn leaving_deep_water_replaces_only_the_near_tail() {
    let world = Coast {
        pond: |_| Some(8.25),
        ..Coast::default()
    };
    let mut plan = line(&[
        (0.0, SWIM),
        (2.0, SWIM),
        (2.5, SWIM),
        (3.0, SWIM),
        (3.25, WADE),
        (4.0, WADE),
    ]);
    plan[1].kind = 8;
    plan[1].cost = 20.0;
    let path = portals::pair(&world, &plan, OWNER, 0.5, 0.75).unwrap();
    assert_eq!(
        path.iter().map(|n| n.kind).collect::<Vec<_>>(),
        [0, 0, 0, 2, 3, 0]
    );
    assert_eq!(path[1].position, [2.0, 9.0, 0.0]);
    assert_eq!(path[2].position, [2.4, 8.25, 0.0]);
    assert_eq!(path[3].position, [2.5, 9.0, 0.0]);
    assert_eq!(path[3].cost, 20.0);
    assert_eq!(path[4].position, plan[4].position);
    assert_eq!(flags(&path), [SWIM, SWIM, SWIM, SWIM, WADE, WADE]);
    assert_eq!(path[5], plan[5]);
    assert_eq!(
        portals::pair(&world, &plan[3..], OWNER, 0.5, 0.75).unwrap(),
        &plan[3..]
    );
}

#[test]
fn an_unfinished_water_entry_retries_long_radii_or_extends_the_last_direction() {
    let world = Coast::default();
    let plan = line(&[(0.0, WADE), (1.0, SWIM), (2.0, SWIM)]);
    let retry = portals::pair(&world, &plan, OWNER, 3.719, 1.621).unwrap();
    assert_eq!(
        retry,
        portals::pair(&world, &plan, OWNER, 0.595, 0.888).unwrap()
    );
    assert_eq!(retry[1].position[0], 1.0 + 0.595);
    let mut plan = line(&[(0.0, WADE), (1.0, SWIM), (1.5, SWIM | 4)]);
    plan[2].kind = 7;
    let path = portals::pair(&world, &plan, OWNER, 0.5, 0.75).unwrap();
    assert_eq!(path.iter().map(|n| n.kind).collect::<Vec<_>>(), [2, 3, 7]);
    assert_eq!(path[1].position, [1.5, 9.0, 0.0]);
    assert_eq!(path[2].position, [1.75, 9.0, 0.0]);
    assert_eq!(flags(&path), [WADE, SWIM | 4, SWIM | 4]);
}

#[test]
fn absent_manager_stops_after_classification_while_a_bad_probe_is_an_error() {
    let mut world = Coast {
        manager: None,
        ..Coast::default()
    };
    let mut plan = line(&[(0.0, 0), (1.0, 0)]);
    let params = PlanParams {
        water: [1.0, 0.5, 1.0],
        ..PlanParams::default()
    };
    assert_eq!(process_water(&world, &mut plan, 0, &params, 2.0), Ok(false));
    assert_eq!(flags(&plan), [SWIM, SWIM]);
    world.broken = true;
    assert!(process_water(&world, &mut plan, 0, &params, 2.0).is_err());
}

#[test]
fn diagonal_route_keeps_the_ocean_pair_through_all_water_stages() {
    let world = Coast {
        ground: |p| if p.x < 1.0 { 1.0 } else { 0.0 },
        ..Coast::default()
    };
    let params = PlanParams {
        water: [1.5, 0.5, 1.0],
        ..PlanParams::default()
    };
    let mut path = line(&[(0.0, 0), (4.0, 0)]);
    path[1].position[2] = 3.0;
    path[1].kind = 7;
    mark_runs(&world, &mut path, 0, 2.0).unwrap();
    assert_eq!(process_water(&world, &mut path, 0, &params, 2.0), Ok(true));
    assert_eq!(finish(&world, &mut path), Ok(true));
    let pair = path.windows(3).find(|w| w[1].kind == 2).unwrap();
    assert_eq!([pair[0].kind, pair[1].kind, pair[2].kind], [12, 2, 3]);
    assert_eq!(pair[1].position, [0.9921875, 1.0, 0.7441406]);
    // Rounding 0.5 / 3.75 before scaling the delta puts X one ULP above 1.4.
    assert_eq!(pair[2].position, [1.4000001, 9.0, 1.05]);
    assert_eq!(pair[1].flags, WADE | 0x2000);
    assert_eq!(pair[2].flags, SWIM | 0x2000);
    assert_eq!(pair[1].object, OWNER);
    assert_eq!(pair[2].object, OWNER);
    assert_eq!(path.last().unwrap().kind, 7);
}

#[test]
fn reciprocal_root_uses_the_input_bin_and_twelve_output_fraction_bits() {
    for (value, bits) in [
        (1.0, 0x3f7f_f000),
        (1.0009766, 0x3f7f_d000),
        (2.0, 0x3f34_f800),
        (3.0, 0x3f13_c800),
        (10.0, 0x3ea1_e000),
    ] {
        assert_eq!(portals::estimate(value).to_bits(), bits);
    }
}
