//! Process-local native entry points for the managed worker bridge.

use oh_scripthost::scheduler::{Execution, FirstPermit, ScheduleError, Suspension};
use oh_scripthost::task_runtime::{RunningTask, TaskRuntime, TaskRuntimeError, TaskWorker};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const ERROR: i32 = -1;
const TICK_ERROR: u64 = u64::MAX;

pub(crate) mod control;
pub(crate) mod requests;
pub mod yielding;

static TASKS: OnceLock<NativeTasks> = OnceLock::new();
type LegacyRegistration = extern "system" fn(*mut c_void, u64) -> i32;
static LEGACY_REGISTRATION: OnceLock<LegacyRegistration> = OnceLock::new();
type LegacyRemoval = extern "system" fn(u64) -> i32;
static LEGACY_REMOVAL: OnceLock<LegacyRemoval> = OnceLock::new();
type ResetRequest = extern "system" fn(u64, i32) -> i32;
static RESET_REQUEST: OnceLock<ResetRequest> = OnceLock::new();
type LegacyLookup = extern "system" fn(u64) -> *mut c_void;
static LEGACY_LOOKUP: OnceLock<LegacyLookup> = OnceLock::new();
type HeapSize = extern "system" fn() -> i64;
type ClearReflection = extern "system" fn();
static OBSERVERS: OnceLock<(HeapSize, ClearReflection)> = OnceLock::new();
static YIELDING_DISABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

type YieldDispatch = extern "system" fn(u64, *mut c_void, *mut c_void, *mut c_void) -> i32;
static YIELD_DISPATCH: OnceLock<YieldDispatch> = OnceLock::new();
static OBSERVE_YIELDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[no_mangle]
pub extern "system" fn oh_task_set_yield_dispatch(callback: Option<YieldDispatch>) -> i32 {
    match callback {
        Some(callback) if YIELD_DISPATCH.set(callback).is_ok() => 1,
        _ => ERROR,
    }
}

/// # Safety
/// The three arguments are borrowed COM interfaces for managed delegates or null.
pub(crate) unsafe fn configure_analysis_interfaces(
    task: *mut c_void,
    method: *mut c_void,
    call: *mut c_void,
) {
    use crate::native::delegate::Token;
    // SAFETY: all three interfaces remain valid until this call returns.
    let tokens = [task, method, call].map(|p| unsafe { Token::borrow(p) });
    let [Some(task), Some(method), Some(call)] = tokens else {
        crate::saved_native_reader::record_unimplemented("Simulator_EnableYieldAnalysis");
        return;
    };
    // The managed dispatch roots the delegates before the three tokens drop.
    configure_analysis(
        task.get() as *mut c_void,
        method.get() as *mut c_void,
        call.get() as *mut c_void,
    );
}

pub(crate) fn configure_analysis(task: *mut c_void, method: *mut c_void, call: *mut c_void) {
    use std::sync::atomic::Ordering;
    OBSERVE_YIELDS.store(false, Ordering::Release);
    if let Some(dispatch) = YIELD_DISPATCH.get() {
        if dispatch(0, task, method, call) == 1 {
            OBSERVE_YIELDS.store(!call.is_null(), Ordering::Release);
            return;
        }
    } else if call.is_null() {
        return;
    }
    crate::saved_native_reader::record_unimplemented("Simulator_EnableYieldAnalysis");
}

pub(crate) fn stop_analysis() {
    let nil = std::ptr::null_mut();
    configure_analysis(nil, nil, nil);
}

/// Report the script operation once, before any polling passes release
/// the permit. Neither the worker borrow nor a scheduler lock spans Mono.
fn analyze_yield() {
    if !OBSERVE_YIELDS.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let id = oh_task_current();
    if id == 0 {
        return;
    }
    if let Some(dispatch) = YIELD_DISPATCH.get() {
        let nil = std::ptr::null_mut();
        if dispatch(id, nil, nil, nil) != 1 {
            crate::saved_native_reader::record_unimplemented("Simulator_EnableYieldAnalysis");
        }
    }
}

/// Both thunks remain rooted until the host unloads.
#[no_mangle]
pub extern "system" fn oh_task_set_managed_observers(
    size: Option<HeapSize>,
    clear: Option<ClearReflection>,
) -> i32 {
    match size.zip(clear) {
        Some(callbacks) if OBSERVERS.set(callbacks).is_ok() => 1,
        _ => ERROR,
    }
}

pub(crate) fn managed_bytes() -> i64 {
    OBSERVERS.get().map_or_else(
        || {
            crate::saved_native_reader::record_unimplemented("Simulator_GetUsedBytesImpl");
            0
        },
        |(size, _)| size() as u32 as i64,
    )
}

pub(crate) fn clear_reflection_cache() {
    if let Some((_, clear)) = OBSERVERS.get() {
        clear();
    } else {
        crate::saved_native_reader::record_unimplemented("Simulator_ClearReflectionCache");
    }
}

pub(crate) fn disable_yielding(disabled: bool) {
    YIELDING_DISABLED.store(disabled, std::sync::atomic::Ordering::Relaxed);
}

type TickPublisher = extern "system" fn(u64) -> i32;
static TICK_PUBLISHER: OnceLock<TickPublisher> = OnceLock::new();

thread_local! {
    static WORKER: RefCell<Option<ActiveTask>> = const { RefCell::new(None) };
}

struct ActiveTask {
    task: RunningTask,
    granted: bool,
    /// The task of a PostLoad, which no dispatcher serves.
    loading: bool,
}

