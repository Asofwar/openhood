//! Writes the tracks of this session into the Animation record of a save.
//!
//! A track that nothing has touched since the load keeps its record byte for
//! byte. One whose saved clip plays on keeps everything but the time. What
//! the record cannot hold leaves its pose, and its kind is named.

use super::super::transform;
use super::fade::Fade;
use super::{Actor, AnimationTracks, Queued, SimSampleV1, Track, ROUTE_PRIORITY};
use crate::saved_sacs::{next_serial, ActiveClip, Change};
use oh_dbpf::Tgi;
use oh_formats::clip;
use oh_formats::lot::animation::{
    AnimationState, AnimationTrack, ChainTargets, Clip, Controller, ControllerBody, Link,
    LinkSettings, Playback,
};
use std::collections::{BTreeMap, BTreeSet};

/// Priority of the clock hands. Their controller keeps nothing in a save, and
/// the script of a clock creates it again.
const CLOCK_PRIORITY: u32 = 15_000;

/// How often a save met each kind of motion that it cannot hold.
pub(in crate::saved_native_reader) type Lost = BTreeMap<&'static str, usize>;

/// What the record of a clip needs from its driver.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Part {
    serial: Option<u32>,
    mask: Option<Tgi>,
    mirrored: bool,
    holds_pose: bool,
    change: Change,
    /// Names the clip uses with the objects they mean.
    roles: Vec<(u32, u64)>,
}

impl From<&ActiveClip> for Part {
    fn from(ticket: &ActiveClip) -> Self {
        let objects = ticket.names.objects();
        let object = |role| objects.get(&role).copied().unwrap_or(0);
        let links = ticket.links();
        Self {
            serial: Some(ticket.serial()),
            mask: ticket.mask,
            mirrored: ticket.mirrored,
            holds_pose: ticket.holds_pose,
            change: ticket.change,
            roles: links.iter().map(|&(n, role)| (n, object(role))).collect(),
        }
    }
}

impl Part {
    /// Of a clip whose last pose stays.
    pub(super) fn still(mirrored: bool) -> Self {
        Self {
            mirrored,
            holds_pose: true,
            ..Self::default()
        }
    }

    pub(super) fn mirrored(&self) -> bool {
        self.mirrored
    }
}

/// A clip that has ended and leaves its last pose on the track.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ended {
    actor: Actor,
    part: Part,
}

impl Ended {
    /// A clip that has `faded` leaves no pose, whatever its driver asked for.
    pub(super) fn new(actor: &Actor, ticket: Option<&ActiveClip>, faded: bool) -> Box<Self> {
        let mut actor = Actor {
            events: None,
            ..actor.clone()
        };
        actor.seconds = actor
            .duration
            .map_or(actor.seconds, |end| actor.seconds.min(end));
        let mut part = ticket.map(Part::from).unwrap_or_default();
        part.holds_pose &= !faded;
        Box::new(Self { actor, part })
    }

    pub(super) fn actor(&self) -> &Actor {
        &self.actor
    }

    pub(super) fn part(&self) -> &Part {
        &self.part
    }

    /// Whether the last pose stays on the track. A clip a script plays
    /// itself always holds it.
    pub(super) fn holds_pose(&self) -> bool {
        self.actor.paced || self.part.holds_pose
    }
}

/// The object whose tracks are written.
#[derive(Clone, Copy)]
pub(in crate::saved_native_reader) struct Owner {
    pub guid: u64,
    pub sim: bool,
    /// Clock hands turn on the object.
    pub clock: bool,
}

impl Owner {
    /// Settings every new controller of a track starts with.
    fn base(self, priority: u32) -> u32 {
        if self.sim && priority == ROUTE_PRIORITY {
            0
        } else {
            LinkSettings::BLENDS_FROM_NOTHING
        }
    }

    /// Settings of a controller that comes in without a transition.
    fn plain(self, priority: u32, flags: u32) -> LinkSettings {
        LinkSettings {
            partner: 0,
            flags: self.base(priority) | flags,
            blend_in: -1.,
            blend_out: -1.,
        }
    }

