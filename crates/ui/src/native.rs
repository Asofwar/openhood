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
    let size = viewport_size(ui, gpu, rect);
    if viewport
        .as_ref()
        .is_none_or(|(target, _)| target.size != size)
    {
        let target = RenderTarget::new(&gpu.device, size);
        let id = show_target(gpu, &target, viewport.as_ref().map(|(_, id)| *id));
        *viewport = Some((target, id));
    }
}

/// The physical size of a scene target that fills `rect`.
pub fn viewport_size(ui: &egui::Ui, gpu: &egui_wgpu::RenderState, rect: egui::Rect) -> [u32; 2] {
    let pixels = ui.ctx().pixels_per_point();
    let limit = gpu.device.limits().max_texture_dimension_2d;
    [rect.width(), rect.height()].map(|points| ((points * pixels).round() as u32).clamp(1, limit))
}

/// Lets egui show `target` as the image `id`, or as a new image. The target
/// that `id` showed before is released.
pub fn show_target(
    gpu: &egui_wgpu::RenderState,
    target: &RenderTarget,
    id: Option<egui::TextureId>,
) -> egui::TextureId {
    let mut renderer = gpu.renderer.write();
    let (color, filter) = (&target.color, wgpu::FilterMode::Linear);
    if let Some(id) = id {
        renderer.update_egui_texture_from_wgpu_texture(&gpu.device, color, filter, id);
        id
    } else {
        renderer.register_native_texture(&gpu.device, color, filter)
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
    turn_and_zoom(ui, response, camera);
    let [right, up, forward] = walk_keys(ui, response);
    if [right, up, forward] == [0.; 3] {
        return false;
    }
    let meters = ui.input(|input| {
        let speed = if input.modifiers.shift { 16. } else { 6. };
        walk_seconds(input) * speed
    });
    camera.walk(right, up, forward, meters);
    ui.ctx().request_repaint();
    true
}

/// The time a walk goes on in this frame. It has no lower limit, or the way would
/// grow with the frame rate. After a longer frame than 0.5 s the original drops
/// the rest. egui gives the first frame after a rest 1/60 s.
pub fn walk_seconds(input: &egui::InputState) -> f32 {
    input.stable_dt.min(0.5)
}

/// Turns the camera with a drag and moves it with the wheel. A press gives the
/// viewport the focus.
pub fn turn_and_zoom(ui: &egui::Ui, response: &egui::Response, camera: &mut LotCamera) {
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
}

/// Where the held keys walk, right, up and forward, while the viewport has the
/// focus.
pub fn walk_keys(ui: &egui::Ui, response: &egui::Response) -> [f32; 3] {
    use egui::Key;
    if !response.has_focus() {
        return [0.; 3];
    }
    ui.input(|input| {
        let active = |key| input.key_down(key) || input.key_pressed(key);
        let either = |[letter, arrow]: [_; 2]| f32::from(active(letter) || active(arrow));
        let axis = |positive, negative| either(positive) - either(negative);
        [
            axis([Key::D, Key::ArrowRight], [Key::A, Key::ArrowLeft]),
            axis([Key::E; 2], [Key::Q; 2]),
            axis([Key::W, Key::ArrowUp], [Key::S, Key::ArrowDown]),
        ]
    })
}
