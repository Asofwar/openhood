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

/// Scene node categories used by the managed WaitForLot overload.
pub const SIM: u32 = 0x0020_0000;
pub const OBJECT: u32 = 0x0100_0000;
const SELECTORS: [u32; 3] = [SIM, OBJECT, SIM | OBJECT];

/// Resource state of an active model instance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrimaryModel {
    Empty,
    Loading,
    Failed,
    Assigned { geometry_ready: bool },
}

/// A scene node's independent sources of pending work at validation time.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ModelNode {
    /// None for a deferred instance with no active model request.
    pub primary: Option<PrimaryModel>,
    pub replacement: bool,
    /// A separate resource callback can keep the node busy.
    pub extra_work: bool,
    pub current_lod: Option<usize>,
    pub requested_lod: Option<usize>,
}

impl ModelNode {
    const BUILDING: u8 = 0x02;
    const SWITCHING: u8 = 0x40;

    fn flags(self) -> u8 {
        let loading = self.primary.is_some_and(|primary| {
            self.replacement
                || matches!(
                    primary,
                    PrimaryModel::Loading
                        | PrimaryModel::Assigned {
                            geometry_ready: false
                        }
                )
        });
        let mut flags = 0;
        if loading || self.extra_work {
            flags |= Self::BUILDING;
        }
        if self.requested_lod != self.current_lod {
            flags |= Self::SWITCHING;
        }
        flags
    }

    pub fn blocks_scene(self) -> bool {
        self.flags() & Self::BUILDING != 0
    }

    pub fn blocks_lot(self) -> bool {
        self.flags() & (Self::BUILDING | Self::SWITCHING) != 0
    }
}

/// A waiter owns its minimum scene scan number. Zero means that it has
/// not registered its scene request yet. No pointer crosses the DLL boundary.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Poll {
    pub status: i32,
    pub after: u64,
}

impl Poll {
    pub fn base(status: Status) -> Self {
        Self {
            status: status as i32,
            after: 0,
        }
    }
}

#[derive(Default)]
struct Scans {
    number: u64,
    // A completed request stays complete even if another model starts
    // building before the suspended script runs again.
    clear: [u64; SELECTORS.len()],
    queued: bool,
    // A frame has begun to read the lot and may have missed what came after.
    running: bool,
}

impl Scans {
    fn observe(&mut self, pending: u32) {
        self.queued = false;
        self.running = false;
        self.number = self.number.saturating_add(1);
        for (slot, mask) in self.clear.iter_mut().zip(SELECTORS) {
            if pending & mask == 0 {
                *slot = self.number;
            }
        }
    }
}

struct Lot {
    scans: Scans,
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
    /// The lot the window shows.
    shown: u64,
    /// The lot the window will show once it is open, or zero.
    coming: u64,
    lots: BTreeMap<u64, Lot>,
}

impl Registry {
    /// Starts with the selected household's lot requested.
    pub fn new(lots: impl IntoIterator<Item = u64>, shown: u64) -> Self {
        let lots = lots
            .into_iter()
            .map(|id| {
                let phase = if id == shown {
                    Phase::Pending
                } else {
                    Phase::Idle
                };
                (
                    id,
                    Lot {
                        scans: Scans::default(),
                        priority: 0,
                        revision: 0,
                        phase,
                    },
                )
            })
            .collect();
        Self {
            shown,
            coming: 0,
            lots,
        }
    }

    /// Whether the world's lot manager holds `lot`. TS3W's
    /// `World_LotSetDetailPriority` ignores other lot ids.
    pub fn contains(&self, lot: u64) -> bool {
        self.lots.contains_key(&lot)
    }

    /// Sets the stock PlayerSim/Home/Active detail-priority flags for a known lot.
    pub fn set_priority(&mut self, lot: u64, priority: u32) -> bool {
        let Some(state) = self.lots.get_mut(&lot).filter(|_| priority & !7 == 0) else {
            return false;
        };
        let previous = std::mem::replace(&mut state.priority, priority);
        if !self.request(lot) {
            self.lots.get_mut(&lot).unwrap().priority = previous;
            return false;
        }
        true
    }

    /// The priority the scripts gave a lot last.
    pub fn priority(&self, lot: u64) -> u32 {
        self.lots.get(&lot).map_or(0, |state| state.priority)
    }

