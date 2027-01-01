//! The water of pools. It shows the lit scene below it, bent by the ripples,
//! with the sun and the sky mirrored on top.
use super::super::samples::SampledDevice;
use super::{vertex_layouts, CameraView, GpuCube, GpuMesh, PreviewRenderer, COLOR, DEPTH};
use crate::preview::gpu::sea::{SeaSurface, WaterKind};
use crate::preview::gpu::world_terrain::{plan_colors, upload_rgba_texture};
use crate::preview::gpu::{cube_texture_view, upload_srgb_cube_texture};
use crate::preview::{PreparedCube, PreparedTexture};
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use wgpu::*;

/// The ripples and the sky of the water, with all their mip levels.
pub struct PoolMaterialSource<'a> {
    /// Two normal maps with X in red, Z in green and the upward axis in blue.
    pub ripples: [&'a [PreparedTexture]; 2],
    /// How strongly each part of the sky shows, in red.
    pub sky: &'a PreparedCube,
}

/// The uploaded material, shared by the pools of a lot.
#[derive(Clone)]
pub struct PoolMaterial {
    binding: BindGroup,
    view: Buffer,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    /// The camera, then the seconds the ripples have run.
    eye: [f32; 4],
    /// Then 1 for a target that holds linear colors.
    toward_sun: [f32; 4],
    sun_color: [f32; 4],
    /// The sine and cosine of the lot's heading, then 1 for a target whose
    /// alpha is the bloom mask, then 1 while it rains.
    yaw_bloom: [f32; 4],
}

pub(in crate::preview::gpu) fn layout(device: &Device) -> BindGroupLayout {
    let entry = |binding, visibility, ty| BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    };
    let texture = |view_dimension| BindingType::Texture {
        sample_type: TextureSampleType::Float { filterable: true },
        view_dimension,
        multisampled: false,
    };
    let sampler = BindingType::Sampler(SamplerBindingType::Filtering);
    let flat = texture(TextureViewDimension::D2);
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("Pool water layout"),
        entries: &[
            entry(0, ShaderStages::FRAGMENT, flat),
            entry(1, ShaderStages::FRAGMENT, flat),
            entry(2, ShaderStages::FRAGMENT, sampler),
            entry(
                3,
                ShaderStages::FRAGMENT,
                texture(TextureViewDimension::Cube),
            ),
            entry(4, ShaderStages::FRAGMENT, sampler),
            entry(6, ShaderStages::FRAGMENT, flat),
            entry(
                5,
                ShaderStages::VERTEX_FRAGMENT,
                BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(size_of::<Uniform>() as u64),
                },
            ),
        ],
    })
}

impl PreviewRenderer {
    pub fn upload_pool_material(
        &self,
        device: &Device,
        queue: &Queue,
        source: &PoolMaterialSource<'_>,
    ) -> Result<PoolMaterial> {
        let mut ripples = Vec::with_capacity(2);
        for mips in source.ripples {
            let plan = plan_colors(&device.limits(), std::iter::once(mips), true)?;
            let texture = upload_rgba_texture(
                device,
                queue,
                &plan,
                std::iter::once(mips),
                "Pool ripples",
                TextureFormat::Rgba8Unorm,
            );
            ripples.push(texture.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2),
                ..Default::default()
            }));
        }
        let sky = cube_texture_view(&upload_srgb_cube_texture(device, queue, source.sky)?);
        let [repeat, clamp] = [AddressMode::Repeat, AddressMode::ClampToEdge].map(|mode| {
            device.create_sampler(&SamplerDescriptor {
                label: Some("Pool sampler"),
                address_mode_u: mode,
                address_mode_v: mode,
                address_mode_w: mode,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..Default::default()
            })
        });
        let view = device.create_buffer(&BufferDescriptor {
            label: Some("Pool view"),
            size: size_of::<Uniform>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let resources = [
            BindingResource::TextureView(&ripples[0]),
            BindingResource::TextureView(&ripples[1]),
            BindingResource::Sampler(&repeat),
            BindingResource::TextureView(&sky),
            BindingResource::Sampler(&clamp),
            view.as_entire_binding(),
            BindingResource::TextureView(self.rain_rings.normals()),
        ];
        let entries: Vec<_> = (0..)
            .zip(resources)
            .map(|(binding, resource)| BindGroupEntry { binding, resource })
            .collect();
        let binding = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Pool water"),
            layout: &self.pool_layout,
            entries: &entries,
        });
        Ok(PoolMaterial { binding, view })
    }
}

