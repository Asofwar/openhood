use std::time::Duration;

use oh_sim::{
    attendance::Presence,
    clock::GameSpeed,
    interactions::{EventKind, Outcome, Phase},
    social::{SocialAction, SocialOutcome},
};
use oh_tools::lot_data::{
    demo::{self, actions},
    household_demo::HouseholdSession,
};

#[test]
fn restores_an_actor_halfway_up_the_stairs() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("stairs.ohs");
    let mut original = HouseholdSession::new(None)?;
    original.household.set_selected_autonomy(false)?;
    original.household.select(2)?;
    original.household.set_selected_autonomy(false)?;
    let nav = demo::courtyard_navigation(&demo::courtyard())?;
    let goal = demo::NAVIGATION_ROUTE[1];
    original.household.scene_mut().walk_to(&nav, 1, &[goal])?;
    for _ in 0..1_200 {
        original.tick()?;
        if original
            .household
            .scene()
            .walker(1)
            .unwrap()
            .current()
            .transition
            .is_some()
        {
            break;
        }
    }
    for _ in 0..120 {
        original.tick()?;
    }
    assert!(original
        .household
        .scene()
        .walker(1)
        .unwrap()
        .current()
        .transition
        .is_some());
    original.save(&path)?;
    let mut restored = HouseholdSession::load(&path)?;
    for _ in 0..600 {
        original.tick()?;
        restored.tick()?;
        let a = original.household.scene().walker(1).unwrap().current();
        let b = restored.household.scene().walker(1).unwrap().current();
        assert_eq!(
            (a.position, a.level, a.transition),
            (b.position, b.level, b.transition)
        );
    }
    assert_eq!(
        restored
            .household
            .scene()
            .walker(1)
            .unwrap()
            .current()
            .level,
        goal.level
    );
    Ok(())
}

#[test]
fn a_save_during_an_approach_keeps_the_route_and_queued_actions() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("family.ohs");
    let mut original = HouseholdSession::new(None)?;
    original.household.set_selected_autonomy(false)?;
    original.household.select(2)?;
    original.household.set_selected_autonomy(false)?;
    let first = original
        .household
        .enqueue_selected(actions::REST.0, actions::REST.1)?;
    original
        .household
        .enqueue_selected(actions::WATER.0, actions::WATER.1)?;
    original
        .household
        .scene_mut()
        .calendar_mut()
        .unwrap()
        .set_speed(GameSpeed::Fast);
    original.advance(Duration::from_millis(255))?;
    assert_eq!(
        original.household.scene().phase(2),
        Some((first, Phase::Approaching))
    );
    assert_eq!(original.household.scene().queued(2), 1);
    original.save(&path)?;
    let mut restored = HouseholdSession::load(&path)?;

    assert_eq!(restored.household.selected(), 2);
    assert_eq!(
        original.household.scene().frame(2)?.pose.skinning(),
        restored.household.scene().frame(2)?.pose.skinning()
    );
    assert_eq!(
        restored.household.scene().reserved_by(actions::REST.1),
        Some(2)
    );
    assert_eq!(
        restored.household.scene().phase(2),
        Some((first, Phase::Approaching))
    );
    let collect = |session: &mut HouseholdSession| -> anyhow::Result<_> {
        session.household.scene_mut().take_events();
        session
            .household
            .scene_mut()
            .take_audio_events()
            .for_each(drop);
        let mut outcomes = Vec::new();
        let mut audio = Vec::new();
        for _ in 0..1_800 {
            session.tick()?;
            let scene = session.household.scene_mut();
            outcomes.extend(
                scene
                    .take_events()
                    .into_iter()
                    .map(|e| (e.tick, e.ticket, e.kind)),
            );
            audio.extend(
                scene
                    .take_audio_events()
                    .map(|e| (e.tick, e.kind, e.source)),
            );
        }
        let scene = session.household.scene();
        let position = scene.walker(2).unwrap().current().position;
        Ok((
            outcomes,
            audio,
            scene.need_values(2),
            scene.gardening(2),
            scene.care(actions::WATER.1),
            scene.calendar().unwrap().minute(),
            position,
        ))
    };
    let expected = collect(&mut original)?;
    assert!(!expected.0.is_empty());
    assert_eq!(collect(&mut restored)?, expected);
    Ok(())
}

