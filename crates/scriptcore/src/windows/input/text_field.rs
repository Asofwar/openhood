//! The built-in mouse procedure of a `TextEdit`, reached only after unhandled
//! script messages.
use super::*;

impl Router<'_> {
    pub(super) fn text_field(&self, event: UiEvent) -> bool {
        let handle = event.window;
        let mut registry = lock(self.windows);
        let field = registry
            .windows
            .get(&handle)
            .is_some_and(|w| w.attached && family(w) == Family::TextEdit);
        let captured = registry.input.slots[MOUSE].capture == Some(handle);
        if field && event.kind == UiMouseV1::WHEEL && !captured {
            // The windows around the field hear the wheel too.
            text_edit::scroll::wheel(&mut registry, handle, event.argument);
        }
        if !field || !matches!(event.kind, DOWN | MOVE | UP) {
            return false;
        }
        let point = [event.area[0], event.area[1]];
        match event.kind {
            DOWN => {
                let extend = event.third & 1 != 0;
                let now = Instant::now();
                let drags = text_edit::mouse::press(&mut registry, handle, point, extend, now);
                drop(registry);
                if drags {
                    self.capture(MOUSE, Some(handle), false);
                }
            }
            UP if captured => {
                drop(registry);
                self.release(MOUSE, handle);
            }
            MOVE if captured => text_edit::mouse::drag(&mut registry, handle, point),
            _ => {}
        }
        true
    }
}

/// Lends the selected text of the field that has the keyboard and, for a cut,
/// takes it out of the field. Returns its length in UTF-8, or zero without
/// one. Nothing is written or cut when it is longer than `len`.
///
/// # Safety
///
/// `out` must be null or valid for writes of `len` bytes.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn oh_ui_copy_text_v1(cut: u8, out: *mut u8, len: usize) -> usize {
    let Some(text) = copy(&WINDOWS, cut != 0, len) else {
        return 0;
    };
    if !out.is_null() && text.len() <= len {
        // SAFETY: the text fits into the bytes that the caller lends.
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out, text.len()) };
    }
    text.len()
}

fn copy(windows: &Mutex<WindowRegistry>, cut: bool, room: usize) -> Option<String> {
    let mut registry = lock(windows);
    let field = registry.editing_text()?;
    // A drag has not chosen its text yet.
    if registry.input.slots[MOUSE].capture == Some(field) {
        return None;
    }
    let text = registry.selected_text(field)?;
    if cut && text.len() <= room {
        registry.input.queue.push(Packet::Key {
            code: 88,
            modifiers: 2,
            pressed: true,
            repeat: false,
        });
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field() -> (Mutex<WindowRegistry>, u32) {
        let mut r = WindowRegistry::new();
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 100., 100.]);
        let (handle, _) = r.create(TEXT_EDIT_CLASS).unwrap();
        r.insert_child(MAIN_WINDOW, handle).unwrap();
        let window = r.windows.get_mut(&handle).unwrap();
        window.attached = true;
        window.actual = Some([0., 0., 100., 100.]);
        let text = PropertyValue::Text("Bella Goth".to_owned());
        window.properties.insert(CAPTION_PROPERTY, text);
        (Mutex::new(r), handle)
    }

    #[test]
    fn a_press_captures_the_mouse_until_its_release() {
        let (windows, handle) = field();
        let places: Vec<_> = (0..=10)
            .map(|at| crate::ui_frame::UiEditPlaceV1 {
                left: at as f32 * 10.,
                top: 0.,
                bottom: 12.,
            })
            .collect();
        lock(&windows)
            .input
            .pointers
            .insert(handle, text_edit::mouse::Pointer::drawn(places));
        let router = Router {
            windows: &windows,
            callback: &|_| 0,
        };
        let send = |kind, x: f32| {
            router.pointer(UiMouseV1 {
                kind,
                position: [x, 0.5],
                key: if kind == MOVE { 0 } else { 1000 },
                modifiers: 0,
            });
        };
        send(DOWN, 0.6);
        assert_eq!(router.slot(MOUSE).capture, Some(handle));
        assert_eq!(copy(&windows, false, 64), None);
        send(MOVE, 0.99);
        send(UP, 0.99);
        assert_eq!(router.slot(MOUSE).capture, None);
        assert_eq!(copy(&windows, false, 64).as_deref(), Some("Goth"));
        assert_eq!(copy(&windows, true, 2).as_deref(), Some("Goth"));
        assert!(lock(&windows).input.queue.is_empty());
        assert_eq!(copy(&windows, true, 4).as_deref(), Some("Goth"));
        let packets = std::mem::take(&mut lock(&windows).input.queue);
        for packet in packets {
            router.dispatch(packet);
        }
        let r = lock(&windows);
        let left = r.windows[&handle].string_field(CAPTION_PROPERTY);
        assert_eq!(left, Some("Bella "));
    }
}
