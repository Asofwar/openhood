use eframe::{egui, egui_wgpu};
use oh_render::preview::{wgpu, RenderTarget};

use crate::lot_data::viewer::LotCamera;

/// Creates or resizes a scene target while retaining its egui texture identity.
pub fn ensure_viewport(
    ui: &egui::Ui,
    gpu: &egui_wgpu::RenderState,
    viewport: &mut Option<(RenderTarget, egui::TextureId)>,
    rect: egui::Rect,
) {
    let pixels = ui.ctx().pixels_per_point();
    let limit = gpu.device.limits().max_texture_dimension_2d;
    let size = [rect.width(), rect.height()]
        .map(|points| ((points * pixels).round() as u32).clamp(1, limit));
    if viewport
        .as_ref()
        .is_none_or(|(target, _)| target.size != size)
    {
        let target = RenderTarget::new(&gpu.device, size);
        let mut renderer = gpu.renderer.write();
        let id = if let Some((_, id)) = viewport {
            renderer.update_egui_texture_from_wgpu_texture(
                &gpu.device,
                &target.color,
                wgpu::FilterMode::Linear,
                *id,
            );
            *id
        } else {
            renderer.register_native_texture(&gpu.device, &target.color, wgpu::FilterMode::Linear)
        };
        *viewport = Some((target, id));
    }
}

/// Displays a scene target without changing the current viewport geometry.
pub fn paint_viewport(ui: &egui::Ui, rect: egui::Rect, id: egui::TextureId) {
    ui.painter().image(
        id,
        rect,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
        egui::Color32::WHITE,
    );
}

/// Handles camera input only while the viewport is hovered or focused. Returns
/// whether the camera walked, which takes its target along.
pub fn lot_camera_input(ui: &egui::Ui, response: &egui::Response, camera: &mut LotCamera) -> bool {
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    if response.dragged() {
        let delta = response.drag_delta();
        camera.look(delta.x, delta.y);
    }
    if response.hovered() {
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        // egui makes 40 points of a click.
        camera.wheel(scroll / 40.);
    }
    if response.has_focus() {
        use egui::Key;
        let (right, up, forward, distance) = ui.input(|input| {
            let active = |key| input.key_down(key) || input.key_pressed(key);
            let either = |[letter, arrow]: [_; 2]| f32::from(active(letter) || active(arrow));
            let axis = |positive, negative| either(positive) - either(negative);
            let speed = if input.modifiers.shift { 16. } else { 6. };
            (
                axis([Key::D, Key::ArrowRight], [Key::A, Key::ArrowLeft]),
                axis([Key::E; 2], [Key::Q; 2]),
                axis([Key::W, Key::ArrowUp], [Key::S, Key::ArrowDown]),
                input.stable_dt.clamp(1. / 120., 0.055) * speed,
            )
        });
        if right != 0. || up != 0. || forward != 0. {
            camera.walk(right, up, forward, distance);
            ui.ctx().request_repaint();
            return true;
        }
    }
    false
}