    /// Requests the lot that the window wants to show next; the shown lot
    /// wants nothing. Returns the lot given up for it, if nobody needs it now.
    pub fn bring(&mut self, lot: u64) -> Option<u64> {
        let coming = if lot == self.shown { 0 } else { lot };
        let previous = std::mem::replace(&mut self.coming, coming);
        self.request(coming);
        self.release(previous)
    }

    /// The window shows `lot` from now on. Returns the lot it showed before,
    /// if nobody needs it now.
    pub fn show(&mut self, lot: u64) -> Option<u64> {
        let previous = std::mem::replace(&mut self.shown, lot);
        let unused = self.bring(lot);
        self.request(lot);
        self.release(previous).or(unused)
    }

    fn release(&mut self, lot: u64) -> Option<u64> {
        let requested = |world: &Self| world.requested_revision(lot).is_some();
        (requested(self) && self.request(lot) && !requested(self)).then_some(lot)
    }

    /// Starts or ends the detail of a lot as its users come and go.
    fn request(&mut self, lot: u64) -> bool {
        let Some(state) = self.lots.get_mut(&lot) else {
            return false;
        };
        let wanted = lot == self.shown || lot == self.coming || state.priority != 0;
        if wanted != (state.phase != Phase::Idle) {
            let Some(revision) = state.revision.checked_add(1) else {
                return false;
            };
            state.revision = revision;
            if !wanted {
                state.scans.observe(0);
            }
            state.phase = if wanted { Phase::Pending } else { Phase::Idle };
        }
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

    /// The lot manager gates registration. A nonzero selector for an existing
    /// lot then needs a later scan, even when the current scene is empty.
    pub fn poll(&self, lot: u64, selector: u32, after: u64) -> Poll {
        let base = self.status(lot, 0);
        if selector == 0 || base != Status::Complete {
            return Poll::base(base);
        }
        let Some(state) = self.lots.get(&self.scanned_lot(lot)) else {
            return Poll::base(Status::Complete);
        };
        let Some(index) = SELECTORS.iter().position(|&mask| mask == selector) else {
            return Poll::base(Status::Unknown);
        };
        if after != 0 && (state.phase == Phase::Idle || state.scans.clear[index] >= after) {
            return Poll::base(Status::Complete);
        }
        let after = if after == 0 {
            let scans = &state.scans;
            let Some(next) = scans.number.checked_add(1 + u64::from(scans.running)) else {
                return Poll::base(Status::Failed);
            };
            next
        } else {
            after
        };
        Poll {
            status: Status::Pending as i32,
            after,
        }
    }

    /// The lot whose nodes a waiter observes. A wait for all lots asks each lot
    /// for its detail and only the first lot of the list for its nodes: TS3W
    /// keeps one scene request per waiter. The place of a lot in the original
    /// list is unknown, so the lowest id is the first here.
    fn scanned_lot(&self, lot: u64) -> u64 {
        if lot != 0 {
            return lot;
        }
        self.lots.keys().next().copied().unwrap_or_default()
    }

    /// Coalesce the work of simultaneous waiters, not their selected masks.
    pub fn queue_scan(&mut self, lot: u64) -> Option<Request> {
        let lot = self.scanned_lot(lot);
        let state = self.lots.get_mut(&lot)?;
        if state.phase != Phase::Loaded || state.scans.queued {
            return None;
        }
        state.scans.queued = true;
        Some(Request {
            lot,
            revision: state.revision,
        })
    }

    /// A frame starts to read the lot. A waiter that comes from now on needs the scan after it.
    pub fn start_scan(&mut self, request: Request) {
        if let Some(state) = self
            .lots
            .get_mut(&request.lot)
            .filter(|state| state.revision == request.revision)
        {
            state.scans.running = true;
        }
    }

    /// A render completion only covers the residency that produced it.
    pub fn publish_nodes(&mut self, request: Request, pending: u32) {
        if let Some(state) = self
            .lots
            .get_mut(&request.lot)
            .filter(|s| s.revision == request.revision && s.phase != Phase::Idle)
        {
            state.scans.observe(pending);
        }
    }

    pub fn scan_requested(&self, request: Request) -> bool {
        self.lots.get(&request.lot).is_some_and(|state| {
            state.revision == request.revision && state.scans.queued && state.phase == Phase::Loaded
        })
    }

    pub fn fail_scan(&mut self, request: Request) {
        if self.scan_requested(request) {
            self.lots.get_mut(&request.lot).unwrap().phase = Phase::Failed;
        }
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
                    if **id == self.shown {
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
    fn scene_and_lot_masks_follow_the_model_node_fields() {
        use PrimaryModel::{Assigned, Empty, Failed, Loading};

        let ready = Assigned {
            geometry_ready: true,
        };
        let waiting = Assigned {
            geometry_ready: false,
        };
        for (primary, replacement, extra_work, requested_lod, expected) in [
            (None, false, false, 0, 0),
            (None, true, false, 0, 0),
            (Some(Empty), false, false, 0, 0),
            (Some(Failed), false, false, 0, 0),
            (Some(Failed), true, false, 0, 2),
            (Some(Loading), false, false, 0, 2),
            (Some(waiting), false, false, 0, 2),
            (Some(ready), false, false, 0, 0),
            (Some(ready), true, false, 0, 2),
            (None, false, true, 0, 2),
            (Some(ready), false, false, 1, 0x40),
            (Some(Loading), false, false, 1, 0x42),
        ] {
            let node = ModelNode {
                primary,
                replacement,
                extra_work,
                current_lod: Some(0),
                requested_lod: Some(requested_lod),
            };
            assert_eq!(node.flags(), expected, "{node:?}");
            assert_eq!(node.blocks_scene(), expected & 2 != 0, "{node:?}");
            assert_eq!(node.blocks_lot(), expected & 0x42 != 0, "{node:?}");
        }
    }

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
    fn the_window_requests_the_lots_it_shows_and_gives_the_others_back() {
        let mut world = Registry::new([1, 2, 3], 1);
        assert_eq!(world.bring(2), None);
        assert!(world.requested_revision(2).is_some());
        // The scripts take back the detail of every other lot on each update.
        assert!(world.set_priority(2, 0));
        assert!(world.requested_revision(2).is_some());
        // The camera changed its mind: the second lot is not needed any more.
        assert_eq!(world.bring(3), Some(2));
        assert_eq!(world.bring(3), None);
        assert_eq!(world.requested_revision(2), None);
        // The start lot has no owner either once another one is shown.
        assert_eq!(world.show(3), Some(1));
        assert_eq!(world.requested_revision(1), None);
        assert_eq!(world.next_frame(0).unwrap().lot, 3);
        // A home is kept by the priority the scripts gave it.
        assert!(world.set_priority(3, 2));
        assert_eq!(world.priority(3), 2);
        assert_eq!(world.bring(1), None);
        assert_eq!(world.show(1), None);
        assert!(world.requested_revision(3).is_some());
        assert!(world.set_priority(3, 0));
        assert_eq!(world.requested_revision(3), None);
        assert_eq!(world.bring(1), None);
        assert!(world.requested_revision(1).is_some());
    }

    #[test]
    fn masked_wait_for_all_lots_scans_the_first_one() {
        let mut world = Registry::new([1, 2, 3], 2);
        assert_eq!(world.poll(0, SIM, 0), Poll::base(Status::Pending));
        let load = world.next_frame(0).unwrap();
        world.finish_frame(load, Status::Complete);
        // The first lot has no detail and so no nodes to wait for.
        let idle = world.poll(0, SIM, 0);
        assert_eq!(idle.status, Status::Pending as i32);
        assert_eq!(world.queue_scan(0), None);
        assert_eq!(world.poll(0, SIM, idle.after), Poll::base(Status::Complete));

        assert!(world.set_priority(1, 4));
        assert_eq!(world.poll(0, SIM, 0), Poll::base(Status::Pending));
        let first = world.next_frame(0).unwrap();
        world.finish_frame(first, Status::Complete);
        let wait = world.poll(0, SIM, 0);
        assert_eq!(world.queue_scan(0), Some(first));
        world.publish_nodes(first, SIM);
        assert_eq!(world.poll(0, SIM, wait.after), wait);
        world.publish_nodes(first, OBJECT);
        assert_eq!(world.poll(0, SIM, wait.after), Poll::base(Status::Complete));
        // Another lot that starts to load holds the waiter up again.
        assert!(world.set_priority(3, 4));
        assert_eq!(world.poll(0, SIM, wait.after), Poll::base(Status::Pending));
        assert_eq!(
            Registry::new([], 0).poll(0, SIM, 0),
            Poll::base(Status::Complete)
        );
    }

    #[test]
    fn masked_wait_requires_a_new_scan_of_the_selected_lot() {
        let mut world = Registry::new([1, 2], 1);
        assert_eq!(world.poll(1, SIM | OBJECT, 0), Poll::base(Status::Pending));
        assert_eq!(world.poll(3, SIM, 0), Poll::base(Status::Complete));
        let load = world.next_frame(1).unwrap();
        world.finish_frame(load, Status::Complete);
        world.publish_nodes(load, 0);
        let first = world.poll(1, SIM | OBJECT, 0);
        assert_eq!(first.status, Status::Pending as i32);
        assert_ne!(first.after, 0);
        assert_eq!(world.poll(1, SIM, first.after), first);
        assert_eq!(world.poll(1, 0, 0), Poll::base(Status::Complete));
        assert_eq!(world.poll(1, 1, 0), Poll::base(Status::Unknown));
        world.publish_nodes(load, OBJECT);
        assert_eq!(
            world.poll(1, SIM, first.after),
            Poll::base(Status::Complete)
        );
        assert_eq!(world.poll(1, OBJECT, first.after), first);
        assert_eq!(world.poll(1, SIM | OBJECT, first.after), first);
        world.publish_nodes(load, SIM);
        assert_eq!(
            world.poll(1, OBJECT, first.after),
            Poll::base(Status::Complete)
        );
        assert_eq!(world.poll(1, SIM | OBJECT, first.after), first);
        world.publish_nodes(load, 0);
        let second = world.poll(1, SIM | OBJECT, 0);
        world.publish_nodes(load, OBJECT);
        assert_eq!(
            world.poll(1, SIM | OBJECT, first.after),
            Poll::base(Status::Complete)
        );
        assert_eq!(world.poll(1, SIM | OBJECT, second.after), second);
    }

    #[test]
    fn a_scan_that_already_runs_does_not_satisfy_a_new_waiter() {
        let mut world = Registry::new([1], 1);
        let load = world.next_frame(1).unwrap();
        world.finish_frame(load, Status::Complete);
        let before = world.poll(1, OBJECT, 0);
        world.start_scan(load);
        let during = world.poll(1, OBJECT, 0);
        world.publish_nodes(load, 0);
        assert_eq!(
            world.poll(1, OBJECT, before.after),
            Poll::base(Status::Complete)
        );
        assert_eq!(world.poll(1, OBJECT, during.after), during);
        assert_eq!(world.queue_scan(1), Some(load));
        world.publish_nodes(load, 0);
        assert_eq!(
            world.poll(1, OBJECT, during.after),
            Poll::base(Status::Complete)
        );
    }

    #[test]
    fn node_checks_retire_with_the_lot_and_ignore_stale_frames() {
        let mut world = Registry::new([1, 2], 1);
        let idle = world.poll(2, OBJECT, 0);
        assert_eq!(idle.status, Status::Pending as i32);
        assert_eq!(
            world.poll(2, OBJECT, idle.after),
            Poll::base(Status::Complete)
        );
        assert!(world.set_priority(2, 2));
        let old = world.next_frame(2).unwrap();
        world.finish_frame(old, Status::Complete);
        let a = world.poll(2, OBJECT, 0);
        assert_eq!(world.queue_scan(2), Some(old));
        assert_eq!(world.queue_scan(2), None);
        assert!(world.set_priority(2, 0));
        assert_eq!(world.poll(2, OBJECT, a.after), Poll::base(Status::Complete));
        assert!(world.set_priority(2, 2));
        let current = world.next_frame(2).unwrap();
        world.finish_frame(current, Status::Complete);
        let b = world.poll(2, OBJECT, 0);
        world.fail_scan(old);
        assert!(!world.scan_requested(old));
        world.publish_nodes(old, 0);
        assert_eq!(world.poll(2, OBJECT, b.after), b);
        world.publish_nodes(current, 0);
        assert_eq!(world.poll(2, OBJECT, b.after), Poll::base(Status::Complete));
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
