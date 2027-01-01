use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use wgpu::{util::DeviceExt, *};

use super::world_terrain::{
    self, ColorArrayPlan, GpuFarTerrainAtlas, WorldTerrainGpu, WorldTerrainLightMaps,
    WorldTerrainNormalMaps, WorldTerrainPaint,
};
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

/// The shader parameters of world ground without local layers.
pub(super) struct WorldOnlyParameters {
    lot: Buffer,
    land: Buffer,
}

impl WorldOnlyParameters {
    pub(super) fn new(device: &Device) -> Self {
        let buffer = |label, values: [f32; 4]| {
            device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::bytes_of(&values),
                usage: BufferUsages::UNIFORM,
            })
        };
        Self {
            lot: buffer("Unpainted lot terrain parameters", [0.; 4]),
            // The negative mask scale lights the land by the normal maps of its chunks.
            land: buffer("World land terrain parameters", [-1., 0., 0., 0.]),
        }
    }
}

/// World ground without local layers.
#[derive(Clone)]
struct WorldOnlyBindings {
    /// On the lot itself, which keeps the normals of its vertices.
    lot: BindGroup,
    /// On the land beyond the lots.
    land: BindGroup,
}

/// The paint of a terrain mesh on the GPU. A copy shares its textures.
#[derive(Clone)]
pub struct TerrainPaintGpu {
    pub(super) binding: BindGroup,
    world_only: Option<WorldOnlyBindings>,
    pub(super) world_context: bool,
    pub(super) world: bool,
    pub(super) light_maps: bool,
    pub(super) normal_maps: bool,
    pub(super) lod: Option<world_terrain::WorldTerrainLod>,
    pub(super) bytes: usize,
    /// The ground under the local layers. A tile of the far atlas has none.
    ground: Option<Arc<WorldTerrainGpu>>,
    budget: usize,
}

impl TerrainPaintGpu {
    /// The most bytes that the paint may take, with the ground under it.
    pub fn budget(&self) -> usize {
        self.budget
    }

    /// The same ground under other local layers.
    pub(super) fn repaint(
        &self,
        gpu: (&Device, &Queue),
        layout: &BindGroupLayout,
        layers: &[TerrainPaintLayer<'_>],
        mask_size: [u32; 2],
    ) -> Result<Self> {
        let ground = (self.ground.as_ref()).context("the terrain has no ground of its own")?;
        ensure!(
            !layers.is_empty() || self.world,
            "terrain paint has no layers"
        );
        let budget = (self.budget)
            .checked_sub(ground.bytes)
            .context("the ground leaves no budget for its paint")?;
        let local = LocalPaint::upload(gpu, layers, mask_size, budget)?;
        Ok(Self {
            binding: local.bind(gpu.0, layout, "Terrain paint", &local.parameters, ground),
            bytes: local.bytes + ground.bytes,
            ..self.clone()
        })
    }

    pub(super) fn world_only(&self) -> Option<Self> {
        let binding = self.world_only.as_ref()?.land.clone();
        Some(Self {
            binding,
            world_context: true,
            bytes: 0,
            ..self.clone()
        })
    }

    /// Leaves only the world ground on the lot.
    /// Returns false if the paint has no world ground.
    pub(super) fn clear_local_layers(&mut self) -> bool {
        let Some(bindings) = &self.world_only else {
            return false;
        };
        self.binding = bindings.lot.clone();
        true
    }
}

pub(super) fn layout(device: &Device) -> BindGroupLayout {
    let entry = |binding, ty| BindGroupLayoutEntry {
        binding,
        visibility: if binding == 7 {
            ShaderStages::VERTEX_FRAGMENT
        } else {
            ShaderStages::FRAGMENT
        },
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
            entry(2, texture(TextureViewDimension::D2Array)),
            entry(3, sampler),
            entry(
                4,
                BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(PARAMETER_BYTES as u64),
                },
            ),
            entry(5, texture(TextureViewDimension::D2Array)),
            entry(6, texture(TextureViewDimension::D2Array)),
            entry(
                7,
                BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(world_terrain::PARAMETER_BYTES as u64),
                },
            ),
            entry(8, sampler),
            entry(9, texture(TextureViewDimension::D2Array)),
            entry(10, texture(TextureViewDimension::D2Array)),
            entry(11, texture(TextureViewDimension::D2Array)),
        ],
    })
}

