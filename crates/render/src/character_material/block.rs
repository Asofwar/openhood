//! Color maps of characters in BC3. The original keeps them so, in all levels.
//! The graphics card packs them, so nothing waits for their texels.

use wgpu::*;

use super::{color_levels, draw, level_view, pipeline, texture_binding};
use crate::gpu_texture::{image, image_with_mips};

/// The format of a composed color map. Only a map of whole blocks can be packed,
/// and for a map without smaller levels it is not worth it.
pub(super) fn format(size: [u32; 2], packed: bool) -> TextureFormat {
    if packed && color_levels(size) > 1 && size.iter().all(|edge| edge % 4 == 0) {
        TextureFormat::Bc3RgbaUnormSrgb
    } else {
        TextureFormat::Rgba8UnormSrgb
    }
}

/// The bytes of a map in this format with its smaller levels.
pub(super) fn bytes(size: [u32; 2], format: TextureFormat) -> usize {
    let (edge, each) = if format.is_compressed() {
        (4, 16)
    } else {
        (1, 4)
    };
    let sizes = std::iter::successors(Some(size), |&size| Some(super::halved(size)));
    sizes
        .take(color_levels(size) as usize)
        .map(|size| size.map(|length| length.div_ceil(edge) as usize))
        .map(|[width, height]| width * height * each)
        .sum()
}

/// An empty packed map with the levels of its size.
pub(super) fn map(device: &Device, size: [u32; 2], format: TextureFormat) -> Texture {
    let usage = TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC | TextureUsages::COPY_DST;
    image_with_mips(device, size, format, usage, color_levels(size))
}

/// Fills a packed map with the smaller levels of one twice its size.
pub(super) fn copy_smaller(encoder: &mut CommandEncoder, source: &Texture, target: &Texture) {
    for level in 0..target.mip_level_count() {
        let size = target.size().mip_level_size(level, target.dimension());
        let at = |texture, mip_level| TexelCopyTextureInfo {
            texture,
            mip_level,
            origin: Origin3d::ZERO,
            aspect: TextureAspect::All,
        };
        encoder.copy_texture_to_texture(
            at(source, level + 1),
            at(target, level),
            size.physical_size(target.format()),
        );
    }
}

pub(super) struct Packer(RenderPipeline);

impl Packer {
    /// None if the device cannot read such blocks.
    pub fn new(device: &Device) -> Option<Self> {
        let able = device.features().contains(Features::TEXTURE_COMPRESSION_BC);
        able.then(|| {
            let shader = device.create_shader_module(ShaderModuleDescriptor {
                label: Some("Character color blocks"),
                source: ShaderSource::Wgsl(include_str!("block.wgsl").into()),
            });
            let format = TextureFormat::Rgba32Uint;
            Self(pipeline(device, &shader, "block", format, None))
        })
    }

    /// Packs every level of `source` into the same level of `target`.
    pub fn pack(
        &self,
        device: &Device,
        encoder: &mut CommandEncoder,
        source: &Texture,
        target: &Texture,
    ) {
        for level in 0..target.mip_level_count() {
            let size =
                [source.width(), source.height()].map(|edge| (edge >> level).max(1).div_ceil(4));
            let blocks = image(
                device,
                size,
                TextureFormat::Rgba32Uint,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            );
            // The stored values, as the blocks interpolate those.
            let view = source.create_view(&TextureViewDescriptor {
                format: Some(source.format().remove_srgb_suffix()),
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            });
            let binding = device.create_bind_group(&BindGroupDescriptor {
                label: Some("Character color blocks"),
                layout: &self.0.get_bind_group_layout(0),
                entries: &[texture_binding(0, &view)],
            });
            draw(encoder, &level_view(&blocks, 0), &[(&self.0, &[binding])]);
            let row = (size[0] * 16).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
            let layout = TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            };
            let buffer = device.create_buffer(&BufferDescriptor {
                label: Some("Character color blocks"),
                size: u64::from(row) * u64::from(size[1]),
                usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let between = TexelCopyBufferInfo {
                buffer: &buffer,
                layout,
            };
            let [width, height] = size;
            let extent = |edge| Extent3d {
                width: width * edge,
                height: height * edge,
                depth_or_array_layers: 1,
            };
            encoder.copy_texture_to_buffer(blocks.as_image_copy(), between, extent(1));
            let target = TexelCopyTextureInfo {
                mip_level: level,
                ..target.as_image_copy()
            };
            encoder.copy_buffer_to_texture(between, target, extent(4));
        }
    }
}
