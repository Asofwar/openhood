use proptest::prelude::*;

use super::*;
use crate::speedtree::recipe::{Bumps, ControlPoint, Curve, Flares, FrondRule, Roots};

fn flat(value: f32, variance: f32) -> Curve {
    let point = |x| ControlPoint {
        at: [x, 1.],
        tangent: [1., 0.],
        reach: 0.1,
    };
    Curve {
        range: [0., value],
        variance,
        points: vec![point(0.), point(1.)],
    }
}

/// Straight shoots without any deviation, 4 children on the upper half.
fn level(length: f32, start_angle: f32) -> Level {
    Level {
        disturbance: flat(1., 0.),
        gravity: flat(0., 0.),
        flexibility: flat(0., 0.),
        flexibility_profile: flat(0., 0.),
        length: flat(length, 0.),
        radius: flat(length / 10., 0.),
        radius_profile: flat(1., 0.),
        start_angle: flat(start_angle, 0.),
        gravity_profile: flat(1., 0.),
        sides: 6,
        segments: 4,
        children: [0.5, 1.],
        frequency: 4.,
        twist: (0., flat(0., 0.)),
        same_twist: true,
        least_detail: [1.; 2],
        flares: Flares {
            count: 0,
            balance: 1.,
            segment_exponent: 1.,
            angle: [30., 0.],
            angle_exponent: 1.,
            distance: [1., 0.],
            length: [0.5, 0.],
            length_exponent: 1.,
        },
        sides_profile: flat(1., 0.),
        bumps: Bumps {
            height: 0.,
            along: 0.,
            around: 0.,
            noise: 0.,
            profile: flat(1., 0.),
        },
        density: flat(1., 0.),
        prune: 0.,
        prune_ancestor: 0,
        snap: None,
    }
}

