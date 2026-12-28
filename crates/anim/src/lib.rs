//! Skeletons, animation clips, blending, IK.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

mod clip;
/// Authored courtyard character and sample clips.
pub mod demo;
/// Resolve and solve IK targets on a sampled local pose.
pub mod ik;
/// Procedural gaze layered onto a sampled local pose.
pub mod look_at;
mod object_skin;
mod skeleton;
/// The pose of divers, animals and riders on a slope.
pub mod slope;

pub use clip::{Clip, Playback};
pub use object_skin::ObjectSkin;
pub use skeleton::{Joint, Pose, Skeleton, Transform};