struct NativeTasks {
    runtime: TaskRuntime,
    pending: Mutex<BTreeMap<u64, Pending>>,
    /// The thread of every worker between its first permit and its end.
    threads: Mutex<BTreeMap<u64, u32>>,
}

enum Pending {
    Queued(TaskWorker),
    Loading(TaskWorker),
    Cancelled,
}

impl NativeTasks {
    fn new() -> Self {
        Self {
            runtime: TaskRuntime::new(0),
            pending: Mutex::new(BTreeMap::new()),
            threads: Mutex::new(BTreeMap::new()),
        }
    }

    fn threads(&self) -> std::sync::MutexGuard<'_, BTreeMap<u64, u32>> {
        self.threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn register(&self, id: u64, permit: FirstPermit) -> Result<(), TaskRuntimeError> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| TaskRuntimeError::Poisoned)?;
        if pending.contains_key(&id) {
            return Err(ScheduleError::DuplicateTask(id).into());
        }
        let task = self.runtime.register_worker(id, permit)?;
        if permit == FirstPermit::NextPass {
            use crate::simulator_table::{add_standalone, PublicationError};
            add_standalone(id).map_err(|error| match error {
                PublicationError::DuplicateTask => ScheduleError::DuplicateTask(id),
                _ => ScheduleError::ObjectPublicationRejected,
            })?;
        }
        let worker = if permit == FirstPermit::Initialization {
            Pending::Loading(task)
        } else {
            Pending::Queued(task)
        };
        pending.insert(id, worker);
        Ok(())
    }

    fn take_worker(&self, id: u64) -> Result<Option<Pending>, TaskRuntimeError> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| TaskRuntimeError::Poisoned)?;
        Ok(pending.remove(&id))
    }

    fn cancel(&self, id: u64) -> Result<bool, TaskRuntimeError> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| TaskRuntimeError::Poisoned)?;
        if let Some(slot) = pending.get_mut(&id) {
            // Keep the ID reserved until the managed thread acknowledges the
            // cancellation. Dropping the token clears any unclaimed permit.
            return Ok(matches!(
                std::mem::replace(slot, Pending::Cancelled),
                Pending::Queued(_) | Pending::Loading(_)
            ));
        }
        self.runtime.cancel(id)
    }

    fn abandon(&self, id: u64) -> Result<bool, TaskRuntimeError> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| TaskRuntimeError::Poisoned)?;
        Ok(pending.remove(&id).is_some())
    }
}

fn tasks() -> &'static NativeTasks {
    TASKS.get_or_init(NativeTasks::new)
}

fn native<T>(on_panic: T, operation: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(operation)).unwrap_or(on_panic)
}

fn status(result: Result<bool, TaskRuntimeError>) -> i32 {
    result.map(i32::from).unwrap_or(ERROR)
}

fn valid_id(id: u64) -> bool {
    id != 0 && id != TICK_ERROR
}

/// Installs the managed callback. Its thunk must remain rooted for the process lifetime.
#[no_mangle]
pub extern "system" fn oh_task_set_legacy_registration(
    callback: Option<LegacyRegistration>,
) -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_set_legacy_registration");
    native(ERROR, || match callback {
        Some(callback) if LEGACY_REGISTRATION.set(callback).is_ok() => 1,
        _ => ERROR,
    })
}

/// Installs the process-lifetime callback for standalone managed ITask objects.
#[no_mangle]
pub extern "system" fn oh_task_set_legacy_removal(callback: Option<LegacyRemoval>) -> i32 {
    native(ERROR, || match callback {
        Some(callback) if LEGACY_REMOVAL.set(callback).is_ok() => 1,
        _ => ERROR,
    })
}

/// The callback may cancel a suspended worker. Do not hold a scheduler or reader lock.
pub(crate) fn remove_legacy_proxy(id: u64) -> Result<bool, ()> {
    match LEGACY_REMOVAL.get().map(|remove| remove(id)) {
        None | Some(0) => Ok(false),
        Some(1) => Ok(true),
        Some(_) => Err(()),
    }
}

/// Registers the lookup for ITask instances added directly by Simulator.AddObject.
#[no_mangle]
pub extern "system" fn oh_task_set_legacy_lookup(callback: Option<LegacyLookup>) -> i32 {
    native(ERROR, || match callback {
        Some(callback) if LEGACY_LOOKUP.set(callback).is_ok() => 1,
        _ => ERROR,
    })
}

pub(crate) fn legacy_proxy(id: u64) -> *mut c_void {
    LEGACY_LOOKUP
        .get()
        .map_or(std::ptr::null_mut(), |lookup| lookup(id))
}

/// Installs the managed clock publisher for the process lifetime.
///
/// The callback returns one on success and must neither call the scheduler
/// nor perform any operation that can reenter it.
#[no_mangle]
pub extern "system" fn oh_task_set_tick_publisher(callback: Option<TickPublisher>) -> i32 {
    native(ERROR, || match callback {
        Some(callback) if TICK_PUBLISHER.set(callback).is_ok() => 1,
        _ => ERROR,
    })
}

/// Forwards a COM proxy borrowed from the legacy caller for this synchronous call.
pub(crate) fn oh_task_add_legacy_proxy(proxy: *mut c_void, id: u64) -> i32 {
    native(ERROR, || {
        if id != 0 && crate::simulator_table::contains_world_task(id) {
            return 0;
        }
        match LEGACY_REGISTRATION.get() {
            Some(register) if !proxy.is_null() => register(proxy, id),
            _ => ERROR,
        }
    })
}

/// Registers a task before its managed thread is started.
#[no_mangle]
pub extern "system" fn oh_task_register(id: u64) -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_register");
    register_worker(id, FirstPermit::Queued)
}

