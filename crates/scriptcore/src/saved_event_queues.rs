//! Native registry for the managed event queue interface.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

const TAG: u32 = 0x2200_0000;
const SLOT_MASK: u32 = 0x00ff_ffff;

static QUEUES: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

type Register = extern "system" fn(u32, *mut c_void) -> i32;
type Sink = extern "system" fn(u32, u32, u32, u32, *const u16, i32) -> i32;
static BRIDGE: OnceLock<(Register, Sink)> = OnceLock::new();

/// Registers the managed adapter for the queue's private delegate type.
#[no_mangle]
pub extern "system" fn oh_sacs_enable_events(
    register: Option<Register>,
    sink: Option<Sink>,
) -> i32 {
    let (Some(register), Some(sink)) = (register, sink) else {
        return 0;
    };
    i32::from(BRIDGE.set((register, sink)).is_ok())
}

/// Events are collected while updating the driver and delivered outside
/// the world lock. The delegate can wake a task or release the queue.
pub(crate) struct Event {
    pub queue: Arc<SavedEventQueue>,
    pub key: [u32; 3],
    pub message: Vec<u16>,
}

impl Event {
    pub(crate) fn dispatch(&self) -> bool {
        if !self.queue.attached.load(Ordering::Acquire) {
            return true;
        }
        let [family, subtype, id] = self.key;
        let (Some((_, sink)), Ok(length)) = (BRIDGE.get(), i32::try_from(self.message.len()))
        else {
            return false;
        };
        crate::callback::ran(sink(
            self.queue.handle,
            family,
            subtype,
            id,
            self.message.as_ptr(),
            length,
        ))
    }
}

/// The registry and each attached driver hold independent references to the queue.
///
/// The queue never owns the managed callback. TS3W keeps the interface
/// pointer without a reference of its own, so an abandoned script queue is
/// collected and its finalizer releases this handle. The managed adapter
/// keeps a weak reference to the delegate under the queue's handle.
pub(crate) struct SavedEventQueue {
    handle: u32,
    /// Whether the queue has a callback and its public handle is live.
    attached: AtomicBool,
}

#[derive(Default)]
struct Registry {
    last_slot: u32,
    queues: HashMap<u32, Arc<SavedEventQueue>>,
}

impl Registry {
    fn insert(&mut self, attached: bool) -> Option<u32> {
        let slot = self
            .last_slot
            .checked_add(1)
            .filter(|slot| *slot <= SLOT_MASK)?;
        let handle = TAG | slot;
        let queue = Arc::new(SavedEventQueue {
            handle,
            attached: AtomicBool::new(attached),
        });
        self.queues.insert(handle, queue);
        self.last_slot = slot;
        Some(handle)
    }
}

/// Registers a queue and lends its optional callback to the managed adapter.
pub(crate) fn create(callback: *mut c_void) -> u32 {
    let handle = QUEUES
        .lock()
        .ok()
        .and_then(|mut registry| registry.insert(!callback.is_null()))
        .unwrap_or(0);
    // The adapter resolves the interface while the import still owns it.
    if handle != 0
        && !callback.is_null()
        && !BRIDGE
            .get()
            .is_some_and(|(register, _)| register(handle, callback) == 1)
    {
        crate::saved_native_reader::record_unimplemented("EventQueue_CreateEventQueueImpl");
    }
    handle
}

/// Acquires a queue reference for the lifetime of an attached native driver.
pub(crate) fn retain(handle: u32) -> Option<Arc<SavedEventQueue>> {
    QUEUES.lock().ok()?.queues.get(&handle).cloned()
}

