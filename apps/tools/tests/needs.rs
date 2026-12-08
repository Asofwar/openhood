use oh_sim::{
    interactions::{ActionTarget, EventKind, Origin, Outcome, Phase},
    locomotion::Walker,
    navigation::{Footprint, Location},
    needs::{Decision, Need, NeedEvent, NeedEventKind, NeedValues, NeedsProfile},
};
use oh_tools::lot_data::demo::{
    actions::{self, ACTOR, REST, WATER},
    courtyard, courtyard_navigation,
};

#[test]
fn low_energy_selects_rest_and_replays_identically() -> anyhow::Result<()> {
    type Log = Vec<(NeedValues, Vec<NeedEvent>)>;
    let run = || -> anyhow::Result<Log> {
        let lot = courtyard();
        let nav = courtyard_navigation(&lot)?;
        let mut scene = actions::scene(&lot, &nav)?;
        scene.configure_needs(ACTOR, actions::needs_profile()?, true)?;
        let mut log = Vec::new();
        for _ in 0..1_200 {
            scene.tick(&nav, oh_script::evaluate)?;
            scene.take_events();
            log.push((scene.need_values(ACTOR).unwrap(), scene.take_need_events()));
        }
        let first = log.iter().flat_map(|(_, events)| events).next().unwrap();
        assert!(
            matches!(first.kind, NeedEventKind::Decision(Decision::Selected(choice))
            if (choice.action, choice.target) == REST)
        );
        assert!(log.iter().flat_map(|(_, events)| events).any(|event|
            matches!(event.kind, NeedEventKind::Finished { action, outcome: Outcome::Completed, origin: Origin::Autonomous, .. }
                if action == REST.0) && event.values.energy_milli > 45_000
        ));
        assert_eq!(scene.reserved_by(REST.1), None);
        Ok(log)
    };
    assert_eq!(run()?, run()?);
    Ok(())
}

#[test]
fn unavailable_rest_is_explained_and_explicit_command_preempts_without_gain() -> anyhow::Result<()>
{
    let lot = courtyard();
    let nav = courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    scene.configure_needs(ACTOR, actions::needs_profile()?, true)?;
    let mut executing = None;
    for _ in 0..1_000 {
        scene.tick(&nav, oh_script::evaluate)?;
        if let Some((rest, Phase::Executing)) = scene.phase(ACTOR) {
            executing = Some(rest);
            break;
        }
    }
    let rest = executing.expect("autonomous rest began the clip");
    let player = scene.enqueue(ACTOR, WATER.0, WATER.1)?;
    let mut changed = false;
    for _ in 0..1_500 {
        scene.tick(&nav, oh_script::evaluate)?;
        for event in scene.take_events() {
            if event.ticket == rest {
                assert_ne!(event.kind, EventKind::Finished(Outcome::Completed));
                if event.kind == EventKind::Finished(Outcome::Cancelled) {
                    assert!(scene.energy(ACTOR).unwrap() < 30);
                    changed = true;
                    scene.remove_target(REST.1);
                }
            }
            if event.ticket == player && event.kind == EventKind::Finished(Outcome::Completed) {
                assert!(changed);
                assert_eq!(scene.reserved_by(WATER.1), None);
            }
        }
    }
    let events = scene.take_need_events();
    assert!(events.iter().any(
        |event| matches!(event.kind, NeedEventKind::Decision(Decision::Player { action, target })
        if (action, target) == WATER)
    ));
    assert!(events.iter().any(
        |event| matches!(event.kind, NeedEventKind::Decision(Decision::Unavailable(counts))
        if counts.missing == 1)
    ));
    assert!(events.iter().any(|event| matches!(event.kind,
        NeedEventKind::Finished { outcome: Outcome::Completed, origin: Origin::Player, action, .. } if action == WATER.0)));
    assert!(scene.energy(ACTOR).unwrap() < 30);
    assert_eq!(scene.reserved_by(REST.1), None);
    Ok(())
}

