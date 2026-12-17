//! Unlit world-space overlays. They use the same projection as the scene and
//! render after postprocessing, without a readback or an additional target.
use super::*;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Point {
    position: [f32; 3],
    rgba: [u8; 4],
}

impl PreviewRenderer {
    /// Draw lot-local segments with packed ARGB colors over the finished scene.
    pub fn draw_debug_lines(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        camera: &CameraView,
        lines: &[([[f32; 3]; 2], u32)],
    ) {
        if lines.is_empty() {
            return;
        }
        let pipeline = self
            .debug_lines
            .get_or_init(|| line_pipeline(device, &self.view_layout));
        self.write_camera(queue, camera, 0.);
        // Keep temporary uploads small even for a full navigation mesh.
        let mut points = Vec::with_capacity(2 * lines.len().min(16384));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("World debug overlay"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.view, &[]);
            for chunk in lines.chunks(16384) {
                points.clear();
                for &(ends, argb) in chunk {
                    let [a, r, g, b] = argb.to_be_bytes();
                    points.extend(ends.map(|position| Point {
                        position,
                        rgba: [r, g, b, a],
                    }));
                }
                let buffer = device.create_buffer_init(&util::BufferInitDescriptor {
                    label: Some("Debug line vertices"),
                    contents: bytemuck::cast_slice(&points),
                    usage: BufferUsages::VERTEX,
                });
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..points.len() as u32, 0..1);
            }
        }
        queue.submit([encoder.finish()]);
    }
}

fn line_pipeline(device: &Device, view: &BindGroupLayout) -> RenderPipeline {
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("Debug line projection"),
        bind_group_layouts: &[Some(view)],
        immediate_size: 0,
    });
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("Debug line shader"),
        source: ShaderSource::Wgsl(include_str!("debug_lines.wgsl").into()),
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("Debug lines"),
        layout: Some(&layout),
        vertex: VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[Some(VertexBufferLayout {
                array_stride: std::mem::size_of::<Point>() as u64,
                step_mode: VertexStepMode::Vertex,
                attributes: &vertex_attr_array![0 => Float32x3, 1 => Unorm8x4],
            })],
        },
        primitive: PrimitiveState {
            topology: PrimitiveTopology::LineList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: &shader,
            entry_point: Some("fragment"),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format: COLOR,
                blend: Some(BlendState::ALPHA_BLENDING),
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
