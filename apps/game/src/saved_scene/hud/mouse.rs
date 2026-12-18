//! Forward real input edges in arrival order before the managed frame.
use super::{egui, ensure, Layer, Rect, Result};
use egui::{Event, PointerButton};
use oh_scriptcore::ui_frame::UiMouseV1;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct State {
    held: i32,
    hud_buttons: u32,
    modifiers: egui::Modifiers,
    position: Option<egui::Pos2>,
    claimed: Vec<egui::Key>,
}

/// winit reports the signed high word of WM_MOUSEWHEEL divided by WHEEL_DELTA.
/// Pixel scrolling has no corresponding count of wheel units.
fn wheel_delta(lines: f32) -> Option<i32> {
    let delta = (lines * 120.).round() as i32;
    (delta != 0 && i16::try_from(delta).is_ok()).then_some(delta)
}

fn keyboard(m: egui::Modifiers) -> i32 {
    i32::from(m.shift) | (i32::from(m.ctrl) << 1) | (i32::from(m.alt) << 2)
}

/// Trigger maps use virtual key codes. Only key edges enter the queue, never
/// text, paste contents, or other editor events.
fn virtual_key(key: egui::Key) -> Option<i32> {
    use egui::Key::*;
    Some(match key {
        Backspace => 8,
        Tab => 9,
        Enter => 13,
        Escape => 27,
        Space => 32,
        PageUp => 33,
        PageDown => 34,
        End => 35,
        Home => 36,
        ArrowLeft => 37,
        ArrowUp => 38,
        ArrowRight => 39,
        ArrowDown => 40,
        Insert => 45,
        Delete => 46,
        Semicolon | Colon => 186,
        Plus | Equals => 187,
        Comma => 188,
        Minus => 189,
        Period => 190,
        Slash | Questionmark => 191,
        Backtick => 192,
        OpenBracket | OpenCurlyBracket => 219,
        Backslash | Pipe => 220,
        CloseBracket | CloseCurlyBracket => 221,
        Quote => 222,
        _ => {
            let name = key.name();
            if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
                return Some(i32::from(name.as_bytes()[0]));
            }
            let n = name.strip_prefix('F')?.parse::<u8>().ok()?;
            return (1..=24).contains(&n).then_some(111 + i32::from(n));
        }
    })
}

fn key(button: PointerButton) -> (i32, i32) {
    match button {
        PointerButton::Primary => (1000, 8),
        PointerButton::Middle => (1001, 16),
        PointerButton::Secondary => (1002, 32),
        PointerButton::Extra1 => (1003, 0),
        PointerButton::Extra2 => (1004, 0),
    }
}

/// The events `queue_input` forwards to the UI manager.
fn queued(event: &Event) -> bool {
    matches!(
        event,
        Event::ModifiersChanged(_)
            | Event::Key { .. }
            | Event::PointerMoved(_)
            | Event::MouseWheel { .. }
            | Event::PointerButton { .. }
            | Event::PointerGone
            | Event::WindowFocused(false)
    )
}

impl Layer {
    /// Cursor requests use the integer pixel extent passed to the UI manager.
    fn client_pixels(&self, ui: &egui::Ui, viewport: Rect) -> [u32; 2] {
        let pixels = self.render_rect(ui, viewport).size() * ui.ctx().pixels_per_point();
        [pixels.x.round() as u32, pixels.y.round() as u32]
    }

