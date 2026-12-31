//! Native state for persisted and newly acquired SACS drivers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::save_native::sacs::{Driver, GraphDefinitions};

use crate::saved_event_queues::{Event, SavedEventQueue};
pub(crate) use event_names::EventNames;

mod clip_names;
mod event_names;
mod props;
pub(crate) mod repair;
mod request;
#[cfg(native_stubs)]
pub(super) use props::{PropOutcome, Scene};
#[cfg(native_stubs)]
pub(super) use request::closing::RestoredClip;
#[cfg(native_stubs)]
pub(super) use request::Place;
#[cfg(any(native_stubs, test))]
pub(super) use request::TrackChange;
#[cfg(native_stubs)]
pub(super) use request::Turn;
#[cfg(native_stubs)]
pub(super) use request::{BoneLink, EffectPlace, RoleAction};
pub(super) use request::{
    Bridge, ClipAction, ClipEvent, EnterRelease, Frame, Listener, PreviousLink, Refusal,
};

pub(crate) const DRIVER_TAG: u8 = 0x20;

const DEFAULT_PRIORITY: i32 = -2;

const FACIAL_IDLE: Tgi = Tgi {
    type_id: oh_formats::save_native::sacs::GRAPH_TYPE,
    group: 0,
    instance: 0xf145_7201_34d0_738e,
};
const FACIAL_IDLE_ACTOR: u32 = 0x050c_5d67;
const ENTER_STATE: u32 = 0x8d31_b469;
/// `kSacsEventMessage`, the subtype the managed wrapper subscribes to on acquire.
const MESSAGE_EVENT: u32 = 2;

#[derive(Debug, Eq, PartialEq)]
struct EventFilter {
    key: [u32; 3],
    one_shot: bool,
}

enum DriverSource {
    Saved(Driver),
    Runtime {
        key: Tgi,
        _priority: i32,
        pending: Option<Entry>,
        active: Option<Entry>,
        /// Clips the active state started, with the objects they play on.
        clips: Vec<(Tgi, u64)>,
    },
}

/// A requested `EnterState`, committed during the next animation update.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Entry {
    actor: u32,
    object: u64,
    state: u32,
}

/// How a clip takes over its track and gives it up again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Change {
    /// Seconds in which the clip takes over from the one before it. None at 0.
    pub enter: f32,
    /// Seconds that a clip which waits for this one may use of its end.
    pub leave: Option<f32>,
    /// Another clip need not wait for the end of this one.
    pub yields: bool,
}

impl Change {
    /// The flag of a `Play` node that puts its second length in force.
    const LEAVES: u32 = 0x100;
    const YIELDS: u32 = 0x80;

    /// The lengths of a `Play` node, where 0 stands for none.
    pub fn authored(flags: u32, blend: [u32; 2]) -> Self {
        let [enter, leave] = blend.map(|bits| Some(f32::from_bits(bits)).filter(|&s| s > 0.));
        Self {
            enter: enter.filter(|s| s.is_finite()).unwrap_or(0.),
            leave: leave.filter(|_| flags & Self::LEAVES != 0),
            yields: flags & Self::YIELDS != 0,
        }
    }
}

/// Per-instance state shared with the animation controller until completion.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct ActiveClip {
    pub mirrored: bool,
    pub mask: Option<Tgi>,
    pub end: ClipEnd,
    /// Set once if the clip has events that look for roles of its driver.
    pub names_roles: std::sync::OnceLock<()>,
    /// Set once if the clip carries its owner.
    pub moves_owner: std::sync::OnceLock<()>,
    /// The clip holds its pose: once it has ended it keeps its effects until
    /// its track takes another clip or stops.
    pub holds_pose: bool,
    pub change: Change,
    pub names: EventNames,
    /// Why the IK targets of the clip are not known.
    pub unknown_ik: Option<&'static str>,
    /// Targets that the state puts in place of those the clip names.
    pub ik_slots: Vec<[u32; 4]>,
    /// Roles with what the state adds to the slot names on their objects.
    pub ik_endings: Vec<(u32, String)>,
    pub(crate) roles: std::sync::OnceLock<BTreeMap<u32, u32>>,
    pub(crate) serial: std::sync::OnceLock<u32>,
    /// Set when the clip leaves the queue of its track.
    pub(crate) begun: std::sync::OnceLock<()>,
}

/// Numbers of the animation controllers. The game counts them from one, and a
/// save names a clip by its number.
static LAST_SERIAL: AtomicU32 = AtomicU32::new(0);

pub(crate) fn next_serial() -> u32 {
    LAST_SERIAL
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_add(1)
        .max(1)
}

/// Keeps the numbers of new controllers above one that a save brought.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn reserve_serial(saved: u32) {
    LAST_SERIAL.fetch_max(saved, Ordering::Relaxed);
}

#[cfg_attr(not(native_stubs), allow(dead_code))]
impl ActiveClip {
    /// The ticket of a clip that a save caught.
    pub fn restored(serial: u32, mask: Option<Tgi>, mirrored: bool, holds_pose: bool) -> Self {
        reserve_serial(serial);
        Self {
            mirrored,
            mask,
            holds_pose,
            serial: serial.into(),
            ..Self::default()
        }
    }

    /// The same clip for the driver that waits for it.
    pub fn adopted(&self, names: EventNames) -> Self {
        Self {
            names,
            change: self.change,
            begun: self.begun.clone(),
            // What the Play node changed about them is not read from it.
            unknown_ik: Some("it started before the save"),
            ..Self::restored(self.serial(), self.mask, self.mirrored, self.holds_pose)
        }
    }

    pub fn begin(&self) {
        self.begun.get_or_init(|| ());
    }

    pub fn started(&self) -> bool {
        self.begun.get().is_some()
    }

    /// The number of the clip in a save.
    pub fn serial(&self) -> u32 {
        *self.serial.get_or_init(next_serial)
    }

