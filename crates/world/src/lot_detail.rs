//! Requested detail residency for the lots of one active saved world.

use std::collections::BTreeMap;

/// Result of examining a lot or all current detailed lot requests.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Unknown = 0,
    Absent = 1,
    Pending = 2,
    Complete = 3,
    Failed = 4,
}

/// The completion points required by the detailed lot renderer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Components {
    pub spatial_updates: Status,
    pub wall_geometry: Status,
    pub room_lighting: Status,
}

impl Components {
    pub fn status(self) -> Status {
        let components = [self.spatial_updates, self.wall_geometry, self.room_lighting];
        if components.contains(&Status::Failed) {
            Status::Failed
        } else if components.contains(&Status::Pending) {
            Status::Pending
        } else if components.iter().all(|status| *status == Status::Complete) {
            Status::Complete
        } else {
            Status::Unknown
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Idle,
    Pending,
    Drawing,
    Loaded,
    Unsupported,
    Failed,
}

struct Lot {
    priority: u32,
    revision: u64,
    phase: Phase,
}

/// An in-flight request for one frame of a particular lot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    pub lot: u64,
    pub revision: u64,
}

/// Owns the requested and installed detail states, independent of the render thread.
pub struct Registry {
    active: u64,
    lots: BTreeMap<u64, Lot>,
}

impl Registry {
    /// Starts with the selected household's lot requested.
    pub fn new(lots: impl IntoIterator<Item = u64>, active: u64) -> Self {
        let lots = lots
            .into_iter()
            .map(|id| {
                let phase = if id == active {
                    Phase::Pending
                } else {
                    Phase::Idle
                };
                (
                    id,
                    Lot {
                        priority: 0,
                        revision: 0,
                        phase,
                    },
                )
            })
            .collect();
        Self { active, lots }
    }

    /// Whether the world's lot manager holds `lot`. TS3W's
    /// `World_LotSetDetailPriority` (`0x788600`) ignores other lot ids.
    pub fn contains(&self, lot: u64) -> bool {
        self.lots.contains_key(&lot)
    }

    /// Sets the stock PlayerSim/Home/Active detail-priority flags for a known lot.
    pub fn set_priority(&mut self, lot: u64, priority: u32) -> bool {
        let Some(state) = self.lots.get_mut(&lot).filter(|_| priority & !7 == 0) else {
            return false;
        };
        let wanted = lot == self.active || priority != 0;
        let was_wanted = state.phase != Phase::Idle;
        if wanted != was_wanted {
            let Some(revision) = state.revision.checked_add(1) else {
                return false;
            };
            state.revision = revision;
            state.phase = if wanted { Phase::Pending } else { Phase::Idle };
        }
        state.priority = priority;
        true
    }

    /// Returns status for the monitor's selector-zero lot predicate.
    /// Unrequested lots do not keep a global monitor pending.
    pub fn status(&self, lot: u64, selector: u32) -> Status {
        let state = self.lots.get(&lot);
        if lot != 0 && state.is_none() {
            // The world manager exists and there is no lot to wait for.
            return Status::Complete;
        }
        if selector != 0 {
            return Status::Unknown;
        }
        if let Some(state) = state {
            return match state.phase {
                Phase::Pending | Phase::Drawing => Status::Pending,
                Phase::Failed => Status::Failed,
                Phase::Unsupported => Status::Unknown,
                Phase::Idle | Phase::Loaded => Status::Complete,
            };
        }
        if self.lots.values().any(|state| state.phase == Phase::Failed) {
            return Status::Failed;
        }
        if self
            .lots
            .values()
            .any(|state| matches!(state.phase, Phase::Pending | Phase::Drawing))
        {
            return Status::Pending;
        }
        if self
            .lots
            .values()
            .any(|state| state.phase == Phase::Unsupported)
        {
            return Status::Unknown;
        }
        Status::Complete
    }

    /// Claims the highest-priority eligible lot. A renderer can process one lot at a time.
    pub fn next_frame(&mut self, lot: u64) -> Option<Request> {
        if self
            .lots
            .values()
            .any(|state| state.phase == Phase::Drawing)
        {
            return None;
        }
        let (&id, state) = self
            .lots
            .iter_mut()
            .filter(|(id, state)| (lot == 0 || **id == lot) && state.phase == Phase::Pending)
            .max_by_key(|(id, state)| {
                (
                    if **id == self.active {
                        4
                    } else {
                        state.priority
                    },
                    std::cmp::Reverse(**id),
                )
            })?;
        state.phase = Phase::Drawing;
        Some(Request {
            lot: id,
            revision: state.revision,
        })
    }

