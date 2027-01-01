//! Swarm sprites that show the scene behind them, bent by a normal map. They
//! keep their place among the other sprites and share the snapshot of the frame.
use super::{ParticlePass, TextureKey, Vertex};
use crate::preview::gpu::samples::SampledDevice;
use crate::preview::gpu::scene::{COLOR, DEPTH};
use crate::preview::gpu::{CameraView, GpuCube, PreviewRenderer};
use crate::preview::{PixelLayout, PreparedCube, PreparedTexture};
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use std::{collections::BTreeMap, sync::Arc};
use wgpu::{util::DeviceExt, *};

/// The normal map and the numbers of a refractive sprite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParticleFluid {
    pub normal: TextureKey,
    /// Nothing is drawn where the alpha of the image and the sprite is below.
    pub alpha_cutoff: f32,
    /// Scales the distortion together with `distortion`.
    pub opacity: f32,
    pub distortion: f32,
    /// Strength of the reflection and the glint, not of the refraction.
    pub highlight: f32,
    pub edge_darkening: f32,
    pub multiply: f32,
    pub add: f32,
    /// Direction toward the light in the lot, and its color.
    pub light: ([f32; 3], [f32; 3]),
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Row {
    bend: [f32; 4],
    tone: [f32; 4],
    toward_light: [f32; 4],
    light_color: [f32; 4],
}

impl ParticleFluid {
    fn row(&self) -> Row {
        let wide = |[x, y, z]: [f32; 3]| [x, y, z, 0.];
        Row {
            bend: [
                self.alpha_cutoff,
                self.opacity,
                self.distortion,
                self.highlight,
            ],
            tone: [self.edge_darkening, self.multiply, self.add, 0.],
            toward_light: wide(self.light.0),
            light_color: wide(self.light.1),
        }
    }
}

/// Images and numbers of the refractive sprites of one prepared frame.
#[derive(Default)]
pub(super) struct Materials {
    layout: Option<BindGroupLayout>,
    images: BTreeMap<(TextureKey, TextureKey), BindGroup>,
    rows: Vec<Row>,
    buffer: Option<Buffer>,
}

fn layout(device: &Device) -> BindGroupLayout {
    let entry = |binding, ty| BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    let texture = BindingType::Texture {
        sample_type: TextureSampleType::Float { filterable: true },
        view_dimension: TextureViewDimension::D2,
        multisampled: false,
    };
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("Refractive sprite images"),
        entries: &[
            entry(0, texture),
            entry(1, BindingType::Sampler(SamplerBindingType::Filtering)),
            entry(2, texture),
        ],
    })
}

impl Materials {
    /// Forgets the draws of the last frame and the images this one lacks.
    pub fn begin(&mut self, images: &BTreeMap<TextureKey, PreparedTexture>) {
        self.rows.clear();
        self.images.retain(|(diffuse, normal), _| {
            images.contains_key(diffuse) && images.contains_key(normal)
        });
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn load(
        &mut self,
        (device, queue): (&Device, &Queue),
        sampler: &Sampler,
        (key, diffuse): (TextureKey, &PreparedTexture),
        (normal_key, normal): (TextureKey, &PreparedTexture),
    ) {
        let layout = self.layout.get_or_insert_with(|| layout(device));
        self.images.entry((key, normal_key)).or_insert_with(|| {
            // The shader works on linear colors for every target.
            let [diffuse, normal] = [(diffuse, true), (normal, false)].map(|(image, srgb)| {
                crate::gpu_texture::upload_levels(device, queue, image, srgb, &[])
                    .create_view(&Default::default())
            });
            let resources = [
                BindingResource::TextureView(&diffuse),
                BindingResource::Sampler(sampler),
                BindingResource::TextureView(&normal),
            ];
            let entries: Vec<_> = (0..)
                .zip(resources)
                .map(|(binding, resource)| BindGroupEntry { binding, resource })
                .collect();
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("Refractive sprite"),
                layout,
                entries: &entries,
            })
        });
    }

    /// Stores the numbers of each draw, in draw order.
    pub fn finish<'a>(
        &mut self,
        device: &Device,
        queue: &Queue,
        draws: impl Iterator<Item = &'a ParticleFluid>,
    ) {
        self.rows.extend(draws.map(ParticleFluid::row));
        if self.rows.is_empty() {
            return;
        }
        let bytes = bytemuck::cast_slice(&self.rows);
        match &self.buffer {
            Some(buffer) if buffer.size() >= bytes.len() as u64 => {
                queue.write_buffer(buffer, 0, bytes);
            }
            _ => {
                self.buffer = Some(device.create_buffer_init(&util::BufferInitDescriptor {
                    label: Some("Refractive sprite numbers"),
                    contents: bytes,
                    usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                }));
            }
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    yaw_bloom: [f32; 4],
    linear: [f32; 4],
}

/// The pipeline, made in the first frame that shows such a sprite.
pub(in crate::preview::gpu::scene) struct FluidPass {
    pipeline: RenderPipeline,
    uniform: Buffer,
    view: BindGroup,
    /// Reflects nothing, for a view without any probe.
    dark: Arc<GpuCube>,
}

/// What the sprites of one scene draw share.
pub(in crate::preview::gpu::scene) struct View<'a> {
    pub pass: &'a FluidPass,
    pub cube: Option<&'a GpuCube>,
    pub snapshot: &'a BindGroup,
}

