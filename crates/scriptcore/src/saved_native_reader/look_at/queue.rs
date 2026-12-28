//! An animation controller keeps its own reference after a script releases
//! its handle. Disjoint joint masks can advance on the same controller.

use super::{Event, Phase, Task};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Track {
    clock: f32,
    order: Vec<u32>,
}

#[derive(Default)]
pub(in crate::saved_native_reader) struct Queue {
    pub(super) tasks: BTreeMap<u32, Task>,
    tracks: BTreeMap<u64, Track>,
    pub(super) motion: BTreeMap<u64, super::motion::Motion>,
    pub(super) stands: BTreeMap<u64, super::ground::Stand>,
    pub(super) events: Vec<(u32, Event)>,
    refused: BTreeSet<u64>,
}

impl Queue {
    pub(super) fn insert(&mut self, id: u32, task: Task) {
        self.tasks.insert(id, task);
    }

    pub(super) fn public(&self, id: u32) -> Option<&Task> {
        self.tasks.get(&id).filter(|t| t.public)
    }

    pub(super) fn write(&mut self, id: u32, before_enable: bool, f: impl FnOnce(&mut Task)) {
        if let Some(task) = self
            .tasks
            .get_mut(&id)
            .filter(|t| t.public && (!before_enable || !t.enabled))
        {
            f(task);
        }
    }

    pub(super) fn enable(&mut self, id: u32) -> bool {
        let Some(task) = self.public(id) else {
            return false;
        };
        if task.enabled {
            return true;
        }
        let track = self.tracks.entry(task.owner).or_default();
        let pos = track
            .order
            .partition_point(|other| self.tasks[other].priority > self.tasks[&id].priority);
        track.order.insert(pos, id);
        let task = self.tasks.get_mut(&id).unwrap();
        task.enabled = true;
        if task.phase != Phase::Finished {
            task.phase = Phase::Queued;
        }
        true
    }

    pub(super) fn destroy(&mut self, id: u32) -> bool {
        let Some(task) = self.tasks.get_mut(&id).filter(|t| t.public) else {
            return false;
        };
        task.public = false;
        let registered = std::mem::take(&mut task.handler);
        if !task.enabled
            || !self
                .tracks
                .get(&task.owner)
                .is_some_and(|track| track.order.contains(&id))
        {
            self.tasks.remove(&id);
        }
        registered
    }

    /// Drop the owner's joint changes for this step. True only the first
    /// time, so each owner is reported once while it stays in the queue.
    pub(super) fn refuse(&mut self, owner: u64) -> bool {
        self.motion.remove(&owner);
        self.refused.insert(owner)
    }

    pub(in crate::saved_native_reader) fn forget(&mut self, owner: u64) {
        self.refused.remove(&owner);
        self.tracks.remove(&owner);
        self.motion.remove(&owner);
        self.tasks.retain(|_, task| task.owner != owner);
    }

    pub(super) fn stop(
        &mut self,
        id: u32,
        immediate: bool,
        angle: impl FnOnce(&Task) -> Option<f32>,
    ) {
        let Some(task) = self.tasks.get_mut(&id) else {
            return;
        };
        let arc = if immediate || matches!(task.phase, Phase::Finished | Phase::Returning { .. }) {
            None
        } else {
            angle(task)
        };
        if let Some(event) = task.stop(immediate, arc) {
            if task.handler {
                self.events.push((id, event));
            }
        }
    }

    pub(super) fn flush(
        &mut self,
        owner: u64,
        priority: i32,
        mut angle: impl FnMut(&Task) -> Option<f32>,
    ) -> i32 {
        let Some(track) = self.tracks.get(&owner) else {
            return 0;
        };
        let mut count = 0;
        for id in track.order.clone() {
            let task = &self.tasks[&id];
            if task.phase == Phase::Finished || (priority != -1 && priority != task.priority) {
                continue;
            }
            count += 1;
            self.stop(id, !task.started, &mut angle);
        }
        count
    }

    /// Note who stands on the ground in this step.
    pub(super) fn stand(&mut self, reader: &super::Reader) {
        self.stands = super::ground::stands(reader);
    }

    /// Mounts come before their riders.
    pub(super) fn owners(&self) -> Vec<u64> {
        let mut owners: Vec<_> = self.tracks.keys().copied().collect();
        owners.extend(
            self.motion
                .keys()
                .filter(|owner| !self.tracks.contains_key(*owner))
                .copied(),
        );
        owners.extend(
            (self.stands.keys())
                .filter(|owner| {
                    !self.tracks.contains_key(*owner) && !self.motion.contains_key(*owner)
                })
                .copied(),
        );
        owners.sort_by_key(|owner| self.stands.get(owner).is_some_and(|s| s.mount().is_some()));
        owners
    }

    pub(super) fn select(&mut self, owner: u64) -> Vec<u32> {
        let Some(track) = self.tracks.get_mut(&owner) else {
            return Vec::new();
        };
        track.order.retain(|id| {
            let task = &self.tasks[id];
            if task.phase != Phase::Finished {
                return true;
            }
            if !task.public {
                self.tasks.remove(id);
            }
            false
        });
        if track.order.is_empty() {
            self.tracks.remove(&owner);
            return Vec::new();
        }
        let mut taken = 0;
        track
            .order
            .iter()
            .copied()
            .filter(|id| {
                let task = &self.tasks[id];
                if task.joints & !taken == 0 {
                    return false;
                }
                if !matches!(task.phase, Phase::Returning { .. }) {
                    taken |= task.joints;
                }
                true
            })
            .take(10)
            .collect()
    }

    pub(super) fn tick(
        &mut self,
        owner: u64,
        dt: f32,
        mut angle: impl FnMut(&Task) -> Option<f32>,
    ) -> Option<super::phase::Target> {
        let selected = self.select(owner);
        let track = self.tracks.get_mut(&owner)?;
        track.clock += dt;
        let wrap = track.clock > 3600.;
        if wrap {
            track.clock -= 3600.;
        }
        for id in &track.order {
            let task = self.tasks.get_mut(id).unwrap();
            if wrap {
                task.rebase(3600.);
            }
            if !task.started && !selected.contains(id) {
                continue;
            }
            let arc = if task.phase == Phase::Queued {
                angle(task)
            } else {
                None
            };
            if let Some(event) = task.advance(track.clock, arc) {
                if task.handler {
                    self.events.push((*id, event));
                }
            }
        }
        selected
            .into_iter()
            .map(|id| &self.tasks[&id])
            .find(|t| t.phase != Phase::Finished)
            .map(|t| t.target)
    }
}
