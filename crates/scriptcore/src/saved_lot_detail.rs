//! Link between the world's detail monitor and its managed ScriptCore waiter.

use oh_world::lot_detail::{Poll, Status};
use std::sync::RwLock;

type Monitor = extern "system" fn(u64, u32) -> i32;
type SceneMonitor = extern "system" fn(u64, u32, u64) -> Poll;

enum Handler {
    Basic(Monitor),
    Scene(SceneMonitor),
}

static MONITOR: RwLock<Option<Handler>> = RwLock::new(None);
static PRIORITY_SINK: RwLock<Option<Monitor>> = RwLock::new(None);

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
    let accepted = u32::try_from(priority).ok().is_some_and(|priority| {
        PRIORITY_SINK.read().is_ok_and(|sink| {
            sink.as_ref()
                .is_some_and(|update| update(lot_id, priority) == 1)
        })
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
