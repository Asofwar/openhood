use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use glam::Vec2;

use crate::{
    attendance::Presence,
    navigation::{Location, Navigation},
    social::{pair, SocialAction, SocialEvent, SocialOutcome},
};

use super::{
    Active, Actor, InteractionScene, Phase, Progress, Request, RequestAction, Ticket, World,
};

#[derive(Default)]
pub(super) struct SocialState {
    pub(super) listeners: BTreeMap<u32, (u32, Ticket)>,
    pub(super) values: BTreeMap<(u32, u32), i16>,
    events: Vec<SocialEvent>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct SocialProgress {
    pub(super) peer_at: Location,
    pub(super) started: Option<u64>,
}

impl SocialProgress {
    pub(super) fn phase(&self) -> Phase {
        if self.started.is_some() {
            Phase::Executing
        } else {
            Phase::Approaching
        }
    }
}

pub(super) enum PeerStatus {
    Ready(Location),
    Busy,
    Unavailable,
}

impl InteractionScene {
    /// Queues a social action in the same FIFO as the actor's object interactions.
    pub fn enqueue_social(
        &mut self,
        actor: u32,
        peer: u32,
        action: SocialAction,
    ) -> Result<Ticket> {
        ensure!(actor != peer, "an actor cannot meet themselves");
        ensure!(
            self.actors.get(&peer).is_some_and(|actor| !actor.away()),
            "social partner is unavailable"
        );
        self.queue_player(actor, RequestAction::Social(action), peer)
    }

    /// Returns the symmetric relationship from −100 to 100 between two known actors.
    pub fn relationship(&self, actor: u32, peer: u32) -> Option<i16> {
        (actor != peer && self.actors.contains_key(&actor) && self.actors.contains_key(&peer))
            .then(|| self.world.social.value(actor, peer))
    }

    /// Returns the other participant of an encounter that currently holds both actors.
    pub fn social_partner(&self, id: u32) -> Option<u32> {
        if let Some(&(owner, _)) = self.world.social.listeners.get(&id) {
            return Some(owner);
        }
        let active = self.actors.get(&id)?.active.as_ref()?;
        matches!(active.progress, Progress::Social(_)).then_some(active.request.target)
    }

    /// Drains social action results in simulation order.
    pub fn take_social_events(&mut self) -> Vec<SocialEvent> {
        std::mem::take(&mut self.world.social.events)
    }

    pub(super) fn next_peer(&self, id: u32) -> PeerStatus {
        let actor = &self.actors[&id];
        if actor.active.is_some() {
            return PeerStatus::Unavailable;
        }
        let Some(request) = actor.pending.iter().find(|request| !request.cancelled) else {
            return PeerStatus::Unavailable;
        };
        if !matches!(request.action, RequestAction::Social(_)) {
            return PeerStatus::Unavailable;
        }
        let Some(peer) = self.actors.get(&request.target) else {
            return PeerStatus::Unavailable;
        };
        if peer.presence() != Presence::Home {
            return PeerStatus::Unavailable;
        }
        if peer.active.is_some()
            || peer.walker.needs_ticks()
            || self.world.social.listeners.contains_key(&request.target)
        {
            return PeerStatus::Busy;
        }
        PeerStatus::Ready(location(peer))
    }

    pub(super) fn listener_facing(&self, listener: u32) -> Option<Vec2> {
        let &(owner, _) = self.world.social.listeners.get(&listener)?;
        let actor = self.actors.get(&owner)?;
        let active = actor.active.as_ref()?;
        let Progress::Social(progress) = &active.progress else {
            return None;
        };
        progress.started.map(|_| Vec2::from(location(actor).xz))
    }
}

impl SocialState {
    fn value(&self, actor: u32, peer: u32) -> i16 {
        self.values
            .get(&pair(actor, peer))
            .copied()
            .unwrap_or_default()
    }
}

impl World {
    pub(super) fn finish_social(
        &mut self,
        actor: u32,
        request: Request,
        action: SocialAction,
        outcome: SocialOutcome,
    ) {
        let peer = request.target;
        if self.social.listeners.get(&peer) == Some(&(actor, request.ticket)) {
            self.social.listeners.remove(&peer);
        }
        let mut value = self.social.value(actor, peer);
        if outcome == SocialOutcome::Completed {
            value = (value + action.delta()).clamp(-100, 100);
            self.social.values.insert(pair(actor, peer), value);
        }
        self.social.events.push(SocialEvent {
            tick: self.tick,
            actor,
            peer,
            ticket: request.ticket,
            action,
            outcome,
            value,
        });
    }

