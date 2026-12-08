use std::collections::{BTreeMap, BTreeSet, VecDeque};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::locomotion::WalkerCheckpoint;

use super::*;

/// Authoritative mutable scene state. Static actions and geometry are rebuilt by the host.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneCheckpoint {
    actors: BTreeMap<u32, ActorState>,
    targets: BTreeMap<u32, ActionTarget>,
    reservations: BTreeMap<u32, (u32, Ticket)>,
    relationships: Vec<(u32, u32, i16)>,
    listeners: BTreeMap<u32, (u32, Ticket)>,
    calendar: Option<GameClock>,
    clock: TickClock,
    tick: u64,
    next_ticket: Ticket,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActorState {
    walker: WalkerCheckpoint,
    values: NeedValues,
    needs: Option<needs::Runtime>,
    active: Option<Active>,
    pending: VecDeque<Request>,
    commitment: Option<Commitment>,
    gardening: Option<Gardening>,
}

impl InteractionScene {
    /// Saves state that can affect future ticks. Delivered and pending diagnostics are transient.
    pub fn checkpoint(&self) -> SceneCheckpoint {
        SceneCheckpoint {
            actors: self
                .actors
                .iter()
                .map(|(&id, actor)| {
                    (
                        id,
                        ActorState {
                            walker: actor.walker.checkpoint(),
                            values: actor.values,
                            needs: actor.needs.clone(),
                            active: actor.active.clone(),
                            pending: actor.pending.clone(),
                            commitment: actor.commitment.clone(),
                            gardening: actor.gardening.clone(),
                        },
                    )
                })
                .collect(),
            targets: self.world.targets.clone(),
            reservations: self.world.reservations.clone(),
            relationships: self
                .world
                .social
                .values
                .iter()
                .map(|(&(a, b), &value)| (a, b, value))
                .collect(),
            listeners: self.world.social.listeners.clone(),
            calendar: self.calendar.clone(),
            clock: self.clock,
            tick: self.world.tick,
            next_ticket: self.next_ticket,
        }
    }

    /// Restores a fully rebuilt scene, consuming it so a rejected checkpoint cannot partially replace a live session.
    pub fn restore_checkpoint(
        mut self,
        nav: &Navigation,
        mut saved: SceneCheckpoint,
    ) -> Result<Self> {
        saved.validate(&self, nav)?;
        for (id, snapshot) in saved.actors {
            let actor = self
                .actors
                .get_mut(&id)
                .context("checkpoint actor is missing")?;
            actor.walker.restore_checkpoint(nav, snapshot.walker)?;
            actor.values = snapshot.values;
            actor.needs = snapshot.needs;
            actor.active = snapshot.active;
            actor.pending = snapshot.pending;
            actor.commitment = snapshot.commitment;
            actor.gardening = snapshot.gardening;
        }
        self.world.targets.clear();
        for target in saved.targets.into_values() {
            self.add_target(target).context("invalid saved target")?;
        }
        self.clock = saved.clock;
        self.calendar = saved.calendar;
        self.world.tick = saved.tick;
        self.next_ticket = saved.next_ticket;
        self.world.reservations = saved.reservations;
        self.world.social.listeners = saved.listeners;
        self.world.social.values = saved
            .relationships
            .into_iter()
            .map(|(a, b, value)| ((a, b), value))
            .collect();
        self.tick_order.clear();
        self.world.events.clear();
        self.world.need_events.clear();
        self.world.audio_events.clear();
        self.world.skill_events.clear();
        self.attendance_events.clear();
        self.take_social_events();
        // Deserialized calendars already omit their diagnostic queue, but in-memory checkpoints use the same contract.
        if let Some(calendar) = &mut self.calendar {
            calendar.take_events().for_each(drop);
        }
        for (&peer, &(owner, _)) in &self.world.social.listeners {
            let walker = self.walker(peer).context("missing checkpoint listener")?;
            let actor = self
                .actors
                .get(&owner)
                .context("missing checkpoint speaker")?;
            let active = actor
                .active
                .as_ref()
                .context("missing checkpoint social action")?;
            let Progress::Social(progress) = &active.progress else {
                anyhow::bail!("invalid checkpoint social action")
            };
            let at = walker.current();
            ensure!(
                at.level == progress.peer_at.level
                    && [at.position.x, at.position.z] == progress.peer_at.xz,
                "checkpoint listener moved"
            );
        }
        Ok(self)
    }
}

