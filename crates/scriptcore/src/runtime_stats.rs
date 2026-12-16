//! Runtime observations owned by the native ScriptCore module.
//! Count requested bytes, not process working set or allocator overhead.
//! Managed heap and graphics driver allocations belong to their providers.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

static MODE: AtomicU32 = AtomicU32::new(0);
static FRAME_OWNER: AtomicU32 = AtomicU32::new(0);
static SIM_OWNER: AtomicU32 = AtomicU32::new(0);

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

pub(crate) fn frame_owner(active: bool) {
    // SAFETY: No parameters or thread handle ownership.
    FRAME_OWNER.store(
        if active {
            unsafe { GetCurrentThreadId() }
        } else {
            0
        },
        Relaxed,
    );
    if !active {
        SIM_OWNER.store(0, Relaxed);
    }
}

pub(crate) fn simulation_pass() {
    // The dispatcher owns the pass. A script worker may query it from another thread.
    SIM_OWNER.store(unsafe { GetCurrentThreadId() }, Relaxed);
}

pub(crate) fn single_threaded() -> i8 {
    i8::from(FRAME_OWNER.load(Relaxed) == SIM_OWNER.load(Relaxed))
}

pub(crate) fn on_frame_thread() -> bool {
    // SAFETY: the system returns the current thread id by value.
    FRAME_OWNER.load(Relaxed) == unsafe { GetCurrentThreadId() }
}

struct Meter(AtomicUsize);

#[global_allocator]
static HEAP: Meter = Meter(AtomicUsize::new(0));

impl Meter {
    fn observe(&self, result: *mut u8, old: usize, new: usize) -> *mut u8 {
        if !result.is_null() {
            self.0.fetch_add(new.wrapping_sub(old), Relaxed);
        }
        result
    }

    fn usage(&self, mode: u32) -> f32 {
        if mode == 2 {
            // Only the low word of the byte count crosses this 32-bit API.
            (f64::from(self.0.load(Relaxed) as u32) * 1.0e-6) as f32
        } else {
            0.
        }
    }
}

// SAFETY: All arguments, alignment, results and ownership stay with System.
// Accounting cannot allocate, unwind or turn a failed resize into a release.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.observe(unsafe { System.alloc(layout) }, 0, layout.size())
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        self.observe(unsafe { System.alloc_zeroed(layout) }, 0, layout.size())
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new: usize) -> *mut u8 {
        self.observe(
            unsafe { System.realloc(p, layout, new) },
            layout.size(),
            new,
        )
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        self.0.fetch_sub(layout.size(), Relaxed);
    }
}

pub(crate) fn set_mode(mode: u32) {
    if mode < 3 {
        MODE.store(mode, Relaxed);
    }
}

pub(crate) fn live_bytes() -> usize {
    HEAP.0.load(Relaxed)
}

pub(crate) fn usage() -> f32 {
    HEAP.usage(MODE.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_resize_keeps_payload_and_tracking_can_be_enabled_after_allocation() {
        let heap = Meter(AtomicUsize::new(0));
        let ptr = std::ptr::NonNull::<u8>::dangling().as_ptr();
        heap.observe(ptr, 0, 2_000_000);
        heap.observe(std::ptr::null_mut(), 2_000_000, 4_000_000);
        assert_eq!(heap.usage(0), 0.);
        assert_eq!(heap.usage(1), 0.);
        assert_eq!(heap.usage(2), 2.);
        heap.observe(ptr, 2_000_000, 500_000);
        assert_eq!(heap.usage(2), 0.5);
    }
}
