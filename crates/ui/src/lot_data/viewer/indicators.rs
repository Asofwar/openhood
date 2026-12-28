//! Resolve model attachments through the same cache as ordinary lot objects.
use std::{collections::BTreeMap, sync::Arc};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use oh_assets::{AssetState, Handle};
use oh_dbpf::Tgi;
use oh_formats::rcol::IndicatorMaterial;
use oh_render::preview::{wgpu, GpuMesh, IndicatorDraw, PreviewRenderer};

use super::{objects::ObjectModel, CreatedModel, OpenLot};

/// One model on a Sim slot. Its world pose already includes the slot and the child offset.
#[derive(Clone, Copy)]
pub struct SlotModel {
    pub guid: u64,
    pub actor: u64,
    pub key: Tgi,
    pub world: [[f32; 3]; 4],
    pub level: i32,
    pub argb: u32,
    pub shader_seconds: f32,
}

enum Model {
    Pending(Handle<ObjectModel>),
    Failed(Arc<str>),
    Ordinary,
    Ready {
        mesh: Box<GpuMesh>,
        bytes: u64,
        parts: Vec<(usize, IndicatorMaterial)>,
    },
}

struct Placement {
    node: SlotModel,
    level: u32,
    local: [[f32; 3]; 4],
    room_light: Option<([f32; 3], [f32; 3])>,
}

#[derive(Default)]
pub(super) struct Indicators {
    models: BTreeMap<Tgi, Model>,
    placements: Vec<Placement>,
}

impl OpenLot {
    /// Replace the actor slot snapshot and remove only recognized special models
    /// from the upright stream, which may also contain newly created attachments.
    pub fn set_slot_models(
        &mut self,
        device: &wgpu::Device,
        preview: &PreviewRenderer,
        slots: &[SlotModel],
        created: &mut Vec<CreatedModel>,
    ) -> Result<()> {
        self.indicators.placements.clear();
        self.indicators
            .models
            .retain(|key, _| slots.iter().any(|slot| slot.key == *key));
        for &node in slots {
            let Some(level) = self.level_id(node.level) else {
                continue;
            };
            let mut local = node.world;
            for axis in &mut local[..3] {
                *axis = self.world_vector_to_lot(Vec3::from_array(*axis)).to_array();
            }
            local[3] = self
                .particle_position(node.world[3], false)
                .context("invalid slot position")?;
            ensure!(
                node.shader_seconds.is_finite() && local.iter().flatten().all(|x| x.is_finite()),
                "invalid slot model"
            );
            let room_light = self
                .interior_object_light_at(level, local[3], None)
                .map(|light| (light.direction, light.direct));
            self.indicators.placements.push(Placement {
                node,
                level,
                local,
                room_light,
            });
            self.indicators
                .models
                .entry(node.key)
                .or_insert_with(|| Model::Pending(self.assets.load(node.key)));
        }
        let mut bytes = self
            .indicators
            .models
            .values()
            .map(|model| match model {
                Model::Ready { bytes, .. } => *bytes,
                _ => 0,
            })
            .sum::<u64>();
        self.object_gpu.reserve_indicators(bytes)?;
        for model in self.indicators.models.values_mut() {
            let Model::Pending(handle) = model else {
                continue;
            };
            *model = match handle.state() {
                AssetState::Loading => continue,
                AssetState::Failed(_) if handle.is_refused() => {
                    self.assets.renew(handle);
                    continue;
                }
                AssetState::Failed(error) => Model::Failed(error),
                AssetState::Ready(object) => {
                    let Some(lod) = object
                        .lods
                        .first()
                        .filter(|lod| !lod.mesh.indicators.is_empty())
                    else {
                        *model = Model::Ordinary;
                        continue;
                    };
                    let size = lod.mesh.buffer_bytes() as u64;
                    bytes = bytes
                        .checked_add(size)
                        .context("indicator allocation size overflow")?;
                    self.object_gpu.reserve_indicators(bytes)?;
                    let mesh = preview.upload(
                        device,
                        &lod.mesh,
                        &preview.bind_images([]),
                        &vec![None; lod.mesh.parts.len()],
                    )?;
                    Model::Ready {
                        mesh: Box::new(mesh),
                        bytes: size,
                        parts: lod.mesh.indicators.clone(),
                    }
                }
            };
        }
        created.retain(|node| {
            !slots.iter().any(|slot| {
                slot.guid == node.guid
                    && matches!(
                        self.indicators.models.get(&slot.key),
                        Some(Model::Ready { .. })
                    )
            })
        });
        Ok(())
    }
}

