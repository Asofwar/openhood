use std::{
    collections::{BTreeMap, VecDeque},
    fmt::Display,
    time::Duration,
};

use anyhow::{ensure, Context, Result};
use glam::{Vec2, Vec3};
use oh_anim::demo::Motion;
use oh_world::action::{Change, Snapshot, STATE_MAX};

use crate::{
    attendance::Presence,
    clock::{GameClock, GameSpeed},
    locomotion::{TickClock, WalkFrame, Walker},
    navigation::{Location, Navigation, RouteError},
    needs::{self, Decision, NeedEvent, NeedEventKind, NeedValues, NeedsProfile},
    social::{SocialAction, SocialOutcome},
};

mod checkpoint;
mod skills;
mod social;
mod work_school;
pub use checkpoint::SceneCheckpoint;
use skills::Gardening;
pub use skills::{GardeningProgress, SkillEvent};
use social::{PeerStatus, SocialProgress, SocialState};
use work_school::Commitment;
pub use work_school::{AttendanceRecord, AttendanceSnapshot};

/// Stable identifier of a submitted request, unique within one scene.
pub type Ticket = u64;

/// Player commands take priority over requests from the needs policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Origin {
    Player,
    Autonomous,
}

/// Authored sound cue emitted when an animation reaches contact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    Bench,
    Watering,
}

/// Spatial audio requests emitted by the fixed-step simulation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioEvent {
    pub tick: u64,
    pub actor: u32,
    pub source: [f32; 3],
    pub kind: AudioEventKind,
}

/// Cue, foot contact or cancellation of a single interaction's sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioEventKind {
    Step,
    Interaction { cue: Cue, ticket: Ticket },
    Stop(Ticket),
}

/// Authored definition of an interaction and its presentation.
#[derive(Clone, Copy)]
pub struct Action {
    pub id: u32,
    pub motion: Motion,
    pub ticks: u16,
    pub cue_tick: u16,
    pub cue: Cue,
    pub source: &'static str,
}

/// One placed object and its authored approach/animation positions.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionTarget {
    pub id: u32,
    pub action: u32,
    pub approaches: Vec<Location>,
    pub facing: [f32; 2],
    /// Authored pose anchor as world X, vertical offset above the approach, world Z.
    pub anchor: Option<[f32; 3]>,
    pub care: u8,
}

/// Phase of the request currently owned by an actor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Approaching,
    Executing,
}

/// Final result of one submitted request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Cancelled,
    TargetRemoved,
    Busy,
    WrongAction,
    Unreachable(RouteError),
    ScriptFailed,
    AnimationFailed,
}

/// Lifecycle notification emitted on a simulation tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    Approaching,
    Started { motion: Motion, ticks: u16 },
    Sound(Cue),
    Finished(Outcome),
}

/// A deterministic queue event with stable actor, action, target and request identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub tick: u64,
    pub ticket: Ticket,
    pub actor: u32,
    pub action: u32,
    pub target: u32,
    pub kind: EventKind,
    pub origin: Origin,
    pub detail: Option<String>,
}

/// An action request addressed to an object or another actor.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum RequestAction {
    Object(u32),
    Social(SocialAction),
}

