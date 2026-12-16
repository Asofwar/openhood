//! Transparent private camera pass for the interaction menu.
use super::*;

/// First four lights are evaluated per pixel, the last four per vertex.
/// RGB includes the authored intensity. Unused rows are zero.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HeadLights {
    pub directions: [[f32; 4]; 8],
    pub colors: [[f32; 4]; 8],
}

/// The original and posed vertices must refer to the same indexed mesh.
pub struct HeadDraw<'a> {
    pub mesh: &'a GpuMesh,
    pub skin: &'a Skinning,
    /// Negative skips the interaction-menu cut for normal CAS scenes.
    pub radius: f32,
    pub fade_y: f32,
    pub fade_z: f32,
    pub pet: bool,
    pub lights: Option<&'a BindGroup>,
}

pub struct HeadPipeline {
    pipeline: RenderPipeline,
    lights: BindGroup,
    light_layout: BindGroupLayout,
}

impl HeadPipeline {
    /// Reuse the character material bindings and the preview camera uniform.
    pub fn new(device: &Device, renderer: &PreviewRenderer, lights: &HeadLights) -> Self {
        let light_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Menu lighting"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(size_of::<HeadLights>() as u64),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Menu scene"),
            bind_group_layouts: &[
                Some(&renderer.view_layout),
                Some(&renderer.material_layout),
                Some(&light_layout),
            ],
            immediate_size: 0,
        });
        let lights = Self::bind(device, &light_layout, lights);
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Menu scene"),
            source: ShaderSource::Wgsl(include_str!("heads.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Isolate Sim head"),
            layout: Some(&layout),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[
                    vertex_layouts(false)[0].clone(),
                    Some(VertexBufferLayout {
                        array_stride: size_of::<Vertex>() as u64,
                        step_mode: VertexStepMode::Vertex,
                        attributes: &vertex_attr_array![3 => Float32x3],
                    }),
                    Some(VertexBufferLayout {
                        array_stride: size_of::<[f32; 4]>() as u64,
                        step_mode: VertexStepMode::Instance,
                        attributes: &vertex_attr_array![4 => Float32x4],
                    }),
                ],
            },
            primitive: Default::default(),
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(COLOR.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            lights,
            light_layout,
        }
    }

    fn bind(device: &Device, light_layout: &BindGroupLayout, lights: &HeadLights) -> BindGroup {
        let uniform = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Menu light rig"),
            contents: bytemuck::bytes_of(lights),
            usage: BufferUsages::UNIFORM,
        });
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("Menu light rig"),
            layout: light_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        })
    }

    /// Profiles share one pipeline. Bind each profile at most once per scene.
    pub fn bind_lights(&self, device: &Device, lights: &HeadLights) -> BindGroup {
        Self::bind(device, &self.light_layout, lights)
    }

    /// Render all attachments into one independent depth buffer.
    pub fn draw(
        &self,
        renderer: &PreviewRenderer,
        (device, queue): (&Device, &Queue),
        target: &RenderTarget,
        camera: &CameraView,
        actors: &[HeadDraw<'_>],
    ) -> Result<()> {
        ensure!(!actors.is_empty(), "empty head scene");
        let mut masks = Vec::with_capacity(actors.len());
        for actor in actors {
            ensure!(
                actor.mesh.vertex.size() == actor.skin.source().size(),
                "mismatched head mesh"
            );
            let mask = [
                actor.radius,
                actor.fade_y,
                actor.fade_z,
                f32::from(actor.pet),
            ];
            ensure!(mask.iter().all(|v| v.is_finite()), "invalid head mask");
            masks.push(mask);
        }
        let params = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Head masks"),
            contents: bytemuck::cast_slice(&masks),
            usage: BufferUsages::VERTEX,
        });
        renderer.write_camera(queue, camera, 0.);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("Private Sim scene"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::TRANSPARENT),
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
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &renderer.view, &[]);
            pass.set_vertex_buffer(2, params.slice(..));
            for (index, actor) in actors.iter().enumerate() {
                pass.set_bind_group(2, actor.lights.unwrap_or(&self.lights), &[]);
                let instance = u32::try_from(index)?;
                let mesh = actor.mesh;
                pass.set_vertex_buffer(0, actor.skin.vertices().slice(..));
                pass.set_vertex_buffer(1, actor.skin.source().slice(..));
                pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
                for (part, range) in mesh.draws.iter().enumerate() {
                    if mesh.has_solid_part(part) {
                        pass.set_bind_group(1, renderer.solid_binding(mesh, part, false), &[]);
                        pass.draw_indexed(range.clone(), 0, instance..instance + 1);
                    }
                }
            }
        }
        queue.submit([encoder.finish()]);
        Ok(())
    }
}
