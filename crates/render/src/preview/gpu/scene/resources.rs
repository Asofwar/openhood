use super::{vertex_entry, vertex_layouts, PreviewRenderer, CASCADES, COLOR, DEPTH, SHADOW_FORMAT};
use wgpu::*;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct LightParameters {
    pub projections: [[[f32; 4]; 4]; CASCADES],
    pub camera_depth: [f32; 4],
    pub toward_light: [f32; 4],
    pub splits: [f32; 4],
    pub blend_starts: [f32; 4],
    pub camera_eye: [f32; 4],
}

pub(super) struct ShadowView {
    pub layer: TextureView,
    pub matrix: Buffer,
    pub bind: BindGroup,
}

pub(super) struct MaterialPipelines {
    pub regular: RenderPipeline,
    pub billboards: RenderPipeline,
    pub terrain: Option<RenderPipeline>,
}

pub(super) struct Resources {
    pub color: MaterialPipelines,
    pub probe_color: MaterialPipelines,
    pub depth: MaterialPipelines,
    pub shadow_views: [ShadowView; CASCADES],
    pub lighting_buffer: Buffer,
    pub lighting: BindGroup,
}

impl Resources {
    pub fn new(device: &Device, preview: &PreviewRenderer, resolution: u32) -> Self {
        let atlas = device.create_texture(&TextureDescriptor {
            label: Some("Lot shadow depth maps"),
            size: Extent3d {
                width: resolution,
                height: resolution,
                depth_or_array_layers: CASCADES as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let scene_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Lot lighting layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX_FRAGMENT,
                    count: None,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(
                            std::mem::size_of::<LightParameters>() as u64
                        ),
                    },
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    count: None,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Depth,
                        view_dimension: TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                },
                BindGroupLayoutEntry {
                    binding: 2,
                    visibility: ShaderStages::FRAGMENT,
                    count: None,
                    ty: BindingType::Sampler(SamplerBindingType::Comparison),
                },
            ],
        });
        let lighting_buffer = uniform(
            device,
            "Lot lighting parameters",
            std::mem::size_of::<LightParameters>() as u64,
        );
        let atlas_view = atlas.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..Default::default()
        });
        let shadow_sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Lot shadow comparison sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            compare: Some(CompareFunction::LessEqual),
            ..Default::default()
        });
        let lighting = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Lot lighting"),
            layout: &scene_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: lighting_buffer.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&atlas_view),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&shadow_sampler),
                },
            ],
        });
        let view_layout = preview.filled.get_bind_group_layout(0);
        let shadow_views = std::array::from_fn(|index| {
            let layer = atlas.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2),
                base_array_layer: index as u32,
                array_layer_count: Some(1),
                ..Default::default()
            });
            let matrix = uniform(device, "Shadow projection", 64);
            let bind = device.create_bind_group(&BindGroupDescriptor {
                label: Some("Shadow projection view"),
                layout: &view_layout,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: matrix.as_entire_binding(),
                }],
            });
            ShadowView {
                layer,
                matrix,
                bind,
            }
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Lot lighting and shadow shaders"),
            source: ShaderSource::Wgsl(
                concat!(
                    include_str!("../../preview.wgsl"),
                    "\n",
                    include_str!("../scene.wgsl")
                )
                .into(),
            ),
        });
        let color_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Lot color pipeline layout"),
            bind_group_layouts: &[
                Some(&view_layout),
                Some(&preview.material_layout),
                Some(&scene_layout),
            ],
            immediate_size: 0,
        });
        let terrain_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Lot terrain color pipeline layout"),
            bind_group_layouts: &[
                Some(&view_layout),
                Some(&preview.material_layout),
                Some(&scene_layout),
                Some(&preview.terrain_paint_layout),
            ],
            immediate_size: 0,
        });
        let depth_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Lot shadow pipeline layout"),
            bind_group_layouts: &[Some(&view_layout), Some(&preview.material_layout)],
            immediate_size: 0,
        });
        let color = scene_pipelines(
            device,
            &color_layout,
            &shader,
            "shaded_scene",
            false,
            Some((&terrain_layout, "shaded_terrain_scene")),
        );
        let probe_color = scene_pipelines(
            device,
            &color_layout,
            &shader,
            "shaded_probe",
            false,
            Some((&terrain_layout, "shaded_terrain_probe")),
        );
        let depth = scene_pipelines(device, &depth_layout, &shader, "shadow_caster", true, None);
        Self {
            color,
            probe_color,
            depth,
            shadow_views,
            lighting_buffer,
            lighting,
        }
    }
}

fn uniform(device: &Device, label: &str, size: u64) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some(label),
        size,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn scene_pipelines(
    device: &Device,
    layout: &PipelineLayout,
    shader: &ShaderModule,
    entry: &str,
    depth_only: bool,
    terrain: Option<(&PipelineLayout, &str)>,
) -> MaterialPipelines {
    MaterialPipelines {
        regular: scene_pipeline(
            device,
            layout,
            shader,
            (entry, vertex_entry(false)),
            depth_only,
            false,
        ),
        billboards: scene_pipeline(
            device,
            layout,
            shader,
            (entry, vertex_entry(true)),
            depth_only,
            true,
        ),
        terrain: terrain.map(|(layout, entry)| {
            scene_pipeline(
                device,
                layout,
                shader,
                (entry, "terrain_vertex"),
                false,
                false,
            )
        }),
    }
}

fn scene_pipeline(
    device: &Device,
    layout: &PipelineLayout,
    shader: &ShaderModule,
    (entry, vertex): (&str, &str),
    depth_only: bool,
    billboards: bool,
) -> RenderPipeline {
    let color = [Some(COLOR.into())];
    let (format, targets, bias) = if depth_only {
        (
            SHADOW_FORMAT,
            &[][..],
            DepthBiasState {
                constant: 2,
                slope_scale: 2.,
                clamp: 0.,
            },
        )
    } else {
        (DEPTH, &color[..], DepthBiasState::default())
    };
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers: &vertex_layouts(billboards),
        },
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias,
        }),
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}
