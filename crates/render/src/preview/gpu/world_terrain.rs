use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use bytemuck::{Pod, Zeroable};
use wgpu::{util::DeviceExt, *};

use super::{PixelLayout, PreparedTexture};
use crate::preview::view::LAMP_TILE_COLUMNS;

const MAX_CHUNKS: usize = 4;
const MAX_LAYERS: usize = 12;
const MASK_SIDE: u32 = 256;
const MASK_BYTES: usize = (MASK_SIDE * MASK_SIDE * 4) as usize;
pub(super) const PARAMETER_BYTES: usize = std::mem::size_of::<Parameters>();

/// Authored terrain colors and optional packed weights for the world under the lot.
pub struct WorldTerrainPaint<'a> {
    /// Lot origin in world X and Z coordinates.
    pub origin: [f32; 2],
    /// World XZ displacements of the lot's local X and Z axes.
    pub axes: [[f32; 2]; 2],
    /// Uniform multiplier from the installed terrain detail texture.
    pub detail: f32,
    /// Shared RGBA8 color images, each stored as a largest-first authored mip chain.
    pub colors: &'a [Vec<PreparedTexture>],
    /// Native world chunks intersecting the lot.
    pub chunks: &'a [WorldTerrainChunk<'a>],
}

/// One native terrain chunk, with either blend weights or a composite image.
pub struct WorldTerrainChunk<'a> {
    /// Native chunk origin in world X and Z coordinates.
    pub origin: [u32; 2],
    /// Global color indices in blend order, or the single index of a composite image.
    pub layers: &'a [u32],
    /// Groups of four signed weights in 256 × 256 RGBA8Snorm blocks, empty for composites.
    pub masks: &'a [Vec<u8>],
}

/// Optional authored light maps for the distant terrain chunks.
pub struct WorldTerrainLightMaps<'a> {
    /// World-space radius supplied by the installed terrain material.
    pub radius: f32,
    /// Linear RGBA8 light maps with their authored mip levels, largest first.
    pub colors: &'a [Vec<PreparedTexture>],
    /// Native chunk origin in world X/Z for each light map.
    pub origins: &'a [[u32; 2]],
}

/// Optional authored normal maps for the distant terrain chunks.
pub struct WorldTerrainNormalMaps<'a> {
    /// Linear RGBA8 mip chains. Alpha and green encode the normal's two horizontal components.
    pub normals: &'a [Vec<PreparedTexture>],
    /// Native chunk origin in world X/Z for each normal map.
    pub origins: &'a [[u32; 2]],
}

/// Authored distant chunk atlases addressed by their world origins.
pub struct WorldFarTerrainSource<'a> {
    /// Lot origin in world X and Z coordinates.
    pub origin: [f32; 2],
    /// World XZ displacements of the lot's local X and Z axes.
    pub axes: [[f32; 2]; 2],
    /// Native chunk origins, in the same order as the color images.
    pub origins: &'a [[u32; 2]],
    /// One sRGB composite mip chain per origin, largest level first.
    pub colors: &'a [Vec<PreparedTexture>],
    /// Optional authored light map images and their origins.
    pub light_maps: Option<WorldTerrainLightMaps<'a>>,
    /// Optional authored normal map images and their origins.
    pub normal_maps: Option<WorldTerrainNormalMaps<'a>>,
}

impl WorldFarTerrainSource<'_> {
    /// Validates the source and returns its GPU texture and tile uniform payload.
    pub fn payload_bytes(&self, limits: &Limits) -> Result<usize> {
        Ok(plan_far_atlas(limits, self)?.bytes)
    }
}

/// Shared distant color, lighting and normal mip arrays and the parameters for each tile.
pub struct GpuFarTerrainAtlas {
    pub(super) colors: TextureView,
    pub(super) light_maps: Option<TextureView>,
    pub(super) normal_maps: Option<TextureView>,
    pub(super) sampler: Sampler,
    pub(super) tiles: BTreeMap<[u32; 2], FarTerrainTileGpu>,
    /// The chunks with a light map, which show the light of the lamps at night.
    pub(super) lamp_tiles: LampTiles,
    bytes: usize,
}

/// Where the chunks with a light map lie under a lot, and their layers.
#[derive(Clone, Debug)]
pub struct LampTiles {
    origin: [f32; 2],
    axes: [[f32; 2]; 2],
    layers: BTreeMap<[u32; 2], u32>,
}

impl LampTiles {
    /// Takes the world XZ of the lot origin, the world displacements of the local X
    /// and Z axes, and the layer of the light map for the origin of each chunk.
    pub fn new(
        origin: [f32; 2],
        axes: [[f32; 2]; 2],
        layers: impl IntoIterator<Item = ([u32; 2], u32)>,
    ) -> Self {
        Self {
            origin,
            axes,
            layers: layers.into_iter().collect(),
        }
    }

    /// Finds the chunk under a place of the lot: its layer and its column and row.
    pub fn at(&self, [x, z]: [f32; 2]) -> Option<LampTile> {
        let [x_axis, z_axis] = self.axes;
        let [column, row] =
            [0, 1].map(|i| (self.origin[i] + x * x_axis[i] + z * z_axis[i]) / MASK_SIDE as f32);
        if !(column >= 0. && row >= 0.) {
            return None;
        }
        let chunk = [column as u32, row as u32];
        if chunk.iter().any(|&place| place >= LAMP_TILE_COLUMNS) {
            return None;
        }
        let origin = chunk.map(|place| place * MASK_SIDE);
        let &layer = self.layers.get(&origin)?;
        Some(LampTile { layer, chunk })
    }
}

