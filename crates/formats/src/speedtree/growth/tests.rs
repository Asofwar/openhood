use proptest::prelude::*;

use super::{leaves::difference, *};
use crate::speedtree::recipe::{
    Atlas, Bark, Bumps, ControlPoint, Crowding, Curve, Flares, Frond, FrondRule, FrondShape, Leaf,
    LeafDetails, LeafFade, LeafRule, Roots,
};

/// Right half and upper quarter of a texture.
const PLACE: [[f32; 2]; 4] = [[1., 0.], [0.5, 0.], [0.5, 0.25], [1., 0.25]];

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
        bark: Bark {
            repeat: [2., 3.],
            absolute: [true; 2],
            twist: 0.,
            shifted: false,
            offset: [0.; 2],
            limit: None,
        },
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
        leaf_meshes: Vec::new(),
        leaf_rule: LeafRule {
            flowers: (0., 0.),
            flower_ancestor: 0,
            spacing: 0.,
            crowding: Crowding::Free,
            dimming: None,
            light_ancestor: 0,
            bend: None,
        },
        leaf_details: LeafDetails {
            count: 1,
            dropped: 0.,
            growth: 0.,
            fade: LeafFade::Smooth,
        },
        fade_radius: 0.05,
        fade_power: 1.,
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
        frond_shape: FrondShape::Blades(1),
        atlas: Atlas {
            texture: String::new(),
            leaves: vec![PLACE],
            fronds: vec![PLACE],
        },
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
        ribbon: None,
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
            ribbon: None,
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

fn leaf(flower: bool) -> Leaf {
    Leaf {
        color: [0.5; 3],
        texture: String::new(),
        origin: [0.5, 1., 0.],
        size: [0.02, 0.01, 0.],
        flower,
        variance: 0.,
        mesh: None,
        upright: 0.,
        twist: 0.,
    }
}

/// A trunk with leaves only, 40 of them on its upper half.
fn bush() -> Recipe {
    let mut recipe = plant();
    recipe.levels.remove(1);
    recipe.levels[0].frequency = 40.;
    recipe.leaves = vec![leaf(false)];
    recipe
}

fn leaves(recipe: &Recipe) -> Vec<PlantLeaf> {
    grow(recipe).unwrap().leaves.swap_remove(0).leaves
}

#[test]
fn leaves_stand_off_the_branch_and_point_away_from_its_tip() {
    let leaves = leaves(&bush());
    assert_eq!(leaves.len(), 40);
    for leaf in &leaves {
        // A tenth of 10 feet, split between the 4 segments of the leaf level.
        let [x, y, z] = leaf.position;
        assert!(close(x.hypot(z), 0.0762 * 60f32.to_radians().sin()));
        assert!((1.524..=3.049).contains(&(y - 0.0762 * 60f32.to_radians().cos())));
        // The leaf has square axes and looks along the branch.
        assert!(close(leaf.axes[2][1], 1.) && close(dot(leaf.axes[0], leaf.axes[1]), 0.));
        assert_eq!((leaf.kind, leaf.color), (0, [0.5; 3]));
    }
    assert!(leaves.iter().any(|leaf| leaf.mirrored));
    assert!(leaves.iter().any(|leaf| !leaf.mirrored));
}

#[test]
fn the_variance_turns_a_leaf_from_the_light_to_its_own_direction() {
    let mut recipe = bush();
    recipe.leaves[0].variance = 1.;
    for leaf in leaves(&recipe) {
        assert!(close(leaf.axes[2][1], 60f32.to_radians().cos()));
        assert!(leaf.axes.iter().all(|axis| close(dot(*axis, *axis), 1.)));
    }
}