/// Reserve a standalone Task added through Simulator.AddObject until the next pass.
#[no_mangle]
pub extern "system" fn oh_task_register_idle(id: u64) -> i32 {
    register_worker(id, FirstPermit::NextPass)
}

/// Reserve a created script before its first PendingAdds publication.
#[no_mangle]
pub extern "system" fn oh_task_register_created(id: u64, execution: i32) -> i32 {
    let mode = match execution {
        2 => Execution::OneShot,
        3 => Execution::Threaded,
        4 => Execution::Task,
        _ => return ERROR,
    };
    register_worker(id, FirstPermit::Created(mode))
}

/// Reserves a new worker before the original pre-initialization restore callback.
#[no_mangle]
pub extern "system" fn oh_task_register_waiting(id: u64) -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_register_waiting");
    register_worker(id, FirstPermit::Waiting)
}

/// Grants the loaded object's PostLoad permit without dispatching any simulation worker.
#[no_mangle]
pub extern "system" fn oh_task_register_initialization(id: u64) -> i32 {
    register_worker(id, FirstPermit::Initialization)
}

fn register_worker(id: u64, permit: FirstPermit) -> i32 {
    native(ERROR, || {
        if !valid_id(id) {
            return ERROR;
        }
        match tasks().register(id, permit) {
            Ok(()) => 1,
            Err(TaskRuntimeError::Scheduler(ScheduleError::DuplicateTask(_))) => 0,
            Err(_) => ERROR,
        }
    })
}

/// Waits on the calling worker until its first permit is granted.
#[no_mangle]
pub extern "system" fn oh_task_enter(id: u64) -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_enter");
    native(ERROR, || {
        WORKER
            .try_with(|worker| {
                let Ok(mut slot) = worker.try_borrow_mut() else {
                    return ERROR;
                };
                if slot.is_some() || !valid_id(id) {
                    return ERROR;
                }
                let (token, loading) = match tasks().take_worker(id) {
                    Ok(Some(Pending::Queued(token))) => (token, false),
                    Ok(Some(Pending::Loading(token))) => (token, true),
                    Ok(Some(Pending::Cancelled)) => return 0,
                    _ => return ERROR,
                };
                match token.wait_for_start() {
                    Ok(Some(task)) => {
                        tasks().threads().insert(id, thread_time::current());
                        *slot = Some(ActiveTask {
                            task,
                            granted: true,
                            loading,
                        });
                        1
                    }
                    Ok(None) => 0,
                    Err(_) => ERROR,
                }
            })
            .unwrap_or(ERROR)
    })
}

/// Dispatches through an inclusive simulation tick, returning zero when idle.
#[no_mangle]
pub extern "system" fn oh_task_dispatch(through: u64) -> u64 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_dispatch");
    native(TICK_ERROR, || {
        if through == TICK_ERROR {
            return TICK_ERROR;
        }
        let dispatched =
            tasks()
                .runtime
                .dispatch_simulator(through, crate::simulator_table::step, |tick| {
                    match TICK_PUBLISHER.get() {
                        Some(publish) => publish(tick) == 1,
                        None => true,
                    }
                });
        dispatched
            .map(Option::unwrap_or_default)
            .unwrap_or(TICK_ERROR)
    })
}

/// Makes legacy tasks that yielded in the previous pass ready at the current tick.
#[no_mangle]
pub extern "system" fn oh_task_begin_pass() -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_begin_pass");
    native(ERROR, || {
        let pass = tasks().runtime.begin_pass();
        if pass.is_ok() {
            #[cfg(native_stubs)]
            crate::runtime_stats::simulation_pass();
            #[cfg(native_stubs)]
            crate::commands::advance();
            #[cfg(native_stubs)]
            crate::windows::services::advance();
            #[cfg(native_stubs)]
            crate::online::events::advance();
            crate::saved_native_reader::process_sound_completions();
            #[cfg(native_stubs)]
            crate::user_tools::input::advance();
            #[cfg(native_stubs)]
            crate::saved_native_reader::tool_edit::settle_busy_owners();
            #[cfg(native_stubs)]
            crate::sim_models::swap::advance();
            #[cfg(native_stubs)]
            crate::windows::map_tags::advance_simulation();
            #[cfg(native_stubs)]
            crate::windows::process_thumbnails();
            #[cfg(native_stubs)]
            crate::thumbnail_manager::painter::deliver();
            #[cfg(native_stubs)]
            crate::thumbnail_manager::preparation::advance();
            #[cfg(native_stubs)]
            crate::design::advance();
            if tasks()
                .runtime
                .publish_created(crate::simulator_table::step)
                .is_err()
            {
                return ERROR;
            }
            if !crate::game_time::dispatch_simulation(&tasks().runtime) {
                return ERROR;
            }
        }
        status(pass.map(|()| true))
    })
}

/// Waits for the current permit to be released without advancing simulation time.
#[no_mangle]
pub extern "system" fn oh_task_wait_idle(milliseconds: u32) -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_wait_idle");
    native(ERROR, || {
        status(
            tasks()
                .runtime
                .wait_until_idle(Duration::from_millis(u64::from(milliseconds))),
        )
    })
}

/// Processor time that the thread of a started worker has used, in units of
/// 100 ns. Negative when the worker or its time is unknown. A thread that
/// waits uses none, so the time tells work from a deadlock.
#[no_mangle]
pub extern "system" fn oh_task_worker_time(id: u64) -> i64 {
    native(-1, || {
        let thread = tasks().threads().get(&id).copied();
        thread.and_then(thread_time::used).unwrap_or(-1)
    })
}

