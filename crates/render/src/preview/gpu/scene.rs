use anyhow::{ensure, Context, Result};
use glam::Vec3;
use wgpu::*;

use super::{
    vertex_layouts, CameraView, GpuMesh, Instance, InstanceBatch, InstanceBuffer,
    InstanceSubmission, PreviewRenderer, RenderTarget, COLOR, DEPTH,
};
use crate::preview::shadows::{camera_cascades, CascadeSettings, CASCADES};

mod resources;
mod timing;
use resources::{LightParameters, Resources};
use timing::FrameQueries;
pub use timing::{PendingSceneTiming, SceneTimes};

const SHADOW_FORMAT: TextureFormat = TextureFormat::Depth32Float;

/// A mesh placed at its authored world coordinates, with optional visible parts.
pub struct StaticBatch<'a> {
    pub mesh: &'a GpuMesh,
    pub parts: Option<&'a [usize]>,
}

/// Shared instance stream and its mesh ranges.
pub struct SceneInstances<'a> {
    pub buffer: &'a InstanceBuffer,
    pub transforms: &'a [Instance],
    pub batches: &'a [InstanceBatch<'a>],
    pub submission: InstanceSubmission,
}

impl SceneInstances<'_> {
    /// Counts indexed object draws in one geometry pass.
    pub fn draw_calls(&self) -> usize {
        self.batches
            .iter()
            .map(|batch| {
                let copies = match self.submission {
                    InstanceSubmission::Batched => 1,
                    InstanceSubmission::Individual => batch.instances.len(),
                };
                copies * batch.mesh.draws.len()
            })
            .sum()
    }
}

/// Static and instanced geometry used in both color and depth passes.
#[derive(Default)]
pub struct SceneBatches<'a> {
    pub surfaces: &'a [StaticBatch<'a>],
    pub objects: Option<SceneInstances<'a>>,
}

/// Directional light, shadow toggle, and optional timestamp capture.
#[derive(Clone, Copy)]
pub struct SceneLight {
    /// World direction toward the light source.
    pub toward_light: [f32; 3],
    pub shadows: bool,
    pub timestamps: bool,
}

impl Default for SceneLight {
    fn default() -> Self {
        Self {
            toward_light: [0.45, 0.82, 0.55],
            shadows: true,
            timestamps: false,
        }
    }
}

/// Draws authored surfaces and object instances with a common directional light.
pub struct SceneRenderer {
    settings: CascadeSettings,
    resources: Resources,
}

impl SceneRenderer {
    /// Returns the reserved depth-map payload, independent of the pass toggle.
    pub fn shadow_bytes(&self) -> u64 {
        u64::from(self.settings.resolution).pow(2) * CASCADES as u64 * 4
    }

    /// Allocates depth maps and pipelines that share the preview mesh and material bindings.
    pub fn new(
        device: &Device,
        preview: &PreviewRenderer,
        settings: CascadeSettings,
    ) -> Result<Self> {
        settings.validate()?;
        ensure!(
            settings.resolution <= device.limits().max_texture_dimension_2d,
            "shadow maps exceed device limits"
        );
        Ok(Self {
            settings,
            resources: Resources::new(device, preview, settings.resolution),
        })
    }

    /// Draws the same visible surfaces into the shadow and color passes.
    ///
    /// Timestamp capture returns a readback only if the device enabled timestamp queries.
    pub fn draw(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<Option<PendingSceneTiming>> {
        let (device, queue) = gpu;
        let direction = Vec3::from_array(light.toward_light)
            .try_normalize()
            .context("invalid light direction")?;
        for batch in scene.surfaces {
            ensure!(
                batch
                    .parts
                    .is_none_or(|parts| parts.iter().all(|&part| part < batch.mesh.draws.len())),
                "unknown lot surface part"
            );
        }
        if let Some(objects) = &scene.objects {
            objects
                .buffer
                .write(queue, objects.transforms, objects.batches)?;
        }
        let cascades = if light.shadows {
            camera_cascades(camera, light.toward_light, self.settings)?
        } else {
            None
        };
        let mut params = LightParameters {
            projections: Default::default(),
            camera_depth: camera
                .direction
                .extend(-camera.direction.dot(Vec3::from_array(camera.eye())))
                .to_array(),
            toward_light: direction
                .extend(u32::from(cascades.is_some()) as f32)
                .to_array(),
            splits: [0.; 4],
            blend_starts: [0.; 4],
        };
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("Lot frame"),
        });
        let shadow_passes = if cascades.is_some() { CASCADES } else { 0 };
        let queries = (light.timestamps && device.features().contains(Features::TIMESTAMP_QUERY))
            .then(|| FrameQueries::new(device, shadow_passes + 1));
        if let Some(cascades) = cascades {
            for (index, (cascade, shadow)) in cascades
                .iter()
                .zip(&self.resources.shadow_views)
                .enumerate()
            {
                params.projections[index] = cascade.projection;
                params.splits[index] = cascade.far;
                params.blend_starts[index] = cascade.blend_start;
                queue.write_buffer(&shadow.matrix, 0, bytemuck::bytes_of(&cascade.projection));
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("Lot shadow cascade"),
                    depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                        view: &shadow.layer,
                        depth_ops: Some(Operations {
                            load: LoadOp::Clear(1.),
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: queries.as_ref().map(|queries| queries.writes(index)),
                    ..Default::default()
                });
                pass.set_pipeline(&self.resources.depth);
                pass.set_bind_group(0, &shadow.bind, &[]);
                draw_batches(preview, &mut pass, scene);
            }
        }
        queue.write_buffer(
            &self.resources.lighting_buffer,
            0,
            bytemuck::bytes_of(&params),
        );
        queue.write_buffer(&preview.matrix, 0, bytemuck::bytes_of(&camera.matrix));
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("Lot color"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color {
                            r: 0.09,
                            g: 0.11,
                            b: 0.14,
                            a: 1.,
                        }),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.),
                        store: StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: queries
                    .as_ref()
                    .map(|queries| queries.writes(shadow_passes)),
                ..Default::default()
            });
            pass.set_pipeline(&self.resources.color);
            pass.set_bind_group(0, &preview.view, &[]);
            pass.set_bind_group(2, &self.resources.lighting, &[]);
            draw_batches(preview, &mut pass, scene);
        }
        let timing = queries.map(|queries| queries.resolve(device, queue, &mut encoder));
        queue.submit([encoder.finish()]);
        Ok(timing)
    }
}

fn draw_batches(preview: &PreviewRenderer, pass: &mut RenderPass<'_>, scene: &SceneBatches<'_>) {
    if !scene.surfaces.is_empty() {
        pass.set_vertex_buffer(1, preview.identity.slice(..));
        for batch in scene.surfaces {
            preview.draw_solid(
                pass,
                batch.mesh,
                batch.parts,
                0..1,
                InstanceSubmission::Batched,
            );
        }
    }
    if let Some(objects) = &scene.objects {
        pass.set_vertex_buffer(1, objects.buffer.buffer.slice(..));
        for batch in objects.batches {
            preview.draw_solid(
                pass,
                batch.mesh,
                None,
                batch.instances.clone(),
                objects.submission,
            );
        }
    }
}
