//! Draws falling rain with models that share the ParticleJet stream.
//! The pipelines belong to the renderer. The depth map from above and the
//! places of the models exist only while it rains.

use std::{f32::consts::TAU, ops::Range};

use anyhow::{ensure, Context, Result};
use glam::{Mat4, Vec3};
use wgpu::*;

use super::{
    particle_jet, samples::SampledDevice, CameraView, GpuMesh, Instance, PlantInstances,
    PreviewRenderer,
};

/// Edge of the square cover map in texels.
const COVER_TEXELS: u32 = 1024;
/// Half its width in metres. It holds the cells next to the camera's cell on
/// both sides, wherever in its own cell the camera is, and the drift of drops.
const COVER_REACH: f32 = 21.;
/// How far above and below the camera a cover counts.
const COVER_HEIGHT: f32 = 64.;
/// Bytes of one triangle of a sheet, stored as a building stores it.
const SHEET: usize = 3 * size_of::<super::Vertex>();

/// Rain of one frame.
#[derive(Clone, Copy)]
pub struct PrecipitationDraw<'a> {
    /// A model with [`PreviewRenderer::set_mesh_particle_jets`] applied.
    pub model: &'a GpuMesh,
    /// The cells that hold the model.
    pub places: &'a [[f32; 3]],
    /// Copies in each cell, turned evenly round its middle.
    pub layers: u32,
    pub seconds: f32,
    /// How many times thinner the rain is than the model.
    pub thinning: f32,
    /// Buildings that keep the rain out, also those the view leaves out.
    /// The grown plants of [`super::SceneEffects`] do so too.
    pub cover: &'a [super::StaticBatch<'a>],
    /// Triangles that do the same for what is no building, in scene metres.
    pub sheets: &'a [[[f32; 3]; 3]],
}

impl PrecipitationDraw<'_> {
    fn copies(&self) -> usize {
        self.places.len() * self.layers as usize
    }

    /// Whether a surface with these bounds can cover rain seen from `eye`.
    pub fn covers(eye: [f32; 3], [low, high]: [[f32; 3]; 2]) -> bool {
        // One texel more than the map, for the step of its position.
        let reach = COVER_REACH + 2. * COVER_REACH / COVER_TEXELS as f32;
        [0, 2]
            .iter()
            .all(|&axis| low[axis] <= eye[axis] + reach && high[axis] >= eye[axis] - reach)
    }
}

pub(super) struct Pipelines {
    drops: [RenderPipeline; 2],
    above: RenderPipeline,
    layout: BindGroupLayout,
}

/// Buffers and depth map of a rain that falls now.
pub(super) struct Precipitation {
    cover: super::scene::ShadowView,
    places: Buffer,
    sheets: Buffer,
}

/// Looks straight down on the surroundings of the camera. The view moves in
/// whole texels, so the edge of a cover does not crawl with the camera.
fn cover_projection(eye: Vec3) -> Mat4 {
    let texel = 2. * COVER_REACH / COVER_TEXELS as f32;
    let [x, z] = [eye.x, eye.z].map(|place| (place / texel).round() * texel);
    let top = Vec3::new(x, eye.y + COVER_HEIGHT, z);
    Mat4::orthographic_rh(
        -COVER_REACH,
        COVER_REACH,
        -COVER_REACH,
        COVER_REACH,
        0.,
        2. * COVER_HEIGHT,
    ) * Mat4::look_at_rh(top, top - Vec3::Y, Vec3::Z)
}

impl Pipelines {
    pub(super) fn new(
        device: &SampledDevice<'_>,
        shader: &ShaderModule,
        preview: &PreviewRenderer,
        [lighting, view]: [&BindGroupLayout; 2],
    ) -> Self {
        let mut entries = particle_jet::layout_entries().to_vec();
        entries.extend([
            BindGroupLayoutEntry {
                binding: 14,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(64),
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 15,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Depth,
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ]);
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Rain material and cover"),
            entries: &entries,
        });
        Self {
            drops: particle_jet::stream_pipelines(
                device,
                shader,
                preview,
                (lighting, &layout),
                ["rain_vertex", "rain_fragment"],
            ),
            above: cover_pipeline(device, shader, view),
            layout,
        }
    }
}

