use std::time::Duration;

use oh_anim::demo::Motion;
use oh_sim::{
    clock::{CalendarEvent, CalendarEventKind, GameClock, GameSpeed},
    interactions::{Action, ActionTarget, Cue, EventKind, InteractionScene, Outcome, Phase},
    locomotion::Walker,
    navigation::{Location, RouteError},
};
use oh_tools::lot_data::demo::{actions, courtyard, courtyard_navigation};

const START: Location = Location::new(1, [12., 15.]);
const BENCH: u32 = 11;
const APPROACH: Location = Location::new(1, [9.6, 7.2]);

#[test]
fn calendar_keeps_fixed_steps_and_orders_events_through_midnight() -> anyhow::Result<()> {
    let nav = courtyard_navigation(&courtyard())?;
    let replay = |frames: &[Duration]| -> anyhow::Result<_> {
        let mut scene = InteractionScene::new(&[action("return {version=1}")])?;
        scene.add_actor(1, Walker::courtyard(&nav, START)?, 30)?;
        scene.add_target(target(APPROACH))?;
        let mut clock = GameClock::new(1_439);
        clock.schedule(1_440, 12)?;
        clock.schedule(1_440, 3)?;
        clock.schedule(1_441, 2)?;
        assert!(clock.schedule(1_440, 3).is_err());
        assert!(clock.schedule(1_439, 1).is_err());
        scene.set_calendar(clock)?;

        assert!(scene.needs_ticks());
        scene.advance(&nav, Duration::from_millis(955), oh_script::evaluate)?;
        assert_eq!(scene.tick_index(), 57);
        let clock = scene.calendar_mut().unwrap();
        assert_eq!(clock.minute(), 1_439);
        clock.set_speed(GameSpeed::Paused);
        let request = scene.enqueue(1, 10, BENCH)?;
        assert!(!scene.needs_ticks());
        scene.advance(&nav, Duration::from_secs(5), oh_script::evaluate)?;
        scene.tick(&nav, oh_script::evaluate)?;
        assert_eq!(scene.tick_index(), 57);
        assert_eq!(scene.queued(1), 1);
        assert!(scene.phase(1).is_none());
        let clock = scene.calendar_mut().unwrap();
        assert_eq!(clock.minute(), 1_439);
        clock.set_speed(GameSpeed::Fast);
        assert!(scene.needs_ticks());
        assert!(scene
            .advance(&nav, Duration::from_secs(2), oh_script::evaluate)
            .is_err());
        assert_eq!(scene.tick_index(), 57);

        for &frame in frames {
            scene.advance(&nav, frame, oh_script::evaluate)?;
        }
        assert_eq!(scene.phase(1), Some((request, Phase::Approaching)));
        assert_eq!(scene.tick_index(), 87);
        let clock = scene.calendar_mut().unwrap();
        assert_eq!(clock.minute(), 1_441);
        Ok(clock.take_events().collect::<Vec<_>>())
    };

    let former = replay(&[Duration::from_millis(500)])?;
    let split = replay(&[Duration::from_millis(25); 20])?;
    let event = |tick, minute, kind| CalendarEvent { tick, minute, kind };
    assert_eq!(former, split);
    assert_eq!(
        former,
        [
            event(58, 1440, CalendarEventKind::DayStarted),
            event(58, 1440, CalendarEventKind::MinuteStarted),
            event(58, 1440, CalendarEventKind::Scheduled(3)),
            event(58, 1440, CalendarEventKind::Scheduled(12)),
            event(73, 1441, CalendarEventKind::MinuteStarted),
            event(73, 1441, CalendarEventKind::Scheduled(2)),
        ]
    );
    Ok(())
}

fn action(source: &'static str) -> Action {
    Action {
        id: 10,
        motion: Motion::Sit,
        ticks: 60,
        cue_tick: 28,
        cue: Cue::Bench,
        source,
    }
}

fn target(approach: Location) -> ActionTarget {
    ActionTarget {
        id: BENCH,
        action: 10,
        approaches: vec![approach],
        facing: [9.6, 6.],
        anchor: None,
        care: 25,
    }
}

