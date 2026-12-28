//! Built-in button procedure, reached only after unhandled script messages.
use super::*;

const BUTTON_GROUP: u32 = 0xeec1_d005;
/// The type of a button that a click selects and never clears.
const RADIO: u32 = 3;
const SELECTED: u32 = 4;

impl Router<'_> {
    pub(super) fn is_button(&self, handle: u32) -> bool {
        lock(self.windows)
            .windows
            .get(&handle)
            .is_some_and(|w| w.attached && family(w) == Family::Button)
    }

    fn state(&self, handle: u32) -> Option<u32> {
        lock(self.windows)
            .windows
            .get(&handle)
            .filter(|w| w.attached)?
            .state_word()
    }

    pub(super) fn change(&self, handle: u32, bit: u32, on: bool) {
        let Some(state) = self.state(handle) else {
            return;
        };
        let new = if on { state | bit } else { state & !bit };
        if new != state {
            set_uint32_with(
                self.windows,
                &|e| {
                    self.script(e);
                },
                handle,
                BUTTON_STATE_PROPERTY,
                new,
            );
        }
    }

    fn command(&self, handle: u32, click: bool) {
        let event = {
            let r = lock(self.windows);
            let Some(w) = r.windows.get(&handle).filter(|w| w.attached) else {
                return;
            };
            let command = w.word_or(COMMAND, 0);
            let checked = matches!(w.word_or(BUTTON_TYPE, 1), 2 | 3);
            let selected = i32::from(w.state_word().unwrap_or(0) & 4 != 0);
            let id = if click && command == 0 { w.id } else { command };
            UiEvent {
                window: handle,
                source: handle,
                destination: w.parent.unwrap_or(0),
                kind: if click {
                    CLICK
                } else if checked {
                    23
                } else {
                    22
                },
                argument: id as i32,
                second: if click { command as i32 } else { 0 },
                third: if click || checked { selected } else { 0 },
                area: [0.; 4],
            }
        };
        command(self.windows, self.callback, event);
    }

    fn click(&self, handle: u32) {
        let kind = {
            let r = lock(self.windows);
            let Some(w) = r
                .windows
                .get(&handle)
                .filter(|w| w.attached && w.flags & 2 != 0)
            else {
                return;
            };
            w.word_or(BUTTON_TYPE, 1)
        };
        match kind {
            2 => self.change(handle, 4, self.state(handle).unwrap_or(0) & 4 == 0),
            3 => self.change(handle, 4, true),
            _ => {}
        }
        self.command(handle, true);
        self.command(handle, false);
    }

    pub(super) fn button(&self, handle: u32, kind: u32) -> bool {
        if !matches!(kind, DOWN | UP) || !self.is_button(handle) {
            return false;
        }
        let down = kind == DOWN;
        if down {
            self.capture(MOUSE, Some(handle), false);
        } else {
            self.release(MOUSE, handle);
        }
        // Releasing capture applies deferred hover first. A focus loss can
        // therefore clear the depressed state before this button checks it.
        let Some(state) = self.state(handle) else {
            return true;
        };
        if (down && state & 10 == 8) || (!down && state & 2 != 0) {
            self.change(handle, 2, down);
            let trigger = lock(self.windows)
                .windows
                .get(&handle)
                .map(|w| w.word_or(BUTTON_FLAGS, 0) & 1 != 0);
            if trigger == Some(down) {
                self.click(handle);
            }
        }
        true
    }
}

/// The tick of every button that changed since its last one. A selected radio
/// button then clears the others of its group: the buttons with the same
/// parent and the same group number. Group zero is no group, and only the
/// button that clears has to be a radio button.
pub(in crate::windows) fn settle(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent)) {
    let mut changed: Vec<_> = lock(windows)
        .windows
        .iter()
        .filter(|(_, w)| w.loaded_state && w.attached && family(w) == Family::Button)
        .map(|(&handle, w)| (w.tick_slot, handle))
        .collect();
    changed.sort_unstable();
    for (_, handle) in changed {
        if let Some(window) = lock(windows).windows.get_mut(&handle) {
            window.loaded_state = false;
        }
        grid::change_flag(windows, events, handle, BUTTON_STATE_FLAG, false);
        let others = others_of_group(&lock(windows), handle);
        for other in others {
            let state = lock(windows)
                .windows
                .get(&other)
                .and_then(Window::state_word);
            if let Some(state) = state {
                let state = state & !SELECTED;
                set_uint32_with(windows, events, other, BUTTON_STATE_PROPERTY, state);
            }
        }
    }
}

/// The buttons that a selected radio button clears.
fn others_of_group(registry: &WindowRegistry, handle: u32) -> Vec<u32> {
    let radio = registry.windows.get(&handle).filter(|w| {
        w.word_or(BUTTON_TYPE, 1) == RADIO && w.state_word().unwrap_or(0) & SELECTED != 0
    });
    let group = radio.map_or(0, |w| w.word_or(BUTTON_GROUP, 0));
    let parent = radio
        .filter(|_| group != 0)
        .and_then(|w| registry.windows.get(&w.parent?));
    let children = parent.map_or(&[][..], |w| &w.children);
    let in_group = |other: &u32| {
        *other != handle
            && registry
                .windows
                .get(other)
                .is_some_and(|w| family(w) == Family::Button && w.word_or(BUTTON_GROUP, 0) == group)
    };
    children.iter().copied().filter(in_group).collect()
}
