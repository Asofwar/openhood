//! Optional process-local profiling for the generated DLL.

#[cfg(feature = "tracy")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "tracy")]
use tracy_client::{Client, Span};

#[cfg(feature = "tracy")]
static WORKLOAD_ACTIVE: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "tracy")]
thread_local! {
    static WORKLOAD: std::cell::RefCell<Option<Span>> = const { std::cell::RefCell::new(None) };
    static SUBMISSION: std::cell::RefCell<Option<Span>> = const { std::cell::RefCell::new(None) };
}

/// Starts profiling for this process. The isolated host exits with its workers.
#[no_mangle]
pub extern "system" fn oh_profile_start() -> i32 {
    #[cfg(feature = "tracy")]
    {
        let _ = Client::start();
        1
    }
    #[cfg(not(feature = "tracy"))]
    0
}

/// Reports whether a local capture tool has connected.
#[no_mangle]
pub extern "system" fn oh_profile_connected() -> i32 {
    #[cfg(feature = "tracy")]
    return i32::from(Client::is_connected());
    #[cfg(not(feature = "tracy"))]
    0
}

/// Brackets the measured workload on the driver thread after Tracy connects.
#[no_mangle]
pub extern "system" fn oh_profile_workload(active: u8) {
    #[cfg(feature = "tracy")]
    WORKLOAD.with(|slot| {
        let mut span = slot.borrow_mut();
        if active == 0 {
            WORKLOAD_ACTIVE.store(false, Ordering::Release);
            drop(span.take());
        } else if span.is_none() {
            *span = native_call("oh-scriptcore::profile_workload");
            WORKLOAD_ACTIVE.store(span.is_some(), Ordering::Release);
        }
    });
    #[cfg(not(feature = "tracy"))]
    let _ = active;
}

/// Measures CPU submission on the application's render thread using the same
/// Tracy client and clock as the managed frame markers and the native calls.
#[no_mangle]
pub extern "system" fn oh_profile_saved_lot_submission(active: u8) {
    #[cfg(feature = "tracy")]
    SUBMISSION.with(|slot| {
        let mut span = slot.borrow_mut();
        if active == 0 {
            drop(span.take());
        } else if span.is_none() && WORKLOAD_ACTIVE.load(Ordering::Acquire) {
            *span = native_call("oh-scriptcore::saved_lot_submission");
        }
    });
    #[cfg(not(feature = "tracy"))]
    let _ = active;
}

/// Records a Mono root frame boundary on the current thread during the workload.
#[no_mangle]
pub extern "system" fn oh_profile_managed_frame(active: u8) {
    #[cfg(feature = "tracy")]
    {
        if !WORKLOAD_ACTIVE.load(Ordering::Acquire) || !Client::is_connected() {
            return;
        }
        let Some(client) = Client::running() else {
            return;
        };
        // Point markers preserve the trace's stack if a frame never exits.
        let location = match active {
            0 => tracy_client::span_location!("oh-scripthost::managed_frame_leave"),
            1 => tracy_client::span_location!("oh-scripthost::managed_frame_enter"),
            2 => tracy_client::span_location!("oh-scripthost::managed_frame_invalidated"),
            _ => return,
        };
        drop(client.span(location, 0));
    }
    #[cfg(not(feature = "tracy"))]
    let _ = active;
}

/// Measures work across a native boundary while a capture is active.
#[cfg(feature = "tracy")]
pub(crate) fn native_call(name: &'static str) -> Option<Span> {
    if !Client::is_connected() {
        return None;
    }
    Client::running().map(|client| client.span_alloc(Some(name), name, "openhood/native", 0, 0))
}

// Simulator profiler slots store raw performance-counter differences.
// The script import reads only the low signed word of each result.
#[derive(Clone, Copy, Default)]
struct Timer {
    begin: i64,
    end: i64,
    elapsed: i64,
}
static TIMERS: std::sync::Mutex<[Timer; 5]> = std::sync::Mutex::new(
    [Timer {
        begin: 0,
        end: 0,
        elapsed: 0,
    }; 5],
);

#[link(name = "kernel32")]
extern "system" {
    fn QueryPerformanceCounter(counter: *mut i64) -> i32;
}

