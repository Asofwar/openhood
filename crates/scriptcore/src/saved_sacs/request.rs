//! Stateful request and animation phases of the SACS driver.

use super::*;
#[cfg(test)]
use oh_formats::save_native::sacs::ClipSource;
use oh_formats::save_native::sacs::{Action, State};
use std::collections::{BTreeSet, VecDeque};

#[cfg(native_stubs)]
mod snapshot;

const CLEAR: u32 = 1;
const INTERRUPT: u32 = 2;
const SHORTEST: u32 = 4;
const WAIT_BRIDGE: u32 = 0x20;
const NORMAL: u32 = 0x40;
const DUPLICATE: u32 = 0x80;
const REENTER: u32 = 0x100;
const NO_WAIT: u32 = 0x400;
const INTERRUPT_LOCAL: u32 = 0x800;
const RESET: u32 = 0x6629_5bc8;
const GROUP_ACTOR: u32 = 0x4220_7261;

const LOOP: u32 = 8;
const ONE_SHOT: u32 = 16;
const KEEP_RETURN: u32 = 32;
const SYNC: u32 = 64;
const CONTROL_ACTIVE_ACTORS: u32 = 1;

#[derive(Default)]
pub(crate) struct Frame {
    pub events: Vec<Event>,
    pub changes: Vec<TrackChange>,
    pub retired_props: Vec<u64>,
    #[cfg(native_stubs)]
    pub changed: BTreeSet<u64>,
    pub bridge: Option<(u32, u32)>,
    pub release: Vec<Bridge>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Bridge {
    Live(u32, u32),
    Saved(usize, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TrackChange {
    StopAll {
        object: u64,
    },
    Stop {
        object: u64,
        priority: u32,
    },
    Play {
        object: u64,
        priority: u32,
        clip: Tgi,
        speed: f32,
        flags: u32,
        ticket: Arc<ActiveClip>,
    },
}

#[derive(Clone, Copy, Debug)]
struct Request {
    state: u32,
    flags: u32,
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
    tracks: BTreeMap<(u64, u32), std::sync::Weak<ActiveClip>>,
    callbacks: Vec<(u32, Bridge)>,
    dirty: bool,
}

impl Playback {
    fn from_saved(actor: &oh_formats::save_native::sacs::Actor) -> Self {
        let [current, last_played, loop_state, target, returning, pending] = actor.states;
        Self {
            current,
            last_played,
            loop_state,
            pending,
            destination: (target != 0).then_some(Request {
                state: target,
                flags: actor.flags,
            }),
            returning,
            queue: actor
                .queued_states
                .iter()
                .map(|&(state, flags)| Request { state, flags })
                .collect(),
            control: actor.control,
            playing: matches!(actor.control, 1..=3 | 7),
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
}

impl SavedDriver {
    fn playback(&self, actor: u32) -> Playback {
        match &self.source {
            DriverSource::Saved(saved) => saved
                .actors
                .iter()
                .find(|a| a.name == actor)
                .map(Playback::from_saved)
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

    fn take_playback(&mut self, actor: u32) -> Playback {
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
                .any(|a| a.name == actor && (a.states[0] != 0 || a.states[3] != 0)),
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
            p.playing = false;
        } else if !pause && p.control == 6 {
            p.control = 0;
            // A saved suspended actor can already be between two graph edges.
            p.dirty |= (p.pending != 0 && self.pending_entry() != Some(name)
                || p.destination.is_some())
                && !p.destination.is_some_and(|r| r.flags & WAIT_BRIDGE != 0);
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
        self.actors.values().any(|p| p.dirty && p.control != 6)
    }

    pub(crate) fn ready(&self) -> bool {
        self.actors.values().any(|p| {
            p.dirty
                && p.control != 6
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
        scheduled
    }

    fn start(&mut self, actor: u32, playback: &mut Playback, request: Request, out: &mut Frame) {
        playback.destination = Some(request);
        playback.dirty = request.flags & WAIT_BRIDGE == 0;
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
    pub(crate) fn enter(&mut self, actor: u32, state: u32, out: &mut Frame) -> bool {
        if !self.graph.states.contains(&state) {
            if self.has_actor(actor) {
                self.emit(&mut out.events, 1, (-3_i32) as u32);
            }
            return true;
        }
        let Some(definition) = self.graph.transitions.get(&state) else {
            return false;
        };
        if !self.has_actor(actor) {
            for name in self.graph.actors.clone() {
                if !self.enter(name, state, out) {
                    return false;
                }
            }
            return true;
        }
        self.select_entry_actor(actor, definition.flags);
        if let Some(object) = self.release_role(actor) {
            out.retired_props.push(object);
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
        true
    }

    pub(crate) fn request(&mut self, actor: u32, state: u32, flags: u32, out: &mut Frame) -> i32 {
        if state == RESET {
            out.retired_props.extend(self.take_props());
            for object in self.bindings.values().copied().filter(|&guid| guid != 0) {
                out.changes.push(TrackChange::StopAll { object });
            }
            self.actors = self
                .graph
                .actors
                .iter()
                .map(|&name| (name, Playback::default()))
                .collect();
            return 0;
        }
        if actor == 0 {
            if self.selected_actor != 0 {
                return self.request(self.selected_actor, state, flags, out);
            }
            let mut result = 0;
            for actor in self.graph.actors.clone() {
                let active = self
                    .actors
                    .get(&actor)
                    .is_some_and(|p| p.current != 0 || p.pending != 0)
                    || (!self.actors.contains_key(&actor) && {
                        let p = self.playback(actor);
                        p.current != 0 || p.pending != 0
                    });
                if active {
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
        if let Some((handle, name)) = out.bridge {
            playback.callbacks.push((state, Bridge::Live(handle, name)));
        }
        if playback.destination.is_none() && playback.loop_state == state
            || flags & DUPLICATE == 0 && playback.destination.is_some_and(|r| r.state == state)
        {
            return 0;
        }
        let priority = flags as i32 / 0x1000;
        if priority != 0 {
            match &mut self.source {
                DriverSource::Saved(saved) => saved.priority = Some(priority),
                DriverSource::Runtime { _priority, .. } => *_priority = priority,
            }
        }
        let from = if playback.loop_state != 0 {
            playback.loop_state
        } else if playback.current != 0 {
            playback.current
        } else {
            playback.pending
        };
        if from == state && flags & REENTER == 0 {
            Self::notify_bridge(playback, state, false, out);
            self.emit(&mut out.events, 3, state);
            self.emit(&mut out.events, 5, actor);
            return 0;
        }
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
            if playback.current != 0 {
                playback.pending = next_edge(&self.graph, from, state, flags).unwrap_or(0);
                playback.loop_state = 0;
            }
        }
        0
    }
}

/// Search the authored graph in declaration order. A request can choose an
/// explicit self edge, while other paths must make progress through the graph.
fn next_edge(graph: &GraphDefinitions, from: u32, target: u32, flags: u32) -> Option<u32> {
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
            if seen.insert(next)
                && (flags & SHORTEST != 0
                    || graph
                        .transitions
                        .get(&next)
                        .is_some_and(|s| s.flags & 1 == 0))
            {
                queue.push_back((next, step));
            }
        }
    }
    None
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
        self.advance_in(out, &mut (is_live, random))
    }

    /// A pass consumes one pending state per actor. A decision can nominate
    /// the next state but must not recursively enter it on the same pass.
    pub(crate) fn advance_in(&mut self, out: &mut Frame, scene: &mut dyn props::Scene) -> bool {
        use std::ops::Bound::{Excluded, Unbounded};
        let mut ok = true;
        // Keep every other actor visible to decisions, even if it runs later.
        let mut start = Unbounded;
        while let Some((&actor, _)) = self
            .actors
            .range((start, Unbounded))
            .find(|(_, p)| p.dirty && p.control != 6)
        {
            start = Excluded(actor);
            let mut playback = self.take_playback(actor);
            if !self.advance_actor(actor, &mut playback, out, scene) {
                playback.dirty = false;
                ok = false;
            }
            self.actors.insert(actor, playback);
        }
        ok
    }

    fn advance_actor(
        &mut self,
        actor: u32,
        p: &mut Playback,
        out: &mut Frame,
        scene: &mut dyn props::Scene,
    ) -> bool {
        let flags = p.destination.map_or(NORMAL, |r| r.flags);
        let graph = Arc::clone(&self.graph);
        if p.playing && !p.tracks.is_empty() {
            p.tracks.retain(|_, track| track.strong_count() != 0);
            if p.tracks.is_empty() {
                self.finish_wait(actor, p, &graph, out);
            }
        } else if p.playing {
            // A restored actor can carry the playing word without any clip
            // of this session behind it. Nothing remains to wait for: it
            // completes like a finished clip, or an interrupt just ends it.
            self.trace_restored_wait(actor, p);
            if flags & (INTERRUPT | NO_WAIT) == 0 {
                self.finish_wait(actor, p, &graph, out);
            } else {
                p.playing = false;
            }
        }
        if p.playing && flags & (INTERRUPT | NO_WAIT) == 0 {
            self.emit(&mut out.events, 4, self.actor_id(actor));
            self.emit(&mut out.events, 4, p.current);
            return true;
        }
        if p.pending == 0 {
            if let Some(request) = p.destination {
                p.pending = next_edge(&graph, p.current, request.state, flags).unwrap_or(0);
            }
        }
        if p.pending == 0 {
            p.dirty = false;
            return true;
        }
        let Some(state) = graph.transitions.get(&p.pending) else {
            self.emit(&mut out.events, 1, (-7_i32) as u32);
            return false;
        };
        if state.flags & SYNC == 0 {
            self.selected_actor = 0;
        }
        let mut changes = Vec::new();
        let Some(next) = self.decide_in(actor, state, &mut changes, scene) else {
            self.emit(&mut out.events, 1, (-7_i32) as u32);
            return false;
        };
        p.current = std::mem::take(&mut p.pending);
        Self::notify_bridge(p, p.current, state.flags & ONE_SHOT != 0, out);
        if flags & INTERRUPT != 0 {
            for (object, priority) in std::mem::take(&mut p.tracks).into_keys() {
                out.changes.push(TrackChange::Stop { object, priority });
            }
            p.playing = false;
        }
        if let Some(destination) = &mut p.destination {
            destination.flags &= !INTERRUPT;
        }
        if p.destination.is_some_and(|r| r.state == p.current) {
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
        if state.flags & LOOP != 0 && p.destination.is_none() {
            p.loop_state = p.current;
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
                    p.tracks.insert((object, priority), Arc::downgrade(ticket));
                    p.playing = true;
                }
                TrackChange::Stop { object, priority } => {
                    p.tracks.remove(&(object, priority));
                    p.playing = !p.tracks.is_empty();
                }
                TrackChange::StopAll { .. } => unreachable!(),
            }
            out.changes.push(change);
        }
        p.pending = next
            .or_else(|| {
                let target = p.destination.map(|r| r.state).unwrap_or(p.loop_state);
                if target == 0 {
                    return None;
                }
                next_edge(
                    &graph,
                    p.current,
                    target,
                    p.destination.map_or(NORMAL, |r| r.flags),
                )
            })
            .unwrap_or(0);
        if state.flags & 0x3f != 0 {
            self.emit(&mut out.events, 3, p.current);
            if !p.playing {
                self.done(actor, state, out);
            }
        }
        p.dirty = (p.pending != 0 || p.playing)
            && !p.destination.is_some_and(|r| r.flags & WAIT_BRIDGE != 0);
        if !p.dirty && p.destination.is_none() && p.loop_state == 0 {
            self.emit(&mut out.events, 11, self.actor_id(actor));
            self.emit(&mut out.events, 11, p.current);
        }
        true
    }

    fn finish_wait(
        &mut self,
        actor: u32,
        p: &mut Playback,
        graph: &GraphDefinitions,
        out: &mut Frame,
    ) {
        p.playing = false;
        if let Some(state) = graph
            .transitions
            .get(&p.current)
            .filter(|state| state.flags & 0x3f != 0)
        {
            self.done(actor, state, out);
        }
        if p.destination.is_none() && p.loop_state == 0 && p.pending == 0 {
            self.emit(&mut out.events, 11, self.actor_id(actor));
            self.emit(&mut out.events, 11, p.current);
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
            && flags & NO_WAIT == 0
            && self.queue_valid()
            && self.has_one_shot_filter([0, 8, state])
            && !self.needs_update()
            && !out
                .events
                .iter()
                .any(|event| event.key[1] == 11 || (event.key[1] == 3 && event.key[2] == state))
    }

    /// Names a restored wait that no clip of this session can end.
    fn trace_restored_wait(&self, actor: u32, p: &Playback) {
        #[cfg(native_stubs)]
        if crate::saved_native_reader::sacs::query_trace() {
            let graph = self.definition().0;
            eprintln!(
                "SACS_RESTORED_WAIT graph={:08X}:{:08X}:{:016X} actor={actor:08X} current={:08X} pending={:08X} control={} destination={:?}",
                graph.type_id, graph.group, graph.instance, p.current, p.pending, p.control,
                p.destination.map(|r| (r.state, r.flags))
            );
        }
        #[cfg(not(native_stubs))]
        let _ = (actor, p);
    }

    fn done(&mut self, actor: u32, state: &State, out: &mut Frame) {
        let overlay = if state.overlay == 6 {
            self.graph.overlay
        } else {
            state.overlay
        };
        self.emit(&mut out.events, 7, overlay);
        let id = if self.actor_id(actor) == GROUP_ACTOR {
            0
        } else {
            actor
        };
        self.emit(&mut out.events, 5, id);
    }

    /// The prepass records the execution queue. A node stays in the pending
    /// set until after its links are added, but can be queued again later.
    fn select_actions(&self, state: &State, random: &mut impl FnMut() -> f64) -> Option<Vec<u32>> {
        // Bound repeated visits on malformed graphs or a random cycle that
        // never takes its exit. First visits always fit regardless of size.
        const MAX_REVISITS: usize = 1 << 16;
        let limit = state.nodes.len().saturating_add(MAX_REVISITS);
        let mut selected = state.roots.clone();
        let mut pending = selected.iter().copied().collect::<BTreeSet<_>>();
        let mut cursor = 0;
        while let Some(&reference) = selected.get(cursor) {
            let links: &[u32] = match state.nodes.get(&reference)? {
                Action::Next(target) => {
                    if !self.graph.states.contains(target) {
                        return None;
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
                        .or_else(|| self.graph.parameters.get(parameter))?;
                    cases
                        .iter()
                        .find(|(id, _)| id == value)
                        .map_or(&[][..], |(_, links)| links.as_slice())
                }
                Action::Random { choices, .. } => {
                    let sum = choices.iter().try_fold(0., |acc, (bits, _)| {
                        let weight = f32::from_bits(*bits);
                        (weight.is_finite() && weight >= 0.).then_some(acc + f64::from(weight))
                    })?;
                    let mut value = random() * sum;
                    let (_, links) = choices.iter().find(|(bits, _)| {
                        value -= f64::from(f32::from_bits(*bits));
                        value < 0.
                    })?;
                    links
                }
            };
            // Native hash buckets depend on process-local pointer values.
            // Keep file order as the stable tie-break for pending peers.
            selected.extend(links.iter().copied().filter(|id| pending.insert(*id)));
            if selected.len() > limit {
                return None;
            }
            pending.remove(&reference);
            cursor += 1;
        }
        Some(selected)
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
    }

    fn decide_in(
        &mut self,
        owner: u32,
        state: &State,
        changes: &mut Vec<TrackChange>,
        scene: &mut dyn props::Scene,
    ) -> Option<Option<u32>> {
        let mut mirrored = self.mirrored.clone();
        let mut staged = Vec::new();
        let mut next = None;
        let selected = self.select_actions(state, &mut || scene.random())?;
        let mut props = props::Props::new(scene);
        for reference in selected {
            match state.nodes.get(&reference)? {
                Action::Next(target) => next = Some(*target),
                Action::Select { .. } | Action::Random { .. } => {}
                Action::Prop {
                    actor,
                    parameter,
                    resource,
                    ..
                } => {
                    if let Some(actor) = actor.filter(|&actor| self.can_control(owner, actor)) {
                        props.bind(self, owner, actor, *parameter, *resource)?;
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
                    mask,
                    flags,
                    priority,
                    speed,
                    ..
                } => {
                    let actor = actor.unwrap_or(owner);
                    if !self.can_control(owner, actor) {
                        continue;
                    }
                    let Some(object) = props.live_binding(self, actor) else {
                        // Play and Stop need a target, but a declared role can
                        // be vacant. Its links already took part in selection.
                        if !self.has_actor(actor) {
                            return None;
                        }
                        continue;
                    };
                    let priority = self.animation_priority(*flags, *priority);
                    let change = if let Some(clip) = clip {
                        let speed = f32::from_bits(*speed);
                        if !speed.is_finite() {
                            return None;
                        }
                        TrackChange::Play {
                            object,
                            priority,
                            clip: self.resolve_clip(owner, actor, *flags, clip, |key| {
                                #[cfg(native_stubs)]
                                if let Some(installed) =
                                    crate::resources::installed_resource_exists(key)
                                {
                                    return installed || crate::save_resource_scope::contains(key);
                                }
                                // Without a mounted catalog the graph can still
                                // select its primary key. Playback checks it again.
                                let _ = key;
                                true
                            })?,
                            speed,
                            flags: *flags,
                            ticket: Arc::new(ActiveClip {
                                mirrored: mirrored.contains(&actor),
                                mask: *mask,
                            }),
                        }
                    } else {
                        TrackChange::Stop { object, priority }
                    };
                    if matches!(change, TrackChange::Play { .. }) && props.lacks_animation(object) {
                        continue;
                    }
                    staged.push(change);
                }
            }
        }
        props.commit(self);
        self.mirrored = mirrored;
        changes.extend(staged);
        Some(next)
    }
}

#[cfg(test)]
mod tests;