    /// The roles by the names the clip uses, see [`EventNames::roles`].
    pub fn roles(&self, clip: Tgi, source: impl FnOnce() -> Option<u32>) -> &BTreeMap<u32, u32> {
        self.roles.get_or_init(|| self.names.roles(clip, source))
    }

    /// Names and roles the way a save lists them for a clip that has started.
    pub fn links(&self) -> Vec<(u32, u32)> {
        let roles = self.names.objects().keys().map(|&role| (role, role));
        let names = self.roles.get().into_iter().flatten();
        names
            .map(|(&name, &role)| (name, role))
            .filter(|(name, role)| name != role)
            .chain(roles)
            .collect()
    }
}

/// How near a clip is to its end. It outlives the clip and tells an end from a
/// clip that was stopped or replaced on the way.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClipEnd(Arc<EndState>);

#[derive(Debug)]
struct EndState {
    reached: std::sync::atomic::AtomicBool,
    /// Seconds left, as bits. Without end while events are still to come.
    left: AtomicU32,
}

impl Default for EndState {
    fn default() -> Self {
        Self {
            reached: false.into(),
            left: f32::INFINITY.to_bits().into(),
        }
    }
}

impl ClipEnd {
    pub fn mark(&self) {
        self.0.reached.store(true, Ordering::Relaxed);
    }

    pub fn reached(&self) -> bool {
        self.0.reached.load(Ordering::Relaxed)
    }

    /// The clip has sent all its events and plays on for `seconds`.
    pub fn draws_near(&self, seconds: f32) {
        self.0.left.store(seconds.to_bits(), Ordering::Relaxed);
    }

    pub fn left(&self) -> f32 {
        f32::from_bits(self.0.left.load(Ordering::Relaxed))
    }
}

impl PartialEq for ClipEnd {
    fn eq(&self, other: &Self) -> bool {
        self.reached() == other.reached()
    }
}

#[cfg(any(native_stubs, test))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Parameter {
    Unopened,
    Hash(u32),
    Text(String),
}

/// Owned driver with independent live bindings and shared graph declarations.
pub(crate) struct SavedDriver {
    actors: BTreeMap<u32, request::Playback>,
    walkers: Vec<u32>,
    selected_actor: u32,
    source: DriverSource,
    graph: Arc<GraphDefinitions>,
    bindings: BTreeMap<u32, u64>,
    /// Roles whose object the driver destroys when it is displaced. A
    /// `Prop` node sets the mark on an empty role; nothing clears it.
    owned_props: BTreeSet<u32>,
    /// Owned roles whose current object a `Prop` node created.
    created_props: BTreeSet<u32>,
    mirrored: BTreeSet<u32>,
    parameters: BTreeMap<u32, u32>,
    parameter_order: Vec<u32>,
    text_parameters: BTreeMap<u32, String>,
    /// Branches taken at `Rand` nodes, by role and node. They live as long
    /// as the driver: neither a reset nor a new state clears them.
    random_history: BTreeMap<(u32, u32), request::RecentBranches>,
    /// An actor came to rest in a looping state during the last update.
    loop_settled: bool,
    /// The present decision belongs to a further round of a loop.
    standing: bool,
    /// Roles whose next clip follows a request that interrupts.
    interrupted: BTreeSet<u32>,
    /// Loaded from a save and not set in motion yet.
    restored: bool,
    /// The saved state of a driver whose graph no package has. The driver runs
    /// empty, and this goes back into the next save.
    kept: Option<Box<Driver>>,
    event_queue: Option<Arc<SavedEventQueue>>,
    filters: Vec<EventFilter>,
    /// Links that clips replaced, by the role of the attached object.
    previous_links: BTreeMap<u32, PreviousLink>,
    /// Clips that may still play for roles that were reset or vacated.
    left_clips: Vec<request::closing::ClipRecord>,
}

impl SavedDriver {
    /// Prepares the saved state without running a graph transition.
    pub(crate) fn new(saved: Driver, graph: Arc<GraphDefinitions>) -> Result<Self> {
        let bindings = saved
            .actors
            .iter()
            .map(|actor| (actor.name, actor.object))
            .collect::<BTreeMap<_, _>>();
        ensure!(
            bindings.len() == saved.actors.len()
                && bindings.keys().all(|name| graph.actors.contains(name)),
            "SACS driver has duplicate or unknown saved actors"
        );

        let mut parameters = BTreeMap::new();
        let mut parameter_order = Vec::new();
        for &(name, value) in &saved.parameters {
            if graph.parameters.contains_key(&name) && parameters.insert(name, value).is_none() {
                parameter_order.push(name);
            }
        }
        let mut text_parameters = BTreeMap::new();
        for (name, units) in &saved.text_parameters {
            if graph.parameters.contains_key(name) {
                if parameters.insert(*name, text_number(units)?).is_none() {
                    parameter_order.push(*name);
                }
                text_parameters.insert(*name, clip_names::decode(units)?);
            }
        }
        Ok(Self {
            actors: request::unscheduled(&saved, &graph),
            walkers: saved.actors.iter().map(|a| a.name).collect(),
            selected_actor: saved.selected_actor,
            owned_props: saved
                .actors
                .iter()
                .filter(|actor| actor.version & 1 != 0)
                .map(|actor| actor.name)
                .collect(),
            // The save does not tell a created object from a bound one.
            created_props: saved
                .actors
                .iter()
                .filter(|actor| actor.object != 0 && actor.version & 1 != 0)
                .map(|actor| actor.name)
                .collect(),
            mirrored: saved
                .actors
                .iter()
                .filter(|actor| actor.version & 2 != 0)
                .map(|actor| actor.name)
                .collect(),
            source: DriverSource::Saved(saved),
            graph,
            bindings,
            parameters,
            parameter_order,
            text_parameters,
            random_history: BTreeMap::new(),
            loop_settled: false,
            standing: false,
            interrupted: BTreeSet::new(),
            restored: true,
            kept: None,
            event_queue: None,
            left_clips: Vec::new(),
            previous_links: BTreeMap::new(),
            filters: Vec::new(),
        })
    }

