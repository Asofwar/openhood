//! What a driver still owes once no script holds its handle.

use super::*;

impl Playback {
    /// A target the actor still moves to, or will once its bridge or its
    /// pause ends. A target nothing leads to any more holds no driver: the
    /// original clears it, here a refused pass leaves it behind.
    fn has_errand(&self) -> bool {
        self.destination
            .is_some_and(|r| self.dirty || self.control == 6 || r.flags & WAIT_BRIDGE != 0)
    }
}

impl SavedDriver {
    /// Sets restored actors in motion that no request has touched yet.
    /// Otherwise they would wait for a call that can no longer come.
    pub(crate) fn resume_restored(&mut self) {
        let DriverSource::Saved(saved) = &self.source else {
            return;
        };
        let names: Vec<_> = saved.actors.iter().map(|actor| actor.name).collect();
        for name in names {
            if self.actors.contains_key(&name) {
                continue;
            }
            let mut playback = self.playback(name);
            if let Some(request) = playback.destination {
                playback.dirty = playback.control != 6 && request.flags & WAIT_BRIDGE == 0;
                self.actors.insert(name, playback);
            }
        }
    }

    /// The original drops a driver without a script handle as soon as no
    /// actor has a target and no decision or load is pending. OpenHood
    /// decides at once, so only a queued first entry is left to wait for.
    /// A clip that still plays does not count.
    pub(crate) fn is_idle(&self) -> bool {
        self.pending_entry().is_none() && !self.actors.values().any(Playback::has_errand)
    }

    /// Stops all work of an idle driver without a handle. It may stay a
    /// little longer for its props, but plays, answers and reports nothing.
    pub(crate) fn settle(&mut self) {
        self.event_queue = None;
        for playback in self.actors.values_mut() {
            playback.dirty = false;
            playback.watched = false;
            playback.callbacks.clear();
        }
    }

    /// Stops the clips that still play on objects no role names any more.
    /// The record of a clip keeps its object when `SetActor` replaces it.
    pub(super) fn stop_left_behind(&self, out: &mut Frame) {
        let tracks = self.actors.values().flat_map(|playback| &playback.tracks);
        for (&(object, priority), clip) in tracks {
            if clip.strong_count() != 0 && !self.bindings.values().any(|&bound| bound == object) {
                out.changes.push(TrackChange::Stop { object, priority });
            }
        }
    }

    /// Whether a clip this driver started still plays while it has props.
    /// In the original each clip shares the role records it binds, and an
    /// owned object goes with the last holder of its role.
    pub(crate) fn props_in_use(&self) -> bool {
        self.owned_props
            .iter()
            .any(|role| self.bindings.get(role).is_some_and(|&object| object != 0))
            && self
                .actors
                .values()
                .flat_map(|playback| playback.tracks.values())
                .any(|clip| clip.strong_count() != 0)
    }
}