impl SceneCheckpoint {
    fn validate(&mut self, scene: &InteractionScene, nav: &Navigation) -> Result<()> {
        ensure!(
            self.actors.keys().eq(scene.actors.keys()),
            "checkpoint actor roster changed"
        );
        ensure!(
            self.clock.valid()
                && self.next_ticket > 0
                && self
                    .calendar
                    .as_ref()
                    .map_or(true, GameClock::valid_checkpoint),
            "invalid checkpoint clock or ticket index"
        );
        ensure!(
            self.targets.iter().all(|(&id, target)| id == target.id),
            "invalid saved targets"
        );
        let action_exists = |id| scene.world.actions.contains_key(&id);
        let known: BTreeSet<_> = self.actors.keys().copied().collect();
        let minute = self.calendar.as_ref().map(GameClock::minute);
        let mut tickets = BTreeSet::new();
        let mut expected_listeners = BTreeMap::new();
        for (&id, actor) in &mut self.actors {
            ensure!(
                actor.values.energy_milli <= needs::MAX
                    && actor.values.engagement_milli <= needs::MAX
                    && actor.pending.len() <= 64,
                "invalid actor needs or queue length"
            );
            if let Some(runtime) = &mut actor.needs {
                runtime.validate_checkpoint(action_exists)?;
            }
            if let Some(skill) = &actor.gardening {
                ensure!(
                    skill.valid_checkpoint(action_exists),
                    "invalid gardening checkpoint"
                );
            }
            if let Some(commitment) = &actor.commitment {
                commitment
                    .state
                    .validate_checkpoint(minute.context("missing attendance calendar")?)?;
                ensure!(
                    nav.checkpoint_location(commitment.return_at),
                    "invalid attendance return point"
                );
                if commitment.state.presence() == Presence::Away {
                    ensure!(
                        actor.active.is_none() && actor.pending.is_empty(),
                        "away actor has lot actions"
                    );
                }
            }
            for request in actor
                .pending
                .iter()
                .chain(actor.active.iter().map(|active| &active.request))
            {
                let valid_action = match request.action {
                    RequestAction::Object(action) => action_exists(action),
                    RequestAction::Social(_) => {
                        id != request.target
                            && known.contains(&request.target)
                            && request.origin == Origin::Player
                    }
                };
                ensure!(
                    valid_action
                        && request.target > 0
                        && (1..self.next_ticket).contains(&request.ticket)
                        && tickets.insert(request.ticket),
                    "invalid saved request"
                );
            }
            if let Some(active) = &actor.active {
                match (&active.progress, active.request.action) {
                    (Progress::Routing, RequestAction::Object(_)) => {}
                    (Progress::Running { start, effect }, RequestAction::Object(action)) => {
                        ensure!(
                            *start <= self.tick
                                && self.tick - *start
                                    < u64::from(scene.world.actions[&action].ticks)
                                && effect.is_valid(),
                            "invalid running object action"
                        );
                    }
                    (Progress::Social(progress), RequestAction::Social(action)) => {
                        ensure!(
                            nav.checkpoint_location(progress.peer_at)
                                && progress.started.map_or(true, |start| start <= self.tick
                                    && self.tick - start < action.ticks())
                                && expected_listeners
                                    .insert(active.request.target, (id, active.request.ticket))
                                    .is_none(),
                            "invalid running social action"
                        );
                    }
                    _ => anyhow::bail!("checkpoint request and phase do not match"),
                }
            }
        }
        ensure!(
            self.listeners == expected_listeners,
            "invalid social reservations"
        );
        for peer in self.listeners.keys() {
            let actor = &self.actors[peer];
            ensure!(
                actor.active.is_none()
                    && actor
                        .commitment
                        .as_ref()
                        .map_or(true, |visit| visit.state.presence() != Presence::Away),
                "checkpoint listener is unavailable"
            );
        }
        for (&target, &(actor, ticket)) in &self.reservations {
            let active = self
                .actors
                .get(&actor)
                .and_then(|actor| actor.active.as_ref())
                .context("missing reservation owner")?;
            let action_target = self
                .targets
                .get(&target)
                .context("missing reserved target")?;
            ensure!(
                active.request.target == target
                    && active.request.ticket == ticket
                    && matches!(active.request.action, RequestAction::Object(action) if action == action_target.action),
                "invalid object reservation"
            );
        }
        let mut pairs = BTreeSet::new();
        for &(first, second, value) in &self.relationships {
            ensure!(
                first < second
                    && known.contains(&first)
                    && known.contains(&second)
                    && (-100..=100).contains(&value)
                    && pairs.insert((first, second)),
                "invalid relationship checkpoint"
            );
        }
        Ok(())
    }
}