    /// The record of a clip that this session has started.
    fn clip(self, key: Tgi, part: &Part, playback: Playback) -> Controller<'static> {
        let bytes = crate::object_factory::saved_or_catalog(key).ok().flatten();
        let bytes = bytes.as_deref().unwrap_or_default();
        let own_name = clip::actor_hash(bytes).ok().flatten();
        let object = |name: u32| {
            if own_name == Some(name) {
                return self.guid;
            }
            let role = part.roles.iter().find(|(role, _)| *role == name);
            role.map_or(0, |&(_, object)| object)
        };
        let chains = clip::parse_ik_chains(bytes).unwrap_or_default();
        let chains: Vec<ChainTargets> = chains
            .iter()
            .map(|chain| {
                let targets = chain.targets.iter();
                targets
                    .map(|t| ([t.index, t.actor_hash, t.slot_hash], object(t.actor_hash)))
                    .collect()
            })
            .collect();
        let playback = Playback {
            event: last_event(bytes, &playback),
            ..playback
        };
        let clip = Clip::new(key, part.mask, self.guid, &chains, &part.roles, playback);
        let serial = part.serial.unwrap_or_else(next_serial);
        Controller::new(serial, ControllerBody::Clip(clip))
    }

    /// A still pose of `sample`.
    fn pose(self, priority: u32, sample: &SimSampleV1) -> Link<'static> {
        let key = Tgi {
            type_id: oh_formats::types::CLIP,
            group: sample.clip_group,
            instance: sample.clip_instance,
        };
        let part = Part {
            mask: sample.mask.key(),
            ..Part::default()
        };
        let playback = Playback {
            seconds: sample.seconds,
            total: sample.seconds,
            rounds: 1,
            started: true,
            mirrored: sample.mirror != 0,
            interruptible: true,
            ..Playback::default()
        };
        // Speed zero, so it never ends.
        let clip = self.clip(key, &part, playback);
        let still = clip.scaled(next_serial(), 0., 1.);
        let flags = LinkSettings::HOLDS_POSE | LinkSettings::INTERRUPTIBLE;
        Link::new(still, self.plain(priority, flags)).held(next_serial())
    }
}

/// The index a save keeps for the last event sent in this round.
fn last_event(clip: &[u8], playback: &Playback) -> i32 {
    if !playback.started {
        return -1;
    }
    let events = clip::parse_events(clip).unwrap_or_default().events;
    let sent = events.partition_point(|event| event.time <= playback.seconds);
    i32::try_from(sent).map_or(-1, |sent| sent - 1)
}

/// The clip of one link: from its saved record if there is one.
fn link<'a>(
    owner: Owner,
    priority: u32,
    actor: &Actor,
    part: &Part,
    started: bool,
    saved: Option<&Controller<'a>>,
    lost: &mut Lost,
) -> Link<'a> {
    let interruptible = actor.gives_way();
    let allows = u32::from(interruptible);
    let mut playback = Playback {
        seconds: actor.seconds,
        total: actor.rounds.before + actor.seconds,
        since_pose: 0.,
        rounds: actor.rounds.asked,
        played: actor.rounds.played,
        event: -1,
        started,
        mirrored: part.mirrored,
        interruptible,
        backwards: false,
    };
    let saved = part
        .serial
        .and_then(|serial| saved?.link(serial, actor.key));
    if let Some(mut link) = saved.cloned() {
        if let Some(controller) = &mut link.controller {
            if let Some(before) = controller.playback() {
                playback.interruptible = before.interruptible;
                playback.since_pose = before.since_pose;
                if (playback.seconds, playback.played) == (before.seconds, before.played) {
                    (playback.event, playback.total) = (before.event, before.total);
                } else {
                    let bytes = crate::object_factory::saved_or_catalog(actor.key).ok();
                    let bytes = bytes.flatten();
                    playback.event = last_event(bytes.as_deref().unwrap_or_default(), &playback);
                }
            }
            controller.set_playback(playback, false);
        }
        link.settings.flags &= !(LinkSettings::INTERRUPTIBLE | LinkSettings::CUT_HERE);
        if started {
            link.settings.flags &= !LinkSettings::NOT_READY;
        }
        link.settings.flags |= allows;
        return link;
    }
    if actor.procedural.is_some() {
        // The game writes a record for this that it cannot read again.
        *lost.entry("the way of a pet jump").or_default() += 1;
    }
    let clip = owner.clip(actor.key, part, playback);
    let mut flags = allows;
    if actor.paced || part.holds_pose {
        flags |= LinkSettings::HOLDS_POSE;
    }
    let mut settings = owner.plain(priority, flags);
    if actor.paced {
        let seconds = actor.duration.unwrap_or_default();
        return Link::new(clip.scaled(next_serial(), actor.speed, seconds), settings);
    }
    if actor.speed != 1. {
        *lost.entry("the speed of a state clip").or_default() += 1;
    }
    settings.blend_in = part.change.enter;
    settings.blend_out = part.change.leave.unwrap_or(-1.);
    Link::new(clip, settings)
}

