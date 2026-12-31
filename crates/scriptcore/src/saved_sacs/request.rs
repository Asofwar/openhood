//! Stateful request and animation phases of the SACS driver.

use super::*;
#[cfg(test)]
use oh_formats::save_native::sacs::ClipSource;
use oh_formats::save_native::sacs::{Action, State};
use oh_world::native_objects::NativeTransform;
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

pub(super) mod closing;
mod group;
#[cfg(native_stubs)]
mod snapshot;
#[cfg(native_stubs)]
mod waiting;
#[cfg(native_stubs)]
pub(crate) use waiting::Place;

const CLEAR: u32 = 1;
const INTERRUPT: u32 = 2;
const WAIT_BRIDGE: u32 = 0x20;
const NORMAL: u32 = 0x40;
const DUPLICATE: u32 = 0x80;
const REENTER: u32 = 0x100;
const NO_WAIT: u32 = 0x400;
const INTERRUPT_LOCAL: u32 = 0x800;
const RESET: u32 = 0x6629_5bc8;
/// The control word of an actor that waits for its bridge.
const CONTROL_BRIDGE: u32 = 5;
/// The control word of an actor that waits for the others in a join state.
const CONTROL_GROUP: u32 = 4;
/// The control word of a paused actor.
const CONTROL_PAUSE: u32 = 6;
const GROUP_ACTOR: u32 = 0x4220_7261;

const PUBLIC: u32 = 1;
const LOOP: u32 = 8;
const ONE_SHOT: u32 = 16;
const KEEP_RETURN: u32 = 32;
const SYNC: u32 = 64;
/// The roles gather here before any of them goes on.
const JOIN: u32 = 0x80;
const EXPLICIT: u32 = 0x100;
const CONTROL_ACTIVE_ACTORS: u32 = 1;
/// A graph with this flag holds the last pose of its clips.
const HOLD_POSES: u32 = 8;
/// A clip of this priority holds its pose on an object that has SACS.
const HELD_PRIORITY: u32 = 10_000;
/// Flag of a graph: a clip that carries its owner lets its actor go before
/// its end like any other.
const MOVERS_OVERLAP: u32 = 4;

/// The game lets an actor go these many seconds before the end of its clip:
/// on the way to a requested state, and otherwise.
const SCRIPT_RETURN: f32 = 16. / 30.;
const LOOP_DELAY: f32 = 35. / 30.;
/// An actor in its loop goes on once its track has no more than this to play.
const QUEUE_LIMIT: f32 = 60. / 30.;

/// `Play` and `Stop` nodes: which clip of an entry leads it. Both bits
/// together leave the choice to the other nodes.
const LEAD: u32 = 0x20;
const FOLLOW: u32 = 0x40;

/// A created prop taken back because its role entered a state anew.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EnterRelease {
    pub actor: u32,
    pub object: u64,
    pub state: u32,
}

#[derive(Default)]
pub(crate) struct Frame {
    pub events: Vec<Event>,
    pub changes: Vec<TrackChange>,
    pub retired_props: Vec<u64>,
    /// Created props that entering a state took back; also in `retired_props`.
    pub enter_releases: Vec<EnterRelease>,
    #[cfg(native_stubs)]
    pub changed: BTreeSet<u64>,
    /// Events of the clips the changes stopped or started, each with
    /// the number of `events` that are older.
    pub clip_events: Vec<(usize, ClipEvent)>,
    /// How many of `events` belong to changes that were applied before.
    #[cfg(native_stubs)]
    pub committed: usize,
    pub bridge: Option<(u32, u32)>,
    pub release: Vec<Bridge>,
}

/// The driver that started a clip. A restored driver can have several
/// handles, and closing one of them does not end its clips.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) enum Listener {
    Live(u32),
    Saved(usize),
    /// No driver but the gait of the object that plays the clip.
    Gait,
}

/// An event of a clip whose time has come.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClipEvent {
    /// The object that plays the clip.
    pub object: u64,
    pub action: ClipAction,
}

// Only the mounted world plays clips; plain tests have no player.
#[cfg_attr(not(native_stubs), allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ClipAction {
    Script {
        listener: Listener,
        id: u32,
    },
    Show(bool),
    /// A gait goes on to another clip, and the effects of the last one end.
    NextGait,
    /// Acts on whatever objects hold the roles when the event is carried out.
    Role {
        listener: Listener,
        action: RoleAction,
    },
    Attach {
        child: u64,
        parent: u64,
        link: BoneLink,
    },
    /// Releases an object, or puts it back where it was.
    Detach {
        object: u64,
        back: Option<PreviousLink>,
    },
    Destroy {
        object: u64,
    },
    Sound {
        /// `None` for the object that plays the clip.
        owner: Option<u64>,
        surface: Option<u64>,
        name: Arc<str>,
        clip: oh_dbpf::Tgi,
    },
}

/// Where an effect that a clip starts is kept.
#[cfg_attr(not(native_stubs), allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EffectPlace {
    /// A role of the driver, which has the effect like a prop.
    Role(u32),
    /// A name only this clip knows. The effect ends when nothing holds the
    /// token any more: neither the clip nor an event still to be carried out.
    Clip { name: u32, clip: Arc<()> },
}

/// An event that names roles by their hashes.
#[cfg_attr(not(native_stubs), allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RoleAction {
    Attach {
        child: u32,
        parent: u32,
        link: BoneLink,
    },
    /// With `restore`, the object goes back to the link an attachment kept.
    Detach {
        role: u32,
        restore: bool,
    },
    /// Only a prop of the driver itself.
    Destroy {
        role: u32,
    },
    /// What sounds and on what, each only if its role has an object.
    Sound {
        owner: u32,
        surface: u32,
        name: Arc<str>,
        clip: oh_dbpf::Tgi,
    },
    Effect {
        start: EffectPlace,
        /// `None` for the object that plays the clip.
        target: Option<u32>,
        link: BoneLink,
        name: Arc<str>,
    },
    StopEffect {
        start: EffectPlace,
    },
}

/// How a clip attaches an object to a bone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BoneLink {
    pub bone: u32,
    /// The place of the object relative to the bone, without a parent.
    pub offset: NativeTransform,
    pub occupy: bool,
    /// Keep the link that is replaced for a later release.
    pub keep: bool,
    /// The clip plays mirrored and takes the opposite bone.
    pub mirrored: bool,
}

/// Where a role's object was before a clip attached it: relative to the
/// parent it names, or in the world without one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PreviousLink(pub NativeTransform);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Bridge {
    Live(u32, u32),
    Saved(usize, u32),
}

/// When a clip takes its turn on a track where another one plays.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Turn {
    AtOnce,
    /// After the clips there, unless the last of them yields.
    UnlessYielding,
    /// After the clips there.
    Last,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TrackChange {
    StopAll {
        object: u64,
    },
    Stop {
        object: u64,
        priority: u32,
        turn: Turn,
    },
    /// Takes one clip off its track. Another one there stays.
    StopClip {
        object: u64,
        priority: u32,
        ticket: Arc<ActiveClip>,
    },
    Play {
        object: u64,
        priority: u32,
        clip: Tgi,
        speed: f32,
        turn: Turn,
        ticket: Arc<ActiveClip>,
    },
}

/// The check that stopped an entry or a decision pass. Each variant is one
/// place where OpenHood refuses instead of guessing the original's result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Check {
    /// The state is declared, but its decision graph was not read.
    StateGraph,
    /// A selected reference has no node in the state.
    NodeMissing,
    /// `SNSN` names a state the graph does not declare.
    NextState(u32),
    /// `SoPn` reads a parameter the graph does not declare.
    SelectParameter(u32),
    /// `Rand` has a negative or non-finite weight.
    RandomWeight,
    /// `Rand` has no branch, or its history rejects every draw.
    RandomChoice,
    /// The plan grew past the revisit limit.
    PlanLimit,
    /// `Prop` could not create its object.
    PropCreate { actor: u32, resource: Tgi },
    /// `Play` or `Stop` names a role the graph does not declare.
    Actor { play: bool, actor: u32 },
    /// `Play` has a non-finite speed.
    Speed(u32),
    /// `Play` found no clip; the inner check names the step.
    Clip { actor: u32, check: &'static str },
}