/// Returns the current simulation tick or the reserved error value.
#[no_mangle]
pub extern "system" fn oh_task_now() -> u64 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_now");
    native(TICK_ERROR, || tasks().runtime.now().unwrap_or(TICK_ERROR))
}

/// Cancels a waiting or pending task.
#[no_mangle]
pub extern "system" fn oh_task_cancel(id: u64) -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_cancel");
    native(ERROR, || {
        if !valid_id(id) {
            return ERROR;
        }
        status(tasks().cancel(id))
    })
}

/// Releases a registration when the managed thread failed to start.
#[no_mangle]
pub extern "system" fn oh_task_abandon(id: u64) -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_abandon");
    native(ERROR, || {
        if !valid_id(id) {
            return ERROR;
        }
        status(tasks().abandon(id))
    })
}

/// Completes the calling worker and acknowledges any cancellation.
#[no_mangle]
pub extern "system" fn oh_task_finish() -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_finish");
    native(ERROR, || {
        WORKER
            .try_with(|worker| {
                let Ok(mut slot) = worker.try_borrow_mut() else {
                    return ERROR;
                };
                let Some(active) = slot.take() else {
                    return 0;
                };
                tasks().threads().remove(&active.task.id());
                if active.granted {
                    status(active.task.finish().map(|()| true))
                } else {
                    drop(active);
                    1
                }
            })
            .unwrap_or(ERROR)
    })
}

/// Sleeps for a finite delay and returns an I1 permit flag on resumption.
#[no_mangle]
pub extern "system" fn oh_task_sleep(delay: u32) -> i8 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_sleep");
    let _snapshot = control::capture();
    suspend(|task| task.sleep(u64::from(delay)))
}

/// Return after a later pass grants the next permit, or zero on cancellation.
#[no_mangle]
pub extern "system" fn oh_task_yield_pass() -> i8 {
    suspend(RunningTask::yield_until_next_pass)
}

/// Releases the running permit until explicitly woken or cancelled.
#[no_mangle]
pub extern "system" fn oh_task_park() -> i8 {
    let _snapshot = control::capture();
    suspend(RunningTask::wait)
}

/// Requests evaluation of the selected lot and preserves the script's permit protocol.
/// Zero is a rejected registration, one a completed frame, -1 a lost permit, and -2 a render failure.
#[no_mangle]
pub extern "system" fn oh_task_wait_saved_frame(lot_id: u64) -> i8 {
    crate::record_native_call("OpenHoodTaskBridge", "oh_task_wait_saved_frame", || {
        vec![lot_id.into()]
    });
    wait_saved_frame(lot_id, || {
        crate::saved_frames::oh_saved_produce_frame(lot_id)
    })
}

/// Waits for a frame sampled at the managed calendar time of the requesting task.
#[no_mangle]
pub extern "system" fn oh_task_wait_timed_saved_frame(lot_id: u64, world_seconds: f32) -> i8 {
    crate::record_native_call(
        "OpenHoodTaskBridge",
        "oh_task_wait_timed_saved_frame",
        || vec![lot_id.into(), world_seconds.into()],
    );
    wait_saved_frame(lot_id, || {
        crate::saved_frames::oh_saved_produce_timed_frame(lot_id, world_seconds)
    })
}

fn wait_saved_frame(lot_id: u64, render: impl FnOnce() -> u64) -> i8 {
    if lot_id == 0 || !crate::saved_frames::has_frame_producer() {
        return 0;
    }
    analyze_yield();
    // The script asks for this wait itself, so it also ends a PostLoad.
    match without_permit(render) {
        Some(0) => -2,
        Some(_) => 1,
        None => -1,
    }
}

/// Release the permit while doing independent work. The caller may touch
/// the live world again only after this worker is dispatched a second time.
/// The script never asked for this wait. A PostLoad would lose its task by
/// it, so there the work is done in place.
pub(crate) fn external<T>(operation: impl FnOnce() -> T) -> Option<T> {
    let loading = WORKER.try_with(|worker| {
        let worker = worker.try_borrow().ok();
        worker.is_some_and(|slot| slot.as_ref().is_some_and(|w| w.loading && w.granted))
    });
    if loading == Ok(true) {
        return Some(operation());
    }
    without_permit(operation)
}

fn without_permit<T>(operation: impl FnOnce() -> T) -> Option<T> {
    let _snapshot = control::capture_native(std::ptr::null_mut());
    let mut result = None;
    suspend(|task| {
        // Only the permit waits around the operation are scheduler time.
        result = task.external(|| crate::native_profile::working(operation))?;
        Ok(result.is_some())
    });
    result
}

/// Polls the world monitor on successive simulation passes, preserving the waiting task.
#[no_mangle]
pub extern "system" fn oh_task_wait_detailed_lots(lot_id: u64, flags: u32) -> i8 {
    use oh_world::lot_detail::Status;
    crate::record_native_call("OpenHoodTaskBridge", "oh_task_wait_detailed_lots", || {
        vec![lot_id.into(), flags.into()]
    });
    analyze_yield();
    let _snapshot = control::capture_native(std::ptr::null_mut());
    let mut after = 0;
    loop {
        // TS3W registers a monitor and suspends before the manager is queried.
        if suspend(RunningTask::yield_until_next_pass) != 1 {
            return -1;
        }
        let poll = crate::saved_lot_detail::status(lot_id, flags, after);
        after = poll.after;
        let result = poll.status;
        if result == Status::Absent as i32 {
            return 0;
        }
        if result == Status::Complete as i32 {
            return 1;
        }
        if result == Status::Failed as i32 {
            return -2;
        }
        if result != Status::Pending as i32 {
            return -3;
        }
    }
}