/// A chunk of the world whose light map lights a billboard at night.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LampTile {
    pub(in crate::preview) layer: u32,
    pub(in crate::preview) chunk: [u32; 2],
}

impl GpuFarTerrainAtlas {
    /// Returns the shared payload, including each tile's uniform once.
    pub fn payload_bytes(&self) -> usize {
        self.bytes
    }
}

pub(super) struct FarTerrainTileGpu {
    pub(super) params: Buffer,
    pub(super) light_map: bool,
    pub(super) normal_map: bool,
}

pub(super) struct WorldTerrainGpu {
    pub(super) colors: TextureView,
    pub(super) masks: TextureView,
    pub(super) params: Buffer,
    pub(super) far_colors: TextureView,
    pub(super) light_maps: TextureView,
    pub(super) normal_maps: TextureView,
    pub(super) lod: Option<WorldTerrainLod>,
    pub(super) bytes: usize,
}

#[derive(Clone)]
pub(super) struct WorldTerrainLod {
    params: Buffer,
    baseline: Parameters,
}

impl WorldTerrainLod {
    pub(super) fn set_near_chunks(&self, queue: &Queue, near_mask: u8, baked_texel_metres: f32) {
        let mut params = self.baseline.with_near_chunks(near_mask);
        params.light_params[1] = baked_texel_metres.max(0.);
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
    }
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Parameters {
    transform: [f32; 4],
    shape: [f32; 4],
    /// The corner, layer count and first mask of a chunk, then its colors.
    chunks: [[[u32; 4]; 1 + MAX_LAYERS / 4]; MAX_CHUNKS],
    far_layers: [u32; MAX_CHUNKS],
    light_layers: [u32; MAX_CHUNKS],
    light_params: [f32; 4],
    normal_layers: [u32; MAX_CHUNKS],
}

impl Parameters {
    fn with_near_chunks(mut self, near_mask: u8) -> Self {
        for (index, (far, chunk)) in self.far_layers.iter().zip(&mut self.chunks).enumerate() {
            if *far != u32::MAX && near_mask & (1 << index) == 0 {
                chunk[0][2] = 0;
            }
        }
        self
    }
}

pub(super) struct ColorArrayPlan {
    size: [u32; 2],
    layer_count: u32,
    mip_count: u32,
    pub(super) bytes: usize,
}

impl ColorArrayPlan {
    fn dummy() -> Self {
        Self {
            size: [1, 1],
            layer_count: 1,
            mip_count: 1,
            bytes: 4,
        }
    }
}

pub(super) fn plan_colors<'a>(
    limits: &Limits,
    mut colors: impl ExactSizeIterator<Item = &'a [PreparedTexture]>,
    full_chain: bool,
) -> Result<ColorArrayPlan> {
    let layer_count = u32::try_from(colors.len())?;
    ensure!(
        (1..=limits.max_texture_array_layers).contains(&layer_count),
        "terrain color array layer count exceeds GPU limits"
    );
    let first = colors.next().context("terrain colors are missing")?;
    let size = first
        .first()
        .context("terrain color has no mip levels")?
        .size;
    ensure!(
        size.into_iter()
            .all(|side| (1..=limits.max_texture_dimension_2d).contains(&side)),
        "invalid terrain color size"
    );
    let mip_count = u32::try_from(first.len())?;
    let max_mips = u32::BITS - size[0].max(size[1]).leading_zeros();
    ensure!(
        mip_count <= max_mips && (!full_chain || mip_count == max_mips),
        "invalid terrain color mip count"
    );
    let mut bytes = 0usize;
    for color in std::iter::once(first).chain(colors) {
        ensure!(
            color.len() == first.len(),
            "terrain color mip counts differ"
        );
        for (level, mip) in (0..mip_count).zip(color) {
            let [width, height] = size.map(|side| (side >> level).max(1));
            let pitch = width
                .checked_mul(4)
                .context("terrain color pitch overflow")?;
            let length = usize::try_from(u64::from(pitch) * u64::from(height))?;
            ensure!(
                mip.layout == PixelLayout::Rgba8
                    && mip.size == [width, height]
                    && mip.row_pitch == pitch
                    && mip.data.len() == length,
                "invalid terrain color mip shape or payload"
            );
            bytes = bytes
                .checked_add(length)
                .context("terrain color size overflow")?;
        }
    }
    Ok(ColorArrayPlan {
        size,
        layer_count,
        mip_count,
        bytes,
    })
}

struct FarAtlasPlan {
    colors: ColorArrayPlan,
    light_maps: Option<ColorArrayPlan>,
    normal_maps: Option<ColorArrayPlan>,
    tiles: BTreeMap<[u32; 2], Parameters>,
    bytes: usize,
}

