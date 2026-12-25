//! Keyboard, mouse and eight controller slots are independent.
use super::*;

fn retained(context: u32, field: fn(Slot) -> Option<u32>) -> u32 {
    let mut r = lock(&WINDOWS);
    let handle = r.input.slots.get(context as usize).copied().and_then(field);
    r.retain_result(handle)
}

pub(crate) fn get_focus(context: u32) -> u32 {
    retained(context, |s| s.focus)
}

pub(crate) fn get_capture(context: u32) -> u32 {
    retained(context, |s| s.capture)
}

pub(crate) fn set_focus(context: u32, window: u32) {
    router().focus(context as usize, (window != 0).then_some(window));
}

pub(crate) fn set_capture(context: u32, window: u32, buttons_only: bool) {
    router().capture(context as usize, Some(window), buttons_only);
}

pub(crate) fn release_capture(context: u32, window: u32) {
    router().release(context as usize, window);
}

impl Router<'_> {
    pub(super) fn slot(&self, context: usize) -> Slot {
        lock(self.windows)
            .input
            .slots
            .get(context)
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn eligible(r: &WindowRegistry, context: usize, handle: u32) -> bool {
        let Some(w) = r.windows.get(&handle) else {
            return false;
        };
        let required = if context == MOUSE { 1 } else { 3 };
        if !w.attached || w.flags & required != required {
            return false;
        }
        let mut parent = w.parent;
        while let Some(h) = parent {
            let Some(ancestor) = r.windows.get(&h) else {
                return false;
            };
            if ancestor.flags & required == 0 {
                return false;
            }
            parent = ancestor.parent;
        }
        true
    }

    fn notify_focus(&self, context: usize, window: u32, new: Option<u32>, gained: bool) {
        let event = UiEvent {
            source: new.unwrap_or(0),
            ..window_event(window, FOCUS, context as i32)
        };
        let handled = self.handled(event);
        if !handled && context == MOUSE {
            self.combo_focus(window, gained);
            if !gained {
                self.leave_grid(window);
                self.slider_leave(window);
            }
        }
        if !handled && self.is_button(window) {
            if context == MOUSE {
                self.change(window, 8, gained);
                self.change(
                    window,
                    2,
                    gained && self.slot(MOUSE).capture == Some(window),
                );
            } else {
                self.change(window, 16, gained);
                if !gained {
                    self.change(window, 2, false);
                }
            }
        }
        if !lock(self.windows)
            .windows
            .get(&window)
            .is_some_and(|w| w.attached)
        {
            return;
        }
        let mut notification =
            window_event(window, if gained { ACQUIRED } else { LOST }, context as i32);
        loop {
            {
                let mut r = lock(self.windows);
                if r.windows
                    .get(&notification.window)
                    .is_some_and(|w| w.layouts.contains(&LayoutProc::Hook { keys: true }))
                {
                    r.triggers.focus(notification.window, gained);
                }
            }
            if self.handled(notification) {
                return;
            }
            if context == 0 && notification.window == window {
                if gained {
                    lock(self.windows).input.caret_since = Some(std::time::Instant::now());
                } else {
                    let accept = text_edit::typing::accepted(&lock(self.windows), window);
                    if let Some(event) = accept {
                        self.script(event);
                    }
                }
            }
            let parent = lock(self.windows)
                .windows
                .get(&notification.window)
                .and_then(|w| w.parent);
            let Some(parent) = parent else {
                return;
            };
            notification.window = parent;
        }
    }

    pub(super) fn focus(&self, context: usize, new: Option<u32>) {
        let old = {
            let mut r = lock(self.windows);
            if new.is_some_and(|h| !Self::eligible(&r, context, h)) {
                return;
            }
            let Some(slot) = r.input.slots.get_mut(context) else {
                return;
            };
            if slot.capture.is_some() && !slot.buttons_only {
                slot.pending = new;
                return;
            }
            if slot.focus == new {
                return;
            }
            let old = slot.focus;
            slot.focus = new;
            slot.pending = new;
            old
        };
        if let Some(h) = old {
            self.notify_focus(context, h, new, false);
        }
        if self.slot(context).focus != new {
            return;
        }
        if context == MOUSE {
            lock(self.windows).pointer_window(new.unwrap_or(0));
        }
        if let Some(h) = new {
            self.notify_focus(context, h, new, true);
        }
    }

    pub(super) fn capture(&self, context: usize, new: Option<u32>, buttons_only: bool) {
        let old = {
            let mut r = lock(self.windows);
            if new.is_some_and(|h| !r.windows.contains_key(&h)) {
                return;
            }
            let Some(slot) = r.input.slots.get_mut(context) else {
                return;
            };
            if slot.capture == new {
                return;
            }
            slot.buttons_only = false;
            slot.capture.take()
        };
        let notify = |handle| {
            self.script(UiEvent {
                source: new.unwrap_or(0),
                ..window_event(handle, CAPTURE, context as i32)
            });
        };
        if let Some(h) = old {
            if context == MOUSE {
                let mut r = lock(self.windows);
                r.input.cancel_scroll(h);
                if r.input.trigger_capture == Some(h) {
                    r.input.trigger_capture = None;
                    r.triggers.cancel(true);
                }
            }
            notify(h);
            if self.slot(context).capture.is_some() {
                return;
            }
        }
        let Some(h) = new else {
            self.focus(context, self.slot(context).pending);
            return;
        };
        let buttons_only = buttons_only && context == MOUSE;
        if !buttons_only {
            self.focus(context, new);
        }
        {
            let mut r = lock(self.windows);
            if !r.windows.contains_key(&h) {
                return;
            }
            let slot = &mut r.input.slots[context];
            if slot.capture.is_some() || (!buttons_only && slot.focus != new) {
                return;
            }
            slot.capture = new;
            slot.buttons_only = buttons_only;
        }
        notify(h);
    }

    pub(super) fn release(&self, context: usize, window: u32) {
        if self.slot(context).capture == Some(window) {
            self.capture(context, None, false);
        }
    }

    pub(super) fn return_focus(&self, context: usize, handle: u32) {
        let parent = {
            let r = lock(self.windows);
            let slot = r.input.slots[context];
            if slot.focus != Some(handle) && slot.pending != Some(handle) {
                return;
            }
            let mut parent = r.windows.get(&handle).and_then(|w| w.parent);
            while let Some(h) = parent {
                if Self::eligible(&r, context, h) {
                    break;
                }
                parent = r.windows.get(&h).and_then(|w| w.parent);
            }
            parent
        };
        self.focus(context, parent);
    }
}
