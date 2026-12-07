use wgpu::*;

use crate::preview::{PixelLayout, PreparedTexture};

pub(crate) fn image(
    device: &Device,
    size: [u32; 2],
    format: TextureFormat,
    usage: TextureUsages,
) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some("Model texture"),
        size: extent(size),
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

pub(crate) fn upload(
    device: &Device,
    queue: &Queue,
    data: &PreparedTexture,
    srgb: bool,
) -> Texture {
    let format = match (data.layout, srgb) {
        (PixelLayout::Bc1, true) => TextureFormat::Bc1RgbaUnormSrgb,
        (PixelLayout::Bc1, false) => TextureFormat::Bc1RgbaUnorm,
        (PixelLayout::Bc3, true) => TextureFormat::Bc3RgbaUnormSrgb,
        (PixelLayout::Bc3, false) => TextureFormat::Bc3RgbaUnorm,
        (PixelLayout::Rgba8, true) => TextureFormat::Rgba8UnormSrgb,
        (PixelLayout::Rgba8, false) => TextureFormat::Rgba8Unorm,
    };
    let texture = image(
        device,
        data.size,
        format,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    queue.write_texture(
        texture.as_image_copy(),
        &data.data,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(data.row_pitch),
            rows_per_image: None,
        },
        extent(data.size),
    );
    texture
}

fn extent([width, height]: [u32; 2]) -> Extent3d {
    Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}
