//! Collect model transforms at the same instant as the Swarm sprites.
//! Only the visible models of the selected lot keep GPU resources resident.
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use oh_assets::catalog::visit_model_lods;
use oh_dbpf::Tgi;
use oh_formats::{rcol, types};
use oh_render::preview::{wgpu, ParticleModel, ParticleModelDraw, PreviewRenderer};
use oh_scriptcore::particle_frame::ParticleModelPacketV1;
use oh_ui::{lot_data::objects::read_image, viewer_data::TextureOptions};
use oh_vfs::Vfs;

use super::{receive, Frame};

type Gpu<'a> = (&'a wgpu::Device, &'a wgpu::Queue, &'a PreviewRenderer);

pub(super) struct Placed {
    key: Tgi,
    transform: [[f32; 4]; 3],
    color: [f32; 4],
    seconds: f32,
}

pub(super) extern "C" fn visit(
    context: *mut c_void,
    packet: *const ParticleModelPacketV1,
    seconds: f32,
) {
    receive(context, |state| {
        // SAFETY: the DLL lends its model packet until this visitor returns.
        let p = unsafe { packet.as_ref() }.context("null native particle model")?;
        if p.lot_id != 0 && p.lot_id != state.lot_id {
            return Ok(());
        }
        ensure!(
            p.transform
                .into_iter()
                .flatten()
                .chain(p.color)
                .chain([seconds])
                .all(f32::is_finite),
            "nonfinite Swarm model"
        );
        let Some(origin) = (state.local_position)(p.transform.map(|r| r[3]), p.lot_id == 0) else {
            return Ok(());
        };
        if p.model_type != types::MODL
            || p.model_group != 1
            || p.format != 0
            || p.mode != 0xc0
            || p.flags != 0
            || p.layer != 0
            || p.buffer != 0
            || p.mode_word != 0
            || p.mode_byte != 0
            || p.sort_offset != 0.
        {
            state.frame.unsupported += 1;
            return Ok(());
        }
        let axis =
            |i: usize| (state.projection.local_vector)(Vec3::from_array(p.transform.map(|r| r[i])));
        let [x, y, z] = [axis(0), axis(1), axis(2)];
        if x == Vec3::ZERO && y == Vec3::ZERO && z == Vec3::ZERO {
            return Ok(());
        }
        let transform = std::array::from_fn(|i| [x[i], y[i], z[i], origin[i]]);
        state.frame.models.push(Placed {
            key: Tgi {
                type_id: p.model_type,
                group: p.model_group,
                instance: p.model_instance,
            },
            transform,
            color: p.color,
            seconds,
        });
        Ok(())
    });
}

enum Asset {
    Missing,
    Unsupported,
    Animated(Vec<ParticleModel>),
}

impl Asset {
    fn load(vfs: &Vfs, (device, queue, preview): Gpu<'_>, key: Tgi) -> Result<Self> {
        if vfs.find(&key).is_none() {
            return Ok(Self::Missing);
        }
        let mut levels = Vec::new();
        visit_model_lods(vfs, key, |lod| {
            if !lod.is_shadow() && !lod.mesh.indices.is_empty() {
                levels.push(lod.mesh);
            }
        })?;
        // Only single-detail ParticleAnim models have verified Swarm draw rules.
        let [mesh] = levels.as_slice() else {
            return Ok(Self::Unsupported);
        };
        if mesh.particle_animations.is_empty() || mesh.particle_animations.len() != mesh.parts.len()
        {
            return Ok(Self::Unsupported);
        }
        let options = TextureOptions {
            max_dimension: device.limits().max_texture_dimension_2d,
            bc: device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        };
        let mut parts = Vec::new();
        for anim in &mesh.particle_animations {
            let part = &mesh.parts[anim.part];
            let texture = |hash| {
                part.textures
                    .iter()
                    .find(|t| t.parameter == hash)
                    .map(|t| t.texture)
            };
            let Some(map) = texture(rcol::DIFFUSE_MAP) else {
                return Ok(Self::Unsupported);
            };
            const ALPHA_MAP: u32 = 0xc3fa_ac4f;
            if texture(ALPHA_MAP) != Some(map) || part.textures.len() != 2 {
                return Ok(Self::Unsupported);
            }
            let diffuse = read_image(vfs, map, options)?;
            let image = preview.upload_image(device, queue, &diffuse);
            parts.push(ParticleModel::upload(device, mesh, anim, image)?);
        }
        Ok(Self::Animated(parts))
    }
}

#[derive(Default)]
pub(super) struct Cache(BTreeMap<Tgi, Asset>);

impl Cache {
    pub(super) fn prepare(
        &mut self,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        frame: &mut Frame,
    ) -> Result<Vec<ParticleModelDraw>> {
        let mut draws = Vec::new();
        let mut live = BTreeSet::new();
        for model in &frame.models {
            let key = model.key;
            live.insert(key);
            if let std::collections::btree_map::Entry::Vacant(slot) = self.0.entry(key) {
                slot.insert(
                    Asset::load(vfs, gpu, key).with_context(|| format!("Swarm model {key}"))?,
                );
            }
            match &self.0[&key] {
                Asset::Missing => {}
                Asset::Unsupported => frame.unsupported += 1,
                Asset::Animated(parts) => draws.extend(
                    parts
                        .iter()
                        .map(|part| part.draw(model.transform, model.color, model.seconds)),
                ),
            }
        }
        self.0.retain(|key, _| live.contains(key));
        Ok(draws)
    }
}

#[cfg(test)]
mod tests;