#[test]
fn flowers_grow_on_their_part_of_the_branch() {
    let mut recipe = bush();
    recipe.leaves.push(leaf(true));
    recipe.leaf_rule.flowers = (0.5, 1.);
    let height = |leaf: &PlantLeaf| leaf.position[1] - 0.0381;
    for leaf in leaves(&recipe) {
        assert_eq!(leaf.kind == 1, height(&leaf) > 2.286, "{leaf:?}");
    }
    // A negative limit selects the places below it.
    recipe.leaf_rule.flowers.0 = -0.5;
    for leaf in leaves(&recipe) {
        assert_eq!(leaf.kind == 1, height(&leaf) < 2.286, "{leaf:?}");
    }
    recipe.leaf_rule.flowers.1 = -1.;
    assert!(leaves(&recipe).iter().all(|leaf| leaf.kind == 0));
    // Without other kinds the place stays empty.
    recipe.leaves.remove(0);
    assert!(leaves(&recipe).is_empty());
}

#[test]
fn leaves_keep_their_distance_on_the_branch_or_on_the_plant() {
    let mut recipe = plant();
    recipe.levels[1].frequency = 40.;
    recipe.leaves = vec![leaf(false)];
    recipe.leaf_rule.spacing = 3.;
    let count = |crowding, recipe: &mut Recipe| {
        recipe.leaf_rule.crowding = crowding;
        leaves(recipe).len()
    };
    // 4 branches of 5 feet with 20 leaves each. They all lie on the trunk.
    let free = count(Crowding::Free, &mut recipe);
    let branch = count(Crowding::Branch, &mut recipe);
    let plant = count(Crowding::Plant, &mut recipe);
    assert_eq!(free, 80);
    assert!(plant < branch && branch < free, "{plant} {branch}");
    let room = 3. * 0.02 * 3.048;
    let leaves = leaves(&recipe);
    for (index, leaf) in leaves.iter().enumerate() {
        for other in &leaves[..index] {
            let mut sides = leaf.position.iter().zip(&other.position);
            assert!(sides.any(|(a, b)| (a - b).abs() >= room - 1e-4));
        }
    }
}

#[test]
fn leaves_near_the_base_are_darker() {
    let mut recipe = bush();
    recipe.leaf_rule.dimming = Some(0.6);
    recipe.leaf_rule.light_ancestor = 1;
    for leaf in leaves(&recipe) {
        let place = (leaf.position[1] - 0.0381 - 1.524) / 1.524;
        // The trunk is at the start of the path, so its share is 0.
        assert!(close(leaf.color[0], 0.5 * 0.4), "{place}");
    }
}

#[test]
fn a_farther_level_joins_neighbors_and_enlarges_the_cards() {
    let mut recipe = bush();
    recipe.leaf_rule.spacing = 1.;
    recipe.leaf_details = LeafDetails {
        count: 3,
        dropped: 0.,
        growth: 0.25,
        fade: LeafFade::Smooth,
    };
    let plant = grow(&recipe).unwrap();
    let scales: Vec<_> = plant.leaves.iter().map(|level| level.scale).collect();
    assert_eq!(scales, [1., 1.25, 1.5]);
    let count = |level: usize| plant.leaves[level].leaves.len();
    assert!((20..40).contains(&count(1)) && count(2) < count(1));
    let highest = |level: usize| {
        let leaves = plant.leaves[level].leaves.iter();
        leaves.fold(0f32, |most, leaf| most.max(leaf.position[1]))
    };
    // Half of a height of 0.125 feet times one half, from the top of the card.
    assert!(highest(1) < highest(0) + 0.0096);

    recipe.leaf_details.dropped = 1.;
    let plant = grow(&recipe).unwrap();
    assert_eq!(plant.leaves.len(), 2);
    assert!(plant.leaves[1].leaves.is_empty());
}

#[test]
fn a_plant_of_no_finite_size_is_an_error_even_without_shoots() {
    let mut recipe = plant();
    recipe.frond_rule.enabled = true;
    recipe.frond_rule.first_level = 0;
    recipe.frond_rule.outcomes = [Growth::None; 2];
    assert!(grow(&recipe).unwrap().branches.all.is_empty());
    recipe.size = [f32::MAX, f32::MAX];
    assert!(grow(&recipe).is_err());
}

