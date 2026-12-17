//! Snapshot textures belong to the effect. Resolve the remaining references
//! on the scene thread, after the native particle visitor has returned.
use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{ensure, Result};
use oh_render::preview::{wgpu, PixelLayout, PreparedTexture, PreviewRenderer};
use oh_scriptcore::particle_frame::ParticleImageV1;
use oh_ui::lot_data::viewer::OpenLot;

use super::super::{
    hud,
    sims::{self, portrait::Request},
};
use super::Frame;

type Key = (u32, u32, u64);

impl Frame {
    pub(super) fn override_image(&mut self, value: &ParticleImageV1) -> Result<Option<Key>> {
        let layer = value.image;
        let key = (layer.key.type_id, layer.key.group, layer.key.instance);
        if layer.thumbnail_state == 0 && layer.key.instance == 0 {
            return Ok(None);
        }
        if self.images.contains_key(&key) || self.requests.contains_key(&key) {
            return Ok(Some(key));
        }
        match layer.thumbnail_state {
            0 | 3 => {
                self.requests.insert(key, layer);
            }
            2 => {
                ensure!(
                    !value.bytes.is_null() && (1..=isize::MAX as usize).contains(&value.len),
                    "invalid encoded particle image"
                );
                // SAFETY: the V6 producer retains this encoded span during the callback.
                let bytes = unsafe { std::slice::from_raw_parts(value.bytes, value.len) };
                let Some(texture) = hud::particle_image(key.0, bytes)? else {
                    return Ok(None);
                };
                self.images.insert(key, texture);
            }
            _ => {
                self.unresolved_emitters = true;
                return Ok(None);
            }
        }
        Ok(Some(key))
    }

    pub(super) fn discard_missing(&mut self) {
        if self
            .requests
            .keys()
            .any(|key| !self.images.contains_key(key))
        {
            self.unresolved_emitters = true;
            self.sprites.retain(|s| self.images.contains_key(&s.key));
            self.masks.retain(|(_, s)| self.images.contains_key(&s.key));
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    textures: BTreeMap<Key, oh_assets::swarm::ParticleTexture>,
    portraits: HashMap<Request, Vec<u8>>,
}

impl Cache {
    pub(super) fn resolve(
        &mut self,
        frame: &mut Frame,
        lot: &mut OpenLot,
        scene: &sims::Scene,
        (device, queue, preview): (&wgpu::Device, &wgpu::Queue, &PreviewRenderer),
    ) -> Result<()> {
        self.textures
            .retain(|key, _| frame.requests.contains_key(key));
        let mut models = Vec::new();
        if frame
            .requests
            .values()
            .any(|image| image.thumbnail_state == 3)
        {
            scene.publish_models(&mut models);
        }
        let mut active = HashSet::new();
        for (&key, layer) in &frame.requests {
            let (size, data) = if layer.thumbnail_state == 0 {
                let texture = match self.textures.entry(key) {
                    std::collections::btree_map::Entry::Occupied(v) => v.into_mut(),
                    std::collections::btree_map::Entry::Vacant(v) => v.insert(
                        oh_assets::swarm::load_particle_image(lot.asset_vfs(), Some(key.2), key.1)?,
                    ),
                };
                (texture.dimensions, texture.rgba8.clone())
            } else {
                let Some(request) = Request::new(layer, &models) else {
                    continue;
                };
                active.insert(request);
                // Already on the renderer thread. Sending a UI portrait request
                // back to this same worker would block the current frame.
                let pixels = match self.portraits.entry(request) {
                    std::collections::hash_map::Entry::Occupied(v) => v.into_mut(),
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(scene.portrait(request, lot, (device, queue), preview)?)
                    }
                };
                (request.extent, pixels.clone())
            };
            frame.images.insert(
                key,
                PreparedTexture {
                    data,
                    size,
                    row_pitch: size[0] * 4,
                    layout: PixelLayout::Rgba8,
                },
            );
        }
        self.portraits.retain(|key, _| active.contains(key));
        frame.discard_missing();
        Ok(())
    }
}
