use anyhow::{ensure, Context, Result};
use wgpu::{util::DeviceExt, *};

use super::{PixelLayout, PreparedTexture};

const CHANNELS: usize = 4;
const PARAMETER_BYTES: usize = std::mem::size_of::<[f32; 4]>();

/// One local terrain paint image and its mask in layer order.
pub struct TerrainPaintLayer<'a> {
    /// Authored RGBA8 color levels starting at the largest level.
    pub mips: &'a [PreparedTexture],
    /// One byte per unpadded mask texel, with X varying fastest.
    pub coverage: &'a [u8],
}

pub(super) struct TerrainPaintGpu {
    pub(super) binding: BindGroup,
}

pub(super) fn layout(device: &Device) -> BindGroupLayout {
    let entry = |binding, ty| BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    let texture = |view_dimension| BindingType::Texture {
        sample_type: TextureSampleType::Float { filterable: true },
        view_dimension,
        multisampled: false,
    };
    let sampler = BindingType::Sampler(SamplerBindingType::Filtering);
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("Terrain paint layout"),
        entries: &[
            entry(0, texture(TextureViewDimension::D2Array)),
            entry(1, sampler),
            entry(2, texture(TextureViewDimension::D2)),
            entry(3, sampler),
            entry(
                4,
                BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(PARAMETER_BYTES as u64),
                },
            ),
        ],
    })
}

struct UploadPlan {
    color_size: [u32; 2],
    mip_count: u32,
    layer_count: u32,
    mask_size: [u32; 2],
    mask_pitch: u32,
    mask_bytes: usize,
}

