//! Roles that move through shared states as one group.
//!
//! A join state holds every role until all roles that stand anywhere have
//! arrived. From then on the one that came last leads: it alone takes steps,
//! and the others stand where it stands. The first state that is not shared
//! ends the group.

use super::*;

impl Playback {
    /// Nothing but the end of a pause or of a gathering moves the role on.
    pub(super) fn blocked(&self) -> bool {
        matches!(self.control, CONTROL_GROUP | CONTROL_PAUSE)
    }

    /// The end of its clips is only reported now.
    fn stop_waiting(&mut self) {
        self.watched |= std::mem::take(&mut self.playing);
        self.holders.clear();
        self.loose.extend(self.tracks.keys());
        if let Some(request) = &mut self.destination {
            request.flags &= !WAIT_BRIDGE;
        }
    }

    /// A gathering takes the place of whatever else the role waits for.
    pub(super) fn wait_for_others(&mut self) {
        self.stop_waiting();
        self.control = CONTROL_GROUP;
    }
}

impl SavedDriver {
    pub(super) fn is_shared(&self, state: u32) -> bool {
        self.graph
            .transitions
            .get(&state)
            .is_some_and(|state| state.flags & SYNC != 0)
    }

    pub(in crate::saved_sacs) fn joins(&self, state: u32) -> bool {
        self.graph
            .transitions
            .get(&state)
            .is_some_and(|state| state.flags & JOIN != 0)
    }

    /// The roles besides `actor` that stand in a state, in creation order.
    fn others(&self, actor: u32) -> Vec<u32> {
        self.roles()
            .into_iter()
            .filter(|&name| name != actor && self.stands(name))
            .collect()
    }

    /// Every role that was used, in creation order.
    pub(super) fn roles(&self) -> Vec<u32> {
        let mut names = self.walkers.clone();
        names.extend(
            self.actors
                .keys()
                .filter(|name| !self.walkers.contains(name)),
        );
        names
    }

    /// The role that takes the steps of the group. One that stands nowhere
    /// moves nobody, so it leads no group either.
    pub(super) fn leader(&self) -> Option<u32> {
        (self.selected_actor != 0 && self.stands(self.selected_actor))
            .then_some(self.selected_actor)
    }

    /// Whether everybody else already stands in the join state `state`.
    pub(super) fn completes_gathering(&self, actor: u32, state: u32) -> bool {
        self.others(actor)
            .into_iter()
            .all(|name| match self.actors.get(&name) {
                Some(other) => other.current == state,
                None => self.playback(name).current == state,
            })
    }

    /// The last role has arrived. It leads from now on, and nobody waits for
    /// a clip or a bridge any more.
    pub(super) fn gather(&mut self, leader: u32, p: &mut Playback) {
        for name in self.others(leader) {
            let mut other = self.take_playback(name);
            other.stop_waiting();
            other.control = 0;
            other.dirty = true;
            self.actors.insert(name, other);
        }
        p.stop_waiting();
        p.control = 0;
        self.selected_actor = leader;
    }

    /// A group leaves its shared states only together: while a role has no
    /// target, is paused or waits for a bridge, the leader stays.
    pub(super) fn group_stays(&self, actor: u32, p: &Playback) -> bool {
        let Some(target) = p.destination else {
            return false;
        };
        self.selected_actor == actor
            && !self.is_shared(target.state)
            && self.others(actor).into_iter().any(|name| {
                let restored;
                let other = match self.actors.get(&name) {
                    Some(other) => other,
                    None => {
                        restored = self.playback(name);
                        &restored
                    }
                };
                other.destination.is_none()
                    || other.waits_for_bridge()
                    || other.control == CONTROL_PAUSE
            })
    }

    /// Whether an update would take the role further.
    pub(super) fn may_step(&self, actor: u32, p: &Playback) -> bool {
        p.dirty
            && !p.blocked()
            && self.leader().map_or(true, |leader| {
                let clip = p.playing
                    && !p
                        .destination
                        .is_some_and(|r| r.flags & (INTERRUPT | NO_WAIT) != 0);
                leader == actor && (clip || !self.group_stays(actor, p))
            })
    }

    /// After a step of the leader the others stand where it stands. `reached`
    /// is the target it just reached: it counts for all who wanted it.
    pub(super) fn follow_leader(&mut self, leader: u32, reached: Option<u32>, out: &mut Frame) {
        let Some(lead) = self.actors.get(&leader) else {
            return;
        };
        let (current, returning) = (lead.current, lead.returning);
        let target = lead.destination.map(|request| request.state);
        let one_shot = self
            .graph
            .transitions
            .get(&current)
            .is_some_and(|state| state.flags & ONE_SHOT != 0);
        for name in self.others(leader) {
            let mut p = self.take_playback(name);
            let left = std::mem::replace(&mut p.current, current);
            if left != current {
                Self::notify_bridge(&mut p, current, one_shot, out);
            }
            if reached.is_some() && p.destination.map(|request| request.state) == reached {
                p.destination = None;
                if let Some(&request) = p.queue.front() {
                    self.start(name, &mut p, request, out);
                    p.queue.pop_front();
                } else if one_shot && p.returning != 0 {
                    let request = Request {
                        state: p.returning,
                        flags: NORMAL,
                    };
                    self.start(name, &mut p, request, out);
                }
            }
            p.returning = returning;
            let own = p.destination.map(|request| request.state);
            if own.is_none() || own == target {
                p.pending = 0;
                p.loop_state = 0;
            }
            self.actors.insert(name, p);
        }
    }

    /// The clip of a role that is led goes on to its end and is reported.
    pub(super) fn end_clip_in_group(&mut self, actor: u32, p: &mut Playback, out: &mut Frame) {
        if !p.playing || p.blocked() {
            return;
        }
        p.forget_ended_tracks();
        if !p.has_held_track() {
            p.forget_stopped_holders();
            let graph = Arc::clone(&self.graph);
            self.finish_wait(actor, p, &graph, out);
        }
    }

    /// Another role decides when this one goes on.
    #[cfg(any(native_stubs, test))]
    pub(super) fn waits_for_others(&self, actor: u32) -> bool {
        self.leader().is_some()
            || self
                .actors
                .get(&actor)
                .is_some_and(|p| p.control == CONTROL_GROUP)
    }

    /// The role that takes a request. The leader takes one for a shared
    /// state, unless the way of the role itself is shared from end to end.
    pub(super) fn recipient(&self, actor: u32, state: u32) -> u32 {
        let Some(leader) = self.leader().filter(|&leader| leader != actor) else {
            return actor;
        };
        if !self.is_shared(state) || !self.stands(actor) {
            return actor;
        }
        let mut at = match self.actors.get(&actor) {
            Some(p) => p.current,
            None => self.playback(actor).current,
        };
        // The path visits a state at most once.
        for _ in 0..=self.graph.transitions.len() {
            match next_edge(&self.graph, at, state, Way::ToTarget) {
                Some(next) if next == state => return actor,
                Some(next) if next != at && self.is_shared(next) => at = next,
                _ => break,
            }
        }
        leader
    }
}