#[test]
fn checkpoints_preserve_an_active_social_pair_and_school_presence() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("family.ohs");
    let mut original = HouseholdSession::new(None)?;
    original.household.set_selected_autonomy(false)?;
    let ticket = original
        .household
        .enqueue_social_selected(2, SocialAction::Greet)?;
    original.household.select(2)?;
    original.household.set_selected_autonomy(false)?;
    for _ in 0..20 {
        original.tick()?;
    }
    assert_eq!(
        original.household.scene().phase(1),
        Some((ticket, Phase::Executing))
    );
    original.save(&path)?;
    let mut restored = HouseholdSession::load(&path)?;
    assert_eq!(restored.household.scene().social_partner(2), Some(1));
    for session in [&mut original, &mut restored] {
        for _ in 0..60 {
            session.tick()?;
        }
    }
    let expected = original.household.scene_mut().take_social_events();
    assert_eq!(expected.len(), 1);
    assert_eq!(expected[0].outcome, SocialOutcome::Completed);
    assert_eq!(
        restored.household.scene_mut().take_social_events(),
        expected
    );
    let scene = restored.household.scene_mut();
    scene.calendar_mut().unwrap().set_speed(GameSpeed::Fast);
    while restored.household.scene().calendar().unwrap().minute() < 8 * 60 {
        restored.advance(Duration::from_secs(1))?;
    }
    assert_eq!(
        restored.household.scene().attendance(2).unwrap().presence,
        Presence::Away
    );
    restored.save(&path)?;
    original = HouseholdSession::load(&path)?;
    assert_eq!(
        original.household.scene().attendance(2),
        restored.household.scene().attendance(2)
    );
    assert_eq!(original.household.scene().relationship(1, 2), Some(8));
    assert!(original.household.scene().walker(2).is_none());
    assert_eq!(original.run_days(1)?, restored.run_days(1)?);
    Ok(())
}

#[test]
fn restoring_an_executing_action_keeps_its_original_completion_and_effect() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("family.ohs");
    let mut original = HouseholdSession::new(None)?;
    original.household.set_selected_autonomy(false)?;
    original.household.select(2)?;
    original.household.set_selected_autonomy(false)?;
    let ticket = original
        .household
        .enqueue_selected(actions::REST.0, actions::REST.1)?;
    let nav = demo::courtyard_navigation(original.lot())?;
    let mut effects = Vec::new();
    for _ in 0..1_200 {
        // The script runs within one simulation tick. A paused test worker
        // must not consume its Lua time budget while preparing the checkpoint.
        original.household.scene_mut().tick(&nav, |source, state| {
            let result = oh_script::evaluate_at_elapsed(source, state, Duration::ZERO);
            if let Ok(effect) = &result {
                effects.push((
                    state.actor,
                    state.target,
                    effect.energy_delta,
                    effect.care_delta,
                ));
            }
            result
        })?;
        if original.household.scene().phase(2) == Some((ticket, Phase::Executing)) {
            break;
        }
    }
    assert_eq!(
        original.household.scene().phase(2),
        Some((ticket, Phase::Executing)),
        "events before checkpoint: {:?}",
        original.household.scene_mut().take_events()
    );
    assert_eq!(effects, [(2, actions::REST.1, 20, 0)]);
    for _ in 0..20 {
        original.tick()?;
    }
    original.save(&path)?;
    let mut restored = HouseholdSession::load(&path)?;
    let finish = |session: &mut HouseholdSession| -> anyhow::Result<_> {
        session.household.scene_mut().take_events();
        for _ in 0..250 {
            session.tick()?;
            let scene = session.household.scene_mut();
            if let Some(event) = scene.take_events().into_iter().find(|event| {
                event.ticket == ticket && event.kind == EventKind::Finished(Outcome::Completed)
            }) {
                return Ok((
                    event.tick,
                    scene.energy(2),
                    scene.reserved_by(actions::REST.1),
                ));
            }
        }
        anyhow::bail!("saved action did not finish")
    };
    let expected = finish(&mut original)?;
    assert_eq!(expected.2, None, "the completed action releases the bench");
    assert_eq!(expected, finish(&mut restored)?);
    let mut invalid: serde_json::Value = oh_save::read(&path)?;
    invalid["household"]["scene"]["reservations"][actions::REST.1.to_string()][0] = 99.into();
    oh_save::write(&path, &invalid)?;
    assert!(HouseholdSession::load(&path).is_err());
    Ok(())
}
