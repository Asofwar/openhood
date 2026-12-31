//! Window-manager mouse messages. Only the simulation thread may call a script.
use super::*;
use crate::ui_frame::{LivePointerV1, UiMouseV1};
use std::time::Instant;

mod button;
mod combo_box;
mod focus;
mod grid_control;
mod hit;
mod pick_wait;
mod scroll;
mod slider;
#[cfg(test)]
mod tests;
mod text_field;
mod trigger_dispatch;

pub(super) use button::settle as settle_buttons;
pub(crate) use focus::{get_capture, get_focus, release_capture, set_capture, set_focus};
pub(super) use hit::window_at;
pub(super) use slider::Parts as SliderParts;

pub(super) fn close_hidden_combo() {
    router().close_hidden_combo();
}

const MOUSE: usize = 1;
const DOWN: u32 = UiMouseV1::DOWN;
const UP: u32 = UiMouseV1::UP;
const MOVE: u32 = UiMouseV1::MOVE;
const FOCUS: u32 = 10;
const CAPTURE: u32 = 11;
const HIT: u32 = 19;
const ACQUIRED: u32 = 26;
const LOST: u32 = 27;
const CLICK: u32 = 0x2872_59f6;
const BUTTON_FLAGS: u32 = 0xeec1_d002;
const BUTTON_TYPE: u32 = 0xeec1_d003;
const COMMAND: u32 = 0xeec1_b002;
const PROPAGATE: u32 = 0x4000;

#[derive(Clone, Copy, Default)]
struct Slot {
    focus: Option<u32>,
    pending: Option<u32>,
    capture: Option<u32>,
    buttons_only: bool,
}

#[derive(Default)]
pub(super) struct Input {
    slots: [Slot; 10],
    queue: Vec<Packet>,
    trigger_capture: Option<u32>,
    scroll_press: Option<scroll::Press>,
    popup: Option<Box<combo_box::Popup>>,
    pub(super) edits: BTreeMap<u32, text_edit::History>,
    pub(super) pointers: BTreeMap<u32, text_edit::mouse::Pointer>,
    /// When the keyboard reached its window, which starts a caret's blinking.
    pub(super) caret_since: Option<std::time::Instant>,
    pick_wait: Option<pick_wait::PickWait>,
}

enum Packet {
    Mouse(UiMouseV1),
    Key {
        code: i32,
        modifiers: i32,
        pressed: bool,
        repeat: bool,
    },
    Text {
        text: String,
        paste: bool,
    },
}

impl Input {
    #[cfg(test)]
    pub(super) fn focus_fixture(&mut self, handle: u32) {
        self.slots[0].focus = Some(handle);
    }

    pub(super) fn focused(&self, context: usize) -> Option<u32> {
        self.slots.get(context)?.focus
    }

    pub(super) fn cursor_owner(&self, under_pointer: u32) -> u32 {
        let mouse = self.slots[MOUSE];
        mouse
            .capture
            .filter(|_| !mouse.buttons_only)
            .unwrap_or(under_pointer)
    }

    pub(super) fn forget(&mut self, handle: u32) {
        self.cancel_scroll(handle);
        self.edits.remove(&handle);
        self.pointers.remove(&handle);
        if self.trigger_capture == Some(handle) {
            self.trigger_capture = None;
        }
        for slot in &mut self.slots {
            if slot.capture == Some(handle) {
                slot.capture = None;
                slot.buttons_only = false;
            }
            if slot.focus == Some(handle) {
                slot.focus = None;
            }
            if slot.pending == Some(handle) {
                slot.pending = None;
            }
        }
    }
}

struct Router<'a> {
    windows: &'a Mutex<WindowRegistry>,
    callback: &'a dyn Fn(UiEvent) -> i32,
}

fn router() -> Router<'static> {
    Router {
        windows: &WINDOWS,
        callback: &script_reply,
    }
}