impl GpuMesh {
    /// Makes the mesh the water of a pool. Its texture coordinates carry world
    /// XZ in metres and normal X is 1 indoors. No pick stops at it.
    pub fn set_pool_water(&mut self, material: &PoolMaterial) {
        self.sea_surface = Some(SeaSurface {
            binding: material.binding.clone(),
            kind: WaterKind::Pool(material.view.clone()),
            colors: None,
        });
    }
}

/// What one scene draw shares between its pools.
pub(super) struct View<'a> {
    pub camera: &'a CameraView,
    pub toward_sun: Vec3,
    pub yaw: [f32; 2],
    pub seconds: f32,
    pub linear: bool,
    pub bloom: bool,
    pub raining: bool,
}

impl View<'_> {
    fn uniform(&self) -> Uniform {
        let flag = |on: bool| f32::from(u8::from(on));
        let [sin, cos] = self.yaw;
        let light = self.camera.water_light;
        let sun = light.map_or(self.toward_sun, |light| light.toward_light.into());
        let glint = light.map_or(self.camera.sun_color(), |light| light.glint);
        let toward_sun = Vec3::new(cos * sun.x + sin * sun.z, sun.y, cos * sun.z - sin * sun.x);
        Uniform {
            eye: Vec3::from_array(self.camera.eye())
                .extend(self.seconds)
                .to_array(),
            toward_sun: toward_sun.extend(flag(self.linear)).to_array(),
            sun_color: Vec3::from_array(glint).extend(0.).to_array(),
            yaw_bloom: [sin, cos, flag(self.bloom), flag(self.raining)],
        }
    }
}

pub(super) struct PoolPass {
    pipeline: RenderPipeline,
}

impl PoolPass {
    pub fn new(
        device: &SampledDevice<'_>,
        preview: &PreviewRenderer,
        snapshot: &BindGroupLayout,
    ) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Pool water"),
            source: ShaderSource::Wgsl(
                concat!(
                    include_str!("../../preview.wgsl"),
                    "\n",
                    include_str!("pools.wgsl")
                )
                .into(),
            ),
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Pool layout"),
            bind_group_layouts: &[
                Some(&preview.view_layout),
                Some(&preview.mirrors.cube_layout),
                Some(snapshot),
                Some(&preview.pool_layout),
            ],
            immediate_size: 0,
        });
        let [vertices, ..] = vertex_layouts(false);
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Pool water"),
            layout: Some(&layout),
            vertex: VertexState {
                module: &shader,
                entry_point: Some("pool_vertex"),
                compilation_options: Default::default(),
                buffers: &[vertices],
            },
            primitive: PrimitiveState::default(),
            // A ghost in the pool is drawn later and stays visible.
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
                entry_point: Some("shaded_pool"),
                compilation_options: Default::default(),
                targets: &[Some(COLOR.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline }
    }

    pub fn prepare(&self, queue: &Queue, pools: &[(&GpuMesh, &SeaSurface)], view: &View<'_>) {
        let uniform = view.uniform();
        for (_, surface) in pools {
            if let WaterKind::Pool(buffer) = &surface.kind {
                queue.write_buffer(buffer, 0, bytemuck::bytes_of(&uniform));
            }
        }
    }

    pub fn draw(
        &self,
        pass: &mut RenderPass<'_>,
        preview: &PreviewRenderer,
        (cube, snapshot): (&GpuCube, &BindGroup),
        pools: &[(&GpuMesh, &SeaSurface)],
    ) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &preview.view, &[]);
        pass.set_bind_group(1, &cube.0, &[]);
        pass.set_bind_group(2, snapshot, &[]);
        for (mesh, surface) in pools {
            pass.set_bind_group(3, &surface.binding, &[]);
            pass.set_vertex_buffer(0, mesh.vertex.slice(..));
            pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
            for draw in &mesh.draws {
                pass.draw_indexed(draw.clone(), 0, 0..1);
            }
        }
    }
}
