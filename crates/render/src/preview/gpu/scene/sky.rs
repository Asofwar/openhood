use anyhow::Result;
use glam::{Mat4, Vec3};
use wgpu::*;

use super::super::{cube_texture_view, upload_srgb_cube_texture};
use super::{resources::uniform, CameraView, COLOR, DEPTH};
use crate::preview::{PreparedCube, SkyGradient};

const CUBE_FACES: usize = 6;
// Four by four cells per face, two triangles per cell.
const STOCK_DOME_VERTICES: u32 = CUBE_FACES as u32 * 4 * 4 * 6;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SkyParameters {
    inverse_view_projection: [[f32; 4]; 4],
    sun_and_bloom: [f32; 4],
    colors: [[f32; 4]; 4],
    yaw_and_clip: [f32; 4],
    view_projection: [[f32; 4]; 4],
    dome_origin: [f32; 4],
}

impl SkyParameters {
    fn new(camera: &CameraView, gradient: SkyGradient, probe_yaw: f32) -> Self {
        let (dome_origin, yaw) = gradient
            .world_dome()
            .map_or(([0.; 4], probe_yaw), |(origin, yaw)| {
                (Vec3::from_array(origin).extend(1.).to_array(), yaw)
            });
        let (sin, cos) = yaw.sin_cos();
        let clip = gradient.minimum_y().filter(|_| camera.depths[1] <= 4_000.);
        Self {
            inverse_view_projection: Mat4::from_cols_array_2d(&camera.matrix)
                .inverse()
                .to_cols_array_2d(),
            sun_and_bloom: Vec3::from_array(gradient.toward_sun())
                .extend(if camera.bloom_high_resolution().is_some() {
                    gradient.bloom_weight()
                } else {
                    1.
                })
                .to_array(),
            colors: gradient.colors().map(|[r, g, b]| [r, g, b, 0.]),
            yaw_and_clip: [
                sin,
                cos,
                clip.unwrap_or(0.),
                u8::from(clip.is_some()) as f32,
            ],
            view_projection: camera.matrix,
            dome_origin,
        }
    }

    fn vertex_count(&self) -> u32 {
        if self.dome_origin[3] != 0. {
            STOCK_DOME_VERTICES
        } else {
            3
        }
    }

    fn buffer(device: &Device) -> Buffer {
        uniform(
            device,
            "Lot sky parameters",
            std::mem::size_of::<Self>() as u64,
        )
    }
}

pub(super) struct SkyPass {
    pipeline: RenderPipeline,
    parameters: Buffer,
    bind_group: BindGroup,
}

impl SkyPass {
    pub fn new(device: &Device) -> Self {
        let pipeline = sky_pipeline(device, "sky_color");
        let parameters = SkyParameters::buffer(device);
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Lot sky gradient"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[BindGroupEntry {
                binding: 0,
                resource: parameters.as_entire_binding(),
            }],
        });
        Self {
            pipeline,
            parameters,
            bind_group,
        }
    }

    pub fn write(&self, queue: &Queue, camera: &CameraView, gradient: SkyGradient) -> u32 {
        let params = SkyParameters::new(camera, gradient, 0.);
        queue.write_buffer(&self.parameters, 0, bytemuck::bytes_of(&params));
        params.vertex_count()
    }

    pub fn draw(&self, pass: &mut RenderPass<'_>, vertex_count: u32) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..vertex_count, 0..1);
    }
}

pub(super) struct SkyReflectionPass {
    pipeline: RenderPipeline,
    faces: [(Buffer, BindGroup); CUBE_FACES],
}

impl SkyReflectionPass {
    pub const PARAMETER_BYTES: u64 = (std::mem::size_of::<SkyParameters>() * CUBE_FACES) as u64;

    pub fn new(device: &Device, queue: &Queue, cube: &PreparedCube) -> Result<Self> {
        let texture = upload_srgb_cube_texture(device, queue, cube)?;
        let view = cube_texture_view(&texture);
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Reflection sky sampler"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let pipeline = sky_pipeline(device, "reflect_sky_color");
        let layout = pipeline.get_bind_group_layout(0);
        // Queue writes for all six faces precede the same submission.
        let faces = std::array::from_fn(|_| {
            let parameters = SkyParameters::buffer(device);
            let bind_group = device.create_bind_group(&BindGroupDescriptor {
                label: Some("Reflection sky"),
                layout: &layout,
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: parameters.as_entire_binding(),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::TextureView(&view),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: BindingResource::Sampler(&sampler),
                    },
                ],
            });
            (parameters, bind_group)
        });
        Ok(Self { pipeline, faces })
    }

    pub fn write_face(
        &self,
        queue: &Queue,
        index: usize,
        camera: &CameraView,
        gradient: SkyGradient,
        probe_yaw: f32,
    ) -> u32 {
        let params = SkyParameters::new(camera, gradient, probe_yaw);
        queue.write_buffer(&self.faces[index].0, 0, bytemuck::bytes_of(&params));
        params.vertex_count()
    }

    pub fn draw_face(&self, pass: &mut RenderPass<'_>, index: usize, vertex_count: u32) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.faces[index].1, &[]);
        pass.draw(0..vertex_count, 0..1);
    }
}

fn sky_pipeline(device: &Device, fragment: &str) -> RenderPipeline {
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("Lot sky"),
        source: ShaderSource::Wgsl(include_str!("sky.wgsl").into()),
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(fragment),
        layout: None,
        vertex: VertexState {
            module: &shader,
            entry_point: Some("sky_vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(false),
            depth_compare: Some(CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: &shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(COLOR.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}
