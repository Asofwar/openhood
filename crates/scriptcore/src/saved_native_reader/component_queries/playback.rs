//! PlayAnimation installs a time-scaled CLIP on a single priority. The
//! script owns the sleeping task and its wake-up callback.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

use oh_formats::audio_layers::name_hash;
use oh_formats::clip::{Event, EventKind};
use oh_formats::lot::animation::{LinkSettings, TrackMotion};
use oh_world::native_objects::{slot_rotation, NativeTransform};

use crate::saved_native_reader::route_animation::RootMotion;
use crate::saved_sacs::{
    ActiveClip, BoneLink, ClipAction, ClipEvent, EffectPlace, Listener, RoleAction, Turn,
};

use super::{
    key_from_bytes, record_unimplemented, refuse_animation, with_components, AnimationTracks,
    Known, SimSampleV1, Tgi, READERS,
};

mod fade;
pub(in crate::saved_native_reader) mod grips;
pub(crate) mod procedural;
pub(crate) mod random;
mod restore;
mod root;
pub(in crate::saved_native_reader) mod save;

pub(in crate::saved_native_reader) use restore::{find_clip, resume};

type Register = extern "system" fn(*mut c_void) -> i32;
type Finished = extern "system" fn(u64) -> i32;
static CALLBACKS: OnceLock<(Register, Finished)> = OnceLock::new();

pub(in crate::saved_native_reader) const ROUTE_PRIORITY: u32 = 10_000;

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_animation_enable_finished(
    register: Option<Register>,
    finished: Option<Finished>,
) -> i32 {
    let (Some(register), Some(finished)) = (register, finished) else {
        return 0;
    };
    i32::from(CALLBACKS.set((register, finished)).is_ok())
}

pub(crate) fn set_finished_callback(callback: *mut c_void) {
    // The interface pointer is borrowed from Mono for this call only.
    if !CALLBACKS
        .get()
        .is_some_and(|(register, _)| register(callback) == 1)
    {
        record_unimplemented("Animation_SetPMAAnimationFinishedCallback");
    }
}

fn deliver(owner: u64, count: usize) -> bool {
    let Some((_, finished)) = CALLBACKS.get() else {
        return count == 0;
    };
    let mut ok = true;
    for _ in 0..count {
        ok &= crate::callback::ran(finished(owner));
    }
    ok
}

/// Deliver after releasing READERS. Calling the delegate can wake a script or
/// install another animation for this same owner.
pub(crate) fn dispatch_finished(guid: u64) -> bool {
    match with_components(guid, |components| {
        components
            .animation_mut()
            .map(|tracks| (tracks.take_clip_events(guid), tracks.take_finished()))
            .unwrap_or_default()
    }) {
        Known::Saved((fired, count)) => {
            fired
                .into_iter()
                .for_each(super::super::sacs::deliver_clip_event);
            deliver(guid, count)
        }
        Known::Missing | Known::Unmodelled => true,
    }
}

/// A sequence stores the bit on the currently running node and on the
/// last queued node. Setting it on an empty priority cannot affect future clips.
pub(crate) fn set_interruptible(object: u64, priority: u32, enabled: bool) {
    let _ = with_components(object, |c| {
        if let Some(animation) = c.animation_mut() {
            animation.mark_interruptible(priority, enabled);
        }
    });
}

pub(crate) fn play_animation(guid: u64, priority: u32, key: [u8; 16], speed: f32, yielding: bool) {
    let known = with_components(guid, |components| {
        let Some(tracks) = components.animation_mut() else {
            return Ok(());
        };
        let actor = Actor::load(key_from_bytes(key), speed, yielding)?;
        tracks.play(priority, actor);
        Ok::<_, anyhow::Error>(())
    });
    let refused = match known {
        Known::Unmodelled => Some("no_components"),
        Known::Saved(Err(_)) => Some("clip_unreadable"),
        _ => (!dispatch_finished(guid)).then_some("finished_callback"),
    };
    if let Some(check) = refused {
        refuse_animation("Animation_PlayAnimation", guid, check);
    }
}

pub(crate) fn advance(seconds: f32, unscaled: f32) -> bool {
    let mut finished = Vec::new();
    let mut offsets = Vec::new();
    {
        let Ok(mut readers) = READERS.lock() else {
            return false;
        };
        let Some(reader) = readers.active.as_mut() else {
            return true;
        };
        for (&owner, components) in &mut reader.components {
            if let Some(tracks) = components.animation_mut() {
                if !tracks.advance_frame(seconds, unscaled) {
                    continue;
                }
                let offset = std::mem::take(&mut tracks.playback.movement);
                let carried = tracks.playback.take_way();
                if offset != [0.; 3] || carried.is_some() {
                    offsets.push((owner, offset, carried));
                }
                let count = tracks.take_finished();
                let fired = tracks.take_clip_events(owner);
                if count != 0 || !fired.is_empty() {
                    finished.push((owner, count, fired));
                }
            }
        }
        // Apply after iterating the components so manager changes and
        // attached children see one complete movement for this owner.
        for (owner, offset, carried) in offsets {
            if offset != [0.; 3] && procedural::move_owner(reader, owner, offset).is_none() {
                super::super::record_unimplemented_in(reader, procedural::ENTRY);
            }
            if let Some(step) = carried {
                root::carry(reader, owner, step);
            }
        }
        #[cfg(native_stubs)]
        {
            super::super::slot_links::advance(reader);
            super::super::sacs::retire_clip_effects(reader);
        }
    }
    let mut ok = true;
    for (owner, count, fired) in finished {
        fired
            .into_iter()
            .for_each(super::super::sacs::deliver_clip_event);
        ok &= deliver(owner, count);
    }
    #[cfg(native_stubs)]
    {
        ok &= super::super::look_at::advance(seconds, unscaled);
    }
    ok
}