/// Scene readiness has a 60-second wall-clock deadline.
const SCENE_READINESS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// `GameUtils_WaitForSceneReadiness` registers its waiter on the next message
/// pass using `0xB577AA16`. The renderer polls until all nodes selected by
/// `mask` finish building or the deadline passes. The task receives `true`
/// in either case. A Sim node finishes building once its model is assembled.
#[no_mangle]
pub extern "system" fn oh_task_wait_scene_readiness(mask: u32) -> i8 {
    analyze_yield();
    let _snapshot = control::capture_native(std::ptr::null_mut());
    use std::io::Write;
    crate::record_native_call("OpenHoodTaskBridge", "oh_task_wait_scene_readiness", || {
        vec![mask.into()]
    });
    if suspend(RunningTask::yield_until_next_pass) != 1 {
        return -1;
    }
    let registered = std::time::Instant::now();
    let deadline = registered + SCENE_READINESS_TIMEOUT;
    loop {
        if suspend(RunningTask::yield_until_next_pass) != 1 {
            return -1;
        }
        let building = crate::sim_models::building(mask);
        let now = std::time::Instant::now();
        if building == 0 || now >= deadline {
            let _ = writeln!(
                std::io::stdout().lock(),
                "BOOT_STAGE\tScene readiness for mask {mask:08X} after {} ms ({building} nodes building)",
                now.duration_since(registered).as_millis()
            );
            return 1;
        }
    }
}

/// The longest sleep. It lasts until a wake.
const PARKED_SLEEP: u32 = 0xffff_fc17;

/// The original adapter uses zero for a yield and reserves the upper delay range for a wake.
pub(crate) fn legacy_sleep(delay: u32) -> i8 {
    // This is a gate on script yields. Scheduler coordination such as
    // releasing a permit for a frame or retiring a worker is independent.
    if YIELDING_DISABLED.load(std::sync::atomic::Ordering::Relaxed) {
        return 1;
    }
    analyze_yield();
    let _snapshot = control::capture();
    match delay {
        0 => oh_task_yield_pass(),
        PARKED_SLEEP.. => suspend(RunningTask::wait),
        _ => suspend(|task| task.sleep(u64::from(delay))),
    }
}

/// Arms a parked task for the remaining sleep in its restored context.
#[no_mangle]
pub extern "system" fn oh_task_restore_resume(id: u64, remaining_ticks: u32) -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_restore_resume");
    native(ERROR, || {
        if !valid_id(id) {
            return ERROR;
        }
        status(tasks().runtime.resume_after(id, u64::from(remaining_ticks)))
    })
}

fn suspend(operation: impl FnOnce(&mut RunningTask) -> Result<bool, TaskRuntimeError>) -> i8 {
    native(0, || {
        WORKER
            .try_with(|worker| {
                let Ok(mut slot) = worker.try_borrow_mut() else {
                    return 0;
                };
                let Some(active) = slot.as_mut().filter(|active| active.granted) else {
                    return 0;
                };
                // The worker waits here, often for many frames; that is
                // not native work for the profile of the calling stub.
                match crate::native_profile::blocked(|| operation(&mut active.task)) {
                    Ok(granted) => {
                        active.granted = granted;
                        #[cfg(native_stubs)]
                        if !granted {
                            crate::saved_native_reader::scout::waited(active.task.id());
                        }
                        i8::from(granted)
                    }
                    Err(_) => 0,
                }
            })
            .unwrap_or(0)
    })
}

/// Installs the rooted callback that keeps the reset requests with the script stacks.
#[no_mangle]
pub extern "system" fn oh_task_set_reset_request(callback: Option<ResetRequest>) -> i32 {
    match callback {
        Some(callback) if RESET_REQUEST.set(callback).is_ok() => 1,
        _ => ERROR,
    }
}

/// `ScriptProxy_SetResetState`: asks for a reset of the object's script (1) or
/// withdraws the request (0). Any other status is recorded as unsupported.
#[cfg(any(native_stubs, test))]
pub(crate) fn request_reset(id: u64, status: i32) {
    if RESET_REQUEST.get().map_or(0, |request| request(id, status)) != 1 {
        crate::saved_native_reader::record_unimplemented("ScriptProxy_SetResetState");
    }
}

/// Whether a reset may take the permit from this worker now. A native wait
/// other than sleep has a callback to deliver and is left to finish.
#[no_mangle]
pub extern "system" fn oh_task_can_interrupt(id: u64) -> i32 {
    native(ERROR, || {
        if !valid_id(id) {
            return ERROR;
        }
        match tasks().runtime.suspension(id) {
            Ok(Some(Suspension::External)) | Ok(None) => 0,
            Ok(Some(_)) => i32::from(!control::in_native_wait(id)),
            Err(_) => ERROR,
        }
    })
}

/// Queues a sleeping worker. Returns zero for an optional request with no sleeper.
#[no_mangle]
pub extern "system" fn oh_task_wake(id: u64, assert_if_not_sleeping: i8) -> i8 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_wake");
    native(-1, || {
        if !valid_id(id) {
            return -1;
        }
        match tasks().runtime.wake(id) {
            Ok(true) => 1,
            Ok(false) if assert_if_not_sleeping == 0 => 0,
            _ => -1,
        }
    })
}

