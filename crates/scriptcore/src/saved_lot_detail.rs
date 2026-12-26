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

/// Priorities set while no view of the world is attached, as in a new game
/// before the choice of a household. The next view takes them, and
/// [`forget_world`] drops them with the world. Each enters under a lock of
/// `PRIORITY_SINK`, so a view that attaches misses none.
static UNSEEN: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());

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

/// Drops the priorities that no view has taken. The lots of the unloaded world
/// mean nothing to the view of the next one.
pub(crate) fn forget_world() {
    UNSEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    let mut deferred = DEFERRED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(changes) = &mut deferred.0 {
        changes.clear();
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

/// Binds the current world's lot-priority control and hands it the priorities
/// set before. Removal waits for in-flight requests.
#[no_mangle]
pub extern "system" fn oh_saved_set_lot_detail_priority_sink(sink: Option<Monitor>) -> i32 {
    if sink.is_none() {
        DEFERRED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0 = None;
    }
    let Ok(mut current) = PRIORITY_SINK.write() else {
        return 0;
    };
    if current.is_some() && sink.is_some() {
        return 0;
    }
    *current = sink;
    let Some(update) = sink else {
        return 1;
    };
    let unseen = std::mem::take(
        &mut *UNSEEN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    // A newer priority waits for the lock, so an older one never replaces it.
    let refused = unseen
        .into_iter()
        .filter(|&(lot, priority)| update(lot, priority) != 1)
        .count();
    drop(current);
    for _ in 0..refused {
        crate::saved_native_reader::record_initialization_stub("World_LotSetDetailPriority");
    }
    1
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
    let accepted = PRIORITY_SINK.read().is_ok_and(|sink| match &*sink {
        Some(update) => update(lot_id, priority) == 1,
        None => {
            UNSEEN
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(lot_id, priority);
            true
        }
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
    use crate::saved_native_reader::{SavedNativeReader, TEST_WORLD};
    use oh_world::native_objects::NativeObjects;
    use std::sync::{MutexGuard, PoisonError};

    /// The statics here belong to the one mounted world.
    fn alone() -> MutexGuard<'static, ()> {
        TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[test]
    fn the_window_is_told_of_a_freeze() {
        let _alone = alone();
        assert_eq!(openhood_lots_frozen_v1(), 0);
        freeze(true);
        assert_eq!(openhood_lots_frozen_v1(), 1);
        freeze(false);
        assert_eq!(openhood_lots_frozen_v1(), 0);
    }

    #[test]
    fn a_new_view_takes_the_priorities_set_before_it() {
        static SEEN: Mutex<Vec<(u64, u32)>> = Mutex::new(Vec::new());
        extern "system" fn sink(lot: u64, priority: u32) -> i32 {
            SEEN.lock().unwrap().push((lot, priority));
            1
        }
        let _alone = alone();
        apply_priority(0x5eed_0002, 1);
        apply_priority(0x5eed_0001, 0);
        apply_priority(0x5eed_0002, 2);
        assert_eq!(oh_saved_set_lot_detail_priority_sink(Some(sink)), 1);
        assert_eq!(oh_saved_set_lot_detail_priority_sink(None), 1);
        assert_eq!(*SEEN.lock().unwrap(), [(0x5eed_0001, 0), (0x5eed_0002, 2)]);
    }

    #[test]
    fn a_newer_priority_waits_until_a_new_view_has_the_older_ones() {
        static OPEN: Mutex<Vec<bool>> = Mutex::new(Vec::new());
        extern "system" fn sink(_: u64, _: u32) -> i32 {
            OPEN.lock().unwrap().push(PRIORITY_SINK.try_read().is_ok());
            1
        }
        let _alone = alone();
        apply_priority(0x5eed_0003, 1);
        assert_eq!(oh_saved_set_lot_detail_priority_sink(Some(sink)), 1);
        apply_priority(0x5eed_0003, 2);
        assert_eq!(oh_saved_set_lot_detail_priority_sink(None), 1);
        // The first call hands over what was set before, the second is direct.
        assert_eq!(*OPEN.lock().unwrap(), [false, true]);
    }

    #[test]
    fn an_unloaded_world_takes_its_priorities_with_it() {
        static SEEN: Mutex<Vec<(u64, u32)>> = Mutex::new(Vec::new());
        extern "system" fn sink(lot: u64, priority: u32) -> i32 {
            SEEN.lock().unwrap().push((lot, priority));
            1
        }
        let _alone = alone();
        let objects = NativeObjects::from_saved([]).unwrap();
        let lots = Default::default();
        let world =
            SavedNativeReader::mount(objects, [], vec![], 1, lots, Default::default(), None)
                .unwrap();
        set_priority(0x5eed_0004, 1);
        freeze(true);
        set_priority(0x5eed_0005, 2);
        drop(world);
        assert_eq!(openhood_lots_frozen_v1(), 1);
        freeze(false);
        set_priority(0x5eed_0006, 3);
        assert_eq!(oh_saved_set_lot_detail_priority_sink(Some(sink)), 1);
        assert_eq!(oh_saved_set_lot_detail_priority_sink(None), 1);
        assert_eq!(*SEEN.lock().unwrap(), [(0x5eed_0006, 3)]);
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
