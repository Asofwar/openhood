//! What a saved track needs to play on after a load, and the records of the
//! tracks a session has started itself.

use super::{
    AnimationTrack, Controller, ControllerBody, Link, LinkSettings, Nested, Playback, Tgi,
    TransformBones,
};
use crate::types;

/// Transition fields of a track on which none runs.
const NO_TRANSITION: f32 = -1.;

/// The motion of one track.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedMotion {
    pub priority: u32,
    pub motion: TrackMotion,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrackMotion {
    /// The playing clip and those that follow it in their order. A track that
    /// holds a pose has only followers.
    Clips {
        current: Option<MovingClip>,
        queue: Vec<Waiting>,
        /// What `current` still takes over from.
        fade: Option<Box<MovingFade>>,
    },
    RandomClip {
        serial: u32,
        stopping: bool,
        /// Clip, its cumulative weight and the chance that it repeats.
        clips: Vec<(Tgi, f32, f32)>,
    },
    Transform {
        serial: u32,
        bones: Vec<BoneMove>,
    },
}

/// What takes its turn on a track once everything before it has ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Waiting {
    Clip(MovingClip),
    /// Leaves the track empty.
    Stop {
        serial: u32,
        settings: LinkSettings,
    },
}

impl Waiting {
    pub fn clip(&self) -> Option<&MovingClip> {
        match self {
            Self::Clip(clip) => Some(clip),
            Self::Stop { .. } => None,
        }
    }
}

/// One clip of a track.
#[derive(Clone, Debug, PartialEq)]
pub struct MovingClip {
    /// Number of the clip controller, by which a SACS driver knows it.
    pub serial: u32,
    pub clip: Tgi,
    pub mask: Option<Tgi>,
    /// Speed of the wrapper a script plays a clip with. A SACS clip has none.
    pub speed: Option<f32>,
    pub settings: LinkSettings,
    pub playback: Playback,
}

/// The clip a running transition leaves.
#[derive(Clone, Debug, PartialEq)]
pub struct MovingFade {
    pub from: MovingClip,
    /// The clip has ended, and its last pose is left.
    pub held: bool,
    /// Length of the transition.
    pub seconds: f32,
    /// Share of the clip that takes over.
    pub share: f32,
}

impl MovingFade {
    /// Whether the clip still plays to its own end, with its events, its way
    /// and the notice of its end.
    pub fn owes(&self) -> bool {
        !self.held && self.from.settings.flags & LinkSettings::CUT_HERE == 0
    }
}

/// The way of one bone between two offsets, in game minutes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoneMove {
    pub bone: u32,
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub current: [f32; 3],
    pub duration: f32,
    pub elapsed: f32,
    /// Minute of the day of the last step.
    pub last: f32,
}

