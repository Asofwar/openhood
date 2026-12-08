use super::{audio, viewer::LotCamera};
use oh_audio::{demo_bank, Listener, Mixer, Output, FRAMES_PER_TICK};
use oh_sim::interactions::AudioEvent;

const LEAD: u64 = 4 * FRAMES_PER_TICK;

/// Device playback for scene audio, aligned to the first simulation event.
pub struct LotAudio {
    output: Option<Output>,
    anchor: Option<(u64, u64)>,
}

impl Default for LotAudio {
    fn default() -> Self {
        Self::new()
    }
}

impl LotAudio {
    /// Opens the default audio endpoint when one is available.
    pub fn new() -> Self {
        let output = demo_bank()
            .ok()
            .and_then(|bank| Mixer::new(bank, 16, Listener::default()).ok())
            .and_then(|mixer| Output::open(mixer).ok());
        Self {
            output,
            anchor: None,
        }
    }

    /// Reports whether the output can receive commands.
    pub fn available(&self) -> bool {
        self.output.as_ref().is_some_and(Output::healthy)
    }

    /// Discards pending output from the previous scene before a new session starts.
    pub fn reset(&mut self) {
        self.output.take();
        *self = Self::new();
    }

    /// Sets the output gain for the scene.
    pub fn volume(&self, volume: f32) {
        if let Some(output) = &self.output {
            output.set_volume(volume);
        }
    }

    /// Updates the stereo listener from the current camera.
    pub fn listener(&self, camera: &LotCamera) {
        if let (Some(output), Ok(listener)) = (
            &self.output,
            Listener::new(camera.eye.to_array(), camera.right().to_array()),
        ) {
            output.set_listener(listener);
        }
    }

    /// Schedules fixed-tick events without introducing a delay after loading a save.
    pub fn publish(&mut self, events: impl Iterator<Item = AudioEvent>) {
        let Some(output) = self.output.as_ref().filter(|output| output.healthy()) else {
            return;
        };
        let mut commands = events.map(audio::cue);
        if let Some((first, command)) = commands.next() {
            // Restore headroom after a delayed render update without bunching its cues.
            let minimum = output.frame().saturating_add(LEAD);
            let start = self.anchor.map_or(minimum, |(simulation, device)| {
                device
                    .saturating_add(first.saturating_sub(simulation))
                    .max(minimum)
            });
            self.anchor = Some((first, start));
            for (frame, command) in std::iter::once((first, command)).chain(commands) {
                output.schedule(start.saturating_add(frame.saturating_sub(first)), command);
            }
        }
    }
}
