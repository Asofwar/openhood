//! UI trigger procedures for the main window and custom tool helper.
//! Mouse and key packets stay in arrival order on the script thread.
use super::*;

#[no_mangle]
#[allow(unsafe_code)]
pub extern "C" fn oh_queue_ui_key_v1(code: i32, modifiers: i32, pressed: u8) -> i32 {
    queue_key(&WINDOWS, code, modifiers, pressed)
}

fn queue_key(windows: &Mutex<WindowRegistry>, code: i32, modifiers: i32, pressed: u8) -> i32 {
    if !(0..=255).contains(&code) || pressed > 2 || code == 0 && pressed != 0 {
        return 0;
    }
    let mut r = lock(windows);
    let reserved = pressed != 0 && r.editing_text().is_some()
        || pressed == 1
            && r.triggers.target(code, modifiers).is_some_and(|owner| {
                owner == triggers::TOOL || r.registered(owner, 24) || r.registered(owner, 25)
            });
    r.input.queue.push(Packet::Key {
        code,
        modifiers,
        pressed: pressed != 0,
        repeat: pressed == 2,
    });
    1 + i32::from(reserved)
}

/// # Safety
///
/// `text` must be valid for reads of `len` bytes until the call returns.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn oh_queue_ui_text_v1(text: *const u8, len: usize, paste: u8) -> i32 {
    if text.is_null() || len > isize::MAX as usize {
        return 0;
    }
    // SAFETY: the pointer is not null, the length fits, and the caller keeps
    // the bytes borrowed for this call.
    let bytes = unsafe { std::slice::from_raw_parts(text, len) };
    match std::str::from_utf8(bytes) {
        Ok(text) => queue_text(&WINDOWS, text, paste != 0),
        Err(_) => 0,
    }
}

fn queue_text(windows: &Mutex<WindowRegistry>, text: &str, paste: bool) -> i32 {
    let mut r = lock(windows);
    let editing = r.editing_text().is_some();
    r.input.queue.push(Packet::Text {
        text: text.to_owned(),
        paste,
    });
    1 + i32::from(editing)
}

impl WindowRegistry {
    /// The text field that has the keyboard.
    pub(super) fn editing_text(&self) -> Option<u32> {
        let keys = self.input.slots[0];
        keys.capture.or(keys.focus).filter(|target| {
            self.windows
                .get(target)
                .is_some_and(|w| family(w) == Family::TextEdit)
        })
    }
}