/// The public queue entry used to display and cancel a request by ticket.
pub struct RequestSnapshot {
    pub ticket: Ticket,
    pub action: RequestAction,
    pub target: u32,
    pub phase: Option<Phase>,
    pub cancelled: bool,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Request {
    ticket: Ticket,
    action: RequestAction,
    target: u32,
    cancelled: bool,
    origin: Origin,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum Progress {
    Routing,
    Running { start: u64, effect: Change },
    Social(SocialProgress),
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Active {
    request: Request,
    progress: Progress,
}

struct Actor {
    walker: Walker,
    values: NeedValues,
    needs: Option<needs::Runtime>,
    active: Option<Active>,
    pending: VecDeque<Request>,
    commitment: Option<Commitment>,
    gardening: Option<Gardening>,
}

struct World {
    actions: BTreeMap<u32, Action>,
    targets: BTreeMap<u32, ActionTarget>,
    reservations: BTreeMap<u32, (u32, Ticket)>,
    social: SocialState,
    events: Vec<Event>,
    need_events: Vec<NeedEvent>,
    audio_events: VecDeque<AudioEvent>,
    skill_events: Vec<SkillEvent>,
    tick: u64,
}

/// Simulation owning action queues, movable actors and exclusive target reservations.
pub struct InteractionScene {
    actors: BTreeMap<u32, Actor>,
    tick_order: Vec<u32>,
    world: World,
    clock: TickClock,
    calendar: Option<GameClock>,
    attendance_events: Vec<AttendanceRecord>,
    next_ticket: Ticket,
}

impl InteractionScene {
    /// Registers authored definitions before ticking a scene.
    pub fn new(actions: &[Action]) -> Result<Self> {
        let mut definitions = BTreeMap::new();
        for &action in actions {
            ensure!(
                action.id > 0
                    && action.ticks > 0
                    && action.cue_tick < action.ticks
                    && definitions.insert(action.id, action).is_none(),
                "invalid or duplicate action {}",
                action.id
            );
        }
        Ok(Self {
            actors: BTreeMap::new(),
            tick_order: Vec::new(),
            world: World {
                actions: definitions,
                targets: BTreeMap::new(),
                reservations: BTreeMap::new(),
                social: SocialState::default(),
                events: Vec::new(),
                need_events: Vec::new(),
                audio_events: VecDeque::new(),
                skill_events: Vec::new(),
                tick: 0,
            },
            clock: TickClock::default(),
            calendar: None,
            attendance_events: Vec::new(),
            next_ticket: 1,
        })
    }

    /// Adds a walker with its initial bounded energy.
    pub fn add_actor(&mut self, id: u32, walker: Walker, energy: u8) -> Result<()> {
        ensure!(
            id > 0 && energy <= STATE_MAX && !self.actors.contains_key(&id),
            "invalid or duplicate actor {id}"
        );
        self.actors.insert(
            id,
            Actor {
                walker,
                values: NeedValues::initial(energy, 0),
                needs: None,
                active: None,
                pending: VecDeque::new(),
                commitment: None,
                gardening: None,
            },
        );
        Ok(())
    }

    /// Adds an authored target. An object removed and reinserted cannot inherit a reservation.
    pub fn add_target(&mut self, target: ActionTarget) -> Result<()> {
        let finite = |point: [f32; 2]| Vec2::from_array(point).is_finite();
        ensure!(
            target.id > 0
                && self.world.actions.contains_key(&target.action)
                && target.care <= STATE_MAX
                && !target.approaches.is_empty()
                && target.approaches.iter().all(|point| finite(point.xz))
                && finite(target.facing)
                && target
                    .anchor
                    .into_iter()
                    .all(|point| Vec3::from_array(point).is_finite())
                && !self.world.targets.contains_key(&target.id),
            "invalid or duplicate action target {}",
            target.id
        );
        self.world.targets.insert(target.id, target);
        Ok(())
    }

    /// Removes an object and releases its reservation. Its request terminates at the next tick.
    pub fn remove_target(&mut self, id: u32) {
        self.world.targets.remove(&id);
        self.world.reservations.remove(&id);
    }

    /// Queues a submitted action for the actor. Reservation is acquired at the front of the queue.
    pub fn enqueue(&mut self, actor: u32, action: u32, target: u32) -> Result<Ticket> {
        ensure!(
            self.world.actions.contains_key(&action) && target > 0,
            "unknown action or target"
        );
        self.queue_player(actor, RequestAction::Object(action), target)
    }

    fn queue_player(&mut self, actor: u32, action: RequestAction, target: u32) -> Result<Ticket> {
        let actor = self.actors.get_mut(&actor).context("unknown actor")?;
        ensure!(!actor.away(), "actor is away from the lot");
        ensure!(actor.pending.len() < 64, "interaction queue is full");
        let ticket = allocate(&mut self.next_ticket)?;
        if let Some(active) = &mut actor.active {
            if active.request.origin == Origin::Autonomous {
                active.request.cancelled = true;
            }
        }
        actor.pending.push_back(Request {
            ticket,
            action,
            target,
            cancelled: false,
            origin: Origin::Player,
        });
        Ok(ticket)
    }

    /// Schedules cancellation of an active or pending request on the next tick.
    pub fn cancel(&mut self, actor: u32, ticket: Ticket) -> bool {
        self.actors
            .get_mut(&actor)
            .and_then(|actor| {
                actor
                    .active
                    .iter_mut()
                    .map(|active| &mut active.request)
                    .chain(&mut actor.pending)
                    .find(|request| request.ticket == ticket)
            })
            .is_some_and(|request| {
                request.cancelled = true;
                true
            })
    }

    /// Returns the current reservation holder of the target.
    pub fn reserved_by(&self, target: u32) -> Option<u32> {
        self.world
            .reservations
            .get(&target)
            .map(|&(actor, _)| actor)
    }

    /// Returns an actor's phase and active ticket.
    pub fn phase(&self, actor: u32) -> Option<(Ticket, Phase)> {
        let active = self.actors.get(&actor)?.active.as_ref()?;
        let phase = match &active.progress {
            Progress::Routing => Phase::Approaching,
            Progress::Running { .. } => Phase::Executing,
            Progress::Social(progress) => progress.phase(),
        };
        Some((active.request.ticket, phase))
    }

    /// Counts pending requests for the actor.
    pub fn queued(&self, actor: u32) -> usize {
        self.actors
            .get(&actor)
            .map_or(0, |entry| entry.pending.len())
    }

    /// Returns the running request first, followed by the queued requests in order.
    pub fn requests(&self, id: u32) -> impl Iterator<Item = RequestSnapshot> + '_ {
        let snapshot = |request: &Request, phase| RequestSnapshot {
            ticket: request.ticket,
            action: request.action,
            target: request.target,
            phase,
            cancelled: request.cancelled,
        };
        self.actors.get(&id).into_iter().flat_map(move |actor| {
            actor
                .active
                .iter()
                .map(move |active| {
                    snapshot(&active.request, self.phase(id).map(|(_, phase)| phase))
                })
                .chain(
                    actor
                        .pending
                        .iter()
                        .map(move |request| snapshot(request, None)),
                )
        })
    }

    /// Reads the actor's bounded energy.
    pub fn energy(&self, actor: u32) -> Option<u8> {
        self.actors.get(&actor).map(Actor::energy)
    }

    /// Initializes the actor's needs and attaches an authored decision policy.
    pub fn configure_needs(
        &mut self,
        actor: u32,
        profile: NeedsProfile,
        automatic: bool,
    ) -> Result<()> {
        ensure!(
            profile
                .actions()
                .all(|id| self.world.actions.contains_key(&id)),
            "needs profile refers to an unknown action"
        );
        let actor = self.actors.get_mut(&actor).context("unknown actor")?;
        ensure!(
            actor.active.is_none() && actor.pending.is_empty(),
            "actor is executing an action"
        );
        let (runtime, values) = needs::Runtime::new(profile, automatic);
        actor.values = values;
        actor.needs = Some(runtime);
        Ok(())
    }

    /// Enables or pauses new decisions. Active actions can be stopped separately.
    pub fn set_autonomy(&mut self, actor: u32, enabled: bool) -> Result<()> {
        let runtime = self
            .actors
            .get_mut(&actor)
            .and_then(|entry| entry.needs.as_mut())
            .context("actor has no needs policy")?;
        runtime.set_automatic(enabled);
        Ok(())
    }

    /// Returns whether this actor can start actions by themselves.
    pub fn autonomy(&self, actor: u32) -> Option<bool> {
        Some(self.actors.get(&actor)?.needs.as_ref()?.automatic)
    }

    /// Returns exact fixed-point needs for a managed actor.
    pub fn need_values(&self, actor: u32) -> Option<NeedValues> {
        let actor = self.actors.get(&actor)?;
        actor.needs.as_ref().map(|_| actor.values)
    }

    /// Takes the needs decisions and action results recorded since the last call.
    pub fn take_need_events(&mut self) -> Vec<NeedEvent> {
        std::mem::take(&mut self.world.need_events)
    }

    /// Reads the object's bounded care.
    pub fn care(&self, target: u32) -> Option<u8> {
        self.world.targets.get(&target).map(|target| target.care)
    }

    /// Gives the host access to movement for an actor currently on the lot.
    pub fn walker(&self, actor: u32) -> Option<&Walker> {
        self.actors
            .get(&actor)
            .filter(|actor| !actor.away())
            .map(|actor| &actor.walker)
    }

    /// Repositions a free actor while preserving its interaction state and needs.
    pub fn reset_walker(&mut self, id: u32, walker: Walker) -> Result<()> {
        ensure!(
            !self.world.social.listeners.contains_key(&id),
            "actor is in a social encounter"
        );
        let actor = self.actors.get_mut(&id).context("unknown actor")?;
        ensure!(!actor.away(), "actor is away from the lot");
        ensure!(
            actor.active.is_none() && actor.pending.is_empty(),
            "actor is executing an action"
        );
        actor.walker = walker;
        Ok(())
    }

    /// Starts an ordinary walk when no action is queued for the actor.
    pub fn walk_to(&mut self, nav: &Navigation, actor: u32, goals: &[Location]) -> Result<()> {
        ensure!(
            !self.world.social.listeners.contains_key(&actor),
            "actor is in a social encounter"
        );
        let actor = self.actors.get_mut(&actor).context("unknown actor")?;
        ensure!(!actor.away(), "actor is away from the lot");
        ensure!(
            actor.active.is_none() && actor.pending.is_empty(),
            "actor is executing an action"
        );
        Ok(actor.walker.set_goal(nav, goals)?)
    }

    /// Stops an ordinary walk, or schedules cancellation of the active action.
    pub fn stop(&mut self, id: u32) {
        if let Some(&(owner, _)) = self.world.social.listeners.get(&id) {
            if let Some(active) = self
                .actors
                .get_mut(&owner)
                .and_then(|actor| actor.active.as_mut())
            {
                active.request.cancelled = true;
            }
        }
        if let Some(actor) = self.actors.get_mut(&id) {
            for request in &mut actor.pending {
                request.cancelled = true;
            }
            if let Some(runtime) = &mut actor.needs {
                runtime.cooldown();
            }
            if let Some(active) = &mut actor.active {
                active.request.cancelled = true;
            } else {
                actor.walker.stop();
            }
        }
    }

    /// Retires the collected notifications since the previous call.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.world.events)
    }

    /// Drains pending audio events in tick order.
    pub fn take_audio_events(&mut self) -> impl Iterator<Item = AudioEvent> + '_ {
        self.world.audio_events.drain(..)
    }

