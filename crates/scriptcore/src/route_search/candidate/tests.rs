use super::*;
use crate::route_search::mock::{Footprint, Mock};

const REFERENCE: [f32; 3] = [0.0, 0.0, 0.0];

fn point(x: f32, level: i32) -> RoutePoint {
    RoutePoint::at([x, 0.0, 0.0], level)
}

#[derive(Default)]
struct Case {
    options: RouteOptions,
    path_type: u32,
    ignored: Vec<u64>,
    owner: u64,
    target: u64,
    restriction: LotRestriction,
}

impl Case {
    fn primary(primary: u64) -> Self {
        Self {
            options: RouteOptions {
                primary,
                secondary: 0,
            },
            ..Self::default()
        }
    }

    fn secondary(secondary: u64) -> Self {
        Self {
            options: RouteOptions {
                primary: 0,
                secondary,
            },
            ..Self::default()
        }
    }

    /// The test of `candidate` against the reference on `level`, and the
    /// recorded object.
    fn run(&self, world: &Mock, level: i32, candidate: &RoutePoint) -> (CandidateCheck, u64) {
        let context = CandidateContext {
            path_type: self.path_type,
            options: self.options,
            ignored: &self.ignored,
            goal_owner: self.owner,
            restriction: &self.restriction,
            target: self.target,
            raycast_offset: 0.5,
        };
        let reference = RoutePoint::at(REFERENCE, level);
        let mut recorded = 0;
        let check = check(world, &context, &reference, candidate, &mut recorded).unwrap();
        (check, recorded)
    }

    fn rejects(&self, world: &Mock, level: i32, candidate: &RoutePoint) -> bool {
        self.run(world, level, candidate).0.rejected
    }
}

