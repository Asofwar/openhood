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
    locomotion::{TickClock, WalkFrame, Walker},
    navigation::{Location, Navigation, RouteError},
};

/// Stable identifier of a submitted request, unique within one scene.
pub type Ticket = u64;

/// Authored sound cue emitted when an animation reaches contact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    Bench,
    Watering,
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
    pub detail: Option<String>,
}

#[derive(Clone, Copy)]
struct Request {
    ticket: Ticket,
    action: u32,
    target: u32,
    cancelled: bool,
}

enum Progress {
    Routing,
    Running { start: u64, effect: Change },
}

struct Active {
    request: Request,
    progress: Progress,
}

struct Actor {
    walker: Walker,
    energy: u8,
    active: Option<Active>,
    pending: VecDeque<Request>,
}

struct World {
    actions: BTreeMap<u32, Action>,
    targets: BTreeMap<u32, ActionTarget>,
    reservations: BTreeMap<u32, (u32, Ticket)>,
    events: Vec<Event>,
    tick: u64,
}

/// Simulation owning action queues, movable actors and exclusive target reservations.
pub struct InteractionScene {
    actors: BTreeMap<u32, Actor>,
    world: World,
    clock: TickClock,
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
            world: World {
                actions: definitions,
                targets: BTreeMap::new(),
                reservations: BTreeMap::new(),
                events: Vec::new(),
                tick: 0,
            },
            clock: TickClock::default(),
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
                energy,
                active: None,
                pending: VecDeque::new(),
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
        let actor = self.actors.get_mut(&actor).context("unknown actor")?;
        ensure!(actor.pending.len() < 64, "interaction queue is full");
        let ticket = self.next_ticket;
        self.next_ticket = self
            .next_ticket
            .checked_add(1)
            .context("action ticket space exhausted")?;
        actor.pending.push_back(Request {
            ticket,
            action,
            target,
            cancelled: false,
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
        let phase = match active.progress {
            Progress::Routing => Phase::Approaching,
            Progress::Running { .. } => Phase::Executing,
        };
        Some((active.request.ticket, phase))
    }

    /// Counts pending requests for the actor.
    pub fn queued(&self, actor: u32) -> usize {
        self.actors
            .get(&actor)
            .map_or(0, |entry| entry.pending.len())
    }

    /// Reads the actor's bounded energy.
    pub fn energy(&self, actor: u32) -> Option<u8> {
        self.actors.get(&actor).map(|actor| actor.energy)
    }

    /// Reads the object's bounded care.
    pub fn care(&self, target: u32) -> Option<u8> {
        self.world.targets.get(&target).map(|target| target.care)
    }

    /// Gives the host access to movement when no scripted action is controlling it.
    pub fn walker(&self, actor: u32) -> Option<&Walker> {
        self.actors.get(&actor).map(|actor| &actor.walker)
    }

    /// Repositions a free actor while preserving its interaction state and needs.
    pub fn reset_walker(&mut self, id: u32, walker: Walker) -> Result<()> {
        let actor = self.actors.get_mut(&id).context("unknown actor")?;
        ensure!(
            actor.active.is_none() && actor.pending.is_empty(),
            "actor is executing an action"
        );
        actor.walker = walker;
        Ok(())
    }

    /// Starts an ordinary walk when no action is queued for the actor.
    pub fn walk_to(&mut self, nav: &Navigation, actor: u32, goals: &[Location]) -> Result<()> {
        let actor = self.actors.get_mut(&actor).context("unknown actor")?;
        ensure!(
            actor.active.is_none() && actor.pending.is_empty(),
            "actor is executing an action"
        );
        Ok(actor.walker.set_goal(nav, goals)?)
    }

    /// Stops an ordinary walk, or schedules cancellation of the active action.
    pub fn stop(&mut self, id: u32) {
        if let Some(actor) = self.actors.get_mut(&id) {
            for request in &mut actor.pending {
                request.cancelled = true;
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

    /// Indicates that movement, animation or queued work still needs ticks.
    pub fn needs_ticks(&self) -> bool {
        self.actors.values().any(|actor| {
            actor.active.is_some() || !actor.pending.is_empty() || actor.walker.needs_ticks()
        })
    }

    /// Advances the fixed-step scene and evaluates scripts through the host-provided runtime.
    pub fn advance<E: Display>(
        &mut self,
        nav: &Navigation,
        elapsed: Duration,
        mut script: impl FnMut(&'static str, Snapshot) -> Result<Change, E>,
    ) -> Result<()> {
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

    /// Executes one tick in stable actor ID order. Changes commit only on successful completion.
    pub fn tick<E: Display>(
        &mut self,
        nav: &Navigation,
        mut script: impl FnMut(&'static str, Snapshot) -> Result<Change, E>,
    ) -> Result<()> {
        self.world.tick = self.world.tick.wrapping_add(1);
        for (&id, actor) in &mut self.actors {
            tick_actor(&mut self.world, nav, id, actor, &mut script)?;
        }
        Ok(())
    }
}

impl World {
    fn notify(&mut self, id: u32, request: Request, kind: EventKind, detail: Option<String>) {
        self.events.push(Event {
            tick: self.tick,
            actor: id,
            ticket: request.ticket,
            action: request.action,
            target: request.target,
            kind,
            detail,
        });
    }

    fn finish(&mut self, id: u32, request: Request, result: Outcome, detail: Option<String>) {
        if self.reservations.get(&request.target) == Some(&(id, request.ticket)) {
            self.reservations.remove(&request.target);
        }
        self.notify(id, request, EventKind::Finished(result), detail);
    }

    fn admit(&mut self, nav: &Navigation, id: u32, actor: &mut Actor, request: Request) {
        let rejected = if request.cancelled {
            Some(Outcome::Cancelled)
        } else if let Some(target) = self.targets.get(&request.target) {
            if target.action != request.action {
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

fn tick_actor<E: Display>(
    world: &mut World,
    nav: &Navigation,
    actor_id: u32,
    actor: &mut Actor,
    script: &mut impl FnMut(&'static str, Snapshot) -> Result<Change, E>,
) -> Result<()> {
    actor.pending.retain(|request| {
        if request.cancelled {
            world.finish(actor_id, *request, Outcome::Cancelled, None);
        }
        !request.cancelled
    });
    if actor.active.is_none() && !actor.walker.gesture_active() {
        if let Some(request) = actor.pending.pop_front() {
            world.admit(nav, actor_id, actor, request);
        }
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
    let action = world.actions[&request.action];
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
                    energy: actor.energy,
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
                actor.energy = apply(actor.energy, effect.energy_delta);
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
    };
    actor.active = Some(Active { request, progress });
    Ok(())
}
