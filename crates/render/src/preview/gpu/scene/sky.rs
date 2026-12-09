use glam::{Mat4, Vec3};
use wgpu::*;

use super::{resources::uniform, CameraView, COLOR, DEPTH};
use crate::preview::SkyGradient;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SkyParameters {
    inverse_view_projection: [[f32; 4]; 4],
    toward_sun: [f32; 4],
    colors: [[f32; 4]; 4],
}

pub(super) struct SkyPass {
    pipeline: RenderPipeline,
    parameters: Buffer,
    bind_group: BindGroup,
}

impl SkyPass {
    pub fn new(device: &Device) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Lot sky gradient"),
            source: ShaderSource::Wgsl(include_str!("sky.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Lot sky gradient"),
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
                entry_point: Some("sky_color"),
                compilation_options: Default::default(),
                targets: &[Some(COLOR.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let parameters = uniform(
            device,
            "Lot sky parameters",
            std::mem::size_of::<SkyParameters>() as u64,
        );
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

    pub fn write(&self, queue: &Queue, camera: &CameraView, gradient: SkyGradient) {
        let params = SkyParameters {
            inverse_view_projection: Mat4::from_cols_array_2d(&camera.matrix)
                .inverse()
                .to_cols_array_2d(),
            toward_sun: Vec3::from_array(gradient.toward_sun())
                .extend(0.)
                .to_array(),
            colors: gradient.colors().map(|[r, g, b]| [r, g, b, 0.]),
        };
        queue.write_buffer(&self.parameters, 0, bytemuck::bytes_of(&params));
    }

    pub fn draw(&self, pass: &mut RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
