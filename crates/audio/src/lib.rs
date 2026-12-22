//! Audio playback and mixing.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Ambient sound layers of a world.
pub mod ambience;
#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
mod device;
mod effects;
mod mixer;
mod object_sounds;
mod pan;
mod pcm;
mod resident;
mod spatial;
mod stretch;
mod synth;

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
pub use device::{DeviceError, Output};
pub use effects::VoiceEffects;
pub use mixer::{Bank, Command, Listener, MixError, Mixer, MixerStats, Sound};
pub use object_sounds::{
    property, EarlyFade, Envelope, GainPrimitive, ObjectSounds, Polyphony, MIX_FADE,
};
pub use pan::{
    fold_to_stereo, rechannel, to_device_order, Gains, Normalization, OutputMode, Pan2D1,
    PanParams, Speaker, GAIN_RAMP_FRAMES,
};
pub use pcm::{Clip, PcmError};
pub use resident::{PcmStream, ResidentPcm};
pub use spatial::{ResponseCurve, Spatial};
pub use synth::demo_bank;

/// Native rate of the authored audio bank and internal stereo mixer.
pub const SAMPLE_RATE: u32 = 48_000;
/// Mixer frames per fixed 60 Hz simulation tick.
pub const FRAMES_PER_TICK: u64 = 800;