impl Fade {
    /// The clip this transition leaves. One without events has sent them.
    fn link<'a>(
        &self,
        owner: Owner,
        priority: u32,
        saved: Option<&Controller<'a>>,
        lost: &mut Lost,
    ) -> Link<'a> {
        let mut link = link(owner, priority, &self.clip, &self.part, true, saved, lost);
        if !self.held && !self.owes {
            link.settings.flags |= LinkSettings::CUT_HERE;
        }
        let sent = self.clip.events.is_none();
        if let Some(controller) = link.controller.as_mut().filter(|_| sent) {
            if let Some(playback) = controller.playback() {
                let bytes = crate::object_factory::saved_or_catalog(self.clip.key).ok();
                let all = Playback {
                    seconds: f32::MAX,
                    ..playback
                };
                let event = last_event(bytes.flatten().as_deref().unwrap_or_default(), &all);
                controller.set_playback(Playback { event, ..playback }, true);
            }
        }
        if self.held {
            link.held(next_serial())
        } else {
            link
        }
    }
}

impl AnimationTracks {
    /// The record of all tracks from the one the save had. `None` while it
    /// still says everything.
    pub(in crate::saved_native_reader) fn written(
        &self,
        owner: Owner,
        record: &[u8],
        lost: &mut Lost,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        let mut state = AnimationState::parse(record)?;
        let before = state.tracks.take();
        let mut tracks = before.clone().unwrap_or_default();
        for track in &mut tracks {
            let plays = self.playback.tracks.contains_key(&track.priority);
            if track.root.is_some() && !plays && !self.has(track.priority) {
                track.root = None;
            }
        }
        // A clip that no package has shows no pose but still plays.
        let live = self.playback.tracks.keys();
        for priority in live.chain(&self.occupied).copied().collect::<BTreeSet<_>>() {
            let live = self.playback.tracks.get(&priority);
            let moves = self
                .transform
                .as_ref()
                .filter(|_| priority == transform::PRIORITY);
            let at = tracks.iter().position(|track| track.priority == priority);
            let kept = live.is_none() && moves.is_none();
            if kept && at.is_some() && self.playback.saved.contains_key(&priority) {
                continue;
            }
            let saved = at.and_then(|at| tracks[at].root.as_ref());
            let link = match moves {
                Some(moves) => {
                    let moves = moves.moves();
                    let still_saved = self.playback.saved.contains_key(&priority);
                    let mut root = saved.filter(|_| still_saved).cloned();
                    let playing = root.as_mut().and_then(Controller::playing);
                    if playing.is_some_and(|controller| controller.set_moves(&moves)) {
                        if let Some(at) = at {
                            tracks[at].root = root;
                            continue;
                        }
                    }
                    let serial = next_serial();
                    let controller = Controller::transform(serial, &moves);
                    let settings = owner.plain(priority, LinkSettings::INTERRUPTIBLE);
                    Some(Link::new(controller, settings))
                }
                None => None,
            };
            let mut written = match (link, live) {
                (Some(link), _) => Some(new_track(priority, None, Some(link), [])),
                (None, Some(live)) => self.track(owner, priority, live, saved, lost),
                (None, None) => None,
            };
            if written.is_none() && self.has(priority) {
                written = self.still(owner, priority, lost);
            }
            match (written, at) {
                (Some(mut track), Some(at)) => {
                    // The number of the track itself stays.
                    if let (Some(root), Some(saved)) = (&mut track.root, saved) {
                        root.serial = saved.serial;
                    }
                    tracks[at] = track;
                }
                (Some(track), None) => tracks.push(track),
                (None, Some(at)) => tracks[at].root = None,
                (None, None) => {}
            }
        }
        if owner.clock && !tracks.iter().any(|t| t.priority == CLOCK_PRIORITY) {
            let hands = Controller::new(next_serial(), ControllerBody::Time);
            let settings = owner.plain(CLOCK_PRIORITY, LinkSettings::INTERRUPTIBLE);
            let hands = Link::new(hands, settings);
            tracks.push(new_track(CLOCK_PRIORITY, None, Some(hands), []));
        }
        let tracks = (before.is_some() || !tracks.is_empty()).then_some(tracks);
        if tracks == before {
            return Ok(None);
        }
        state.tracks = tracks;
        Ok(Some(state.to_bytes()))
    }