impl Precipitation {
    pub(super) fn new(
        device: &Device,
        cover: super::scene::ShadowView,
        rain: &PrecipitationDraw<'_>,
    ) -> Self {
        let buffer = |label, count: usize, size| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: (count.next_power_of_two().max(16) * size) as u64,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            cover,
            places: buffer(
                "Rain cells",
                rain.copies(),
                size_of::<particle_jet::Placement>(),
            ),
            sheets: buffer("Rain sheets", rain.sheets.len(), SHEET),
        }
    }

    pub(super) fn holds(&self, rain: &PrecipitationDraw<'_>) -> bool {
        self.places.size() >= (rain.copies() * size_of::<particle_jet::Placement>()) as u64
            && self.sheets.size() >= (rain.sheets.len() * SHEET) as u64
    }

    pub(super) fn write(
        &self,
        queue: &Queue,
        camera: &CameraView,
        rain: &PrecipitationDraw<'_>,
    ) -> Result<()> {
        ensure!(
            rain.seconds.is_finite() && rain.thinning.is_finite(),
            "invalid rain clock"
        );
        let axes = particle_jet::projection_scale(camera);
        let places: Vec<particle_jet::Placement> = rain
            .places
            .iter()
            .flat_map(|&place| (0..rain.layers).map(move |layer| (place, layer)))
            .map(|(place, layer)| {
                let yaw = layer as f32 * TAU / rain.layers as f32;
                let [position, clock, rate] = Instance::new(place, 1., yaw)
                    .with_particle_jet(rain.seconds, Some([rain.thinning, 0., 0., 0.]))
                    .jet_data();
                [position, clock, rate, axes]
            })
            .collect();
        queue.write_buffer(&self.places, 0, bytemuck::cast_slice(&places));
        let sheets: Vec<_> = (rain.sheets.iter().flatten())
            .map(|&position| super::Vertex {
                position,
                normal: [0., 1., 0.],
                uv: [0.; 2],
            })
            .collect();
        queue.write_buffer(&self.sheets, 0, bytemuck::cast_slice(&sheets));
        let projection = cover_projection(camera.eye().into()).to_cols_array_2d();
        queue.write_buffer(&self.cover.matrix, 0, bytemuck::bytes_of(&projection));
        Ok(())
    }

    /// Draws the cover in few long ranges: recorded part by part, a house
    /// takes the processor several milliseconds. The ground is not a cover,
    /// for it hides the drops below it by itself.
    ///
    /// The plants come with the pipeline of the shadow maps, so the cards of
    /// their leaves lie flat for this view.
    pub(super) fn encode_cover(
        &self,
        pipelines: &Pipelines,
        encoder: &mut CommandEncoder,
        (rain, plants): (
            &PrecipitationDraw<'_>,
            Option<(&PlantInstances<'_>, &RenderPipeline)>,
        ),
        times: Option<RenderPassTimestampWrites<'_>>,
    ) {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("Rain cover"),
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &self.cover.layer,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: times,
            ..Default::default()
        });
        pass.set_pipeline(&pipelines.above);
        pass.set_bind_group(0, &self.cover.bind, &[]);
        for batch in rain.cover {
            pass.set_vertex_buffer(0, batch.mesh.vertex.slice(..));
            pass.set_index_buffer(batch.mesh.triangles.slice(..), IndexFormat::Uint32);
            let draws = &batch.mesh.draws;
            let ranges = match batch.parts {
                Some(parts) => joined(parts.iter().map(|&part| draws[part].clone())),
                None => joined(draws.iter().cloned()),
            };
            for range in ranges {
                pass.draw_indexed(range, 0, 0..1);
            }
        }
        pass.set_vertex_buffer(0, self.sheets.slice(..));
        pass.draw(0..3 * rain.sheets.len() as u32, 0..1);
        if let Some((plants, pipeline)) = plants {
            plants.draw(&mut pass, pipeline, super::scene::PlantPass::RainCover);
        }
    }

    pub(super) fn draw(
        &self,
        (device, pipelines): (&Device, &Pipelines),
        pass: &mut RenderPass<'_>,
        preview: &PreviewRenderer,
        rain: &PrecipitationDraw<'_>,
        lighting: &BindGroup,
    ) -> Result<()> {
        let count = u32::try_from(rain.copies()).context("too many rain cells")?;
        pass.set_bind_group(0, &preview.view, &[]);
        pass.set_bind_group(2, lighting, &[]);
        pass.set_vertex_buffer(1, self.places.slice(..));
        pass.set_index_buffer(rain.model.triangles.slice(..), IndexFormat::Uint32);
        for part in &rain.model.particle_jets {
            let Some((material, ramp)) = &part.inputs else {
                continue;
            };
            let binding = device.create_bind_group(&BindGroupDescriptor {
                label: Some("Rain material and cover"),
                layout: &pipelines.layout,
                entries: &[
                    BindGroupEntry {
                        binding: 12,
                        resource: material.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 13,
                        resource: BindingResource::TextureView(ramp),
                    },
                    BindGroupEntry {
                        binding: 14,
                        resource: self.cover.matrix.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 15,
                        resource: BindingResource::TextureView(&self.cover.layer),
                    },
                ],
            });
            pass.set_pipeline(&pipelines.drops[usize::from(part.additive)]);
            let atlas = preview.solid_binding(rain.model, part.ordinal, false);
            pass.set_bind_group(1, atlas, &[]);
            pass.set_bind_group(3, &binding, &[]);
            pass.set_vertex_buffer(0, part.stream.slice(..));
            let indices = rain.model.draws[part.ordinal].clone();
            pass.draw_indexed(indices, part.base, 0..count);
        }
        Ok(())
    }
}