impl FluidPass {
    pub fn new(
        (device, queue): (&SampledDevice<'_>, &Queue),
        preview: &PreviewRenderer,
        snapshot: &BindGroupLayout,
    ) -> Result<Self> {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Refractive Swarm sprite"),
            source: ShaderSource::Wgsl(include_str!("fluid.wgsl").into()),
        });
        let view_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Refractive sprite view layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(size_of::<Uniform>() as u64),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Refractive sprite layout"),
            bind_group_layouts: &[
                Some(&layout(device)),
                Some(&preview.mirrors.cube_layout),
                Some(snapshot),
                Some(&view_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Refractive Swarm sprites"),
            layout: Some(&layout),
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(ParticlePass::vertex_layout()),
                    Some(VertexBufferLayout {
                        array_stride: size_of::<Row>() as u64,
                        step_mode: VertexStepMode::Instance,
                        attributes: &vertex_attr_array![
                            4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4
                        ],
                    }),
                ],
            },
            primitive: PrimitiveState::default(),
            // Whether the original stores the depth is not known. No other
            // sprite that lies over the solid scene does.
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(false),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(COLOR.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&BufferDescriptor {
            label: Some("Refractive sprite view"),
            size: size_of::<Uniform>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Refractive sprite view"),
            layout: &view_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let dark = PreparedCube {
            faces: std::array::from_fn(|_| {
                vec![PreparedTexture {
                    size: [1; 2],
                    row_pitch: 4,
                    layout: PixelLayout::Rgba8,
                    data: vec![0, 0, 0, 255],
                }]
            }),
        };
        Ok(Self {
            pipeline,
            uniform,
            view,
            dark: preview.upload_cube(device, queue, &dark)?,
        })
    }

    pub fn prepare(&self, queue: &Queue, camera: &CameraView, [sin, cos]: [f32; 2]) {
        let flag = |on: bool| f32::from(u8::from(on));
        let uniform = Uniform {
            yaw_bloom: [
                sin,
                cos,
                camera.bloom_ramp[0].max(0.),
                flag(camera.bloom_high_resolution().is_some()),
            ],
            linear: [flag(camera.gamma_curve().is_some()), 0., 0., 0.],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
    }
}

impl View<'_> {
    /// Binds everything except the vertices of the sprites.
    pub(super) fn bind(
        &self,
        pass: &mut RenderPass<'_>,
        materials: &Materials,
        key: (TextureKey, TextureKey),
    ) -> Result<()> {
        let rows = materials.buffer.as_ref().context("missing sprite rows")?;
        pass.set_pipeline(&self.pass.pipeline);
        pass.set_bind_group(0, &materials.images[&key], &[]);
        pass.set_bind_group(1, &self.cube.unwrap_or(&self.pass.dark).0, &[]);
        pass.set_bind_group(2, self.snapshot, &[]);
        pass.set_bind_group(3, &self.pass.view, &[]);
        pass.set_vertex_buffer(1, rows.slice(..));
        Ok(())
    }
}

/// Whether all corners lie outside the same side of the picture.
pub(super) fn out_of_view(corners: &[Vertex]) -> bool {
    let all = |outside: fn([f32; 4]) -> bool| corners.iter().all(|v| outside(v.clip));
    all(|[x, _, _, w]| x < -w)
        || all(|[x, _, _, w]| x > w)
        || all(|[_, y, _, w]| y < -w)
        || all(|[_, y, _, w]| y > w)
        || all(|[.., w]| w <= 0.)
}