#[derive(Default)]
struct Refusing(std::cell::Cell<&'static str>);

impl RadialWorld for Refusing {
    fn object_transform(&self, _: u64) -> Option<([f32; 4], [f32; 4])> {
        None
    }
    fn object_exists(&self, _: u64) -> bool {
        false
    }
    fn object_level(&self, _: u64) -> i32 {
        0
    }
    fn point_level(&self, _: [f32; 4]) -> i32 {
        0
    }
    fn lot_at(&self, _: f32, _: f32) -> Option<u64> {
        None
    }
    fn lot_probe(&self, _: u64, _: [f32; 4]) -> crate::route_search::radial::LotProbe {
        unreachable!("no lots")
    }
    fn routing_height(&self, _: f32, _: f32, _: i32, _: bool, _: bool) -> f32 {
        0.0
    }
    fn water_height(&self) -> f32 {
        -100.0
    }
}

impl CandidateWorld for Refusing {
    fn bridge_layer(&self) -> Result<bool, Unsupported> {
        Ok(false)
    }
    fn footprints_near(
        &self,
        _: &RoutePoint,
        _: f32,
        _: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        Err(Unsupported)
    }
    fn footprints_between(
        &self,
        _: &RoutePoint,
        _: &RoutePoint,
        _: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        Err(Unsupported)
    }
    fn refused_in(&self, part: &'static str) {
        self.0.set(part);
    }
}

#[test]
fn a_refused_candidate_names_the_check_that_failed() {
    for (option, part) in [
        (
            bits::CHECK_FOR_FOOTPRINTS_NEAR_GOALS,
            "candidate.footprints_near",
        ),
        (
            bits::DO_LINE_OF_SIGHT_CHECK_USER_OVERRIDE,
            "candidate.footprints_between",
        ),
    ] {
        let world = Refusing::default();
        let context = CandidateContext {
            path_type: 0,
            options: RouteOptions {
                primary: option,
                secondary: 0,
            },
            ignored: &[],
            goal_owner: 0,
            restriction: &LotRestriction::default(),
            target: 0,
            raycast_offset: 0.5,
        };
        let reference = RoutePoint::at(REFERENCE, 0);
        let refused = check(&world, &context, &reference, &point(1.0, 0), &mut 0);
        assert_eq!(refused, Err(Unsupported));
        assert_eq!(world.0.get(), part);
    }
}

/// A world with one lot covering `x < 5`.
fn lot_world() -> Mock {
    Mock {
        lot: Box::new(|x, _| (x < 5.0).then_some(1)),
        ..Mock::default()
    }
}

#[test]
fn a_plain_candidate_passes_with_full_score() {
    let world = Mock::default();
    let (check, recorded) = Case::default().run(&world, 0, &point(1.0, 0));
    assert_eq!(
        check,
        CandidateCheck {
            rejected: false,
            score: 1.0
        }
    );
    assert_eq!(recorded, 0);
}

#[test]
fn goals_above_the_reference_need_the_pool_option() {
    let mut world = lot_world();
    assert!(Case::default().rejects(&world, 0, &point(1.0, 1)));
    let allow = Case::primary(primary::ALLOW_GOALS_TO_LEAVE_POOLS);
    // Level 1 also needs the reference tile; level 0 above level -1 does not.
    assert!(allow.rejects(&world, 0, &point(1.0, 1)));
    assert!(!allow.rejects(&world, -1, &point(1.0, 0)));
    world.tile = Box::new(|_, point| point.position[0] == 0.0);
    assert!(!allow.rejects(&world, 0, &point(1.0, 1)));
    // On the same level a reference in the pool keeps the goal in it.
    assert!(Case::default().rejects(&world, 0, &point(1.0, 0)));
    assert!(!allow.rejects(&world, 0, &point(1.0, 0)));
    // Lower goals are not tested.
    assert!(!Case::default().rejects(&world, 1, &point(1.0, 0)));
}

#[test]
fn platform_options_compare_the_platform_states() {
    let mut world = lot_world();
    world.platform = Box::new(|_, x, _| x < 2.0);
    world.platform_id = Box::new(|_, point| u16::from(point.position[0] > 0.5));
    // Leaving the platform is refused by default.
    assert!(Case::default().rejects(&world, 0, &point(3.0, 0)));
    assert!(!Case::default().rejects(&world, 0, &point(1.0, 0)));
    let leave = Case::primary(bits::ALLOW_GOALS_TO_LEAVE_PLATFORMS);
    assert!(!leave.rejects(&world, 0, &point(3.0, 0)));
    // This platform: the same platform id is refused, leaving is allowed.
    let other = Case::primary(bits::DISALLOW_GOALS_ON_THIS_PLATFORM);
    assert!(other.rejects(&world, 0, &point(0.25, 0)));
    assert!(!other.rejects(&world, 0, &point(1.0, 0)));
    assert!(!other.rejects(&world, 0, &point(3.0, 0)));
}

#[test]
fn single_level_goals_allow_the_special_lot_step() {
    let single = Case::primary(bits::CONSTRAIN_GOALS_TO_SINGLE_LEVEL);
    let world = Mock::default();
    assert!(single.rejects(&world, 0, &point(1.0, 1)));
    assert!(!single.rejects(&world, 1, &point(1.0, 1)));

    // A special lot on x < 5: its first floor counts as the ground outside.
    let mut world = lot_world();
    world.special = Box::new(|_| true);
    // Reference on the lot at level 1, candidate off the lot on the ground.
    assert!(!single.rejects(&world, 1, &point(6.0, 0)));
    // Ground of the special lot to the ground outside is refused.
    assert!(single.rejects(&world, 0, &point(6.0, 0)));
    // Ordinary lots keep the plain level test.
    world.special = Box::new(|_| false);
    assert!(single.rejects(&world, 1, &point(6.0, 0)));
    assert!(!single.rejects(&world, 0, &point(6.0, 0)));

    // The platform state seen from the reference lot must agree.
    let mut world = lot_world();
    world.platform = Box::new(|_, x, _| x < 2.0);
    let both =
        Case::primary(bits::CONSTRAIN_GOALS_TO_SINGLE_LEVEL | bits::ALLOW_GOALS_TO_LEAVE_PLATFORMS);
    assert!(!both.rejects(&world, 0, &point(3.0, 0)));
    let only = Case::primary(bits::CONSTRAIN_GOALS_TO_SINGLE_LEVEL);
    assert!(only.rejects(&world, 0, &point(3.0, 0)));
}

#[test]
fn other_levels_and_platforms_cost_score() {
    let penalize = Case::primary(
        bits::PENALIZE_GOALS_ON_DIFFERENT_LEVELS | primary::ALLOW_GOALS_TO_LEAVE_POOLS,
    );
    let world = Mock::default();
    let (check, _) = penalize.run(&world, 1, &point(1.0, 0));
    assert_eq!(
        check,
        CandidateCheck {
            rejected: false,
            score: 0.1
        }
    );
    assert_eq!(penalize.run(&world, 0, &point(1.0, 0)).0.score, 1.0);
}

#[test]
fn bridges_split_the_goals() {
    let world = Mock {
        bridge: Some(Box::new(|x| x > 2.0)),
        ..Mock::default()
    };
    assert!(Case::default().rejects(&world, 0, &point(3.0, 0)));
    assert!(!Case::default().rejects(&world, 0, &point(1.0, 0)));
}

#[test]
fn boat_goals_need_water() {
    // Dry land: terrain at 0, no water.
    let world = Mock::default();
    let boat = Case::secondary(bits::END_AS_BOAT);
    assert!(boat.rejects(&world, 0, &point(1.0, 0)));
    // Deep water over the terrain at -5: water 0 covers it with margin.
    let mut world = Mock {
        terrain: -5.0,
        water: 0.0,
        deep_water: true,
        ..Mock::default()
    };
    assert!(!boat.rejects(&world, 0, &point(1.0, 0)));
    // A closed cell refuses unless the goal must be on land.
    world.cell_open = false;
    assert!(boat.rejects(&world, 0, &point(1.0, 0)));
    world.cell_open = true;
    // A route obstacle off the lots refuses boat goals.
    world.obstacle = true;
    assert!(boat.rejects(&world, 0, &point(1.0, 0)));
    world.obstacle = false;
    // Land goals under water are refused unless they float high enough.
    let land = Case::secondary(bits::DESTINATION_MUST_BE_ON_LAND);
    assert!(land.rejects(&world, 0, &point(1.0, 0)));
    let mut high = point(1.0, 0);
    high.position[1] = 2.0;
    assert!(!land.rejects(&world, 0, &high));
    // Shallow water: the margin of 0.75 (or 1.5 for the shallow boat paths)
    // decides.
    world.terrain = -1.0;
    assert!(!boat.rejects(&world, 0, &point(1.0, 0)));
    let mut shallow = Case::secondary(bits::END_AS_BOAT);
    shallow.path_type = 0x4100;
    assert!(shallow.rejects(&world, 0, &point(1.0, 0)));
    // A pond above the terrain counts like water when the sea is lower.
    let world = Mock {
        terrain: 0.0,
        water: -10.0,
        deep_water: true,
        pond: Some(2.0),
        ..Mock::default()
    };
    assert!(!boat.rejects(&world, 0, &point(1.0, 0)));
    let deep = Case::secondary(secondary::DESTINATION_MUST_BE_IN_DEEP_WATER);
    assert!(!deep.rejects(&world, 0, &point(1.0, 0)));
}

#[test]
fn water_helpers_match_the_path_type_tables() {
    for masked in [
        0xC00, 0xD00, 0xE00, 0xF00, 0x4100, 0x4200, 0x4300, 0x4500, 0x4600,
    ] {
        assert!(is_water_path(masked));
    }
    assert!(!is_water_path(0) && !is_water_path(0x4400) && !is_water_path(0x100));
    assert!(is_shallow_boat_path(0x4200) && !is_shallow_boat_path(0xE00));
    assert_eq!(room_node(3, 0), 0x13);
    assert_eq!(room_node(0, 2), 6);
    assert_eq!(room_node(0xFFFE, 0), 0xFFFF);
}

fn footprint(owner_id: u64, kind: u32) -> Footprint {
    Footprint {
        id: owner_id,
        owner_id,
        kind,
        ..Footprint::default()
    }
}

#[test]
fn footprints_near_the_goal_block_or_cost_score() {
    let near = Case::primary(bits::CHECK_FOR_FOOTPRINTS_NEAR_GOALS);
    let mut world = lot_world();
    world.objects = vec![7, 8];
    world.near = Box::new(|_| Some(vec![0]));

    // An object footprint that covers the goal blocks and is recorded.
    world.footprints = vec![Footprint {
        c0: true,
        covers: true,
        ..footprint(7, 1)
    }];
    let (check, recorded) = near.run(&world, 0, &point(1.0, 0));
    assert!(check.rejected);
    assert_eq!(recorded, 7);
    // Off the lots it is skipped; not covering the goal costs score.
    let (check, recorded) = near.run(&world, 0, &point(6.0, 0));
    assert_eq!((check.rejected, check.score, recorded), (false, 1.0, 0));
    world.footprints[0].covers = false;
    let (check, recorded) = near.run(&world, 0, &point(1.0, 0));
    assert_eq!((check.rejected, check.score, recorded), (false, 0.001, 0));
    // When `0xC0` is false, `0x5C` blocks an impassable owner class.
    world.footprints[0].c0 = false;
    world.footprints[0].five_c = true;
    assert!(near.rejects(&world, 0, &point(1.0, 0)));
    world.footprints[0].f620 = true;
    assert_eq!(near.run(&world, 0, &point(1.0, 0)).0.score, 0.001);
    // An unknown object is skipped without cost.
    world.footprints[0].owner_id = 9;
    assert_eq!(near.run(&world, 0, &point(1.0, 0)).0.score, 1.0);
    // The goal owner, the target and ignored owners are skipped.
    world.footprints[0].owner_id = 7;
    let mut owned = Case::primary(bits::CHECK_FOR_FOOTPRINTS_NEAR_GOALS);
    owned.owner = 7;
    assert!(!owned.rejects(&world, 0, &point(1.0, 0)));
    owned.owner = 0;
    owned.target = 7;
    assert!(!owned.rejects(&world, 0, &point(1.0, 0)));
    owned.target = 0;
    owned.ignored = vec![7];
    assert!(!owned.rejects(&world, 0, &point(1.0, 0)));

    // A blocking kind records its object and refuses on land.
    world.footprints = vec![footprint(8, 9)];
    let (check, recorded) = near.run(&world, 0, &point(1.0, 0));
    assert!(check.rejected);
    assert_eq!(recorded, 8);
    // A swimmer above the water passes a bound footprint and clears it.
    let mut swim = Case::primary(bits::CHECK_FOR_FOOTPRINTS_NEAR_GOALS);
    swim.path_type = 0xE00;
    world.footprints[0].five_c = true;
    world.water = -1.0;
    let (check, recorded) = swim.run(&world, 0, &point(1.0, 0));
    assert_eq!((check.rejected, recorded), (false, 0));
    world.footprints[0].unbound = true;
    assert!(swim.rejects(&world, 0, &point(1.0, 0)));
    // Other kinds are ignored.
    world.footprints = vec![footprint(8, 3)];
    assert!(!near.rejects(&world, 0, &point(1.0, 0)));
}

#[test]
fn the_line_of_sight_uses_the_reference_level() {
    let sight = Case::primary(bits::DO_LINE_OF_SIGHT_CHECK_USER_OVERRIDE);
    let mut world = Mock {
        footprints: vec![footprint(4, 0x15)],
        ..Mock::default()
    };
    world.between = Box::new(|from, to| {
        assert_eq!(from.level, to.level);
        Some(vec![0])
    });
    assert!(sight.rejects(&world, 2, &point(1.0, 2)));
    world.footprints[0].kind = 1;
    assert!(!sight.rejects(&world, 2, &point(1.0, 2)));
}

#[test]
fn the_physics_raycast_records_the_hit_object() {
    let ray = Case::primary(bits::FORCE_PHYSICS_BASED_RAYCAST);
    let mut world = Mock {
        raycast: (false, 3),
        objects: vec![3],
        ..Mock::default()
    };
    let (check, recorded) = ray.run(&world, 0, &point(1.0, 0));
    assert_eq!((check.rejected, recorded), (true, 3));
    world.raycast = (false, 0);
    assert_eq!(ray.run(&world, 0, &point(1.0, 0)), (check, 0));
    world.raycast = (true, 0);
    assert!(!ray.rejects(&world, 0, &point(1.0, 0)));
    // Outside the goal lot the raycast is skipped.
    world.raycast = (false, 3);
    let mut restricted = Case::primary(bits::FORCE_PHYSICS_BASED_RAYCAST);
    restricted.restriction = LotRestriction {
        active: true,
        lot: Some(2),
        ..LotRestriction::default()
    };
    assert!(!restricted.rejects(&world, 0, &point(1.0, 0)));
}

#[test]
fn occupying_objects_on_the_reference_lot_refuse_the_goal() {
    let mut world = lot_world();
    world.occupied = vec![0x100, 0x1_0000];
    assert!(Case::default().rejects(&world, 0, &point(1.0, 0)));
    world.occupied = vec![0x100];
    assert!(!Case::default().rejects(&world, 0, &point(1.0, 0)));
}

#[test]
fn the_lot_restriction_checks_lot_rooms_and_levels() {
    let world = Mock {
        lot: Box::new(|x, _| (x < 5.0).then_some(1)),
        lot_by_id: Box::new(|id| (id == 11).then_some(1)),
        room: Box::new(|_, point| if point.position[0] < 1.0 { 3 } else { 0xFFFE }),
        ..Mock::default()
    };
    let open = LotRestriction::new(&world, 0, vec![3], 2).unwrap();
    assert!(!open.active);
    assert!(open.admits(&world, &point(9.0, 0)).unwrap());
    assert!(!open.admits(&world, &point(9.0, 13)).unwrap());
    assert!(!open.admits(&world, &point(9.0, -5)).unwrap());

    let lot = LotRestriction::new(&world, 11, Vec::new(), 2).unwrap();
    assert!(lot.active && !lot.rooms_active);
    assert!(lot.admits(&world, &point(2.0, 0)).unwrap());
    assert!(!lot.admits(&world, &point(9.0, 0)).unwrap());

    // Room ids compare sign-extended.
    let rooms = LotRestriction::new(&world, 11, vec![3, -2], 2).unwrap();
    assert!(rooms.rooms_active);
    assert!(rooms.admits(&world, &point(0.5, 0)).unwrap());
    assert!(rooms.admits(&world, &point(2.0, 0)).unwrap());
    let room = LotRestriction::new(&world, 11, vec![3], 2).unwrap();
    assert!(!room.admits(&world, &point(2.0, 0)).unwrap());

    // An unloaded lot admits only points off the lots.
    let missing = LotRestriction::new(&world, 12, vec![3], 2).unwrap();
    assert!(missing.active && missing.lot.is_none() && !missing.rooms_active);
    assert!(missing.admits(&world, &point(9.0, 0)).unwrap());
    assert!(!missing.admits(&world, &point(2.0, 0)).unwrap());
}
