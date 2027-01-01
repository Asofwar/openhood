//! Cross-thread UI services. The frame owner handles presentation only.
//! Script callbacks run on the simulator, never under a window or service lock.
use std::{
    ffi::c_void,
    ptr::null,
    sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError},
};

use super::{lock, MAIN_WINDOW, SCENE_WINDOW_ID, WINDOWS};
use crate::ui_frame::UiControlV1;

type Install = extern "system" fn(*const *mut c_void) -> i32;
type Retain = extern "system" fn(u32, *mut c_void, u64) -> i32;
type Notify = extern "system" fn(i32, u32, *const c_void, i32) -> i32;
struct Bridge {
    install: Install,
    retain: Retain,
    notify: Notify,
}
static BRIDGE: OnceLock<Bridge> = OnceLock::new();

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_ui_enable_services_v1(
    install: Option<Install>,
    retain: Option<Retain>,
    notify: Option<Notify>,
) -> i32 {
    let (Some(install), Some(retain), Some(notify)) = (install, retain, notify) else {
        return 0;
    };
    i32::from(
        BRIDGE
            .set(Bridge {
                install,
                retain,
                notify,
            })
            .is_ok(),
    )
}

#[derive(Default)]
struct Pending {
    shutdown: Vec<u32>,
    display: Option<([u32; 4], [u32; 4])>,
    swap: bool,
    remove_startup: bool,
}

/// A mode change asked for by `UIManager_SetResolutionImpl`. The managed
/// handler of a display change offers to roll it back to the mode before it.
#[derive(Clone, Copy)]
struct Request {
    /// Width, height and fullscreen flag the window should reach.
    target: [u32; 3],
    /// The mode the scripts knew. The client of a window can be smaller.
    before: Option<[u32; 4]>,
    /// The mode before the first observed change and the latest mode.
    change: Option<([u32; 4], [u32; 4])>,
    /// The window has taken the request from `oh_take_ui_control_v1`.
    applied: bool,
    /// Window frames since the request was taken or the mode last changed.
    quiet: u32,
}

#[derive(Default)]
struct Services {
    control: UiControlV1,
    request: Option<Request>,
    pending: Pending,
    report_shutdown: bool,
}

fn services() -> MutexGuard<'static, Services> {
    static STATE: LazyLock<Mutex<Services>> = LazyLock::new(|| Mutex::new(Services::default()));
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn callbacks(delegates: [*mut c_void; 7]) {
    if BRIDGE
        .get()
        .is_some_and(|bridge| (bridge.install)(delegates.as_ptr()) == 1)
    {
        let mut state = services();
        state.pending.shutdown.clear();
        state.report_shutdown = !delegates[3].is_null();
    } else {
        crate::saved_native_reader::record_unimplemented("UIManager_SetUICallbacksImpl");
    }
}

/// Only a rejected delivery (unbound delegate, ABI mismatch) is unsupported.
/// Zero means that the script has no handler.
fn delivery_stop(status: i32) -> Option<&'static str> {
    (status < 0 && !crate::callback::ran(status)).then_some("UIManager_SetUICallbacksImpl")
}

fn emit(kind: i32, handle: u32, data: *const c_void, count: i32) {
    if let Some(stop) = BRIDGE
        .get()
        .and_then(|bridge| delivery_stop((bridge.notify)(kind, handle, data, count)))
    {
        crate::saved_native_reader::record_unimplemented(stop);
    }
}

pub(crate) fn notice(kind: i32, handle: u32, text: &[u16]) {
    let callback = match kind {
        5 => 1,
        6..=8 => kind - 2,
        _ => return,
    };
    emit(callback, handle, text.as_ptr().cast(), text.len() as i32);
}

pub(super) fn window_shutdown(handle: u32) {
    let mut state = services();
    if state.report_shutdown {
        state.pending.shutdown.push(handle);
    }
}

pub(super) fn retain_capture(handle: u32, callback: *mut c_void) -> bool {
    callback.is_null()
        || BRIDGE.get().is_some_and(|bridge| {
            (bridge.retain)(handle, callback, crate::tasks::oh_task_current()) == 1
        })
}

pub(super) fn complete_capture(handle: u32) {
    emit(8, handle, null(), 0);
}

pub(crate) fn swap_screen(callback: *mut c_void) {
    if BRIDGE
        .get()
        .is_some_and(|bridge| (bridge.retain)(0, callback, 0) == 1)
    {
        services().pending.swap = !callback.is_null();
    } else {
        crate::saved_native_reader::record_unimplemented("GameUtils_SwapLoadScreen");
    }
}

fn remove_native(id: u32) {
    let child = lock(&WINDOWS).child(MAIN_WINDOW, id, false);
    if let Some(child) = child {
        super::management::remove_child(MAIN_WINDOW, child);
        lock(&WINDOWS).release_windows(vec![child]);
    }
}

pub(crate) fn destroy_scene() {
    remove_native(SCENE_WINDOW_ID);
}