/// The source's own procedures receive a control command first. Unhandled
/// messages continue at the parent, keeping the original destination.
pub(super) fn command(
    windows: &Mutex<WindowRegistry>,
    callback: &dyn Fn(UiEvent) -> i32,
    mut event: UiEvent,
) {
    let router = Router { windows, callback };
    loop {
        if event.kind == scroll_window::CHANGED
            && scroll_window::command(
                windows,
                &|event| {
                    callback(event);
                },
                event,
            )
        {
            return;
        }
        if router.handled(event) || text_edit::scroll::command(&mut lock(windows), event) {
            return;
        }
        let parent = lock(windows)
            .windows
            .get(&event.window)
            .and_then(|w| w.parent);
        let Some(parent) = parent else { return };
        event.window = parent;
    }
}

impl Router<'_> {
    /// The managed callback can release, detach or replace its target.
    fn script(&self, event: UiEvent) -> Option<i32> {
        if !lock(self.windows).registered(event.window, event.kind) {
            return None;
        }
        Some((self.callback)(event))
    }

    fn handled(&self, event: UiEvent) -> bool {
        self.script(event).is_some_and(|result| result & 1 != 0)
    }

    fn point(&self, position: [f32; 2]) -> Option<([f32; 2], [f32; 2])> {
        let [_, _, width, height] = hud::display_area(&lock(self.windows))?;
        Some(([position[0] * width, position[1] * height], [width, height]))
    }

    fn pointer(&self, input: UiMouseV1) {
        if input.kind == UiMouseV1::CANCEL {
            self.close_combo(None);
            self.focus(MOUSE, None);
            self.capture(MOUSE, None, false);
            let mut r = lock(self.windows);
            r.triggers.cancel(true);
            r.input.trigger_capture = None;
            r.cursor.clear_pointer();
            r.pointer_window(0);
            return;
        }
        let Some((point, root_size)) = self.point(input.position) else {
            return;
        };
        let inside = input.position.iter().all(|n| (0.0..1.0).contains(n));
        let hit = inside.then(|| self.hit(point)).flatten();
        let hit = lock(self.windows).modal_target(hit);
        {
            let mut r = lock(self.windows);
            let handle = hit.unwrap_or(0);
            let scene = u32::from(
                r.windows
                    .get(&handle)
                    .is_some_and(|w| w.custom == SCENE_CUSTOM_CONTROL),
            );
            r.cursor.pointer = inside.then_some(LivePointerV1 {
                handle,
                position: point,
                root_size,
                scene,
            });
            r.cursor.recenter();
        }
        if self.combo_pointer(input, point, hit) {
            return;
        }
        self.focus(MOUSE, hit);
        let slot = self.slot(MOUSE);
        let target = match slot.capture {
            Some(handle) if !slot.buttons_only || matches!(input.kind, DOWN | UP) => handle,
            _ => match slot.focus {
                Some(handle) => handle,
                None => return,
            },
        };
        // The scene is also a registered window. Its handlers own capture and
        // read the most recently displayed pick independently of this event.
        if slot.capture.is_none() && input.kind == DOWN {
            {
                let mut r = lock(self.windows);
                if r.windows.get(&target).is_some_and(|w| w.flags & 4 != 0) {
                    r.move_draw_order(target, true);
                }
            }
            self.focus(0, Some(target));
        }
        let mut window = target;
        loop {
            let Some((_, [x, y])) = lock(self.windows).screen_to_window(window, point) else {
                return;
            };
            let event = UiEvent {
                window,
                kind: input.kind,
                source: 0,
                destination: target,
                argument: input.key,
                second: input.key,
                third: input.modifiers,
                area: [x, y, 0., 0.],
            };
            if input.kind == UP && lock(self.windows).debug_names.is_label(window) {
                grid::change_flag(
                    self.windows,
                    &|e| {
                        self.script(e);
                    },
                    window,
                    1,
                    false,
                );
            }
            if self.trigger_pointer(window, event)
                || self.handled(event)
                || self.scroll_control(event)
                || self.grid_control(event)
                || self.slider_control(event)
                || self.text_field(event)
                || self.button(window, input.kind)
                || self.combo_control(event)
            {
                return;
            }
            let r = lock(self.windows);
            let Some(parent) = r
                .windows
                .get(&window)
                .filter(|w| w.flags & PROPAGATE != 0)
                .and_then(|w| w.parent)
            else {
                return;
            };
            window = parent;
        }
    }
}