pub(super) fn clip_key(key: Tgi) -> Tgi {
    Tgi {
        type_id: oh_formats::types::CLIP,
        ..key
    }
}

/// Whether neither the save nor any package has this clip. A lookup that
/// failed says nothing about it.
pub(super) fn clip_absent(clip: Tgi) -> bool {
    matches!(crate::object_factory::clip_file(clip), Ok(None))
}

fn duration(bytes: &[u8]) -> anyhow::Result<f32> {
    let clip = oh_formats::clip::parse(bytes)?;
    Ok((f32::from(clip.frame_count) - 1.) * clip.seconds_per_frame)
}

/// Events a clip still has to send, in the order of their times.
#[derive(Clone, Debug, Default, PartialEq)]
struct PendingEvents {
    queue: VecDeque<PendingEvent>,
    /// Shared with the effects that end with the clip.
    clip: Arc<()>,
    /// The track keeps `clip` after the end, until it is replaced.
    outlasts: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct PendingEvent {
    time: f32,
    /// A clip that stops early sends this event at once.
    survives_stop: bool,
    /// Place in the table of the clip. A save names the last one sent by it.
    index: i32,
    action: ClipAction,
}

/// Hashes of the names a sound event looks for: `object` and `surface`.
const OBJECT_ROLE: u32 = 0xb61d_e6b4;
const SURFACE_ROLE: u32 = 0x6d56_a3be;
/// The own name of a clip that gives none: `unknown_namespace`.
const UNNAMED_CLIP: u32 = 0x8412_2b3d;

fn role_action(
    event: &Event<'_>,
    mirrored: bool,
    named: impl Fn(u32) -> u32,
    place: impl Fn(u32) -> EffectPlace,
    own_name: u32,
) -> Option<RoleAction> {
    if event.kind == EventKind::DestroyProp {
        return Some(RoleAction::Destroy {
            role: named(event.role()?),
        });
    }
    let link = |bone, offset| BoneLink {
        bone,
        offset,
        occupy: event.occupies(),
        keep: event.restores(),
        mirrored,
    };
    if event.kind == EventKind::StopEffect {
        return Some(RoleAction::StopEffect {
            start: place(event.role()?),
        });
    }
    if let Some(effect) = event.effect() {
        let offset = NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: None,
        };
        let mut link = link(effect.bone, offset);
        (link.occupy, link.keep) = (false, false);
        return Some(RoleAction::Effect {
            start: place(effect.start),
            // The own name of the clip comes before all tables.
            target: (effect.target != own_name).then(|| named(effect.target)),
            link,
            name: std::str::from_utf8(event.name).ok()?.into(),
        });
    }
    if event.kind == EventKind::Unparent {
        return Some(RoleAction::Detach {
            role: named(event.role()?),
            restore: event.restores(),
        });
    }
    let attachment = event.attachment()?;
    let [x, y, z] = attachment.axes;
    Some(RoleAction::Attach {
        child: named(attachment.child),
        parent: named(attachment.parent),
        link: link(
            attachment.bone,
            NativeTransform {
                position: attachment.origin,
                rotation: slot_rotation(x, y, z),
                parent: None,
            },
        ),
    })
}

impl PendingEvents {
    /// A clip whose table cannot be read plays without events. Neither
    /// playback nor the state machine depends on them. Script events and the
    /// roles of the others need a `driver`, given with what it knows of the
    /// clip. The rest acts on the object that plays the clip.
    fn read(key: Tgi, bytes: &[u8], driver: Option<(Listener, &ActiveClip)>) -> Option<Self> {
        let trace = |error: &oh_formats::clip::Error| {
            if super::super::sacs::query_trace() {
                eprintln!(
                    "CLIP_EVENTS_UNREAD clip={:08X}:{:016X} check={error}",
                    key.group, key.instance
                );
            }
        };
        let table = oh_formats::clip::parse_events(bytes)
            .map_err(|error| trace(&error))
            .ok()?;
        table.stopped.as_ref().map(trace);
        let source = || {
            let source = oh_formats::clip::source_name(bytes).ok()?;
            Some(name_hash(source))
        };
        let names = driver.map(|(_, clip)| clip.roles(key, source));
        let named = |name| {
            let role = names.and_then(|names| names.get(&name));
            role.copied().unwrap_or(name)
        };
        let token = Arc::new(());
        let place = |name| {
            let role = names.and_then(|names| names.get(&name));
            let known = driver.is_some_and(|(listener, clip)| {
                // A gait ends the effects of its clips itself.
                listener == Listener::Gait || clip.names.is_assigned(name)
            });
            match role {
                Some(&role) => EffectPlace::Role(role),
                None if known => EffectPlace::Role(name),
                None => EffectPlace::Clip {
                    name,
                    clip: Arc::clone(&token),
                },
            }
        };
        let own_name = oh_formats::clip::actor_hash(bytes).ok().flatten();
        let own_name = own_name.unwrap_or(UNNAMED_CLIP);
        let queue: VecDeque<_> = table
            .events
            .iter()
            .zip(0..)
            .filter(|(event, _)| !event.disabled())
            .filter_map(|(event, index)| {
                let action = match event.kind {
                    EventKind::Script => ClipAction::Script {
                        listener: driver?.0,
                        id: event.id,
                    },
                    EventKind::Visibility => ClipAction::Show(event.shows()?),
                    EventKind::Parent
                    | EventKind::Unparent
                    | EventKind::DestroyProp
                    | EventKind::Effect
                    | EventKind::StopEffect => {
                        let (listener, clip) = driver?;
                        ClipAction::Role {
                            listener,
                            action: role_action(event, clip.mirrored, named, place, own_name)?,
                        }
                    }
                    EventKind::Sound => {
                        let name = std::str::from_utf8(event.sound()?).ok()?.into();
                        match driver {
                            Some((listener, _)) => ClipAction::Role {
                                listener,
                                action: RoleAction::Sound {
                                    owner: named(OBJECT_ROLE),
                                    surface: named(SURFACE_ROLE),
                                    name,
                                    clip: key,
                                },
                            },
                            None => ClipAction::Sound {
                                owner: None,
                                surface: None,
                                name,
                                clip: key,
                            },
                        }
                    }
                    _ => return None,
                };
                Some(PendingEvent {
                    time: event.time,
                    survives_stop: event.survives_stop(),
                    index,
                    action,
                })
            })
            .collect();
        (!queue.is_empty()).then_some(Self {
            queue,
            clip: token,
            outlasts: driver.is_some_and(|(_, clip)| clip.holds_pose),
        })
    }