    /// The motion of a live track, `None` if only its pose can be kept.
    fn track<'a>(
        &self,
        owner: Owner,
        priority: u32,
        live: &Track,
        saved: Option<&Controller<'a>>,
        lost: &mut Lost,
    ) -> Option<AnimationTrack<'a>> {
        if live.route.is_some() {
            *lost.entry("a walk along a route").or_default() += 1;
            return None;
        }
        if let Some(random) = &live.random {
            // The number of the choices and their weights cannot change.
            let mut root = saved.cloned();
            if let Some(playing) = root.as_mut().and_then(Controller::playing) {
                if let (true, ControllerBody::RandomClip { stopping, .. }) =
                    (playing.serial == random.id, &mut playing.body)
                {
                    *stopping = random.stopping;
                    return Some(AnimationTrack { priority, root });
                }
            }
            let controller = Controller::random_clip(random.id, random.stopping, random.clips());
            let settings = owner.plain(priority, LinkSettings::INTERRUPTIBLE);
            let link = Link::new(controller, settings);
            return Some(new_track(priority, None, Some(link), []));
        }
        let part = |ticket: Option<&std::sync::Arc<ActiveClip>>| {
            ticket
                .map(|ticket| Part::from(&**ticket))
                .unwrap_or_default()
        };
        let queue = live.queue.iter().map(|queued| match queued {
            Queued::Clip(actor, ticket) => {
                let part = part(ticket.as_ref());
                link(owner, priority, actor, &part, false, saved, lost)
            }
            Queued::Stop(serial, settings) => {
                let nothing = Controller::new(*serial, ControllerBody::Null);
                Link::new(nothing, settings.unwrap_or(owner.plain(priority, 0)))
            }
        });
        let queue: Vec<_> = queue.collect();
        if let Some(Ended { actor, part }) = live.ended.as_deref() {
            let mut link = link(owner, priority, actor, part, true, saved, lost);
            if let Some(controller) = &mut link.controller {
                if let Some(playback) = controller.playback() {
                    controller.set_playback(playback, true);
                }
            }
            let held = link.held(next_serial());
            return Some(new_track(priority, Some(held), None, queue));
        }
        if let Some(actor) = &live.current {
            // A clip no package has shows nothing, but its request lives on.
            let part = part(live.sacs.as_ref());
            let link = link(owner, priority, actor, &part, true, saved, lost);
            if let Some(root) = saved.filter(|root| root.plays(&link, &queue)) {
                // Nothing moved, so a transition is where it was as well.
                let root = Some(root.clone());
                return Some(AnimationTrack { priority, root });
            }
            let track = new_track(priority, None, Some(link), queue);
            // A clip that comes in from nothing is written as if it showed in
            // full: what the original writes there is not established.
            let Some(fade) = live.fades.last().filter(|fade| !fade.is_nothing()) else {
                return Some(track);
            };
            if live.fades.len() > 1 {
                *lost.entry("a transition out of another one").or_default() += 1;
            }
            let from = fade.link(owner, priority, saved, lost);
            return Some(track.fading(from, fade.seconds, fade.share));
        }
        if queue.is_empty() {
            return None;
        }
        let pose = saved.and_then(Controller::waiting_pose).cloned();
        let pose = pose.or_else(|| {
            let sample = self.sample(priority)?;
            Some(owner.pose(priority, sample))
        });
        Some(new_track(priority, pose, None, queue))
    }

    /// The pose a track shows now, without any motion.
    fn still(
        &self,
        owner: Owner,
        priority: u32,
        lost: &mut Lost,
    ) -> Option<AnimationTrack<'static>> {
        let Some(sample) = self.sample(priority) else {
            *lost.entry("a track without a pose").or_default() += 1;
            return None;
        };
        Some(new_track(
            priority,
            None,
            Some(owner.pose(priority, sample)),
            [],
        ))
    }

    /// The clip that shows most on a track.
    fn sample(&self, priority: u32) -> Option<&SimSampleV1> {
        let samples = self.samples.iter().filter(|s| s.priority == priority);
        samples.max_by(|a, b| a.weight.total_cmp(&b.weight))
    }
}

fn new_track<'a>(
    priority: u32,
    held: Option<Link<'a>>,
    current: Option<Link<'a>>,
    queue: impl IntoIterator<Item = Link<'a>>,
) -> AnimationTrack<'a> {
    AnimationTrack::new(priority, next_serial(), held, current, queue)
}