impl BoneMove {
    fn read(bone: u32, bytes: &[u8; 48]) -> Self {
        let value = |i: usize| {
            let at = 4 * i;
            f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let vector = |i: usize| [value(i), value(i + 1), value(i + 2)];
        Self {
            bone,
            from: vector(0),
            to: vector(3),
            current: vector(6),
            duration: value(9),
            elapsed: value(10),
            last: value(11),
        }
    }

    fn bytes(&self) -> [u8; 48] {
        let mut bytes = [0; 48];
        let values = [self.from, self.to, self.current].concat();
        let values = values
            .iter()
            .chain([&self.duration, &self.elapsed, &self.last]);
        for (field, value) in bytes.chunks_exact_mut(4).zip(values) {
            field.copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }
}

impl<'a> Link<'a> {
    /// The clip of this link, bare or paced by a script.
    fn clip(&self) -> Option<MovingClip> {
        self.clip_of(self.controller.as_deref()?)
    }

    fn waiting(&self) -> Option<Waiting> {
        let controller = self.controller.as_deref()?;
        if controller.body == ControllerBody::Null {
            return Some(Waiting::Stop {
                serial: controller.serial,
                settings: self.settings,
            });
        }
        self.clip().map(Waiting::Clip)
    }

    fn clip_of(&self, root: &Controller<'_>) -> Option<MovingClip> {
        let (controller, speed) = match &root.body {
            ControllerBody::TimeScale { nested, timing } => (&**nested, Some(timing[0])),
            _ => (root, None),
        };
        let ControllerBody::Clip(clip) = &controller.body else {
            return None;
        };
        let playback = clip.playback().filter(|_| clip.version >= 2)?;
        let runs = clip.clip.type_id == types::CLIP
            && !playback.backwards
            && playback.seconds.is_finite()
            && speed.map_or(true, |speed| speed.is_finite() && speed > 0.);
        runs.then(|| MovingClip {
            serial: controller.serial,
            clip: clip.clip,
            mask: clip.mask(),
            speed,
            settings: self.settings,
            playback,
        })
    }
}

impl Link<'_> {
    /// The transition that leaves this link. One that leaves another
    /// transition or anything but a clip is not told.
    fn fade(&self, timing: &[u8; 8], share: f32) -> Option<MovingFade> {
        let [_, _, _, _, seconds @ ..] = *timing;
        let seconds = f32::from_le_bytes(seconds);
        if !(seconds.is_finite() && seconds > 0. && (0. ..1.).contains(&share)) {
            return None;
        }
        let root = self.controller.as_deref()?;
        let (from, held) = match &root.body {
            ControllerBody::HoldPose(nested) => (self.clip_of(nested.as_deref()?)?, true),
            _ => (self.clip()?, false),
        };
        Some(MovingFade {
            from,
            held,
            seconds,
            share,
        })
    }
}

impl<'a> Controller<'a> {
    pub(super) fn motion(&self) -> Option<TrackMotion> {
        let ControllerBody::Sequence {
            links,
            queue,
            timing,
            blend,
        } = &self.body
        else {
            return None;
        };
        // Any other controller would be lost, so the whole track stands still.
        let queue: Vec<_> = queue.iter().map(Link::waiting).collect::<Option<_>>()?;
        let Some(current) = links[1].controller.as_deref() else {
            return (!queue.is_empty()).then_some(TrackMotion::Clips {
                current: None,
                queue,
                fade: None,
            });
        };
        if let Some(clip) = links[1].clip() {
            return Some(TrackMotion::Clips {
                current: Some(clip),
                queue,
                fade: links[0].fade(timing, *blend).map(Box::new),
            });
        }
        if !queue.is_empty() {
            return None;
        }
        match &current.body {
            ControllerBody::RandomClip { stopping, clips } => Some(TrackMotion::RandomClip {
                serial: current.serial,
                stopping: *stopping,
                clips: clips.clone(),
            }),
            ControllerBody::Transform(TransformBones::Saved { bones, .. }) => {
                Some(TrackMotion::Transform {
                    serial: current.serial,
                    bones: bones.iter().map(|(b, s)| BoneMove::read(*b, s)).collect(),
                })
            }
            _ => None,
        }
    }

    pub fn random_clip(serial: u32, stopping: bool, clips: Vec<(Tgi, f32, f32)>) -> Self {
        let body = ControllerBody::RandomClip { stopping, clips };
        Self::new(serial, body)
    }

    pub fn transform(serial: u32, bones: &[BoneMove]) -> Self {
        let bones = bones.iter().map(|move_| (move_.bone, move_.bytes()));
        let body = TransformBones::Saved {
            version: 2,
            bones: bones.collect(),
        };
        Self::new(serial, ControllerBody::Transform(body))
    }

    pub fn new(serial: u32, body: ControllerBody<'a>) -> Self {
        Self {
            serial,
            flag: 0,
            body,
        }
    }

    /// Plays this controller at another speed, for a script.
    pub fn scaled(self, serial: u32, speed: f32, seconds: f32) -> Self {
        let body = ControllerBody::TimeScale {
            nested: Box::new(self),
            timing: [speed, seconds / speed],
        };
        Self::new(serial, body)
    }

    /// The controller with this number and clip as the track plays it: with
    /// its pacing wrapper, but without the one that holds a pose.
    pub fn link(&self, serial: u32, clip: Tgi) -> Option<&Link<'a>> {
        let ControllerBody::Sequence { links, queue, .. } = &self.body else {
            return None;
        };
        let mut links = links.iter().chain(queue);
        links.find(|link| {
            let found = link.clip();
            found.is_some_and(|found| (found.serial, found.clip) == (serial, clip))
        })
    }