    pub(super) fn admit_social(
        &mut self,
        nav: &Navigation,
        id: u32,
        actor: &mut Actor,
        request: Request,
        action: SocialAction,
        peer: PeerStatus,
    ) {
        let peer_at = match peer {
            PeerStatus::Ready(at) => at,
            PeerStatus::Busy => {
                return self.finish_social(id, request, action, SocialOutcome::Busy)
            }
            PeerStatus::Unavailable => {
                return self.finish_social(id, request, action, SocialOutcome::Unavailable)
            }
        };
        let current = location(actor);
        if actor.walker.needs_ticks() || !meeting(nav, current, peer_at) {
            let peer_position = Vec2::from(peer_at.xz);
            let goals: Vec<_> = [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y]
                .into_iter()
                .map(|direction| {
                    Location::new(peer_at.level, (peer_position + direction * 0.9).to_array())
                })
                .filter(|&at| meeting(nav, at, peer_at))
                .collect();
            if actor.walker.set_goal(nav, &goals).is_err() {
                return self.finish_social(id, request, action, SocialOutcome::Unreachable);
            }
        }
        self.social
            .listeners
            .insert(request.target, (id, request.ticket));
        actor.active = Some(Active {
            request,
            progress: Progress::Social(SocialProgress {
                peer_at,
                started: None,
            }),
        });
    }

    pub(super) fn tick_social(
        &mut self,
        nav: &Navigation,
        id: u32,
        actor: &mut Actor,
    ) -> Result<()> {
        let Active {
            request,
            progress: Progress::Social(mut progress),
        } = actor
            .active
            .take()
            .context("missing active social encounter")?
        else {
            unreachable!("called for a social encounter")
        };
        let RequestAction::Social(action) = request.action else {
            unreachable!("social progress requires a social action")
        };
        if request.cancelled {
            actor.walker.stop();
        }
        let movement = actor.walker.tick(nav);
        let outcome = if request.cancelled {
            Some(SocialOutcome::Cancelled)
        } else if movement.is_err() || actor.walker.current().failure.is_some() {
            Some(SocialOutcome::Unreachable)
        } else if let Some(start) = progress.started {
            if !meeting(nav, location(actor), progress.peer_at) {
                Some(SocialOutcome::Unreachable)
            } else {
                (self.tick.wrapping_sub(start) >= action.ticks())
                    .then_some(SocialOutcome::Completed)
            }
        } else if actor.walker.needs_ticks() {
            None
        } else if meeting(nav, location(actor), progress.peer_at) {
            actor.walker.face_toward(Vec2::from(progress.peer_at.xz));
            progress.started = Some(self.tick);
            None
        } else {
            Some(SocialOutcome::Unreachable)
        };
        if let Some(outcome) = outcome {
            actor.walker.stop();
            self.finish_social(id, request, action, outcome);
        } else {
            actor.active = Some(Active {
                request,
                progress: Progress::Social(progress),
            });
        }
        Ok(())
    }
}

fn location(actor: &Actor) -> Location {
    let current = actor.walker.current();
    Location::new(current.level, [current.position.x, current.position.z])
}

fn meeting(nav: &Navigation, a: Location, b: Location) -> bool {
    let distance_squared = Vec2::from(a.xz).distance_squared(Vec2::from(b.xz));
    (0.4 * 0.4..=1.25 * 1.25).contains(&distance_squared) && nav.direct_connection(a, b)
}
