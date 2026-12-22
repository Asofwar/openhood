//! Persisted animation-controller state inside OBJN.
//!
//! A controller record has no length of its own, so every type must be read
//! field by field. `docs/formats/save-animation.md` describes the layouts.

use super::{types, Error, Reader, Tgi};

mod codec;
#[cfg(test)]
mod tests;

/// One active contribution to a saved pose. Future controllers are not samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimationSample {
    pub priority: u32,
    pub clip: Tgi,
    pub mask: Option<Tgi>,
    /// Time within this iteration of the clip, in seconds.
    pub seconds: f32,
    /// Contribution within the track after the saved transitions.
    pub weight: f32,
    /// The clip plays with the left and right sides exchanged.
    pub mirrored: bool,
}

/// Saved Animation component: the rig ordinal and every saved track slot.
#[derive(Debug, PartialEq)]
pub struct AnimationState<'a> {
    /// Key ordinal of the rig.
    pub rig: u16,
    /// Track slots in saved order. `None` when the component saved no table.
    pub tracks: Option<Vec<AnimationTrack<'a>>>,
}

/// One track slot. A null root leaves the track empty.
#[derive(Debug, PartialEq)]
pub struct AnimationTrack<'a> {
    pub priority: u32,
    pub root: Option<Controller<'a>>,
}

/// One saved controller with the controllers nested in it.
#[derive(Debug, PartialEq)]
pub struct Controller<'a> {
    /// Creation number of the controller in the session that saved it.
    pub serial: u32,
    pub flag: u8,
    pub body: ControllerBody<'a>,
}

/// A nested controller that may be null.
pub type Nested<'a> = Option<Box<Controller<'a>>>;

/// The fields of one controller type. Fields without a reader stay as bytes.
#[derive(Debug, PartialEq)]
pub enum ControllerBody<'a> {
    /// The clips of one track: a transition between two, then a queue.
    Sequence {
        /// State word and length of the transition.
        timing: &'a [u8; 8],
        /// Share of the second link. Negative while no transition runs.
        blend: f32,
        links: [Link<'a>; 2],
        queue: Vec<Link<'a>>,
    },
    Clip(Clip<'a>),
    /// Turns clock hands by the time of the world.
    Time,
    /// Turns the wheels and pedals of a vehicle.
    Rotate,
    /// Holds the last pose of the nested controller.
    HoldPose(Nested<'a>),
    TimeScale {
        nested: Box<Controller<'a>>,
        /// Playback speed and the length at that speed.
        timing: [f32; 2],
    },
}

/// A controller with the 16 bytes of settings saved after it.
#[derive(Debug, PartialEq)]
pub struct Link<'a> {
    pub controller: Nested<'a>,
    pub settings: &'a [u8; 16],
}

/// State of one playing clip.
#[derive(Debug, PartialEq)]
pub struct Clip<'a> {
    pub version: u32,
    pub flags: u32,
    pub clip: Tgi,
    pub mask: Tgi,
    /// Per-actor event data and the flagged parameter records.
    data: &'a [u8],
    /// Playback state; its size follows from the version.
    playback: &'a [u8],
}

impl<'a> AnimationState<'a> {
    /// Reads a whole component and rejects bytes after it.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut reader = Reader::new(bytes, "saved animation component");
        let state = Self::read(&mut reader)?;
        if !reader.remaining().is_empty() {
            return Err(Error::Invalid("saved animation component size"));
        }
        Ok(state)
    }

    /// Clips that contribute to the pose at the saved instant, in track and
    /// transition order.
    pub fn samples(&self) -> Vec<AnimationSample> {
        let mut samples = Vec::new();
        for track in self.tracks.iter().flatten() {
            if let Some(root) = &track.root {
                root.sample(track.priority, 1., &mut samples);
            }
        }
        samples
    }

    /// Visits every controller, nested and queued ones included.
    pub fn visit(&self, visit: &mut impl FnMut(&Controller<'a>)) {
        for root in self.tracks.iter().flatten().filter_map(|t| t.root.as_ref()) {
            root.visit(visit);
        }
    }
}

impl<'a> Controller<'a> {
    /// The type word of the record.
    pub fn type_id(&self) -> u32 {
        match self.body {
            ControllerBody::Sequence { .. } => 0x067c_5cab,
            ControllerBody::Clip(_) => 0xb489_fc2c,
            ControllerBody::Time => 0x0664_fb68,
            ControllerBody::Rotate => 0x060c_aeef,
            ControllerBody::HoldPose(_) => 0x07a1_1ba8,
            ControllerBody::TimeScale { .. } => 0x075e_3ecb,
        }
    }

    fn visit(&self, visit: &mut impl FnMut(&Controller<'a>)) {
        visit(self);
        match &self.body {
            ControllerBody::Sequence { links, queue, .. } => {
                for nested in links.iter().chain(queue).flat_map(|l| &l.controller) {
                    nested.visit(visit);
                }
            }
            ControllerBody::HoldPose(nested) => {
                if let Some(nested) = nested {
                    nested.visit(visit);
                }
            }
            ControllerBody::TimeScale { nested, .. } => nested.visit(visit),
            ControllerBody::Clip(_) | ControllerBody::Time | ControllerBody::Rotate => {}
        }
    }

    /// Adds the clips below this controller, each scaled by `weight`.
    fn sample(&self, priority: u32, weight: f32, samples: &mut Vec<AnimationSample>) {
        if weight.is_nan() || weight <= 0. {
            return;
        }
        let mut add = |nested: &Controller<'_>, share: f32| {
            nested.sample(priority, weight * share, samples);
        };
        match &self.body {
            ControllerBody::Sequence { blend, links, .. } => {
                // The queue is not playing at the saved instant.
                let [first, second] = links.each_ref().map(|link| link.controller.as_deref());
                if *blend >= 0. {
                    let blend = blend.min(1.);
                    if let Some(first) = first {
                        add(first, 1. - blend);
                    }
                    if let Some(second) = second {
                        add(second, blend);
                    }
                } else if let Some(current) = second.or(first) {
                    add(current, 1.);
                }
            }
            ControllerBody::Clip(clip) => samples.extend(clip.sample(priority, weight)),
            ControllerBody::HoldPose(nested) => {
                if let Some(nested) = nested {
                    add(nested, 1.);
                }
            }
            ControllerBody::TimeScale { nested, .. } => add(nested, 1.),
            ControllerBody::Time | ControllerBody::Rotate => {}
        }
    }
}

impl Clip<'_> {
    fn sample(&self, priority: u32, weight: f32) -> Option<AnimationSample> {
        // Older records keep other playback fields.
        if self.version < 2 || self.clip.type_id != types::CLIP {
            return None;
        }
        let seconds = f32::from_le_bytes(*self.playback.first_chunk()?);
        seconds.is_finite().then(|| AnimationSample {
            priority,
            clip: self.clip,
            mask: (self.mask.type_id != 0).then_some(self.mask),
            seconds,
            weight,
            mirrored: self.playback[25] != 0,
        })
    }
}