pub(super) fn bind_far_tile(
    device: &Device,
    layout: &BindGroupLayout,
    far_tile_parameters: &Buffer,
    atlas: &GpuFarTerrainAtlas,
    origin: [u32; 2],
) -> Result<TerrainPaintGpu> {
    let tile = atlas
        .tiles
        .get(&origin)
        .with_context(|| format!("far terrain atlas has no tile at {origin:?}"))?;
    let entry = |binding, resource| BindGroupEntry { binding, resource };
    let colors = BindingResource::TextureView(&atlas.colors);
    let sampler = BindingResource::Sampler(&atlas.sampler);
    let binding = device.create_bind_group(&BindGroupDescriptor {
        label: Some("Shared far terrain atlas tile"),
        layout,
        entries: &[
            entry(0, colors.clone()),
            entry(1, sampler.clone()),
            entry(2, colors.clone()),
            entry(3, sampler.clone()),
            entry(4, far_tile_parameters.as_entire_binding()),
            entry(5, colors.clone()),
            entry(6, colors.clone()),
            entry(7, tile.params.as_entire_binding()),
            entry(8, sampler),
            entry(9, colors),
            entry(
                10,
                BindingResource::TextureView(atlas.light_maps.as_ref().unwrap_or(&atlas.colors)),
            ),
            entry(
                11,
                BindingResource::TextureView(atlas.normal_maps.as_ref().unwrap_or(&atlas.colors)),
            ),
        ],
    });
    Ok(TerrainPaintGpu {
        binding,
        world_only: None,
        world_context: true,
        world: true,
        light_maps: tile.light_map,
        normal_maps: tile.normal_map,
        lod: None,
        bytes: 0,
        ground: None,
        budget: 0,
    })
}

/// The local layers of a terrain mesh.
struct LocalPaint {
    colors: TextureView,
    colors_sampler: Sampler,
    masks: TextureView,
    mask_sampler: Sampler,
    composite_sampler: Sampler,
    parameters: Buffer,
    bytes: usize,
}

struct UploadPlan {
    colors: ColorArrayPlan,
    mask_size: [u32; 2],
    mask_count: u32,
    mask_pitch: u32,
    mask_bytes: usize,
    bytes: usize,
}