pub(crate) fn remove_startup() {
    services().pending.remove_startup = true;
}

pub(crate) fn set_resolution(width: u32, height: u32, refresh: u32, fullscreen: bool) {
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        return;
    }
    #[cfg(native_stubs)]
    let before = crate::device_config::reported_mode();
    #[cfg(not(native_stubs))]
    let before = None;
    #[cfg(native_stubs)]
    crate::device_config::choose_mode(width, height, refresh, fullscreen);
    #[cfg(native_stubs)]
    let shown = crate::device_config::current_mode();
    #[cfg(not(native_stubs))]
    let shown = None;
    let mut services = services();
    services.request_resolution(width, height, refresh, fullscreen, shown);
    if let Some(request) = &mut services.request {
        request.before = before;
    }
}

pub(crate) fn display_changed(old: [u32; 4], new: [u32; 4]) {
    services().display_changed(old, new);
}

/// Frames without a mode change after which the window counts as settled.
/// The OS may keep the client short of the requested size, for example a
/// windowed mode at the monitor's full size.
const SETTLE_FRAMES: u32 = 8;

impl Services {
    /// Called once per window frame, so it also counts settling frames.
    fn take_control(&mut self) -> UiControlV1 {
        let control = std::mem::take(&mut self.control);
        if let Some(request) = &mut self.request {
            if control.width != 0 {
                request.applied = true;
                request.quiet = 0;
            } else if request.applied {
                request.quiet += 1;
                if request.quiet >= SETTLE_FRAMES {
                    let change = request.change;
                    self.request = None;
                    if let Some((from, latest)) = change {
                        self.report(from, latest);
                    }
                }
            }
        }
        control
    }

    fn request_resolution(
        &mut self,
        width: u32,
        height: u32,
        refresh: u32,
        fullscreen: bool,
        shown: Option<[u32; 4]>,
    ) {
        self.control = UiControlV1 {
            width,
            height,
            refresh,
            fullscreen: u32::from(fullscreen),
            ..self.control
        };
        let target = [width, height, u32::from(fullscreen)];
        // The window does not change, so no change would ever answer it.
        self.request = (shown.map(|[w, h, _, f]| [w, h, f]) != Some(target)).then_some(Request {
            target,
            before: None,
            change: None,
            applied: false,
            quiet: 0,
        });
    }

    /// Only the mode a script requested reaches the scripts: at once when
    /// the window reaches it, otherwise the mode it settles at. Replacing the
    /// offscreen frame by the live client and dragging the window border
    /// resize the layout through `oh_resize_ui_v1` and keep their size.
    fn display_changed(&mut self, old: [u32; 4], new: [u32; 4]) {
        let Some(request) = &mut self.request else {
            return;
        };
        let from = (request.change).map_or(request.before.unwrap_or(old), |(from, _)| from);
        request.change = Some((from, new));
        request.quiet = 0;
        if [new[0], new[1], new[3]] == request.target {
            self.request = None;
            self.report(from, new);
        }
    }

    fn report(&mut self, from: [u32; 4], new: [u32; 4]) {
        let first = self.pending.display.map_or(from, |(initial, _)| initial);
        self.pending.display = (first != new).then_some((first, new));
    }
}

