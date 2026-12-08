use glam::Vec3;
use thiserror::Error;

use crate::Clip;

const MAX_VOICES: usize = 64;
const MAX_PENDING: usize = 256;

/// Sounds authored for the open demo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Step,
    Bench,
    Water,
}

/// Optional payload for each authored cue.
#[derive(Clone, Default)]
pub struct Bank([Option<Clip>; 3]);

impl Bank {
    /// Registers a clip under a cue.
    pub fn insert(&mut self, sound: Sound, clip: Clip) {
        self.0[sound as usize] = Some(clip);
    }

    /// Returns the cue's clip if available.
    pub fn get(&self, sound: Sound) -> Option<&Clip> {
        self.0[sound as usize].as_ref()
    }
}

/// Listener position and unit right direction in world space, using metres and Y up.
#[derive(Clone, Copy)]
pub struct Listener {
    position: Vec3,
    right: Vec3,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            right: Vec3::X,
        }
    }
}

impl Listener {
    /// Validates and normalizes the listener transform.
    pub fn new(position: [f32; 3], right: [f32; 3]) -> Result<Self, MixError> {
        let position = Vec3::from_array(position);
        let right = Vec3::from_array(right)
            .try_normalize()
            .ok_or(MixError::Listener)?;
        if !position.is_finite() || !right.is_finite() {
            return Err(MixError::Listener);
        }
        Ok(Self { position, right })
    }

    fn gains(self, source: [f32; 3]) -> [f32; 2] {
        let relative = Vec3::from_array(source) - self.position;
        let distance = relative.length();
        let pan = relative
            .try_normalize()
            .map_or(0., |direction| direction.dot(self.right).clamp(-1., 1.));
        let level = 1. / (1. + 0.22 * distance);
        [
            level * ((1. - pan) * 0.5).sqrt(),
            level * ((1. + pan) * 0.5).sqrt(),
        ]
    }
}

/// A mixer command stamped in stereo frames at 48 kHz.
#[derive(Clone, Copy, Debug)]
pub enum Command {
    Play {
        sound: Sound,
        group: Option<u64>,
        source: [f32; 3],
        gain: f32,
    },
    Stop(u64),
}

/// Counts diagnostic outcomes without printing or allocating in the audio callback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MixerStats {
    pub missing: u64,
    pub stolen: u64,
    pub rejected: u64,
    pub late: u64,
}

/// Invalid mixer configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum MixError {
    #[error("voice limit must be between 1 and {MAX_VOICES}")]
    VoiceLimit,
    #[error("invalid listener position or right direction")]
    Listener,
}

struct Voice {
    sound: Sound,
    group: Option<u64>,
    source: [f32; 3],
    gain: f32,
    channels: [f32; 2],
    cursor: usize,
}

/// Bounded stereo mixer with sample-accurate commands, usable with or without a device.
pub struct Mixer {
    bank: Bank,
    voices: Vec<Voice>,
    limit: usize,
    listener: Listener,
    volume: f32,
    frame: u64,
    commands: Vec<(u64, Command)>,
    stats: MixerStats,
}

impl Mixer {
    /// Allocates the voice and command capacities before processing audio.
    pub fn new(bank: Bank, voices: usize, listener: Listener) -> Result<Self, MixError> {
        if !(1..=MAX_VOICES).contains(&voices) {
            return Err(MixError::VoiceLimit);
        }
        Ok(Self {
            bank,
            voices: Vec::with_capacity(voices),
            limit: voices,
            listener,
            volume: 1.,
            frame: 0,
            commands: Vec::with_capacity(MAX_PENDING),
            stats: MixerStats::default(),
        })
    }

    /// The sample cursor, measured in stereo frames.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Number of voices occupying the mixer.
    pub fn active_voices(&self) -> usize {
        self.voices.len()
    }

    /// Returns cumulative diagnostics.
    pub fn stats(&self) -> MixerStats {
        self.stats
    }

    /// Applies a master level in the 0 to 1 range.
    pub fn set_volume(&mut self, level: f32) {
        self.volume = if level.is_finite() {
            level.clamp(0., 1.)
        } else {
            0.
        };
    }

    /// Updates stereo placement of new and already playing voices.
    pub fn set_listener(&mut self, listener: Listener) {
        self.listener = listener;
        for voice in &mut self.voices {
            voice.channels = listener.gains(voice.source).map(|level| level * voice.gain);
        }
    }

    /// Schedules a cue. Same-frame commands execute in arrival order.
    pub fn schedule(&mut self, frame: u64, command: Command) -> bool {
        if let Command::Play { source, gain, .. } = command {
            if !Vec3::from_array(source).is_finite() || !(0. ..=1.).contains(&gain) {
                self.stats.rejected += 1;
                return false;
            }
        }
        if self.commands.len() == MAX_PENDING {
            // A cancellation takes priority over a future command.
            if matches!(command, Command::Stop(_)) {
                if let Some(last_play) = self
                    .commands
                    .iter()
                    .rposition(|(_, entry)| matches!(entry, Command::Play { .. }))
                {
                    self.commands.remove(last_play);
                } else {
                    self.stats.rejected += 1;
                    return false;
                }
            } else {
                self.stats.rejected += 1;
                return false;
            }
        }
        let index = self.commands.partition_point(|&(stamp, _)| stamp <= frame);
        self.commands.insert(index, (frame, command));
        true
    }

    /// Writes one stereo pair per requested frame, including explicit silence.
    pub fn render(&mut self, frames: &mut [[f32; 2]]) {
        for frame in frames {
            *frame = self.next_frame();
        }
    }

    pub(crate) fn next_frame(&mut self) -> [f32; 2] {
        while self
            .commands
            .first()
            .is_some_and(|&(stamp, _)| stamp <= self.frame)
        {
            let (stamp, command) = self.commands.remove(0);
            self.stats.late += u64::from(stamp < self.frame);
            self.execute(command);
        }
        let mut mixed = [0.; 2];
        let bank = &self.bank;
        self.voices.retain_mut(|voice| {
            let clip = bank.get(voice.sound).expect("active voice has a clip");
            if let Some(sample) = clip.sample(voice.cursor) {
                mixed[0] += sample * voice.channels[0];
                mixed[1] += sample * voice.channels[1];
                voice.cursor += 1;
            }
            voice.cursor < clip.frames()
        });
        self.frame = self.frame.saturating_add(1);
        mixed.map(|sample| (sample * self.volume).clamp(-1., 1.))
    }

    fn execute(&mut self, command: Command) {
        match command {
            Command::Play {
                sound,
                group,
                source,
                gain,
            } => {
                if self.bank.get(sound).is_none() {
                    self.stats.missing += 1;
                    return;
                }
                if self.voices.len() == self.limit {
                    self.stats.stolen += 1;
                    self.voices.remove(0);
                }
                self.voices.push(Voice {
                    sound,
                    group,
                    source,
                    gain,
                    channels: self.listener.gains(source).map(|level| level * gain),
                    cursor: 0,
                });
            }
            Command::Stop(group) => {
                self.voices.retain(|voice| voice.group != Some(group));
                self.commands.retain(|&(_, command)| {
                    !matches!(command,
                        Command::Play { group: Some(candidate), .. } if candidate == group
                    )
                });
            }
        }
    }
}
