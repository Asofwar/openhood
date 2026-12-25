//! The lit scene as the surfaces drawn over it see it. Refractive surfaces
//! never show through one another: all of them share one copy a frame.
use super::COLOR;
use crate::gpu_texture::image;
use wgpu::*;

pub(super) struct Snapshot {
    pub layout: BindGroupLayout,
    copy: Option<(Texture, BindGroup)>,
}

impl Snapshot {
    pub fn new(device: &Device) -> Self {
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Scene snapshot layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        Self { layout, copy: None }
    }

    /// Copies what is drawn so far, ahead of the pass that reads it.
    pub fn take(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        source: &Texture,
    ) -> &BindGroup {
        let layout = &self.layout;
        let (texture, binding) = match self.copy.take() {
            Some(copy) if copy.0.size() == source.size() => self.copy.insert(copy),
            _ => self.copy.insert(create(device, layout, source)),
        };
        encoder.copy_texture_to_texture(
            source.as_image_copy(),
            texture.as_image_copy(),
            source.size(),
        );
        binding
    }
}

fn create(device: &Device, layout: &BindGroupLayout, source: &Texture) -> (Texture, BindGroup) {
    let texture = image(
        device,
        [source.width(), source.height()],
        COLOR,
        TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
    );
    let binding = device.create_bind_group(&BindGroupDescriptor {
        label: Some("Scene snapshot"),
        layout,
        entries: &[BindGroupEntry {
            binding: 0,
            resource: BindingResource::TextureView(&texture.create_view(&Default::default())),
        }],
    });
    (texture, binding)
}