/// Unregisters the public handle and detaches its callback from retained queues.
pub(crate) fn release(handle: u32) {
    if handle & !SLOT_MASK != TAG {
        return;
    }
    let queue = QUEUES
        .lock()
        .ok()
        .and_then(|mut registry| registry.queues.remove(&handle));
    // The adapter runs outside the registry lock.
    if queue.is_some_and(|queue| queue.attached.swap(false, Ordering::AcqRel)) {
        if let Some((register, _)) = BRIDGE.get() {
            register(handle, std::ptr::null_mut());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ptr;
    use std::sync::{MutexGuard, PoisonError};

    /// The managed side of the bridge: callbacks by queue handle.
    static BOUND: Mutex<BTreeMap<u32, usize>> = Mutex::new(BTreeMap::new());
    static SENT: Mutex<Vec<(u32, [u32; 3])>> = Mutex::new(Vec::new());
    type Handler = Arc<dyn Fn([u32; 3]) + Send + Sync>;
    /// What a queue's managed side does with an event besides logging it.
    static HANDLERS: Mutex<BTreeMap<u32, Handler>> = Mutex::new(BTreeMap::new());
    /// An event with this ID releases its queue from the callback.
    const RELEASE: u32 = 0x8123_4567;

    extern "system" fn bind(queue: u32, callback: *mut c_void) -> i32 {
        let mut bound = BOUND.lock().unwrap();
        if callback.is_null() {
            bound.remove(&queue);
        } else {
            bound.insert(queue, callback as usize);
        }
        1
    }

    extern "system" fn send(
        queue: u32,
        family: u32,
        subtype: u32,
        id: u32,
        _: *const u16,
        _: i32,
    ) -> i32 {
        SENT.lock().unwrap().push((queue, [family, subtype, id]));
        let handler = HANDLERS.lock().unwrap().get(&queue).cloned();
        if let Some(handler) = handler {
            handler([family, subtype, id]);
        }
        if id == RELEASE {
            release(queue);
        }
        1
    }

    /// A queue whose events are logged and passed to `handler`.
    #[cfg(native_stubs)]
    pub(crate) fn connect(handler: impl Fn([u32; 3]) + Send + Sync + 'static) -> u32 {
        oh_sacs_enable_events(Some(bind), Some(send));
        let queue = create(ptr::NonNull::<c_void>::dangling().as_ptr());
        HANDLERS.lock().unwrap().insert(queue, Arc::new(handler));
        queue
    }

    /// Subtypes and identifiers sent to `queue` since the last call.
    #[cfg(native_stubs)]
    pub(crate) fn drain(queue: u32) -> Vec<(u32, u32)> {
        let mut sent = SENT.lock().unwrap();
        let (mine, rest) = sent.drain(..).partition(|&(to, _)| to == queue);
        *sent = rest;
        let mine: Vec<(u32, [u32; 3])> = mine;
        mine.into_iter()
            .map(|(_, [_, subtype, id])| (subtype, id))
            .collect()
    }

    fn bridge() -> MutexGuard<'static, ()> {
        static TEST: Mutex<()> = Mutex::new(());
        let guard = TEST.lock().unwrap_or_else(PoisonError::into_inner);
        oh_sacs_enable_events(Some(bind), Some(send));
        guard
    }

    fn event(queue: &Arc<SavedEventQueue>, id: u32) -> Event {
        Event {
            queue: Arc::clone(queue),
            key: [80, 3, id],
            message: Vec::new(),
        }
    }

    fn sent(queue: u32) -> usize {
        let sent = SENT.lock().unwrap();
        sent.iter().filter(|(to, _)| *to == queue).count()
    }

    #[test]
    fn a_registered_queue_does_not_own_its_managed_callback() {
        // The callback is an opaque address: the native side must not call
        // through it, not even to take a COM reference.
        let _bridge = bridge();
        let callback = ptr::NonNull::<c_void>::dangling().as_ptr();
        let handle = create(callback);
        assert_eq!(handle & !SLOT_MASK, TAG);
        assert_eq!(
            BOUND.lock().unwrap().get(&handle),
            Some(&(callback as usize))
        );
        release((handle & SLOT_MASK) | 0x2000_0000);
        assert!(retain(handle).is_some());
        release(handle);
        assert!(!BOUND.lock().unwrap().contains_key(&handle));
    }

    #[test]
    fn a_reentrant_release_stops_subsequent_events() {
        let _bridge = bridge();
        let handle = create(ptr::NonNull::<c_void>::dangling().as_ptr());
        let attached = retain(handle).unwrap();
        assert!(event(&attached, 7).dispatch());
        assert!(event(&attached, RELEASE).dispatch());
        assert!(event(&attached, 7).dispatch());
        assert_eq!(sent(handle), 2);
        assert!(retain(handle).is_none());
        release(handle);

        let weak = Arc::downgrade(&attached);
        drop(attached);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn callback_is_optional_and_released_handles_stay_invalid() {
        let _bridge = bridge();
        let first = create(ptr::null_mut());
        let queue = retain(first).unwrap();
        assert!(event(&queue, 7).dispatch());
        assert_eq!(sent(first), 0);
        release(first);

        let second = create(ptr::null_mut());
        assert_ne!(first, second);
        assert!(retain(first).is_none());
        assert!(retain(second).is_some());
        release(second);
    }
}
