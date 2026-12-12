//! Native registry for the managed event queue interface.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError};

const TAG: u32 = 0x2200_0000;
const SLOT_MASK: u32 = 0x00ff_ffff;

static QUEUES: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

type Sink = extern "system" fn(*mut c_void, u32, u32, u32, *const u16, i32) -> i32;
static SINK: OnceLock<Sink> = OnceLock::new();

/// Registers the managed adapter for the queue's private delegate type.
#[no_mangle]
pub extern "system" fn oh_sacs_enable_events(sink: Option<Sink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SINK.set(sink).is_ok()))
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
        let [family, subtype, id] = self.key;
        self.queue.with_callback(|object| {
            let (Some(sink), Ok(length)) = (SINK.get(), i32::try_from(self.message.len())) else {
                return false;
            };
            sink(object, family, subtype, id, self.message.as_ptr(), length) == 1
        })
    }
}

type RefCount = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
struct UnknownVtable {
    query_interface: unsafe extern "system" fn(*mut c_void, *const c_void, *mut *mut c_void) -> i32,
    add_ref: RefCount,
    release: RefCount,
}

struct Callback {
    // The owned reference keeps the CLR COM callable wrapper alive even
    // if a callback detaches its own queue.
    object: usize,
    release: RefCount,
}

impl Callback {
    unsafe fn retain(pointer: *mut c_void) -> Self {
        let vtable = unsafe { &**pointer.cast::<*const UnknownVtable>() };
        unsafe { (vtable.add_ref)(pointer) };
        Self {
            object: pointer as usize,
            release: vtable.release,
        }
    }
}

impl Drop for Callback {
    fn drop(&mut self) {
        // The reference acquired in retain is valid until this balanced COM release.
        unsafe { (self.release)(self.object as *mut c_void) };
    }
}

/// The registry and each attached driver hold independent references to the queue.
pub(crate) struct SavedEventQueue {
    callback: Mutex<Option<Arc<Callback>>>,
}

impl SavedEventQueue {
    fn with_callback(&self, action: impl FnOnce(*mut c_void) -> bool) -> bool {
        let callback = self
            .callback
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        callback.map_or(true, |callback| action(callback.object as *mut c_void))
    }

    fn detach(&self) {
        let callback = self
            .callback
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(callback);
    }
}

#[derive(Default)]
struct Registry {
    last_slot: u32,
    queues: HashMap<u32, Arc<SavedEventQueue>>,
}

impl Registry {
    fn insert(&mut self, queue: Arc<SavedEventQueue>) -> Option<u32> {
        let slot = self
            .last_slot
            .checked_add(1)
            .filter(|slot| *slot <= SLOT_MASK)?;
        let handle = TAG | slot;
        self.queues.insert(handle, queue);
        self.last_slot = slot;
        Some(handle)
    }
}

/// Registers a queue and retains the optional CLR COM callback.
///
/// # Safety
///
/// A non-null callback must be a live CLR COM interface pointer for the
/// duration of this call, with the Windows IUnknown ABI.
pub(crate) unsafe fn create(callback: *mut c_void) -> u32 {
    let queue = Arc::new(SavedEventQueue {
        callback: Mutex::new(if callback.is_null() {
            None
        } else {
            Some(Arc::new(unsafe { Callback::retain(callback) }))
        }),
    });
    QUEUES
        .lock()
        .ok()
        .and_then(|mut registry| registry.insert(Arc::clone(&queue)))
        .unwrap_or(0)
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
    if let Some(queue) = queue {
        queue.detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[repr(C)]
    struct FakeObject {
        vtable: &'static UnknownVtable,
        refs: AtomicU32,
    }

    unsafe extern "system" fn query(_: *mut c_void, _: *const c_void, _: *mut *mut c_void) -> i32 {
        -1
    }

    unsafe extern "system" fn add_ref(pointer: *mut c_void) -> u32 {
        let object = unsafe { &*pointer.cast::<FakeObject>() };
        object.refs.fetch_add(1, Ordering::SeqCst) + 1
    }

    unsafe extern "system" fn release_ref(pointer: *mut c_void) -> u32 {
        let object = unsafe { &*pointer.cast::<FakeObject>() };
        object.refs.fetch_sub(1, Ordering::SeqCst) - 1
    }

    static VTABLE: UnknownVtable = UnknownVtable {
        query_interface: query,
        add_ref,
        release: release_ref,
    };

    #[test]
    fn delivery_survives_a_reentrant_release_but_subsequent_events_stop() {
        let mut callback = FakeObject {
            vtable: &VTABLE,
            refs: AtomicU32::new(1),
        };
        let pointer = ptr::from_mut(&mut callback).cast();
        let handle = unsafe { create(pointer) };
        let attached = retain(handle).unwrap();
        let mut calls = 0;
        let mut sink = |object: *mut c_void| {
            calls += 1;
            assert_eq!(object, pointer);
            release(handle);
            assert_eq!(callback.refs.load(Ordering::SeqCst), 2);
            true
        };
        assert!(attached.with_callback(&mut sink));
        assert_eq!(callback.refs.load(Ordering::SeqCst), 1);
        assert!(attached.with_callback(&mut sink));
        assert_eq!(calls, 1);
    }

    #[test]
    fn releases_callback_without_destroying_a_driver_retained_queue() {
        let mut callback = FakeObject {
            vtable: &VTABLE,
            refs: AtomicU32::new(1),
        };
        let handle = unsafe { create(ptr::from_mut(&mut callback).cast()) };
        assert_eq!(handle & !SLOT_MASK, TAG);
        assert_eq!(callback.refs.load(Ordering::SeqCst), 2);

        let attached = retain(handle).expect("registered queue");
        let weak = Arc::downgrade(&attached);
        release((handle & SLOT_MASK) | 0x2000_0000);
        assert!(retain(handle).is_some());
        assert_eq!(callback.refs.load(Ordering::SeqCst), 2);

        release(handle);
        assert!(retain(handle).is_none());
        assert!(attached.callback.lock().unwrap().is_none());
        assert_eq!(callback.refs.load(Ordering::SeqCst), 1);
        release(handle);
        assert_eq!(callback.refs.load(Ordering::SeqCst), 1);

        drop(attached);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn callback_is_optional_and_released_handles_stay_invalid() {
        let first = unsafe { create(ptr::null_mut()) };
        assert!(retain(first).is_some());
        release(first);

        let second = unsafe { create(ptr::null_mut()) };
        assert_ne!(first, second);
        assert!(retain(first).is_none());
        assert!(retain(second).is_some());
        release(second);
    }
}
