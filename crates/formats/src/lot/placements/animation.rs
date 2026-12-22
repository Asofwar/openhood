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
    /// Turns the wheels and pedals of a vehicle. The game reads the first word
    /// without a check, so any value is kept.
    Rotate(u32),
    /// Holds the last pose of the nested controller.
    HoldPose(Nested<'a>),
    TimeScale {
        nested: Box<Controller<'a>>,
        /// Playback speed and the length at that speed.
        timing: [f32; 2],
    },
    /// Plays the nested controller without its clip events.
    SuppressEvents(Box<Controller<'a>>),
    /// Picks a random clip whenever the last one ends. The clip that plays
    /// is not saved.
    RandomClip {
        /// The last clip plays out and no other follows.
        stopping: bool,
        /// Clip, its cumulative weight and the chance that it repeats.
        clips: Vec<(Tgi, f32, f32)>,
    },
    /// Moves bones between two offsets.
    Transform(TransformBones<'a>),
    /// Pose on a route together with the displacement of its root.
    RootMotion {
        rotation: [f32; 4],
        offset: [f32; 3],
        nested: Nested<'a>,
    },
    /// Bends the nested walk along a route. The route is not saved.
    ConformToRoute(Nested<'a>),
    /// Two walks played in step.
    PhaseMatchedBlend {
        nested: [Box<Controller<'a>>; 2],
        /// Share of the second walk.
        blend: f32,
        seconds: f32,
    },
    /// Contributes nothing.
    Null,
    Transition {
        nested: [Nested<'a>; 2],
        seconds: f32,
        /// Share of the second controller.
        blend: f32,
    },
    /// The type `060D99B1`. The game only creates it while reading.
    Unused,
    /// Spreads a displacement over the nested clip. The game writes this
    /// type but has no reader for it.
    MotionAccumulation {
        nested: Box<Controller<'a>>,
        displacement: [f32; 3],
    },
}

/// Bones of a transform controller by the version of the record.
#[derive(Debug, PartialEq)]
pub enum TransformBones<'a> {
    /// Version one saved no bones.
    Unsaved,
    /// Bone hash, then the start, target and current offset, the length of
    /// the move, the time passed and the last clock reading in game minutes.
    Saved {
        version: u32,
        bones: Vec<(u32, &'a [u8; 48])>,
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

    /// Names the controllers that were moving the object when it was saved,
    /// one entry for each. A held pose does not count.
    pub fn moving(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        for root in self.tracks.iter().flatten().filter_map(|t| t.root.as_ref()) {
            root.name_moving(&mut names);
        }
        names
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
            ControllerBody::Rotate(_) => 0x060c_aeef,
            ControllerBody::HoldPose(_) => 0x07a1_1ba8,
            ControllerBody::TimeScale { .. } => 0x075e_3ecb,
            ControllerBody::SuppressEvents(_) => 0x075e_4c89,
            ControllerBody::RandomClip { .. } => 0x06c1_2d61,
            ControllerBody::Transform(_) => 0x0664_ed68,
            ControllerBody::RootMotion { .. } => 0x06b2_6363,
            ControllerBody::ConformToRoute(_) => 0x073b_9d8c,
            ControllerBody::PhaseMatchedBlend { .. } => 0x34f4_9f94,
            ControllerBody::Null => 0x074a_5f9d,
            ControllerBody::Transition { .. } => 0x0681_c688,
            ControllerBody::Unused => 0x060d_99b1,
            ControllerBody::MotionAccumulation { .. } => 0x0ba1_85df,
        }
    }

    /// Name of a type that moves its object as time passes. The other types
    /// only arrange, hold or pace the controllers in them.
    fn moves(&self) -> Option<&'static str> {
        match self.body {
            ControllerBody::Clip(_) => Some("Clip"),
            ControllerBody::Time => Some("Time"),
            ControllerBody::Rotate(_) => Some("Rotate"),
            ControllerBody::RandomClip { .. } => Some("RandomClip"),
            ControllerBody::Transform(_) => Some("Transform"),
            ControllerBody::RootMotion { .. } => Some("RootMotion"),
            ControllerBody::ConformToRoute(_) => Some("ConformToRoute"),
            ControllerBody::PhaseMatchedBlend { .. } => Some("PhaseMatchedBlend"),
            ControllerBody::MotionAccumulation { .. } => Some("ProceduralMotionAccumulation"),
            ControllerBody::Sequence { .. }
            | ControllerBody::HoldPose(_)
            | ControllerBody::TimeScale { .. }
            | ControllerBody::SuppressEvents(_)
            | ControllerBody::Null
            | ControllerBody::Transition { .. }
            | ControllerBody::Unused => None,
        }
    }

    /// The controllers directly below this one, in saved order.
    fn nested(&self) -> Vec<&Controller<'a>> {
        match &self.body {
            ControllerBody::Sequence { links, queue, .. } => {
                let links = links.iter().chain(queue);
                links
                    .filter_map(|link| link.controller.as_deref())
                    .collect()
            }
            ControllerBody::HoldPose(nested)
            | ControllerBody::ConformToRoute(nested)
            | ControllerBody::RootMotion { nested, .. } => nested.as_deref().into_iter().collect(),
            ControllerBody::TimeScale { nested, .. }
            | ControllerBody::SuppressEvents(nested)
            | ControllerBody::MotionAccumulation { nested, .. } => vec![nested],
            ControllerBody::PhaseMatchedBlend { nested, .. } => {
                nested.iter().map(|nested| &**nested).collect()
            }
            ControllerBody::Transition { nested, .. } => nested
                .iter()
                .filter_map(|nested| nested.as_deref())
                .collect(),
            ControllerBody::Clip(_)
            | ControllerBody::Time
            | ControllerBody::Rotate(_)
            | ControllerBody::RandomClip { .. }
            | ControllerBody::Transform(_)
            | ControllerBody::Null
            | ControllerBody::Unused => Vec::new(),
        }
    }

    fn visit(&self, visit: &mut impl FnMut(&Controller<'a>)) {
        visit(self);
        for nested in self.nested() {
            nested.visit(visit);
        }
    }

    fn name_moving(&self, names: &mut Vec<&'static str>) {
        names.extend(self.moves());
        if !matches!(self.body, ControllerBody::HoldPose(_)) {
            for nested in self.nested() {
                nested.name_moving(names);
            }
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
            ControllerBody::HoldPose(nested)
            | ControllerBody::ConformToRoute(nested)
            | ControllerBody::RootMotion { nested, .. } => {
                if let Some(nested) = nested {
                    add(nested, 1.);
                }
            }
            ControllerBody::TimeScale { nested, .. }
            | ControllerBody::SuppressEvents(nested)
            | ControllerBody::MotionAccumulation { nested, .. } => add(nested, 1.),
            ControllerBody::PhaseMatchedBlend {
                nested: [first, second],
                blend,
                ..
            } => {
                add(first, 1. - blend);
                add(second, *blend);
            }
            ControllerBody::Transition {
                nested: [first, second],
                blend,
                ..
            } => {
                if let Some(first) = first {
                    add(first, (1. - blend).min(1.));
                }
                if let Some(second) = second {
                    add(second, *blend);
                }
            }
            ControllerBody::Time
            | ControllerBody::Rotate(_)
            | ControllerBody::RandomClip { .. }
            | ControllerBody::Transform(_)
            | ControllerBody::Null
            | ControllerBody::Unused => {}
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
