//! Persisted animation-controller state inside OBJN.
//!
//! A controller record has no length of its own, so every type must be read
//! field by field. `docs/formats/save-animation.md` describes the layouts.

use std::borrow::Cow;

use super::{types, Error, Reader, Tgi};

mod codec;
mod motion;
#[cfg(test)]
mod tests;

pub use motion::{BoneMove, MovingClip, MovingFade, SavedMotion, TrackMotion};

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
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationState<'a> {
    /// Key ordinal of the rig.
    pub rig: u16,
    /// Track slots in saved order. `None` when the component saved no table.
    pub tracks: Option<Vec<AnimationTrack<'a>>>,
}

/// One track slot. A null root leaves the track empty.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationTrack<'a> {
    pub priority: u32,
    pub root: Option<Controller<'a>>,
}

/// One saved controller with the controllers nested in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Controller<'a> {
    /// Creation number of the controller in the session that saved it.
    pub serial: u32,
    pub flag: u8,
    pub body: ControllerBody<'a>,
}

/// A nested controller that may be null.
pub type Nested<'a> = Option<Box<Controller<'a>>>;

/// The fields of one controller type. Fields without a reader stay as bytes.
#[derive(Clone, Debug, PartialEq)]
pub enum ControllerBody<'a> {
    /// The clips of one track: a transition between two, then a queue.
    Sequence {
        /// State word and length of the transition.
        timing: [u8; 8],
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
    Transform(TransformBones),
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
#[derive(Clone, Debug, PartialEq)]
pub enum TransformBones {
    /// Version one saved no bones.
    Unsaved,
    /// Bone hash, then the start, target and current offset, the length of
    /// the move, the time passed and the last clock reading in game minutes.
    Saved {
        version: u32,
        bones: Vec<(u32, [u8; 48])>,
    },
}

/// A controller with the settings saved after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Link<'a> {
    pub controller: Nested<'a>,
    pub settings: LinkSettings,
}

/// How a track plays one of its controllers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LinkSettings {
    /// Names controllers that wait for each other. It is an address of the
    /// session that saved it, so zero is written for none.
    pub partner: u32,
    pub flags: u32,
    /// Seconds of the transition into the controller. Negative for none.
    pub blend_in: f32,
    pub blend_out: f32,
}

impl LinkSettings {
    /// Another controller may take the place of this one at once.
    pub const INTERRUPTIBLE: u32 = 1;
    /// The queued controller is not ready to start.
    pub const NOT_READY: u32 = 4;
    /// The last pose stays when the controller has ended.
    pub const HOLDS_POSE: u32 = 8;
    /// Set on every track but the main one of a Sim: the transition into the
    /// controller runs on an empty track too.
    pub const BLENDS_FROM_NOTHING: u32 = 16;
    /// Only OpenHood knows this one: the controller is not interruptible, but
    /// no script asked for that, and here the next one cuts it short. The game
    /// tests single bits of the word and keeps the others. On the clip a
    /// transition leaves: it has been cut short and owes nothing any more.
    pub const CUT_HERE: u32 = 1 << 31;
}

/// State of one playing clip.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip<'a> {
    pub version: u32,
    pub flags: u32,
    pub clip: Tgi,
    pub mask: Tgi,
    /// Per-actor event data and the flagged parameter records.
    data: Cow<'a, [u8]>,
    /// Playback state; its size follows from the version.
    playback: Cow<'a, [u8]>,
}

/// Where a clip stands. The game reads these fields from version 2 on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Playback {
    /// Time within this round of the clip.
    pub seconds: f32,
    /// Time over all rounds.
    pub total: f32,
    /// Time since the pose was last taken from the clip.
    pub since_pose: f32,
    /// Rounds to play. Zero plays without end.
    pub rounds: u32,
    /// Rounds already played to their end.
    pub played: u32,
    /// Index of the last event of the clip sent in this round, or -1.
    pub event: i32,
    pub started: bool,
    pub mirrored: bool,
    /// The request that started the clip allowed another one to cut it short.
    pub interruptible: bool,
    /// Version 2 has no such field.
    pub backwards: bool,
}

