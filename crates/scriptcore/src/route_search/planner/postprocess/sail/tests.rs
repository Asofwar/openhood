use super::*;
use water::cases::{node, Coast, Probe};

impl SailWorld for Coast {
    fn sail_lot(&self, at: PlanPoint) -> Result<Option<(u64, bool)>, Unsupported> {
        Ok((self.local)(at).map(|special| (77, special)))
    }

    fn sail_room(&self, _: u64, _: PlanPoint) -> Result<u16, Unsupported> {
        Ok(u16::from(self.pool))
    }

    fn sail_host(&self) -> Result<bool, Unsupported> {
        Ok(self.manager.is_some())
    }

    fn sail_open(
        &self,
        at: PlanPoint,
        _: Option<u64>,
        params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        match params.path_type {
            0xe00 => Ok(at.z >= 0.0),
            0x4107 => Ok(params.follower == 0x1_0000_0001),
            _ => Err(Unsupported),
        }
    }
}

#[test]
fn a_protected_start_and_deep_run_shift_the_new_boundary_on_the_second_pass() {
    use crate::route_search::planner::path::test_world::World;
    let world = World {
        sea: 1.,
        enabled: true,
        ..World::default()
    };
    let mut plan = Vec::new();
    let params = PlanParams::default();
    assert_eq!(process(&world, &mut plan, 0x8000, &params), Ok(true));
    assert!(plan.is_empty());
    plan.extend([node(-6., KEEP), node(-4., 1), node(-2., 2)]);
    assert_eq!(process(&world, &mut plan, 0x8000, &params), Ok(true));
    assert_eq!(plan.len(), 3);
    assert_eq!(plan[0], node(-6., KEEP));
    assert_eq!(plan[1].position, [-2.75, 1., 0.]);
    assert_eq!(plan[1].flags, BOAT | 1);
    assert_eq!((plan[1].kind, plan[1].tag), (13, 0xa582));
    assert_eq!(plan[2].flags, BOAT | 2);
}

#[test]
fn sea_depth_uses_strict_thresholds_and_only_probes_open_water_when_needed() {
    let coast = Coast::default();
    let params = PlanParams::default();
    let at =
        |sea, z, check| classify(&coast, point([1., z], 0), sea, true, check, &params).unwrap();
    assert_eq!(at(0., 1., true), 0);
    assert_eq!(at(0.5, 1., true), SHALLOW);
    assert_eq!(at(0.75, 1., true), WADE);
    assert_eq!(at(0.751, 1., true), BOAT);
    assert_eq!(at(1., -1., true), WADE);
    assert_eq!(at(1., -1., false), BOAT);
    let protected = Coast {
        broken: true,
        ..Coast::default()
    };
    for level in [-1, 2] {
        assert_eq!(
            classify(&protected, point([0.; 2], level), 1., true, true, &params),
            Ok(0)
        );
    }
    assert!(protected.probes.borrow().is_empty());
}

#[test]
fn a_water_route_retains_the_full_type_and_follower_for_obstacle_checks() {
    let coast = Coast::default();
    let at = point([1., -1.], 0);
    let mut params = PlanParams {
        path_type: 0x4107,
        follower: 0x1_0000_0001,
        ..Default::default()
    };
    let class = |params: &PlanParams| classify(&coast, at, 1., true, true, params);
    assert_eq!(class(&params), Ok(BOAT));
    params.follower = 1;
    assert_eq!(class(&params), Ok(WADE));
    params.path_type = 0x4400;
    assert_eq!(class(&params), Ok(WADE));
    assert_eq!(params.path_type, 0x4400);
}

#[test]
fn local_water_rooms_and_diving_lots_take_precedence() {
    let mut coast = Coast {
        local: |_| Some(true),
        ..Coast::default()
    };
    let sample = |coast: &Coast, level| {
        classify(
            coast,
            point([0.; 2], level),
            0.,
            true,
            true,
            &PlanParams::default(),
        )
        .unwrap()
    };
    assert_eq!(sample(&coast, 0), 0);
    assert_eq!(sample(&coast, 1), BOAT);
    coast.pool = true;
    assert_eq!(sample(&coast, 1), 0);
    coast.pool = false;
    coast.manager = None;
    assert_eq!(sample(&coast, 1), 0);
    coast.manager = Some((1., 0));
    coast.ground = |_| -2.0;
    coast.local = |_| None;
    coast.pond = |_| Some(1.);
    assert_eq!(sample(&coast, 0), 0);
    assert_eq!(sample(&coast, 1), BOAT);
}