/// The viewport can run on a different thread from Mono. Admission never
/// invokes managed code or waits for the next frame.
#[no_mangle]
#[allow(unsafe_code)]
pub extern "C" fn oh_queue_ui_mouse_v1(input: UiMouseV1) -> i32 {
    queue_with(&WINDOWS, input)
}

fn queue_with(windows: &Mutex<WindowRegistry>, input: UiMouseV1) -> i32 {
    if !input.position.iter().all(|v| v.is_finite())
        || !match input.kind {
            DOWN | UP => (1000..=1004).contains(&input.key),
            MOVE | UiMouseV1::CANCEL => input.key == 0,
            UiMouseV1::WHEEL => input.key != 0 && i16::try_from(input.key).is_ok(),
            _ => false,
        }
    {
        return 0;
    }
    // A drag of a build or buy tool must not turn the manual camera.
    let tool = input.kind == DOWN && input.key == 1000 && crate::user_tools::has_tool();
    let mut r = lock(windows);
    let owned = tool
        || match input.kind {
            DOWN => r.hud_press(input.position),
            UiMouseV1::WHEEL => r.hud_wheel(input.position),
            _ => false,
        };
    r.input.queue.push(Packet::Mouse(input));
    1 + i32::from(owned)
}

impl WindowRegistry {
    /// An immediate, geometric hint for the manual camera. Script hit tests
    /// and all event dispatch stay on the managed frame thread.
    fn hud_press(&self, position: [f32; 2]) -> bool {
        self.hud_target(position).is_some()
    }

    /// The window of the HUD that gets a press or a notch, the scene excluded.
    fn hud_target(&self, position: [f32; 2]) -> Option<u32> {
        let target = self.input.slots[MOUSE].capture.or_else(|| {
            let [_, _, w, h] = hud::display_area(self)?;
            self.modal_target(hud::window_at(self, [position[0] * w, position[1] * h]))
        });
        target.filter(|handle| {
            *handle != MAIN_WINDOW
                && self
                    .windows
                    .get(handle)
                    .is_some_and(|w| w.custom != SCENE_CUSTOM_CONTROL)
        })
    }

    /// The camera listens at the main window. A notch gets there from a window
    /// of the HUD only when every window on the way lets it through and none
    /// can use it. A handler may refuse the notch, but only the script knows.
    fn hud_wheel(&self, position: [f32; 2]) -> bool {
        let Some(mut handle) = self.hud_target(position) else {
            return false;
        };
        if self.input.slots[MOUSE].capture.is_some() || !self.modals.is_empty() {
            return true;
        }
        while handle != MAIN_WINDOW {
            let parent = self
                .windows
                .get(&handle)
                .filter(|w| {
                    w.flags & PROPAGATE != 0
                        && !w.events.contains(&UiMouseV1::WHEEL)
                        && matches!(family(w), Family::Window | Family::Button | Family::Text)
                })
                .and_then(|w| w.parent);
            let Some(parent) = parent else { return true };
            handle = parent;
        }
        false
    }
}

pub(super) fn process() {
    let queue = std::mem::take(&mut lock(&WINDOWS).input.queue);
    let router = router();
    let now = Instant::now();
    let mut waiting = router.drain(queue, &crate::user_tools::has_tool, now);
    if !waiting.is_empty() {
        // The host may have queued more in the meantime.
        let queue = &mut lock(&WINDOWS).input.queue;
        waiting.append(queue);
        *queue = waiting;
    }
    router.held_arrow(now);
}

/// Called after the children detach but while the parent link still exists.
pub(super) fn detach(
    windows: &Mutex<WindowRegistry>,
    callback: &dyn Fn(UiEvent) -> i32,
    handle: u32,
) {
    let router = Router { windows, callback };
    router.detach_combo(handle);
    let slots = lock(windows).input.slots;
    for (context, slot) in slots.into_iter().enumerate() {
        if slot.capture == Some(handle) {
            router.release(context, handle);
        }
        if [slot.pending, slot.focus].contains(&Some(handle)) {
            router.return_focus(context, handle);
        }
    }
}
