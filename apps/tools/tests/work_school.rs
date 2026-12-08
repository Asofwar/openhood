use std::time::Duration;

use oh_sim::{
    attendance::{AttendanceEvent, AttendanceKind, Presence, Schedule},
    clock::{GameClock, GameSpeed},
    interactions::Phase,
    locomotion::Walker,
    navigation::Location,
};
use oh_tools::lot_data::demo::{self, actions};

#[test]
fn work_and_school_are_processed_at_fixed_ticks_through_the_weekend() -> anyhow::Result<()> {
    let courtyard = demo::courtyard();
    let nav = demo::courtyard_navigation(&courtyard)?;
    let mut scene = actions::scene(&courtyard, &nav)?;
    let actor = actions::ACTOR;
    let student = 2;
    let at_door = Location::new(1, [13., 15.]);
    let friday = 4 * 1_440;
    let monday = 7 * 1_440;
    scene.add_actor(
        student,
        Walker::courtyard(&nav, demo::NAVIGATION_ROUTE[0])?,
        40,
    )?;
    let mut clock = GameClock::new(friday);
    clock.set_speed(GameSpeed::Fast);
    scene.set_calendar(clock)?;
    for (member, kind, deadline) in [
        (actor, AttendanceKind::Work, 4),
        (student, AttendanceKind::School, 2),
    ] {
        scene.configure_attendance(
            &nav,
            member,
            Schedule::weekdays(kind, 1, deadline, 6, 40)?,
            at_door,
        )?;
        let action = if member == actor {
            actions::REST
        } else {
            actions::WATER
        };
        scene.enqueue(member, action.0, action.1)?;
    }
    scene.advance(&nav, Duration::from_millis(250), oh_script::evaluate)?;
    assert_eq!(scene.attendance(actor).unwrap().presence, Presence::Waiting);
    assert!(matches!(scene.phase(actor), Some((_, Phase::Approaching))));
    scene.stop(actor);
    scene.advance(&nav, Duration::from_millis(250), oh_script::evaluate)?;
    assert_eq!(scene.attendance(student).unwrap().summary.missed, 1);
    while scene.attendance(actor).unwrap().presence != Presence::Away {
        assert!(scene.calendar().unwrap().minute() < friday + 4);
        scene.tick(&nav, oh_script::evaluate)?;
    }
    let away = scene.attendance(actor).unwrap();
    assert_eq!(away.kind, AttendanceKind::Work);
    assert_eq!(away.next_minute, Some(friday + 6));
    assert!(scene.walker(actor).is_none());
    assert!(scene
        .enqueue(actor, actions::REST.0, actions::REST.1)
        .is_err());
    while scene.calendar().unwrap().minute() < friday + 6 {
        scene.tick(&nav, oh_script::evaluate)?;
    }
    let point = scene.walker(actor).unwrap().current().position;
    assert_eq!([point.x, point.z], at_door.xz);
    assert_eq!(scene.attendance(actor).unwrap().summary.late, 1);

    // A render-sized update can span multiple accelerated calendar minutes.
    while scene.calendar().unwrap().minute() < monday + 6 {
        scene.advance(&nav, Duration::from_secs(1), oh_script::evaluate)?;
        scene.take_events();
        scene.calendar_mut().unwrap().take_events().for_each(drop);
    }
    let log = scene.take_attendance_events();
    assert!(!log
        .iter()
        .any(|event| event.minute > friday + 6 && event.minute < monday + 1));
    assert_eq!(
        log.iter()
            .filter(|event| matches!(event.event, AttendanceEvent::Returned { .. }))
            .count(),
        3
    );
    assert_eq!(scene.attendance(actor).unwrap().summary.attended, 2);
    assert_eq!(scene.attendance(student).unwrap().summary.attended, 1);
    assert_eq!(scene.attendance(actor).unwrap().summary.credit, 70);
    assert_eq!(scene.attendance(student).unwrap().summary.credit, 40);
    Ok(())
}