    /// The controller that plays on this track, if no transition hides it.
    pub fn playing(&mut self) -> Option<&mut Controller<'a>> {
        match &mut self.body {
            ControllerBody::Sequence { links, .. } => links[1].controller.as_deref_mut(),
            _ => None,
        }
    }

    /// Whether this track has exactly these links, besides a transition from
    /// an older one.
    pub fn plays(&self, current: &Link<'a>, waiting: &[Link<'a>]) -> bool {
        match &self.body {
            ControllerBody::Sequence { links, queue, .. } => {
                links[1] == *current && queue == waiting
            }
            _ => false,
        }
    }

    /// The still pose a waiting clip will replace.
    pub fn waiting_pose(&self) -> Option<&Link<'a>> {
        match &self.body {
            ControllerBody::Sequence { links, .. } if links[1].controller.is_none() => {
                Some(&links[0]).filter(|link| link.controller.is_some())
            }
            _ => None,
        }
    }

    /// Sets the moves of a transform controller. Bones without a new move
    /// keep theirs. Returns false for any other controller.
    pub fn set_moves(&mut self, moves: &[BoneMove]) -> bool {
        let ControllerBody::Transform(TransformBones::Saved { bones, .. }) = &mut self.body else {
            return false;
        };
        for new in moves {
            match bones.iter_mut().find(|(bone, _)| *bone == new.bone) {
                Some((_, bytes)) => *bytes = new.bytes(),
                None => bones.push((new.bone, new.bytes())),
            }
        }
        true
    }

    /// Where the clip in this controller stands.
    pub fn playback(&self) -> Option<Playback> {
        match &self.body {
            ControllerBody::TimeScale { nested, .. } => nested.playback(),
            ControllerBody::Clip(clip) => clip.playback(),
            _ => None,
        }
    }

    /// Sets where the clip in this controller stands. `ended` marks that its
    /// end has been reported.
    pub fn set_playback(&mut self, playback: Playback, ended: bool) {
        self.flag |= u8::from(ended);
        match &mut self.body {
            ControllerBody::TimeScale { nested, .. } => nested.set_playback(playback, ended),
            ControllerBody::Clip(clip) => clip.set_playback(playback),
            _ => {}
        }
    }
}

impl<'a> AnimationTrack<'a> {
    /// A track without a running transition. `held` is the pose an ended
    /// controller leaves, `current` the controller that plays, `queue` those
    /// that follow it.
    pub fn new(
        priority: u32,
        serial: u32,
        held: Option<Link<'a>>,
        current: Option<Link<'a>>,
        queue: impl IntoIterator<Item = Link<'a>>,
    ) -> Self {
        let empty = || Link {
            controller: None,
            settings: LinkSettings::default(),
        };
        let mut timing = [0; 8];
        timing[4..].copy_from_slice(&NO_TRANSITION.to_le_bytes());
        let body = ControllerBody::Sequence {
            timing,
            blend: NO_TRANSITION,
            links: [held.unwrap_or_else(empty), current.unwrap_or_else(empty)],
            queue: queue.into_iter().collect(),
        };
        Self {
            priority,
            root: Some(Controller::new(serial, body)),
        }
    }

    /// The same track while its current controller still takes over from
    /// `from`: for `length` seconds in all, with a present share of `share`.
    pub fn fading(mut self, from: Link<'a>, length: f32, share: f32) -> Self {
        if let Some(ControllerBody::Sequence {
            timing,
            blend,
            links,
            ..
        }) = self.root.as_mut().map(|root| &mut root.body)
        {
            timing[4..].copy_from_slice(&length.to_le_bytes());
            *blend = share;
            links[0] = Link {
                settings: LinkSettings {
                    flags: from.settings.flags & LinkSettings::CUT_HERE,
                    blend_out: NO_TRANSITION,
                    ..LinkSettings::default()
                },
                ..from
            };
        }
        self
    }
}

impl<'a> Link<'a> {
    pub fn new(controller: Controller<'a>, settings: LinkSettings) -> Self {
        Self {
            controller: Some(Box::new(controller)),
            settings,
        }
    }

    /// The link of an ended controller, which holds its last pose.
    pub fn held(self, serial: u32) -> Self {
        let nested: Nested<'a> = self.controller;
        Self::new(
            Controller::new(serial, ControllerBody::HoldPose(nested)),
            self.settings,
        )
    }
}