#[test]
fn leaves_use_the_budget_of_the_plant() {
    let mut recipe = bush();
    recipe.levels[0].frequency = 1000.;
    recipe.leaf_rule.crowding = Crowding::Plant;
    assert!(grow_within(&recipe, 80_000).is_ok());
    assert!(grow_within(&recipe, 50_000).is_err());
    recipe.leaf_rule.crowding = Crowding::Free;
    recipe.leaf_rule.spacing = 1.;
    assert!(grow_within(&recipe, 50_000).is_ok());
    recipe.leaf_details = LeafDetails {
        count: u32::MAX,
        dropped: 0.,
        growth: 0.,
        fade: LeafFade::Smooth,
    };
    assert!(grow_within(&recipe, 50_000).is_err());
}

#[test]
fn a_distance_chooses_the_levels_and_the_picture() {
    assert_eq!(
        [20., 30., 165., 300., 900.].map(|far| crate::speedtree::closeness(far, 30., 300.)),
        [1., 1., 0.5, 0., 0.]
    );
    let mut recipe = plant();
    recipe.branch_details.count = 2;
    recipe.frond_details.count = 4;
    recipe.leaf_details.count = 2;
    let near = recipe.detail(1.);
    assert_eq!(
        (near.branches, near.leaves, near.picture),
        (Some((0, 0.)), [Some((0, 0.)), None], 0.)
    );
    let far = recipe.detail(0.);
    assert_eq!(
        (far.branches, far.fronds, far.leaves, far.picture),
        (None, None, [None; 2], 1.)
    );
    assert_eq!(recipe.detail(f32::NAN), far);

    let middle = recipe.detail(0.4);
    assert_eq!(
        (middle.branches, middle.fronds),
        (Some((1, 0.)), Some((2, 0.)))
    );
    // The nearest leaves only show up to the near distance. The change to them
    // takes the last tenth before it.
    assert_eq!(recipe.detail(0.15).leaves, [Some((1, 0.)), None]);
    assert_eq!(recipe.detail(0.85).leaves, [Some((1, 0.)), None]);
    let [Some((0, nearer)), Some((1, farther))] = recipe.detail(0.95).leaves else {
        panic!("{:?}", recipe.detail(0.95));
    };
    assert!(close(nearer, 0.5) && close(farther, 0.5));
    // The picture is complete before the plant is gone.
    let last = recipe.detail(0.05);
    assert!(close(last.picture, 0.75) && close(last.branches.unwrap().1, 0.5));
    assert_eq!(recipe.detail(0.01).picture, 1.);

    recipe.leaf_details.fade = LeafFade::Sudden;
    assert_eq!(recipe.detail(0.55).leaves, [Some((0, 0.)), None]);
    assert_eq!(recipe.detail(0.45).leaves, [Some((1, 0.)), None]);
    recipe.leaf_details.fade = LeafFade::Never;
    assert_eq!(recipe.detail(0.01).leaves, [Some((0, 0.)), None]);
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
        recipe.leaves = vec![leaf(false), leaf(true)];
        for leaf in &mut recipe.leaves {
            leaf.size = [size, spread, 0.];
            leaf.origin = [radius, start, 0.];
            leaf.variance = noise;
        }
        recipe.leaf_rule = LeafRule {
            flowers: (threshold, 0.5),
            flower_ancestor: words[0],
            spacing: noise,
            crowding: Crowding::Plant,
            dimming: Some(depth),
            light_ancestor: words[1],
            bend: Some(start),
        };
        recipe.fronds = vec![Frond { texture: String::new(), width: [length, depth], roll: [low, high] }];
        recipe.frond_shape = if words[4] % 2 == 0 {
            FrondShape::Blades(words[3])
        } else {
            FrondShape::Profile { height: flat(threshold, noise), points: words[3] }
        };
        recipe.atlas.leaves = vec![PLACE; 2];
        recipe.leaf_details = LeafDetails { count: words[5], dropped: 0.5, growth: exponent, fade: LeafFade::Smooth };
        recipe.fade_radius = radius;
        recipe.fade_power = exponent;
        for step in 0..=20 {
            let detail = recipe.detail(step as f32 / 20.);
            let fades = [detail.branches, detail.fronds, detail.leaves[0], detail.leaves[1]];
            for (_, fade) in fades.into_iter().flatten() {
                prop_assert!((0. ..=1.).contains(&fade), "{detail:?}");
            }
        }
        if let Ok(plant) = grow_within(&recipe, 100_000) {
            prop_assert!(plant.size.is_finite());
            if let Ok(surface) = plant.surface(&recipe) {
                let count = surface.vertices.len() as u32;
                prop_assert!(surface.vertices.iter().all(SurfaceVertex::is_finite));
                prop_assert!(surface.indices.iter().all(|&index| index < count));
            }
            for leaf in plant.leaves.iter().flat_map(|level| &level.leaves) {
                let numbers = leaf.axes.iter().chain([&leaf.position, &leaf.color]).flatten();
                prop_assert!(numbers.into_iter().all(|side| side.is_finite()));
            }
            let shoots = plant.branches.all.iter().chain(&plant.fronds.all);
            for ring in shoots.flat_map(|shoot| &shoot.rings) {
                prop_assert!(ring.surface.iter().chain([&ring.center]).flatten().all(|side| side.is_finite()));
                prop_assert!(ring.radius.is_finite() && ring.distance.is_finite());
            }
        }
    }
}