impl Indicators {
    pub(super) fn draws(&self, selected: Option<&[u32]>) -> Vec<IndicatorDraw<'_>> {
        let mut draws = Vec::new();
        for placement in &self.placements {
            if selected.is_some_and(|levels| !levels.contains(&placement.level)) {
                continue;
            }
            let node = placement.node;
            let Some(Model::Ready { mesh, parts, .. }) = self.models.get(&node.key) else {
                continue;
            };
            for &(part, material) in parts {
                draws.push(IndicatorDraw {
                    mesh,
                    part,
                    material,
                    local: placement.local,
                    shader_seconds: node.shader_seconds,
                    argb: node.argb,
                    room_light: placement.room_light,
                });
            }
        }
        draws
    }

    pub(super) fn pending(&self, level: u32) -> bool {
        self.placements.iter().any(|p| {
            p.level == level && matches!(self.models.get(&p.node.key), Some(Model::Pending(_)))
        })
    }

    pub(super) fn report(&self, issues: &mut Vec<String>, probe: bool) {
        for (key, model) in &self.models {
            match model {
                Model::Failed(error) => issues.push(format!("Actor slot model {key}: {error}")),
                Model::Ready { .. } if !probe => {
                    issues.push(format!("Actor slot model {key}: missing reflection probe"))
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lot_data::{demo, viewer::open_lot};
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and an offscreen wgpu adapter"]
    fn installed_actor_indicator_uses_real_model_and_releases_it_on_detach() -> Result<()> {
        let root = PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?,
        );
        let package = root.join("GameData/Shared/Packages/FullBuild0.package");
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let check = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let preview = PreviewRenderer::new(&device, &queue);
        let mut lot = open_lot(
            demo::PRESET,
            &[package],
            0,
            32 << 20,
            (&device, &queue),
            &preview,
        )?;
        lot.world_origin = Some([10., 5., 20.]);
        lot.probe_yaw = std::f32::consts::FRAC_PI_2;
        let mut slot = SlotModel {
            guid: 5,
            actor: 3,
            key: Tgi {
                type_id: oh_formats::types::OBJD,
                group: 0,
                instance: 0x381,
            },
            world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [13., 7., 19.]],
            level: 1,
            argb: 0xff30_f040,
            shader_seconds: 1.25,
        };
        let created = CreatedModel {
            guid: slot.guid,
            handle: 1,
            key: slot.key,
            catalog: None,
            parent: None,
            world: slot.world,
            level: slot.level,
            in_room: false,
            allow_hiding: false,
            meteor: None,
        };
        let mut nodes = vec![
            created,
            CreatedModel {
                guid: 6,
                handle: 2,
                ..created
            },
        ];
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            lot.set_slot_models(&device, &preview, &[slot], &mut nodes)?;
            if !lot.indicators.pending(1) {
                break;
            }
            ensure!(Instant::now() < deadline, "model request timed out");
            std::thread::yield_now();
        }
        let mut issues = Vec::new();
        lot.indicators.report(&mut issues, true);
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(nodes.iter().map(|node| node.guid).collect::<Vec<_>>(), [6]);
        assert!(lot.indicators.draws(Some(&[0])).is_empty());
        let draws = lot.indicators.draws(Some(&[1]));
        assert_eq!(draws.len(), 1);
        assert_eq!(draws[0].part, 0);
        assert!(Vec3::from_array(draws[0].local[3]).abs_diff_eq(Vec3::new(1., 2., 3.), 1e-5));
        assert!(Vec3::from_array(draws[0].local[0]).abs_diff_eq(Vec3::Z, 1e-5));
        let material = draws[0].material;
        assert!(material.rotation_speed > 0. && material.bounce > 0. && material.refraction > 0.);
        check_indicator_pixel((&device, &queue), &preview, &lot, &draws)?;
        let before = lot.assets.metrics().loads;
        slot.argb = 0xff80_3040;
        slot.shader_seconds += 1.;
        lot.set_slot_models(&device, &preview, &[slot], &mut nodes)?;
        let again = lot.indicators.draws(None);
        assert_eq!(again[0].argb, slot.argb);
        assert_eq!(again[0].shader_seconds, slot.shader_seconds);
        assert_eq!(lot.assets.metrics().loads, before);
        // A saved Model can bypass the catalog and point directly at the MODL.
        slot.key = Tgi {
            type_id: oh_formats::types::MODL,
            group: 1,
            instance: 0x37_5553,
        };
        loop {
            lot.set_slot_models(&device, &preview, &[slot], &mut nodes)?;
            if !lot.indicators.pending(1) {
                break;
            }
            ensure!(Instant::now() < deadline, "direct model request timed out");
            std::thread::yield_now();
        }
        assert_eq!(lot.indicators.draws(None)[0].material, material);
        lot.set_slot_models(&device, &preview, &[], &mut nodes)?;
        assert!(lot.indicators.models.is_empty());
        assert!(lot.indicators.draws(None).is_empty());
        assert!(pollster::block_on(check.pop()).is_none());
        Ok(())
    }

    fn check_indicator_pixel(
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        lot: &OpenLot,
        draws: &[IndicatorDraw<'_>],
    ) -> Result<()> {
        use crate::viewer_data::load_default_specular_probe;
        use oh_render::preview::{
            CameraView, CascadeSettings, RenderTarget, SceneBatches, SceneEffects, SceneLight,
            SceneRenderer,
        };
        let target = RenderTarget::new(device, [257, 257]);
        let renderer = SceneRenderer::new(
            device,
            preview,
            CascadeSettings {
                resolution: 64,
                ..Default::default()
            },
        )?;
        let center = Vec3::from_array(draws[0].local[3]);
        let camera = CameraView::look_at_with_horizontal_fov(
            (center + Vec3::new(0., 9., 13.)).to_array(),
            center.to_array(),
            1.,
            [0.1, 100.],
            oh_assets::camera_profile::WORLD_FOV,
        )?;
        let (input, _) = load_default_specular_probe(
            lot.asset_vfs(),
            device.limits().max_texture_dimension_2d,
            32 << 20,
        )?;
        assert!(draws[0].visible(&camera));
        let away = CameraView::look_at([0., 0., -5.], [0., 0., -6.], 1., [0.1, 100.])?;
        assert!(!draws[0].visible(&away));
        let probe = preview.upload_cube(device, queue, &input)?;
        renderer.draw_with_effects(
            (device, queue),
            preview,
            &target,
            (&camera, lot.probe_yaw, None, None),
            &SceneBatches {
                surfaces: &[],
                objects: None,
            },
            (
                SceneLight {
                    shadows: false,
                    ..Default::default()
                },
                SceneEffects {
                    indicators: draws,
                    fallback: Some(&probe),
                    ..Default::default()
                },
            ),
        )?;
        let pixel = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut src = target.color.texture().as_image_copy();
        src.origin.x = 128;
        src.origin.y = 128;
        encoder.copy_texture_to_buffer(
            src,
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |result| result.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let [r, g, b, a] = *pixel
            .slice(..)
            .get_mapped_range()?
            .first_chunk::<4>()
            .unwrap();
        pixel.unmap();
        assert_eq!(a, 102);
        assert!(
            g > r && g > b,
            "unexpected indicator color {:?}",
            [r, g, b, a]
        );
        Ok(())
    }
}
