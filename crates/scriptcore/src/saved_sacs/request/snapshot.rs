//! Materialize the current actor walkers, retaining opaque saved track data.
use super::{Bridge, DriverSource, Playback, SavedDriver, CONTROL_BRIDGE, WAIT_BRIDGE};
use crate::saved_sacs::repair;
use oh_formats::save_native::sacs::{Actor, Driver, DriverOperation, Track};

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
                current.persist(actor, &mut ordinal)?;
            } else if matches!(self.source, DriverSource::Runtime { .. }) {
                self.playback(name).persist(actor, &mut ordinal)?;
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
        ordinal: &mut impl FnMut(Bridge) -> Option<i32>,
    ) -> Option<()> {
        actor.states = [
            self.current,
            self.last_played,
            self.loop_state,
            self.destination.map_or(0, |v| v.state),
            self.returning,
            self.pending,
        ];
        actor.flags = self.destination.map_or(0, |v| v.flags);
        let waits = self.destination.is_some_and(|v| v.flags & WAIT_BRIDGE != 0);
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
}

fn empty_actor(name: u32) -> Actor {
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
