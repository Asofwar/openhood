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

fn key(button: PointerButton) -> (i32, i32) {
    match button {
        PointerButton::Primary => (1000, 8),
        PointerButton::Middle => (1001, 16),
        PointerButton::Secondary => (1002, 32),
        PointerButton::Extra1 => (1003, 0),
        PointerButton::Extra2 => (1004, 0),
    }
}

impl Layer {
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
        let offset = egui::vec2(point[0] as f32, point[1] as f32) / ui.ctx().pixels_per_point();
        if (0.0..viewport.width()).contains(&offset.x)
            && (0.0..viewport.height()).contains(&offset.y)
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CursorPosition(viewport.min + offset));
        }
    }

    /// The script owner has published the new display mode and released the
    /// render target. Resize before the first press uses the hit-test tree.
    pub(in crate::saved_scene) fn begin_frame(
        &mut self,
        ui: &egui::Ui,
        viewport: Rect,
    ) -> Result<bool> {
        let pixels = viewport.size() * ui.ctx().pixels_per_point();
        (self.source.resize)(pixels.x.round() as u32, pixels.y.round() as u32);
        self.queue_mouse(ui, viewport)
    }

    /// Keep the camera out of drags that started on a HUD control, including
    /// the release frame. The window manager owns the actual capture state.
    fn queue_mouse(&mut self, ui: &egui::Ui, viewport: Rect) -> Result<bool> {
        let Some(queue) = self.source.queue_mouse else {
            return Ok(false);
        };
        let mut hud_drag = self.mouse.hud_buttons != 0;
        if ui.ctx().current_pass_index() != 0 {
            return Ok(hud_drag);
        }
        ui.input(|input| {
            for event in &input.raw.events {
                let (kind, pos, key, modifiers) = match *event {
                    Event::ModifiersChanged(modifiers) => {
                        self.mouse.modifiers = modifiers;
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
                        self.mouse = State::default();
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
            Ok(hud_drag)
        })
    }
}
