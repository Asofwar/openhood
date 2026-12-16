//! UI trigger procedures for the main window and custom tool helper.
//! Mouse and key packets stay in arrival order on the script thread.
use super::*;

#[no_mangle]
#[allow(unsafe_code)]
pub extern "C" fn oh_queue_ui_key_v1(code: i32, modifiers: i32, pressed: u8) -> i32 {
    queue_key(&WINDOWS, code, modifiers, pressed)
}

fn queue_key(windows: &Mutex<WindowRegistry>, code: i32, modifiers: i32, pressed: u8) -> i32 {
    if !(0..=255).contains(&code) || pressed > 1 || code == 0 && pressed != 0 {
        return 0;
    }
    let mut r = lock(windows);
    let reserved = pressed == 1
        && (r.editing_text()
            || r.triggers
                .target(code, modifiers)
                .is_some_and(|owner| r.registered(owner, 24) || r.registered(owner, 25)));
    r.input.queue.push(Packet::Key {
        code,
        modifiers,
        pressed: pressed != 0,
    });
    1 + i32::from(reserved)
}

impl WindowRegistry {
    fn editing_text(&self) -> bool {
        let keys = self.input.slots[0];
        keys.capture
            .or(keys.focus)
            .and_then(|target| self.windows.get(&target))
            .is_some_and(|w| family(w) == Family::TextEdit)
    }
}

impl Router<'_> {
    pub(super) fn dispatch(&self, packet: Packet) {
        match packet {
            Packet::Mouse(mouse) => self.pointer(mouse),
            Packet::Key { code: 0, .. } => lock(self.windows).triggers.cancel(false),
            Packet::Key {
                code,
                modifiers,
                pressed,
            } => {
                let event = {
                    let mut r = lock(self.windows);
                    if pressed && r.editing_text() {
                        return;
                    }
                    r.triggers
                        .event(code, modifiers, pressed, if pressed { 1. } else { 0. })
                };
                if let Some(event) = event {
                    self.script(event);
                }
            }
        }
    }

    pub(super) fn trigger_pointer(&self, window: u32, input: UiEvent) -> bool {
        let (event, release) = {
            let mut r = lock(self.windows);
            if !r.windows.get(&window).is_some_and(|w| w.trigger_dispatch) {
                return false;
            }
            let (code, value) = match input.kind {
                DOWN => (input.argument, 1.),
                UP => (input.argument, 0.),
                MOVE => (1100, input.area[0]),
                UiMouseV1::WHEEL => (1101, input.argument as f32 / 120.),
                _ => return false,
            };
            let release = input.kind == UP && r.input.trigger_capture == Some(window);
            if release {
                r.input.trigger_capture = None;
            }
            let event = r.triggers.event(code, input.third, input.kind != UP, value);
            (event, release)
        };
        // Release only a capture acquired by this procedure. An existing
        // script capture belongs to that script, even on the same window.
        if release {
            self.release(MOUSE, window);
        }
        let Some(event) = event else { return false };
        self.script(event);
        if input.kind == DOWN && self.slot(MOUSE).capture != Some(window) {
            self.capture(MOUSE, Some(window), false);
            let mut r = lock(self.windows);
            if r.input.slots[MOUSE].capture == Some(window) {
                r.input.trigger_capture = Some(window);
                return true;
            }
        }
        input.kind != MOVE && input.kind != DOWN
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn helper_and_main_deliver_ordered_trigger_edges_and_respect_script_capture() {
        let mut r = WindowRegistry::new();
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 120., 80.]);
        r.windows
            .get_mut(&MAIN_WINDOW)
            .unwrap()
            .events
            .extend([24, 25]);
        let bindings = triggers::parse_test_map(
            b"mouse_button_left = 0x80\ncontrol a = 0x81\n?shift cont mouse_wheel = 0x82",
        );
        triggers::register(&mut r, MAIN_WINDOW, 0, 1, false, Some(bindings)).unwrap();
        let windows = Mutex::new(r);
        let helper = management::init_tool_with(&windows, &|_| {}).unwrap();
        let events = RefCell::new(Vec::new());
        let router = Router {
            windows: &windows,
            callback: &|e| {
                events
                    .borrow_mut()
                    .push((e.kind, e.argument, e.second, e.third, e.area[0]));
                0
            },
        };
        router.capture(MOUSE, Some(helper), false);
        let mouse = |kind, key| UiMouseV1 {
            kind,
            key,
            modifiers: 0,
            position: [0.5, 0.5],
        };
        assert_eq!(queue_key(&windows, 65, 2, 1), 2);
        queue_with(&windows, mouse(DOWN, 1000));
        queue_with(&windows, mouse(UiMouseV1::WHEEL, -60));
        assert_eq!(queue_key(&windows, 65, 0, 0), 1);
        queue_with(&windows, mouse(UP, 1000));
        let queue = std::mem::take(&mut lock(&windows).input.queue);
        for packet in queue {
            router.dispatch(packet);
        }
        assert_eq!(router.slot(MOUSE).capture, Some(helper));
        assert_eq!(
            events.take(),
            [
                (24, 0, 0x81, 65, 1.),
                (24, 1, 0x80, 1000, 1.),
                (24, 1, 0x82, 1101, -0.5),
                (25, 0, 0x81, 65, 0.),
                (25, 1, 0x80, 1000, 0.),
            ]
        );
        assert_eq!(queue_key(&windows, 0, 0, 1), 0);
        assert_eq!(queue_key(&windows, 256, 0, 1), 0);
    }
}