fn plan(
    limits: &Limits,
    layers: &[TerrainPaintLayer<'_>],
    [mask_width, mask_height]: [u32; 2],
    budget: usize,
) -> Result<UploadPlan> {
    ensure!(
        (1..=CHANNELS).contains(&layers.len()),
        "expected one to four terrain paint layers"
    );
    let layer_count = u32::try_from(layers.len())?;
    ensure!(
        layer_count <= limits.max_texture_array_layers
            && PARAMETER_BYTES as u64 <= limits.max_buffer_size,
        "terrain paint resources exceed GPU limits"
    );
    let max_size = limits.max_texture_dimension_2d;
    let size_supported =
        |size: [u32; 2]| size.into_iter().all(|side| (1..=max_size).contains(&side));
    ensure!(
        size_supported([mask_width, mask_height]),
        "invalid terrain paint mask size"
    );
    let mask_size = [
        mask_width
            .checked_next_power_of_two()
            .context("terrain paint mask width overflow")?,
        mask_height
            .checked_next_power_of_two()
            .context("terrain paint mask height overflow")?,
    ];
    ensure!(
        size_supported(mask_size),
        "padded terrain paint mask exceeds the GPU texture limit"
    );
    let mask_pitch = mask_size[0]
        .checked_mul(4)
        .context("terrain paint mask pitch overflow")?;
    let mask_bytes = area(mask_pitch, mask_size[1])?;
    let coverage_bytes = area(mask_width, mask_height)?;

    let base = layers[0]
        .mips
        .first()
        .context("terrain paint has no color mip levels")?;
    let color_size = base.size;
    ensure!(
        size_supported(color_size),
        "invalid terrain paint color size"
    );
    let mip_count = u32::try_from(layers[0].mips.len())?;
    let max_mips = u32::BITS - color_size[0].max(color_size[1]).leading_zeros();
    ensure!(mip_count <= max_mips, "too many terrain paint mip levels");

    let mut bytes = mask_bytes
        .checked_add(PARAMETER_BYTES)
        .context("terrain paint size overflow")?;
    for layer in layers {
        ensure!(
            layer.coverage.len() == coverage_bytes,
            "terrain paint coverage does not match the mask size"
        );
        ensure!(
            layer.mips.len() == layers[0].mips.len(),
            "terrain paint mip counts differ between layers"
        );
        for (level, mip) in (0..mip_count).zip(layer.mips) {
            let size = color_size.map(|side| (side >> level).max(1));
            let pitch = size[0]
                .checked_mul(4)
                .context("terrain paint color pitch overflow")?;
            ensure!(
                mip.layout == PixelLayout::Rgba8
                    && mip.size == size
                    && mip.row_pitch == pitch
                    && mip.data.len() == area(pitch, size[1])?,
                "invalid terrain paint color mip shape or payload"
            );
            bytes = bytes
                .checked_add(mip.data.len())
                .context("terrain paint size overflow")?;
        }
    }
    ensure!(
        bytes <= budget,
        "terrain paint textures exceed the GPU budget"
    );
    Ok(UploadPlan {
        color_size,
        mip_count,
        layer_count,
        mask_size,
        mask_pitch,
        mask_bytes,
    })
}

fn area(width: u32, height: u32) -> Result<usize> {
    usize::try_from(u64::from(width) * u64::from(height)).context("terrain paint size overflow")
}

fn pack_mask(
    layers: &[TerrainPaintLayer<'_>],
    source: [u32; 2],
    padded: [u32; 2],
    bytes: usize,
) -> Vec<u8> {
    let [width, height] = source.map(|side| side as usize);
    let stride = padded[0] as usize;
    let mut data = vec![0; bytes];
    for (index, pixel) in data.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
        let x = (index % stride).min(width - 1);
        let y = (index / stride).min(height - 1);
        for (channel, layer) in pixel.iter_mut().zip(layers) {
            *channel = layer.coverage[y * width + x];
        }
    }
    data
}

pub(super) fn upload(
    device: &Device,
    queue: &Queue,
    layout: &BindGroupLayout,
    layers: &[TerrainPaintLayer<'_>],
    mask_size: [u32; 2],
    budget: usize,
) -> Result<TerrainPaintGpu> {
    let plan = plan(&device.limits(), layers, mask_size, budget)?;
    let mask = PreparedTexture {
        size: plan.mask_size,
        row_pitch: plan.mask_pitch,
        layout: PixelLayout::Rgba8,
        data: pack_mask(layers, mask_size, plan.mask_size, plan.mask_bytes),
    };
    let mask = crate::gpu_texture::upload(device, queue, &mask, false);
    let mask_view = mask.create_view(&TextureViewDescriptor::default());

    let [width, height] = plan.color_size;
    let colors = device.create_texture(&TextureDescriptor {
        label: Some("Terrain paint colors"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: plan.layer_count,
        },
        mip_level_count: plan.mip_count,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8UnormSrgb,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (layer, data) in (0..plan.layer_count).zip(layers) {
        for (level, mip) in (0..plan.mip_count).zip(data.mips) {
            queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &colors,
                    mip_level: level,
                    origin: Origin3d {
                        x: 0,
                        y: 0,
                        z: layer,
                    },
                    aspect: TextureAspect::All,
                },
                &mip.data,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mip.row_pitch),
                    rows_per_image: None,
                },
                Extent3d {
                    width: mip.size[0],
                    height: mip.size[1],
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    let colors_view = colors.create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..Default::default()
    });

    let colors_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("Terrain paint color sampler"),
        address_mode_u: AddressMode::Repeat,
        address_mode_v: AddressMode::Repeat,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Linear,
        ..Default::default()
    });
    let mask_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("Terrain paint mask sampler"),
        address_mode_u: AddressMode::ClampToEdge,
        address_mode_v: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..Default::default()
    });
    let parameters = [
        4. / plan.mask_size[0] as f32,
        4. / plan.mask_size[1] as f32,
        plan.layer_count as f32,
        0.,
    ];
    let parameters = device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("Terrain paint parameters"),
        contents: bytemuck::cast_slice(&parameters),
        usage: BufferUsages::UNIFORM,
    });
    let entry = |binding, resource| BindGroupEntry { binding, resource };
    let binding = device.create_bind_group(&BindGroupDescriptor {
        label: Some("Terrain paint"),
        layout,
        entries: &[
            entry(0, BindingResource::TextureView(&colors_view)),
            entry(1, BindingResource::Sampler(&colors_sampler)),
            entry(2, BindingResource::TextureView(&mask_view)),
            entry(3, BindingResource::Sampler(&mask_sampler)),
            entry(4, parameters.as_entire_binding()),
        ],
    });
    Ok(TerrainPaintGpu { binding })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mip(size: [u32; 2]) -> PreparedTexture {
        PreparedTexture {
            size,
            row_pitch: size[0] * 4,
            layout: PixelLayout::Rgba8,
            data: vec![0; (size[0] * size[1] * 4) as usize],
        }
    }

    #[test]
    fn accounts_for_all_mips_and_padded_mask_before_upload() -> Result<()> {
        let mips = [mip([4, 2]), mip([2, 1])];
        let coverage = [0; 6];
        let layer = || TerrainPaintLayer {
            mips: &mips,
            coverage: &coverage,
        };
        let limits = Limits::default();
        let budget = 2 * (32 + 8) + 4 * 2 * 4 + 16;
        let upload = plan(&limits, &[layer(), layer()], [3, 2], budget)?;
        assert_eq!(upload.mask_size, [4, 2]);
        assert_eq!(upload.mask_bytes, 32);
        assert!(plan(&limits, &[layer(), layer()], [3, 2], budget - 1).is_err());
        assert!(plan(
            &limits,
            &[
                layer(),
                TerrainPaintLayer {
                    mips: &mips[..1],
                    coverage: &coverage,
                },
            ],
            [3, 2],
            budget,
        )
        .is_err());
        Ok(())
    }

    #[test]
    fn pads_mask_edges_and_keeps_unused_channels_zero() {
        let layers = [
            TerrainPaintLayer {
                mips: &[],
                coverage: &[1, 2, 3, 4, 5, 6],
            },
            TerrainPaintLayer {
                mips: &[],
                coverage: &[10, 20, 30, 40, 50, 60],
            },
        ];
        let mask = pack_mask(&layers, [3, 2], [4, 4], 64);
        let expected: Vec<u8> = [1, 2, 3, 3, 4, 5, 6, 6, 4, 5, 6, 6, 4, 5, 6, 6]
            .into_iter()
            .flat_map(|value| [value, value * 10, 0, 0])
            .collect();
        assert_eq!(mask, expected);
    }
}