    fn name_roles(&self) -> bool {
        let role = |event: &PendingEvent| matches!(event.action, ClipAction::Role { .. });
        self.queue.iter().any(role)
    }

    /// Everything up to and including `time`, however long the frame was.
    fn reach(&mut self, time: f32, fired: &mut Vec<ClipAction>) {
        let due = self.queue.partition_point(|event| event.time <= time);
        fired.extend(self.queue.drain(..due).map(|event| event.action));
    }
}

/// The events of a gait clip. Everyone who walks with the clip shares them
/// and only counts how many were sent.
#[derive(Clone, Debug, Default)]
pub(in crate::saved_native_reader) struct GaitEvents(Arc<[PendingEvent]>);

impl GaitEvents {
    pub(in crate::saved_native_reader) fn read(key: Tgi, bytes: &[u8], mirrored: bool) -> Self {
        // A gait has no graph, so its clips name the roles themselves.
        let clip = ActiveClip {
            mirrored,
            ..ActiveClip::default()
        };
        PendingEvents::read(key, bytes, Some((Listener::Gait, &clip)))
            .map(|events| Self(events.queue.into_iter().collect()))
            .unwrap_or_default()
    }

    /// Script events by id and time.
    #[cfg(test)]
    pub(in crate::saved_native_reader) fn scripts(events: &[(u32, f32)]) -> Self {
        let event = |&(id, time)| PendingEvent {
            time,
            survives_stop: true,
            index: 0,
            action: ClipAction::Script {
                listener: Listener::Gait,
                id,
            },
        };
        Self(events.iter().map(event).collect())
    }

    /// Everything up to and including `time` that was not sent before.
    pub(in crate::saved_native_reader) fn reach(
        &self,
        sent: &mut usize,
        time: f32,
    ) -> impl Iterator<Item = ClipAction> + '_ {
        let rest = &self.0[*sent..];
        let due = rest.partition_point(|event| event.time <= time);
        *sent += due;
        rest[..due].iter().map(|event| event.action.clone())
    }

    /// What a clip that is cut after `sent` events still sends at once.
    pub(in crate::saved_native_reader) fn cut(
        &self,
        sent: usize,
    ) -> impl Iterator<Item = ClipAction> + '_ {
        let rest = self.0[sent..].iter().filter(|event| event.survives_stop);
        rest.map(|event| event.action.clone())
    }
}

/// Rounds of a clip. Only a clip from a save can have more than one: here a
/// looping state starts its clip anew each time.
#[derive(Clone, Debug, PartialEq)]
struct Rounds {
    /// Zero for no end.
    asked: u32,
    played: u32,
    /// Seconds of the rounds already played.
    before: f32,
    /// The events of each further round.
    events: Vec<PendingEvent>,
}

impl Default for Rounds {
    fn default() -> Self {
        Self {
            asked: 1,
            played: 0,
            before: 0.,
            events: Vec::new(),
        }
    }
}

impl Rounds {
    fn on_last(&self) -> bool {
        self.asked != 0 && self.played.saturating_add(1) >= self.asked
    }

