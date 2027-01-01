//! Lot floor marks share the scene projection, probe and gamma settings.
use anyhow::{ensure, Context, Result};
use wgpu::{util::DeviceExt, *};

use super::super::samples::SampledDevice;
use super::{SceneRenderer, COLOR, DEPTH};
use crate::preview::gpu::{
    world_terrain::{array_texture, write_slice},
    GpuImage,
};

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BurntVertex {
    pub position: [f32; 3],
    pub light_uv: [f32; 2],
    /// Linear ambient RGB, followed by 1 for room lighting or 0 for sunlight.
    /// Seasonal overlays use -1 for leaves, -2 for snow, -3 for multicolor
    /// and -4 for solid roof lights. Editor grid sectors use -5.
    pub room: [f32; 4],
}

pub struct BurntMaterial {
    stain: TextureView,
    layers: Option<[TextureView; 2]>,
    noise: TextureView,
    detail: Sampler,
    mask: Sampler,
}

impl BurntMaterial {
    /// Both detail samplers read the stored channels directly, including the
    /// authored mip chain. In particular the noise texture is a luminance DDS.
    pub fn from_dds(gpu: (&Device, &Queue), stain: &[u8], noise: &[u8]) -> Result<Self> {
        Self::upload(gpu, stain, noise, None)
    }

    /// Falling leaves have three authored coverage stages, sampled with a
    /// shared mask. Keep a single set of the textures across density updates.
    pub fn from_leaves(
        gpu: (&Device, &Queue),
        [thin, middle, dense]: [&[u8]; 3],
        noise: &[u8],
    ) -> Result<Self> {
        Self::upload(gpu, thin, noise, Some([middle, dense]))
    }

    fn upload(
        (device, queue): (&Device, &Queue),
        stain: &[u8],
        noise: &[u8],
        layers: Option<[&[u8]; 2]>,
    ) -> Result<Self> {
        let texture = |data: &[u8]| -> Result<TextureView> {
            let image = oh_formats::texture::parse(data)?;
            let levels = image.mips();
            let (w, h) = levels
                .first()
                .context("missing floor texture")?
                .dimensions();
            ensure!(
                image.face_count() == 1 && w.max(h) <= device.limits().max_texture_dimension_2d,
                "invalid floor texture dimensions"
            );
            let target = array_texture(
                device,
                "Burnt floor detail",
                [w, h],
                1,
                levels.len().try_into()?,
                TextureFormat::Rgba8Unorm,
            );
            for (level, mip) in levels.iter().enumerate() {
                let (width, height) = mip.dimensions();
                write_slice(
                    queue,
                    &target,
                    level as u32,
                    0,
                    [width, height],
                    width * 4,
                    &image.to_rgba8(level)?,
                );
            }
            Ok(target.create_view(&Default::default()))
        };
        let linear = SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        };
        Ok(Self {
            stain: texture(stain)?,
            layers: match layers {
                Some([a, b]) => Some([texture(a)?, texture(b)?]),
                None => None,
            },
            noise: texture(noise)?,
            mask: device.create_sampler(&linear),
            detail: device.create_sampler(&SamplerDescriptor {
                address_mode_u: AddressMode::Repeat,
                address_mode_v: AddressMode::Repeat,
                mipmap_filter: MipmapFilterMode::Linear,
                ..linear
            }),
        })
    }
}

/// The visible parts of one level and its mutable coverage texture.
pub struct BurntFloor {
    vertices: Buffer,
    count: u32,
    bindings: BindGroup,
    mask: Texture,
}

impl BurntFloor {
    pub fn write_mask(&self, queue: &Queue, mask: &[u8; 4096]) {
        write_slice(queue, &self.mask, 0, 0, [64, 64], 64, mask);
    }

    pub(super) fn draw(&self, pass: &mut RenderPass<'_>) {
        pass.set_bind_group(1, &self.bindings, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..self.count, 0..1);
    }
}

impl SceneRenderer {
    pub fn burnt_floor(
        &self,
        device: &Device,
        material: &BurntMaterial,
        vertices: &[BurntVertex],
        lightmap: Option<&GpuImage>,
    ) -> Result<BurntFloor> {
        ensure!(
            !vertices.is_empty() && vertices.len().is_multiple_of(3),
            "invalid floor triangles"
        );
        ensure!(
            lightmap.is_some() || vertices.iter().all(|v| v.room[3] <= 0.),
            "missing interior floor light map"
        );
        let mask = array_texture(device, "Burn mask", [64, 64], 1, 1, TextureFormat::R8Unorm);
        let mask_view = mask.create_view(&Default::default());
        let entry = |binding, resource| BindGroupEntry { binding, resource };
        let bindings = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Burnt floor"),
            layout: &self.resources.burnt.get_bind_group_layout(1),
            entries: &[
                entry(0, BindingResource::TextureView(&material.stain)),
                entry(1, BindingResource::Sampler(&material.detail)),
                entry(5, BindingResource::Sampler(&material.mask)),
                entry(
                    6,
                    BindingResource::TextureView(lightmap.map_or(&mask_view, |m| &m.view)),
                ),
                entry(8, BindingResource::TextureView(&material.noise)),
                entry(9, BindingResource::TextureView(&mask_view)),
                entry(
                    10,
                    BindingResource::TextureView(
                        material
                            .layers
                            .as_ref()
                            .map_or(&material.stain, |maps| &maps[0]),
                    ),
                ),
                entry(
                    11,
                    BindingResource::TextureView(
                        material
                            .layers
                            .as_ref()
                            .map_or(&material.stain, |maps| &maps[1]),
                    ),
                ),
            ],
        });
        let vertices_buffer = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Burnt floor triangles"),
            contents: bytemuck::cast_slice(vertices),
            usage: BufferUsages::VERTEX,
        });
        Ok(BurntFloor {
            vertices: vertices_buffer,
            count: vertices.len().try_into()?,
            bindings,
            mask,
        })
    }
}

pub(super) fn pipeline(
    device: &SampledDevice<'_>,
    shader: &ShaderModule,
    view: &BindGroupLayout,
    lighting: &BindGroupLayout,
) -> RenderPipeline {
    let material = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("Burnt floor material"),
        entries: &[0, 1, 5, 6, 8, 9, 10, 11].map(|binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: if matches!(binding, 1 | 5) {
                BindingType::Sampler(SamplerBindingType::Filtering)
            } else {
                BindingType::Texture {
                    multisampled: false,
                    view_dimension: TextureViewDimension::D2,
                    sample_type: TextureSampleType::Float { filterable: true },
                }
            },
            count: None,
        }),
    });
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("Burnt floor layout"),
        bind_group_layouts: &[Some(view), Some(&material), Some(lighting)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("Burnt floor"),
        layout: Some(&layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some("burnt_vertex"),
            compilation_options: Default::default(),
            buffers: &[Some(VertexBufferLayout {
                array_stride: std::mem::size_of::<BurntVertex>() as u64,
                step_mode: VertexStepMode::Vertex,
                attributes: &vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4],
            })],
        },
        primitive: PrimitiveState {
            cull_mode: Some(Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(false),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some("shade_burnt"),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format: COLOR,
                blend: Some(BlendState::ALPHA_BLENDING),
                write_mask: ColorWrites::COLOR,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