fn plan_far_atlas(limits: &Limits, source: &WorldFarTerrainSource<'_>) -> Result<FarAtlasPlan> {
    ensure!(
        PARAMETER_BYTES as u64 <= limits.max_buffer_size
            && PARAMETER_BYTES as u64 <= limits.max_uniform_buffer_binding_size,
        "far terrain tile parameters exceed GPU limits"
    );
    ensure!(
        source.colors.len() == source.origins.len(),
        "far terrain color count and chunk origins differ"
    );
    ensure!(
        source
            .origin
            .iter()
            .chain(source.axes.iter().flatten())
            .all(|value| value.is_finite()),
        "invalid far terrain transform"
    );
    let colors = plan_colors(limits, source.colors.iter().map(Vec::as_slice), false)?;
    let [x_axis, z_axis] = source.axes;
    let common = Parameters {
        transform: [source.origin[0], source.origin[1], x_axis[0], x_axis[1]],
        shape: [z_axis[0], z_axis[1], 1., 1.],
        far_layers: [u32::MAX; MAX_CHUNKS],
        light_layers: [u32::MAX; MAX_CHUNKS],
        normal_layers: [u32::MAX; MAX_CHUNKS],
        ..Parameters::zeroed()
    };
    let mut tiles = BTreeMap::new();
    for (layer, &origin) in (0..colors.layer_count).zip(source.origins) {
        ensure!(
            origin.iter().all(|side| side.is_multiple_of(MASK_SIDE) && side.checked_add(MASK_SIDE).is_some()),
            "invalid far terrain tile origin {origin:?}"
        );
        let mut tile = common;
        tile.chunks[0][0] = [origin[0], origin[1], 0, 0];
        tile.far_layers[0] = layer;
        ensure!(
            tiles.insert(origin, tile).is_none(),
            "duplicate far terrain tile origin {origin:?}"
        );
    }
    let light_maps = source
        .light_maps
        .as_ref()
        .map(|maps| {
            ensure!(
                maps.radius.is_finite() && maps.radius > 0.,
                "invalid far terrain light map radius"
            );
            plan_far_maps(
                limits,
                &mut tiles,
                maps.colors,
                maps.origins,
                "light map",
                |tile| {
                    tile.light_params[0] = maps.radius;
                    &mut tile.light_layers[0]
                },
            )
        })
        .transpose()?;
    let normal_maps = source
        .normal_maps
        .as_ref()
        .map(|maps| {
            let plan = plan_far_maps(
                limits,
                &mut tiles,
                maps.normals,
                maps.origins,
                "normal map",
                |tile| &mut tile.normal_layers[0],
            )?;
            ensure!(
                plan.size == colors.size,
                "far terrain normal maps must match composite dimensions"
            );
            Ok(plan)
        })
        .transpose()?;
    let bytes = tiles
        .len()
        .checked_mul(PARAMETER_BYTES)
        .and_then(|size| size.checked_add(colors.bytes))
        .and_then(|size| size.checked_add(light_maps.as_ref().map_or(0, |plan| plan.bytes)))
        .and_then(|size| size.checked_add(normal_maps.as_ref().map_or(0, |plan| plan.bytes)))
        .context("far terrain atlas size overflow")?;
    Ok(FarAtlasPlan {
        colors,
        light_maps,
        normal_maps,
        tiles,
        bytes,
    })
}

fn plan_far_maps(
    limits: &Limits,
    tiles: &mut BTreeMap<[u32; 2], Parameters>,
    images: &[Vec<PreparedTexture>],
    origins: &[[u32; 2]],
    kind: &str,
    select_layer: impl Fn(&mut Parameters) -> &mut u32,
) -> Result<ColorArrayPlan> {
    ensure!(
        images.len() == origins.len(),
        "far terrain {kind} count and origins differ"
    );
    let plan = plan_colors(limits, images.iter().map(Vec::as_slice), false)?;
    for (layer, origin) in (0..plan.layer_count).zip(origins) {
        let tile = tiles
            .get_mut(origin)
            .with_context(|| format!("far terrain {kind} has no color tile at {origin:?}"))?;
        let slot = select_layer(tile);
        ensure!(
            *slot == u32::MAX,
            "duplicate far terrain {kind} origin {origin:?}"
        );
        *slot = layer;
    }
    Ok(plan)
}

struct WorldUploadPlan {
    colors: ColorArrayPlan,
    mask_side: u32,
    mask_count: u32,
    parameters: Parameters,
    far_colors: ColorArrayPlan,
    light_maps: ColorArrayPlan,
    normal_maps: ColorArrayPlan,
}

impl WorldUploadPlan {
    fn payload_bytes(&self) -> Result<usize> {
        let bytes_per_mask = if self.mask_side == MASK_SIDE {
            MASK_BYTES
        } else {
            4
        };
        bytes_per_mask
            .checked_mul(usize::try_from(self.mask_count)?)
            .and_then(|bytes| bytes.checked_add(self.colors.bytes))
            .and_then(|bytes| bytes.checked_add(self.far_colors.bytes))
            .and_then(|bytes| bytes.checked_add(self.light_maps.bytes))
            .and_then(|bytes| bytes.checked_add(self.normal_maps.bytes))
            .and_then(|bytes| bytes.checked_add(PARAMETER_BYTES))
            .context("world terrain size overflow")
    }
}