#[test]
fn decay_and_effects_respect_both_bounds() -> anyhow::Result<()> {
    let lot = courtyard();
    let nav = courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    let profile = |energy, engagement, decay, effect| {
        NeedsProfile::from_json(&format!(
            r#"{{
        "version":1,
        "initial":{{"energy":{energy},"engagement":{engagement}}},
        "decay_milli_per_tick":{{"energy":{decay},"engagement":{decay}}},
        "decision_interval_ticks":60,
        "cancel_cooldown_ticks":180,
        "distance_penalty_per_meter":0,
        "actions":[{{"id":1,"need":"energy","threshold":50,"weight":1,"engagement_delta":{effect}}}]
    }}"#
        ))
    };
    scene.configure_needs(ACTOR, profile(1, 1, 1_000, 0)?, false)?;
    for _ in 0..4 {
        scene.tick(&nav, oh_script::evaluate)?;
    }
    assert_eq!(
        scene.need_values(ACTOR).unwrap(),
        NeedValues {
            energy_milli: 0,
            engagement_milli: 0
        }
    );
    scene.configure_needs(ACTOR, profile(98, 99, 0, 40)?, false)?;
    scene.enqueue(ACTOR, REST.0, REST.1)?;
    for _ in 0..1_000 {
        scene.tick(&nav, oh_script::evaluate)?;
        if !scene.needs_ticks() {
            break;
        }
    }
    assert_eq!(
        scene.need_values(ACTOR).unwrap(),
        NeedValues {
            energy_milli: 100_000,
            engagement_milli: 100_000
        }
    );
    Ok(())
}

#[test]
fn scoring_excludes_busy_and_unreachable_targets_and_breaks_ties_by_id() -> anyhow::Result<()> {
    let lot = courtyard();
    let mut nav = courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    scene.configure_needs(ACTOR, actions::needs_profile()?, true)?;
    scene.add_actor(
        2,
        Walker::courtyard(&nav, Location::new(1, [12.5, 15.]))?,
        20,
    )?;
    scene.enqueue(2, REST.0, REST.1)?;
    scene.tick(&nav, oh_script::evaluate)?;
    assert_eq!(scene.reserved_by(REST.1), Some(2));
    assert!(scene
        .take_need_events()
        .iter()
        .any(|event| matches!(event.kind,
        NeedEventKind::Decision(Decision::Unavailable(counts)) if counts.busy == 1)));

    nav.set_obstacle(
        99,
        Some(Footprint {
            level: 1,
            min: [10.7, 12.9],
            max: [13.3, 13.1],
        }),
    )?;
    let mut scene = actions::scene(&lot, &nav)?;
    scene.configure_needs(ACTOR, actions::needs_profile()?, true)?;
    scene.tick(&nav, oh_script::evaluate)?;
    assert!(scene
        .take_need_events()
        .iter()
        .any(|event| matches!(event.kind,
        NeedEventKind::Decision(Decision::Unavailable(counts)) if counts.unreachable == 1)));
    for id in [31, 30] {
        scene.add_target(ActionTarget {
            id,
            action: REST.0,
            approaches: vec![Location::new(1, [12., 16.8])],
            facing: [12., 18.],
            anchor: None,
            care: 0,
        })?;
    }
    for _ in 0..60 {
        scene.tick(&nav, oh_script::evaluate)?;
    }
    assert!(scene
        .take_need_events()
        .iter()
        .any(|event| matches!(event.kind,
        NeedEventKind::Decision(Decision::Selected(choice)) if choice.target == 30)));
    assert_eq!(scene.reserved_by(30), Some(ACTOR));
    assert_eq!(scene.reserved_by(31), None);
    Ok(())
}

#[test]
fn low_engagement_selects_plant_care_when_energy_is_satisfied() -> anyhow::Result<()> {
    let lot = courtyard();
    let nav = courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    let mut profile: serde_json::Value =
        serde_json::from_str(include_str!("../../../crates/ui/demo/courtyard/needs.json"))?;
    profile["initial"] = serde_json::json!({ "energy": 80, "engagement": 5 });
    scene.configure_needs(ACTOR, NeedsProfile::from_json(&profile.to_string())?, true)?;
    scene.tick(&nav, oh_script::evaluate)?;
    let first = scene.take_need_events().pop().unwrap();
    assert!(
        matches!(first.kind, NeedEventKind::Decision(Decision::Selected(choice))
        if choice.need == Need::Engagement && (choice.action, choice.target) == WATER)
    );
    for _ in 0..900 {
        scene.tick(&nav, oh_script::evaluate)?;
        if let Some(finished) = scene.take_need_events().into_iter().find(|event| {
            matches!(
                event.kind,
                NeedEventKind::Finished {
                    outcome: Outcome::Completed,
                    ..
                }
            )
        }) {
            assert!(finished.values.engagement_milli > 30_000);
            assert!(finished.values.energy_milli < 77_000);
            assert_eq!(scene.care(WATER.1), Some(55));
            assert_eq!(scene.reserved_by(WATER.1), None);
            return Ok(());
        }
    }
    anyhow::bail!("autonomous plant care did not complete");
}