    /// A clip without end that something waits for plays out its round.
    fn end_here(&mut self) {
        if self.asked == 0 {
            self.asked = self.played.saturating_add(1);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Actor {
    key: Tgi,
    /// An unresolved actor still has a controller, but no pose or finite end.
    duration: Option<f32>,
    speed: f32,
    seconds: f32,
    rounds: Rounds,
    /// A script plays the clip itself, at a speed of its choice.
    paced: bool,
    notify: bool,
    /// Another clip may take the place of this one before its end. A script
    /// overrules the clip.
    yields: bool,
    /// The last event a save had sent, or -1.
    sent: i32,
    procedural: Option<procedural::Motion>,
    root: Option<RootMotion>,
    events: Option<PendingEvents>,
    grips: Option<Arc<grips::Grips>>,
    moves_owner: bool,
}

impl Actor {
    fn load(key: Tgi, speed: f32, notify: bool) -> anyhow::Result<Self> {
        Self::load_for(None, key, speed, notify)
    }

    /// Only a `driver` takes script events and knows roles. A clip a script
    /// plays directly sends such events to nobody in the original either.
    fn load_for(
        driver: Option<(Listener, &ActiveClip)>,
        key: Tgi,
        speed: f32,
        notify: bool,
    ) -> anyhow::Result<Self> {
        let key = clip_key(key);
        let file = crate::object_factory::clip_file(key)?;
        let duration = file.as_ref().map(|file| file.duration(duration));
        let duration = duration.transpose()?;
        let bytes = file.as_deref().map(|file| &**file);
        let events = bytes.and_then(|bytes| PendingEvents::read(key, bytes, driver));
        Ok(Self {
            key,
            duration,
            speed,
            seconds: 0.,
            rounds: Rounds::default(),
            paced: driver.is_none(),
            notify,
            yields: true,
            sent: -1,
            procedural: None,
            root: bytes.and_then(RootMotion::read),
            events,
            grips: bytes
                .and_then(|bytes| grips::Grips::read(key, bytes, driver.map(|(_, clip)| clip))),
            moves_owner: bytes
                .is_some_and(|bytes| oh_formats::clip::moves_owner(bytes).unwrap_or(false)),
        })
    }

    /// Reaches the clip's present time. A clip does this when it starts too.
    fn fire(&mut self, fired: &mut Vec<ClipAction>) {
        let ended = self
            .duration
            .filter(|&end| self.rounds.on_last() && self.seconds > end);
        if let Some(events) = &mut self.events {
            // The end also sends what lies up to a second behind it.
            events.reach(ended.map_or(self.seconds, |end| end + 1.), fired);
        }
    }

    /// Ends a clip that has started, whether or not it reached its end.
    fn stop(self, fired: &mut Vec<ClipAction>) {
        let (Some(end), Some(mut events)) = (self.duration, self.events) else {
            return;
        };
        events.queue.retain(|event| event.survives_stop);
        events.reach(end + 1., fired);
    }

    fn contributes(&self) -> Option<Tgi> {
        self.duration.map(|_| self.key)
    }

    /// Seconds until the end of this round.
    fn left(&self) -> Option<f32> {
        Some((self.duration? - self.seconds) / self.speed)
    }

    fn expired(&self) -> bool {
        let remaining = match self.duration {
            Some(end) if self.rounds.on_last() => end - self.seconds,
            _ => f32::MAX,
        };
        remaining * self.speed <= 0.
    }

    /// Tells the driver behind the clip how near its end is. A driver does not
    /// wait for the end of a clip that has events left.
    fn tell(&self, ticket: Option<&Arc<ActiveClip>>) {
        let Some(ticket) = ticket.filter(|_| self.rounds.on_last()) else {
            return;
        };
        let left = self.duration.map_or(0., |end| end - self.seconds);
        if left < CLIP_END {
            ticket.end.mark();
        }
        let due = self.events.as_ref().is_some_and(|e| !e.queue.is_empty());
        if !due {
            ticket.end.draws_near(left);
        }
    }

    /// Tells the driver behind the clip what it has to know of it.
    fn introduce(&self, ticket: &ActiveClip) {
        if self.events.as_ref().is_some_and(PendingEvents::name_roles) {
            ticket.names_roles.get_or_init(|| ());
        }
        if self.moves_owner {
            ticket.moves_owner.get_or_init(|| ());
        }
    }

    /// Goes on to the next round once this one is over. Returns false when
    /// there is none.
    fn next_round(&mut self, end: f32, fired: &mut Vec<ClipAction>) -> bool {
        while self.seconds > end {
            if self.rounds.on_last() {
                return false;
            }
            if end <= 0. {
                self.seconds = end;
                break;
            }
            self.seconds -= end;
            self.rounds.before += end;
            self.rounds.played = self.rounds.played.saturating_add(1);
            if let Some(events) = &mut self.events {
                events.queue = self.rounds.events.iter().cloned().collect();
            }
            self.fire(fired);
        }
        true
    }

    /// Whether a clip that waits may cut this one short. One that a script
    /// sleeps for plays to its end.
    fn gives_way(&self) -> bool {
        self.yields && !self.notify
    }

    fn finish(&mut self) -> usize {
        usize::from(std::mem::take(&mut self.notify))
    }
}

/// A clip cut short this near its end counts as ended.
const CLIP_END: f32 = 16. / 30.;

/// What waits for its turn on a track.
#[derive(Clone, Debug, PartialEq)]
enum Queued {
    /// A clip with the ticket of the driver behind it.
    Clip(Actor, Option<Arc<ActiveClip>>),
    /// A driver leaves the track empty. The number and the settings are those
    /// of its record in the save.
    Stop(u32, Option<LinkSettings>),
}

impl Queued {
    fn actor(&self) -> Option<&Actor> {
        match self {
            Self::Clip(actor, _) => Some(actor),
            Self::Stop(..) => None,
        }
    }

    fn actor_mut(&mut self) -> Option<&mut Actor> {
        match self {
            Self::Clip(actor, _) => Some(actor),
            Self::Stop(..) => None,
        }
    }

    fn ticket(&self) -> Option<&Arc<ActiveClip>> {
        match self {
            Self::Clip(_, ticket) => ticket.as_ref(),
            Self::Stop(..) => None,
        }
    }
}

/// No current actor means the priority is holding its last pose. A yielding
/// request replaces the pending successors, leaving the current pose intact.
#[derive(Clone, Debug, Default, PartialEq)]
struct Track {
    // A route controller already sampled this priority for the current tick.
    route: Option<u64>,
    /// A route has ended here, and its last pose, which may be of two clips,
    /// still shows.
    walked: bool,
    random: Option<Box<random::Sequence>>,
    current: Option<Actor>,
    /// What waits for the end of `current`, in their order.
    queue: VecDeque<Queued>,
    /// The clips that still show while `current` takes over, oldest first.
    fades: Vec<fade::Fade>,
    /// Seconds over which `current` dies away to the tracks below, once it
    /// has begun to.
    out: Option<f32>,
    // The SACS actor holds only a weak reference. Finishing or replacing
    // a clip releases its own waiter, including same-key replacements.
    sacs: Option<Arc<ActiveClip>>,
    /// Of an ended clip whose effects stay with its held pose.
    held: Option<Arc<()>>,
    /// The clip that has ended, for the next save.
    ended: Option<Box<save::Ended>>,
}

impl Track {
    /// Seconds until everything here has played, less the transitions.
    fn rest(&self) -> f32 {
        let leave = |ticket: Option<&Arc<ActiveClip>>| {
            ticket.and_then(|ticket| ticket.change.leave).unwrap_or(0.)
        };
        let current = self.current.as_ref().and_then(|actor| {
            let left = actor.duration? - actor.seconds;
            Some((left - leave(self.sacs.as_ref())).max(0.))
        });
        self.queue.iter().fold(current.unwrap_or(0.), |rest, next| {
            let length = next.actor().and_then(|actor| actor.duration);
            (rest + length.unwrap_or(0.) - leave(next.ticket())).max(0.)
        })
    }

    fn cancellations(&self) -> usize {
        self.current
            .iter()
            .chain(self.queue.iter().filter_map(Queued::actor))
            .chain(self.fades.iter().map(|fade| &fade.clip))
            .filter(|actor| actor.notify)
            .count()
    }

    /// Puts something behind all others. A clip without end that plays now or
    /// waits ends with its round.
    fn enqueue(&mut self, queued: Queued) {
        let waiting = self.queue.iter_mut().filter_map(Queued::actor_mut);
        for before in self.current.iter_mut().chain(waiting) {
            before.rounds.end_here();
        }
        self.queue.push_back(queued);
    }

    /// Starts the first queued clip in place of the current one. Returns true
    /// if the track is to be left empty instead.
    fn promote(
        &mut self,
        samples: &mut Arc<[SimSampleV1]>,
        occupied: &mut BTreeSet<u32>,
        priority: u32,
        fired: &mut Vec<ClipAction>,
    ) -> bool {
        let mut stopped = false;
        let (mut next, ticket) = loop {
            match self.queue.pop_front() {
                Some(Queued::Clip(actor, ticket)) => break (actor, ticket),
                Some(Queued::Stop(..)) => stopped = true,
                None => return stopped,
            }
        };
        replace_sample(samples, occupied, priority, next.contributes());
        next.fire(fired);
        self.walked = false;
        self.held = None;
        self.ended = None;
        self.out = None;
        self.current = Some(next);
        self.sacs = ticket;
        if let Some(ticket) = &self.sacs {
            ticket.begin();
            AnimationTracks::apply_ticket(samples, priority, ticket);
        }
        false
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Playback {
    tracks: BTreeMap<u32, Track>,
    /// Tracks whose record in the save is still theirs, with the motion that
    /// has not been taken up yet.
    saved: BTreeMap<u32, Option<TrackMotion>>,
    finished: usize,
    fired: Vec<ClipAction>,
    movement: [f32; 3],
    /// The way the clips carried their owner since it was last placed, seen
    /// from where it stands.
    carried: Option<NativeTransform>,
}

impl Playback {
    /// Puts `track` in place of whatever the priority played. A clip that
    /// still waited there has not started and sends nothing.
    fn install(&mut self, priority: u32, mut track: Track) {
        // The old clip owes its events before the new one sends its first.
        self.remove(priority);
        if let Some(actor) = &mut track.current {
            actor.fire(&mut self.fired);
        }
        self.tracks.insert(priority, track);
    }

    fn remove(&mut self, priority: u32) {
        if let Some(Some(motion)) = self.saved.remove(&priority) {
            self.finished += restore::sleepers(&motion);
        }
        if let Some(track) = self.tracks.remove(&priority) {
            self.finished += track.cancellations();
            for fade in track.fades {
                fade.clip.stop(&mut self.fired);
            }
            if let Some(actor) = track.current {
                actor.stop(&mut self.fired);
            }
        }
    }
}

fn replace_sample(
    samples: &mut Arc<[SimSampleV1]>,
    occupied: &mut BTreeSet<u32>,
    priority: u32,
    clip: Option<Tgi>,
) {
    let mut updated = samples.to_vec();
    updated.retain(|sample| sample.priority != priority);
    if let Some(clip) = clip {
        occupied.insert(priority);
        updated.push(SimSampleV1 {
            priority,
            clip_group: clip.group,
            clip_instance: clip.instance,
            seconds: 0.,
            weight: 1.,
            ..Default::default()
        });
        updated.sort_by_key(|sample| sample.priority);
    } else {
        occupied.remove(&priority);
    }
    *samples = updated.into();
}

#[cfg(native_stubs)]
impl super::SavedComponents {
    pub(in crate::saved_native_reader) fn active_clip_samples(&self) -> Option<Vec<SimSampleV1>> {
        let t = self.animation.as_ref()?;
        let mut samples = t
            .samples
            .iter()
            .filter(|s| {
                t.occupied.contains(&s.priority)
                    && t.playback.tracks.get(&s.priority).map_or(true, |track| {
                        track.current.is_some() || track.random.is_some() || track.route.is_some()
                    })
            })
            .copied()
            .collect::<Vec<_>>();
        t.settle(&mut samples);
        samples.sort_by_key(|s| s.priority);
        Some(samples)
    }
}

impl super::SavedComponents {
    /// Events that came due on the tracks of `object` since the last call.
    #[cfg(native_stubs)]
    pub(in crate::saved_native_reader) fn take_clip_events(
        &mut self,
        object: u64,
    ) -> Vec<ClipEvent> {
        self.animation_mut()
            .map(|tracks| tracks.take_clip_events(object))
            .unwrap_or_default()
    }
}

impl AnimationTracks {
    pub(super) fn has_live_pose(&self) -> bool {
        self.transform.is_some()
            || self
                .playback
                .tracks
                .keys()
                .any(|&priority| self.has(priority))
    }

    fn take_clip_events(&mut self, object: u64) -> Vec<ClipEvent> {
        std::mem::take(&mut self.playback.fired)
            .into_iter()
            .map(|action| ClipEvent { object, action })
            .collect()
    }

    fn take_finished(&mut self) -> usize {
        std::mem::take(&mut self.playback.finished)
    }

    fn replace(&mut self, priority: u32, actor: Option<Actor>, clip: Option<Tgi>) {
        if priority == super::transform::PRIORITY {
            self.transform = None
        }
        let track = Track {
            current: actor,
            ..Track::default()
        };
        self.playback.install(priority, track);
        replace_sample(&mut self.samples, &mut self.occupied, priority, clip);
    }

    /// Seconds of clips a priority still has to play.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(in crate::saved_native_reader) fn rest(&self, priority: u32) -> f32 {
        let track = self.playback.tracks.get(&priority);
        track.map_or(0., Track::rest)
    }

    pub(in crate::saved_native_reader) fn owns_route(&self, run: u64) -> bool {
        self.playback
            .tracks
            .get(&ROUTE_PRIORITY)
            .is_some_and(|track| track.route == Some(run))
    }

    /// Install each controller only once. A yielding PlayAnimation call may
    /// enqueue a successor between two route updates.
    pub(in crate::saved_native_reader) fn route_samples(&mut self, run: u64, pose: &[SimSampleV1]) {
        if !self.owns_route(run) {
            let track = Track {
                route: Some(run),
                ..Track::default()
            };
            self.playback.install(ROUTE_PRIORITY, track);
        }
        self.occupied.insert(ROUTE_PRIORITY);
        let mut updated = self.samples.to_vec();
        updated.retain(|sample| sample.priority != ROUTE_PRIORITY);
        updated.extend_from_slice(pose);
        updated.sort_by_key(|sample| sample.priority);
        self.samples = updated.into();
    }

    pub(in crate::saved_native_reader) fn release_route(&mut self, run: u64) {
        if let Some(track) = self.playback.tracks.get_mut(&ROUTE_PRIORITY) {
            if track.route == Some(run) {
                track.route = None;
                track.walked = true;
            }
        }
    }

    pub(super) fn hold(&mut self, priority: u32, key: Tgi) {
        self.replace(priority, None, Some(key));
    }

    /// A pose of a clip that no package has: whatever the priority showed
    /// ends, and the poses of the other priorities stay.
    pub(super) fn hold_nothing(&mut self, priority: u32) {
        self.replace(priority, None, None);
    }

    fn play(&mut self, priority: u32, actor: Actor) {
        self.resume_clips();
        if actor.notify && (self.has(priority) || self.playback.tracks.contains_key(&priority)) {
            let track = self.playback.tracks.entry(priority).or_default();
            for mut previous in track.queue.drain(..) {
                self.playback.finished += previous.actor_mut().map_or(0, Actor::finish);
            }
            track.enqueue(Queued::Clip(actor, None));
        } else {
            let clip = actor.contributes();
            self.replace(priority, Some(actor), clip);
        }
    }

    #[cfg(test)]
    pub(in crate::saved_native_reader) fn start(
        &mut self,
        key: Tgi,
        priority: u32,
        speed: f32,
        looping: bool,
    ) -> bool {
        let Ok(mut actor) = Actor::load(key, speed, false) else {
            return false;
        };
        actor.rounds.asked = u32::from(!looping);
        let resolved = actor.duration.is_some();
        self.play(priority, actor);
        resolved
    }

    pub(in crate::saved_native_reader) fn stop(&mut self, priority: u32) {
        if priority == super::transform::PRIORITY {
            self.transform = None
        }
        self.playback.remove(priority);
        replace_sample(&mut self.samples, &mut self.occupied, priority, None);
    }

    /// Takes the clip of one ticket off its track, playing or queued. A clip
    /// behind it moves up, and one that has ended leaves its last pose.
    pub(super) fn stop_clip(&mut self, priority: u32, ticket: &Arc<ActiveClip>) {
        let Some(track) = self.playback.tracks.get_mut(&priority) else {
            return;
        };
        let owns = |slot: Option<&Arc<ActiveClip>>| slot.is_some_and(|s| Arc::ptr_eq(s, ticket));
        if let Some(at) = track.queue.iter().position(|queued| owns(queued.ticket())) {
            let mut queued = track.queue.remove(at);
            let actor = queued.as_mut().and_then(Queued::actor_mut);
            self.playback.finished += actor.map_or(0, Actor::finish);
        } else if let Some(at) = track
            .fades
            .iter()
            .position(|fade| owns(fade.ticket.as_ref()))
        {
            for fade in track.fades.drain(..=at) {
                self.playback.finished += fade.end(&mut self.playback.fired);
            }
            fade::publish(&track.fades, &mut self.samples, priority);
        } else if owns(track.sacs.as_ref()) {
            if track.queue.is_empty() {
                self.stop(priority);
                self.flags |= 0x40;
                return;
            }
            for fade in std::mem::take(&mut track.fades) {
                self.playback.finished += fade.end(&mut self.playback.fired);
            }
            if let Some(mut current) = track.current.take() {
                self.playback.finished += current.finish();
                current.stop(&mut self.playback.fired);
            }
            if track.promote(
                &mut self.samples,
                &mut self.occupied,
                priority,
                &mut self.playback.fired,
            ) {
                self.stop(priority);
                self.flags |= 0x40;
            }
        }
    }

    fn mark_interruptible(&mut self, priority: u32, enabled: bool) {
        self.resume_clips();
        if let Some(track) = self.playback.tracks.get_mut(&priority) {
            let last = track.queue.back_mut().and_then(Queued::actor_mut);
            for node in track.current.iter_mut().chain(last) {
                node.yields = enabled;
            }
        }
    }

    /// A driver leaves the track empty, now or after the clips there.
    pub(super) fn stop_in_turn(&mut self, priority: u32, turn: Turn) {
        self.resume_clips();
        if turn != Turn::AtOnce {
            if let Some(track) = self.playback.tracks.get_mut(&priority) {
                if track.current.is_some() || !track.queue.is_empty() {
                    let serial = crate::saved_sacs::next_serial();
                    track.enqueue(Queued::Stop(serial, None));
                    return;
                }
            }
        }
        if self.occupied.contains(&priority) {
            self.stop(priority);
            self.flags |= 0x40;
        }
    }

    fn queue_sacs(&mut self, priority: u32, mut actor: Actor, turn: Turn, ticket: Arc<ActiveClip>) {
        self.resume_clips();
        actor.yields = ticket.change.yields;
        if let Some(track) = self.playback.tracks.get_mut(&priority) {
            let last = track.queue.back().map(Queued::actor);
            let waits = match (last.unwrap_or(track.current.as_ref()), turn) {
                (None, _) => turn != Turn::AtOnce && !track.queue.is_empty(),
                (Some(_), Turn::AtOnce) => false,
                (Some(clip), Turn::UnlessYielding) => !clip.gives_way(),
                (Some(_), Turn::Last) => true,
            };
            if waits {
                track.enqueue(Queued::Clip(actor, Some(ticket)));
                return;
            }
        }
        let key = actor.contributes();
        let fades = match key {
            Some(_) => self.leave(priority, turn, &actor, &ticket),
            None => Vec::new(),
        };
        self.replace(priority, Some(actor), key);
        if let Some(track) = self.playback.tracks.get_mut(&priority) {
            Self::apply_ticket(&mut self.samples, priority, &ticket);
            ticket.begin();
            track.sacs = Some(ticket);
            if !fades.is_empty() {
                fade::publish(&fades, &mut self.samples, priority);
                track.fades = fades;
            }
        }
    }

    /// Gives a new sample the mask and the side its driver chose.
    fn apply_ticket(samples: &mut Arc<[SimSampleV1]>, priority: u32, ticket: &ActiveClip) {
        if let Some(sample) = Arc::make_mut(samples)
            .iter_mut()
            .find(|s| s.priority == priority)
        {
            sample.mask = ticket.mask.map(Into::into).unwrap_or_default();
            sample.mirror = ticket.mirrored.into();
        }
    }

    pub(super) fn start_sacs(
        &mut self,
        key: Tgi,
        priority: u32,
        speed: f32,
        turn: Turn,
        ticket: Arc<ActiveClip>,
        listener: Listener,
    ) -> Result<(), &'static str> {
        // A looping JAZZ state selects another node after this clip
        // completes. The individual controller plays through once.
        let driver = Some((listener, &*ticket));
        let Ok(actor) = Actor::load_for(driver, key, speed, false) else {
            return Err("clip_unreadable");
        };
        let resolved = actor.duration.is_some();
        actor.introduce(&ticket);
        // The numbers follow the order in which the clips were started.
        ticket.serial();
        self.queue_sacs(priority, actor, turn, ticket);
        if resolved {
            Ok(())
        } else {
            Err("clip_absent")
        }
    }

    pub(in crate::saved_native_reader) fn cancel_playback(&mut self) {
        self.transform = None;
        for priority in Vec::from_iter(self.playback.tracks.keys().copied()) {
            self.playback.remove(priority);
        }
        for priority in Vec::from_iter(self.playback.saved.keys().copied()) {
            self.playback.remove(priority);
        }
        self.playback.movement = [0.; 3];
        self.playback.carried = None;
    }

    // A frozen controller must not expire or promote a queued successor.
    fn advance_frame(&mut self, seconds: f32, unscaled: f32) -> bool {
        let interval = if self.flags & super::RUNS_IN_REALTIME != 0 {
            unscaled
        } else {
            seconds
        };
        if interval == 0. {
            return false;
        }
        self.advance(interval);
        true
    }

    pub(in crate::saved_native_reader) fn advance(&mut self, seconds: f32) {
        if let Some(controller) = self.transform.as_mut() {
            controller.advance()
        }
        self.bind_pose = false;
        let mut steps = Vec::new();
        let mut leaving = Vec::new();
        let mut over = Vec::new();
        let mut stopped = Vec::new();
        for (&priority, track) in &mut self.playback.tracks {
            if track.route.is_some() {
                continue;
            }
            if let Some(sequence) = track.random.as_mut() {
                sequence.advance(seconds, |weight, step| {
                    steps.push((priority, weight, step));
                });
                sequence.publish(&mut self.samples, priority);
                if !sequence.drained() {
                    continue;
                }
                track.random = None;
                self.occupied.remove(&priority);
            }
            // A track tests remaining time before forwarding the interval to
            // its actor. The last evaluation survives as the held pose.
            if let Some((old, seconds)) = track.overlap() {
                if let Some(sample) = self.samples.iter().find(|s| s.priority == priority) {
                    let ticket = track.sacs.take();
                    let fade = fade::Fade::overlapping(old, ticket, *sample, seconds);
                    track.current = None;
                    track.promote(
                        &mut self.samples,
                        &mut self.occupied,
                        priority,
                        &mut self.playback.fired,
                    );
                    track.fades.push(fade);
                }
            }
            let below = self.samples.iter().any(|s| s.priority < priority);
            track.die_away(priority, below);
            if let Some(current) = &mut track.current {
                // A clip no package has shows nothing and has no end.
                let absent = current.duration.is_none() && !track.queue.is_empty();
                if absent || current.expired() {
                    self.playback.finished += current.finish();
                    if let Some(ticket) = &track.sacs {
                        ticket.end.mark();
                    }
                    let ticket = track.sacs.take();
                    if let Some(actor) = track.current.take() {
                        if track.ended.is_none() {
                            let faded = track.out.is_some();
                            track.ended = Some(save::Ended::new(&actor, ticket.as_deref(), faded));
                        }
                        let events = actor.events.as_ref().filter(|events| events.outlasts);
                        track.held = events.map(|events| Arc::clone(&events.clip));
                        actor.stop(&mut self.playback.fired);
                    }
                }
            }
            let emptied = track.emptied();
            // Like the original, a transition runs to its end first.
            if track.current.is_none()
                && track.fades.is_empty()
                && track.promote(
                    &mut self.samples,
                    &mut self.occupied,
                    priority,
                    &mut self.playback.fired,
                )
            {
                stopped.push(priority);
                continue;
            }
            if emptied && below && track.ended.is_none() {
                if let (Some(next), Some(ticket)) = (&track.current, &track.sacs) {
                    let nothing = fade::Fade::nothing(next, priority, ticket);
                    track.fades.extend(nothing);
                }
            }
            if !track.fades.is_empty() {
                let (fired, finished) = (&mut self.playback.fired, &mut self.playback.finished);
                let (fades, steps) = (&mut track.fades, &mut leaving);
                fade::advance(fades, priority, seconds, fired, finished, steps);
                fade::publish(&track.fades, &mut self.samples, priority);
            }
            let Some(actor) = &mut track.current else {
                if emptied && track.queue.is_empty() {
                    over.push(priority);
                }
                continue;
            };
            let Some(end) = actor.duration else {
                // The game lets its driver go on at once.
                actor.tell(track.sacs.as_ref());
                continue;
            };
            let mut way = None;
            let delta = seconds * actor.speed;
            if delta > 0. {
                if let Some(path) = actor.procedural.as_mut() {
                    for (component, d) in self.playback.movement.iter_mut().zip(path.step(delta)) {
                        *component += d;
                    }
                }
                let mirrored = track.sacs.as_ref().is_some_and(|ticket| ticket.mirrored);
                way = actor.travel(delta, end, mirrored);
                actor.seconds += delta;
                actor.fire(&mut self.playback.fired);
                actor.tell(track.sacs.as_ref());
                // Crossing the endpoint sends completion during this update.
                // Landing on it exactly leaves completion for the next one.
                if !actor.next_round(end, &mut self.playback.fired) {
                    self.playback.finished += actor.finish();
                    // Its driver stops waiting, but the save still needs it.
                    let ticket = track.sacs.take();
                    let faded = track.out.is_some();
                    track.ended = Some(save::Ended::new(actor, ticket.as_deref(), faded));
                }
                if let Some(sample) = Arc::make_mut(&mut self.samples)
                    .iter_mut()
                    .find(|s| s.priority == priority)
                {
                    sample.seconds = actor.seconds;
                    if track.fades.is_empty() {
                        let left = actor.left().unwrap_or(0.);
                        let weight = track.out.map_or(1., |out| left / out);
                        sample.weight = weight.clamp(0., 1.);
                    }
                }
            }
            steps.extend(way.map(|way| (priority, 1., way)));
        }
        self.carry(&leaving, &steps);
        for priority in stopped {
            self.stop(priority);
            self.flags |= 0x40;
        }
        self.uncover(&over);
    }

    /// Takes away the last poses of clips that do not hold them, so that the
    /// tracks below show again. What an object without any other track shows
    /// then is not established: there the pose stays until one plays.
    fn uncover(&mut self, over: &[u32]) {
        let others = |sample: &SimSampleV1| !over.contains(&sample.priority);
        if self.samples.iter().any(others) {
            for &priority in over {
                self.stop(priority);
            }
        } else if self.samples.first().is_some_and(|s| s.weight < 1.) {
            // The track below a clip that has died away is gone as well.
            Arc::make_mut(&mut self.samples)[0].weight = 1.;
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::saved_native_reader) use tests::{
    resource as fixture_clip, resource_with_events as fixture_clip_with_events,
    resource_with_table as fixture_clip_with_table,
};