/// Joins index ranges that touch, in the order of the index buffer.
fn joined(ranges: impl Iterator<Item = Range<u32>>) -> Vec<Range<u32>> {
    let mut ranges: Vec<_> = ranges.filter(|range| !range.is_empty()).collect();
    ranges.sort_unstable_by_key(|range| range.start);
    ranges.dedup_by(|next, last| {
        let touches = next.start <= last.end;
        if touches {
            last.end = last.end.max(next.end);
        }
        touches
    });
    ranges
}

fn cover_pipeline(
    device: &Device,
    shader: &ShaderModule,
    view: &BindGroupLayout,
) -> RenderPipeline {
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("Rain cover"),
        bind_group_layouts: &[Some(view)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("Rain cover"),
        layout: Some(&layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some("rain_cover_vertex"),
            compilation_options: Default::default(),
            buffers: &[Some(VertexBufferLayout {
                array_stride: size_of::<super::Vertex>() as u64,
                step_mode: VertexStepMode::Vertex,
                attributes: &vertex_attr_array![0 => Float32x3],
            })],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format: super::scene::SHADOW_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: DepthBiasState::default(),
        }),
        multisample: MultisampleState::default(),
        fragment: None,
        multiview_mask: None,
        cache: None,
    })
}

/// Side of the cover map.
pub(super) const fn cover_texels() -> u32 {
    COVER_TEXELS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touching_parts_of_a_house_are_drawn_together() {
        let parts = [6..9, 0..3, 12..12, 3..6, 20..30, 24..26];
        assert_eq!(joined(parts.into_iter()), [0..9, 20..30]);
        assert!(joined(std::iter::empty()).is_empty());
    }

    #[test]
    fn the_cover_map_holds_every_cell_next_to_the_camera() {
        for eye in [[0.01, 3., 9.99], [-7., 40., 1234.5]] {
            let projection = cover_projection(eye.into());
            let own = eye.map(|place: f32| (place / 10.).floor() * 10.);
            for x in [own[0] - 10.3, own[0] + 20.3] {
                for z in [own[2] - 10.3, own[2] + 20.3] {
                    let clip = projection.project_point3(Vec3::new(x, eye[1], z));
                    assert!(clip.x.abs() <= 1. && clip.y.abs() <= 1., "{eye:?}: {clip}");
                    assert!((clip.z - 0.5).abs() < 1e-3);
                }
            }
            let [above, below] = [1., -1.].map(|step| {
                let point = Vec3::from_array(eye) + Vec3::Y * step;
                projection.project_point3(point).z
            });
            assert!(above < below);
        }
    }
}