fn plan_world(
    limits: &Limits,
    source: Option<&WorldTerrainPaint<'_>>,
    far: Option<&WorldTerrainPaint<'_>>,
    lights: Option<&WorldTerrainLightMaps<'_>>,
    normals: Option<&WorldTerrainNormalMaps<'_>>,
    budget: usize,
) -> Result<WorldUploadPlan> {
    ensure!(
        PARAMETER_BYTES as u64 <= limits.max_buffer_size
            && PARAMETER_BYTES as u64 <= limits.max_uniform_buffer_binding_size,
        "world terrain parameters exceed GPU limits"
    );
    let mut plan = plan_source(limits, source)?;
    if let Some(far) = far {
        let near = source.context("combined world terrain needs a near source")?;
        let far_plan = plan_source(limits, Some(far))?;
        ensure!(
            plan.mask_side == MASK_SIDE && far_plan.mask_side == 1,
            "combined world terrain needs near blend layers and far composites"
        );
        ensure!(
            near.origin == far.origin && near.axes == far.axes,
            "near and far world terrain transforms differ"
        );
        ensure!(
            near.chunks.len() == far.chunks.len(),
            "near and far world terrain chunk origins differ"
        );
        for (index, chunk) in near.chunks.iter().enumerate() {
            let far_index = far
                .chunks
                .iter()
                .position(|part| part.origin == chunk.origin)
                .context("near and far world terrain chunk origins differ")?;
            plan.parameters.far_layers[index] = far_plan.parameters.chunks[far_index][1][0];
        }
        plan.far_colors = far_plan.colors;
    }
    let distant_source = source.filter(|_| far.is_some() || plan.mask_side == 1);
    if let Some(lights) = lights {
        let source = distant_source.context("world terrain light maps require distant terrain")?;
        plan.light_maps = plan_light_maps(limits, lights, source.chunks, &mut plan.parameters)?;
    }
    if let Some(normals) = normals {
        let source = distant_source.context("world terrain normal maps require distant terrain")?;
        let maps = plan_mapped_layers(
            limits,
            normals.normals,
            normals.origins,
            source.chunks,
            &mut plan.parameters.normal_layers,
            "normal map",
        )?;
        let composites = if far.is_some() {
            &plan.far_colors
        } else {
            &plan.colors
        };
        ensure!(
            maps.size == composites.size,
            "world terrain normal maps must match the distant composite dimensions"
        );
        plan.normal_maps = maps;
    }
    ensure!(
        plan.payload_bytes()? <= budget,
        "world terrain textures exceed the GPU budget"
    );
    Ok(plan)
}

fn plan_light_maps(
    limits: &Limits,
    lights: &WorldTerrainLightMaps<'_>,
    chunks: &[WorldTerrainChunk<'_>],
    parameters: &mut Parameters,
) -> Result<ColorArrayPlan> {
    ensure!(
        lights.radius.is_finite() && lights.radius > 0.,
        "invalid world terrain light map radius"
    );
    let maps = plan_mapped_layers(
        limits,
        lights.colors,
        lights.origins,
        chunks,
        &mut parameters.light_layers,
        "light map",
    )?;
    parameters.light_params[0] = lights.radius;
    Ok(maps)
}

fn plan_mapped_layers(
    limits: &Limits,
    images: &[Vec<PreparedTexture>],
    origins: &[[u32; 2]],
    chunks: &[WorldTerrainChunk<'_>],
    layers: &mut [u32; MAX_CHUNKS],
    kind: &str,
) -> Result<ColorArrayPlan> {
    ensure!(
        images.len() == origins.len() && origins.len() <= chunks.len(),
        "world terrain {kind} count and chunk origins differ"
    );
    let maps = plan_colors(limits, images.iter().map(Vec::as_slice), false)?;
    for (layer, origin) in (0..maps.layer_count).zip(origins) {
        let chunk = chunks
            .iter()
            .position(|chunk| chunk.origin == *origin)
            .with_context(|| format!("world terrain {kind} has no matching chunk origin"))?;
        let slot = &mut layers[chunk];
        ensure!(*slot == u32::MAX, "duplicate world terrain {kind} origin");
        *slot = layer;
    }
    Ok(maps)
}

fn plan_source(limits: &Limits, source: Option<&WorldTerrainPaint<'_>>) -> Result<WorldUploadPlan> {
    let Some(source) = source else {
        ensure!(
            limits.max_texture_dimension_2d >= 1 && limits.max_texture_array_layers >= 1,
            "inactive world terrain textures exceed GPU limits"
        );
        return Ok(WorldUploadPlan {
            colors: ColorArrayPlan::dummy(),
            mask_side: 1,
            mask_count: 1,
            parameters: Parameters {
                far_layers: [u32::MAX; MAX_CHUNKS],
                light_layers: [u32::MAX; MAX_CHUNKS],
                normal_layers: [u32::MAX; MAX_CHUNKS],
                ..Parameters::zeroed()
            },
            far_colors: ColorArrayPlan::dummy(),
            light_maps: ColorArrayPlan::dummy(),
            normal_maps: ColorArrayPlan::dummy(),
        });
    };
    ensure!(
        (1..=MAX_CHUNKS).contains(&source.chunks.len()),
        "expected one to four world terrain chunks"
    );
    ensure!(
        source
            .origin
            .iter()
            .chain(source.axes.iter().flatten())
            .all(|value| value.is_finite())
            && source.detail.is_finite()
            && source.detail >= 0.,
        "invalid world terrain transform or detail"
    );
    let composite = source.chunks[0].masks.is_empty();
    let mask_side = if composite { 1 } else { MASK_SIDE };
    ensure!(
        mask_side <= limits.max_texture_dimension_2d,
        "world terrain mask dimensions exceed GPU limits"
    );
    let colors = plan_colors(limits, source.colors.iter().map(Vec::as_slice), !composite)?;
    let mut parameters = Parameters {
        transform: [
            source.origin[0],
            source.origin[1],
            source.axes[0][0],
            source.axes[0][1],
        ],
        shape: [
            source.axes[1][0],
            source.axes[1][1],
            source.detail,
            source.chunks.len() as f32,
        ],
        chunks: [[[0; 4]; 1 + MAX_LAYERS / 4]; MAX_CHUNKS],
        far_layers: [u32::MAX; MAX_CHUNKS],
        light_layers: [u32::MAX; MAX_CHUNKS],
        light_params: [0.; 4],
        normal_layers: [u32::MAX; MAX_CHUNKS],
    };
    let mut mask_count = 0;
    for (index, (chunk, record)) in source.chunks.iter().zip(&mut parameters.chunks).enumerate() {
        let layer_count = chunk.layers.len();
        ensure!(
            (1..=MAX_LAYERS).contains(&layer_count)
                && chunk.layers.iter().all(|&layer| layer < colors.layer_count),
            "invalid world terrain color layer indices"
        );
        ensure!(
            chunk
                .origin
                .iter()
                .all(|&side| side.checked_add(MASK_SIDE).is_some()),
            "world terrain chunk origin overflow"
        );
        ensure!(
            !source.chunks[..index]
                .iter()
                .any(|other| other.origin == chunk.origin),
            "duplicate world terrain chunk origin"
        );
        let blend_layers = if composite {
            ensure!(
                layer_count == 1 && chunk.masks.is_empty(),
                "world terrain composites require one color and no masks"
            );
            0
        } else {
            ensure!(
                chunk.masks.len() == layer_count.div_ceil(4)
                    && chunk.masks.iter().all(|mask| mask.len() == MASK_BYTES),
                "invalid world terrain chunk mask count or payload"
            );
            u32::try_from(layer_count)?
        };
        record[0] = [chunk.origin[0], chunk.origin[1], blend_layers, mask_count];
        for (index, &layer) in chunk.layers.iter().enumerate() {
            record[1 + index / 4][index % 4] = layer;
        }
        mask_count += u32::try_from(chunk.masks.len())?;
    }
    let mask_count = mask_count.max(1);
    ensure!(
        mask_count <= limits.max_texture_array_layers,
        "world terrain mask array exceeds GPU limits"
    );
    Ok(WorldUploadPlan {
        colors,
        mask_side,
        mask_count,
        parameters,
        far_colors: ColorArrayPlan::dummy(),
        light_maps: ColorArrayPlan::dummy(),
        normal_maps: ColorArrayPlan::dummy(),
    })
}

pub(super) fn array_texture(
    device: &Device,
    label: &str,
    [width, height]: [u32; 2],
    layers: u32,
    mips: u32,
    format: TextureFormat,
) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: layers,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

pub(super) fn array_view(texture: &Texture) -> TextureView {
    texture.create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..Default::default()
    })
}