    /// A restored driver already holds an opened graph in this world.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn definition(&self) -> (Tgi, Arc<GraphDefinitions>) {
        (self.graph_key(), Arc::clone(&self.graph))
    }

    /// Objects its actors are bound to.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(crate) fn bound_objects(&self) -> impl Iterator<Item = u64> + '_ {
        self.bindings
            .values()
            .copied()
            .filter(|&object| object != 0)
    }

    /// A restored driver whose graph no package has. It has no actors, but the
    /// graph can come back with its package, so the state is not lost.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(crate) fn without_graph(saved: Driver) -> Result<Self> {
        let mut driver = Self::new(repair::empty_driver(saved.graph), Arc::default())?;
        driver.kept = Some(Box::new(saved));
        Ok(driver)
    }

    /// Its definition is a stand-in that no other driver may share.
    pub(crate) fn lacks_graph(&self) -> bool {
        self.kept.is_some()
    }

    /// The JAZZ resource this driver runs.
    pub(crate) fn graph_key(&self) -> Tgi {
        match &self.source {
            DriverSource::Saved(saved) => saved.graph,
            DriverSource::Runtime { key, .. } => *key,
        }
    }

    /// Creates a driver with empty live state for a resolved JAZZ graph.
    pub(crate) fn new_runtime(key: Tgi, graph: Arc<GraphDefinitions>, priority: i32) -> Self {
        Self {
            actors: BTreeMap::new(),
            walkers: Vec::new(),
            selected_actor: 0,
            source: DriverSource::Runtime {
                key,
                _priority: if priority < 0 {
                    DEFAULT_PRIORITY
                } else {
                    priority
                },
                pending: None,
                active: None,
                clips: Vec::new(),
            },
            graph,
            bindings: BTreeMap::new(),
            owned_props: BTreeSet::new(),
            created_props: BTreeSet::new(),
            mirrored: BTreeSet::new(),
            parameters: BTreeMap::new(),
            parameter_order: Vec::new(),
            text_parameters: BTreeMap::new(),
            random_history: BTreeMap::new(),
            loop_settled: false,
            standing: false,
            interrupted: BTreeSet::new(),
            restored: false,
            kept: None,
            event_queue: None,
            left_clips: Vec::new(),
            previous_links: BTreeMap::new(),
            filters: Vec::new(),
        }
    }

    /// Changes the queue reference independently of the public queue handle.
    pub(crate) fn attach_queue(&mut self, queue: Option<Arc<SavedEventQueue>>) {
        self.event_queue = queue;
    }

    /// Reports whether the driver itself still retains an event queue.
    pub(crate) fn queue_valid(&self) -> bool {
        self.event_queue.is_some()
    }

    /// Queues an initial `EnterState` whose effect is proven: the facial
    /// idle graph's empty `Enter` state, or an entry state whose decision
    /// graph only starts clips on bound actors.
    ///
    /// Returns whether the driver was newly added to the update list. This
    /// phase is limited to a driver without an active state or another actor's
    /// queued entry, or a restored one whose other actors are idle, and to an
    /// entry that delivers no event.
    pub(super) fn queue_initial_enter(
        &mut self,
        actor: u32,
        state: u32,
        is_live: impl Fn(u64) -> bool,
    ) -> Option<bool> {
        // A direct entry resets its own playback. Other actors still need
        // the full decision pass to arbitrate changes to their tracks.
        if self.actors.keys().any(|&other| other != actor) {
            return None;
        }
        // The full entry takes the prop back and answers the owed bridges.
        if self.created_props.contains(&actor) || self.owes_bridges(actor) {
            return None;
        }
        // Whether a role waits in a join state depends on the others.
        if self.joins(state) {
            return None;
        }
        let (key, first) = match &self.source {
            DriverSource::Runtime {
                pending: Some(entry),
                ..
            } if entry.actor != actor => return None,
            DriverSource::Runtime {
                key,
                pending,
                active: None,
                ..
            } => (*key, pending.is_none()),
            DriverSource::Runtime { .. } => return None,
            // The original resets the entering actor's execution state, so
            // its saved animation is replaced. Other saved actors must be idle.
            DriverSource::Saved(saved) => {
                if !saved
                    .actors
                    .iter()
                    .all(|saved| saved.name == actor || actor_is_idle(saved))
                {
                    return None;
                }
                (saved.graph, true)
            }
        };
        let facial_idle = key == FACIAL_IDLE
            && actor == FACIAL_IDLE_ACTOR
            && state == ENTER_STATE
            && self.graph.empty_states.contains(&state);
        if !(facial_idle || self.graph.play_states.contains_key(&state))
            || !self.entry_events_are_silent()
        {
            return None;
        }
        let entry = Entry {
            actor,
            object: *self.bindings.get(&actor)?,
            state,
        };
        if !self.entry_is_live(entry, &is_live) {
            return None;
        }
        self.actors.remove(&actor);
        let flags = self.graph.transitions.get(&state).map_or(0, |s| s.flags);
        self.select_entry_actor(actor, flags);
        match &mut self.source {
            DriverSource::Runtime { pending, .. } => *pending = Some(entry),
            DriverSource::Saved(saved) => {
                let priority = saved.priority.unwrap_or(DEFAULT_PRIORITY);
                self.source = DriverSource::Runtime {
                    key,
                    _priority: if priority < 0 {
                        DEFAULT_PRIORITY
                    } else {
                        priority
                    },
                    pending: Some(entry),
                    active: None,
                    clips: Vec::new(),
                };
            }
        }
        Some(first)
    }

    /// A proven entry posts no event the sink would receive. Without a sink
    /// nothing is delivered. With one, the filters must pass only message
    /// events: the original posts a message only for an undefined actor or a
    /// driver in an error state, and a proven entry has neither.
    fn entry_events_are_silent(&self) -> bool {
        self.event_queue.is_none()
            || self
                .filters
                .iter()
                .all(|filter| filter.key[1] == MESSAGE_EVENT)
    }

    /// The entering actor and every actor a clip plays on are bound to live objects.
    fn entry_is_live(&self, entry: Entry, is_live: &impl Fn(u64) -> bool) -> bool {
        let bound_live = |object: u64| object != 0 && is_live(object);
        bound_live(entry.object)
            && self.bindings.get(&entry.actor) == Some(&entry.object)
            && self
                .graph
                .play_states
                .get(&entry.state)
                .into_iter()
                .flatten()
                .all(|play| {
                    self.bindings
                        .get(&play.actor.unwrap_or(entry.actor))
                        .is_some_and(|&o| bound_live(o))
                })
    }

    /// Commits a queued entry during the separate animation update pass.
    /// Returns false without an entry. One that now has to post events or
    /// lost an object it plays on stays queued for the pass through the graph.
    pub(super) fn apply_initial_enter(&mut self, is_live: impl Fn(u64) -> bool) -> bool {
        let DriverSource::Runtime {
            pending: Some(entry),
            ..
        } = self.source
        else {
            return false;
        };
        if !self.entry_events_are_silent() || !self.entry_is_live(entry, &is_live) {
            return false;
        }
        let started = self
            .graph
            .play_states
            .get(&entry.state)
            .into_iter()
            .flatten()
            .map(|play| (play.clip, self.bindings[&play.actor.unwrap_or(entry.actor)]))
            .collect();
        if let DriverSource::Runtime {
            pending,
            active,
            clips,
            ..
        } = &mut self.source
        {
            *pending = None;
            *active = Some(entry);
            self.actors.remove(&entry.actor);
            *clips = started;
        }
        true
    }

    /// Checks the declaration, including an actor that has no object.
    pub(crate) fn has_actor(&self, name: u32) -> bool {
        self.graph.actors.contains(&name)
    }

    /// Forgets where an actor stands and what it was asked to do, a queued
    /// first entry included, and answers every bridge it still owes. A
    /// driver that waits on one would otherwise wait for ever.
    pub(super) fn clear_walker(&mut self, name: u32, out: &mut request::Frame) {
        let mut playback = self.take_playback(name);
        self.leave_clips(&mut playback);
        out.release.extend(playback.into_bridges());
        match &mut self.source {
            DriverSource::Runtime {
                pending,
                active,
                clips,
                ..
            } => {
                if pending.is_some_and(|entry| entry.actor == name) {
                    *pending = None;
                }
                if active.is_some_and(|entry| entry.actor == name) {
                    *active = None;
                    clips.clear();
                }
            }
            DriverSource::Saved(saved) => {
                if let Some(actor) = saved.actors.iter_mut().find(|actor| actor.name == name) {
                    actor.states = [0; 6];
                    actor.control = 0;
                    actor.queued_states.clear();
                    actor.operations.retain(|op| op.driver == -1);
                }
            }
        }
    }

    /// Records the resolved object associated with a declared actor. Another
    /// object takes the role over where it stands: a clip on the old one still
    /// holds the actor, later nodes play on the new one. Without an object
    /// the actor stops standing anywhere.
    pub(crate) fn replace_actor(&mut self, name: u32, object: u64, out: &mut request::Frame) {
        if !self.has_actor(name) {
            return;
        }
        if object == 0 {
            if self.stands(name) {
                self.selected_actor = 0;
            }
            self.clear_walker(name, out);
        }
        if self.bindings.get(&name) != Some(&object) {
            out.retired_props.extend(self.displace(name));
        }
        self.remember_walker(name);
        self.bindings.insert(name, object);
        if let DriverSource::Saved(saved) = &mut self.source {
            if let Some(actor) = saved.actors.iter_mut().find(|actor| actor.name == name) {
                actor.object = object;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_actor(&mut self, name: u32, object: u64) -> Option<u64> {
        let mut frame = request::Frame::default();
        self.replace_actor(name, object, &mut frame);
        frame.retired_props.pop()
    }

    fn open_parameter(&mut self, name: u32, value: u32) -> &mut u32 {
        self.parameters.entry(name).or_insert_with(|| {
            self.parameter_order.push(name);
            value
        })
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn parameter_name(&self, index: u32) -> Option<u32> {
        self.parameter_order.get(index as usize).copied()
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn parameter_value(&self, hash: u32) -> Parameter {
        let Some(&key) = self.parameters.get(&hash) else {
            return Parameter::Unopened;
        };
        if let Some(value) = self.text_parameters.get(&hash) {
            return Parameter::Text(value.clone());
        }
        Parameter::Hash(if key == 0 {
            self.graph
                .parameters
                .get(&hash)
                .copied()
                .unwrap_or_default()
        } else {
            key
        })
    }

    /// Reads a numeric parameter and materializes its declared slot as needed.
    pub(crate) fn param(&mut self, name: u32) -> u32 {
        let Some(&default) = self.graph.parameters.get(&name) else {
            return 0;
        };
        let value = self.open_parameter(name, 0);
        match *value {
            0 => default,
            value => value,
        }
    }

    /// Updates a declared parameter, replacing its textual state.
    pub(crate) fn set_param(&mut self, name: u32, value: u32) {
        if self.graph.parameters.contains_key(&name) {
            *self.open_parameter(name, value) = value;
            self.text_parameters.remove(&name);
            if let DriverSource::Saved(saved) = &mut self.source {
                saved
                    .text_parameters
                    .retain(|(saved_name, _)| *saved_name != name);
            }
        }
    }

    /// Returns how many parameter entries have been applied or accessed.
    pub(crate) fn num_params(&self) -> u32 {
        u32::try_from(self.parameters.len()).unwrap_or(u32::MAX)
    }

    /// The current graph and actor bindings for a route diagnostic.
    #[cfg(native_stubs)]
    pub(crate) fn route_trace_key(&self) -> (Tgi, &BTreeMap<u32, u64>) {
        let key = match &self.source {
            DriverSource::Saved(saved) => saved.graph,
            DriverSource::Runtime { key, .. } => *key,
        };
        (key, &self.bindings)
    }

    /// A zero field matches every value. All matching one-shot keys are
    /// consumed together, and only one copy is delivered to the queue.
    fn emit(&mut self, events: &mut Vec<Event>, subtype: u32, id: u32) {
        let Some(queue) = &self.event_queue else {
            return;
        };
        let key = [0x50, subtype, id];
        let mut matched = false;
        self.filters.retain(|filter| {
            let accepts = filter
                .key
                .into_iter()
                .zip(key)
                .all(|(want, actual)| want == 0 || want == actual);
            matched |= accepts;
            !(accepts && filter.one_shot)
        });
        if matched {
            events.push(Event {
                queue: Arc::clone(queue),
                key,
                message: Vec::new(),
            });
        }
    }

    /// Passes a clip's script event through the filters.
    pub(crate) fn clip_event(&mut self, id: u32) -> Option<Event> {
        const SCRIPT_EVENT: u32 = 6;
        let mut events = Vec::new();
        self.emit(&mut events, SCRIPT_EVENT, id);
        events.pop()
    }

    /// Whether a one-shot filter with exactly this key is registered.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn has_one_shot_filter(&self, key: [u32; 3]) -> bool {
        self.filters
            .iter()
            .any(|filter| filter.one_shot && filter.key == key)
    }

    /// Records the three-field filter key and its persistence for the event dispatcher.
    pub(crate) fn update_event_filter(
        &mut self,
        family: u32,
        event: u32,
        filter: u32,
        operation: u32,
    ) {
        let key = [family, event, filter];
        match operation {
            0 | 1 => self.filters.push(EventFilter {
                key,
                one_shot: operation == 0,
            }),
            2 | 3 => {
                if let Some(index) = self.filters.iter().position(|entry| entry.key == key) {
                    self.filters.remove(index);
                }
            }
            _ => {}
        }
    }
}

/// A restored actor with no state, queued work or animation layer.
fn actor_is_idle(actor: &oh_formats::save_native::sacs::Actor) -> bool {
    actor.states == [0; 6]
        && actor.queued_states.is_empty()
        && actor.operations.is_empty()
        && actor.track.layers.is_empty()
}

fn text_number(units: &[u16]) -> Result<u32> {
    let units = units.split(|unit| *unit == 0).next().unwrap_or_default();
    if let Some(prefix) = units
        .windows(2)
        .take(255)
        .position(|pair| pair == [0x30, 0x78])
    {
        let mut digits = units[prefix + 2..]
            .iter()
            .take(8)
            .map(|unit| char::from_u32(u32::from(*unit)).and_then(|digit| digit.to_digit(16)));
        if let Some(Some(first)) = digits.next() {
            return Ok(digits
                .map_while(|digit| digit)
                .fold(first, |value, digit| (value << 4) | digit));
        }
    }
    units.iter().try_fold(0x811c_9dc5u32, |hash, &unit| {
        let ascii = u8::try_from(unit)
            .ok()
            .filter(u8::is_ascii)
            .context("unsupported locale-dependent SACS text parameter")?;
        Ok(hash.wrapping_mul(0x0100_0193) ^ u32::from(ascii.to_ascii_lowercase()))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use oh_formats::save_native::sacs::{Actor, Track, GRAPH_TYPE};

    pub(crate) fn fixture() -> Result<SavedDriver> {
        let graph = Arc::new(GraphDefinitions {
            flags: 0,
            clip_names: Default::default(),
            transitions: Default::default(),
            priority: 0,
            overlay: 0,
            name: 4,
            actors: [22, 23].into(),
            parameters: [(10, 17), (11, 12), (13, 14)].into(),
            empty_states: Default::default(),
            play_states: Default::default(),
            states: [1].into(),
        });
        let saved = Driver {
            graph: Tgi {
                type_id: GRAPH_TYPE,
                group: 0,
                instance: 1,
            },
            header_reserved: 0,
            priority: Some(10000),
            extra_options: vec![],
            actors: vec![Actor {
                name: 22,
                version: 0,
                object: 801,
                extra_options: vec![],
                extension: None,
                states: [1, 0, 0, 0, 0, 0],
                flags: 0,
                control: 0,
                queued_states: vec![],
                operations: vec![],
                track: Track {
                    flags: [0; 2],
                    options: vec![],
                    layers: vec![],
                    counter: 0,
                },
            }],
            selected_actor: 0,
            parameter_flags: [0; 2],
            parameters: vec![(10, 0), (15, 79)],
            text_parameters: vec![(11, "Name (0x2b4)".encode_utf16().collect())],
        };
        SavedDriver::new(saved, graph)
    }

    #[test]
    #[cfg(native_stubs)]
    fn persisted_driver_includes_rebound_actors_and_replaced_parameters() -> Result<()> {
        use oh_formats::save_native::{sacs, write, NativePayload};
        let mut driver = fixture()?;
        let _ = driver.set_actor(23, 925);
        driver.set_param(11, 58);
        let state = driver.persisted(|_| None).unwrap();
        let bytes = write::driver(&state)?;
        let read = sacs::parse_driver(NativePayload {
            type_id: sacs::DRIVER_TYPE,
            bytes: &bytes,
        })?;
        assert_eq!(read, state);
        assert_eq!(read.actors[1].object, 925);
        assert!(read.parameters.contains(&(11, 58)));
        assert!(read.parameters.contains(&(15, 79)));
        assert!(read.text_parameters.is_empty());
        Ok(())
    }

    #[test]
    fn saved_driver_restores_actor_bindings_and_known_parameters() -> Result<()> {
        let mut driver = fixture()?;
        assert!(driver.has_actor(23));
        assert!(!driver.has_actor(24));
        assert_eq!(driver.bindings[&22], 801);
        let DriverSource::Saved(saved) = &driver.source else {
            panic!("expected saved driver");
        };
        assert_eq!(saved.actors[0].states, [1, 0, 0, 0, 0, 0]);
        driver.set_actor(22, 0);
        assert_eq!(driver.bindings[&22], 0);
        driver.set_actor(23, 802);
        driver.set_actor(24, 803);
        assert!(!driver.bindings.contains_key(&24));
        assert_eq!(driver.bindings[&23], 802);

        assert_eq!(driver.num_params(), 2);
        assert_eq!(driver.param(10), 17);
        assert_eq!(driver.param(11), 0x2b4);
        assert_eq!(driver.param(15), 0);
        assert_eq!(driver.num_params(), 2);
        assert_eq!(driver.param(13), 14);
        assert_eq!(driver.num_params(), 3);
        driver.set_param(11, 99);
        driver.set_param(15, 99);
        assert_eq!(driver.param(11), 99);
        assert_eq!(driver.param(15), 0);
        let DriverSource::Saved(saved) = &driver.source else {
            panic!("expected saved driver");
        };
        assert!(saved.text_parameters.is_empty());
        Ok(())
    }

    /// A clip role that no actor holds is saved with a zero name. The original
    /// skips it on load, as well as a name that the graph does not declare.
    #[test]
    #[cfg(native_stubs)]
    fn a_clip_role_without_an_actor_is_restored_and_written_back() -> Result<()> {
        use oh_formats::save_native::{sacs, sacs::Layer, write, NativePayload};
        let driver = fixture()?;
        let DriverSource::Saved(mut saved) = driver.source else {
            panic!("expected saved driver");
        };
        let bindings = vec![(22, 22), (0, 0xd78_1541), (24, 5)];
        saved.actors[0].track.layers = vec![Layer {
            id: 7,
            value: 1,
            flags: [0; 3],
            bindings: bindings.clone(),
        }];
        let state = SavedDriver::new(saved, driver.graph)?
            .persisted(|_| None)
            .context("a saved driver has a state")?;
        let bytes = write::driver(&state)?;
        let read = sacs::parse_driver(NativePayload {
            type_id: sacs::DRIVER_TYPE,
            bytes: &bytes,
        })?;
        assert_eq!(read.actors[0].track.layers[0].bindings, bindings);
        Ok(())
    }

    #[test]
    fn runtime_drivers_share_declarations_and_start_with_independent_state() -> Result<()> {
        let saved = fixture()?;
        let key = Tgi {
            type_id: GRAPH_TYPE,
            group: 0,
            instance: 1,
        };
        let mut first = SavedDriver::new_runtime(key, Arc::clone(&saved.graph), -1);
        let mut second = SavedDriver::new_runtime(key, Arc::clone(&saved.graph), 0);
        for (driver, priority) in [(&first, -2), (&second, 0)] {
            assert!(Arc::ptr_eq(&saved.graph, &driver.graph));
            assert!(matches!(
                driver.source,
                DriverSource::Runtime { key: graph_key, _priority, .. }
                    if graph_key == key && _priority == priority
            ));
            assert!(driver.has_actor(22));
            assert!(driver.bindings.is_empty());
            assert_eq!(driver.num_params(), 0);
            assert!(!driver.queue_valid());
            assert!(driver.filters.is_empty());
        }

        first.set_actor(22, 802);
        first.set_param(10, 98);
        first.update_event_filter(22, 2, 0, 0);
        assert_eq!(saved.bindings[&22], 801);
        assert_eq!(first.bindings[&22], 802);
        assert_eq!(first.param(10), 98);
        assert!(second.bindings.is_empty());
        assert_eq!(second.param(10), 17);
        assert!(second.filters.is_empty());
        Ok(())
    }

    fn facial_idle_graph(empty: bool) -> Arc<GraphDefinitions> {
        Arc::new(GraphDefinitions {
            flags: 0,
            clip_names: Default::default(),
            transitions: Default::default(),
            priority: 0,
            overlay: 0,
            name: 0,
            actors: [FACIAL_IDLE_ACTOR].into(),
            parameters: BTreeMap::new(),
            states: [ENTER_STATE].into(),
            empty_states: empty.then_some(ENTER_STATE).into_iter().collect(),
            play_states: Default::default(),
        })
    }

    #[test]
    fn empty_initial_enter_becomes_active_only_during_update() {
        let mut driver = SavedDriver::new_runtime(FACIAL_IDLE, facial_idle_graph(true), -2);
        driver.set_actor(FACIAL_IDLE_ACTOR, 123);
        let is_live = |guid| guid == 123;
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            Some(true),
        );
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            Some(false),
        );
        assert!(matches!(
            driver.source,
            DriverSource::Runtime {
                active: None,
                pending: Some(_),
                ..
            }
        ));
        assert!(driver.apply_initial_enter(is_live));
        assert!(matches!(
            driver.source,
            DriverSource::Runtime {
                active: Some(Entry {
                    state: ENTER_STATE,
                    ..
                }),
                pending: None,
                ..
            }
        ));
        assert!(!driver.apply_initial_enter(is_live));
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            None,
        );
    }

    #[test]
    #[allow(unsafe_code)]
    fn entering_a_play_state_starts_its_clips_on_bound_actors_during_update() -> Result<()> {
        use crate::saved_event_queues::{create, release, retain};
        use oh_formats::save_native::sacs::PlayNode;
        const ACTOR: u32 = 0xf94f_d9b6;
        const POSE: u32 = 0x60e2_831a;
        let clip = Tgi {
            type_id: 0x6b20_c4f3,
            group: 0,
            instance: 0x5505_54d6_d614_6e2e,
        };
        let graph = Arc::new(GraphDefinitions {
            flags: 0,
            clip_names: Default::default(),
            transitions: Default::default(),
            priority: 0,
            overlay: 0,
            name: 0,
            actors: [ACTOR].into(),
            parameters: BTreeMap::new(),
            states: [POSE, ENTER_STATE].into(),
            empty_states: [ENTER_STATE].into(),
            play_states: [(
                POSE,
                vec![PlayNode {
                    clip,
                    actor: Some(ACTOR),
                    flags: 0x20e7,
                }],
            )]
            .into(),
        });
        let key = Tgi {
            instance: 1,
            ..FACIAL_IDLE
        };
        let mut driver = SavedDriver::new_runtime(key, Arc::clone(&graph), -2);
        let is_live = |guid| guid == 77;
        // Unbound actor, an empty state outside the facial idle graph and
        // a dead object are not proven entries.
        assert_eq!(driver.queue_initial_enter(ACTOR, POSE, is_live), None);
        driver.set_actor(ACTOR, 77);
        assert_eq!(
            driver.queue_initial_enter(ACTOR, ENTER_STATE, is_live),
            None
        );
        assert_eq!(driver.queue_initial_enter(ACTOR, POSE, |_| false), None);
        assert_eq!(driver.queue_initial_enter(ACTOR, POSE, is_live), Some(true));
        assert!(matches!(
            &driver.source,
            DriverSource::Runtime { active: None, clips, .. } if clips.is_empty()
        ));
        assert!(driver.apply_initial_enter(is_live));
        assert!(matches!(
            &driver.source,
            DriverSource::Runtime { active: Some(Entry { state: POSE, .. }), clips, .. } if clips == &[(clip, 77)]
        ));
        assert_eq!(driver.queue_initial_enter(ACTOR, POSE, is_live), None);

        // The object must still be live when the update commits the entry.
        let mut gone = SavedDriver::new_runtime(key, Arc::clone(&graph), -2);
        gone.set_actor(ACTOR, 77);
        assert_eq!(gone.queue_initial_enter(ACTOR, POSE, is_live), Some(true));
        assert!(!gone.apply_initial_enter(|_| false));
        assert!(matches!(
            gone.source,
            DriverSource::Runtime { active: None, .. }
        ));

        // The managed wrapper's sink subscribes only to messages on acquire.
        let mut with_sink = SavedDriver::new_runtime(key, graph, -2);
        let queue = create(std::ptr::null_mut());
        with_sink.attach_queue(retain(queue));
        release(queue);
        with_sink.update_event_filter(0, MESSAGE_EVENT, 0, 1);
        with_sink.set_actor(ACTOR, 77);
        assert_eq!(
            with_sink.queue_initial_enter(ACTOR, POSE, is_live),
            Some(true)
        );
        assert!(with_sink.apply_initial_enter(is_live));
        Ok(())
    }

    #[test]
    fn entering_a_play_state_replaces_the_restored_actor_animation() -> Result<()> {
        use oh_formats::save_native::sacs::PlayNode;
        let clip = Tgi {
            type_id: 0x6b20_c4f3,
            group: 0,
            instance: 9,
        };
        let graph = Arc::new(GraphDefinitions {
            flags: 0,
            clip_names: Default::default(),
            transitions: Default::default(),
            priority: 0,
            overlay: 0,
            name: 4,
            actors: [22, 23].into(),
            parameters: BTreeMap::new(),
            states: [1].into(),
            empty_states: Default::default(),
            play_states: [(
                1,
                vec![PlayNode {
                    clip,
                    actor: Some(22),
                    flags: 0,
                }],
            )]
            .into(),
        });
        let is_live = |guid| guid == 801;

        // The restored driver already plays state 1 on actor 22; entering it
        // again resets that actor, as the original does.
        let mut driver = fixture()?;
        driver.graph = Arc::clone(&graph);
        assert_eq!(driver.queue_initial_enter(22, 1, is_live), Some(true));
        assert!(matches!(
            driver.source,
            DriverSource::Runtime {
                _priority: 10000,
                pending: Some(_),
                active: None,
                ..
            }
        ));
        assert!(driver.apply_initial_enter(is_live));
        assert!(matches!(
            &driver.source,
            DriverSource::Runtime { active: Some(Entry { state: 1, .. }), clips, .. } if clips == &[(clip, 801)]
        ));
        // A direct entry activates only the named actor.
        assert_eq!(driver.request(23, 1, 0, &mut Frame::default()), -1);

        // Another restored actor with saved state is not reset by the entry.
        let mut busy = fixture()?;
        busy.graph = graph;
        if let DriverSource::Saved(saved) = &mut busy.source {
            saved.actors.push(Actor {
                name: 23,
                version: 0,
                object: 0,
                extra_options: vec![],
                extension: None,
                states: [1, 0, 0, 0, 0, 0],
                flags: 0,
                control: 0,
                queued_states: vec![],
                operations: vec![],
                track: Track {
                    flags: [0; 2],
                    options: vec![],
                    layers: vec![],
                    counter: 0,
                },
            });
        }
        assert_eq!(busy.queue_initial_enter(22, 1, is_live), None);
        assert!(matches!(busy.source, DriverSource::Saved(_)));
        Ok(())
    }

    #[test]
    #[allow(unsafe_code)]
    fn initial_enter_rejects_unproved_graphs_and_rechecks_side_effects() -> Result<()> {
        use crate::saved_event_queues::{create, release, retain};

        let is_live = |guid| guid == 123 || guid == 124;
        let mut saved = fixture()?;
        assert_eq!(saved.queue_initial_enter(22, 1, is_live), None);
        let graph = facial_idle_graph(true);
        let mut wrong_key = SavedDriver::new_runtime(
            Tgi {
                instance: FACIAL_IDLE.instance + 1,
                ..FACIAL_IDLE
            },
            Arc::clone(&graph),
            -2,
        );
        wrong_key.set_actor(FACIAL_IDLE_ACTOR, 123);
        assert_eq!(
            wrong_key.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            None
        );

        let mut nonempty = SavedDriver::new_runtime(FACIAL_IDLE, facial_idle_graph(false), -2);
        nonempty.set_actor(FACIAL_IDLE_ACTOR, 123);
        assert_eq!(
            nonempty.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            None
        );

        let mut driver = SavedDriver::new_runtime(FACIAL_IDLE, graph, -2);
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            None
        );
        driver.set_actor(FACIAL_IDLE_ACTOR, 123);
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, 0, is_live),
            None
        );
        assert_eq!(driver.queue_initial_enter(0, ENTER_STATE, is_live), None);
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, |_| false),
            None
        );
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            Some(true)
        );
        driver.set_actor(FACIAL_IDLE_ACTOR, 124);
        assert!(!driver.apply_initial_enter(is_live));
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            Some(false)
        );
        assert!(!driver.apply_initial_enter(|guid| guid == 123));
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            Some(false)
        );
        let queue = create(std::ptr::null_mut());
        driver.attach_queue(retain(queue));
        release(queue);
        // A sink that only takes messages still receives nothing; one that
        // takes animation-done events may observe the entry.
        driver.update_event_filter(0, MESSAGE_EVENT, 0, 1);
        driver.update_event_filter(0x50, 5, 0, 1);
        assert!(!driver.apply_initial_enter(is_live));
        assert_eq!(
            driver.queue_initial_enter(FACIAL_IDLE_ACTOR, ENTER_STATE, is_live),
            None
        );
        assert!(matches!(
            driver.source,
            DriverSource::Runtime {
                active: None,
                pending: Some(_),
                ..
            }
        ));
        // The pass through the graph takes the entry over.
        driver.promote_entry();
        assert!(driver.pending_entry().is_none() && driver.needs_update());
        Ok(())
    }

    #[test]
    #[allow(unsafe_code)]
    fn wildcard_matches_consume_all_matching_one_shots_and_deliver_only_once() -> Result<()> {
        use crate::saved_event_queues::{create, release, retain};
        let mut driver = fixture()?;
        driver.update_event_filter(0, 3, 0, 0);
        driver.update_event_filter(0x50, 0, 10, 0);
        driver.update_event_filter(0x50, 3, 10, 1);
        driver.update_event_filter(0x51, 3, 0, 0);
        driver.update_event_filter(0, 3, 11, 0);
        let mut out = Vec::new();
        driver.emit(&mut out, 3, 10);
        assert!(out.is_empty());
        assert_eq!(driver.filters.len(), 5);
        let handle = create(std::ptr::null_mut());
        driver.attach_queue(retain(handle));
        driver.emit(&mut out, 3, 10);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].key, [0x50, 3, 10]);
        assert_eq!(driver.filters.len(), 3);
        driver.emit(&mut out, 4, 10);
        driver.emit(&mut out, 3, 10);
        driver.emit(&mut out, 3, 11);
        driver.emit(&mut out, 3, 11);
        assert_eq!(out.len(), 3);
        assert_eq!(out[1].key, [0x50, 3, 10]);
        assert_eq!(out[2].key, [0x50, 3, 11]);
        assert_eq!(driver.filters.len(), 2);
        release(handle);
        Ok(())
    }

    #[test]
    fn event_filters_preserve_order_and_remove_only_the_first_matching_entry() -> Result<()> {
        let mut driver = fixture()?;
        assert!(!driver.queue_valid());
        driver.attach_queue(None);
        assert!(!driver.queue_valid());

        driver.update_event_filter(0, 2, 0, 0);
        driver.update_event_filter(0, 2, 0, 1);
        driver.update_event_filter(9, 2, 0, 0);
        driver.update_event_filter(0, 2, 0, 4);
        driver.update_event_filter(0, 2, 0, 2);

        assert_eq!(
            driver.filters,
            [
                EventFilter {
                    key: [0, 2, 0],
                    one_shot: false
                },
                EventFilter {
                    key: [9, 2, 0],
                    one_shot: true
                },
            ]
        );
        Ok(())
    }

    #[test]
    #[allow(unsafe_code)]
    fn queue_reference_survives_public_handle_release_and_is_replaced() -> Result<()> {
        use crate::saved_event_queues::{create, release, retain};

        let mut driver = fixture()?;
        // Null is the supported callback-free form and has no COM pointer to dereference.
        let first = create(std::ptr::null_mut());
        let second = create(std::ptr::null_mut());
        let queue = retain(first).context("first test queue")?;
        let old = Arc::downgrade(&queue);
        driver.attach_queue(Some(queue));
        release(first);
        assert!(retain(first).is_none());
        assert!(driver.queue_valid());
        assert!(old.upgrade().is_some());

        driver.attach_queue(retain(second));
        release(second);
        assert!(driver.queue_valid());
        assert!(old.upgrade().is_none());
        driver.attach_queue(None);
        assert!(!driver.queue_valid());
        Ok(())
    }

    #[test]
    fn parameter_read_order_survives_replacement_and_missing_slots() -> Result<()> {
        let mut d = fixture()?;
        let index = d.num_params();
        assert_eq!(d.parameter_value(13), Parameter::Unopened);
        d.set_param(13, 25);
        d.set_param_text(13, Some(&[65]))?;
        assert_eq!(d.parameter_name(index), Some(13));
        assert_eq!(d.parameter_value(13), Parameter::Text(String::from("A")));
        // A slot name can end in the text, but not in a value known by its hash.
        assert_eq!(d.ik_endings(&[(5, 13)]), (vec![(5, "A".into())], None));
        d.set_param(13, 25);
        assert!(d.ik_endings(&[(5, 13)]).1.is_some());
        assert_eq!(d.ik_endings(&[(5, 99)]), (Vec::new(), None));
        d.set_param(13, 0);
        assert_eq!(d.parameter_value(13), Parameter::Hash(14));
        assert_eq!(d.num_params(), index + 1);
        Ok(())
    }

    #[test]
    fn text_parameter_uses_case_insensitive_fnv1_and_hex_literals() -> Result<()> {
        let units = |value: &str| value.encode_utf16().collect::<Vec<_>>();
        assert_eq!(text_number(&units("ABC"))?, 0x439c_2f4b);
        assert_eq!(
            text_number(&units("ABC\0ignored"))?,
            text_number(&units("abc"))?
        );
        assert_eq!(text_number(&units("ID: 0x1aF123456 end"))?, 0x1af1_2345);
        assert!(text_number(&units("☃")).is_err());
        Ok(())
    }
}
