use oh_sim::attendance::{Attendance, AttendanceEvent, AttendanceKind, Presence, Schedule};

#[test]
fn pending_departure_respects_grace_period_and_rewards_return_once() -> anyhow::Result<()> {
    let mut attendance =
        Attendance::new(Schedule::weekdays(AttendanceKind::Work, 10, 12, 15, 40)?, 8);
    assert_eq!(attendance.next_minute(), Some(10));
    assert_eq!(attendance.observe_minute(9, true)?, None);
    assert_eq!(attendance.observe_minute(10, false)?, None);
    assert_eq!(attendance.presence(), Presence::Waiting);
    assert_eq!(
        attendance.observe_minute(11, true)?,
        Some(AttendanceEvent::Departed { late: true })
    );
    assert_eq!(attendance.presence(), Presence::Away);
    assert_eq!(attendance.next_minute(), Some(15));
    assert_eq!(attendance.observe_minute(12, false)?, None);
    assert_eq!(attendance.observe_minute(13, false)?, None);
    assert_eq!(attendance.observe_minute(14, false)?, None);
    assert_eq!(
        attendance.observe_minute(15, false)?,
        Some(AttendanceEvent::Returned { credit: 30 })
    );
    assert_eq!(attendance.observe_minute(15, false)?, None);
    assert_eq!(attendance.presence(), Presence::Home);
    assert_eq!(attendance.summary().attended, 1);
    assert_eq!(attendance.summary().late, 1);
    assert_eq!(attendance.summary().missed, 0);
    assert_eq!(attendance.summary().credit, 30);
    Ok(())
}

#[test]
fn a_missed_school_day_is_followed_by_a_weekend_and_a_new_visit() -> anyhow::Result<()> {
    let friday = 4 * 1_440;
    let monday = 7 * 1_440;
    let mut attendance = Attendance::new(
        Schedule::weekdays(AttendanceKind::School, 1, 3, 5, 8)?,
        friday,
    );
    let mut events = Vec::new();
    for minute in friday + 1..=monday + 5 {
        if let Some(event) = attendance.observe_minute(minute, minute > friday + 3)? {
            events.push((minute, event));
        }
    }
    assert_eq!(
        events,
        [
            (friday + 3, AttendanceEvent::Missed),
            (monday + 1, AttendanceEvent::Departed { late: false }),
            (monday + 5, AttendanceEvent::Returned { credit: 8 }),
        ]
    );
    assert_eq!(attendance.summary().attended, 1);
    assert_eq!(attendance.summary().late, 0);
    assert_eq!(attendance.summary().missed, 1);
    assert_eq!(attendance.summary().credit, 8);
    Ok(())
}
