use std::time::Duration;

use oh_audio::{Command, Sound, FRAMES_PER_TICK};
use oh_sim::interactions::{AudioEvent, AudioEventKind, Cue};
use oh_tools::lot_data::{
    audio,
    demo::{
        actions::{self, ACTOR, REST, WATER},
        courtyard, courtyard_navigation,
    },
};

fn simulate(presentation_hz: u64) -> anyhow::Result<Vec<AudioEvent>> {
    let lot = courtyard();
    let nav = courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    scene.enqueue(ACTOR, REST.0, REST.1)?;
    scene.enqueue(ACTOR, WATER.0, WATER.1)?;
    let mut events = Vec::new();
    for frame in 1..=26 * presentation_hz {
        let since = |n: u64| n * 1_000_000_000 / presentation_hz;
        scene.advance(
            &nav,
            Duration::from_nanos(since(frame) - since(frame - 1)),
            oh_script::evaluate,
        )?;
        events.extend(scene.take_audio_events());
        scene.take_events();
    }
    assert!(!scene.needs_ticks());
    Ok(events)
}

#[test]
fn presentation_rate_does_not_change_contact_cues_or_audio_frames() -> anyhow::Result<()> {
    let baseline = simulate(60)?;
    assert_eq!(baseline, simulate(24)?);
    assert_eq!(baseline, simulate(144)?);
    let steps = baseline
        .iter()
        .filter(|event| event.kind == AudioEventKind::Step)
        .count();
    assert!(steps >= 16, "only {steps} recorded steps");
    let cues: Vec<_> = baseline
        .iter()
        .filter_map(|&event| {
            if let AudioEventKind::Interaction { cue, .. } = event.kind {
                Some((cue, event.tick, audio::cue(event)))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(cues.len(), 2);
    assert_eq!([cues[0].0, cues[1].0], [Cue::Bench, Cue::Watering]);
    for (&(cue, tick, (frame, command)), expected) in cues.iter().zip([Sound::Bench, Sound::Water])
    {
        assert_eq!(frame, tick * FRAMES_PER_TICK, "{cue:?}");
        assert!(
            matches!(command, Command::Play { sound, group: Some(_), .. } if sound == expected)
        );
    }
    Ok(())
}

#[test]
fn cancelling_the_action_stops_its_scheduled_voice_only() -> anyhow::Result<()> {
    let lot = courtyard();
    let nav = courtyard_navigation(&lot)?;
    let mut scene = actions::scene(&lot, &nav)?;
    let ticket = scene.enqueue(ACTOR, REST.0, REST.1)?;
    for _ in 0..1_200 {
        scene.tick(&nav, oh_script::evaluate)?;
        let events: Vec<_> = scene.take_audio_events().collect();
        scene.take_events();
        if let Some(cue) = events
            .iter()
            .find(|event| matches!(event.kind, AudioEventKind::Interaction { .. }))
        {
            assert!(scene.cancel(ACTOR, ticket));
            scene.tick(&nav, oh_script::evaluate)?;
            let stop = scene
                .take_audio_events()
                .find(|event| event.kind == AudioEventKind::Stop(ticket))
                .unwrap();
            assert_eq!(stop.tick, cue.tick + 1);
            assert!(matches!(audio::cue(stop), (frame, Command::Stop(group))
                if frame == stop.tick * FRAMES_PER_TICK && group == ticket));
            return Ok(());
        }
    }
    anyhow::bail!("bench cue was not emitted");
}
