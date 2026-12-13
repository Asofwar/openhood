use wgpu::*;

use super::{bloom::Bloom, resources::uniform, COLOR};
use crate::gpu_texture::image;

pub(super) struct GammaBlit {
    pipeline: RenderPipeline,
    curve: Buffer,
    source: Source,
    size: [u32; 2],
    bloom: Option<Bloom>,
}

struct Source {
    view: TextureView,
    bind_group: BindGroup,
}

impl GammaBlit {
    pub fn new(device: &Device, size: [u32; 2]) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Lot GammaBlit"),
            source: ShaderSource::Wgsl(include_str!("gamma.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Lot GammaBlit"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("gamma_blit"),
                compilation_options: Default::default(),
                targets: &[Some(COLOR.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let curve = uniform(
            device,
            "Lot gamma curve",
            std::mem::size_of::<[f32; 4]>() as u64,
        );
        let source = Source::new(device, size, &pipeline.get_bind_group_layout(0), &curve);
        Self {
            pipeline,
            curve,
            source,
            size,
            bloom: None,
        }
    }

    pub fn resize(&mut self, device: &Device, size: [u32; 2]) {
        if self.size != size {
            self.source = Source::new(
                device,
                size,
                &self.pipeline.get_bind_group_layout(0),
                &self.curve,
            );
            self.size = size;
            if let Some(bloom) = &mut self.bloom {
                bloom.invalidate_targets();
            }
        }
    }

    pub fn source(&self) -> &TextureView {
        &self.source.view
    }

    pub fn write_curve(&self, queue: &Queue, [r, g, b]: [f32; 3], bloom: bool) {
        let curve = [r, g, b, u8::from(bloom) as f32];
        queue.write_buffer(&self.curve, 0, bytemuck::bytes_of(&curve));
    }

    pub fn draw(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        output: &TextureView,
        bloom_high_resolution: Option<bool>,
    ) {
        if let Some(high_resolution) = bloom_high_resolution {
            let bloom = self.bloom.get_or_insert_with(|| Bloom::new(device));
            bloom.draw(
                device,
                encoder,
                &self.source.view,
                self.size,
                high_resolution,
            );
        }
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("Lot GammaBlit"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: output,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.source.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl Source {
    fn new(device: &Device, size: [u32; 2], layout: &BindGroupLayout, curve: &Buffer) -> Self {
        let view = image(
            device,
            size,
            COLOR,
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
        )
        .create_view(&TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Lot GammaBlit source"),
            layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: curve.as_entire_binding(),
                },
            ],
        });
        Self { view, bind_group }
    }
}
