use wgpu::{util::DeviceExt, *};

use super::COLOR;
use crate::gpu_texture::image;

pub(super) struct Bloom {
    layout: BindGroupLayout,
    sampler: Sampler,
    copy: RenderPipeline,
    extract: RenderPipeline,
    horizontal: RenderPipeline,
    vertical: RenderPipeline,
    add: RenderPipeline,
    targets: Option<BloomTargets>,
}

struct BloomTargets {
    a: TextureView,
    b: TextureView,
    size_b: [u32; 2],
    scene_to_b: BindGroup,
    b_to_a: BindGroup,
    a_to_b: BindGroup,
    b_to_scene: BindGroup,
}

impl Bloom {
    pub fn new(device: &Device) -> Self {
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Lot bloom bindings"),
            entries: &[
                layout_entry(
                    0,
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                layout_entry(1, BindingType::Sampler(SamplerBindingType::Filtering)),
                layout_entry(
                    2,
                    BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(16),
                    },
                ),
            ],
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Lot bloom sampler"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Lot bloom pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Lot bloom"),
            source: ShaderSource::Wgsl(include_str!("bloom.wgsl").into()),
        });
        let pipeline = |fragment, target| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&pipeline_layout),
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: PrimitiveState::default(),
                depth_stencil: None,
                multisample: MultisampleState::default(),
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(target)],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let copy = pipeline("fs_copy", COLOR.into());
        let extract = pipeline("fs_extract", COLOR.into());
        let horizontal = pipeline("fs_horizontal", COLOR.into());
        let vertical = pipeline("fs_vertical", COLOR.into());
        let add = pipeline(
            "fs_vertical",
            ColorTargetState {
                format: COLOR,
                blend: Some(BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::One,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent::REPLACE,
                }),
                write_mask: ColorWrites::RED | ColorWrites::GREEN | ColorWrites::BLUE,
            },
        );
        Self {
            layout,
            sampler,
            copy,
            extract,
            horizontal,
            vertical,
            add,
            targets: None,
        }
    }

    pub fn invalidate_targets(&mut self) {
        self.targets = None;
    }

    pub fn draw(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        scene: &TextureView,
        size: [u32; 2],
        high_resolution: bool,
    ) {
        let size_a = size.map(|axis| (1u32 << (axis / 2).max(1).ilog2()).max(256));
        let size_b = if high_resolution {
            [(size_a[0] * 2).min(2048), (size_a[1] * 2).min(1024)]
        } else {
            size_a
        };
        if self
            .targets
            .as_ref()
            .is_some_and(|targets| targets.size_b != size_b)
        {
            self.targets = None;
        }
        let targets = self.targets.get_or_insert_with(|| {
            BloomTargets::new(
                device,
                (&self.layout, &self.sampler),
                scene,
                size,
                size_a,
                size_b,
            )
        });
        let clear = LoadOp::Clear(Color::TRANSPARENT);
        for (pipeline, bind, output, load) in [
            (&self.copy, &targets.scene_to_b, &targets.b, clear),
            (&self.extract, &targets.b_to_a, &targets.a, clear),
            (&self.horizontal, &targets.a_to_b, &targets.b, clear),
            (&self.horizontal, &targets.b_to_a, &targets.a, clear),
            (&self.vertical, &targets.a_to_b, &targets.b, clear),
            (&self.add, &targets.b_to_scene, scene, LoadOp::Load),
        ] {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("Lot bloom"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: output,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load,
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

impl BloomTargets {
    fn new(
        device: &Device,
        (layout, sampler): (&BindGroupLayout, &Sampler),
        scene: &TextureView,
        size: [u32; 2],
        size_a: [u32; 2],
        size_b: [u32; 2],
    ) -> Self {
        let make_view = |size| {
            image(
                device,
                size,
                COLOR,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )
            .create_view(&TextureViewDescriptor::default())
        };
        let bind = |view: &TextureView, [width, height]: [u32; 2]| {
            let parameters = device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Lot bloom viewport"),
                contents: bytemuck::bytes_of(&[width as f32, height as f32, 0., 0.]),
                usage: BufferUsages::UNIFORM,
            });
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("Lot bloom source"),
                layout,
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: BindingResource::TextureView(view),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::Sampler(sampler),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: parameters.as_entire_binding(),
                    },
                ],
            })
        };
        let a = make_view(size_a);
        let b = make_view(size_b);
        Self {
            scene_to_b: bind(scene, size_b),
            b_to_a: bind(&b, size_a),
            a_to_b: bind(&a, size_b),
            b_to_scene: bind(&b, size),
            a,
            b,
            size_b,
        }
    }
}

fn layout_entry(binding: u32, ty: BindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty,
        count: None,
    }
}
