//! Link between the world's detail monitor and its managed ScriptCore waiter.

use oh_world::lot_detail::{Poll, Status};
use std::{
    collections::BTreeMap,
    sync::{Mutex, RwLock},
};

type Monitor = extern "system" fn(u64, u32) -> i32;
type SceneMonitor = extern "system" fn(u64, u32, u64) -> Poll;

enum Handler {
    Basic(Monitor),
    Scene(SceneMonitor),
}

static MONITOR: RwLock<Option<Handler>> = RwLock::new(None);
static PRIORITY_SINK: RwLock<Option<Monitor>> = RwLock::new(None);

// Leaving a world keeps the current set of detailed lots alive while the
// menu is open. A change of mind applies the final priority of each lot,
// without drawing/evicting every intermediate value.
#[derive(Default)]
struct Deferred(Option<BTreeMap<u64, u32>>);

impl Deferred {
    fn set(&mut self, frozen: bool) -> BTreeMap<u64, u32> {
        if frozen {
            self.0.get_or_insert_with(BTreeMap::new);
            BTreeMap::new()
        } else {
            self.0.take().unwrap_or_default()
        }
    }

    fn defer(&mut self, lot: u64, priority: u32) -> bool {
        let Some(changes) = &mut self.0 else {
            return false;
        };
        changes.insert(lot, priority);
        true
    }
}

static DEFERRED: Mutex<Deferred> = Mutex::new(Deferred(None));

pub(crate) fn freeze(frozen: bool) {
    let changes = DEFERRED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .set(frozen);
    for (lot, priority) in changes {
        apply_priority(lot, priority);
    }
}

/// `GameUtils_FreezeLotLODs` holds the choice of lots as well as the priorities.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn openhood_lots_frozen_v1() -> i32 {
    let deferred = DEFERRED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    i32::from(deferred.0.is_some())
}

/// Registers the attached world's monitor. Removal waits for in-flight queries.
#[no_mangle]
pub extern "system" fn oh_saved_set_lot_detail_status(monitor: Option<Monitor>) -> i32 {
    replace(&MONITOR, monitor.map(Handler::Basic))
}

/// V2 also passes the first scene scan that may satisfy this waiter.
#[no_mangle]
pub extern "system" fn oh_saved_set_lot_detail_status_v2(monitor: Option<SceneMonitor>) -> i32 {
    replace(&MONITOR, monitor.map(Handler::Scene))
}

/// Binds the current world's lot-priority control. Removal waits for in-flight requests.
#[no_mangle]
pub extern "system" fn oh_saved_set_lot_detail_priority_sink(sink: Option<Monitor>) -> i32 {
    if sink.is_none() {
        DEFERRED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0 = None;
    }
    replace(&PRIORITY_SINK, sink)
}

fn replace<T>(slot: &RwLock<Option<T>>, monitor: Option<T>) -> i32 {
    let Ok(mut current) = slot.write() else {
        return 0;
    };
    if current.is_some() && monitor.is_some() {
        return 0;
    }
    *current = monitor;
    1
}

#[cfg(native_stubs)]
pub(crate) fn set_priority(lot_id: u64, priority: i32) {
    let Ok(priority @ 0..=7) = u32::try_from(priority) else {
        crate::saved_native_reader::record_initialization_stub("World_LotSetDetailPriority");
        return;
    };
    if !DEFERRED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .defer(lot_id, priority)
    {
        apply_priority(lot_id, priority);
    }
}

fn apply_priority(lot_id: u64, priority: u32) {
    let accepted = PRIORITY_SINK.read().is_ok_and(|sink| {
        sink.as_ref()
            .is_some_and(|update| update(lot_id, priority) == 1)
    });
    if !accepted {
        crate::saved_native_reader::record_initialization_stub("World_LotSetDetailPriority");
    }
}

pub(crate) fn status(lot_id: u64, flags: u32, after: u64) -> Poll {
    match MONITOR.read() {
        Ok(current) => match current.as_ref() {
            Some(Handler::Basic(query)) => Poll {
                status: query(lot_id, flags),
                after: 0,
            },
            Some(Handler::Scene(query)) => query(lot_id, flags, after),
            None => Poll::base(Status::Absent),
        },
        Err(_) => Poll::base(Status::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_told_of_a_freeze() {
        assert_eq!(openhood_lots_frozen_v1(), 0);
        freeze(true);
        assert_eq!(openhood_lots_frozen_v1(), 1);
        freeze(false);
        assert_eq!(openhood_lots_frozen_v1(), 0);
    }

    #[test]
    fn thaw_only_delivers_last_priority_for_each_lot_once() {
        let mut pending = Deferred::default();
        assert!(!pending.defer(17, 1));
        assert!(pending.set(true).is_empty());
        assert!(pending.defer(17, 2));
        assert!(pending.set(true).is_empty());
        assert!(pending.defer(5, 4));
        assert!(pending.defer(17, 0));
        assert_eq!(pending.set(false), BTreeMap::from([(5, 4), (17, 0)]));
        assert!(pending.set(false).is_empty());
        assert!(!pending.defer(17, 3));
    }
}
