//! Materialize the current actor walkers and the clips they started.
use super::{Bridge, DriverSource, Playback, SavedDriver, CONTROL_BRIDGE, NORMAL, WAIT_BRIDGE};
use crate::saved_sacs::{repair, GraphDefinitions};
use oh_formats::save_native::sacs::{Actor, Driver, DriverOperation, Layer, Track};

impl SavedDriver {
    pub(crate) fn persisted(
        &self,
        mut ordinal: impl FnMut(Bridge) -> Option<i32>,
    ) -> Option<Driver> {
        let mut result = match &self.source {
            DriverSource::Saved(saved) => saved.clone(),
            DriverSource::Runtime { key, _priority, .. } => Driver {
                graph: *key,
                header_reserved: 0,
                priority: Some(*_priority),
                extra_options: Vec::new(),
                actors: Vec::new(),
                selected_actor: 0,
                parameter_flags: [0; 2],
                parameters: Vec::new(),
                text_parameters: Vec::new(),
            },
        };
        result.selected_actor = self.selected_actor;
        result
            .parameters
            .retain(|&(key, _)| !self.parameters.contains_key(&key));
        result
            .text_parameters
            .retain(|(key, _)| !self.parameters.contains_key(key));
        for &key in &self.parameter_order {
            if let Some(text) = self.text_parameters.get(&key) {
                result
                    .text_parameters
                    .push((key, text.encode_utf16().collect()));
            } else {
                result.parameters.push((key, *self.parameters.get(&key)?));
            }
        }

        for &name in &self.walkers {
            if !result.actors.iter().any(|a| a.name == name) {
                result.actors.push(empty_actor(name));
            }
        }
        for actor in &mut result.actors {
            let name = actor.name;
            actor.object = self.bindings.get(&name).copied().unwrap_or_default();
            actor.version = (actor.version & !3)
                | u16::from(self.owned_props.contains(&name))
                | (u16::from(self.mirrored.contains(&name)) << 1);
            if let Some(current) = self.actors.get(&name) {
                current.persist(actor, &self.graph, &mut ordinal)?;
                // A driver that has not moved yet still has the clips of its save.
                if !self.restored {
                    current
                        .persist_clips(actor, |priority| priority == self.animation_priority(0, 0));
                }
            } else if matches!(self.source, DriverSource::Runtime { .. }) {
                self.playback(name)
                    .persist(actor, &self.graph, &mut ordinal)?;
            } else {
                renumber(actor, &mut ordinal)?;
            }
        }
        if let Some(kept) = &self.kept {
            if result == repair::empty_driver(kept.graph) {
                result = (**kept).clone();
                for actor in &mut result.actors {
                    renumber(actor, &mut ordinal)?;
                }
            }
        }
        Some(result)
    }
}

/// Points saved answers at the slots their drivers have in the new save.
fn renumber(actor: &mut Actor, ordinal: &mut impl FnMut(Bridge) -> Option<i32>) -> Option<()> {
    for op in &mut actor.operations {
        if let Ok(index) = usize::try_from(op.driver) {
            op.driver = ordinal(Bridge::Saved(index, op.value))?;
        }
    }
    Some(())
}

impl Playback {
    fn persist(
        &self,
        actor: &mut Actor,
        graph: &GraphDefinitions,
        ordinal: &mut impl FnMut(Bridge) -> Option<i32>,
    ) -> Option<()> {
        actor.states = [
            self.current,
            self.last_played,
            self.loop_state,
            self.pending,
            self.returning,
            self.destination.map_or(0, |v| v.state),
        ];
        actor.flags = self.destination.map_or(0, |v| v.flags);
        // The end of a clip has already answered instead of the bridge, only
        // the next update of the driver comes after this save. A watched clip
        // in its last moments is saved as the awaited one and answers then.
        let plays = self.hears_live_clip() && (self.watched || !self.is_let_go(graph));
        if self.watches() && !plays && self.end_frees() {
            actor.flags &= !WAIT_BRIDGE;
        }
        let waits = actor.flags & WAIT_BRIDGE != 0;
        actor.control = if waits && self.control != 6 {
            CONTROL_BRIDGE
        } else {
            self.control
        };
        actor.queued_states = self.queue.iter().map(|q| (q.state, q.flags)).collect();
        actor.operations.retain(|op| op.driver == -1);
        for &(state, bridge) in &self.callbacks {
            let (Bridge::Live(_, value) | Bridge::Saved(_, value)) = bridge;
            actor.operations.push(DriverOperation {
                state,
                value,
                driver: ordinal(bridge)?,
            });
        }
        Some(())
    }

    /// Lists the clips that still play or wait to. After a load the game and
    /// OpenHood find them on their tracks by number. The control word says
    /// whether the actor waits for one of them: the game knows a wait for
    /// the start of a clip and one for its end, and only one clip can end it.
    pub(super) fn persist_clips(&self, actor: &mut Actor, own_priority: impl Fn(u32) -> bool) {
        const REPORTED: u8 = 1;
        const LEADING: u8 = 2;
        /// The clip has not started.
        const QUEUED: u8 = 4;
        const CONTROL_START: u32 = 1;
        const CONTROL_END: u32 = 2;
        let track = &mut actor.track;
        track.layers.clear();
        track.counter = 0;
        // Without a clip the end has come since the last update of the driver.
        // It is still owed, and a load reports it for an actor that waits for
        // a clip nobody plays.
        let mut wait = CONTROL_END;
        let older = self.older.iter().map(|(key, clip)| (key, clip, false));
        let latest = self.tracks.iter().map(|(key, clip)| (key, clip, true));
        for (&key, clip, latest) in older.chain(latest) {
            let Some(clip) = clip.upgrade() else {
                continue;
            };
            let (object, priority) = key;
            let leads = object == actor.object && own_priority(priority);
            let mut flags = if leads { LEADING } else { 0 };
            if clip.end.reached() {
                flags |= REPORTED;
            }
            if !clip.started() {
                flags |= QUEUED;
            }
            let holds = latest && !self.loose.contains(&key) && (self.playing || self.watched);
            // The numbers grow, so this is the clip that was started last.
            if holds && clip.serial() > track.counter {
                track.counter = clip.serial();
                wait = if clip.started() {
                    CONTROL_END
                } else {
                    CONTROL_START
                };
            }
            track.layers.push(Layer {
                id: object,
                value: clip.serial(),
                flags: [flags, 0, 0],
                bindings: clip.links(),
            });
        }
        if matches!(actor.control, 0..=3 | 7) {
            let owed = self.watched && !self.hears_live_clip();
            actor.control = if self.playing || owed { wait } else { 0 };
        }
        if let Some(request) = self.destination {
            track.flags[0] = u8::from(request.flags & NORMAL == 0);
        }
    }
}

pub(super) fn empty_actor(name: u32) -> Actor {
    Actor {
        name,
        version: 0,
        object: 0,
        extra_options: Vec::new(),
        extension: None,
        states: [0; 6],
        flags: 0,
        control: 0,
        queued_states: Vec::new(),
        operations: Vec::new(),
        track: Track {
            flags: [0; 2],
            options: Vec::new(),
            layers: Vec::new(),
            counter: 0,
        },
    }
}
