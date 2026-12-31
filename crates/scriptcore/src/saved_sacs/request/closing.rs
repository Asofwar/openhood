//! What a driver still owes once no script holds its handle.

use super::*;

/// The object, the priority and the ticket of a clip a driver started.
pub(in crate::saved_sacs) type ClipRecord = ((u64, u32), std::sync::Weak<ActiveClip>);

/// A clip a save names for an actor of a driver.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) struct RestoredClip {
    pub object: u64,
    pub serial: u32,
    /// The actor goes on when this clip ends.
    pub awaited: bool,
    pub names: EventNames,
}

/// Finds the clip and gives its priority and ticket, made out to the driver.
pub(crate) type FindClip<'a> = &'a mut dyn FnMut(RestoredClip) -> Option<(u32, Arc<ActiveClip>)>;

fn stop_clip(((object, priority), clip): ClipRecord) -> Option<TrackChange> {
    Some(TrackChange::StopClip {
        object,
        priority,
        ticket: clip.upgrade()?,
    })
}

impl Playback {
    /// A target the actor still moves to, or will once its bridge or its
    /// pause ends. A target nothing leads to any more holds no driver: the
    /// original clears it, here a refused pass leaves it behind.
    fn has_errand(&self) -> bool {
        self.destination
            .is_some_and(|r| self.dirty || self.control == 6 || r.flags & WAIT_BRIDGE != 0)
    }

    /// Forgets the clips and stops those that still play or wait to.
    pub(super) fn take_clips(&mut self) -> impl Iterator<Item = TrackChange> {
        self.records().filter_map(stop_clip)
    }

    /// Hands out every clip that may still play or wait to.
    fn records(&mut self) -> impl Iterator<Item = ClipRecord> {
        let older = std::mem::take(&mut self.older);
        let tracks = std::mem::take(&mut self.tracks);
        // The later ones first: one that is stopped must not let them start.
        tracks.into_iter().chain(older.into_iter().rev())
    }
}

impl SavedDriver {
    /// Sets every restored actor that stands in a state in motion, once
    /// after a load. The original marks them all: one goes on to its
    /// target, one takes the next round of its loop, the rest say that they
    /// are idle. Without this an actor would wait for a call that may never
    /// come.
    ///
    /// The original also takes up the clips the save lists for an actor. It
    /// drops those that play no more.
    pub(crate) fn resume_restored(&mut self, find: FindClip<'_>) {
        if !std::mem::take(&mut self.restored) {
            return;
        }
        for name in self.walkers.clone() {
            if !self.stands(name) {
                continue;
            }
            let mut playback = self.take_playback(name);
            self.adopt_clips(name, &mut playback, find);
            if playback.waits_for_bridge() {
                // Without a clip only the answer moves the actor on.
                if playback.tracks.is_empty() {
                    self.trace_wait("SACS_BRIDGE_WAIT", name, &playback);
                }
            } else {
                playback.dirty |= playback.control != CONTROL_PAUSE;
                if playback.control == CONTROL_GROUP {
                    self.trace_wait("SACS_GROUP_WAIT", name, &playback);
                }
            }
            self.actors.insert(name, playback);
        }
    }

    /// Follows the clips the save lists for an actor again.
    fn adopt_clips(&self, name: u32, playback: &mut Playback, find: FindClip<'_>) {
        /// Bits of a saved clip: its end was reported, and it plays on the
        /// role itself with the priority of the driver.
        const REPORTED: u8 = 1;
        const LEADING: u8 = 2;
        let DriverSource::Saved(saved) = &self.source else {
            return;
        };
        let Some(track) = saved.actors.iter().find(|a| a.name == name) else {
            return;
        };
        let track = &track.track;
        // Two clips of one track share a place, which the awaited one takes.
        let mut layers: Vec<_> = track.layers.iter().collect();
        layers.sort_by_key(|layer| layer.value == track.counter);
        for layer in layers {
            let awaited = layer.value == track.counter;
            let object = |role| self.bindings.get(&role).copied().unwrap_or(0);
            let clip = RestoredClip {
                object: layer.id,
                serial: layer.value,
                awaited: awaited && playback.playing,
                names: EventNames::restored(&layer.bindings, object),
            };
            let Some((priority, ticket)) = find(clip) else {
                continue;
            };
            let key = (layer.id, priority);
            // The last moments of a clip that has answered end no wait.
            if awaited || layer.flags[0] & (LEADING | REPORTED) == LEADING {
                playback.holders.insert(key, ticket.end.clone());
            }
            if awaited {
                playback.loose.remove(&key);
                playback.watched = playback.waits_for_bridge() && layer.flags[0] & REPORTED == 0;
            } else {
                playback.loose.insert(key);
            }
            let before = playback.tracks.insert(key, Arc::downgrade(&ticket));
            playback.older.extend(before.map(|before| (key, before)));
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
    /// little longer for its clips, but plays, answers and reports nothing.
    pub(crate) fn settle(&mut self) {
        self.event_queue = None;
        for playback in self.actors.values_mut() {
            playback.dirty = false;
            playback.watched = false;
            playback.callbacks.clear();
        }
    }

    /// Keeps the clips of a role that forgets where it stands.
    pub(in crate::saved_sacs) fn leave_clips(&mut self, playback: &mut Playback) {
        self.left_clips.extend(playback.records());
        self.left_clips.retain(|(_, clip)| clip.strong_count() != 0);
    }

    /// Stops every clip of a driver its component drops. The record of a
    /// clip keeps its object: the role may name another one by now or none.
    #[cfg(native_stubs)]
    pub(crate) fn stop_clips(&mut self, out: &mut Frame) {
        out.changes
            .extend(self.left_clips.drain(..).filter_map(stop_clip));
        for playback in self.actors.values_mut() {
            out.changes.extend(playback.take_clips());
        }
    }

    /// Whether a clip this driver started still plays and needs its roles:
    /// for its events, or because the driver has props. In the original each
    /// clip shares the role records, and an owned object goes with the last
    /// holder of its role.
    pub(crate) fn roles_in_use(&self) -> bool {
        let props = self
            .owned_props
            .iter()
            .any(|role| self.bindings.get(role).is_some_and(|&object| object != 0));
        self.actors
            .values()
            .flat_map(|p| {
                p.tracks
                    .values()
                    .chain(p.older.iter().map(|(_, clip)| clip))
            })
            .chain(self.left_clips.iter().map(|(_, clip)| clip))
            .filter_map(std::sync::Weak::upgrade)
            .any(|clip| props || clip.names_roles.get().is_some())
    }
}