/// Returns the ID of the task holding a permit on the calling thread.
#[no_mangle]
pub extern "system" fn oh_task_current() -> u64 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_task_current");
    native(0, || {
        WORKER
            .try_with(|worker| {
                worker
                    .try_borrow()
                    .ok()
                    .and_then(|slot| {
                        slot.as_ref()
                            .filter(|active| active.granted)
                            .map(|active| active.task.id())
                    })
                    .unwrap_or_default()
            })
            .unwrap_or(0)
    })
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod thread_time {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::{
            GetCurrentThreadId, GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
        },
    };

    pub(super) fn current() -> u32 {
        // SAFETY: the call has no preconditions.
        unsafe { GetCurrentThreadId() }
    }

    /// Kernel and user time of a live thread.
    pub(super) fn used(thread: u32) -> Option<i64> {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: the handle is checked, used for one query into live
        // locals and closed once.
        let read = unsafe {
            let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, thread);
            if handle.is_null() {
                return None;
            }
            let read = GetThreadTimes(handle, created, exited, kernel, user);
            CloseHandle(handle);
            read
        };
        let ticks = |t: FILETIME| i64::from(t.dwHighDateTime) << 32 | i64::from(t.dwLowDateTime);
        (read != 0).then(|| ticks(times[2]) + ticks(times[3]))
    }
}

/// The game runs on Windows only. Elsewhere a worker has the hang limit alone.
#[cfg(not(windows))]
mod thread_time {
    pub(super) fn current() -> u32 {
        0
    }
    pub(super) fn used(_: u32) -> Option<i64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static NATIVE: Mutex<()> = Mutex::new(());