#[test]
fn queues_and_releases_successful_and_cancelled_transactions() -> anyhow::Result<()> {
    let nav = courtyard_navigation(&courtyard())?;
    let mut scene =
        InteractionScene::new(&[action("return {version=1, energy_delta=25, care_delta=20}")])?;
    scene.add_actor(1, Walker::courtyard(&nav, START)?, 30)?;
    scene.add_target(target(APPROACH))?;
    let first = scene.enqueue(1, 10, BENCH)?;
    let second = scene.enqueue(1, 10, BENCH)?;
    let mut done = Vec::new();
    let mut cues = 0;
    let mut cancel = false;
    for _ in 0..1_200 {
        scene.tick(&nav, oh_script::evaluate)?;
        if scene.phase(1) == Some((second, Phase::Executing)) && !cancel {
            assert_eq!(scene.energy(1), Some(55));
            assert_eq!(scene.care(BENCH), Some(45));
            cancel = true;
        }
        for event in scene.take_events() {
            match event.kind {
                EventKind::Started { .. } if event.ticket == first => {
                    assert_eq!(scene.reserved_by(BENCH), Some(1));
                    assert_eq!(scene.energy(1), Some(30));
                }
                EventKind::Sound(Cue::Bench) => {
                    cues += 1;
                    if event.ticket == second {
                        assert!(scene.cancel(1, second));
                    }
                }
                EventKind::Finished(outcome) => done.push((event.ticket, outcome)),
                _ => {}
            }
        }
        if done.len() == 2 && !scene.needs_ticks() {
            break;
        }
    }
    assert_eq!(
        done,
        [(first, Outcome::Completed), (second, Outcome::Cancelled)]
    );
    assert_eq!(cues, 2);
    assert_eq!(scene.energy(1), Some(55));
    assert_eq!(scene.care(BENCH), Some(45));
    assert_eq!(scene.reserved_by(BENCH), None);
    assert_eq!(scene.queued(1), 0);
    assert_eq!(scene.phase(1), None);
    assert!(!scene.needs_ticks());
    Ok(())
}

#[test]
fn releases_on_removal_route_failure_lua_failure_and_reservation_conflict() -> anyhow::Result<()> {
    let nav = courtyard_navigation(&courtyard())?;
    for (source, approach, expected) in [
        ("return {version=1}", APPROACH, Outcome::TargetRemoved),
        (
            "return {version=1}",
            Location::new(1, [9.6, 8.]),
            Outcome::Unreachable(RouteError::Isolated),
        ),
        ("local q=nil; return q.bad", APPROACH, Outcome::ScriptFailed),
    ] {
        let mut scene = InteractionScene::new(&[action(source)])?;
        scene.add_actor(1, Walker::courtyard(&nav, START)?, 30)?;
        scene.add_actor(
            2,
            Walker::courtyard(&nav, Location::new(1, [12.5, 15.]))?,
            40,
        )?;
        scene.add_target(target(approach))?;
        let second = scene.enqueue(2, 10, BENCH)?;
        let first = scene.enqueue(1, 10, BENCH)?;
        scene.tick(&nav, oh_script::evaluate)?;
        if expected == Outcome::TargetRemoved {
            assert_eq!(scene.reserved_by(BENCH), Some(1));
            assert_eq!(scene.phase(1), Some((first, Phase::Approaching)));
            scene.remove_target(BENCH);
        }
        let mut outcomes = Vec::new();
        for _ in 0..900 {
            outcomes.extend(scene.take_events().into_iter().filter_map(|event| {
                if let EventKind::Finished(outcome) = event.kind {
                    Some((event.ticket, outcome))
                } else {
                    None
                }
            }));
            if outcomes.len() == 2 {
                break;
            }
            scene.tick(&nav, oh_script::evaluate)?;
        }
        if expected == Outcome::Unreachable(RouteError::Isolated) {
            assert!(outcomes.contains(&(second, expected)));
        } else {
            assert!(outcomes.contains(&(second, Outcome::Busy)));
        }
        assert!(outcomes.contains(&(first, expected)));
        assert_eq!(scene.reserved_by(BENCH), None);
        assert_eq!(scene.energy(1), Some(30));
        assert_eq!(scene.energy(2), Some(40));
        assert_eq!(scene.queued(1) + scene.queued(2), 0);
    }
    Ok(())
}

#[test]
fn courtyard_runs_both_authored_lua_actions_and_playback_cues() -> anyhow::Result<()> {
    let lot = courtyard();
    let nav = courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    let actor = actions::ACTOR;
    let (bench_action, bench) = actions::REST;
    let (water_action, planter) = actions::WATER;
    let rest = scene.enqueue(actor, bench_action, bench)?;
    let water = scene.enqueue(actor, water_action, planter)?;
    let mut events = Vec::new();
    for _ in 0..2_400 {
        scene.tick(&nav, oh_script::evaluate)?;
        events.extend(scene.take_events());
        if !scene.needs_ticks() {
            break;
        }
    }
    for (ticket, motion, cue, target) in [
        (rest, Motion::Sit, Cue::Bench, bench),
        (water, Motion::Tend, Cue::Watering, planter),
    ] {
        let track: Vec<_> = events
            .iter()
            .filter(|event| event.ticket == ticket)
            .collect();
        assert!(matches!(
            track.iter().map(|event| &event.kind).collect::<Vec<_>>().as_slice(),
            [EventKind::Approaching, EventKind::Started { motion: clip, .. },
                EventKind::Sound(sound), EventKind::Finished(Outcome::Completed)]
            if *clip == motion && *sound == cue
        ));
        assert!(track.windows(2).all(|pair| pair[0].tick < pair[1].tick));
        assert_eq!(scene.reserved_by(target), None);
    }
    assert_eq!(scene.energy(actor), Some(51));
    assert_eq!(scene.care(planter), Some(55));
    assert_eq!(scene.queued(actor), 0);
    assert!(!scene.needs_ticks());
    Ok(())
}