fn counter() -> i64 {
    let mut ticks = 0;
    // SAFETY: live, writable LARGE_INTEGER for the duration of the query.
    unsafe {
        QueryPerformanceCounter(&mut ticks);
    }
    ticks
}

impl Timer {
    fn control(&mut self, op: u32, read: impl FnOnce() -> i64) -> i32 {
        match op {
            0 => self.begin = read(),
            1 => return self.elapsed as i32,
            2 => {
                self.end = read();
                self.elapsed = self.end.wrapping_sub(self.begin);
            }
            _ => {}
        }
        -1
    }
}

pub(crate) fn control(op: u32, slot: u32) -> i32 {
    TIMERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_mut(slot as usize)
        .map_or(-1, |t| t.control(op, counter))
}

// These two ProfilerUtils names have no separate retail entry point.
// Bracket load work in the host, leaving game state untouched. Only matched
// pairs submit elapsed time, including nested operations on this thread.
thread_local! {
    static LOAD:std::cell::RefCell<Vec<(Vec<u16>,i64)>>=const{std::cell::RefCell::new(Vec::new())};
}

pub(crate) fn begin_load(tag: Option<Vec<u16>>) {
    LOAD.with(|stack| {
        stack
            .borrow_mut()
            .push((tag.unwrap_or_default(), counter()))
    });
}

pub(crate) fn end_load() {
    let Some((tag, start)) = LOAD.with(|stack| stack.borrow_mut().pop()) else {
        return;
    };
    let ticks = counter().wrapping_sub(start);
    crate::record_native_call("OpenHoodTaskBridge", "load_duration_ticks", || {
        vec![String::from_utf16_lossy(&tag).into(), ticks.into()]
    });
}

fn emit(name: &str, value: serde_json::Value) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "SCRIPT_REPORT\t{name}\t{value}");
    crate::record_native_call("OpenHoodTaskBridge", name, || vec![value]);
}

pub(crate) fn cache_summary() {
    match crate::resources::player_vfs() {
        Ok(vfs) => emit(
            "resource_cache",
            serde_json::json!({
                "indexed_keys":vfs.len(),"overridden":vfs.overrides(),
                "from_index":vfs.cache_hit(),"packages":vfs.package_counts().values().sum::<usize>(),
                "sources":vfs.package_counts().len()
            }),
        ),
        Err(_) => {
            crate::saved_native_reader::record_unimplemented("GameUtils_DumpResourceCacheSummary")
        }
    }
}

/// The retail message receiver resumes the task with an empty variant.
/// Keep diagnostic output in the host log without opening an external reporter.
pub(crate) fn request_report(flags: u32, callback: *mut std::ffi::c_void, memory: bool) {
    let caller = crate::tasks::oh_task_current();
    if caller != 0 && !crate::tasks::requests::report_pass() {
        return;
    }
    let entry = if memory {
        let heap = crate::runtime_stats::live_bytes();
        emit(
            "memory",
            serde_json::json!({"flags":flags,"scriptcore_bytes":heap,"managed_bytes_low":crate::tasks::managed_bytes()}),
        );
        "GameUtils_DumpMemoryReport"
    } else {
        let slots = *TIMERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        emit(
            "profiler",
            serde_json::json!({"flags":flags,"elapsed_ticks":slots.map(|slot|slot.elapsed),"connected":oh_profile_connected()!=0}),
        );
        "GameUtils_DumpProfilerReport"
    };
    crate::windows::scene::deliver_void(callback, caller, entry);
}

#[cfg(test)]
mod timer_tests {
    use super::Timer;
    #[test]
    fn only_a_stop_changes_the_readable_delta() {
        let mut t = Timer::default();
        assert_eq!(t.control(1, || unreachable!()), 0);
        assert_eq!(t.control(0, || 10), -1);
        assert_eq!(t.control(2, || 37), -1);
        t.control(0, || 42);
        assert_eq!(t.control(1, || unreachable!()), 27);
        t.control(2, || 42 + i64::from(i32::MAX) + 1);
        assert_eq!(t.control(1, || unreachable!()), i32::MIN);
        assert_eq!(t.control(5, || unreachable!()), -1);
    }
}
