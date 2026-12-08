use oh_audio::{Command, Sound, FRAMES_PER_TICK};
use oh_sim::interactions::{AudioEvent, AudioEventKind, Cue};

/// Maps a simulation event to a mixer command and its exact scene-relative frame.
pub fn cue(event: AudioEvent) -> (u64, Command) {
    let command = match event.kind {
        AudioEventKind::Step => Command::Play {
            sound: Sound::Step,
            group: None,
            source: event.source,
            gain: 0.85,
        },
        AudioEventKind::Interaction { cue, ticket } => Command::Play {
            sound: match cue {
                Cue::Bench => Sound::Bench,
                Cue::Watering => Sound::Water,
            },
            group: Some(ticket),
            source: event.source,
            gain: 0.95,
        },
        AudioEventKind::Stop(ticket) => Command::Stop(ticket),
    };
    (event.tick.saturating_mul(FRAMES_PER_TICK), command)
}