/// A trunk as long as the plant, 4 branches and the level of the leaves.
fn plant() -> Recipe {
    let details = Details {
        count: 1,
        shares: [1.; 2],
        random: 0.,
        large: 0.,
    };
    Recipe {
        seed: 7,
        flare_seed: 1,
        size: [10., 0.],
        bark: String::new(),
        levels: vec![level(1., -90.), level(0.5, 0.), level(0.1, 0.)],
        roots: Roots {
            parent_level: 0,
            range: [0.; 2],
            frequency: 0.,
            level: level(0.1, 90.),
        },
        leaves: Vec::new(),
        fronds: Vec::new(),
        frond_rule: FrondRule {
            enabled: false,
            first_level: 1,
            threshold: 0.,
            ancestor: 0,
            outcomes: [Growth::Frond, Growth::Branch],
            segments: None,
        },
        first_drawn_level: 0,
        turn: 0.,
        floor: None,
        branch_details: details,
        frond_details: details,
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

#[test]
fn grows_an_upright_trunk_in_metres_with_children_on_their_range() {
    let plant = grow(&plant()).unwrap();
    assert!(close(plant.size, 3.048));
    let branches = &plant.branches.all;
    let trunk = branches.iter().find(|shoot| shoot.level == 0).unwrap();
    let (base, tip) = (&trunk.rings[0], &trunk.rings[4]);
    assert_eq!((trunk.rings.len(), base.surface.len()), (5, 6));
    assert!(base.center.iter().all(|side| close(*side, 0.)));
    assert!(close(tip.center[1], 3.048) && close(tip.distance, 3.048));
    for point in &base.surface {
        assert!(close(point[0].hypot(point[2]), 0.3048) && close(point[1], 0.));
    }
    let children: Vec<_> = branches.iter().filter(|shoot| shoot.level == 1).collect();
    assert_eq!(children.len(), 4);
    for child in children {
        assert!((1.524..=3.049).contains(&child.rings[0].center[1]));
        assert!(close(child.rings[4].distance, 1.524));
        // An angle of 0 continues the direction of the parent.
        assert!(close(child.rings[4].center[0], 0.));
    }
}

#[test]
fn the_seed_alone_decides_the_shape() {
    let mut recipe = plant();
    recipe.levels[1].disturbance = flat(1., 40.);
    let first = grow(&recipe).unwrap();
    assert_eq!(grow(&recipe).unwrap(), first);
    recipe.seed += 1;
    assert_ne!(grow(&recipe).unwrap(), first);
}

#[test]
fn flares_widen_the_base_only() {
    let mut recipe = plant();
    recipe.levels[0].flares.count = 1;
    recipe.levels[0].flares.angle = [90., 0.];
    let plant = grow(&recipe).unwrap();
    let trunk = &plant.branches.all;
    let trunk = trunk.iter().find(|shoot| shoot.level == 0).unwrap();
    let widest = |ring: &Ring| {
        ring.surface
            .iter()
            .fold(0f32, |most, point| most.max(point[0].hypot(point[2])))
    };
    assert!(widest(&trunk.rings[0]) > 0.4);
    assert!(close(widest(&trunk.rings[2]), 0.3048));
}

#[test]
fn a_flare_beyond_a_full_turn_does_not_grow_without_limit() {
    let level = level(1., 0.);
    let flare = Flare {
        angle: 2.25 * TAU,
        width: 1.,
        length: 1.,
        distance: 1.,
    };
    assert_eq!(flare.at(0., 0., &level), 0.);
}

#[test]
fn the_rule_turns_shoots_into_fronds_or_drops_them() {
    let mut recipe = plant();
    recipe.frond_rule.enabled = true;
    recipe.frond_rule.segments = Some(2);
    let plant = grow(&recipe).unwrap();
    assert_eq!((plant.branches.all.len(), plant.fronds.all.len()), (1, 4));
    assert!(plant.fronds.all.iter().all(|shoot| shoot.rings.len() == 3));
    assert!(plant.fronds.all[0].rings[0].surface.is_empty());

    recipe.frond_rule.outcomes = [Growth::None, Growth::Branch];
    assert_eq!(grow(&recipe).unwrap().fronds.all.len(), 0);
    // A negative threshold selects the places below it.
    recipe.frond_rule.outcomes = [Growth::Frond, Growth::None];
    recipe.frond_rule.threshold = -2.;
    assert_eq!(grow(&recipe).unwrap().fronds.all.len(), 4);
}

#[test]
fn shoots_do_not_sink_through_the_floor() {
    let mut recipe = plant();
    // Perpendicular to the trunk and a strong pull along the shoot.
    recipe.levels[1] = level(2., 90.);
    recipe.levels[1].gravity = flat(-1., 0.);
    recipe.levels[1].segments = 12;
    let lowest = |recipe: &Recipe| {
        let plant = grow(recipe).unwrap();
        let rings = plant.branches.all.iter().flat_map(|shoot| &shoot.rings);
        rings.fold(f32::MAX, |low, ring| low.min(ring.center[1]))
    };
    let deep = lowest(&recipe);
    assert!(deep < -0.5, "{deep}");
    recipe.floor = Some(Floor {
        height: 0.,
        first_level: 1,
        exponent: 1.,
        depth: 0.,
    });
    assert!(lowest(&recipe) > -1e-3);
}

#[test]
fn a_detail_level_drops_the_heaviest_of_the_large_shoots_first() {
    let shoot = |weight| Shoot {
        level: 0,
        root: false,
        rings: Vec::new(),
        weight,
    };
    let details = Details {
        count: 3,
        shares: [1., 0.],
        random: 0.,
        large: 0.5,
    };
    let shoots = [1., 8., 6., 3.].map(shoot).to_vec();
    let shoots = order(shoots, &details, Growth::Branch, &mut Random::new(1));
    let weights = |detail| -> Vec<f32> {
        let shoots = shoots.at_detail(detail);
        shoots.iter().map(|shoot| shoot.weight).collect()
    };
    assert_eq!(weights(0), [6., 8., 3., 1.]);
    // Half of 18 is reached with the second shoot.
    assert_eq!(weights(1), [6., 8.]);
    assert!(weights(2).is_empty() && weights(3).is_empty());
}

#[test]
fn refuses_a_plant_without_an_end() {
    let mut recipe = plant();
    recipe.levels[0].frequency = f32::MAX;
    assert!(grow(&recipe).is_err());
    recipe = plant();
    recipe.levels[0].segments = u32::MAX;
    assert!(grow(&recipe).is_err());
    recipe = plant();
    recipe.levels[0].flares.count = u32::MAX;
    assert!(grow(&recipe).is_err());
    recipe = plant();
    recipe.levels.clear();
    assert!(grow(&recipe).is_err());
}

/// The largest shoots of a level with a spread of sizes keep all sides, the
/// smallest ones a share of them.
#[test]
fn a_huge_share_of_sides_wraps_like_the_16_bits_of_the_original() {
    let mut recipe = plant();
    let trunk = &mut recipe.levels[0];
    trunk.segments = 1;
    trunk.sides = 100;
    trunk.least_detail = [1., 1000.];
    trunk.radius.range = [0.1, 0.2];
    for point in &mut trunk.radius.points {
        point.at[1] = 0.;
    }
    recipe.levels.truncate(1);
    let sides = |plant: &Plant| plant.branches.all[0].rings[0].surface.len();
    assert_eq!(sides(&grow(&recipe).unwrap()), 100_000 & 0xffff);
    recipe.levels[0].least_detail[1] = 1.;
    recipe.levels[0].sides = 0x1_0005;
    assert_eq!(sides(&grow(&recipe).unwrap()), 5);
}

#[test]
fn the_budget_covers_the_work_and_not_only_the_result() {
    const BUDGET: usize = 20_000;
    let refused = |recipe: &Recipe| grow_within(recipe, BUDGET).is_err();
    assert!(!refused(&plant()));
    // 200 flares for each of 200 sides.
    let mut recipe = plant();
    recipe.levels[0].flares.count = 200;
    recipe.levels[0].sides = 200;
    assert!(refused(&recipe));
    // 1000 children look for their place on 1000 rings and find no room.
    recipe = plant();
    recipe.levels[0].segments = 1000;
    recipe.levels[0].frequency = 1000.;
    recipe.levels[0].snap = Some(Snap {
        chance: 1.,
        angle: 0.,
        limit: 0,
    });
    assert!(refused(&recipe));
}

#[test]
fn a_plant_without_finite_points_is_an_error() {
    let mut recipe = plant();
    recipe.size = [f32::MAX, 0.];
    recipe.levels[0].length = flat(8., 0.);
    recipe.levels[0].frequency = 0.;
    assert!(grow(&recipe).is_err());
}

#[test]
fn branches_stop_at_their_share_and_fronds_go_one_further() {
    let details = Details {
        count: 2,
        shares: [1., 0.5],
        random: 0.,
        large: 0.,
    };
    let kept = |growth| {
        let shoots = [(1, 2.), (2, 2.), (3, 0.)].map(|(level, weight)| Shoot {
            level,
            root: false,
            rings: Vec::new(),
            weight,
        });
        let shoots = order(shoots.to_vec(), &details, growth, &mut Random::new(1));
        [0, 1].map(|detail| {
            let shoots = shoots.at_detail(detail).iter();
            shoots.map(|shoot| shoot.level).collect::<Vec<_>>()
        })
    };
    assert_eq!(kept(Growth::Branch), [vec![1, 2], vec![1]]);
    assert_eq!(kept(Growth::Frond), [vec![1, 2, 3], vec![1, 2]]);
}

proptest! {
    #[test]
    fn handles_untrusted_numbers(
        numbers in prop::array::uniform12(prop_oneof![
            -4f32..4.,
            Just(0.),
            Just(f32::MAX),
            Just(f32::MIN),
        ]),
        words in prop::array::uniform6(prop_oneof![0u32..6, any::<u32>()]),
        least in prop::array::uniform2(prop_oneof![Just(1f32), -4f32..4., Just(f32::MAX)]),
        snaps in any::<bool>(),
    ) {
        let mut recipe = plant();
        let [size, spread, length, radius, start, exponent, prune, low, high, threshold, depth, noise] =
            numbers;
        recipe.size = [size, spread];
        recipe.floor = Some(Floor { height: low, first_level: 0, exponent, depth });
        recipe.frond_rule = FrondRule {
            enabled: snaps,
            threshold,
            ancestor: words[0],
            segments: Some(words[1]),
            ..recipe.frond_rule
        };
        recipe.roots.parent_level = words[2];
        recipe.roots.frequency = 5.;
        for level in &mut recipe.levels {
            level.length = flat(length, spread);
            level.radius = flat(radius, noise);
            level.start_angle = flat(start, 90.);
            level.flares.segment_exponent = exponent;
            level.children = [low, high];
            level.prune = prune;
            level.prune_ancestor = words[3];
            level.sides = words[4];
            level.flares.count = words[5];
            level.least_detail = least;
            level.density = flat(noise, 0.);
            level.snap = snaps.then_some(Snap { chance: 1., angle: 0., limit: 2 });
        }
        if let Ok(plant) = grow_within(&recipe, 100_000) {
            let shoots = plant.branches.all.iter().chain(&plant.fronds.all);
            for ring in shoots.flat_map(|shoot| &shoot.rings) {
                prop_assert!(ring.surface.iter().chain([&ring.center]).flatten().all(|side| side.is_finite()));
                prop_assert!(ring.radius.is_finite() && ring.distance.is_finite());
            }
        }
    }
}