pub(super) fn write_slice(
    queue: &Queue,
    texture: &Texture,
    level: u32,
    layer: u32,
    [width, height]: [u32; 2],
    row_pitch: u32,
    bytes: &[u8],
) {
    queue.write_texture(
        TexelCopyTextureInfo {
            texture,
            mip_level: level,
            origin: Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: TextureAspect::All,
        },
        bytes,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(row_pitch),
            rows_per_image: None,
        },
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

pub(super) fn upload_colors<'a>(
    device: &Device,
    queue: &Queue,
    plan: &ColorArrayPlan,
    colors: impl Iterator<Item = &'a [PreparedTexture]>,
) -> TextureView {
    upload_rgba_array(
        device,
        queue,
        plan,
        colors,
        "Terrain paint colors",
        TextureFormat::Rgba8UnormSrgb,
    )
}

fn upload_rgba_array<'a>(
    device: &Device,
    queue: &Queue,
    plan: &ColorArrayPlan,
    images: impl Iterator<Item = &'a [PreparedTexture]>,
    label: &str,
    format: TextureFormat,
) -> TextureView {
    array_view(&upload_rgba_texture(
        device, queue, plan, images, label, format,
    ))
}

pub(super) fn upload_rgba_texture<'a>(
    device: &Device,
    queue: &Queue,
    plan: &ColorArrayPlan,
    images: impl Iterator<Item = &'a [PreparedTexture]>,
    label: &str,
    format: TextureFormat,
) -> Texture {
    let texture = array_texture(
        device,
        label,
        plan.size,
        plan.layer_count,
        plan.mip_count,
        format,
    );
    for (layer, chain) in (0..plan.layer_count).zip(images) {
        for (level, mip) in (0..plan.mip_count).zip(chain) {
            write_slice(
                queue,
                &texture,
                level,
                layer,
                mip.size,
                mip.row_pitch,
                &mip.data,
            );
        }
    }
    texture
}

pub(super) fn composite_sampler(device: &Device) -> Sampler {
    device.create_sampler(&SamplerDescriptor {
        label: Some("World terrain composite sampler"),
        address_mode_u: AddressMode::ClampToEdge,
        address_mode_v: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Nearest,
        ..Default::default()
    })
}

