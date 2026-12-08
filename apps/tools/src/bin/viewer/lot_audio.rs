use oh_audio::{demo_bank, Listener, Mixer, Output, FRAMES_PER_TICK};
use oh_sim::interactions::AudioEvent;
use oh_tools::lot_data::{audio, viewer::LotCamera};

const LEAD: u64 = 4 * FRAMES_PER_TICK;

pub(super) struct LotAudio {
    output: Option<Output>,
    origin: u64,
}

impl LotAudio {
    pub fn new() -> Self {
        let output = demo_bank()
            .ok()
            .and_then(|bank| Mixer::new(bank, 16, Listener::default()).ok())
            .and_then(|mixer| Output::open(mixer).ok());
        let origin = output
            .as_ref()
            .map_or(0, |output| output.frame().saturating_add(LEAD));
        Self { output, origin }
    }

    pub fn available(&self) -> bool {
        self.output.as_ref().is_some_and(Output::healthy)
    }

    pub fn volume(&self, volume: f32) {
        if let Some(output) = &self.output {
            output.set_volume(volume);
        }
    }

    pub fn listener(&self, camera: &LotCamera) {
        if let (Some(output), Ok(listener)) = (
            &self.output,
            Listener::new(camera.eye.to_array(), camera.right().to_array()),
        ) {
            output.set_listener(listener);
        }
    }

    pub fn publish(&mut self, events: impl Iterator<Item = AudioEvent>) {
        let Some(output) = self.output.as_ref().filter(|output| output.healthy()) else {
            return;
        };
        let mut commands = events.map(audio::cue);
        if let Some((first, command)) = commands.next() {
            // Restore headroom after a delayed render update without bunching its cues.
            let minimum = output.frame().saturating_add(LEAD).saturating_sub(first);
            self.origin = self.origin.max(minimum);
            for (frame, command) in std::iter::once((first, command)).chain(commands) {
                output.schedule(self.origin.saturating_add(frame), command);
            }
        }
    }
}
