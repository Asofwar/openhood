//! Screen-wide saved-world effects, drawn before the user interface.
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{texture, types};
use oh_render::preview::{wgpu::*, RenderTarget};
use oh_vfs::Vfs;
use std::{path::Path, time::Instant};

mod parameters;

fn image(device: &Device, queue: &Queue, vfs: &Vfs, name: &str) -> Result<TextureView> {
    let key = Tgi {
        type_id: types::DDS,
        group: 1 << 27,
        instance: name.bytes().fold(0xcbf29ce484222325u64, |state, b| {
            state.wrapping_mul(0x100000001b3) ^ u64::from(b.to_ascii_lowercase())
        }),
    };
    let resource = vfs
        .get(&key)
        .with_context(|| format!("missing installed {name}"))?;
    let data = vfs.read(&resource)?;
    let source = texture::parse(&data)?;
    ensure!(
        source.format() == texture::Format::L8,
        "unexpected screen mask format"
    );
    let level = source
        .mips()
        .first()
        .context("missing screen mask pixels")?;
    let (width, height) = level.dimensions();
    let size = Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&TextureDescriptor {
        label: Some(name),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::R8Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        level.data(),
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(level.row_pitch().try_into()?),
            rows_per_image: None,
        },
        size,
    );
    Ok(texture.create_view(&Default::default()))
}

pub(super) struct ScreenEffect {
    curves: [parameters::Curve; 3],
    pipeline: RenderPipeline,
    uniform: Buffer,
    resources: BindGroup,
    start: Instant,
}

impl ScreenEffect {
    pub(super) fn new(game: &Path, vfs: &Vfs, device: &Device, queue: &Queue) -> Result<Self> {
        let spikes = image(device, queue, vfs, "MummyCurseSpikes")?;
        let face = image(device, queue, vfs, "MummyCurseFace")?;
        let curves = parameters::load(game)?;
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("World screen effect"),
            source: ShaderSource::Wgsl(include_str!("screen_effect.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("World screen effect"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("overlay"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: TextureFormat::Rgba8Unorm,
                    blend: Some(BlendState {
                        color: BlendComponent {
                            src_factor: BlendFactor::Dst,
                            dst_factor: BlendFactor::SrcAlpha,
                            operation: BlendOperation::Add,
                        },
                        alpha: BlendComponent::REPLACE,
                    }),
                    write_mask: ColorWrites::RED | ColorWrites::GREEN | ColorWrites::BLUE,
                })],
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&BufferDescriptor {
            label: Some("Screen parameters"),
            size: 32,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = |mode| {
            device.create_sampler(&SamplerDescriptor {
                address_mode_u: mode,
                address_mode_v: mode,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            })
        };
        let repeat = sampler(AddressMode::Repeat);
        let clamp = sampler(AddressMode::ClampToEdge);
        let resources = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Screen masks"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&spikes),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(&face),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::Sampler(&repeat),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: BindingResource::Sampler(&clamp),
                },
            ],
        });
        Ok(Self {
            curves,
            pipeline,
            uniform,
            resources,
            start: Instant::now(),
        })
    }

    pub(super) fn draw(&self, device: &Device, queue: &Queue, target: &RenderTarget, style: u32) {
        let Some(curve) = self.curves.get(style.wrapping_sub(1) as usize) else {
            return;
        };
        let mut parameters = curve.at(self.start.elapsed().as_secs_f32());
        parameters[24..28].copy_from_slice(&(target.size[0] as f32).to_le_bytes());
        parameters[28..32].copy_from_slice(&(target.size[1] as f32).to_le_bytes());
        queue.write_buffer(&self.uniform, 0, &parameters);
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("Screen effect"),
        });
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("Screen overlay"),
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
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.resources, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
    }
}