impl std::fmt::Display for Check {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::StateGraph => f.write_str("state.decision_graph_unread"),
            Self::NodeMissing => f.write_str("node.missing"),
            Self::NextState(state) => write!(f, "SNSN.undeclared_state next={state:08X}"),
            Self::SelectParameter(name) => {
                write!(f, "SoPn.undeclared_parameter parameter={name:08X}")
            }
            Self::RandomWeight => f.write_str("Rand.weight"),
            Self::RandomChoice => f.write_str("Rand.no_choice"),
            Self::PlanLimit => f.write_str("plan.revisit_limit"),
            Self::PropCreate { actor, resource } => write!(
                f,
                "Prop.create role={actor:08X} resource={:08X}:{:08X}:{:016X}",
                resource.type_id, resource.group, resource.instance
            ),
            Self::Actor { play, actor } => write!(
                f,
                "{}.undeclared_actor role={actor:08X}",
                if play { "Play" } else { "Stop" }
            ),
            Self::Speed(bits) => write!(f, "Play.speed bits={bits:08X}"),
            Self::Clip { actor, check } => write!(f, "Play.{check} role={actor:08X}"),
        }
    }
}

/// One refused entry or transition with the inputs that led to it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Refusal {
    /// The actor whose state was being entered.
    pub actor: u32,
    /// The object bound to that actor, zero when vacant.
    pub object: u64,
    /// The state the actor stood in.
    pub current: u32,
    /// The state being entered.
    pub state: u32,
    /// The requested destination, zero without one.
    pub target: u32,
    /// Flags of the request that set the destination.
    pub flags: u32,
    /// The decision node that failed, when one was reached.
    pub node: Option<u32>,
    pub check: Check,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "actor={:08X} object={:016X} current={:08X} state={:08X} target={:08X} flags={:08X} node=",
            self.actor, self.object, self.current, self.state, self.target, self.flags
        )?;
        match self.node {
            Some(node) => write!(f, "{node:08X}")?,
            None => f.write_str("none")?,
        }
        write!(f, " check={}", self.check)
    }
}

/// A failed decision step: the node reached, if any, and its check.
type Step = (Option<u32>, Check);

#[derive(Clone, Copy, Debug)]
struct Request {
    state: u32,
    flags: u32,
}

/// What a pass through the nodes of a state chose.
struct Decision {
    next: Option<u32>,
    /// A clip took the place of whatever the entering actor waited for.
    waits_for_clip: bool,
    /// The clips whose end the entering actor waits for.
    held: Vec<std::sync::Weak<ActiveClip>>,
}

/// Mutable state for one actor. A saved actor may already be in the
/// middle of a path, or be coming back to a looping state.
#[derive(Default)]
pub(super) struct Playback {
    current: u32,
    last_played: u32,
    loop_state: u32,
    pending: u32,
    destination: Option<Request>,
    returning: u32,
    queue: VecDeque<Request>,
    control: u32,
    playing: bool,
    /// A clip that no longer holds the actor, which waits for a bridge, but
    /// whose end is still to be reported.
    watched: bool,
    tracks: BTreeMap<(u64, u32), std::sync::Weak<ActiveClip>>,
    /// Clips that play on while a later one among `tracks` waits behind them.
    older: Vec<closing::ClipRecord>,
    /// The clips among `tracks`, ended ones included, whose end also ends a
    /// bridge wait: the leading one and those on the role itself.
    holders: BTreeMap<(u64, u32), ClipEnd>,
    /// Tracks the actor started but does not wait for.
    loose: BTreeSet<(u64, u32)>,
    callbacks: Vec<(u32, Bridge)>,
    dirty: bool,
    /// The present request waits for clips and has not been completed.
    asked: bool,
}

/// The actors of a save by an older OpenHood build that waited for a bridge.
/// It kept only the flag of the wait. Nobody would set them in motion again.
pub(super) fn unscheduled(
    saved: &oh_formats::save_native::sacs::Driver,
    graph: &GraphDefinitions,
) -> BTreeMap<u32, Playback> {
    saved
        .actors
        .iter()
        .filter(|a| a.control == 0 && a.flags & WAIT_BRIDGE != 0 && a.states[3] != 0)
        .map(|a| {
            let playback = Playback {
                dirty: true,
                ..Playback::from_saved(saved, a, graph)
            };
            (a.name, playback)
        })
        .collect()
}

/// Whether an older OpenHood build wrote the actor. Those had the state entered
/// next and the target in each other's place.
///
/// The state entered next follows the current one. Where only one of the two
/// words is set, the flags and the queue help: OpenHood writes neither without
/// a target. A role that is led has a target and enters nothing by itself. The
/// game may leave flags behind, so they alone prove nothing for other roles.
fn older_order(
    saved: &oh_formats::save_native::sacs::Driver,
    actor: &oh_formats::save_native::sacs::Actor,
    graph: &GraphDefinitions,
) -> bool {
    let [current, _, _, pending, returning, target] = actor.states;
    if current == 0 {
        // The first entry always stands in the word of the state entered next.
        // A target beside it is also the state to return to, unless its flags
        // forbid that.
        let returns = |state| {
            let state = graph.transitions.get(&state);
            state.is_some_and(|state| state.flags & (ONE_SHOT | KEEP_RETURN) == 0)
        };
        return target != 0 && (pending == 0 || returning == pending && returns(target));
    }
    let Some(state) = graph.transitions.get(&current) else {
        return false;
    };
    let follows = |next| state.successors.contains(&next);
    let queued = !actor.queued_states.is_empty();
    let led = saved.selected_actor != 0 && saved.selected_actor != actor.name;
    match (pending, target) {
        (0, _) => actor.flags == 0 && !queued && follows(target),
        (_, 0) if led => queued || actor.flags != 0,
        (_, _) if pending == current => false,
        (_, 0) => queued || actor.flags != 0 && !follows(pending),
        _ => !follows(pending) && follows(target),
    }
}

impl Playback {
    /// Whether the pending `state` belongs to a further round of the loop the
    /// actor stands in, with no other target.
    fn stands_in_loop(&self, state: &State) -> bool {
        self.loop_state != 0
            && (self.pending == self.loop_state || state.flags & LOOP == 0)
            && self
                .destination
                .map_or(true, |r| r.state == self.loop_state)
    }

    fn waits_for_bridge(&self) -> bool {
        self.destination.is_some_and(|r| r.flags & WAIT_BRIDGE != 0)
    }

    /// The end of a clip is still to be reported or can end a bridge wait.
    fn watches(&self) -> bool {
        self.watched || self.waits_for_bridge() && !self.tracks.is_empty()
    }

    /// Whether a clip still plays whose end the actor hears.
    fn hears_live_clip(&self) -> bool {
        self.tracks.iter().any(|(key, clip)| {
            clip.strong_count() != 0
                && (!self.loose.contains(key) || self.holders.contains_key(key))
        })
    }

    /// Whether the clips the actor waits for play only their last moments,
    /// which hold nobody. All others have to be near their end by then too.
    fn is_let_go(&self, graph: &GraphDefinitions) -> bool {
        let early = if self.asked {
            SCRIPT_RETURN
        } else {
            LOOP_DELAY
        };
        let live = |clip: &std::sync::Weak<ActiveClip>| clip.upgrade();
        let mut others = self.older.iter().filter_map(|(_, clip)| live(clip));
        others.all(|clip| clip.end.left() <= LOOP_DELAY)
            && self.tracks.iter().all(|(key, clip)| {
                let Some(clip) = live(clip) else {
                    return true;
                };
                let left = clip.end.left();
                if self.loose.contains(key) && !self.holders.contains_key(key) {
                    return left <= LOOP_DELAY;
                }
                let whole = clip.moves_owner.get().is_some() && graph.flags & MOVERS_OVERLAP == 0;
                left < if whole { 0. } else { early }
            })
    }

    /// Whether the end of the clips lets the request go on without its bridge,
    /// once none of them plays.
    fn end_frees(&self) -> bool {
        // A restored actor has no clip of this session; it counts as ended.
        let ended = self.tracks.is_empty() || self.holders.values().any(ClipEnd::reached);
        ended && self.destination.is_some_and(|r| r.flags & NORMAL != 0)
    }

