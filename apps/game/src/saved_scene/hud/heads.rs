//! Register the scene render targets directly on the window's shared device.
use super::*;
use crate::saved_scene::sims::private::Images;
use eframe::egui_wgpu::{RenderState, Renderer};
use oh_render::preview::wgpu;

#[derive(Default)]
pub(super) struct Textures {
    live: HashMap<u32, (wgpu::TextureView, egui::TextureId)>,
}

impl Textures {
    pub(super) fn id(&self, handle: u32) -> Option<egui::TextureId> {
        self.live.get(&handle).map(|(_, id)| *id)
    }
}

impl Layer {
    pub(in crate::saved_scene) fn set_heads(&mut self, gpu: &RenderState, images: &Images) {
        if !images.is_empty() || !self.heads.live.is_empty() {
            self.heads
                .update(&gpu.device, &mut gpu.renderer.write(), images);
        }
    }
}

impl Textures {
    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        renderer: &mut Renderer,
        images: &Images,
    ) {
        self.live.retain(|handle, (view, id)| {
            if images.get(handle) == Some(view) {
                return true;
            }
            renderer.free_texture(id);
            false
        });
        for (&handle, view) in images {
            self.live.entry(handle).or_insert_with(|| {
                let id = renderer.register_native_texture(device, view, wgpu::FilterMode::Linear);
                (view.clone(), id)
            });
        }
    }
}
