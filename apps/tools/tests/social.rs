use oh_sim::{
    attendance::{AttendanceKind, Schedule},
    clock::{GameClock, GameSpeed},
    interactions::Phase,
    locomotion::Walker,
    navigation::Location,
    social::{SocialAction, SocialOutcome},
};
use oh_tools::lot_data::demo::{self, actions};

#[test]
fn reciprocal_requests_meet_and_change_one_symmetric_relationship_in_order() -> anyhow::Result<()> {
    let lot = demo::courtyard();
    let nav = demo::courtyard_navigation(&lot)?;
    let replay = || -> anyhow::Result<_> {
        let mut scene = actions::scene(&lot, &nav)?;
        scene.add_actor(
            2,
            Walker::courtyard(&nav, Location::new(1, [12., 11.]))?,
            45,
        )?;
        let first = scene.enqueue_social(1, 2, SocialAction::Greet)?;
        let second = scene.enqueue_social(2, 1, SocialAction::Disagree)?;
        scene.tick(&nav, oh_script::evaluate)?;
        assert_eq!(scene.phase(1), Some((first, Phase::Approaching)));
        assert_eq!(scene.social_partner(2), Some(1));
        assert_eq!(scene.relationship(1, 2), Some(0));
        let mut events = Vec::new();
        for _ in 0..1_200 {
            scene.tick(&nav, oh_script::evaluate)?;
            events.extend(scene.take_social_events());
            if events.len() == 2 {
                break;
            }
        }
        assert_eq!(scene.social_partner(1), None);
        assert_eq!(scene.social_partner(2), None);
        assert_eq!(scene.relationship(1, 2), Some(3));
        assert_eq!(scene.relationship(2, 1), Some(3));
        assert_eq!(events.len(), 2);
        assert_eq!(
            (events[0].ticket, events[0].outcome, events[0].value),
            (first, SocialOutcome::Completed, 8)
        );
        assert_eq!(
            (events[1].ticket, events[1].outcome, events[1].value),
            (second, SocialOutcome::Completed, 3)
        );
        Ok(events)
    };
    assert_eq!(replay()?, replay()?);
    Ok(())
}

#[test]
fn a_queued_social_request_cannot_follow_a_partner_to_school() -> anyhow::Result<()> {
    let lot = demo::courtyard();
    let nav = demo::courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    let start = Location::new(1, [12., 11.]);
    scene.add_actor(2, Walker::courtyard(&nav, start)?, 45)?;
    let mut clock = GameClock::new(0);
    clock.set_speed(GameSpeed::Fast);
    scene.set_calendar(clock)?;
    scene.configure_attendance(
        &nav,
        2,
        Schedule::weekdays(AttendanceKind::School, 1, 2, 150, 10)?,
        start,
    )?;
    scene.enqueue(1, actions::REST.0, actions::REST.1)?;
    let ticket = scene.enqueue_social(1, 2, SocialAction::Greet)?;
    for _ in 0..1_200 {
        scene.tick(&nav, oh_script::evaluate)?;
        if let Some(event) = scene.take_social_events().into_iter().next() {
            assert_eq!(event.ticket, ticket);
            assert_eq!(event.outcome, SocialOutcome::Unavailable);
            assert_eq!(event.value, 0);
            assert!(scene.walker(2).is_none());
            assert!(scene.enqueue_social(1, 2, SocialAction::Greet).is_err());
            return Ok(());
        }
    }
    anyhow::bail!("queued social request was not resolved")
}

#[test]
fn cancelling_while_approaching_releases_both_participants_without_effect() -> anyhow::Result<()> {
    let lot = demo::courtyard();
    let nav = demo::courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    scene.add_actor(
        2,
        Walker::courtyard(&nav, Location::new(1, [12., 11.]))?,
        45,
    )?;
    let request = scene.enqueue_social(1, 2, SocialAction::Greet)?;
    let queued = scene.enqueue_social(1, 2, SocialAction::Disagree)?;
    scene.tick(&nav, oh_script::evaluate)?;
    assert!(scene.cancel(1, queued));
    scene.tick(&nav, oh_script::evaluate)?;
    assert_eq!(scene.take_social_events()[0].ticket, queued);
    assert_eq!(scene.social_partner(2), Some(1));
    assert!(scene.cancel(1, request));
    scene.tick(&nav, oh_script::evaluate)?;
    let events = scene.take_social_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, SocialOutcome::Cancelled);
    assert_eq!(scene.relationship(1, 2), Some(0));
    assert_eq!(scene.social_partner(1), None);
    assert_eq!(scene.social_partner(2), None);
    assert!(scene.enqueue_social(1, 99, SocialAction::Greet).is_err());
    Ok(())
}

#[test]
fn repeated_actions_respect_both_relationship_bounds() -> anyhow::Result<()> {
    let lot = demo::courtyard();
    let nav = demo::courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    scene.add_actor(
        2,
        Walker::courtyard(&nav, Location::new(1, [13., 15.]))?,
        45,
    )?;
    for _ in 0..15 {
        scene.enqueue_social(1, 2, SocialAction::Greet)?;
    }
    for _ in 0..44 {
        scene.enqueue_social(1, 2, SocialAction::Disagree)?;
    }
    let mut completed = Vec::new();
    for _ in 0..6_000 {
        scene.tick(&nav, oh_script::evaluate)?;
        completed.extend(scene.take_social_events());
        if completed.len() == 59 {
            break;
        }
    }
    assert_eq!(completed.len(), 59);
    assert!(completed
        .iter()
        .all(|event| event.outcome == SocialOutcome::Completed));
    assert_eq!(completed[14].value, 100);
    assert_eq!(completed[58].value, -100);
    assert_eq!(scene.relationship(2, 1), Some(-100));
    Ok(())
}