    fn from_saved(
        saved: &oh_formats::save_native::sacs::Driver,
        actor: &oh_formats::save_native::sacs::Actor,
        graph: &GraphDefinitions,
    ) -> Self {
        let [current, last_played, loop_state, mut pending, returning, mut target] = actor.states;
        if older_order(saved, actor, graph) {
            std::mem::swap(&mut pending, &mut target);
        }
        // The answer to a bridge, and a clip that replaces the wait, change
        // only the control word. A flag left behind waits for nothing.
        let waits = actor.control == CONTROL_BRIDGE;
        let stale = if waits { 0 } else { WAIT_BRIDGE };
        Self {
            current,
            last_played,
            loop_state,
            pending,
            destination: (target != 0).then_some(Request {
                state: target,
                flags: actor.flags & !stale,
            }),
            returning,
            queue: actor
                .queued_states
                .iter()
                .map(|&(state, flags)| Request { state, flags })
                .collect(),
            // Here the flag of the destination carries the wait.
            control: if waits { 0 } else { actor.control },
            playing: matches!(actor.control, 1..=3 | 7),
            asked: target != 0 && actor.flags & NORMAL != 0,
            callbacks: actor
                .operations
                .iter()
                .filter_map(|op| {
                    Some((
                        op.state,
                        Bridge::Saved(usize::try_from(op.driver).ok()?, op.value),
                    ))
                })
                .collect(),
            ..Self::default()
        }
    }

    /// Keeps the bridge of a request until the actor reaches `state`.
    fn remember_bridge(&mut self, state: u32, out: &Frame) {
        if let Some((handle, name)) = out.bridge {
            self.callbacks.push((state, Bridge::Live(handle, name)));
        }
    }

    fn forget_ended_tracks(&mut self) {
        self.tracks.retain(|_, track| track.strong_count() != 0);
        self.older.retain(|(_, clip)| clip.strong_count() != 0);
        self.loose.retain(|key| self.tracks.contains_key(key));
    }

    fn forget_stopped_holders(&mut self) {
        self.holders.retain(|key, _| self.tracks.contains_key(key));
    }

    /// Whether one of the remembered tracks is a clip the actor waits for.
    fn has_held_track(&self) -> bool {
        self.tracks.keys().any(|key| !self.loose.contains(key))
    }

    pub(super) fn into_bridges(self) -> impl Iterator<Item = Bridge> {
        self.callbacks.into_iter().map(|(_, bridge)| bridge)
    }
}

impl SavedDriver {
    pub(super) fn owes_bridges(&self, actor: u32) -> bool {
        match self.actors.get(&actor) {
            Some(playback) => !playback.callbacks.is_empty(),
            None => !self.playback(actor).callbacks.is_empty(),
        }
    }

    /// The actor is in a state or on the way into its first one.
    pub(super) fn stands(&self, actor: u32) -> bool {
        let stands = |p: &Playback| p.current != 0 || p.pending != 0;
        match self.actors.get(&actor) {
            Some(playback) => stands(playback),
            None => stands(&self.playback(actor)),
        }
    }

    fn playback(&self, actor: u32) -> Playback {
        match &self.source {
            DriverSource::Saved(saved) => saved
                .actors
                .iter()
                .find(|a| a.name == actor)
                .map(|a| Playback::from_saved(saved, a, &self.graph))
                .unwrap_or_default(),
            DriverSource::Runtime {
                active, pending, ..
            } => {
                let state = |entry: Option<Entry>| {
                    entry.filter(|e| e.actor == actor).map_or(0, |e| e.state)
                };
                Playback {
                    current: state(*active),
                    pending: state(*pending),
                    returning: state(*active),
                    ..Playback::default()
                }
            }
        }
    }

    pub(super) fn take_playback(&mut self, actor: u32) -> Playback {
        self.actors
            .remove(&actor)
            .unwrap_or_else(|| self.playback(actor))
    }

    fn actor_id(&self, actor: u32) -> u32 {
        if self.selected_actor != 0 {
            GROUP_ACTOR
        } else {
            actor
        }
    }

    /// A current state or a requested destination protects the actor's own
    /// playback. A pending edge alone does not give the actor control.
    fn can_control(&self, owner: u32, actor: u32) -> bool {
        if actor == owner
            || self.graph.flags & CONTROL_ACTIVE_ACTORS != 0
            || self.selected_actor != 0
        {
            return true;
        }
        if let Some(playback) = self.actors.get(&actor) {
            return playback.current == 0 && playback.destination.is_none();
        }
        match &self.source {
            DriverSource::Saved(saved) => !saved
                .actors
                .iter()
                .any(|a| a.name == actor && (a.states[0] != 0 || a.states[5] != 0)),
            DriverSource::Runtime { active, .. } => !active.is_some_and(|e| e.actor == actor),
        }
    }

    /// The graph declaration is shared and independent of driver and node overrides.
    pub(crate) fn default_priority(&self) -> u32 {
        self.graph.priority
    }

    fn animation_priority(&self, flags: u32, node: u32) -> u32 {
        if flags & 4 != 0 {
            return node;
        }
        let priority = match &self.source {
            DriverSource::Saved(saved) => saved.priority.unwrap_or(DEFAULT_PRIORITY),
            DriverSource::Runtime { _priority, .. } => *_priority,
        };
        if priority == DEFAULT_PRIORITY {
            self.default_priority()
        } else {
            priority as u32
        }
    }

