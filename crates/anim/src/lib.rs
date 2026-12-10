//! Skeletons, animation clips, blending, IK.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

mod clip;
/// Authored courtyard character and sample clips.
pub mod demo;
mod object_skin;
mod skeleton;

pub use clip::{Clip, Playback};
pub use object_skin::ObjectSkin;
pub use skeleton::{Joint, Pose, Skeleton, Transform};