#[test]
fn sea_boundaries_sample_opposite_sides_and_preserve_source_metadata() {
    let coast = Coast {
        ground: |p| {
            if p.x < 2. {
                1.
            } else if p.x < 3. {
                0.25
            } else {
                -2.
            }
        },
        ..Coast::default()
    };
    let mut land = node(0., 1);
    land.object = 0x100000001;
    land.extra = 8;
    let sea = node(4., 2);
    let params = PlanParams::default();
    let out = shoreline(&coast, &[land, sea], 0x8800, &params, 1.).unwrap();
    assert_eq!(out.len(), 3);
    assert_eq!(out[0], land);
    assert_eq!(out[1].position, [3., 7., 0.]);
    assert_eq!(out[1].object, land.object);
    assert_eq!(out[1].extra, land.extra);
    assert_eq!(out[1].flags, BOAT | 0x41);
    assert_eq!((out[1].kind, out[1].tag), (13, 0xa582));
    assert_eq!(out[2].flags, BOAT | 0x42);
    assert!(coast
        .probes
        .borrow()
        .contains(&Probe::Surface(point([3., 0.], 0), true, false)));
    let back = shoreline(&coast, &[sea, land], 0x8000, &params, 1.).unwrap();
    assert_eq!(back.len(), 3);
    assert_eq!(back[1].position, [3., -2., 0.]);
    assert_eq!(back[1].flags, BOAT | 2);
    assert_eq!(back[2], land);
    assert!(coast
        .probes
        .borrow()
        .contains(&Probe::Ground(point([3., 0.], 0), false, true)));
}

#[test]
fn a_shallow_excursion_is_kept_but_crossing_the_margin_discards_it() {
    let coast = Coast {
        ground: |p| {
            if p.x < 1. {
                0.
            } else if p.x < 3. {
                -0.25
            } else {
                -1.
            }
        },
        ..Coast::default()
    };
    let run = |xs: &[f32]| {
        let nodes: Vec<_> = xs.iter().map(|&x| node(x, 0)).collect();
        shoreline(&coast, &nodes, 0x8000, &PlanParams::default(), 0.).unwrap()
    };
    let excursion = run(&[0., 2., 0.]);
    assert!(excursion.contains(&node(2., SHALLOW)));
    assert_eq!(excursion.last(), Some(&node(0., 0)));
    let crossing = run(&[0., 2., 4.]);
    assert!(!crossing.contains(&node(2., SHALLOW)));
    assert_eq!(crossing.last().unwrap().flags, BOAT);
    assert_eq!(run(&[0., 2.]).last(), Some(&node(2., SHALLOW)));
}

#[test]
fn start_surface_controls_the_first_check_and_keep_bypasses_height_queries() {
    let coast = Coast {
        ground: |_| -1.0,
        ..Coast::default()
    };
    let mut first = node(0., 0);
    first.position[2] = -1.;
    let params = PlanParams::default();
    let out = shoreline(&coast, &[first], 0x1000_8000, &params, 0.).unwrap();
    assert_eq!(out[0].flags, BOAT);
    assert_eq!(
        coast.probes.borrow()[0],
        Probe::Ground(point([0., -1.], 0), true, false)
    );
    let broken = Coast {
        broken: true,
        ..Coast::default()
    };
    assert_eq!(
        shoreline(&broken, &[first], 0x8000, &params, 0.),
        Err(Unsupported)
    );
    first.flags = KEEP;
    assert_eq!(
        shoreline(&broken, &[first], 0x8000, &params, 0.),
        Ok(vec![first])
    );
}

#[test]
fn boat_entry_walks_multiple_segments_and_uses_the_last_lower_sample() {
    let coast = Coast::default();
    let nodes = [
        node(-1., 0),
        node(0., BOAT),
        node(2., BOAT | 1),
        node(4., BOAT),
    ];
    let result = move_entry(&coast, &nodes).unwrap();
    assert_eq!(
        result,
        [
            nodes[0],
            PlanNode {
                position: [3.2421875, 7., 0.],
                ..nodes[2]
            },
            nodes[3]
        ]
    );
    assert_eq!(move_entry(&coast, &nodes[1..]).unwrap(), nodes[1..]);
    assert_eq!(move_entry(&coast, &nodes[..2]).unwrap(), [nodes[0]]);
    assert!(move_entry(&coast, &[]).unwrap().is_empty());
}

#[test]
fn the_distance_uses_both_horizontal_axes_and_ignores_elevation() {
    let coast = Coast::default();
    let mut diagonal = node(3., BOAT);
    diagonal.position = [3., -25., 4.];
    let nodes = [node(-1., 0), node(0., BOAT), diagonal];
    let result = move_entry(&coast, &nodes).unwrap();
    // The last lower fraction for 3.25 / 5 is 332 out of 512 steps.
    assert_eq!(result[1].position, [1.9453125, 7., 2.59375]);
    assert_eq!(result[2], diagonal);
}

#[test]
fn a_lot_boundary_or_short_run_ends_the_shift_before_the_distance_limit() {
    let coast = Coast {
        local: |p| (p.x >= 4.).then_some(false),
        ..Coast::default()
    };
    let nodes = [node(-1., 0), node(0., BOAT), node(2., BOAT), node(4., BOAT)];
    assert_eq!(
        move_entry(&coast, &nodes).unwrap(),
        [nodes[0], nodes[2], nodes[3]]
    );
    assert_eq!(
        move_entry(&coast, &nodes[..3]).unwrap(),
        [nodes[0], nodes[1], nodes[2]]
    );
    let end = node(2.5, 0);
    let short = [nodes[0], nodes[1], nodes[2], end];
    assert_eq!(
        move_entry(&coast, &short).unwrap(),
        [nodes[0], nodes[2], end]
    );
    assert!(coast.probes.borrow().is_empty());
}