/// One chain of a clip: its targets as the authored index, the hashes of the
/// role and of the slot, and the object that has the role.
pub type ChainTargets = Vec<([u32; 3], u64)>;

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

    /// Names the controllers that were moving the object when it was saved
    /// and have no [`SavedMotion`], one entry for each. A held pose does not
    /// count.
    pub fn standing(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        for root in self.tracks.iter().flatten().filter_map(|t| t.root.as_ref()) {
            if root.motion().is_none() {
                root.name_moving(&mut names);
            }
        }
        names
    }

    /// The tracks that can play on from the saved instant.
    pub fn motions(&self) -> Vec<SavedMotion> {
        let tracks = self.tracks.iter().flatten();
        tracks
            .filter_map(|track| {
                Some(SavedMotion {
                    priority: track.priority,
                    motion: track.root.as_ref()?.motion()?,
                })
            })
            .collect()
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

impl<'a> Clip<'a> {
    /// The record of a clip a new controller plays for `owner`. `roles` are
    /// the names its events use with the objects they mean.
    pub fn new(
        clip: Tgi,
        mask: Option<Tgi>,
        owner: u64,
        chains: &[ChainTargets],
        roles: &[(u32, u64)],
        playback: Playback,
    ) -> Self {
        let mut data = Vec::new();
        let mut put = |words: &[u32]| data.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        let halves = |guid: u64| [guid as u32, (guid >> 32) as u32];
        let [low, high] = halves(owner);
        // The game looks up the objects again and clears the bit for that.
        let state = if chains.iter().any(|chain| !chain.is_empty()) {
            7
        } else {
            4
        };
        put(&[state, chains.len() as u32, u32::MAX, low, high]);
        for chain in chains {
            put(&[chain.len() as u32]);
            for ([index, role, slot], object) in chain {
                let [low, high] = halves(*object);
                put(&[*index, *role, *slot, low, high]);
            }
        }
        if !roles.is_empty() {
            put(&[roles.len() as u32]);
            for &(name, object) in roles {
                let [low, high] = halves(object);
                // Present, flags of a plain role, an address and no memory
                // of a former link.
                put(&[name, 1, 0x4000_0001, 0, low, high, 0]);
            }
        }
        Self {
            version: 3,
            flags: u32::from(!roles.is_empty()),
            clip,
            mask: mask.unwrap_or(Tgi {
                type_id: 0,
                group: 0,
                instance: 0,
            }),
            data: data.into(),
            playback: playback.to_bytes(3).into(),
        }
    }

    /// `None` for the older records with other fields.
    pub fn playback(&self) -> Option<Playback> {
        let words = self.playback.first_chunk::<24>()?;
        let word = |i: usize| {
            let at = 4 * i;
            u32::from_le_bytes([words[at], words[at + 1], words[at + 2], words[at + 3]])
        };
        let flag = |i: usize| self.playback.get(24 + i).is_some_and(|&byte| byte != 0);
        Some(Playback {
            seconds: f32::from_bits(word(0)),
            total: f32::from_bits(word(1)),
            since_pose: f32::from_bits(word(2)),
            rounds: word(3),
            played: word(4),
            event: word(5) as i32,
            started: flag(0),
            mirrored: flag(1),
            interruptible: flag(2),
            backwards: flag(3),
        })
    }

    /// Changes where the clip stands and nothing else in the record.
    pub fn set_playback(&mut self, playback: Playback) {
        if self.playback() != Some(playback) && self.version >= 2 {
            self.playback = playback.to_bytes(self.version).into();
        }
    }

    fn sample(&self, priority: u32, weight: f32) -> Option<AnimationSample> {
        // Older records keep other playback fields.
        if self.version < 2 || self.clip.type_id != types::CLIP {
            return None;
        }
        let playback = self.playback()?;
        playback.seconds.is_finite().then(|| AnimationSample {
            priority,
            clip: self.clip,
            mask: self.mask(),
            seconds: playback.seconds,
            weight,
            mirrored: playback.mirrored,
        })
    }

    fn mask(&self) -> Option<Tgi> {
        (self.mask.type_id != 0).then_some(self.mask)
    }
}

impl Playback {
    fn to_bytes(self, version: u32) -> Vec<u8> {
        let words = [
            self.seconds.to_bits(),
            self.total.to_bits(),
            self.since_pose.to_bits(),
            self.rounds,
            self.played,
            self.event as u32,
        ];
        let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        bytes.extend([self.started, self.mirrored, self.interruptible].map(u8::from));
        if version > 2 {
            bytes.push(self.backwards.into());
        }
        bytes
    }
}