fn surface(recipe: &Recipe) -> PlantSurface {
    grow(recipe).unwrap().surface(recipe).unwrap()
}

/// One trunk without children.
fn trunk() -> Recipe {
    let mut recipe = plant();
    recipe.levels.truncate(1);
    recipe
}

#[test]
fn the_bark_wraps_once_around_a_closed_branch() {
    let recipe = trunk();
    let built = surface(&recipe);
    let level = &recipe.levels[0];
    let row = level.sides as usize + 1;
    assert_eq!(built.vertices.len(), row * (level.segments as usize + 1));
    let all = 0..built.indices.len() as u32;
    assert_eq!(built.branches.first(), Some(&all));
    assert_eq!(built.indices.len() as u32, level.sides * level.segments * 6);
    for ring in built.vertices.chunks(row) {
        let (first, last) = (ring[0], ring[row - 1]);
        assert_eq!(first.position, last.position);
        assert!(close(last.uv[0] - first.uv[0], 2.));
    }
    // Three repetitions along the whole trunk.
    assert!(close(built.vertices[built.vertices.len() - 1].uv[1], 3.));
    // The surface looks away from the axis.
    let center = built.vertices[0].position.map(|side| side * side);
    let outside = dot(built.vertices[0].normal, built.vertices[0].position);
    assert!(close(outside, center.iter().sum::<f32>().sqrt()));
}

#[test]
fn the_bark_follows_the_size_the_shift_and_the_twist_of_a_branch() {
    let mut bark = trunk().levels[0].bark;
    bark.absolute = [false; 2];
    // Half a foot of radius, half as long as the plant.
    let (at, width) = bark.place(0.5, 0.5, 0.5, 9., false);
    assert!(close(width, 2. * PI) && at == [0., 0.75]);
    bark.twist = 0.5;
    bark.shifted = true;
    bark.offset = [0.125, 1.];
    let (at, _) = bark.place(0.5, 0.5, 0.5, 1., true);
    assert_eq!(at, [-0.125, 1.25]);
    bark.limit = Some([0.25, 0.75]);
    let (at, _) = bark.place(0.5, 0.5, 0.5, 1., false);
    assert_eq!(at, [0.375, 0.75]);
}

