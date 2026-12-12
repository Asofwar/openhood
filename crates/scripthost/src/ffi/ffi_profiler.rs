//! Optional runtime callbacks from Mono's public profiler API v3.

use std::{
    ffi::{c_char, c_int, CStr},
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use libloading::Library;

use super::{Api, MonoClass, MonoImage, MonoMethod, MonoObject, TOKEN_ROW_MASK};
use crate::profiler::Profiler;

enum MonoProfiler {}
enum MonoProfilerHandle {}
enum MonoProfilerCallContext {}
enum MonoJitInfo {}

type Callback<T> = unsafe extern "C" fn(*mut MonoProfiler, *mut MonoMethod, *mut T);
type SetMethodCallback<T> = unsafe extern "C" fn(*mut MonoProfilerHandle, Callback<T>);

const METHOD_DEF_TABLE: u32 = 0x0600_0000;
const ENTER: c_int = 1 << 1;
const LEAVE: c_int = 1 << 3;
const TAIL_CALL: c_int = 1 << 5;
const EXCEPTION_LEAVE: c_int = 1 << 6;
const POST_STOP_WORLD: c_int = 7;
const PRE_START_WORLD: c_int = 8;

const GAME_ASSEMBLIES: [&str; 7] = [
    "ScriptCore",
    "SimIFace",
    "Sims3Metadata",
    "UI",
    "Sims3GameplaySystems",
    "Sims3GameplayObjects",
    "Sims3StoreObjects",
];

pub(super) struct ProfilerApi {
    create: unsafe extern "C" fn(*mut MonoProfiler) -> *mut MonoProfilerHandle,
    set_cleanup_callback:
        unsafe extern "C" fn(*mut MonoProfilerHandle, unsafe extern "C" fn(*mut MonoProfiler)),
    enable_allocations: unsafe extern "C" fn() -> c_int,
    set_filter: unsafe extern "C" fn(
        *mut MonoProfilerHandle,
        unsafe extern "C" fn(*mut MonoProfiler, *mut MonoMethod) -> c_int,
    ),
    set_jit_done: SetMethodCallback<MonoJitInfo>,
    set_enter: SetMethodCallback<MonoProfilerCallContext>,
    set_leave: SetMethodCallback<MonoProfilerCallContext>,
    set_tail_call: SetMethodCallback<MonoMethod>,
    set_exception_leave: SetMethodCallback<MonoObject>,
    set_gc_allocation: unsafe extern "C" fn(
        *mut MonoProfilerHandle,
        unsafe extern "C" fn(*mut MonoProfiler, *mut MonoObject),
    ),
    set_gc_event: unsafe extern "C" fn(
        *mut MonoProfilerHandle,
        unsafe extern "C" fn(*mut MonoProfiler, c_int, u32, c_int),
    ),
    method_get_class: unsafe extern "C" fn(*mut MonoMethod) -> *mut MonoClass,
    image_get_name: unsafe extern "C" fn(*mut MonoImage) -> *const c_char,
    method_full_name: unsafe extern "C" fn(*mut MonoMethod, c_int) -> *mut c_char,
    object_get_size: unsafe extern "C" fn(*mut MonoObject) -> u32,
}

struct ProfilerState {
    mono: &'static Api,
    api: ProfilerApi,
    collector: Arc<Profiler>,
}

impl ProfilerApi {
    pub(super) fn load(library: &Library) -> Result<Self> {
        macro_rules! symbol {
            ($name:literal) => {{
                let name = concat!($name, "\0");
                // Each pointer type follows the Mono 6.12 public C headers.
                *unsafe { library.get(name.as_bytes()) }
                    .with_context(|| concat!("Mono profiling requires ", $name))?
            }};
        }
        // API v3 added this symbol and changed the GC callback's signature.
        // Check the ABI before calling a setter that also existed in v2.
        let _: unsafe extern "C" fn() -> c_int = symbol!("mono_profiler_enable_clauses");
        Ok(Self {
            create: symbol!("mono_profiler_create"),
            set_cleanup_callback: symbol!("mono_profiler_set_cleanup_callback"),
            enable_allocations: symbol!("mono_profiler_enable_allocations"),
            set_filter: symbol!("mono_profiler_set_call_instrumentation_filter_callback"),
            set_jit_done: symbol!("mono_profiler_set_jit_done_callback"),
            set_enter: symbol!("mono_profiler_set_method_enter_callback"),
            set_leave: symbol!("mono_profiler_set_method_leave_callback"),
            set_tail_call: symbol!("mono_profiler_set_method_tail_call_callback"),
            set_exception_leave: symbol!("mono_profiler_set_method_exception_leave_callback"),
            set_gc_allocation: symbol!("mono_profiler_set_gc_allocation_callback"),
            set_gc_event: symbol!("mono_profiler_set_gc_event_callback"),
            method_get_class: symbol!("mono_method_get_class"),
            image_get_name: symbol!("mono_image_get_name"),
            method_full_name: symbol!("mono_method_full_name"),
            object_get_size: symbol!("mono_object_get_size"),
        })
    }

    pub(super) fn install(self, mono: &'static Api, collector: Arc<Profiler>) -> Result<()> {
        ensure!(
            unsafe { (self.enable_allocations)() } != 0,
            "Mono profiling must enable allocations before runtime startup"
        );
        let create = self.create;
        let state = Box::into_raw(Box::new(ProfilerState {
            mono,
            api: self,
            collector,
        }));
        let handle = unsafe { create(state.cast()) };
        if handle.is_null() {
            drop(unsafe { Box::from_raw(state) });
            anyhow::bail!("Mono could not create the profiler");
        }
        // Ownership transfers after successful creation. The runtime may retain
        // callbacks even if JIT initialization subsequently fails.
        unsafe {
            let state = &*state;
            (state.api.set_cleanup_callback)(handle, cleanup);
            (state.api.set_filter)(handle, instrument);
            (state.api.set_jit_done)(handle, jit_done);
            (state.api.set_enter)(handle, method_enter);
            (state.api.set_leave)(handle, method_leave);
            (state.api.set_tail_call)(handle, method_tail_call);
            (state.api.set_exception_leave)(handle, method_exception_leave);
            (state.api.set_gc_allocation)(handle, gc_allocation);
            (state.api.set_gc_event)(handle, gc_event);
        }
        Ok(())
    }
}

impl ProfilerState {
    /// Mono supplies a live method until the callback returns.
    unsafe fn game_method(&self, method: *mut MonoMethod) -> Option<(&'static str, u32)> {
        if method.is_null() {
            return None;
        }
        let token = unsafe { (self.mono.mono_method_get_token)(method) };
        if token & !TOKEN_ROW_MASK != METHOD_DEF_TABLE || token & TOKEN_ROW_MASK == 0 {
            return None;
        }
        let class = unsafe { (self.api.method_get_class)(method) };
        if class.is_null() {
            return None;
        }
        let image = unsafe { (self.mono.mono_class_get_image)(class) };
        if image.is_null() {
            return None;
        }
        let name = unsafe { (self.api.image_get_name)(image) };
        if name.is_null() {
            return None;
        }
        let name = unsafe { CStr::from_ptr(name) }.to_bytes();
        GAME_ASSEMBLIES
            .into_iter()
            .find(|assembly| assembly.as_bytes() == name)
            .map(|assembly| (assembly, token))
    }
}

unsafe extern "C" fn cleanup(state: *mut MonoProfiler) {
    // Only Mono invokes this, once, when tearing down the profiler handle.
    drop(unsafe { Box::from_raw(state.cast::<ProfilerState>()) });
}

unsafe extern "C" fn instrument(state: *mut MonoProfiler, method: *mut MonoMethod) -> c_int {
    let state = unsafe { &*state.cast::<ProfilerState>() };
    if unsafe { state.game_method(method) }.is_some() {
        ENTER | LEAVE | TAIL_CALL | EXCEPTION_LEAVE
    } else {
        0
    }
}

unsafe extern "C" fn jit_done(
    state: *mut MonoProfiler,
    method: *mut MonoMethod,
    _info: *mut MonoJitInfo,
) {
    let state = unsafe { &*state.cast::<ProfilerState>() };
    let Some((assembly, token)) = (unsafe { state.game_method(method) }) else {
        return;
    };
    let name = unsafe { (state.api.method_full_name)(method, 1) };
    if name.is_null() {
        return;
    }
    let signature = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    // Mono's IL naming format uses a colon before the member name.
    if let Some((class, _)) = signature.split_once(':') {
        state
            .collector
            .register_method(method as usize, token, assembly, class, &signature);
    }
    unsafe { (state.mono.mono_free)(name.cast()) };
}

unsafe extern "C" fn method_enter(
    state: *mut MonoProfiler,
    method: *mut MonoMethod,
    _context: *mut MonoProfilerCallContext,
) {
    unsafe { &*state.cast::<ProfilerState>() }
        .collector
        .method_enter(method as usize);
}

unsafe extern "C" fn method_leave(
    state: *mut MonoProfiler,
    method: *mut MonoMethod,
    _context: *mut MonoProfilerCallContext,
) {
    unsafe { &*state.cast::<ProfilerState>() }
        .collector
        .method_leave(method as usize);
}

unsafe extern "C" fn method_tail_call(
    state: *mut MonoProfiler,
    method: *mut MonoMethod,
    _target: *mut MonoMethod,
) {
    unsafe { &*state.cast::<ProfilerState>() }
        .collector
        .method_leave(method as usize);
}

unsafe extern "C" fn method_exception_leave(
    state: *mut MonoProfiler,
    method: *mut MonoMethod,
    _exception: *mut MonoObject,
) {
    unsafe { &*state.cast::<ProfilerState>() }
        .collector
        .method_leave(method as usize);
}

unsafe extern "C" fn gc_allocation(state: *mut MonoProfiler, object: *mut MonoObject) {
    let state = unsafe { &*state.cast::<ProfilerState>() };
    if !state.collector.is_recording() {
        return;
    }
    let bytes = unsafe { (state.api.object_get_size)(object) };
    state.collector.allocation(bytes);
}

unsafe extern "C" fn gc_event(
    state: *mut MonoProfiler,
    event: c_int,
    generation: u32,
    _is_serial: c_int,
) {
    match event {
        POST_STOP_WORLD => unsafe { &*state.cast::<ProfilerState>() }
            .collector
            .gc_pause(true, generation),
        PRE_START_WORLD => unsafe { &*state.cast::<ProfilerState>() }
            .collector
            .gc_pause(false, generation),
        _ => {}
    }
}