    /// Indicates that the calendar or scene activity needs more fixed ticks.
    pub fn needs_ticks(&self) -> bool {
        if let Some(calendar) = self.calendar() {
            return calendar.speed() != GameSpeed::Paused;
        }
        self.actors.values().any(|actor| {
            actor.active.is_some() || !actor.pending.is_empty() || actor.walker.needs_ticks()
        })
    }

    /// Installs a game calendar before attendance schedules are configured.
    pub fn set_calendar(&mut self, calendar: GameClock) -> Result<()> {
        ensure!(
            self.actors.values().all(|actor| actor.commitment.is_none()),
            "cannot replace the calendar while actors have schedules"
        );
        self.calendar = Some(calendar);
        Ok(())
    }

    /// Returns the current game calendar, when installed.
    pub fn calendar(&self) -> Option<&GameClock> {
        self.calendar.as_ref()
    }

    /// Allows the host to change speed, schedule future work and drain calendar events.
    pub fn calendar_mut(&mut self) -> Option<&mut GameClock> {
        self.calendar.as_mut()
    }

    fn paused(&self) -> bool {
        self.calendar()
            .is_some_and(|clock| clock.speed() == GameSpeed::Paused)
    }

    /// Advances the fixed-step scene and evaluates scripts through the host-provided runtime.
    /// Paused scenes discard incoming elapsed time while retaining the fractional fixed step.
    pub fn advance<E: Display>(
        &mut self,
        nav: &Navigation,
        elapsed: Duration,
        mut script: impl FnMut(&'static str, Snapshot) -> Result<Change, E>,
    ) -> Result<()> {
        if self.paused() {
            return Ok(());
        }
        for _ in 0..self.clock.steps(elapsed)? {
            self.tick(nav, &mut script)?;
        }
        Ok(())
    }

    /// Returns the interpolated GPU pose of a scene actor.
    pub fn frame(&self, actor: u32) -> Result<WalkFrame> {
        self.walker(actor)
            .context("unknown actor")?
            .frame_at(self.clock.alpha())
    }

    /// Returns the authoritative fixed tick for snapshots and diagnostics.
    pub fn tick_index(&self) -> u64 {
        self.world.tick
    }

    /// Executes one tick, admitting player requests first and ordering ties by actor ID.
    ///
    /// Existing reservations retain ownership until their request terminates.
    pub fn tick<E: Display>(
        &mut self,
        nav: &Navigation,
        mut script: impl FnMut(&'static str, Snapshot) -> Result<Change, E>,
    ) -> Result<()> {
        if self.paused() {
            return Ok(());
        }
        let tick = self.world.tick.wrapping_add(1);
        if let Some(calendar) = self.calendar.as_mut() {
            let previous_minute = calendar.minute();
            calendar.tick(tick)?;
            let minute = calendar.minute();
            if minute != previous_minute {
                self.advance_attendance(nav, minute)?;
            }
        }
        self.world.tick = tick;
        self.tick_order.clear();
        self.tick_order.extend(
            self.actors
                .iter()
                .filter_map(|(&id, actor)| (!actor.away()).then_some(id)),
        );
        self.tick_order.sort_unstable_by_key(|id| {
            let player_waiting = self.actors[id]
                .pending
                .iter()
                .any(|request| request.origin == Origin::Player && !request.cancelled);
            (!player_waiting, *id)
        });
        for &id in &self.tick_order {
            let peer = self.next_peer(id);
            let facing = self.listener_facing(id);
            let listening = self.world.social.listeners.contains_key(&id);
            let actor = self
                .actors
                .get_mut(&id)
                .expect("tick order contains existing actors");
            let before = self.world.events.len();
            discard_cancelled(&mut self.world, id, actor);
            if listening {
                if let Some(facing) = facing {
                    actor.walker.face_toward(facing);
                }
                actor.walker.tick(nav)?;
                if let Some(runtime) = actor.needs.as_mut() {
                    runtime.decay(&mut actor.values);
                }
                record_audio(&mut self.world, id, actor, before);
                continue;
            }
            consider_needs(&mut self.world, &mut self.next_ticket, nav, id, actor)?;
            tick_actor(&mut self.world, nav, id, actor, peer, &mut script)?;
            record_audio(&mut self.world, id, actor, before);
            if let Some(runtime) = actor.needs.as_mut() {
                for event in &self.world.events[before..] {
                    if let EventKind::Finished(outcome) = event.kind {
                        if outcome == Outcome::Completed {
                            runtime.complete(&mut actor.values, event.action);
                        } else if outcome == Outcome::Cancelled
                            || event.origin == Origin::Autonomous
                        {
                            runtime.cooldown();
                        }
                        self.world.need_events.push(NeedEvent {
                            tick: event.tick,
                            actor: id,
                            values: actor.values,
                            kind: NeedEventKind::Finished {
                                action: event.action,
                                target: event.target,
                                ticket: event.ticket,
                                outcome,
                                origin: event.origin,
                            },
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

fn record_audio(world: &mut World, id: u32, actor: &Actor, since: usize) {
    let sample = actor.walker.current();
    let queue = &mut world.audio_events;
    let mut push = |kind, source| {
        if queue.len() == 256 {
            queue.pop_front();
        }
        queue.push_back(AudioEvent {
            tick: world.tick,
            actor: id,
            source,
            kind,
        });
    };
    for (fall, foot) in sample.footfalls.into_iter().zip(sample.feet) {
        if fall {
            push(AudioEventKind::Step, foot.sole.to_array());
        }
    }
    for event in &world.events[since..] {
        let kind = match event.kind {
            EventKind::Sound(cue) => AudioEventKind::Interaction {
                cue,
                ticket: event.ticket,
            },
            EventKind::Finished(outcome) if outcome != Outcome::Completed => {
                AudioEventKind::Stop(event.ticket)
            }
            _ => continue,
        };
        push(kind, sample.position.to_array());
    }
}

impl Actor {
    fn energy(&self) -> u8 {
        (self.values.energy_milli / needs::UNITS) as u8
    }
}

fn allocate(next: &mut Ticket) -> Result<Ticket> {
    let ticket = *next;
    *next = ticket
        .checked_add(1)
        .context("action ticket space exhausted")?;
    Ok(ticket)
}

fn consider_needs(
    world: &mut World,
    next: &mut Ticket,
    nav: &Navigation,
    id: u32,
    actor: &mut Actor,
) -> Result<()> {
    let waiting = actor.presence() == Presence::Waiting;
    let Some(runtime) = actor.needs.as_mut() else {
        return Ok(());
    };
    runtime.decay(&mut actor.values);
    if waiting || actor.active.is_some() || !actor.pending.is_empty() || actor.walker.needs_ticks()
    {
        return Ok(());
    }
    let at = actor.walker.current();
    let start = Location::new(at.level, [at.position.x, at.position.z]);
    if let Some(decision) = runtime.decide(actor.values, nav, start, &world.targets, |target| {
        world.reservations.contains_key(&target)
    }) {
        if let Decision::Selected(choice) = decision {
            actor.pending.push_back(Request {
                ticket: allocate(next)?,
                action: RequestAction::Object(choice.action),
                target: choice.target,
                cancelled: false,
                origin: Origin::Autonomous,
            });
        }
        world.need_event(id, actor.values, NeedEventKind::Decision(decision));
    }
    Ok(())
}

impl World {
    fn need_event(&mut self, actor: u32, values: NeedValues, kind: NeedEventKind) {
        self.need_events.push(NeedEvent {
            tick: self.tick,
            actor,
            values,
            kind,
        });
    }

    fn notify(&mut self, id: u32, request: Request, kind: EventKind, detail: Option<String>) {
        let RequestAction::Object(action) = request.action else {
            unreachable!("object event for social request")
        };
        self.events.push(Event {
            tick: self.tick,
            actor: id,
            ticket: request.ticket,
            action,
            target: request.target,
            kind,
            origin: request.origin,
            detail,
        });
    }

    fn finish(&mut self, id: u32, request: Request, result: Outcome, detail: Option<String>) {
        if self.reservations.get(&request.target) == Some(&(id, request.ticket)) {
            self.reservations.remove(&request.target);
        }
        self.notify(id, request, EventKind::Finished(result), detail);
    }

    fn admit(
        &mut self,
        nav: &Navigation,
        id: u32,
        actor: &mut Actor,
        request: Request,
        action: u32,
    ) {
        if request.origin == Origin::Player && actor.needs.is_some() && !request.cancelled {
            self.need_event(
                id,
                actor.values,
                NeedEventKind::Decision(Decision::Player {
                    action,
                    target: request.target,
                }),
            );
        }
        let rejected = if request.cancelled {
            Some(Outcome::Cancelled)
        } else if let Some(target) = self.targets.get(&request.target) {
            if target.action != action {
                Some(Outcome::WrongAction)
            } else if self.reservations.contains_key(&request.target) {
                Some(Outcome::Busy)
            } else {
                actor
                    .walker
                    .set_goal(nav, &target.approaches)
                    .err()
                    .map(Outcome::Unreachable)
            }
        } else {
            Some(Outcome::TargetRemoved)
        };
        if let Some(outcome) = rejected {
            self.finish(id, request, outcome, None);
        } else {
            self.reservations
                .insert(request.target, (id, request.ticket));
            self.notify(id, request, EventKind::Approaching, None);
            actor.active = Some(Active {
                request,
                progress: Progress::Routing,
            });
        }
    }
}

fn discard_cancelled(world: &mut World, actor_id: u32, actor: &mut Actor) {
    actor.pending.retain(|request| {
        if request.cancelled {
            match request.action {
                RequestAction::Object(_) => {
                    world.finish(actor_id, *request, Outcome::Cancelled, None)
                }
                RequestAction::Social(action) => {
                    world.finish_social(actor_id, *request, action, SocialOutcome::Cancelled)
                }
            }
        }
        !request.cancelled
    });
}

fn tick_actor<E: Display>(
    world: &mut World,
    nav: &Navigation,
    actor_id: u32,
    actor: &mut Actor,
    peer: PeerStatus,
    script: &mut impl FnMut(&'static str, Snapshot) -> Result<Change, E>,
) -> Result<()> {
    if actor.active.is_none() && !actor.walker.gesture_active() {
        if let Some(request) = actor.pending.pop_front() {
            match request.action {
                RequestAction::Object(action) => world.admit(nav, actor_id, actor, request, action),
                RequestAction::Social(action) => {
                    world.admit_social(nav, actor_id, actor, request, action, peer)
                }
            }
        }
    }
    if actor
        .active
        .as_ref()
        .is_some_and(|active| matches!(active.progress, Progress::Social(_)))
    {
        return world.tick_social(nav, actor_id, actor);
    }
    if let Some(active) = &actor.active {
        let request = active.request;
        let failure = if request.cancelled {
            Some(Outcome::Cancelled)
        } else if world.reservations.get(&request.target) != Some(&(actor_id, request.ticket)) {
            Some(Outcome::TargetRemoved)
        } else {
            None
        };
        if let Some(reason) = failure {
            actor.walker.stop();
            actor.walker.cancel_gesture();
            actor.active = None;
            world.finish(actor_id, request, reason, None);
        }
    }
    if let Err(error) = actor.walker.tick(nav) {
        if let Some(active) = actor.active.take() {
            actor.walker.stop();
            actor.walker.cancel_gesture();
            world.finish(
                actor_id,
                active.request,
                Outcome::AnimationFailed,
                Some(error.to_string()),
            );
        } else {
            return Err(error);
        }
    }
    let Some(active) = actor.active.take() else {
        return Ok(());
    };
    let request = active.request;
    let RequestAction::Object(action) = request.action else {
        unreachable!("social interaction handled above")
    };
    let action = world.actions[&action];
    let progress = match active.progress {
        Progress::Routing => {
            if let Some(error) = actor.walker.current().failure {
                actor.walker.stop();
                world.finish(actor_id, request, Outcome::Unreachable(error), None);
                return Ok(());
            }
            if actor.walker.needs_ticks() {
                Progress::Routing
            } else {
                let target = &world.targets[&request.target];
                let current = actor.walker.current();
                let xz = Vec2::new(current.position.x, current.position.z);
                if !target.approaches.iter().any(|point| {
                    point.level == current.level && xz.distance(Vec2::from_array(point.xz)) <= 0.03
                }) {
                    world.finish(
                        actor_id,
                        request,
                        Outcome::Unreachable(RouteError::Isolated),
                        None,
                    );
                    return Ok(());
                }
                let copy = Snapshot {
                    actor: actor_id,
                    target: request.target,
                    energy: actor.energy(),
                    care: target.care,
                };
                let effect = match script(action.source, copy) {
                    Ok(effect) if effect.is_valid() => effect,
                    result => {
                        let detail = result.err().map_or_else(
                            || "invalid proposed change".into(),
                            |error| error.to_string(),
                        );
                        world.finish(actor_id, request, Outcome::ScriptFailed, Some(detail));
                        return Ok(());
                    }
                };
                if let Err(error) = actor.walker.play_gesture(
                    action.motion,
                    action.ticks,
                    target.facing.into(),
                    target.anchor.map(Vec3::from_array),
                ) {
                    world.finish(
                        actor_id,
                        request,
                        Outcome::AnimationFailed,
                        Some(error.to_string()),
                    );
                    return Ok(());
                }
                world.notify(
                    actor_id,
                    request,
                    EventKind::Started {
                        motion: action.motion,
                        ticks: action.ticks,
                    },
                    None,
                );
                if action.cue_tick == 0 {
                    world.notify(actor_id, request, EventKind::Sound(action.cue), None);
                }
                Progress::Running {
                    start: world.tick,
                    effect,
                }
            }
        }
        Progress::Running { start, effect } => {
            let elapsed = world.tick.wrapping_sub(start);
            if elapsed == u64::from(action.cue_tick) {
                world.notify(actor_id, request, EventKind::Sound(action.cue), None);
            }
            if elapsed >= u64::from(action.ticks) {
                let apply = |value: u8, delta: i16| {
                    (i16::from(value) + delta).clamp(0, i16::from(STATE_MAX)) as u8
                };
                let energy_delta =
                    world.complete_gardening(actor_id, actor, request, effect.energy_delta);
                actor.values.energy_milli = needs::effect(actor.values.energy_milli, energy_delta);
                let target = world
                    .targets
                    .get_mut(&request.target)
                    .expect("reserved target");
                target.care = apply(target.care, effect.care_delta);
                world.finish(actor_id, request, Outcome::Completed, None);
                return Ok(());
            }
            Progress::Running { start, effect }
        }
        Progress::Social(_) => unreachable!("social interaction handled above"),
    };
    actor.active = Some(Active { request, progress });
    Ok(())
}
