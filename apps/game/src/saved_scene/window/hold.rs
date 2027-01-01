//! Keeps the mouse on the monitor of a full screen, as the original does.
use eframe::egui;

/// The hold of a window on the mouse. It ends with the window, also after a
/// panic.
#[derive(Default)]
pub(super) struct Hold {
    /// Takes the mouse or frees it.
    pub(super) clip: Option<Box<dyn Fn(bool)>>,
    on: bool,
}

impl Hold {
    pub(super) fn set(&mut self, on: bool) {
        let was = std::mem::replace(&mut self.on, on);
        // winit frees the mouse when it hides the cursor, so a hold is renewed.
        if let Some(clip) = self.clip.as_ref().filter(|_| on || was) {
            clip(on);
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// Whether the window fills the screen and the player uses it.
pub(super) fn in_use(window: &egui::ViewportInfo) -> bool {
    window.fullscreen == Some(true)
        && window.focused == Some(true)
        && window.minimized != Some(true)
}

/// Holds the mouse on the monitor of `window`. egui's own
/// `CursorGrab::Confined` does not serve: winit pins a hidden cursor to the
/// middle of the window, and the game paints its own.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn on_monitor_of(window: std::sync::Arc<winit::window::Window>) -> Box<dyn Fn(bool)> {
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::WindowsAndMessaging::{ClipCursor, GetClipCursor},
    };

    let current = || {
        let mut rect = RECT::default();
        // SAFETY: `rect` is valid for the write.
        let known = unsafe { GetClipCursor(&mut rect) } != 0;
        known.then_some([rect.left, rect.top, rect.right, rect.bottom])
    };
    let held = std::cell::Cell::new(None);
    Box::new(move |on| {
        if !on {
            // Another program may hold the mouse by now.
            if held.take().is_some_and(|rect| current() == Some(rect)) {
                // SAFETY: a null rectangle frees the mouse.
                unsafe { ClipCursor(std::ptr::null()) };
            }
            return;
        }
        let Some(monitor) = window.current_monitor() else {
            return;
        };
        let (at, size) = (monitor.position(), monitor.size().cast::<i32>());
        let [left, top, right, bottom] = [at.x, at.y, at.x + size.width, at.y + size.height];
        // Each call reports a mouse move, so only a lost hold is renewed.
        if current() != Some([left, top, right, bottom]) {
            let rect = RECT {
                left,
                top,
                right,
                bottom,
            };
            // SAFETY: `rect` outlives the call.
            unsafe { ClipCursor(&rect) };
        }
        held.set(Some([left, top, right, bottom]));
    })
}