    /// Reports whether a requested frame made its detail resources available.
    pub fn finish_frame(&mut self, request: Request, status: Status) {
        let Some(state) = self
            .lots
            .get_mut(&request.lot)
            .filter(|state| state.revision == request.revision && state.phase == Phase::Drawing)
        else {
            return;
        };
        state.phase = match status {
            Status::Complete => Phase::Loaded,
            Status::Failed => Phase::Failed,
            Status::Pending => Phase::Pending,
            Status::Unknown | Status::Absent => Phase::Unsupported,
        };
    }

    /// Returns the currently requested generation, used to release unrequested assets.
    pub fn requested_revision(&self, lot: u64) -> Option<u64> {
        self.lots
            .get(&lot)
            .filter(|state| state.phase != Phase::Idle)
            .map(|state| state.revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_tracks_all_requests_and_only_in_scope_selector() {
        let mut world = Registry::new([1, 2, 3], 1);
        assert_eq!(world.status(0, 0), Status::Pending);
        assert_eq!(world.status(2, 0), Status::Complete);
        assert_eq!(world.status(99, 0), Status::Complete);
        assert_eq!(world.status(99, 1), Status::Complete);
        assert_eq!(world.status(1, 1), Status::Unknown);
        assert!(world.set_priority(2, 2));
        assert!(!world.set_priority(99, 2));
        assert!(world.contains(3) && !world.contains(u64::MAX));
        assert!(!world.set_priority(3, 8));
        let active = world.next_frame(0).unwrap();
        assert_eq!(active.lot, 1);
        assert_eq!(world.next_frame(0), None);
        world.finish_frame(active, Status::Pending);
        let active = world.next_frame(0).unwrap();
        world.finish_frame(active, Status::Complete);
        assert_eq!(world.status(0, 0), Status::Pending);
        let other = world.next_frame(0).unwrap();
        assert_eq!(other.lot, 2);
        world.finish_frame(other, Status::Failed);
        assert_eq!(world.status(0, 0), Status::Failed);
        assert!(world.set_priority(2, 0));
        assert_eq!(world.status(0, 0), Status::Complete);
    }

    #[test]
    fn stale_completion_cannot_satisfy_a_new_request() {
        let mut world = Registry::new([1, 2], 1);
        assert!(world.set_priority(2, 2));
        let old = world.next_frame(2).unwrap();
        assert!(world.set_priority(2, 0));
        assert!(world.set_priority(2, 2));
        let new = world.next_frame(2).unwrap();
        assert_ne!(old, new);
        world.finish_frame(old, Status::Complete);
        assert_eq!(world.status(2, 0), Status::Pending);
        world.finish_frame(new, Status::Complete);
        assert_eq!(world.status(2, 0), Status::Complete);
    }

    #[test]
    fn component_readiness_preserves_failure_pending_and_unknown() {
        let mut components = Components {
            spatial_updates: Status::Complete,
            wall_geometry: Status::Complete,
            room_lighting: Status::Complete,
        };
        assert_eq!(components.status(), Status::Complete);
        components.room_lighting = Status::Unknown;
        assert_eq!(components.status(), Status::Unknown);
        components.wall_geometry = Status::Pending;
        assert_eq!(components.status(), Status::Pending);
        components.spatial_updates = Status::Failed;
        assert_eq!(components.status(), Status::Failed);
    }

    #[test]
    fn an_uncovered_lot_does_not_become_loaded_or_keep_rendering() {
        let mut world = Registry::new([1, 2], 1);
        assert!(world.set_priority(2, 2));
        let active = world.next_frame(0).unwrap();
        world.finish_frame(active, Status::Complete);
        let other = world.next_frame(0).unwrap();
        world.finish_frame(other, Status::Unknown);
        assert_eq!(world.status(2, 0), Status::Unknown);
        assert_eq!(world.status(0, 0), Status::Unknown);
        assert_eq!(world.next_frame(0), None);
        assert!(world.set_priority(2, 0));
        assert_eq!(world.status(0, 0), Status::Complete);
    }
}
