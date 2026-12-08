use anyhow::Result;

use super::{Clip, Skeleton};

/// Independently authored demonstration clips.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Motion {
    Idle,
    Walk,
    Sit,
    Tend,
}

/// Loads the original demo skeleton using the standard JSON path.
pub fn skeleton() -> Result<Skeleton> {
    Skeleton::from_json(include_bytes!("../demo/courtyard-rig.json"))
}

/// Loads an authored clip for the demo skeleton.
pub fn clip(skeleton: &Skeleton, motion: Motion) -> Result<Clip> {
    let bytes: &[u8] = match motion {
        Motion::Idle => include_bytes!("../demo/idle.json"),
        Motion::Walk => include_bytes!("../demo/walk.json"),
        Motion::Sit => include_bytes!("../demo/sit.json"),
        Motion::Tend => include_bytes!("../demo/tend.json"),
    };
    Clip::from_json(bytes, skeleton)
}