fn plan(
    limits: &Limits,
    layers: &[TerrainPaintLayer<'_>],
    [mask_width, mask_height]: [u32; 2],
    budget: usize,
    fallback: &[PreparedTexture],
) -> Result<UploadPlan> {
    // World-only surfaces still need a valid texture bound for the unused local mask.
    let mask_count = u32::try_from(layers.len().div_ceil(CHANNELS).max(1))?;
    ensure!(
        mask_count <= limits.max_texture_array_layers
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

    for layer in layers {
        ensure!(
            layer.coverage.len() == coverage_bytes,
            "terrain paint coverage does not match the mask size"
        );
    }
    let colors = if layers.is_empty() {
        world_terrain::plan_colors(limits, std::iter::once(fallback), false)?
    } else {
        world_terrain::plan_colors(limits, layers.iter().map(|layer| layer.mips), false)?
    };
    let bytes = mask_bytes
        .checked_mul(mask_count as usize)
        .and_then(|bytes| bytes.checked_add(PARAMETER_BYTES))
        .and_then(|bytes| bytes.checked_add(colors.bytes))
        .context("terrain paint size overflow")?;
    ensure!(
        bytes <= budget,
        "terrain paint textures exceed the GPU budget"
    );
    Ok(UploadPlan {
        colors,
        mask_size,
        mask_count,
        mask_pitch,
        mask_bytes,
        bytes,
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

impl LocalPaint {
    /// Without layers the paint is one clear texel that no draw samples.
    fn upload(
        (device, queue): (&Device, &Queue),
        layers: &[TerrainPaintLayer<'_>],
        mask_size: [u32; 2],
        budget: usize,
    ) -> Result<Self> {
        let fallback = [PreparedTexture {
            size: [1; 2],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![0; 4],
        }];
        let mask_size = if layers.is_empty() { [1; 2] } else { mask_size };
        let plan = plan(&device.limits(), layers, mask_size, budget, &fallback)?;
        let masks = world_terrain::array_texture(
            device,
            "Terrain paint masks",
            plan.mask_size,
            plan.mask_count,
            1,
            TextureFormat::Rgba8Unorm,
        );
        for group in 0..plan.mask_count {
            let first = group as usize * CHANNELS;
            let end = (first + CHANNELS).min(layers.len());
            let data = pack_mask(
                &layers[first..end],
                mask_size,
                plan.mask_size,
                plan.mask_bytes,
            );
            world_terrain::write_slice(
                queue,
                &masks,
                0,
                group,
                plan.mask_size,
                plan.mask_pitch,
                &data,
            );
        }

        let colors = if layers.is_empty() {
            world_terrain::upload_colors(
                device,
                queue,
                &plan.colors,
                std::iter::once(fallback.as_slice()),
            )
        } else {
            world_terrain::upload_colors(
                device,
                queue,
                &plan.colors,
                layers.iter().map(|layer| layer.mips),
            )
        };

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
            layers.len() as f32,
            0.,
        ];
        let parameters = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Terrain paint parameters"),
            contents: bytemuck::cast_slice(&parameters),
            usage: BufferUsages::UNIFORM,
        });
        Ok(Self {
            colors,
            colors_sampler,
            masks: world_terrain::array_view(&masks),
            mask_sampler,
            composite_sampler: world_terrain::composite_sampler(device),
            parameters,
            bytes: plan.bytes,
        })
    }

    fn bind(
        &self,
        device: &Device,
        layout: &BindGroupLayout,
        label: &str,
        parameters: &Buffer,
        ground: &WorldTerrainGpu,
    ) -> BindGroup {
        let entry = |binding, resource| BindGroupEntry { binding, resource };
        device.create_bind_group(&BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                entry(0, BindingResource::TextureView(&self.colors)),
                entry(1, BindingResource::Sampler(&self.colors_sampler)),
                entry(2, BindingResource::TextureView(&self.masks)),
                entry(3, BindingResource::Sampler(&self.mask_sampler)),
                entry(4, parameters.as_entire_binding()),
                entry(5, BindingResource::TextureView(&ground.colors)),
                entry(6, BindingResource::TextureView(&ground.masks)),
                entry(7, ground.params.as_entire_binding()),
                entry(8, BindingResource::Sampler(&self.composite_sampler)),
                entry(9, BindingResource::TextureView(&ground.far_colors)),
                entry(10, BindingResource::TextureView(&ground.light_maps)),
                entry(11, BindingResource::TextureView(&ground.normal_maps)),
            ],
        })
    }
}

impl TerrainPaintGpu {
    pub(super) fn update_light_map(
        &self,
        queue: &Queue,
        layer: u32,
        mips: &[PreparedTexture],
    ) -> Result<()> {
        let ground = self.ground.as_ref().filter(|_| self.light_maps);
        let texture = ground
            .context("the ground has no light maps")?
            .light_maps
            .texture();
        ensure!(
            layer < texture.depth_or_array_layers()
                && mips.len() == texture.mip_level_count() as usize
                && (0..).zip(mips).all(|(level, mip)| {
                    let size = texture.size().mip_level_size(level, texture.dimension());
                    mip.size == [size.width, size.height]
                }),
            "a light map of the ground changed its size"
        );
        for (level, mip) in (0..).zip(mips) {
            world_terrain::write_slice(
                queue,
                texture,
                level,
                layer,
                mip.size,
                mip.row_pitch,
                &mip.data,
            );
        }
        Ok(())
    }
}

pub(super) fn upload(
    gpu: (&Device, &Queue),
    layout: &BindGroupLayout,
    world_only_parameters: &WorldOnlyParameters,
    layers: &[TerrainPaintLayer<'_>],
    mask_size: [u32; 2],
    (world, far, lights, normals): (
        Option<&WorldTerrainPaint<'_>>,
        Option<&WorldTerrainPaint<'_>>,
        Option<&WorldTerrainLightMaps<'_>>,
        Option<&WorldTerrainNormalMaps<'_>>,
    ),
    budget: usize,
) -> Result<TerrainPaintGpu> {
    ensure!(
        !layers.is_empty() || world.is_some(),
        "terrain paint has no layers"
    );
    let (device, queue) = gpu;
    let local = LocalPaint::upload(gpu, layers, mask_size, budget)?;
    let left = budget - local.bytes;
    let ground = world_terrain::upload(device, queue, world, far, lights, normals, left)?;
    let binding = local.bind(device, layout, "Terrain paint", &local.parameters, &ground);
    let world_only = world.is_some().then(|| {
        let bind = |label, parameters| local.bind(device, layout, label, parameters, &ground);
        WorldOnlyBindings {
            lot: bind(
                "World terrain paint without local layers",
                &world_only_parameters.lot,
            ),
            land: bind(
                "World terrain paint beyond the lots",
                &world_only_parameters.land,
            ),
        }
    });
    Ok(TerrainPaintGpu {
        binding,
        world_only,
        world_context: false,
        world: world.is_some(),
        light_maps: lights.is_some(),
        normal_maps: normals.is_some(),
        lod: ground.lod.clone(),
        bytes: local.bytes + ground.bytes,
        ground: Some(Arc::new(ground)),
        budget,
    })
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
        let upload = plan(&limits, &[layer(), layer()], [3, 2], budget, &[])?;
        assert_eq!(upload.mask_size, [4, 2]);
        assert_eq!(upload.mask_bytes, 32);
        assert!(plan(&limits, &[layer(), layer()], [3, 2], budget - 1, &[]).is_err());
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
            &[],
        )
        .is_err());
        Ok(())
    }

    #[test]
    fn each_partial_or_full_group_has_its_own_padded_mask() -> Result<()> {
        let mips = [mip([1, 1])];
        let layer = || TerrainPaintLayer {
            mips: &mips,
            coverage: &[0; 6],
        };
        let layers: [_; 9] = std::array::from_fn(|_| layer());
        let limits = Limits::default();
        for (count, masks) in [(4, 1), (5, 2), (6, 2), (8, 2), (9, 3)] {
            let bytes = PARAMETER_BYTES + 4 * count + 32 * masks;
            let upload = plan(&limits, &layers[..count], [3, 2], bytes, &[])?;
            assert_eq!(upload.bytes, bytes);
            assert!(plan(&limits, &layers[..count], [3, 2], bytes - 1, &[]).is_err());
        }
        let limited = Limits {
            max_texture_array_layers: 5,
            ..limits
        };
        assert!(plan(&limited, &layers[..6], [3, 2], 4096, &[]).is_err());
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