pub(super) fn upload_far_atlas(
    (device, queue): (&Device, &Queue),
    source: &WorldFarTerrainSource<'_>,
    budget: usize,
) -> Result<GpuFarTerrainAtlas> {
    let plan = plan_far_atlas(&device.limits(), source)?;
    ensure!(
        plan.bytes <= budget,
        "far terrain atlas exceeds the GPU budget"
    );
    let color_texture = upload_rgba_texture(
        device,
        queue,
        &plan.colors,
        source.colors.iter().map(Vec::as_slice),
        "Far terrain composite atlas",
        TextureFormat::Rgba8UnormSrgb,
    );
    let light_maps = source
        .light_maps
        .as_ref()
        .zip(plan.light_maps.as_ref())
        .map(|(maps, layout)| {
            upload_rgba_array(
                device,
                queue,
                layout,
                maps.colors.iter().map(Vec::as_slice),
                "Far terrain light map atlas",
                TextureFormat::Rgba8Unorm,
            )
        });
    let normal_maps = source
        .normal_maps
        .as_ref()
        .zip(plan.normal_maps.as_ref())
        .map(|(maps, layout)| {
            upload_rgba_array(
                device,
                queue,
                layout,
                maps.normals.iter().map(Vec::as_slice),
                "Far terrain normal map atlas",
                TextureFormat::Rgba8Unorm,
            )
        });
    let layers = (plan.tiles.iter())
        .map(|(&origin, params)| (origin, params.light_layers[0]))
        .filter(|&(_, layer)| layer != u32::MAX);
    let lamp_tiles = LampTiles::new(source.origin, source.axes, layers);
    let tiles = plan
        .tiles
        .into_iter()
        .map(|(origin, params)| {
            let tile = FarTerrainTileGpu {
                light_map: params.light_layers[0] != u32::MAX,
                normal_map: params.normal_layers[0] != u32::MAX,
                params: device.create_buffer_init(&util::BufferInitDescriptor {
                    label: Some("Far terrain tile parameters"),
                    contents: bytemuck::bytes_of(&params),
                    usage: BufferUsages::UNIFORM,
                }),
            };
            (origin, tile)
        })
        .collect();
    Ok(GpuFarTerrainAtlas {
        colors: array_view(&color_texture),
        light_maps,
        normal_maps,
        sampler: composite_sampler(device),
        tiles,
        lamp_tiles,
        bytes: plan.bytes,
    })
}