pub(crate) fn quit() {
    services().control.quit = 1;
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_take_ui_control_v1() -> UiControlV1 {
    services().take_control()
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_ui_quit_requested_v1() -> u32 {
    services().control.quit
}

pub(crate) fn advance() {
    let pending = std::mem::take(&mut services().pending);
    if pending.remove_startup {
        remove_native(0x9594_7678);
    }
    if pending.swap {
        emit(7, 0, null(), 0);
    }
    if let Some(([w, h, r, f], [width, height, refresh, full])) = pending.display {
        let values = [w, h, r, f, width, height, refresh, full, width, height];
        emit(2, 0, values.as_ptr().cast(), values.len() as i32);
    }
    for handle in pending.shutdown {
        emit(3, handle, null(), 0);
    }
    super::image_services::process_captures();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_abi_does_not_use_managed_window_handles() {
        let _: crate::ui_frame::TakeUiControlV1 = oh_take_ui_control_v1;
        assert_eq!(
            std::mem::size_of::<UiControlV1>(),
            5 * std::mem::size_of::<u32>()
        );
    }

    #[test]
    fn window_resizes_without_a_script_request_do_not_offer_a_rollback() {
        let mut state = Services::default();
        // The offscreen mode is replaced by the live client on its first frame.
        state.display_changed([640, 360, 0, 0], [1280, 720, 60, 0]);
        state.display_changed([1280, 720, 60, 0], [1600, 900, 60, 0]);
        assert_eq!(state.pending.display, None);
    }

    #[test]
    fn requested_mode_reports_the_mode_shown_before_the_request() {
        let mut state = Services::default();
        state.request_resolution(1920, 1080, 60, false, None);
        assert_eq!([state.control.width, state.control.height], [1920, 1080]);
        // An intermediate window size is not the requested mode.
        state.display_changed([1280, 720, 60, 0], [1600, 900, 60, 0]);
        assert_eq!(state.pending.display, None);
        state.display_changed([1600, 900, 60, 0], [1920, 1080, 60, 0]);
        assert_eq!(
            state.pending.display,
            Some(([1280, 720, 60, 0], [1920, 1080, 60, 0]))
        );
        // The request is answered: a later drag is not offered for rollback.
        state.pending = Pending::default();
        state.display_changed([1920, 1080, 60, 0], [1700, 1000, 60, 0]);
        assert_eq!(state.pending.display, None);
    }

    #[test]
    fn rollback_restores_the_live_client_mode_not_the_offscreen_frame() {
        let mut state = Services::default();
        state.display_changed([640, 360, 0, 0], [1280, 720, 60, 0]);
        state.request_resolution(1920, 1080, 60, false, None);
        state.display_changed([1280, 720, 60, 0], [1920, 1080, 60, 0]);
        let (old, _) = state.pending.display.take().unwrap();
        assert_eq!(old, [1280, 720, 60, 0]);
        // The unconfirmed dialog asks for the old mode again.
        state.request_resolution(old[0], old[1], old[2], old[3] != 0, None);
        state.display_changed([1920, 1080, 60, 0], [1280, 720, 60, 0]);
        assert_eq!(
            state.pending.display,
            Some(([1920, 1080, 60, 0], [1280, 720, 60, 0]))
        );
    }

    /// Lets the window take the request and then draw `frames` more frames.
    fn settle(state: &mut Services, frames: u32) {
        for _ in 0..=frames {
            state.take_control();
        }
    }

    #[test]
    fn window_short_of_the_request_reports_its_settled_client_mode() {
        let mut state = Services::default();
        state.request_resolution(1920, 1080, 60, false, Some([1280, 720, 60, 0]));
        state.take_control();
        // The title bar and frame keep the client below the monitor height.
        state.display_changed([1280, 720, 60, 0], [1920, 1049, 60, 0]);
        for _ in 1..SETTLE_FRAMES {
            state.take_control();
        }
        assert_eq!(state.pending.display, None);
        state.take_control();
        assert_eq!(
            state.pending.display,
            Some(([1280, 720, 60, 0], [1920, 1049, 60, 0]))
        );
        assert!(state.request.is_none());
    }

    #[test]
    fn request_for_the_shown_mode_is_not_armed() {
        let mut state = Services::default();
        state.request_resolution(1280, 720, 60, false, Some([1280, 720, 60, 0]));
        assert_eq!([state.control.width, state.control.height], [1280, 720]);
        assert!(state.request.is_none());
    }

    #[test]
    fn request_without_any_window_change_is_dropped_after_settling() {
        let mut state = Services::default();
        state.request_resolution(1920, 1080, 60, false, Some([1280, 720, 60, 0]));
        settle(&mut state, SETTLE_FRAMES);
        assert!(state.request.is_none());
        // A later drag to the once requested size is not a requested change.
        state.display_changed([1280, 720, 60, 0], [1920, 1080, 60, 0]);
        assert_eq!(state.pending.display, None);
    }

    #[test]
    fn a_rollback_returns_to_the_size_that_was_asked_for() {
        let mut state = Services::default();
        let client = [1904, 1001, 60, 0];
        state.request_resolution(1280, 800, 60, false, Some(client));
        state.request.as_mut().unwrap().before = Some([1920, 1080, 60, 0]);
        state.take_control();
        state.display_changed(client, [1280, 800, 60, 0]);
        let change = ([1920, 1080, 60, 0], [1280, 800, 60, 0]);
        assert_eq!(state.pending.display, Some(change));
    }

    #[test]
    fn a_request_outlives_the_time_the_window_only_asks_for_the_exit() {
        // The real exports and the state they share.
        #[cfg(native_stubs)]
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        set_resolution(1920, 1080, 60, false);
        for _ in 0..SETTLE_FRAMES * 4 {
            assert_eq!(oh_ui_quit_requested_v1(), 0);
        }
        quit();
        assert_eq!(oh_ui_quit_requested_v1(), 1);
        let control = oh_take_ui_control_v1();
        assert_eq!(
            [control.quit, control.width, control.height],
            [1, 1920, 1080]
        );
        assert_eq!(oh_ui_quit_requested_v1(), 0);
        // The scripts still learn that the window has changed its mode.
        display_changed([1280, 720, 60, 0], [1920, 1080, 60, 0]);
        let display = std::mem::take(&mut services().pending).display;
        assert_eq!(display, Some(([1280, 720, 60, 0], [1920, 1080, 60, 0])));
    }

    #[test]
    fn a_script_fault_in_a_service_callback_is_no_unsupported_call() {
        assert_eq!(
            [1, 0, -1, crate::callback::SCRIPT_FAULT].map(delivery_stop),
            [None, None, Some("UIManager_SetUICallbacksImpl"), None]
        );
    }
}
