//! The atlas is a multiplicative decal, never a diffuse color or a depth caster.
use super::{
    material_binding, vertex_layouts, GpuMaterials, GpuMesh, InstanceDraw, PreparedMesh,
    PreviewRenderer, SampledDevice, SurfacePipelines, COLOR, DEPTH,
};
use wgpu::*;

pub(super) struct Part {
    pub(super) ordinal: usize,
    binding: Option<BindGroup>,
}

pub(super) fn pipeline(
    device: &SampledDevice<'_>,
    view: &BindGroupLayout,
    material: &BindGroupLayout,
    camera: &BindGroupLayout,
) -> RenderPipeline {
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("DropShadow atlas shader"),
        source: ShaderSource::Wgsl(include_str!("drop_shadow.wgsl").into()),
    });
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("DropShadow atlas layout"),
        bind_group_layouts: &[Some(view), Some(material), Some(camera)],
        immediate_size: 0,
    });
    let multiply = |src_factor| BlendComponent {
        src_factor,
        dst_factor: BlendFactor::Zero,
        operation: BlendOperation::Add,
    };
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("DropShadow atlas modulation"),
        layout: Some(&layout),
        vertex: VertexState {
            module: &shader,
            entry_point: Some("project"),
            compilation_options: Default::default(),
            buffers: &vertex_layouts(false),
        },
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(false),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: &shader,
            entry_point: Some("modulate"),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format: COLOR,
                blend: Some(BlendState {
                    color: multiply(BlendFactor::Dst),
                    alpha: multiply(BlendFactor::DstAlpha),
                }),
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl PreviewRenderer {
    pub(super) fn bind_drop_shadows(
        &self,
        device: &Device,
        mesh: &PreparedMesh,
        materials: &GpuMaterials,
        images: &[Option<usize>],
    ) -> Vec<Part> {
        mesh.drop_shadows
            .iter()
            .map(|&ordinal| {
                let binding = images[ordinal].map(|slot| {
                    let texture = materials.bindings[slot].view.texture();
                    let atlas = texture.create_view(&TextureViewDescriptor {
                        label: Some("DropShadow raw atlas"),
                        format: Some(texture.format().remove_srgb_suffix()),
                        ..Default::default()
                    });
                    material_binding(
                        device,
                        &self.material_layout,
                        (&self.sampler, &self.bloom_sampler),
                        (&atlas, &self.neutral_view),
                        &self.no_bloom,
                    )
                });
                Part { ordinal, binding }
            })
            .collect()
    }

    pub(super) fn draw_drop_shadows(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: &SurfacePipelines,
        (mesh, parts, instances): (&GpuMesh, Option<&[usize]>, InstanceDraw),
    ) {
        if mesh.drop_shadows.is_empty() {
            return;
        }
        pass.set_pipeline(&pipelines.drop_shadow);
        pass.set_bind_group(2, &self.mirrors.camera, &[]);
        pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
        for part in &mesh.drop_shadows {
            if let Some(binding) = &part.binding {
                if parts.is_none_or(|parts| parts.contains(&part.ordinal)) {
                    pass.set_bind_group(1, binding, &[]);
                    instances.encode(pass, &mesh.draws[part.ordinal]);
                }
            }
        }
    }
}