#[test]
fn rings_with_different_sides_are_joined_without_gaps() {
    let mut recipe = trunk();
    let mut narrowing = flat(1., 0.);
    narrowing.points[1].at[1] = 0.;
    recipe.levels[0].sides_profile = narrowing;
    let plant = grow(&recipe).unwrap();
    let sides: Vec<_> = plant.branches.all[0]
        .rings
        .iter()
        .map(|ring| ring.surface.len())
        .collect();
    assert_eq!((sides[0], sides[sides.len() - 1]), (6, 3));
    let built = plant.surface(&recipe).unwrap();
    // Every edge inside belongs to two triangles, the edges of the two ends and of
    // the seam to one.
    let mut edges = std::collections::BTreeMap::new();
    for triangle in built.indices.chunks(3) {
        for side in 0..3 {
            let (a, b) = (triangle[side], triangle[(side + 1) % 3]);
            *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }
    assert!(edges.values().all(|&count| count <= 2));
    let open = edges.values().filter(|&&count| count == 1).count();
    assert_eq!(open, 6 + 3 + 2 * recipe.levels[0].segments as usize);
}

/// The plant with fronds instead of branches.
fn fern() -> Recipe {
    let mut recipe = plant();
    recipe.frond_rule.enabled = true;
    recipe.fronds = vec![Frond {
        texture: String::new(),
        width: [0.5, 0.4],
        roll: [30., 30.],
    }];
    recipe
}

#[test]
fn a_frond_is_a_ribbon_as_wide_as_its_share_of_the_length() {
    let recipe = fern();
    let plant = grow(&recipe).unwrap();
    let fronds = &plant.fronds.all;
    let ribbons: Vec<_> = fronds.iter().map(|frond| frond.ribbon.unwrap()).collect();
    // Every other one rolls the other way.
    let mut rolls: Vec<_> = ribbons.iter().map(|ribbon| ribbon.roll).collect();
    rolls.sort_by(f32::total_cmp);
    assert_eq!(rolls, [-30., -30., 30., 30.]);
    let built = plant.surface(&recipe).unwrap();
    let first = built.indices[built.fronds[0].start as usize] as usize;
    let rows = fronds[0].rings.len();
    let ribbon = &built.vertices[first..first + 2 * rows];
    let length = fronds[0].rings[rows - 1].distance;
    let across = difference(ribbon[1].position, ribbon[0].position);
    // The original estimates the length, by at most 7 percent too high.
    let width = dot(across, across).sqrt() / length;
    assert!((0.19..0.22).contains(&width), "{width}");
    assert_eq!((ribbon[0].uv, ribbon[1].uv), (PLACE[2], PLACE[3]));
    let tip = ribbon[2 * rows - 1].uv;
    assert!(close(tip[0], 1.) && close(tip[1], 0.25 * 0.001));
    let along = fronds[0].rings[0].axes[0];
    assert!(close(dot(ribbon[0].normal, along), 1.));
}

#[test]
fn blades_turn_evenly_and_a_profile_folds_in_the_middle() {
    let mut recipe = fern();
    let one = surface(&recipe).indices.len();
    recipe.frond_shape = FrondShape::Blades(3);
    assert_eq!(surface(&recipe).indices[one..].len(), {
        let branches = surface(&trunk()).indices.len();
        2 * (one - branches)
    });
    // A roof whose edges hang down by half the width.
    let mut height = flat(-1., 0.);
    height.points[0].at[1] = 0.;
    for point in &mut height.points {
        point.tangent = [1., 1.];
    }
    recipe.frond_shape = FrondShape::Profile { height, points: 2 };
    let plant = grow(&recipe).unwrap();
    let built = plant.surface(&recipe).unwrap();
    let first = built.indices[built.fronds[0].start as usize] as usize;
    let [left, fold, right] = [0, 1, 2].map(|at| built.vertices[first + at]);
    let ring = &plant.fronds.all[0].rings[0];
    assert_eq!(fold.position, ring.center);
    let arms = [left, right].map(|edge| difference(edge.position, fold.position));
    assert!(arms.iter().all(|arm| dot(*arm, fold.normal) < 0.));
    assert!(close(dot(arms[0], arms[1]), 0.));
    assert!(close(dot(left.normal, right.normal), 0.));
    assert_eq!(fold.uv, [0.75, 0.25]);
}

#[test]
fn a_leaf_card_faces_the_camera_and_spreads_its_light() {
    let mut recipe = bush();
    recipe.leaves[0].origin = [0.25, 0., 0.];
    let plant = grow(&recipe).unwrap();
    let built = plant.surface(&recipe).unwrap();
    let start = built.leaves[0].start as usize;
    for (leaf, corners) in plant.leaves[0].leaves.iter().zip(0..) {
        let first = built.indices[start + 6 * corners] as usize;
        let card = &built.vertices[first..first + 4];
        assert!(card.iter().all(|corner| corner.position == leaf.position));
        assert!(card.iter().all(|corner| corner.normal == leaf.axes[2]));
        let [width, height] = [0.02, 0.01].map(|side| side * 10. * METRES_PER_FOOT);
        let right = if leaf.mirrored { 0.25 } else { 0.75 };
        assert!(close(card[0].corner[0], right * width));
        assert!(close(card[1].corner[0], (right - 1.) * width));
        assert!(close(card[0].corner[1], height) && card[2].corner[1] == 0.);
        let uv = if leaf.mirrored { PLACE[1] } else { PLACE[0] };
        assert_eq!(card[0].uv, uv);
    }
    recipe.leaf_rule.bend = Some(30.);
    let built = plant.surface(&recipe).unwrap();
    let first = built.indices[start] as usize;
    let side = plant.leaves[0].leaves[0].axes[0];
    let normals = [0, 1, 2, 3].map(|at| built.vertices[first + at].normal);
    // The side axis points to the left of somebody who looks at the leaf.
    assert!(dot(normals[0], side) < dot(normals[1], side));
    assert!(normals[0][1] > normals[3][1] && normals[1][1] > normals[2][1]);
}

#[test]
fn a_shaped_leaf_follows_the_axes_of_its_leaf() {
    let mut recipe = bush();
    recipe.leaves[0].mesh = Some(0);
    let corner = |position, uv| crate::speedtree::LeafVertex {
        position,
        normal: [0., 0., 2.],
        uv,
    };
    recipe.leaf_meshes = vec![crate::speedtree::LeafMesh {
        vertices: vec![
            corner([1., 0., 0.], [0., 0.]),
            corner([0., 1., 0.], [1., 0.]),
            corner([0., 0., 0.5], [0., 1.]),
        ],
        indices: vec![2, 0, 1],
    }];
    let plant = grow(&recipe).unwrap();
    let built = plant.surface(&recipe).unwrap();
    let start = built.leaves[0].start as usize;
    // The longer side of the kind is the unit of the shape.
    let unit = 0.02 * 10. * METRES_PER_FOOT;
    for (leaf, triangle) in plant.leaves[0].leaves.iter().zip(0..) {
        let [deep, aside, up] = [0, 1, 2].map(|at| {
            let index = built.indices[start + 3 * triangle + at];
            built.vertices[index as usize]
        });
        let [side, height, direction] = leaf.axes;
        for (corner, axis, length) in [(aside, side, -1.), (up, height, 1.), (deep, direction, 0.5)]
        {
            let expected = add(leaf.position, axis, length * unit);
            assert!((0..3).all(|at| close(corner.position[at], expected[at])));
            assert!((0..3).all(|at| close(corner.normal[at], direction[at])));
            assert_eq!(corner.corner, [0.; 2]);
        }
        let [right, left, bottom] = if leaf.mirrored {
            [PLACE[1][0], PLACE[0][0], PLACE[2][1]]
        } else {
            [PLACE[0][0], PLACE[1][0], PLACE[2][1]]
        };
        assert_eq!((aside.uv, up.uv), ([left, bottom], [right, bottom]));
        assert_eq!(deep.uv, [left, PLACE[0][1]]);
    }
}

#[test]
fn a_part_without_a_place_on_the_texture_is_an_error() {
    let mut recipe = bush();
    let plant = grow(&recipe).unwrap();
    recipe.atlas.leaves.clear();
    let error = plant.surface(&recipe).unwrap_err();
    assert!(matches!(error, Error::Reference("SPT leaf texture")));
    let mut recipe = fern();
    recipe.fronds.clear();
    let error = grow(&recipe).unwrap().surface(&recipe).unwrap_err();
    assert!(matches!(error, Error::Reference("SPT frond texture")));
}

#[test]
fn a_huge_frond_shape_is_refused_before_it_takes_memory() {
    let mut recipe = fern();
    let plant = grow(&recipe).unwrap();
    let profile = FrondShape::Profile {
        height: flat(1., 0.),
        points: u32::MAX,
    };
    for shape in [FrondShape::Blades(u32::MAX), profile] {
        recipe.frond_shape = shape;
        assert!(plant.surface(&recipe).is_err());
    }
}