    /// Keep walker creation order, independent of hash order. A wildcard
    /// pause returns on the first refusal, without rolling earlier roles back.
    pub(super) fn remember_walker(&mut self, actor: u32) {
        if !self.walkers.contains(&actor) {
            self.walkers.push(actor);
        }
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn can_pause(&self, actor: u32) -> bool {
        actor == 0 || self.walkers.contains(&actor)
    }

    #[cfg(any(native_stubs, test))]
    fn change_pause(&mut self, name: u32, pause: bool) -> bool {
        let mut p = self.take_playback(name);
        let accepted = !pause || p.control != 4;
        if pause && accepted {
            p.control = 6;
            // Release the graph's link to the executing node. This is not
            // an Animation.Stop: the controller still owns its current pose.
            p.last_played = 0;
            p.tracks.clear();
            p.older.clear();
            p.holders.clear();
            p.loose.clear();
            p.playing = false;
            p.watched = false;
            // The pause takes the place of a bridge wait for good.
            if let Some(request) = &mut p.destination {
                request.flags &= !WAIT_BRIDGE;
            }
        } else if !pause && p.control == 6 {
            p.control = 0;
            // A saved suspended actor can already be between two graph edges.
            p.dirty |= (p.pending != 0 && self.pending_entry() != Some(name)
                || p.destination.is_some())
                && !p.waits_for_bridge();
        }
        self.actors.insert(name, p);
        accepted
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn set_paused(&mut self, name: u32, pause: bool) -> bool {
        if name != 0 {
            if !self.has_actor(name) {
                return false;
            }
            self.remember_walker(name);
            return self.change_pause(name, pause);
        }
        for index in 0..self.walkers.len() {
            if !self.change_pause(self.walkers[index], pause) {
                return false;
            }
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn suspended(&self) -> bool {
        self.actors.values().any(|p| p.control == 6)
    }

    pub(crate) fn pending_entry(&self) -> Option<u32> {
        match &self.source {
            DriverSource::Runtime { pending, .. } => pending.map(|entry| entry.actor),
            DriverSource::Saved(_) => None,
        }
    }

    pub(crate) fn entry_suspended(&self) -> bool {
        self.pending_entry()
            .and_then(|actor| self.actors.get(&actor))
            .is_some_and(|p| p.control == 6)
    }

    pub(crate) fn needs_update(&self) -> bool {
        self.moves()
            || self
                .actors
                .values()
                .any(|p| (p.watches() || p.dirty && p.playing) && p.control != CONTROL_PAUSE)
    }

    /// An actor has work besides reporting the end of an old clip.
    fn moves(&self) -> bool {
        self.actors.iter().any(|(&name, p)| self.may_step(name, p))
    }

    pub(crate) fn ready(&self) -> bool {
        self.actors.iter().any(|(&name, p)| {
            self.may_step(name, p)
                && (!p.playing
                    || p.destination
                        .is_some_and(|r| r.flags & (INTERRUPT | NO_WAIT) != 0))
        })
    }

    pub(crate) fn resume_bridge(&mut self, actor: u32) -> bool {
        if !self.has_actor(actor) {
            return false;
        }
        let mut p = self.take_playback(actor);
        if let Some(request) = p
            .destination
            .as_mut()
            .filter(|r| r.flags & WAIT_BRIDGE != 0)
        {
            request.flags &= !WAIT_BRIDGE;
            p.dirty = true;
        } else if let Some(request) = p.queue.iter_mut().find(|r| r.flags & WAIT_BRIDGE != 0) {
            request.flags &= !WAIT_BRIDGE;
        }
        let scheduled = p.dirty;
        self.actors.insert(actor, p);
        // The answer can also let the leader of a group go on.
        scheduled || self.leader().is_some() && self.moves()
    }

    fn start(
        &mut self,
        actor: u32,
        playback: &mut Playback,
        mut request: Request,
        out: &mut Frame,
    ) {
        if playback.control == CONTROL_GROUP {
            request.flags &= !WAIT_BRIDGE;
        }
        playback.destination = Some(request);
        playback.asked = request.flags & NORMAL != 0;
        playback.dirty = request.flags & WAIT_BRIDGE == 0;
        // The original keeps one word for what an actor waits for: the bridge
        // replaces the clip, which plays on and ends the wait at its end.
        if !playback.dirty && playback.playing {
            playback.playing = false;
            playback.watched = true;
        } else if !playback.dirty && !playback.watched {
            // A clip whose end has come is not part of this wait, even if its
            // last moments still play.
            playback.forget_ended_tracks();
            playback.forget_stopped_holders();
            playback.holders.retain(|_, end| !end.reached());
        }
        if playback.queue.is_empty() {
            self.emit(&mut out.events, 10, actor);
            self.emit(&mut out.events, 10, request.state);
        }
        let flags = self
            .graph
            .transitions
            .get(&request.state)
            .map_or(0, |s| s.flags);
        if flags & ONE_SHOT != 0 {
            self.emit(&mut out.events, 8, request.state);
        } else if flags & KEEP_RETURN == 0 {
            playback.returning = request.state;
        }
    }

    /// Hands a queued initial entry over to the full pass through the graph,
    /// with the playback a direct entry leaves.
    pub(crate) fn promote_entry(&mut self) {
        let DriverSource::Runtime { pending, .. } = &mut self.source else {
            return;
        };
        let Some(Entry { actor, state, .. }) = pending.take() else {
            return;
        };
        let playback = Playback {
            pending: state,
            returning: state,
            destination: Some(Request {
                state,
                flags: NORMAL,
            }),
            control: self.actors.get(&actor).map_or(0, |p| p.control),
            dirty: true,
            ..Playback::default()
        };
        self.actors.insert(actor, playback);
    }

    pub(super) fn select_entry_actor(&mut self, actor: u32, flags: u32) {
        self.remember_walker(actor);
        if flags & SYNC == 0 {
            self.selected_actor = 0;
        } else if self.selected_actor == 0 {
            self.selected_actor = actor;
        }
    }

    /// Reset only the entering actor. Other restored actors and graph
    /// parameter overrides retain their live state.
    pub(crate) fn enter(&mut self, actor: u32, state: u32, out: &mut Frame) -> Result<(), Refusal> {
        if !self.graph.states.contains(&state) {
            if self.has_actor(actor) {
                self.emit(&mut out.events, 1, (-3_i32) as u32);
            }
            return Ok(());
        }
        let Some(definition) = self.graph.transitions.get(&state) else {
            return Err(Refusal {
                actor,
                object: self.bindings.get(&actor).copied().unwrap_or_default(),
                current: 0,
                state,
                target: state,
                flags: NORMAL,
                node: None,
                check: Check::StateGraph,
            });
        };
        if !self.has_actor(actor) {
            for name in self.graph.actors.clone() {
                self.enter(name, state, out)?;
            }
            return Ok(());
        }
        let flags = definition.flags;
        self.clear_walker(actor, out);
        self.promote_entry();
        self.select_entry_actor(actor, flags);
        if let Some(object) = self.release_created(actor) {
            out.retired_props.push(object);
            out.enter_releases.push(EnterRelease {
                actor,
                object,
                state,
            });
        }
        let mut playback = Playback {
            pending: state,
            returning: state,
            ..Playback::default()
        };
        self.start(
            actor,
            &mut playback,
            Request {
                state,
                flags: NORMAL,
            },
            out,
        );
        self.actors.insert(actor, playback);
        Ok(())
    }

    pub(crate) fn request(&mut self, actor: u32, state: u32, flags: u32, out: &mut Frame) -> i32 {
        if state == RESET {
            out.retired_props.extend(self.take_props());
            for object in self.bindings.values().copied().filter(|&guid| guid != 0) {
                out.changes.push(TrackChange::StopAll { object });
            }
            for name in self.graph.actors.clone() {
                self.clear_walker(name, out);
                self.actors.insert(name, Playback::default());
            }
            return 0;
        }
        self.promote_entry();
        if actor == 0 {
            if self.selected_actor != 0 {
                return self.request(self.selected_actor, state, flags, out);
            }
            let mut result = 0;
            for actor in self.graph.actors.clone() {
                if self.stands(actor) {
                    let code = self.request(actor, state, flags, out);
                    if code != 0 {
                        result = code;
                    }
                }
            }
            return result;
        }
        if !self.has_actor(actor) {
            return -5;
        }
        if self.leader().is_some() {
            let returns = state == 0;
            let target = if returns {
                self.actors.get(&actor).map_or(0, |p| p.returning)
            } else {
                state
            };
            let recipient = self.recipient(actor, target);
            if recipient != actor {
                if returns {
                    self.emit(&mut out.events, 9, target);
                }
                return self.request(recipient, target, flags, out);
            }
        }
        let mut playback = self.take_playback(actor);
        self.remember_walker(actor);
        let result = self.enqueue(actor, &mut playback, state, flags, out);
        self.actors.insert(actor, playback);
        result
    }

    fn enqueue(
        &mut self,
        actor: u32,
        playback: &mut Playback,
        mut state: u32,
        mut flags: u32,
        out: &mut Frame,
    ) -> i32 {
        if state == 0 {
            state = playback.returning;
            if state == 0 {
                return -3;
            }
            self.emit(&mut out.events, 9, state);
        } else if playback.current == 0 && playback.pending == 0 {
            return -1;
        }
        if !self.graph.states.contains(&state) {
            return -3;
        }
        let lead = self.leader().filter(|&leader| leader != actor);
        let loop_state = lead
            .and_then(|leader| self.actors.get(&leader))
            .map_or(playback.loop_state, |leader| leader.loop_state);
        if playback.destination.is_none() && loop_state == state
            || flags & DUPLICATE == 0 && playback.destination.is_some_and(|r| r.state == state)
        {
            playback.remember_bridge(state, out);
            return 0;
        }
        let priority = flags as i32 / 0x1000;
        if priority != 0 {
            match &mut self.source {
                DriverSource::Saved(saved) => saved.priority = Some(priority),
                DriverSource::Runtime { _priority, .. } => *_priority = priority,
            }
        }
        let (from, direct) = self.start_of_path(playback, loop_state, flags & CLEAR != 0);
        // Only the leader of a group chooses a step.
        let direct = direct && lead.is_none();
        if from == state && flags & REENTER == 0 {
            playback.remember_bridge(state, out);
            Self::notify_bridge(playback, state, false, out);
            self.emit(&mut out.events, 3, state);
            self.emit(&mut out.events, 5, actor);
            return 0;
        }
        let Some(edge) = next_edge(&self.graph, from, state, Way::ToTarget) else {
            // The original drops such a request without any answer too.
            self.trace_no_path(actor, from, state);
            return 0;
        };
        playback.remember_bridge(state, out);
        if flags & INTERRUPT_LOCAL != 0 {
            flags &= !INTERRUPT_LOCAL;
            if playback.playing {
                flags |= INTERRUPT;
            }
        }
        if flags & CLEAR != 0 {
            playback.queue.clear();
            playback.destination = None;
        }
        let request = Request { state, flags };
        if playback.destination.is_some() {
            playback.queue.push_back(request);
            playback.dirty = playback
                .destination
                .is_some_and(|r| r.flags & WAIT_BRIDGE == 0);
        } else {
            self.start(actor, playback, request, out);
            if direct {
                playback.pending = edge;
                if playback.current == playback.loop_state {
                    playback.loop_state = 0;
                }
            }
        }
        0
    }

    /// The state the path of a new request begins in, and whether the actor
    /// stands there and can take the first step at once. A request behind
    /// others begins where they end. One made inside the round of an
    /// explicit loop begins in the loop state, where the actor returns first.
    fn start_of_path(&self, p: &Playback, loop_state: u32, clear: bool) -> (u32, bool) {
        let last = p.queue.back().copied().or(p.destination);
        if let Some(last) = last.filter(|_| !clear) {
            return (last.state, false);
        }
        if p.current == 0 {
            return (p.pending, false);
        }
        let explicit = |state: &State| state.flags & EXPLICIT != 0;
        if loop_state != p.current
            && self
                .graph
                .transitions
                .get(&loop_state)
                .is_some_and(explicit)
        {
            return (loop_state, false);
        }
        (p.current, true)
    }

    fn trace_no_path(&self, actor: u32, from: u32, target: u32) {
        #[cfg(native_stubs)]
        if crate::saved_native_reader::sacs::query_trace() {
            let graph = self.definition().0;
            eprintln!(
                "SACS_NO_PATH graph={:08X}:{:08X}:{:016X} actor={actor:08X} from={from:08X} target={target:08X}",
                graph.type_id, graph.group, graph.instance
            );
        }
        #[cfg(not(native_stubs))]
        let _ = (actor, from, target);
    }
}

/// The next state towards the target of an actor or, inside the round of a
/// loop, back to the loop.
fn next_on_the_way(p: &Playback, graph: &GraphDefinitions) -> Option<u32> {
    match p.destination {
        Some(request) if p.loop_state == 0 || p.loop_state == p.current => {
            next_edge(graph, p.current, request.state, Way::ToTarget)
        }
        _ if p.loop_state != 0 => next_edge(graph, p.current, p.loop_state, Way::ToLoop),
        _ => None,
    }
}

/// What an actor looks for a path to.
#[derive(Clone, Copy)]
enum Way {
    /// A requested state.
    ToTarget,
    /// A requested state, from inside the round of this loop and without
    /// another visit to it.
    OutOf(u32),
    /// Its loop state, to begin the next round.
    ToLoop,
}

/// The first step of the path from `from` to `target`. The last state of a
/// path may have any flags, and a state may lead to itself.
///
/// A path to a target crosses no state that is both public and explicit, and
/// one that crosses no public state at all wins over the rest. The way back
/// into a loop crosses neither public nor explicit states.
///
/// A loop state without any path leads to itself: its clip plays again.
///
/// Of the paths left the original takes a random one, or with the request
/// flag 4 a random one of the shortest. Here it is always the first shortest
/// in the order of the graph, so that flag changes nothing.
fn next_edge(graph: &GraphDefinitions, from: u32, target: u32, way: Way) -> Option<u32> {
    let avoid = match way {
        Way::OutOf(home) => home,
        Way::ToTarget | Way::ToLoop => 0,
    };
    let path = |barred: fn(u32) -> bool| path_step(graph, from, target, avoid, barred);
    let step = match way {
        Way::ToTarget | Way::OutOf(_) => path(|flags| flags & PUBLIC != 0)
            .or_else(|| path(|flags| flags & PUBLIC != 0 && flags & EXPLICIT != 0)),
        Way::ToLoop => path(|flags| flags & (PUBLIC | EXPLICIT) != 0),
    };
    step.or_else(|| {
        let state = graph.transitions.get(&from)?;
        (state.flags & LOOP != 0).then_some(from)
    })
}

/// The first step of the shortest path that crosses neither the state
/// `avoid` nor one with barred flags.
fn path_step(
    graph: &GraphDefinitions,
    from: u32,
    target: u32,
    avoid: u32,
    barred: impl Fn(u32) -> bool,
) -> Option<u32> {
    let mut queue = VecDeque::from([(from, 0)]);
    let mut seen = BTreeSet::from([from]);
    while let Some((at, first)) = queue.pop_front() {
        let Some(state) = graph.transitions.get(&at) else {
            continue;
        };
        for &next in &state.successors {
            let step = if first == 0 { next } else { first };
            if next == target {
                return Some(step);
            }
            if next != avoid
                && seen.insert(next)
                && graph
                    .transitions
                    .get(&next)
                    .is_some_and(|state| !barred(state.flags))
            {
                queue.push_back((next, step));
            }
        }
    }
    None
}

/// The last branches a role took at one `Rand` node, newest first.
pub(super) type RecentBranches = [u8; 4];

/// The original fills an unused history with this index.
const NO_BRANCHES: RecentBranches = [0x7f; 4];

/// Draws a weighted branch and records it. Weights count from the last
/// branch down, and the first one takes whatever is left.
///
/// Bit zero of `flags` leaves the branch taken last out of the draw. With or
/// without it a branch below a fifth of the total weight is drawn again
/// while it is among the latest one to four choices: the rarer, the longer.
fn random_branch(
    flags: u32,
    choices: &[(u32, Vec<u32>)],
    recent: &mut RecentBranches,
    random: &mut impl FnMut() -> f64,
) -> Result<usize, Check> {
    // The original draws until a branch fits. The bound only ends a draw
    // that no branch can satisfy, or a constant source of numbers.
    const MAX_DRAWS: usize = 1 << 12;
    let weight = |index: usize| f32::from_bits(choices[index].0);
    let last = choices.len().checked_sub(1).ok_or(Check::RandomChoice)?;
    let total = (0..=last)
        .map(weight)
        .try_fold(0f32, |sum, w| (w.is_finite() && w >= 0.).then_some(sum + w))
        .ok_or(Check::RandomWeight)?;
    let skipped = (flags & 1 != 0).then_some(usize::from(recent[0]));
    let range = total - skipped.filter(|&i| i <= last).map_or(0., weight);
    for _ in 0..MAX_DRAWS {
        let mut value = (random() * f64::from(range)) as f32;
        let mut branch = last;
        while branch != 0 {
            if skipped != Some(branch) {
                value -= weight(branch);
                if value <= 0. {
                    break;
                }
            }
            branch -= 1;
        }
        let share = weight(branch) / total;
        let mut depth = [0.2, 0.15, 0.1, 0.05]
            .iter()
            .filter(|&&limit| share < limit)
            .count();
        if skipped.is_some() {
            depth = depth.min(last);
        }
        if !recent[..depth].iter().any(|&b| usize::from(b) == branch) {
            recent.rotate_right(1);
            recent[0] = branch as u8;
            return Ok(branch);
        }
    }
    Err(Check::RandomChoice)
}

impl SavedDriver {
    fn notify_bridge(p: &mut Playback, current: u32, one_shot: bool, out: &mut Frame) {
        p.callbacks.retain_mut(|(target, bridge)| {
            if current != *target {
                return true;
            }
            if one_shot && p.returning != 0 {
                *target = p.returning;
                return true;
            }
            out.release.push(*bridge);
            false
        });
    }

    #[cfg(test)]
    pub(crate) fn advance(
        &mut self,
        out: &mut Frame,
        is_live: impl Fn(u64) -> bool,
        random: impl FnMut() -> f64,
    ) -> bool {
        self.advance_in(out, &mut (is_live, random)).is_ok()
    }

    /// Repeats the update while the driver asks for another one at once.
    /// Work left after ten updates stays for the next frame.
    ///
    /// The update that follows an arrival in a looping state advances
    /// nobody. In the frame pass it puts the driver back for the next
    /// frame, so a script answers the arrival before the state's own
    /// continuation runs. A `direct` pass, made inside a native call,
    /// spends that update and goes on.
    pub(crate) fn run_pass(
        &mut self,
        out: &mut Frame,
        scene: &mut dyn props::Scene,
        direct: bool,
    ) -> Result<(), Vec<Refusal>> {
        let mut updates = 0;
        while updates < 10 {
            updates += 1;
            let advanced = self.advance_in(out, scene);
            let settled = std::mem::take(&mut self.loop_settled);
            advanced?;
            if settled {
                if !direct {
                    break;
                }
                updates += 1;
            }
            if !self.ready() {
                break;
            }
        }
        Ok(())
    }

    /// A pass consumes one pending state per actor. A decision can nominate
    /// the next state but must not recursively enter it on the same pass.
    ///
    /// Every dirty actor still gets its pass when another one is refused;
    /// the error lists each refusal in actor order.
    pub(crate) fn advance_in(
        &mut self,
        out: &mut Frame,
        scene: &mut dyn props::Scene,
    ) -> Result<(), Vec<Refusal>> {
        let mut refusals = Vec::new();
        // The leader of a group goes first, the others in creation order.
        let mut order = self.roles();
        if let Some(leader) = self.leader() {
            order.sort_by_key(|&name| name != leader);
        }
        // Keep every other actor visible to decisions, even if it runs later.
        for actor in order {
            let due = |p: &Playback| (p.dirty || p.watches()) && p.control != CONTROL_PAUSE;
            if !self.actors.get(&actor).is_some_and(due) {
                continue;
            }
            let mut playback = self.take_playback(actor);
            self.watch_clip(actor, &mut playback, out);
            // In a group only the leader steps, also when the group has
            // formed during this very update.
            if !playback.dirty
                || playback.blocked()
                || self.leader().is_some_and(|leader| leader != actor)
            {
                self.end_clip_in_group(actor, &mut playback, out);
                self.actors.insert(actor, playback);
                continue;
            }
            let led = self.selected_actor == actor;
            let target = playback.destination.map(|r| r.state);
            let (current, entering) = (playback.current, playback.pending);
            if let Err((node, check)) = self.advance_actor(actor, &mut playback, out, scene) {
                playback.dirty = false;
                refusals.push(Refusal {
                    actor,
                    object: self.bindings.get(&actor).copied().unwrap_or_default(),
                    current,
                    state: if entering != 0 {
                        entering
                    } else {
                        playback.pending
                    },
                    target: playback.destination.map_or(0, |r| r.state),
                    flags: playback.destination.map_or(NORMAL, |r| r.flags),
                    node,
                    check,
                });
            }
            // The leader's target counts for the others only in a shared state
            // and only if they were a group before this step.
            let reached = target.filter(|&target| {
                led && self.is_shared(target)
                    && playback.current == target
                    && (current != target || playback.destination.map(|r| r.state) != Some(target))
            });
            self.actors.insert(actor, playback);
            // Also in the step that has just formed the group: the others take
            // over the return state now, since the next step can end the group.
            if self.selected_actor == actor {
                self.follow_leader(actor, reached, out);
            }
        }
        if refusals.is_empty() {
            Ok(())
        } else {
            Err(refusals)
        }
    }

    fn advance_actor(
        &mut self,
        actor: u32,
        p: &mut Playback,
        out: &mut Frame,
        scene: &mut dyn props::Scene,
    ) -> Result<(), Step> {
        let flags = p.destination.map_or(NORMAL, |r| r.flags);
        let graph = Arc::clone(&self.graph);
        if p.playing && p.has_held_track() {
            p.forget_ended_tracks();
            if !p.has_held_track() {
                p.forget_stopped_holders();
                self.finish_wait(actor, p, &graph, out);
            } else if p.is_let_go(&graph) {
                // A loop must not queue its rounds faster than they play.
                let loops = p.loop_state != 0 && p.destination.is_none();
                let object = self.bindings.get(&actor).copied().unwrap_or(0);
                let priority = self.animation_priority(0, 0);
                if !(loops && scene.rest(object, priority) > QUEUE_LIMIT) {
                    self.finish_wait(actor, p, &graph, out);
                }
            }
        } else if p.playing {
            // A restored actor can carry the playing word without any clip
            // of this session behind it. Nothing remains to wait for: it
            // completes like a finished clip, or an interrupt just ends it.
            self.trace_wait("SACS_RESTORED_WAIT", actor, p);
            if flags & (INTERRUPT | NO_WAIT) == 0 {
                self.finish_wait(actor, p, &graph, out);
            } else {
                p.playing = false;
            }
        }
        if p.playing && flags & (INTERRUPT | NO_WAIT) == 0 {
            self.emit(&mut out.events, 4, self.actor_id(actor));
            self.emit(&mut out.events, 4, p.current);
            return Ok(());
        }
        if self.group_stays(actor, p) {
            return Ok(());
        }
        if p.pending == 0 {
            Self::settle_loop(p, &graph);
            p.pending = next_on_the_way(p, &graph).unwrap_or(0);
        }
        if p.pending == 0 {
            p.dirty = false;
            if let Some(request) = p.destination.take() {
                // No path leads there: the next target takes its place.
                self.trace_no_path(actor, p.current, request.state);
                if let Some(&request) = p.queue.front() {
                    self.start(actor, p, request, out);
                    p.queue.pop_front();
                }
            }
            if p.destination.is_none() && p.loop_state == 0 {
                self.emit(&mut out.events, 11, self.actor_id(actor));
                self.emit(&mut out.events, 11, p.current);
            }
            return Ok(());
        }
        let Some(state) = graph.transitions.get(&p.pending) else {
            self.emit(&mut out.events, 1, (-7_i32) as u32);
            return Err((None, Check::StateGraph));
        };
        // A join state plays only for the roles that wait in it. The last one
        // to arrive goes on at once.
        let joins = state.flags & JOIN != 0;
        let gathered = joins && self.completes_gathering(actor, p.pending);
        if !joins && state.flags & SYNC == 0 {
            self.selected_actor = 0;
        }
        self.standing = p.stands_in_loop(state);
        if flags & INTERRUPT != 0 {
            let leads = self.selected_actor != 0;
            let group = self.walkers.iter().copied().filter(|_| leads);
            let group: Vec<_> = group.filter(|&role| self.stands(role)).collect();
            self.interrupted.extend(group.into_iter().chain([actor]));
        }
        let mut changes = Vec::new();
        let Decision {
            next,
            waits_for_clip,
            held,
        } = if gathered {
            Decision {
                next: None,
                waits_for_clip: false,
                held: Vec::new(),
            }
        } else {
            match self.decide_in(actor, state, &mut changes, scene) {
                Ok(decision) => decision,
                Err(step) => {
                    self.emit(&mut out.events, 1, (-7_i32) as u32);
                    return Err(step);
                }
            }
        };
        let tracks = &p.tracks;
        p.holders
            .retain(|key, _| tracks.get(key).is_some_and(|t| t.strong_count() != 0));
        let left = std::mem::replace(&mut p.current, std::mem::take(&mut p.pending));
        // A state that follows itself is no arrival, so its bridges wait on.
        if left != p.current {
            Self::notify_bridge(p, p.current, state.flags & ONE_SHOT != 0, out);
        }
        if flags & INTERRUPT != 0 {
            out.changes.extend(p.take_clips());
            p.loose.clear();
            p.playing = false;
            p.watched = false;
        }
        if let Some(destination) = &mut p.destination {
            destination.flags &= !INTERRUPT;
        }
        // The graph names the state after a loop's own round. On the way to
        // a target the path decides, and a state no edge leads to is none.
        let mut own_round = Self::settle_loop(p, &graph);
        if p.destination.is_some_and(|r| r.state == p.current) {
            own_round = true;
            p.destination = None;
            if let Some(&request) = p.queue.front() {
                self.start(actor, p, request, out);
                p.queue.pop_front();
            } else if state.flags & ONE_SHOT != 0 && p.returning != 0 {
                self.emit(&mut out.events, 9, p.returning);
                self.start(
                    actor,
                    p,
                    Request {
                        state: p.returning,
                        flags: NORMAL,
                    },
                    out,
                );
            }
        }
        if state.flags & LOOP != 0 {
            own_round = p.destination.is_none();
            p.loop_state = if own_round { p.current } else { 0 };
            self.loop_settled |= own_round;
        }
        // A one-shot state returns to a state that a path leads to. A loop
        // always has one here, to itself, so it leaves the state as it is.
        if state.flags & PUBLIC != 0
            && p.returning != p.current
            && next_edge(&graph, p.current, p.returning, Way::ToTarget).is_none()
        {
            p.returning = p.current;
        }
        let next = next.filter(|&next| {
            let again = p.loop_state != 0 && p.current == next;
            own_round && (again || state.successors.contains(&next))
        });
        if self.chooses_leader() && !held.is_empty() {
            // The word of an actor names one clip: the new one takes over.
            p.loose.extend(p.tracks.keys());
        }
        for change in changes {
            match change {
                TrackChange::Play {
                    object,
                    priority,
                    ref ticket,
                    ..
                } => {
                    p.last_played = p.current;
                    let track = Arc::downgrade(ticket);
                    let own = self.bindings.get(&actor) == Some(&object)
                        && priority == self.animation_priority(0, 0);
                    let holds = held.iter().any(|clip| clip.ptr_eq(&track));
                    // Without a leader each start takes the word over.
                    let named = held.last().is_some_and(|clip| clip.ptr_eq(&track));
                    if own || named {
                        p.holders.insert((object, priority), ticket.end.clone());
                    } else {
                        p.holders.remove(&(object, priority));
                    }
                    if holds {
                        p.loose.remove(&(object, priority));
                        p.playing = true;
                        p.watched = false;
                    } else {
                        p.loose.insert((object, priority));
                    }
                    if let Some(before) = p.tracks.insert((object, priority), track) {
                        p.older.push(((object, priority), before));
                    }
                }
                TrackChange::Stop {
                    object, priority, ..
                } => {
                    let key = (object, priority);
                    let before = p.tracks.remove(&key);
                    p.older.extend(before.map(|before| (key, before)));
                    p.holders.remove(&(object, priority));
                    p.playing &= p.has_held_track();
                    p.watched &= p.has_held_track();
                }
                TrackChange::StopAll { .. } | TrackChange::StopClip { .. } => unreachable!(),
            }
            out.changes.push(change);
        }
        if let Some(request) = p
            .destination
            .as_mut()
            .filter(|r| r.flags & WAIT_BRIDGE != 0)
        {
            // The request started from the queue on the way in. The leading
            // clip replaces its wait, and nobody has to answer it any more.
            // Without one the bridge holds the actor, and a clip on the role
            // itself ends the wait only when it ends.
            if waits_for_clip {
                request.flags &= !WAIT_BRIDGE;
            } else {
                p.playing = false;
            }
        }
        p.pending = next.or_else(|| next_on_the_way(p, &graph)).unwrap_or(0);
        if gathered {
            self.gather(actor, p);
            p.dirty = true;
            return Ok(());
        }
        if joins {
            p.wait_for_others();
            self.trace_wait("SACS_GROUP_WAIT", actor, p);
        }
        if state.flags & 0x3f != 0 {
            self.emit(&mut out.events, 3, p.current);
            if !p.playing {
                let id = if self.selected_actor != 0 { 0 } else { actor };
                self.done(id, state, out);
            }
        }
        p.dirty = (p.pending != 0 || p.playing) && !p.waits_for_bridge();
        if !p.dirty && p.destination.is_none() && p.loop_state == 0 {
            self.interrupted.remove(&actor);
            self.emit(&mut out.events, 11, self.actor_id(actor));
            self.emit(&mut out.events, 11, p.current);
        }
        Ok(())
    }

    /// Lets go of the loop once a path leads from inside its round to a
    /// target elsewhere. A path through the loop state is none: the round
    /// could lead away from it again and again. Returns whether the round may
    /// go on: false while the actor first has to return to the loop state.
    fn settle_loop(p: &mut Playback, graph: &GraphDefinitions) -> bool {
        let Some(request) = p.destination else {
            return true;
        };
        if p.loop_state == 0 || p.loop_state == request.state {
            return true;
        }
        let looping = |state: &State| state.flags & LOOP != 0;
        let open = !graph.transitions.get(&p.current).is_some_and(looping)
            && next_edge(graph, p.current, request.state, Way::OutOf(p.loop_state)).is_some();
        if open {
            p.loop_state = 0;
        }
        open
    }

    fn finish_wait(
        &mut self,
        actor: u32,
        p: &mut Playback,
        graph: &GraphDefinitions,
        out: &mut Frame,
    ) {
        p.playing = false;
        p.asked &= p.destination.is_some();
        // Those that play on hold nobody any more. The awaited ones have
        // answered and cannot end a later wait.
        let loose = &p.loose;
        p.holders.retain(|key, _| loose.contains(key));
        p.loose.extend(p.tracks.keys());
        self.report_clip(actor, p.current, graph, out);
    }

    /// Reports the end of a clip whose actor already waits for a bridge. The
    /// end also ends that wait, unless the clip was cut short, plays for
    /// another role only or the request does not wait for clips.
    fn watch_clip(&mut self, actor: u32, p: &mut Playback, out: &mut Frame) {
        if !p.watches() {
            return;
        }
        let freed = p.end_frees();
        let plays = p.hears_live_clip() && !p.is_let_go(&self.graph);
        p.forget_ended_tracks();
        if plays {
            return;
        }
        if std::mem::take(&mut p.watched) {
            let graph = Arc::clone(&self.graph);
            self.report_clip(actor, p.current, &graph, out);
        }
        p.holders.clear();
        if let Some(request) = p
            .destination
            .as_mut()
            .filter(|r| r.flags & WAIT_BRIDGE != 0)
        {
            if freed {
                request.flags &= !WAIT_BRIDGE;
                p.dirty = true;
            } else if p.tracks.is_empty() {
                self.trace_wait("SACS_BRIDGE_WAIT", actor, p);
            }
        }
    }

    fn report_clip(&mut self, actor: u32, state: u32, graph: &GraphDefinitions, out: &mut Frame) {
        if let Some(state) = graph
            .transitions
            .get(&state)
            .filter(|state| state.flags & 0x3f != 0)
        {
            let id = if state.flags & SYNC != 0 {
                GROUP_ACTOR
            } else {
                actor
            };
            self.done(id, state, out);
        }
    }

    /// Reports a successful request that no later event of this driver can
    /// end: it has a queue, schedules no update, emitted no arrival for
    /// `state` and no bridge callback is still due for it. The proxy always
    /// passes `yield = false`; a yielding managed client is recognised by
    /// the one-shot `(0, 8, state)` filter it registers before the call and
    /// removes only after its wait. Requests without it wake nobody.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn silent_wait(
        &self,
        result: i32,
        actor: u32,
        state: u32,
        flags: u32,
        out: &Frame,
    ) -> bool {
        let bridged = self.actors.get(&actor).is_some_and(|p| {
            p.destination
                .is_some_and(|r| r.state == state && r.flags & WAIT_BRIDGE != 0)
        });
        result == 0
            && !bridged
            && !self.waits_for_others(actor)
            && flags & NO_WAIT == 0
            && self.queue_valid()
            && self.has_one_shot_filter([0, 8, state])
            && !self.moves()
            && !out
                .events
                .iter()
                .any(|event| event.key[1] == 11 || (event.key[1] == 3 && event.key[2] == state))
    }

    /// Names a restored wait that no clip of this session can end, or a
    /// bridge wait that has outlived its clip and needs the answer.
    fn trace_wait(&self, line: &str, actor: u32, p: &Playback) {
        #[cfg(native_stubs)]
        if crate::saved_native_reader::sacs::query_trace() {
            let graph = self.definition().0;
            eprintln!(
                "{line} graph={:08X}:{:08X}:{:016X} actor={actor:08X} current={:08X} pending={:08X} control={} destination={:?}",
                graph.type_id, graph.group, graph.instance, p.current, p.pending, p.control,
                p.destination.map(|r| (r.state, r.flags))
            );
        }
        #[cfg(not(native_stubs))]
        let _ = (line, actor, p);
    }

    fn done(&mut self, id: u32, state: &State, out: &mut Frame) {
        let overlay = if state.overlay == 6 {
            self.graph.overlay
        } else {
            state.overlay
        };
        self.emit(&mut out.events, 7, overlay);
        self.emit(&mut out.events, 5, id);
    }

    /// The prepass records the execution queue. A node stays in the pending
    /// set until after its links are added, but can be queued again later.
    fn select_actions(
        &mut self,
        owner: u32,
        state: &State,
        random: &mut impl FnMut() -> f64,
    ) -> Result<Vec<u32>, Step> {
        // Bound repeated visits on malformed graphs or a random cycle that
        // never takes its exit. First visits always fit regardless of size.
        const MAX_REVISITS: usize = 1 << 16;
        let limit = state.nodes.len().saturating_add(MAX_REVISITS);
        let mut selected = state.roots.clone();
        let mut pending = selected.iter().copied().collect::<BTreeSet<_>>();
        let mut cursor = 0;
        while let Some(&reference) = selected.get(cursor) {
            let refuse = |check| (Some(reference), check);
            let node = state
                .nodes
                .get(&reference)
                .ok_or(refuse(Check::NodeMissing))?;
            let links: &[u32] = match node {
                Action::Next(target) => {
                    if !self.graph.states.contains(target) {
                        return Err(refuse(Check::NextState(*target)));
                    }
                    &[]
                }
                Action::Mirror { links, .. }
                | Action::Animate { links, .. }
                | Action::Prop { links, .. } => links,
                Action::Select { parameter, cases } => {
                    let value = self
                        .parameters
                        .get(parameter)
                        .filter(|&&v| v != 0)
                        .or_else(|| self.graph.parameters.get(parameter))
                        .ok_or(refuse(Check::SelectParameter(*parameter)))?;
                    cases
                        .iter()
                        .find(|(id, _)| id == value)
                        .map_or(&[][..], |(_, links)| links.as_slice())
                }
                Action::Random { flags, choices } => {
                    let recent = self
                        .random_history
                        .entry((owner, reference))
                        .or_insert(NO_BRANCHES);
                    let branch = random_branch(*flags, choices, recent, random).map_err(refuse)?;
                    &choices[branch].1
                }
            };
            // Native hash buckets depend on process-local pointer values.
            // Keep file order as the stable tie-break for pending peers.
            selected.extend(links.iter().copied().filter(|id| pending.insert(*id)));
            if selected.len() > limit {
                return Err(refuse(Check::PlanLimit));
            }
            pending.remove(&reference);
            cursor += 1;
        }
        Ok(selected)
    }

    #[cfg(test)]
    fn decide(
        &mut self,
        owner: u32,
        state: &State,
        changes: &mut Vec<TrackChange>,
        is_live: &impl Fn(u64) -> bool,
        random: &mut impl FnMut() -> f64,
    ) -> Option<Option<u32>> {
        self.decide_in(owner, state, changes, &mut (is_live, random))
            .ok()
            .map(|decision| decision.next)
    }

    fn decide_in(
        &mut self,
        owner: u32,
        state: &State,
        changes: &mut Vec<TrackChange>,
        scene: &mut dyn props::Scene,
    ) -> Result<Decision, Step> {
        let mut mirrored = self.mirrored.clone();
        let mut staged = Vec::new();
        let mut next = None;
        let mut led = false;
        let mut waits_for_clip = false;
        let mut held = Vec::new();
        let mut leading_stop = None;
        let selected = self.select_actions(owner, state, &mut || scene.random())?;
        let mut props = props::Props::new(scene);
        for reference in selected {
            let refuse = |check| (Some(reference), check);
            let node = state
                .nodes
                .get(&reference)
                .ok_or(refuse(Check::NodeMissing))?;
            match node {
                Action::Next(target) => next = Some(*target),
                Action::Select { .. } | Action::Random { .. } => {}
                Action::Prop {
                    actor,
                    parameter,
                    resource,
                    ..
                } => {
                    if let Some(actor) = actor.filter(|&actor| self.can_control(owner, actor)) {
                        let resource = *resource;
                        props
                            .bind(self, owner, actor, *parameter, resource)
                            .map_err(|props::Refused| {
                                refuse(Check::PropCreate { actor, resource })
                            })?;
                    }
                }
                Action::Mirror { actor, enabled, .. } => {
                    if !self.can_control(owner, *actor) {
                        continue;
                    }
                    if *enabled {
                        mirrored.insert(*actor);
                    } else {
                        mirrored.remove(actor);
                    }
                }
                Action::Animate {
                    actor,
                    clip,
                    ik,
                    mask,
                    flags,
                    priority,
                    blend,
                    speed,
                    ..
                } => {
                    let named = actor.is_some();
                    let actor = actor.unwrap_or(owner);
                    if !self.can_control(owner, actor) {
                        continue;
                    }
                    let Some(object) = props.live_binding(self, actor) else {
                        // Play and Stop need a target, but a declared role can
                        // be vacant. Its links already took part in selection.
                        if !self.has_actor(actor) {
                            return Err(refuse(Check::Actor {
                                play: clip.is_some(),
                                actor,
                            }));
                        }
                        continue;
                    };
                    let priority = self.animation_priority(*flags, *priority);
                    let change = if let Some(clip) = clip {
                        let speed = f32::from_bits(*speed);
                        if !speed.is_finite() {
                            return Err(refuse(Check::Speed(speed.to_bits())));
                        }
                        let key = self
                            .resolve_clip(owner, actor, *flags, clip, |key| props.has_clip(*key))
                            .map_err(|check| refuse(Check::Clip { actor, check }))?;
                        self.trace_missing_animation(state, reference, actor, object, clip, key);
                        let (ik_endings, unknown_ik) = self.ik_endings(&ik.endings);
                        // A prop this pass creates is bound only after it.
                        let names = self.event_names(|role| {
                            let known = self.bindings.contains_key(&role)
                                || self.owned_props.contains(&role);
                            props.live_binding(self, role).or(known.then_some(0))
                        });
                        TrackChange::Play {
                            object,
                            priority,
                            clip: key,
                            speed,
                            turn: self.turn(actor, *flags),
                            ticket: Arc::new(ActiveClip {
                                mirrored: mirrored.contains(&actor),
                                mask: *mask,
                                change: Change::authored(*flags, *blend),
                                names,
                                unknown_ik,
                                ik_slots: ik.slots.clone(),
                                ik_endings,
                                holds_pose: self.graph.flags & HOLD_POSES != 0
                                    || priority == HELD_PRIORITY && props.has_sacs(object),
                                ..ActiveClip::default()
                            }),
                        }
                    } else {
                        // A stop lets even a clip end that yields.
                        let turn = match self.turn(actor, *flags) {
                            Turn::UnlessYielding => Turn::Last,
                            turn => turn,
                        };
                        TrackChange::Stop {
                            object,
                            priority,
                            turn,
                        }
                    };
                    if matches!(change, TrackChange::Play { .. }) && props.lacks_animation(object) {
                        continue;
                    }
                    let plays = matches!(change, TrackChange::Play { .. });
                    let leads = self.leads(owner, actor, named, plays, *flags, led);
                    waits_for_clip |= plays && (leads || !self.chooses_leader());
                    if let TrackChange::Play { ticket, .. } = &change {
                        let undecided = !leads
                            && self.leads(owner, actor, named, true, *flags, false)
                            && leading_stop.is_some_and(|stop| !follows(state, stop, reference));
                        if undecided {
                            self.trace_stop_leads(owner, reference);
                        }
                        if leads || undecided || !self.chooses_leader() {
                            held.push(Arc::downgrade(ticket));
                        }
                    } else if leads {
                        leading_stop = Some(reference);
                    }
                    led |= leads;
                    staged.push(change);
                }
            }
        }
        props.commit(self);
        self.mirrored = mirrored;
        changes.extend(staged);
        Ok(Decision {
            next,
            waits_for_clip,
            held,
        })
    }

    /// Names an entry whose own clip and a stop compete for the lead. The
    /// original takes them in an order that differs between runs; here the
    /// actor waits for the clip.
    fn trace_stop_leads(&self, actor: u32, node: u32) {
        #[cfg(native_stubs)]
        if crate::saved_native_reader::sacs::query_trace() {
            let graph = self.definition().0;
            eprintln!(
                "SACS_STOP_LEADS graph={:08X}:{:08X}:{:016X} actor={actor:08X} node={node:08X}",
                graph.type_id, graph.group, graph.instance
            );
        }
        #[cfg(not(native_stubs))]
        let _ = (actor, node);
    }

    /// The first clip on a role after a request that interrupts waits for
    /// nothing. In a round of its own loop an actor lets every clip end.
    fn turn(&mut self, role: u32, flags: u32) -> Turn {
        const WAITS: u32 = 1;
        let first = self.interrupted.remove(&role);
        if first && !self.standing || flags & WAITS == 0 {
            Turn::AtOnce
        } else if self.standing {
            Turn::Last
        } else {
            Turn::UnlessYielding
        }
    }

    /// Whether an entry waits for its leading clip only. Elsewhere the actor
    /// waits for any clip the entry starts.
    fn chooses_leader(&self) -> bool {
        self.graph.flags & CONTROL_ACTIVE_ACTORS != 0 || self.selected_actor != 0
    }

    /// Whether a `Play` or `Stop` node takes the lead of the entry. `named`
    /// tells a role the node declares from the entering actor it falls back
    /// to, `led` whether an earlier node of this pass has the lead.
    fn leads(
        &self,
        owner: u32,
        actor: u32,
        named: bool,
        plays: bool,
        flags: u32,
        led: bool,
    ) -> bool {
        let choice = flags & (LEAD | FOLLOW);
        if choice == LEAD | FOLLOW {
            return false;
        }
        if plays {
            match choice {
                LEAD => return !led,
                FOLLOW => return false,
                _ if self.selected_actor != 0 => return actor == self.selected_actor,
                _ if self.graph.flags & CONTROL_ACTIVE_ACTORS == 0 => return !led,
                _ => {}
            }
        }
        !led && (!named || actor == owner)
    }
}

/// Whether the links of `from` lead to `node`, so that it always runs later.
fn follows(state: &State, from: u32, node: u32) -> bool {
    let mut seen = BTreeSet::new();
    let mut open = vec![from];
    while let Some(at) = open.pop() {
        let mut visit = |links: &[u32]| {
            open.extend(links.iter().copied().filter(|&link| seen.insert(link)));
        };
        match state.nodes.get(&at) {
            Some(
                Action::Mirror { links, .. }
                | Action::Animate { links, .. }
                | Action::Prop { links, .. },
            ) => visit(links),
            Some(Action::Select { cases, .. }) => cases.iter().for_each(|(_, l)| visit(l)),
            Some(Action::Random { choices, .. }) => choices.iter().for_each(|(_, l)| visit(l)),
            Some(Action::Next(_)) | None => {}
        }
    }
    seen.contains(&node)
}

#[cfg(all(test, native_stubs))]
mod coverage;
#[cfg(test)]
mod tests;
