use std::time::Duration;

use glam::Vec3;
use oh_sim::{
    locomotion::{WalkState, Walker},
    navigation::{Agent, Footprint, Location, Navigation, RouteError},
};
use oh_tools::lot_data::demo::{courtyard, courtyard_navigation, NAVIGATION_ROUTE};
use oh_world::lot::{FloorSpec, GridRect, LevelSpec, LotSpec};

fn slope_lot(grade: f32) -> LotSpec {
    let mut lot = courtyard();
    lot.size = [10, 8];
    lot.levels.clear();
    lot.walls.clear();
    lot.rooms.clear();
    lot.floors.clear();
    lot.roofs.clear();
    lot.objects.clear();
    lot.terrain.layers.clear();
    lot.terrain.heights = (0..9)
        .flat_map(|_| (0..11).map(move |x| x as f32 * grade))
        .collect();
    lot
}

fn ramp(grade: f32) -> anyhow::Result<Navigation> {
    Ok(Navigation::build(
        &slope_lot(grade),
        Agent::default(),
        &[],
        &[],
    )?)
}

#[test]
fn fixed_ticks_follow_flat_and_sloped_routes_and_settle_with_contact() -> anyhow::Result<()> {
    let start = Location::new(0, [2., 2.]);
    let goal = Location::new(0, [6., 5.5]);
    for grade in [0., 0.23] {
        let mut nav = ramp(grade)?;
        nav.set_obstacle(
            1,
            Some(Footprint {
                level: 0,
                min: [3.3, 3.1],
                max: [4.3, 4.1],
            }),
        )?;
        let mut baseline = None;
        for hz in [24, 60, 144] {
            let mut actor = Walker::courtyard(&nav, start)?;
            actor.set_goal(&nav, &[goal])?;
            let mut planted = 0;
            let mut max_error = 0f32;
            let mut turn = false;
            let mut last_yaw = actor.current().yaw;
            for frame in 1..=12 * hz {
                let time = (frame * 1_000_000_000) / hz;
                let before = ((frame - 1) * 1_000_000_000) / hz;
                actor.advance(&nav, Duration::from_nanos(time - before))?;
                let current = actor.current();
                turn |= current.speed > 0.7 && (current.yaw - last_yaw).abs() > 0.01;
                last_yaw = current.yaw;
                if current.speed > 0.4 {
                    for foot in current.feet.iter().filter(|foot| foot.planted) {
                        planted += 1;
                        max_error = max_error.max(foot.error.unwrap());
                    }
                }
            }
            let end = actor.current();
            assert!(end
                .position
                .abs_diff_eq(Vec3::new(6., 6. * grade, 5.5), 1e-5));
            assert_eq!(end.state, WalkState::Idle);
            assert_eq!(end.speed, 0.);
            assert!(turn && planted > 15, "turn={turn} planted={planted}");
            assert!(
                max_error < 0.015,
                "grade={grade} Hz={hz} contact error={max_error}"
            );
            let world: Vec<_> = end.pose.world().to_vec();
            println!("grade={grade:.2} Hz={hz} planted sole error={max_error:.4} m");
            if let Some(expected) = &baseline {
                assert_eq!(expected, &world, "{hz} Hz");
            } else {
                baseline = Some(world);
            }
        }
    }
    Ok(())
}

#[test]
fn a_foot_without_support_returns_to_its_base_pose() -> anyhow::Result<()> {
    let mut lot = slope_lot(0.);
    lot.levels = vec![
        LevelSpec {
            id: 1,
            elevation: 0.,
        },
        LevelSpec {
            id: 2,
            elevation: 3.,
        },
    ];
    lot.floors = vec![FloorSpec {
        id: 1,
        level: 2,
        bounds: GridRect {
            min: [2, 1],
            max: [5, 7],
        },
        material: 1,
    }];
    let nav = Navigation::build(
        &lot,
        Agent {
            radius: 0.05,
            ..Agent::default()
        },
        &[],
        &[],
    )?;
    let start = Location::new(2, [2.08, 3.]);
    let mut actor = Walker::courtyard(&nav, start)?;
    actor.set_goal(&nav, &[Location::new(2, [2.08, 6.])])?;
    let mut last_pose = actor.current().pose.local().to_vec();
    let mut no_support = 0;
    for _ in 0..300 {
        actor.tick(&nav)?;
        let sample = actor.current();
        no_support += usize::from(sample.feet[1].error.is_none());
        for (previous, next) in last_pose.iter_mut().zip(sample.pose.local()) {
            assert!(next.rotation.is_finite() && next.translation.is_finite());
            assert!(previous.rotation.angle_between(next.rotation) < 0.8);
            *previous = *next;
        }
    }
    assert!(no_support > 40);
    assert_eq!(actor.current().state, WalkState::Idle);
    assert_eq!(actor.current().feet[1].error, None);
    assert!(!actor.current().feet[1].planted);
    Ok(())
}

#[test]
fn route_changes_and_stop_do_not_reset_motion_and_blockage_is_recoverable() -> anyhow::Result<()> {
    let mut nav = ramp(0.)?;
    let mut actor = Walker::courtyard(&nav, Location::new(0, [2., 2.]))?;
    actor.set_goal(&nav, &[Location::new(0, [8., 2.])])?;
    for _ in 0..50 {
        actor.tick(&nav)?;
    }
    let before = actor.current().position;
    let phase = actor.current().phase;
    actor.set_goal(&nav, &[Location::new(0, [8., 4.])])?;
    assert_eq!(actor.current().position, before);
    assert_eq!(actor.current().phase, phase);
    nav.set_obstacle(
        34,
        Some(Footprint {
            level: 0,
            min: [5., 0.],
            max: [5.5, 8.],
        }),
    )?;
    actor.tick(&nav)?;
    assert_eq!(actor.current().failure, Some(RouteError::Isolated));
    assert_eq!(actor.current().position, before);
    nav.set_obstacle(34, None)?;
    for _ in 0..75 {
        actor.tick(&nav)?;
    }
    assert!(actor.current().position.distance(before) > 0.3);
    assert_eq!(actor.current().failure, None);
    let before = actor.current().position;
    actor.stop();
    let mut last = actor.current().speed;
    for _ in 0..60 {
        actor.tick(&nav)?;
        assert!(actor.current().speed <= last);
        last = actor.current().speed;
    }
    assert!((0.02..0.5).contains(&actor.current().position.distance(before)));
    assert_eq!(actor.current().state, WalkState::Idle);
    Ok(())
}

#[test]
fn crosses_the_courtyard_stairs_using_authored_support() -> anyhow::Result<()> {
    let nav = courtyard_navigation(&courtyard())?;
    let [start, goal] = NAVIGATION_ROUTE;
    let mut actor = Walker::courtyard(&nav, start)?;
    actor.set_goal(&nav, &[goal])?;
    let mut stair_contacts = 0;
    for _ in 0..1_400 {
        actor.tick(&nav)?;
        let current = actor.current();
        if current.transition.is_some() {
            stair_contacts += current
                .feet
                .iter()
                .filter(|foot| foot.planted && foot.error.unwrap_or(1.) < 0.10)
                .count();
        }
    }
    assert!(actor
        .current()
        .position
        .abs_diff_eq(Vec3::new(12., 3.12, 7.), 1e-5));
    assert!(stair_contacts > 30, "stair contacts={stair_contacts}");
    Ok(())
}