pub(super) fn upload(
    device: &Device,
    queue: &Queue,
    source: Option<&WorldTerrainPaint<'_>>,
    far: Option<&WorldTerrainPaint<'_>>,
    lights: Option<&WorldTerrainLightMaps<'_>>,
    normals: Option<&WorldTerrainNormalMaps<'_>>,
    budget: usize,
) -> Result<WorldTerrainGpu> {
    let plan = plan_world(&device.limits(), source, far, lights, normals, budget)?;
    let colors = upload_colors(
        device,
        queue,
        &plan.colors,
        source
            .into_iter()
            .flat_map(|paint| paint.colors.iter().map(Vec::as_slice)),
    );
    let far_colors = upload_colors(
        device,
        queue,
        &plan.far_colors,
        far.into_iter()
            .flat_map(|paint| paint.colors.iter().map(Vec::as_slice)),
    );
    let light_maps = upload_rgba_array(
        device,
        queue,
        &plan.light_maps,
        lights
            .into_iter()
            .flat_map(|lights| lights.colors.iter().map(Vec::as_slice)),
        "World terrain light maps",
        TextureFormat::Rgba8Unorm,
    );
    let normal_maps = upload_rgba_array(
        device,
        queue,
        &plan.normal_maps,
        normals
            .into_iter()
            .flat_map(|normals| normals.normals.iter().map(Vec::as_slice)),
        "World terrain normal maps",
        TextureFormat::Rgba8Unorm,
    );
    let mask_size = [plan.mask_side; 2];
    let masks = array_texture(
        device,
        "World terrain masks",
        mask_size,
        plan.mask_count,
        1,
        TextureFormat::Rgba8Snorm,
    );
    let blocks = source
        .into_iter()
        .flat_map(|paint| paint.chunks.iter().flat_map(|chunk| chunk.masks));
    for (layer, mask) in (0..plan.mask_count).zip(blocks) {
        write_slice(queue, &masks, 0, layer, mask_size, mask_size[0] * 4, mask);
    }
    // The shader skips the dummy mask for composites and both textures for inactive terrain.
    let params = device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("World terrain parameters"),
        contents: bytemuck::bytes_of(&plan.parameters),
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
    });
    let lod = far.map(|_| WorldTerrainLod {
        params: params.clone(),
        baseline: plan.parameters,
    });
    Ok(WorldTerrainGpu {
        colors,
        masks: array_view(&masks),
        params,
        far_colors,
        light_maps,
        normal_maps,
        lod,
        bytes: plan.payload_bytes()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_atlas_uses_origin_matched_layers_and_charges_one_uniform_per_tile() -> Result<()> {
        let image = || {
            vec![PreparedTexture {
                size: [1, 1],
                row_pitch: 4,
                layout: PixelLayout::Rgba8,
                data: vec![0; 4],
            }]
        };
        let colors = [image(), image()];
        let light_colors = [image()];
        let mut source = WorldFarTerrainSource {
            origin: [10., 20.],
            axes: [[1., 0.], [0., 1.]],
            origins: &[[256, 0], [0, 0]],
            colors: &colors,
            light_maps: Some(WorldTerrainLightMaps {
                radius: 500.,
                colors: &light_colors,
                origins: &[[0, 0]],
            }),
            normal_maps: None,
        };
        let limits = Limits::default();
        let plan = plan_far_atlas(&limits, &source)?;
        assert_eq!(source.payload_bytes(&limits)?, 12 + 2 * PARAMETER_BYTES);
        assert_eq!(plan.tiles[&[256, 0]].far_layers[0], 0);
        assert_eq!(plan.tiles[&[256, 0]].light_layers[0], u32::MAX);
        assert_eq!(plan.tiles[&[0, 0]].far_layers[0], 1);
        assert_eq!(plan.tiles[&[0, 0]].light_layers[0], 0);
        assert_eq!(plan.tiles[&[0, 0]].light_params[0], 500.);
        source.origins = &[[256, 0], [256, 0]];
        assert!(source.payload_bytes(&limits).is_err());
        source.origins = &[[256, 0], [512, 0]];
        assert!(source.payload_bytes(&limits).is_err());
        Ok(())
    }

    #[test]
    fn a_place_of_a_turned_lot_finds_the_light_map_of_its_chunk() {
        // The local X axis points along world Z.
        let tiles = LampTiles::new(
            [250., 10.],
            [[0., 1.], [-1., 0.]],
            [([0, 0], 3), ([256, 256], 5)],
        );
        let layer = |place| tiles.at(place).map(|tile| (tile.layer, tile.chunk));
        assert_eq!(layer([0., 0.]), Some((3, [0, 0])));
        assert_eq!(layer([250., -10.]), Some((5, [1, 1])));
        assert_eq!(layer([0., -10.]), None, "a chunk without a light map");
        assert_eq!(layer([-20., 0.]), None, "outside the world");
    }

    #[test]
    fn reserves_inactive_bindings_and_the_fixed_shader_parameter_layout() -> Result<()> {
        let limits = Limits::default();
        assert_eq!(PARAMETER_BYTES, 352);
        assert_eq!(std::mem::offset_of!(Parameters, far_layers), 288);
        assert_eq!(std::mem::offset_of!(Parameters, light_layers), 304);
        assert_eq!(std::mem::offset_of!(Parameters, light_params), 320);
        assert_eq!(std::mem::offset_of!(Parameters, normal_layers), 336);
        let plan = plan_world(&limits, None, None, None, None, 372)?;
        assert_eq!(plan.colors.size, [1, 1]);
        assert_eq!(plan.mask_count, 1);
        assert_eq!(plan.parameters.shape[3], 0.);
        assert_eq!(plan.parameters.far_layers, [u32::MAX; MAX_CHUNKS]);
        assert_eq!(plan.parameters.light_layers, [u32::MAX; MAX_CHUNKS]);
        assert_eq!(plan.parameters.normal_layers, [u32::MAX; MAX_CHUNKS]);
        assert!(plan_world(&limits, None, None, None, None, 371).is_err());
        Ok(())
    }

    #[test]
    fn plans_composite_tiles_with_partial_mips_and_one_dummy_mask_texel() -> Result<()> {
        let colors: Vec<_> = (0..2)
            .map(|_| {
                vec![PreparedTexture {
                    size: [4, 2],
                    row_pitch: 16,
                    layout: PixelLayout::Rgba8,
                    data: vec![0; 32],
                }]
            })
            .collect();
        let chunks = [WorldTerrainChunk {
            origin: [256, 512],
            layers: &[1],
            masks: &[],
        }];
        let source = WorldTerrainPaint {
            origin: [10., 20.],
            axes: [[1., 0.], [0., 1.]],
            detail: 1.,
            colors: &colors,
            chunks: &chunks,
        };
        let limits = Limits {
            max_texture_dimension_2d: 4,
            ..Limits::default()
        };
        let budget = PARAMETER_BYTES + 64 + 16;
        let plan = plan_world(&limits, Some(&source), None, None, None, budget)?;
        assert_eq!((plan.mask_side, plan.mask_count), (1, 1));
        assert_eq!(plan.parameters.shape[3], 1.);
        assert_eq!(
            plan.parameters.chunks[0],
            [[256, 512, 0, 0], [1, 0, 0, 0], [0; 4], [0; 4]]
        );
        assert_eq!(plan.parameters.far_layers, [u32::MAX; MAX_CHUNKS]);
        assert!(plan_world(&limits, Some(&source), None, None, None, budget - 1).is_err());
        let invalid_chunks = [WorldTerrainChunk {
            origin: [256, 512],
            layers: &[0, 1],
            masks: &[],
        }];
        let invalid = WorldTerrainPaint {
            chunks: &invalid_chunks,
            ..source
        };
        assert!(plan_world(&limits, Some(&invalid), None, None, None, budget).is_err());
        Ok(())
    }

    #[test]
    fn plans_packed_masks_and_preserves_the_source_layer_order() -> Result<()> {
        // Sims University and Starlight Shores have chunks of ten layers.
        let colors: Vec<_> = (0..10).map(|_| vec![color_texel()]).collect();
        let layers = [2, 1, 4, 3, 0, 9, 8, 7, 6, 5];
        let masks = [(); 3].map(|()| vec![0; MASK_BYTES]);
        let chunks = [
            WorldTerrainChunk {
                origin: [0, 256],
                layers: &layers,
                masks: &masks,
            },
            WorldTerrainChunk {
                origin: [256, 256],
                layers: &[3],
                masks: &masks[..1],
            },
        ];
        let source = WorldTerrainPaint {
            origin: [10., 20.],
            axes: [[1., 0.], [0., 1.]],
            detail: 0.5,
            colors: &colors,
            chunks: &chunks,
        };
        let limits = Limits::default();
        let budget = PARAMETER_BYTES + 10 * 4 + 4 * MASK_BYTES + 12;
        let plan = plan_world(&limits, Some(&source), None, None, None, budget)?;
        assert_eq!(plan.mask_count, 4);
        assert_eq!(plan.parameters.transform, [10., 20., 1., 0.]);
        assert_eq!(plan.parameters.shape, [0., 1., 0.5, 2.]);
        assert_eq!(
            plan.parameters.chunks[0],
            [[0, 256, 10, 0], [2, 1, 4, 3], [0, 9, 8, 7], [6, 5, 0, 0]]
        );
        assert_eq!(plan.parameters.chunks[1][0], [256, 256, 1, 3]);
        assert!(plan_world(&limits, Some(&source), None, None, None, budget - 1).is_err());

        let invalid_chunks = [WorldTerrainChunk {
            origin: [256, 256],
            layers: &[10],
            masks: &masks[..1],
        }];
        let invalid_indices = WorldTerrainPaint {
            chunks: &invalid_chunks,
            ..source
        };
        assert!(plan_world(&limits, Some(&invalid_indices), None, None, None, budget).is_err());
        Ok(())
    }

    #[test]
    fn combines_independent_color_shapes_and_switches_chunks_by_near_order() -> Result<()> {
        let near_colors = [vec![color_texel()]];
        let far_colors: Vec<_> = (0..2)
            .map(|_| {
                vec![PreparedTexture {
                    size: [4, 2],
                    row_pitch: 16,
                    layout: PixelLayout::Rgba8,
                    data: vec![0; 32],
                }]
            })
            .collect();
        let mask = [vec![0; MASK_BYTES]];
        let near_chunks = [
            WorldTerrainChunk {
                origin: [0, 0],
                layers: &[0],
                masks: &mask,
            },
            WorldTerrainChunk {
                origin: [256, 0],
                layers: &[0],
                masks: &mask,
            },
        ];
        let mut far_chunks = [
            WorldTerrainChunk {
                origin: [256, 0],
                layers: &[0],
                masks: &[],
            },
            WorldTerrainChunk {
                origin: [0, 0],
                layers: &[1],
                masks: &[],
            },
        ];
        let near = WorldTerrainPaint {
            origin: [10., 20.],
            axes: [[1., 0.], [0., 1.]],
            detail: 0.5,
            colors: &near_colors,
            chunks: &near_chunks,
        };
        let far = WorldTerrainPaint {
            detail: 1.,
            colors: &far_colors,
            chunks: &far_chunks,
            ..near
        };
        let limits = Limits::default();
        let light_maps = WorldTerrainLightMaps {
            radius: 180.,
            colors: &[vec![PreparedTexture {
                size: [2, 2],
                row_pitch: 8,
                layout: PixelLayout::Rgba8,
                data: vec![128; 16],
            }]],
            origins: &[[256, 0]],
        };
        let budget = PARAMETER_BYTES + 4 + 64 + 2 * MASK_BYTES + 16 + 4;
        let plan = plan_world(
            &limits,
            Some(&near),
            Some(&far),
            Some(&light_maps),
            None,
            budget,
        )?;
        assert_eq!(plan.colors.size, [1, 1]);
        assert_eq!(plan.far_colors.size, [4, 2]);
        assert_eq!(plan.parameters.far_layers, [1, 0, u32::MAX, u32::MAX]);
        assert_eq!(plan.parameters.chunks[1][0], [256, 0, 1, 1]);
        let selected = plan.parameters.with_near_chunks(0b01);
        assert_eq!(selected.chunks[0][0], [0, 0, 1, 0]);
        assert_eq!(selected.chunks[1][0], [256, 0, 0, 1]);
        assert_eq!(selected.light_layers, [u32::MAX, 0, u32::MAX, u32::MAX]);
        assert_eq!(selected.light_params, [180., 0., 0., 0.]);
        assert_eq!(plan.light_maps.size, [2, 2]);
        assert!(plan_world(
            &limits,
            Some(&near),
            Some(&far),
            Some(&light_maps),
            None,
            budget - 1
        )
        .is_err());
        assert!(plan_world(&limits, Some(&near), None, Some(&light_maps), None, budget).is_err());
        let standalone = plan_world(&limits, Some(&far), None, Some(&light_maps), None, budget)?;
        assert_eq!(
            standalone.parameters.light_layers,
            [0, u32::MAX, u32::MAX, u32::MAX]
        );

        let normal_chain = [vec![
            PreparedTexture {
                size: [4, 2],
                row_pitch: 16,
                layout: PixelLayout::Rgba8,
                data: vec![0; 32],
            },
            PreparedTexture {
                size: [2, 1],
                row_pitch: 8,
                layout: PixelLayout::Rgba8,
                data: vec![0; 8],
            },
        ]];
        let normals = WorldTerrainNormalMaps {
            normals: &normal_chain,
            origins: &[[0, 0]],
        };
        let budget_with_normals = budget - 4 + 40;
        let plan_with_normals = |normals, budget| {
            plan_world(
                &limits,
                Some(&near),
                Some(&far),
                Some(&light_maps),
                Some(normals),
                budget,
            )
        };
        let mapped = plan_with_normals(&normals, budget_with_normals)?;
        let mapped_near = mapped.parameters.with_near_chunks(0b01);
        assert_eq!(mapped_near.normal_layers, [0, u32::MAX, u32::MAX, u32::MAX]);
        assert_eq!(mapped.far_colors.mip_count, 1);
        assert_eq!(mapped.normal_maps.mip_count, 2);
        assert_eq!(mapped.normal_maps.bytes, 40);
        assert!(plan_with_normals(&normals, budget_with_normals - 1).is_err());
        let wrong_shape = WorldTerrainNormalMaps {
            normals: &near_colors,
            ..normals
        };
        assert!(plan_with_normals(&wrong_shape, budget_with_normals).is_err());

        let far = {
            let origin = far_chunks[0].origin;
            far_chunks[1].origin = origin;
            WorldTerrainPaint {
                colors: &far_colors,
                chunks: &far_chunks,
                ..near
            }
        };
        let error = plan_world(&limits, Some(&near), Some(&far), None, None, budget)
            .err()
            .context("expected duplicate chunk origin to be rejected")?;
        assert_eq!(error.to_string(), "duplicate world terrain chunk origin");
        Ok(())
    }

    fn color_texel() -> PreparedTexture {
        PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![0; 4],
        }
    }
}
