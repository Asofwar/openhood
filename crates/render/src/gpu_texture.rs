use wgpu::*;

use crate::preview::{PixelLayout, PreparedTexture};

pub(crate) fn image(
    device: &Device,
    size: [u32; 2],
    format: TextureFormat,
    usage: TextureUsages,
) -> Texture {
    image_with_mips(device, size, format, usage, 1)
}

pub(crate) fn image_with_mips(
    device: &Device,
    size: [u32; 2],
    format: TextureFormat,
    usage: TextureUsages,
    mip_level_count: u32,
) -> Texture {
    let linear = format.remove_srgb_suffix();
    device.create_texture(&TextureDescriptor {
        label: Some("Model texture"),
        size: extent(size),
        mip_level_count,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        // DropShadow reads the stored red channel of an atlas that may also
        // be resident as a color image. The two views share one allocation.
        view_formats: if format.is_srgb() {
            std::slice::from_ref(&linear)
        } else {
            &[]
        },
    })
}

pub(crate) fn upload(
    device: &Device,
    queue: &Queue,
    data: &PreparedTexture,
    srgb: bool,
) -> Texture {
    // Color images get a linear-light box chain so trilinear sampling can minify
    // finishes without aliasing. BC data keeps its single authored level.
    let mips = if srgb {
        data.srgb_mip_chain()
    } else {
        Vec::new()
    };
    upload_levels(device, queue, data, srgb, &mips)
}

/// Uploads an image with the smaller levels it comes with.
pub(crate) fn upload_levels(
    device: &Device,
    queue: &Queue,
    data: &PreparedTexture,
    srgb: bool,
    mips: &[([u32; 2], Vec<u8>)],
) -> Texture {
    let format = match (data.layout, srgb) {
        (PixelLayout::Bc1, true) => TextureFormat::Bc1RgbaUnormSrgb,
        (PixelLayout::Bc1, false) => TextureFormat::Bc1RgbaUnorm,
        (PixelLayout::Bc3, true) => TextureFormat::Bc3RgbaUnormSrgb,
        (PixelLayout::Bc3, false) => TextureFormat::Bc3RgbaUnorm,
        (PixelLayout::Rgba8, true) => TextureFormat::Rgba8UnormSrgb,
        (PixelLayout::Rgba8, false) => TextureFormat::Rgba8Unorm,
    };
    let texture = image_with_mips(
        device,
        data.size,
        format,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        1 + mips.len() as u32,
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
    for (level, (size, bytes)) in mips.iter().enumerate() {
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32 + 1,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            bytes,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(match data.layout {
                    PixelLayout::Bc1 => size[0].div_ceil(4) * 8,
                    PixelLayout::Bc3 => size[0].div_ceil(4) * 16,
                    PixelLayout::Rgba8 => size[0] * 4,
                }),
                rows_per_image: None,
            },
            extent(*size),
        );
    }
    texture
}

fn extent([width, height]: [u32; 2]) -> Extent3d {
    Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}