    /// The script runs between input and paint. Consume its request even
    /// after a focus loss so a later frame cannot replay a stale move.
    pub(super) fn apply_cursor_request(&self, ui: &egui::Ui, viewport: Rect) {
        let Some(take) = self.source.take_cursor else {
            return;
        };
        let mut point = [0; 2];
        // SAFETY: the pinned DLL writes at most one pair of client pixels.
        if unsafe { take(&mut point) } != 1 || !ui.input(|i| i.focused) {
            return;
        }
        let [width, height] = self.client_pixels(ui, viewport);
        if width == 0 || height == 0 {
            return;
        }
        // Rounding a fullscreen scale factor to f32 before multiplication
        // can move even the exact center of the client off the viewport center.
        let map = |pixel: i32, span: f32, size: u32| {
            (f64::from(pixel) * f64::from(span) / f64::from(size)) as f32
        };
        let offset = egui::vec2(
            map(point[0], viewport.width(), width),
            map(point[1], viewport.height(), height),
        );
        if (0.0..viewport.width()).contains(&offset.x)
            && (0.0..viewport.height()).contains(&offset.y)
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CursorPosition(viewport.min + offset));
        }
    }

    /// The script owner has published the new display mode and released the
    /// render target. Resize before the first press uses the hit-test tree.
    /// `resize` runs `oh_resize_ui_v1` on the thread that owns Mono, because
    /// a new client size can synchronously enter the managed UI.
    pub(in crate::saved_scene) fn begin_frame(
        &mut self,
        ui: &egui::Ui,
        viewport: Rect,
        resize: impl FnOnce(super::ResizeUiV1, [u32; 2]) -> Result<()>,
    ) -> Result<bool> {
        let size = self.client_pixels(ui, viewport);
        resize(self.source.resize, size)?;
        self.applied = Some(size);
        self.queue_input(ui, viewport)
    }

    /// Input during a simulation step. Packets are queued at once unless the
    /// client size changed since the last resize: managed code would parse
    /// them in this step against the old layout, so from then on input waits
    /// for the next `begin_frame`, which applies the resize first.
    pub(in crate::saved_scene) fn queue_input_during_step(
        &mut self,
        ui: &egui::Ui,
        viewport: Rect,
    ) -> Result<bool> {
        if self.held.is_empty() && self.applied == Some(self.client_pixels(ui, viewport)) {
            return self.queue_input(ui, viewport);
        }
        if self.source.queue_mouse.is_some() && ui.ctx().current_pass_index() == 0 {
            ui.input(|input| {
                self.held
                    .extend(input.raw.events.iter().filter(|e| queued(e)).cloned());
            });
        }
        Ok(self.mouse.hud_buttons != 0)
    }

    /// Keep the camera out of drags that started on a HUD control, including
    /// the release frame. The window manager owns the actual capture state.
    /// Packets only enter the UI manager's queue; the managed frame dispatches
    /// them, so this may run while a simulation step is in progress.
    pub(in crate::saved_scene) fn queue_input(
        &mut self,
        ui: &egui::Ui,
        viewport: Rect,
    ) -> Result<bool> {
        let Some(queue) = self.source.queue_mouse else {
            return Ok(false);
        };
        let mut hud_drag = self.mouse.hud_buttons != 0;
        if ui.ctx().current_pass_index() != 0 {
            return Ok(hud_drag);
        }
        let held = std::mem::take(&mut self.held);
        ui.ctx().input_mut(|input| {
            let mut consume = Vec::new();
            for event in held.iter().chain(&input.raw.events) {
                let (kind, pos, key, modifiers) = match *event {
                    Event::ModifiersChanged(modifiers) => {
                        if let Some(send) = self.source.queue_key {
                            let new = keyboard(modifiers);
                            let changed = keyboard(self.mouse.modifiers) ^ new;
                            for (mask, code) in [(1, 16), (2, 17), (4, 18)] {
                                if changed & mask != 0 {
                                    ensure!(
                                        send(code, new, u8::from(new & mask != 0)) > 0,
                                        "the UI manager rejected a modifier"
                                    );
                                }
                            }
                        }
                        self.mouse.modifiers = modifiers;
                        continue;
                    }
                    Event::Key {
                        key,
                        physical_key,
                        modifiers,
                        pressed,
                        repeat,
                    } => {
                        self.mouse.modifiers = modifiers;
                        if !repeat {
                            if let (Some(send), Some(code)) = (
                                self.source.queue_key,
                                virtual_key(physical_key.unwrap_or(key)),
                            ) {
                                let status = send(code, keyboard(modifiers), u8::from(pressed));
                                ensure!(status > 0, "the UI manager rejected a key");
                                self.mouse.claimed.retain(|&other| other != key);
                                if pressed && status == 2 {
                                    self.mouse.claimed.push(key);
                                }
                            }
                        }
                        if pressed && self.mouse.claimed.contains(&key) {
                            consume.push((modifiers, key));
                        }
                        continue;
                    }
                    Event::PointerMoved(pos) => (UiMouseV1::MOVE, pos, 0, self.mouse.modifiers),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        delta,
                        modifiers,
                        ..
                    } => {
                        let (Some(pos), Some(delta)) = (self.mouse.position, wheel_delta(delta.y))
                        else {
                            continue;
                        };
                        self.mouse.modifiers = modifiers;
                        (UiMouseV1::WHEEL, pos, delta, modifiers)
                    }
                    Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers,
                    } => {
                        let (key, mask) = key(button);
                        self.mouse.modifiers = modifiers;
                        if pressed {
                            self.mouse.held |= mask;
                        } else {
                            self.mouse.held &= !mask;
                        }
                        (
                            if pressed {
                                UiMouseV1::DOWN
                            } else {
                                UiMouseV1::UP
                            },
                            pos,
                            key,
                            modifiers,
                        )
                    }
                    Event::PointerGone | Event::WindowFocused(false) => {
                        if matches!(event, Event::WindowFocused(false)) {
                            if let Some(send) = self.source.queue_key {
                                ensure!(
                                    send(0, 0, 0) == 1,
                                    "the UI manager rejected a focus reset"
                                );
                            }
                        }
                        let mut next = State::default();
                        if matches!(event, Event::PointerGone) {
                            next.claimed = std::mem::take(&mut self.mouse.claimed);
                            next.modifiers = self.mouse.modifiers;
                        }
                        self.mouse = next;
                        (
                            UiMouseV1::CANCEL,
                            viewport.min,
                            0,
                            egui::Modifiers::default(),
                        )
                    }
                    _ => continue,
                };
                self.mouse.position = (kind != UiMouseV1::CANCEL).then_some(pos);
                let point = (pos - viewport.min) / viewport.size();
                let status = queue(UiMouseV1 {
                    kind,
                    position: [point.x, point.y],
                    key,
                    modifiers: keyboard(modifiers) | self.mouse.held,
                });
                ensure!(status > 0, "the UI manager rejected a mouse input packet");
                match kind {
                    UiMouseV1::DOWN if status == 2 => self.mouse.hud_buttons |= 1 << (key - 1000),
                    UiMouseV1::UP => self.mouse.hud_buttons &= !(1 << (key - 1000)),
                    _ => {}
                }
                hud_drag |= self.mouse.hud_buttons != 0;
            }
            for (modifiers, key) in consume {
                input.consume_key(modifiers, key);
            }
            Ok(hud_drag)
        })
    }
}