    #[cfg(windows)]
    #[test]
    fn worker_time_grows_with_work_and_stands_still_in_a_wait() {
        let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
        let _world = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        const ID: u64 = 0x1_0000_00b0;
        let tick = oh_task_now();
        assert_eq!(oh_task_worker_time(ID), -1);
        assert_eq!(oh_task_register_idle(ID), 1);
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (waits, waiting) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            assert_eq!(oh_task_enter(ID), 1);
            while stopped.try_recv().is_err() {
                std::hint::spin_loop();
            }
            waits.send(()).unwrap();
            released.recv().unwrap();
            assert_eq!(oh_task_finish(), 1);
        });
        assert_eq!(oh_task_begin_pass(), 1);
        assert_eq!(oh_task_dispatch(tick), ID);
        // The clock of a thread moves in steps of a scheduler tick.
        assert_eq!(oh_task_wait_idle(200), 0);
        let first = oh_task_worker_time(ID);
        assert_eq!(oh_task_wait_idle(200), 0);
        let second = oh_task_worker_time(ID);
        assert!(0 <= first && first < second, "{first} {second}");

        stop.send(()).unwrap();
        waiting.recv().unwrap();
        assert_eq!(oh_task_wait_idle(50), 0);
        let blocked = oh_task_worker_time(ID);
        assert_eq!(oh_task_wait_idle(200), 0);
        assert_eq!(oh_task_worker_time(ID), blocked);

        release.send(()).unwrap();
        assert_eq!(oh_task_wait_idle(5000), 1);
        worker.join().unwrap();
        assert_eq!(oh_task_worker_time(ID), -1);
    }

    #[test]
    fn idle_task_waits_for_each_pass_at_a_frozen_simulation_tick() {
        let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
        let _world = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        const ID: u64 = 0x1_0000_00a0;
        let tick = oh_task_now();
        assert_eq!(oh_task_register_idle(0), ERROR);
        assert_eq!(oh_task_register_idle(u64::MAX), ERROR);
        assert_eq!(oh_task_register_idle(ID), 1);
        assert_eq!(oh_task_register_idle(ID), 0);
        let worker = std::thread::spawn(move || {
            assert_eq!(oh_task_enter(ID), 1);
            assert_eq!(oh_task_now(), tick);
            assert_eq!(oh_task_yield_pass(), 1);
            assert_eq!(oh_task_current(), ID);
            assert_eq!(oh_task_now(), tick);
            assert_eq!(oh_task_yield_pass(), 0);
            assert_eq!(oh_task_current(), 0);
            assert_eq!(oh_task_finish(), 1);
        });
        for _ in 0..2 {
            assert_eq!(oh_task_wake(ID, 0), 0);
            assert_eq!(oh_task_restore_resume(ID, 0), 0);
            assert_eq!(oh_task_dispatch(tick), 0);
            assert_eq!(oh_task_begin_pass(), 1);
            assert_eq!(oh_task_dispatch(tick), ID);
            assert_eq!(oh_task_wait_idle(5000), 1);
        }
        assert_eq!(oh_task_dispatch(tick), 0);
        assert_eq!(oh_task_cancel(ID), 1);
        worker.join().unwrap();
        assert_eq!(oh_task_register_idle(ID), 1);
        assert_eq!(oh_task_cancel(ID), 1);
        assert_eq!(oh_task_enter(ID), 0);
        assert_eq!(oh_task_begin_pass(), 1);
        assert_eq!(oh_task_dispatch(tick), 0);
    }

    #[test]
    fn only_a_sleeping_worker_can_be_interrupted() {
        let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
        let _world = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        const ID: u64 = 0x1_0000_00a1;
        let tick = oh_task_now();
        assert_eq!(oh_task_can_interrupt(0), ERROR);
        assert_eq!(oh_task_can_interrupt(ID), 0, "no worker");
        assert_eq!(oh_task_register_waiting(ID), 1);
        assert_eq!(oh_task_can_interrupt(ID), 1, "a restored stack");
        assert_eq!(oh_task_wake(ID, 0), 1);
        let worker = std::thread::spawn(move || {
            assert_eq!(oh_task_enter(ID), 1);
            assert_eq!(oh_task_can_interrupt(ID), 0, "it holds the permit");
            assert_eq!(oh_task_sleep(9), 0);
            assert_eq!(oh_task_finish(), 1);
        });
        assert_eq!(oh_task_dispatch(tick), ID);
        assert_eq!(oh_task_wait_idle(5000), 1);
        assert_eq!(oh_task_can_interrupt(ID), 1, "asleep");
        control::NATIVE_WAITS.lock().unwrap().insert(ID);
        assert_eq!(
            oh_task_can_interrupt(ID),
            0,
            "a wait that delivers a result"
        );
        control::NATIVE_WAITS.lock().unwrap().remove(&ID);
        assert_eq!(oh_task_cancel(ID), 1);
        worker.join().unwrap();
        assert_eq!(oh_task_can_interrupt(ID), 0);
    }

    #[test]
    fn created_registration_rejects_invalid_modes_and_can_be_withdrawn_before_publication() {
        let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
        let id = u64::from(u32::MAX) + 17;
        for execution in [-1, 0, 1, 5, 258] {
            assert_eq!(oh_task_register_created(id, execution), ERROR);
        }
        for invalid in [0, u64::MAX] {
            assert_eq!(oh_task_register_created(invalid, 2), ERROR);
        }
        for execution in [2, 3, 4] {
            assert_eq!(oh_task_register_created(id, execution), 1);
            assert_eq!(oh_task_register_created(id, execution), 0);
            assert_eq!(oh_task_register(id), 0);
            assert_eq!(oh_task_wake(id, 0), 0);
            assert_eq!(oh_task_wake(id, 1), -1);
            assert_eq!(oh_task_restore_resume(id, 0), 0);
            assert_eq!(oh_task_dispatch(oh_task_now()), 0);
            assert_eq!(oh_task_cancel(id), 1);
            assert_eq!(oh_task_enter(id), 0);
            assert_eq!(oh_task_register_created(id, execution), 1);
            assert_eq!(oh_task_abandon(id), 1);
        }
    }

    #[test]
    fn photo_key_is_published_on_the_resumed_worker() -> anyhow::Result<()> {
        use crate::{photo_capture, photo_frame, save_resource_scope};
        use oh_dbpf::{Package, PackageWriter, Tgi};
        use std::{sync::Arc, thread, time::Instant};

        const ID: u64 = 0x1_0000_0007;
        unsafe extern "system" fn renderer(
            style: u32,
            _lot: u64,
            list: *const u64,
            count: usize,
            rgba: *mut u8,
            size: usize,
        ) -> i32 {
            if style != 0 || count != 1 || size != photo_frame::PHOTO_BYTES {
                return 0;
            }
            // SAFETY: The producer receives one readable GUID and a complete output buffer.
            unsafe {
                if list.read() != ID + 1 {
                    return 0;
                }
                rgba.write_bytes(0xff, size);
            }
            1
        }

        extern "system" fn receive(
            context: *mut c_void,
            task: u64,
            instance: u64,
            type_id: u32,
            group: u32,
        ) -> i32 {
            if task != ID || oh_task_current() != ID {
                return 0;
            }
            let key = Tgi {
                instance,
                type_id,
                group,
            };
            if !save_resource_scope::contains(&key) {
                return 0;
            }
            // SAFETY: The context is the worker's borrowed result slot below.
            unsafe { context.cast::<Option<Tgi>>().write(Some(key)) };
            1
        }

        let _world = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let package = Package::from_bytes(PackageWriter::new().finish()?)?;
        let mount = save_resource_scope::mount_saved_world(Arc::new(package), None, None)?;
        assert_eq!(photo_capture::oh_set_photo_producer_v2(Some(renderer)), 1);
        assert_eq!(photo_capture::oh_enable_photo_results_v1(Some(receive)), 1);
        let runtime = TaskRuntime::new(0);
        let worker = runtime.register(ID).unwrap();
        let join = thread::spawn(move || {
            let task = worker.wait_for_start().unwrap().unwrap();
            WORKER.with(|slot| {
                *slot.borrow_mut() = Some(ActiveTask {
                    task,
                    granted: true,
                    loading: false,
                });
            });
            let mut key: Option<Tgi> = None;
            photo_capture::request(
                0,
                Some(Some(vec![ID + 1])),
                std::ptr::addr_of_mut!(key).cast(),
            );
            assert_eq!(oh_task_finish(), 1);
            key
        });
        assert_eq!(runtime.dispatch(0).unwrap(), Some(ID));
        assert!(runtime.wait_until_idle(Duration::from_secs(5)).unwrap());
        assert!(save_resource_scope::keys_of_type(oh_formats::types::DDS).is_empty());
        let start = Instant::now();
        while runtime.dispatch(1).unwrap().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::yield_now();
        }
        let key = join.join().unwrap().expect("photo delivered");
        assert_eq!(photo_capture::oh_set_photo_producer_v2(None), 1);
        assert!(crate::photo_resource::is_photo(&key));
        drop(mount);
        assert!(!save_resource_scope::contains(&key));
        Ok(())
    }

    #[test]
    fn external_result_is_visible_only_after_reacquiring_the_worker_permit() {
        use std::{sync::mpsc, thread, time::Instant};

        let runtime = TaskRuntime::new(0);
        let worker = runtime.register(7).unwrap();
        let (loaded, permit) = mpsc::channel();
        let worker = thread::spawn(move || {
            let task = worker.wait_for_start().unwrap().unwrap();
            WORKER.with(|slot| {
                *slot.borrow_mut() = Some(ActiveTask {
                    task,
                    granted: true,
                    loading: false,
                })
            });
            assert_eq!(oh_task_current(), 7);
            let result = external(|| permit.recv_timeout(Duration::from_secs(5)).unwrap());
            assert_eq!(oh_task_current(), 7);
            assert_eq!(oh_task_finish(), 1);
            result
        });
        assert_eq!(runtime.dispatch(0).unwrap(), Some(7));
        assert!(runtime.wait_until_idle(Duration::from_secs(5)).unwrap());
        assert!(!runtime.wake(7).unwrap());
        assert_eq!(runtime.dispatch(1).unwrap(), None);
        loaded.send(42).unwrap();
        let start = Instant::now();
        while runtime.dispatch(1).unwrap().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::yield_now();
        }
        assert_eq!(worker.join().unwrap(), Some(42));
    }

    #[test]
    fn a_loading_object_keeps_its_turn_over_external_work() {
        // Nothing dispatches during PostLoad, so a released permit is lost.
        let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
        const ID: u64 = 0x5a11_0ad0;
        assert_eq!(oh_task_register_initialization(ID), 1);
        let worker = std::thread::spawn(|| {
            assert_eq!(oh_task_enter(ID), 1);
            let result = external(|| 42);
            let current = oh_task_current();
            (result, current, oh_task_finish())
        });
        while !worker.is_finished() && oh_task_wait_idle(0) != 1 {
            std::thread::yield_now();
        }
        let lost = oh_task_cancel(ID);
        assert_eq!(worker.join().unwrap(), (Some(42), ID, 1));
        assert_eq!(lost, 0);
    }

    #[test]
    fn restored_worker_first_runs_at_its_saved_deadline() {
        let native = NativeTasks::new();
        native.register(9, FirstPermit::Waiting).unwrap();
        assert_eq!(native.runtime.dispatch(21).unwrap(), None);
        assert!(native.runtime.resume_after(9, 3).unwrap());
        assert!(!native.runtime.resume_after(9, 0).unwrap());
        assert_eq!(native.runtime.dispatch(23).unwrap(), None);
        assert_eq!(native.runtime.dispatch(24).unwrap(), Some(9));
        let Some(Pending::Queued(token)) = native.take_worker(9).unwrap() else {
            panic!("expected restored worker");
        };
        token.wait_for_start().unwrap().unwrap().finish().unwrap();
        native.register(9, FirstPermit::Waiting).unwrap();
        assert!(native.abandon(9).unwrap());
        native.register(9, FirstPermit::Queued).unwrap();
    }

    #[test]
    fn restores_a_parked_worker_through_the_native_bridge() {
        let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
        const ID: u64 = 41;
        const RESTORE_AT: u64 = u32::MAX as u64 + 1;
        assert_eq!(oh_task_register(ID), 1);
        assert_eq!(oh_task_restore_resume(ID, 2), 0);
        let worker = std::thread::spawn(|| {
            assert_eq!(oh_task_enter(ID), 1);
            let thread = std::thread::current().id();
            assert_eq!(legacy_sleep(u32::MAX), 1);
            assert_eq!(oh_task_current(), ID);
            assert_eq!(std::thread::current().id(), thread);
            assert_eq!(oh_task_now(), RESTORE_AT + 2);
            assert_eq!(oh_task_finish(), 1);
        });
        assert_eq!(oh_task_dispatch(0), ID);
        assert_eq!(oh_task_wait_idle(5000), 1);
        assert_eq!(oh_task_dispatch(RESTORE_AT), 0);
        assert_eq!(oh_task_restore_resume(ID, 2), 1);
        assert_eq!(oh_task_restore_resume(ID, 1), 0);
        assert_eq!(oh_task_dispatch(RESTORE_AT + 1), 0);
        assert_eq!(oh_task_dispatch(RESTORE_AT + 2), ID);
        worker.join().unwrap();
        assert_eq!(oh_task_dispatch(RESTORE_AT + 2), 0);
    }

    #[test]
    fn withdraws_a_granted_worker_that_has_not_entered() {
        let native = NativeTasks::new();
        native.register(12, FirstPermit::Queued).unwrap();
        assert_eq!(native.runtime.dispatch(0).unwrap(), Some(12));
        assert!(native.cancel(12).unwrap());
        assert!(!native.cancel(12).unwrap());
        assert!(matches!(
            native.register(12, FirstPermit::Queued),
            Err(TaskRuntimeError::Scheduler(ScheduleError::DuplicateTask(
                12
            )))
        ));
        assert_eq!(native.runtime.dispatch(0).unwrap(), None);
        assert!(matches!(
            native.take_worker(12).unwrap(),
            Some(Pending::Cancelled)
        ));
        native.register(12, FirstPermit::Queued).unwrap();
        assert_eq!(native.runtime.dispatch(0).unwrap(), Some(12));
        let Some(Pending::Queued(task)) = native.take_worker(12).unwrap() else {
            panic!("expected the new worker token");
        };
        let running = task.wait_for_start().unwrap().unwrap();
        assert_eq!(running.id(), 12);
        running.finish().unwrap();
    }

    #[test]
    fn failed_thread_start_releases_cancelled_registration() {
        let native = NativeTasks::new();
        native.register(12, FirstPermit::Queued).unwrap();
        assert!(native.cancel(12).unwrap());
        assert!(native.abandon(12).unwrap());
        assert!(!native.abandon(12).unwrap());
        native.register(12, FirstPermit::Queued).unwrap();
    }
}
