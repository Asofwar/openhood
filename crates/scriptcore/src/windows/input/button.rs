//! Built-in button procedure, reached only after unhandled script messages.
use super::*;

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
        let mut event = {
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
        // The source's own procedures receive the command first. Unhandled
        // messages continue at the parent, keeping the original destination.
        loop {
            if self.handled(event) {
                return;
            }
            let parent = lock(self.windows)
                .windows
                .get(&event.window)
                .and_then(|w| w.parent);
            let Some(parent) = parent else {
                return;
            };
            event.window = parent;
        }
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