impl Router<'_> {
    /// Every character finds the field that has the keyboard by then.
    fn type_text(&self, text: &str, paste: bool) {
        let field = || lock(self.windows).editing_text();
        if paste {
            if let Some(field) = field() {
                text_edit::typing::paste(self.windows, &text_edit::send, field, text);
            }
            return;
        }
        for typed in text.chars() {
            let Some(field) = field() else { return };
            text_edit::typing::character(self.windows, &text_edit::send, field, typed);
        }
    }

    pub(super) fn dispatch(&self, packet: Packet) {
        match packet {
            Packet::Mouse(mouse) => self.pointer(mouse),
            Packet::Key { code: 0, .. } => lock(self.windows).triggers.cancel(false),
            Packet::Text { text, paste } => self.type_text(&text, paste),
            Packet::Key {
                code,
                modifiers,
                pressed,
                repeat,
            } => {
                let field = lock(self.windows).editing_text().filter(|_| pressed);
                if let Some(field) = field {
                    let kept = text_edit::typing::keeps_key(self.windows, field, code);
                    text_edit::typing::key(self.windows, &text_edit::send, field, code, modifiers);
                    if kept {
                        // The window system types a character with this key.
                        if code == 13 {
                            self.type_text("\n", false);
                        }
                        return;
                    }
                }
                if repeat {
                    return;
                }
                if pressed {
                    triggers::follow_tool(self.windows, crate::user_tools::input::key_map());
                }
                let event = {
                    let mut r = lock(self.windows);
                    r.triggers
                        .event(code, modifiers, pressed, if pressed { 1. } else { 0. })
                };
                match event {
                    Some(event) if event.window == triggers::TOOL => {
                        crate::user_tools::input::key(pressed, event.second as u32);
                    }
                    Some(event) => {
                        self.script(event);
                    }
                    None => {}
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

    /// The camera of the scripts has the same key, and gets it back.
    #[test]
    fn the_map_of_a_tool_takes_the_key_before_the_scripts() {
        use crate::user_tools;
        let _guard = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut r = WindowRegistry::new();
        let main = r.windows.get_mut(&MAIN_WINDOW).unwrap();
        main.events.extend([24, 25]);
        let map = |text: &[u8]| triggers::parse_test_map(text);
        let camera = map(b"?shift . = 0x2540007");
        triggers::register(&mut r, MAIN_WINDOW, 0, 0, false, Some(camera)).unwrap();
        let tool = map(b"?shift . = 0x2552003");
        r.triggers.add_tool_map("userToolActiveHandtool", tool);
        let windows = Mutex::new(r);
        let events = RefCell::new(Vec::new());
        let router = Router {
            windows: &windows,
            callback: &|e| {
                events.borrow_mut().push((e.kind, e.second));
                0
            },
        };
        let period = || {
            for pressed in [1, 0] {
                queue_key(&windows, 190, 0, pressed);
            }
            let queue = std::mem::take(&mut lock(&windows).input.queue);
            for packet in queue {
                router.dispatch(packet);
            }
            events.take()
        };
        user_tools::init_manager();
        user_tools::generic_with_product(29, 0, 0, 0, 0);
        let before = user_tools::input::turned();
        let with_tool = period();
        let after = user_tools::input::turned();
        user_tools::shutdown_manager();
        let without = period();
        assert_eq!((before, after), (Some(0), Some(7)));
        assert_eq!(with_tool, []);
        assert_eq!(without, [(24, 0x0254_0007), (25, 0x0254_0007)]);
    }

    /// The window's own camera turns with a drag that is nobody's.
    #[test]
    fn a_press_over_the_scene_belongs_to_the_tool_that_is_taken() {
        use crate::user_tools;
        let _guard = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let windows = Mutex::new(WindowRegistry::new());
        let press = |key| {
            let packet = UiMouseV1 {
                kind: DOWN,
                key,
                modifiers: 0,
                position: [0.5, 0.5],
            };
            queue_with(&windows, packet)
        };
        user_tools::shutdown_manager();
        let idle = [press(1000), press(1002)];
        user_tools::init_manager();
        user_tools::generic_with_product(29, 0, 0, 0, 0);
        let taken = [press(1000), press(1002)];
        user_tools::shutdown_manager();
        assert_eq!((idle, taken), ([1, 1], [2, 1]));
    }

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
        assert_eq!(queue_key(&windows, 65, 0, 3), 0);
        assert_eq!(queue_key(&windows, 0, 0, 1), 0);
        assert_eq!(queue_key(&windows, 256, 0, 1), 0);
    }

    /// Typed text goes to the field with the keyboard, not to the commands.
    #[test]
    fn a_text_field_with_the_keyboard_takes_keys_and_text() {
        let mut r = WindowRegistry::new();
        r.windows
            .get_mut(&MAIN_WINDOW)
            .unwrap()
            .events
            .extend([24, 25]);
        let bindings = triggers::parse_test_map(b"a = 0x81");
        triggers::register(&mut r, MAIN_WINDOW, 0, 1, false, Some(bindings)).unwrap();
        let field = r.add_native(0, 7, false).unwrap();
        let window = r.windows.get_mut(&field).unwrap();
        window.class = TEXT_EDIT_CLASS;
        window.attached = true;
        window.events.insert(22);
        let windows = Mutex::new(r);
        let commands = RefCell::new(Vec::new());
        let router = Router {
            windows: &windows,
            callback: &|event| {
                commands
                    .borrow_mut()
                    .push((event.window, event.kind, event.third));
                0
            },
        };
        let run = || {
            let queue = std::mem::take(&mut lock(&windows).input.queue);
            for packet in queue {
                router.dispatch(packet);
            }
        };
        // Without a field, text is nobody's and a repeated key is no command.
        assert_eq!(queue_text(&windows, "a", false), 1);
        assert_eq!(queue_key(&windows, 65, 0, 2), 1);
        run();
        assert_eq!(commands.take(), []);
        lock(&windows).input.focus_fixture(field);
        assert_eq!(queue_key(&windows, 65, 0, 1), 2);
        assert_eq!(queue_text(&windows, "ab", false), 2);
        assert_eq!(queue_key(&windows, 8, 0, 2), 2);
        assert_eq!(queue_text(&windows, "nn", true), 2);
        run();
        assert_eq!(commands.take(), []);
        let text = |windows| {
            let r = lock(windows);
            r.windows[&field]
                .string_field(CAPTION_PROPERTY)
                .map(str::to_owned)
        };
        assert_eq!(text(&windows).as_deref(), Some("ann"));
        // Giving the keyboard away accepts the text.
        router.focus(0, None);
        assert_eq!(commands.take(), [(field, 22, 3)]);
    }

    /// The map of the installed `OKCancelDialog` around a line of text.
    #[test]
    fn a_dialog_hears_enter_and_escape_through_its_line_of_text() {
        const RETURN_STATE: u32 = 0x0ff1_1730;
        let mut r = WindowRegistry::new();
        let dialog = r.add_native(0, 1, false).unwrap();
        r.windows.get_mut(&dialog).unwrap().events.extend([24, 25]);
        let map = b"enter = 0x10\nescape = 0x11\ntab = 0x12\nup = 0x13\na = 0x14\nleft = 0x15";
        let bindings = triggers::parse_test_map(map);
        triggers::register(&mut r, dialog, 0, 18, true, Some(bindings)).unwrap();
        let field = r.add_native(1, 2, false).unwrap();
        let window = r.windows.get_mut(&field).unwrap();
        window.class = TEXT_EDIT_CLASS;
        window.attached = true;
        r.input.focus_fixture(field);
        let windows = Mutex::new(r);
        let commands = RefCell::new(Vec::new());
        let router = Router {
            windows: &windows,
            callback: &|event| {
                commands.borrow_mut().push((event.kind, event.second));
                0
            },
        };
        let press = |code| {
            for pressed in [1, 2, 0] {
                queue_key(&windows, code, 0, pressed);
            }
            let queue = std::mem::take(&mut lock(&windows).input.queue);
            for packet in queue {
                router.dispatch(packet);
            }
            commands.take()
        };
        for (code, trigger) in [(13, 0x10), (27, 0x11), (9, 0x12), (38, 0x13)] {
            assert_eq!(press(code), [(24, trigger), (25, trigger)], "key {code}");
        }
        // The field keeps the keys of typing and of the caret.
        assert_eq!((press(65), press(37)), (vec![], vec![]));
        // A text of several lines keeps Enter as well.
        let state = PropertyValue::Unsigned(0x156);
        lock(&windows)
            .windows
            .get_mut(&field)
            .unwrap()
            .properties
            .insert(RETURN_STATE, state);
        assert_eq!(press(13), []);
    }
}
