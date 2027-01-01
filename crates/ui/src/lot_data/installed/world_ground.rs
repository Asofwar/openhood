//! Installed world paint sampled on its native metre grid around a lot.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use glam::{UVec2, Vec2, Vec3, Vec4};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, lot::world_ground, texture, types};
use oh_render::preview::{PixelLayout, PreparedTexture};
use oh_vfs::Vfs;

use super::paint_mip::{self, MipBlend};
use crate::viewer_data::{decode_image, TextureOptions};

const CHUNK: u32 = 256;
const CAMERA_CHUNKS: usize = 4;
const PACKED_MASK_BYTES: usize = CHUNK as usize * CHUNK as usize * 4;
/// The world stores three blend textures for a chunk at most.
const CHUNK_LAYERS: usize = 12;
const DEFAULT_TERRAIN_TILE_SCALE: f32 = 8.;
const TERRAIN_DETAIL: Tgi = Tgi {
    type_id: types::DDS,
    group: 0,
    instance: 0xe65d_a8a3_892f_387c,
};

/// World paint and the lot frame needed to place its native masks.
pub struct WorldGround {
    /// Package supplying the terrain paint and its matching terrain geometry.
    pub(in crate::lot_data) world: PathBuf,
    /// World X/Z of lot corner (0, 0).
    pub lot_origin: [f32; 2],
    /// World X/Z vectors for one metre along the lot's X and Z axes.
    pub lot_axes: [[f32; 2]; 2],
    /// World cell coordinates of the crop's first sample.
    pub mask_origin: [u32; 2],
    /// Sample counts in the world X and Z directions.
    pub mask_size: [u32; 2],
    /// Base and painted layers in compositing order.
    pub layers: Vec<GroundLayer>,
}

/// Installed world paint data for camera-dependent sampling.
pub struct CameraPaint {
    /// World X/Z of lot corner (0, 0).
    pub origin: [f32; 2],
    /// World X/Z direction of each lot axis.
    pub axes: [[f32; 2]; 2],
    /// Validated uniform detail multiplier for Sunset Valley.
    pub detail: f32,
    /// Authored mip chains indexed by the chunk layer lists.
    pub colors: Vec<Vec<PreparedTexture>>,
    /// Native chunks touching the lot footprint.
    pub chunks: Vec<CameraPaintChunk>,
}

/// A native paint chunk with ordered color indices and groups of four signed masks.
pub struct CameraPaintChunk {
    /// World X/Z of the chunk's minimum corner, in metres.
    pub origin: [u32; 2],
    /// Color array indices in native blend order.
    pub layers: Vec<u32>,
    /// Tightly packed 256 by 256 RGBA planes containing signed bytes.
    /// An empty list marks a chunk with a single precomposited color texture.
    pub masks: Vec<Vec<u8>>,
}

/// Authored distant terrain lighting tiles from the selected world.
pub struct CameraLightMaps {
    /// Native height encoding radius in metres.
    pub radius: f32,
    /// Largest-first RGBA8 mip chains with linear RGB and the original alpha.
    pub colors: Vec<Vec<PreparedTexture>>,
    /// Minimum world X/Z corner of each tile, in color array order.
    pub origins: Vec<[u32; 2]>,
}

/// Authored distant terrain normal tiles from the selected world.
pub struct CameraNormalMaps {
    /// Largest-first linear RGBA8 mips carrying world X and Z in alpha and green.
    pub colors: Vec<Vec<PreparedTexture>>,
    /// Minimum world X/Z corner of each tile, in color array order.
    pub origins: Vec<[u32; 2]>,
}

/// The complete distant color atlas and the available authored lighting families.
pub(in crate::lot_data) struct DistantWorldPaint {
    /// Tile origins in Z-major order, with X changing fastest.
    pub origins: Vec<[u32; 2]>,
    pub colors: Vec<Vec<PreparedTexture>>,
    pub light_maps: Option<CameraLightMaps>,
    pub normal_maps: Option<CameraNormalMaps>,
    /// Decoded RGBA payload across all successfully loaded families.
    pub bytes: usize,
    pub issues: Vec<String>,
}

/// One diffuse texture and coverage plane from a world's terrain paint.
pub struct GroundLayer {
    /// Layer ordinal in the world texture table.
    pub ordinal: usize,
    pub texture: Tgi,
    /// Coverage with world X varying fastest.
    pub coverage: Vec<u8>,
}

pub(super) fn read_with_base(
    package: &Package,
    lot: &lot::Description<'_>,
    world: &Path,
    lot_key: Tgi,
    base_world: Option<&Path>,
) -> Result<WorldGround> {
    let Some(base_world) = base_world else {
        return read(package, lot, world);
    };
    let has_terrain = [world_ground::TEXTURES, types::WORLD_TERRAIN_PAINT]
        .into_iter()
        .all(|kind| package.entries().iter().any(|entry| entry.tgi == key(kind)));
    if has_terrain {
        return read(package, lot, world);
    }
    let base = Package::open(base_world).context("open the base world for saved lot terrain")?;
    ensure!(
        base.entries().iter().any(|entry| entry.tgi == lot_key),
        "the base world does not contain the selected saved lot descriptor"
    );
    read(&base, lot, base_world).context("read terrain from the base world")
}

pub(super) fn read(
    package: &Package,
    lot: &lot::Description<'_>,
    world: &Path,
) -> Result<WorldGround> {
    let table_data = super::resource(package, key(world_ground::TEXTURES))?;
    let table = world_ground::parse_layer_table(&table_data)?;
    let blend_data = super::resource(package, key(types::WORLD_TERRAIN_PAINT))?;
    let paint = world_ground::parse_blend_map(&blend_data)?;
    ensure!(
        table.size == paint.size && table.textures.len() == paint.layer_count(),
        "world texture table does not match the blend map"
    );

    let origin = Vec2::new(lot.origin[0], lot.origin[2]);
    let (sin, cos) = lot.heading.sin_cos();
    let x_axis = Vec2::new(cos, -sin);
    let z_axis = Vec2::new(sin, cos);
    let width = x_axis * lot.dimensions[0] as f32;
    let depth = z_axis * lot.dimensions[1] as f32;
    let mut min = origin;
    let mut max = origin;
    for corner in [origin + width, origin + depth, origin + width + depth] {
        min = min.min(corner);
        max = max.max(corner);
    }
    let world_size = Vec2::new(paint.size[0] as f32, paint.size[1] as f32);
    ensure!(
        min.cmpge(Vec2::ZERO).all() && max.cmple(world_size).all(),
        "lot footprint extends outside the world paint map"
    );
    // Keep one neighbouring cell for filtering at each edge of the rotated lot.
    let start = (min.floor() - Vec2::ONE).max(Vec2::ZERO).as_uvec2();
    let end = (max.ceil() + Vec2::ONE).min(world_size).as_uvec2();
    let size = end - start;
    let mut layers = Vec::new();
    for (ordinal, texture) in table.textures.into_iter().enumerate() {
        let mut coverage = Vec::with_capacity((size.x * size.y) as usize);
        for z in start.y..end.y {
            for x in start.x..end.x {
                coverage.push(
                    paint
                        .sample(ordinal, [x, z])
                        .context("missing world paint sample")?,
                );
            }
        }
        if ordinal == 0 || coverage.iter().any(|&value| value != 0) {
            layers.push(GroundLayer {
                ordinal,
                texture,
                coverage,
            });
        }
    }
    Ok(WorldGround {
        world: world.to_path_buf(),
        lot_origin: origin.to_array(),
        lot_axes: [x_axis.to_array(), z_axis.to_array()],
        mask_origin: start.to_array(),
        mask_size: size.to_array(),
        layers,
    })
}

fn key(type_id: u32) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: 1,
    }
}

/// Whether a layer above the base names a texture that no package holds. The
/// original then draws the other layers as usual.
fn is_absent(vfs: &Vfs, position: usize, texture: Tgi) -> bool {
    position > 0 && vfs.find(&texture).is_none()
}

/// Writes the "no paint" value into the channel of one layer.
fn clear_layer(masks: &mut [Vec<u8>], position: usize) {
    for pixel in masks[position / 4].as_chunks_mut::<4>().0 {
        pixel[position % 4] = 128;
    }
}

/// Projects the installed close-range, neutral-weather diffuse terrain into lot UV space.
///
/// Unsupported world settings or resources return an error so callers can use `baked_color`.
pub fn close_color(
    vfs: &Vfs,
    ground: &WorldGround,
    lot_size: [u32; 2],
    output_size: [u32; 2],
) -> Result<PreparedTexture> {
    ensure!(
        output_size
            .into_iter()
            .all(|side| (1..=4096).contains(&side)),
        "invalid world terrain color output dimensions"
    );
    let CloseWorld {
        textures, chunks, ..
    } = read_close_world(ground, None)?;
    let mut images = BTreeMap::new();
    for chunk in chunks.values() {
        for (position, &ordinal) in chunk.layers.iter().enumerate() {
            let texture = textures[usize::from(ordinal)];
            if is_absent(vfs, position, texture) {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(entry) = images.entry(ordinal) {
                entry.insert(paint_mip::read_world(
                    vfs,
                    texture,
                    lot_size,
                    output_size,
                    DEFAULT_TERRAIN_TILE_SCALE,
                    ground.lot_axes,
                )?);
            }
        }
    }
    let detail = read_detail(vfs)?;
    let origin = Vec2::from_array(ground.lot_origin);
    let [width, height] = output_size;
    let x_step = Vec2::from_array(ground.lot_axes[0]) * (lot_size[0] as f32 / width as f32);
    let z_step = Vec2::from_array(ground.lot_axes[1]) * (lot_size[1] as f32 / height as f32);
    let linear = std::array::from_fn(|i| srgb_to_linear(i as u8));
    let mut data = Vec::with_capacity((width * height * 4) as usize);
    for z in 0..height {
        for x in 0..width {
            let at = origin + (x as f32 + 0.5) * x_step + (z as f32 + 0.5) * z_step;
            let tile = at.as_uvec2() / CHUNK;
            let chunk = chunks
                .get(&(tile.x, tile.y))
                .context("world terrain sample outside supported chunks")?;
            let local = at - (tile * CHUNK).as_vec2();
            let uv = at / DEFAULT_TERRAIN_TILE_SCALE;
            let mut color = Vec3::ZERO;
            for (index, ordinal) in chunk.layers.iter().enumerate() {
                let mask = chunk.masks[index / 4].sample(local, index % 4);
                if mask <= -1. {
                    continue;
                }
                let Some(image) = images.get(ordinal) else {
                    continue;
                };
                let diffuse = sample_paint(&image.base, image.blend.as_ref(), uv, &linear);
                let alpha = (4. * (diffuse.w + mask)).clamp(0., 1.);
                color = color.lerp(diffuse.truncate(), alpha);
            }
            data.extend((color * detail).to_array().map(linear_to_srgb));
            data.push(255);
        }
    }
    Ok(PreparedTexture {
        size: output_size,
        row_pitch: width * 4,
        layout: PixelLayout::Rgba8,
        data,
    })
}

/// Reads the source color mip chains and signed world masks within the given payload budget.
pub fn camera_paint(vfs: &Vfs, ground: &WorldGround, budget: usize) -> Result<CameraPaint> {
    let CloseWorld {
        textures,
        chunks,
        mask_bytes,
    } = read_close_world(ground, Some(budget))?;
    let detail = read_detail(vfs)?;
    let mut remaining = budget - mask_bytes;
    let mut colors = Vec::new();
    let mut color_indices = BTreeMap::new();
    let mut camera_chunks = Vec::with_capacity(chunks.len());
    for ((x, z), chunk) in chunks {
        let mut layers = Vec::with_capacity(chunk.layers.len());
        let mut absent = Vec::new();
        for (position, &ordinal) in chunk.layers.iter().enumerate() {
            let key = textures[usize::from(ordinal)];
            if is_absent(vfs, position, key) {
                // The masks stay packed by position: the layer keeps its place without paint.
                absent.push(position);
                layers.push(layers[0]);
                continue;
            }
            let index = match color_indices.entry(key) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let mips = paint_mip::read_chain(vfs, key, remaining)?;
                    let bytes = mips.iter().map(|mip| mip.data.len()).sum();
                    remaining = remaining
                        .checked_sub(bytes)
                        .context("world terrain colors exceed the budget")?;
                    let index = u32::try_from(colors.len())?;
                    colors.push(mips);
                    *entry.insert(index)
                }
            };
            layers.push(index);
        }
        let mut masks: Vec<_> = chunk
            .masks
            .into_iter()
            .zip(layers.chunks(4))
            .map(|(mask, group)| mask.into_rgba(group.len()))
            .collect();
        for position in absent {
            clear_layer(&mut masks, position);
        }
        camera_chunks.push(CameraPaintChunk {
            origin: [x * CHUNK, z * CHUNK],
            layers,
            masks,
        });
    }
    paint_mip::match_sizes(&mut colors, budget - mask_bytes)?;
    Ok(CameraPaint {
        origin: ground.lot_origin,
        axes: ground.lot_axes,
        detail,
        colors,
        chunks: camera_chunks,
    })
}

const ATLAS_SIDE: u32 = 8;
const ATLAS_TILES: usize = (ATLAS_SIDE * ATLAS_SIDE) as usize;

#[derive(Clone, Copy)]
struct WorldTileFamily {
    prefix: u32,
    format: texture::Format,
    levels: usize,
}

impl WorldTileFamily {
    fn rgba_bytes(self, tiles: usize) -> usize {
        tiles
            * (0..self.levels)
                .map(|level| 4 * ((CHUNK >> level) as usize).pow(2))
                .sum::<usize>()
    }
}

const DISTANT_COLOR: WorldTileFamily = WorldTileFamily {
    prefix: 0x0002_0000,
    format: texture::Format::Bc1,
    levels: 4,
};
const DISTANT_LIGHT: WorldTileFamily = WorldTileFamily {
    prefix: 0x0007_0000,
    format: texture::Format::Bc3,
    levels: 4,
};
const DISTANT_NORMAL: WorldTileFamily = WorldTileFamily {
    prefix: 1,
    format: texture::Format::Bc3,
    levels: 9,
};

/// Reads the verified whole-world distant atlas from the installed world that owns the lot.
pub(in crate::lot_data) fn distant_world_paint(
    ground: &WorldGround,
    budget: usize,
) -> Result<DistantWorldPaint> {
    let package =
        Package::open(&ground.world).with_context(|| format!("open {}", ground.world.display()))?;
    let table_bytes = super::resource(&package, key(world_ground::TEXTURES))?;
    let (table, records) = world_ground::parse_chunk_table(&table_bytes)?;
    let origins = full_atlas_origins(table.size, &records)?;
    let load =
        |family, remaining| read_world_tiles(&package, &origins, table.size, family, remaining);
    let colors = load(DISTANT_COLOR, budget).context("complete world terrain color atlas")?;
    let mut bytes = DISTANT_COLOR.rgba_bytes(origins.len());
    let mut issues = Vec::new();

    let light_maps = match world_light_radius(&table_bytes).and_then(|radius| {
        load(DISTANT_LIGHT, budget - bytes).map(|colors| CameraLightMaps {
            radius,
            colors,
            origins: origins.clone(),
        })
    }) {
        Ok(maps) => {
            bytes += DISTANT_LIGHT.rgba_bytes(origins.len());
            Some(maps)
        }
        Err(error) => {
            issues.push(format!("Distant world light maps: {error:#}"));
            None
        }
    };
    let normal_maps = match load(DISTANT_NORMAL, budget - bytes) {
        Ok(colors) => {
            bytes += DISTANT_NORMAL.rgba_bytes(origins.len());
            Some(CameraNormalMaps {
                colors,
                origins: origins.clone(),
            })
        }
        Err(error) => {
            issues.push(format!("Distant world normal maps: {error:#}"));
            None
        }
    };

    Ok(DistantWorldPaint {
        origins,
        colors,
        light_maps,
        normal_maps,
        bytes,
        issues,
    })
}

fn full_atlas_origins(
    size: [u32; 2],
    records: &[world_ground::PaintChunk<'_>],
) -> Result<Vec<[u32; 2]>> {
    let [columns, rows] = size.map(|side| side / CHUNK);
    ensure!(
        size.iter()
            .all(|side| (CHUNK..=ATLAS_SIDE * CHUNK).contains(side) && side.is_multiple_of(CHUNK))
            && records.len() == (columns * rows) as usize,
        "expected a complete world terrain atlas of up to 8 by 8 tiles, got {} for {size:?}",
        records.len()
    );
    let mut present = [false; ATLAS_TILES];
    for record in records {
        ensure!(
            record.size == [CHUNK; 2]
                && record
                    .origin
                    .iter()
                    .zip(size)
                    .all(|(&coord, side)| coord < side && coord.is_multiple_of(CHUNK)),
            "invalid distant world terrain tile at {:?}",
            record.origin
        );
        let [x, z] = record.origin.map(|coord| coord / CHUNK);
        ensure!(
            !std::mem::replace(&mut present[(z * ATLAS_SIDE + x) as usize], true),
            "duplicate distant world terrain tile at {:?}",
            record.origin
        );
    }
    Ok((0..rows)
        .flat_map(|z| (0..columns).map(move |x| [x * CHUNK, z * CHUNK]))
        .collect())
}

/// Reads the original distant color tiles with their authored mip chains.
pub fn camera_composite(ground: &WorldGround, budget: usize) -> Result<CameraPaint> {
    let start = UVec2::from_array(ground.mask_origin);
    let size = UVec2::from_array(ground.mask_size);
    ensure!(
        size.cmpgt(UVec2::ZERO).all(),
        "empty world terrain footprint"
    );
    let end = UVec2::new(
        start
            .x
            .checked_add(size.x - 1)
            .context("world terrain footprint overflow")?,
        start
            .y
            .checked_add(size.y - 1)
            .context("world terrain footprint overflow")?,
    );
    let first = start / CHUNK;
    let last = end / CHUNK;
    ensure!(
        last.max_element() <= u32::from(u8::MAX),
        "world terrain tile index exceeds the composite key range"
    );
    let counts = last - first + UVec2::ONE;
    let count = (counts.x * counts.y) as usize;
    ensure!(
        count <= CAMERA_CHUNKS,
        "camera world terrain footprint exceeds the chunk limit"
    );

    let package =
        Package::open(&ground.world).with_context(|| format!("open {}", ground.world.display()))?;
    let mut remaining = budget;
    let mut colors = Vec::with_capacity(count);
    let mut chunks = Vec::with_capacity(count);
    for z in first.y..=last.y {
        for x in first.x..=last.x {
            let key = baked_color_key(x, z);
            let bytes = super::resource(&package, key)?;
            let mips = prepare_world_tile(&bytes, key, &mut remaining)?;
            chunks.push(CameraPaintChunk {
                origin: [x * CHUNK, z * CHUNK],
                layers: vec![u32::try_from(colors.len())?],
                masks: Vec::new(),
            });
            colors.push(mips);
        }
    }
    Ok(CameraPaint {
        origin: ground.lot_origin,
        axes: ground.lot_axes,
        detail: 1.,
        colors,
        chunks,
    })
}

/// Loads the installed light maps for the supplied world chunks in source order.
pub fn camera_light_maps(
    ground: &WorldGround,
    chunks: &[CameraPaintChunk],
    budget: usize,
) -> Result<CameraLightMaps> {
    ensure!(
        (1..=CAMERA_CHUNKS).contains(&chunks.len()),
        "expected one to four world terrain light map chunks"
    );
    let package =
        Package::open(&ground.world).with_context(|| format!("open {}", ground.world.display()))?;
    let table = super::resource(&package, key(world_ground::TEXTURES))?;
    let size = world_ground::parse_layer_table(&table)?.size;
    let radius = world_light_radius(&table)?;
    let origins: Vec<_> = chunks.iter().map(|chunk| chunk.origin).collect();
    let colors = read_world_tiles(&package, &origins, size, DISTANT_LIGHT, budget)?;
    Ok(CameraLightMaps {
        radius,
        colors,
        origins,
    })
}

fn world_light_radius(table: &[u8]) -> Result<f32> {
    // The verified v11 WTXT header stores the light map height range at byte 0x12.
    let height_range = u32::from_le_bytes(
        table
            .get(0x12..0x16)
            .context("missing world terrain light map height range")?
            .try_into()?,
    );
    ensure!(
        height_range > 0,
        "invalid world terrain light map height range"
    );
    Ok(height_range as f32 * 0.5)
}

/// Loads the installed normal map chains for the supplied composite chunks in source order.
pub fn camera_normal_maps(
    ground: &WorldGround,
    composites: &[CameraPaintChunk],
    budget: usize,
) -> Result<CameraNormalMaps> {
    ensure!(
        (1..=CAMERA_CHUNKS).contains(&composites.len())
            && composites
                .iter()
                .all(|chunk| chunk.layers.len() == 1 && chunk.masks.is_empty()),
        "expected one to four composite world terrain normal map chunks"
    );
    let package =
        Package::open(&ground.world).with_context(|| format!("open {}", ground.world.display()))?;
    let table = super::resource(&package, key(world_ground::TEXTURES))?;
    let size = world_ground::parse_layer_table(&table)?.size;
    let origins: Vec<_> = composites.iter().map(|chunk| chunk.origin).collect();
    let colors = read_world_tiles(&package, &origins, size, DISTANT_NORMAL, budget)?;
    Ok(CameraNormalMaps { colors, origins })
}

fn read_world_tiles(
    package: &Package,
    origins: &[[u32; 2]],
    size: [u32; 2],
    family: WorldTileFamily,
    budget: usize,
) -> Result<Vec<Vec<PreparedTexture>>> {
    ensure!(
        origins.len() <= ATLAS_TILES && family.rgba_bytes(origins.len()) <= budget,
        "world terrain tile family exceeds the budget"
    );
    let mut remaining = budget;
    let mut colors = Vec::with_capacity(origins.len());
    for (index, &origin) in origins.iter().enumerate() {
        ensure!(
            origin.into_iter().zip(size).all(|(coord, side)| {
                coord.is_multiple_of(CHUNK)
                    && coord / CHUNK <= u32::from(u8::MAX)
                    && coord.checked_add(CHUNK).is_some_and(|end| end <= side)
            }) && !origins[..index].contains(&origin),
            "invalid or duplicate world terrain map chunk {origin:?}"
        );
        let [x, z] = origin.map(|coord| coord / CHUNK);
        let key = world_tile_key(family.prefix, x, z);
        let bytes = super::resource(package, key)?;
        let image =
            texture::parse(&bytes).with_context(|| format!("read world terrain map {key}"))?;
        ensure!(
            image.format() == family.format
                && image.mips().len() == family.levels
                && image.mips()[0].dimensions() == (CHUNK, CHUNK),
            "expected a {CHUNK} by {CHUNK} {:?} world terrain map with {} authored mips ({key})",
            family.format,
            family.levels
        );
        colors.push(prepare_world_tile(&bytes, key, &mut remaining)?);
    }
    Ok(colors)
}

fn prepare_world_tile(
    bytes: &[u8],
    key: Tgi,
    remaining: &mut usize,
) -> Result<Vec<PreparedTexture>> {
    let mips = paint_mip::prepare_chain(bytes, *remaining)
        .with_context(|| format!("read world terrain tile {key}"))?;
    ensure!(
        mips[0].size == [CHUNK; 2],
        "invalid world terrain tile {key}"
    );
    *remaining = remaining
        .checked_sub(mips.iter().map(|mip| mip.data.len()).sum())
        .context("world terrain tiles exceed the budget")?;
    Ok(mips)
}

struct CloseWorld {
    textures: Vec<Tgi>,
    chunks: BTreeMap<(u32, u32), CloseChunk>,
    mask_bytes: usize,
}

struct CloseChunk {
    layers: Vec<u8>,
    masks: Vec<PackedMask>,
}

fn read_close_world(ground: &WorldGround, camera_budget: Option<usize>) -> Result<CloseWorld> {
    let world = &ground.world;
    let package = Package::open(world).with_context(|| format!("open {}", world.display()))?;
    ensure_default_tile_scale(world, &package)?;
    let bytes = super::resource(&package, key(world_ground::TEXTURES))?;
    let (table, records) = world_ground::parse_chunk_table(&bytes)?;
    ensure!(
        table.size.iter().all(|side| *side <= 256 * CHUNK),
        "world terrain exceeds the packed blend texture coordinate range"
    );

    let start = UVec2::from_array(ground.mask_origin);
    let size = UVec2::from_array(ground.mask_size);
    let world_size = UVec2::from_array(table.size);
    ensure!(
        start.cmplt(world_size).all()
            && size.cmpgt(UVec2::ZERO).all()
            && size.cmple(world_size - start).all(),
        "invalid world terrain footprint"
    );
    let first = start / CHUNK;
    let last = (start + size - UVec2::ONE) / CHUNK;
    let counts = last - first + UVec2::ONE;
    let chunk_count = (counts.x * counts.y) as usize;
    if camera_budget.is_some() {
        ensure!(
            chunk_count <= CAMERA_CHUNKS,
            "camera world terrain footprint exceeds the chunk limit"
        );
    }

    let mut selected = Vec::with_capacity(chunk_count);
    let mut mask_bytes = 0;
    for z in first.y..=last.y {
        for x in first.x..=last.x {
            let origin = [x * CHUNK, z * CHUNK];
            let mut matches = records.iter().filter(|chunk| chunk.origin == origin);
            let record = matches.next().context("world terrain chunk missing")?;
            ensure!(
                matches.next().is_none()
                    && record.size == [CHUNK; 2]
                    && record.layers.first() == Some(&0)
                    && record.layers.len() <= CHUNK_LAYERS,
                "unsupported world terrain chunk bounds or paint order"
            );
            mask_bytes += record.layers.len().div_ceil(4) * PACKED_MASK_BYTES;
            selected.push((x, z, record.layers));
        }
    }
    if let Some(budget) = camera_budget {
        ensure!(
            mask_bytes <= budget,
            "world terrain masks exceed the budget"
        );
    }

    let mut chunks = BTreeMap::new();
    for (x, z, layers) in selected {
        let masks = layers
            .chunks(4)
            .enumerate()
            .map(|(index, group)| read_mask(&package, x, z, index, group.len()))
            .collect::<Result<_>>()?;
        chunks.insert(
            (x, z),
            CloseChunk {
                layers: layers.to_vec(),
                masks,
            },
        );
    }
    Ok(CloseWorld {
        textures: table.textures,
        chunks,
        mask_bytes,
    })
}

struct PackedMask {
    data: Vec<u8>,
    pitch: usize,
    channels: usize,
}

impl PackedMask {
    fn into_rgba(self, required: usize) -> Vec<u8> {
        let row_bytes = CHUNK as usize * 4;
        if self.channels == 4 && self.pitch == row_bytes {
            let mut rgba = self.data;
            if required < 4 {
                for pixel in rgba.as_chunks_mut::<4>().0 {
                    pixel[required..].fill(128);
                }
            }
            return rgba;
        }
        let mut rgba = vec![128; PACKED_MASK_BYTES];
        for (src, dst) in self
            .data
            .chunks_exact(self.pitch)
            .zip(rgba.chunks_exact_mut(row_bytes))
        {
            for (src, dst) in src
                .chunks_exact(self.channels)
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst[..required].copy_from_slice(&src[..required]);
            }
        }
        rgba
    }

    fn sample(&self, local: Vec2, channel: usize) -> f32 {
        let last = Vec2::splat((CHUNK - 1) as f32);
        let p = (local - Vec2::splat(0.5)).clamp(Vec2::ZERO, last);
        let lo = p.as_uvec2();
        let hi = (lo + UVec2::ONE).min(last.as_uvec2());
        let f = p - lo.as_vec2();
        let component = |x: u32, z: u32| {
            let byte = self.data[z as usize * self.pitch + x as usize * self.channels + channel];
            (f32::from(byte as i8) / 127.).max(-1.)
        };
        let north = component(lo.x, lo.y) * (1. - f.x) + component(hi.x, lo.y) * f.x;
        let south = component(lo.x, hi.y) * (1. - f.x) + component(hi.x, hi.y) * f.x;
        north * (1. - f.y) + south * f.y
    }
}

/// The World.ini inside of a world.
const WORLD_INI: Tgi = Tgi {
    type_id: 0x1f88_6ead,
    group: 0,
    instance: 0x3ec0_cf0c_c4a6_540f,
};

fn ensure_default_tile_scale(path: &Path, package: &Package) -> Result<()> {
    if let Some(entry) = (package.entries().iter()).find(|entry| entry.tgi == WORLD_INI) {
        check_tile_scale(&package.read(entry)?)?;
    }
    for ini in [path.with_extension("ini"), path.with_file_name("World.ini")] {
        match std::fs::read(&ini) {
            Ok(bytes) => check_tile_scale(&bytes)
                .with_context(|| format!("world terrain settings in {}", ini.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("read world terrain settings"),
        }
    }
    Ok(())
}

fn check_tile_scale(bytes: &[u8]) -> Result<()> {
    if let Some(value) = ini_value(bytes, "WorldSpecificParams", "TerrainTileScale")? {
        ensure!(
            value.parse::<f32>()? == DEFAULT_TERRAIN_TILE_SCALE,
            "world terrain tile scale {value} is unsupported"
        );
    }
    Ok(())
}

/// The last value of a key in a section of a World.ini.
fn ini_value<'a>(bytes: &'a [u8], section: &str, key: &str) -> Result<Option<&'a str>> {
    let text = std::str::from_utf8(bytes).context("unsupported World.ini encoding")?;
    ensure!(!text.contains('\0'), "unsupported World.ini encoding");
    let mut inside = false;
    let mut found = None;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.split(';').next().unwrap_or_default().trim();
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            inside = name.trim().eq_ignore_ascii_case(section);
        } else if let Some((name, value)) = line.split_once('=') {
            if inside && name.trim().eq_ignore_ascii_case(key) {
                found = Some(value.trim());
            }
        }
    }
    Ok(found)
}

/// The color of the wall tops that a world sets for its lots, as an sRGB texel.
/// The game reads it from the World.ini of the world in linear light. A saved
/// neighborhood leaves the file to its base world.
pub(in crate::lot_data) fn wall_top_color(
    package: &Package,
    base_world: Option<&Path>,
) -> Result<Option<[u8; 4]>> {
    let entry = |package: &Package| {
        let mut entries = package.entries().iter();
        entries.find(|entry| entry.tgi == WORLD_INI).cloned()
    };
    if let Some(entry) = entry(package) {
        return wall_top(&package.read(&entry)?);
    }
    let Some(base_world) = base_world else {
        return Ok(None);
    };
    let base =
        Package::open(base_world).with_context(|| format!("open {}", base_world.display()))?;
    match entry(&base) {
        Some(entry) => wall_top(&base.read(&entry)?),
        None => Ok(None),
    }
}

fn wall_top(bytes: &[u8]) -> Result<Option<[u8; 4]>> {
    let Some(value) = ini_value(bytes, "LotRenderSettings", "WallTopColor")? else {
        return Ok(None);
    };
    let mut channels = value.split_whitespace().map(str::parse::<f32>);
    let mut texel = [255; 4];
    for channel in &mut texel[..3] {
        let light = channels
            .next()
            .context("WallTopColor needs three numbers")??;
        ensure!(light.is_finite(), "WallTopColor {value} is not a color");
        *channel = linear_to_srgb(light.clamp(0., 1.));
    }
    Ok(Some(texel))
}

fn read_mask(
    package: &Package,
    x: u32,
    z: u32,
    index: usize,
    required: usize,
) -> Result<PackedMask> {
    let key = Tgi {
        type_id: types::DDS,
        group: 1,
        instance: 0x0010_0000_0000_0000
            | ((index as u64) << 32)
            | (u64::from(z) << 24)
            | (u64::from(x) << 8),
    };
    let bytes = super::resource(package, key)?;
    let texture = texture::parse(&bytes)
        .with_context(|| format!("decode world terrain blend texture {key}"))?;
    let channels = match texture.format() {
        texture::Format::Q8W8V8U8 => 4,
        texture::Format::V8U8 => 2,
        _ => anyhow::bail!("unsupported world terrain blend texture format: {key}"),
    };
    ensure!(
        channels >= required && texture.face_count() == 1,
        "unsupported world terrain blend texture channels: {key}"
    );
    let mip = &texture.mips()[0];
    ensure!(
        mip.dimensions() == (CHUNK, CHUNK) && texture.mips().len() == 1,
        "unsupported world terrain blend texture dimensions: {key}"
    );
    Ok(PackedMask {
        data: mip.data().to_vec(),
        pitch: mip.row_pitch(),
        channels,
    })
}

fn read_detail(vfs: &Vfs) -> Result<f32> {
    let resource = vfs.get(&TERRAIN_DETAIL).context("missing terrain_detail")?;
    let bytes = vfs.read(&resource)?;
    let detail = texture::parse(&bytes)?;
    ensure!(
        detail.format() == texture::Format::L8
            && detail.face_count() == 1
            && detail
                .mips()
                .iter()
                .all(|mip| mip.data().iter().all(|&value| value == 128)),
        "only the uniform terrain_detail resource is supported"
    );
    Ok(2. * 128. / 255.)
}

/// Applies the High texture-quality filter on both authored texel grids.
pub(super) fn sample_paint(
    image: &PreparedTexture,
    blend: Option<&MipBlend>,
    uv: Vec2,
    linear: &[f32; 256],
) -> Vec4 {
    let base = sample_diffuse(image, uv, linear);
    if let Some(blend) = blend {
        base.lerp(sample_diffuse(&blend.upper, uv, linear), blend.weight)
    } else {
        base
    }
}

fn sample_diffuse(image: &PreparedTexture, uv: Vec2, linear: &[f32; 256]) -> Vec4 {
    let axis = |t: f32, size: u32| {
        let p = t.rem_euclid(1.) * size as f32 - 0.5;
        let low = p.floor();
        let i = (low as i32).rem_euclid(size as i32) as usize;
        (i, (i + 1) % size as usize, p - low)
    };
    let (x0, x1, x) = axis(uv.x, image.size[0]);
    let (z0, z1, z) = axis(uv.y, image.size[1]);
    let at = |x, z| {
        let p = z * image.row_pitch as usize + x * 4;
        Vec4::new(
            linear[image.data[p] as usize],
            linear[image.data[p + 1] as usize],
            linear[image.data[p + 2] as usize],
            f32::from(image.data[p + 3]) / 255.,
        )
    };
    at(x0, z0)
        .lerp(at(x1, z0), x)
        .lerp(at(x0, z1).lerp(at(x1, z1), x), z)
}

pub(super) fn srgb_to_linear(byte: u8) -> f32 {
    let s = f32::from(byte) / 255.;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Projects the world's installed distant diffuse map into the lot's local UV frame.
pub fn baked_color(
    ground: &WorldGround,
    lot_size: [u32; 2],
    output_size: [u32; 2],
) -> Result<PreparedTexture> {
    ensure!(
        output_size
            .into_iter()
            .all(|side| (1..=4096).contains(&side)),
        "invalid world terrain color output dimensions"
    );
    let start = UVec2::from_array(ground.mask_origin);
    let size = UVec2::from_array(ground.mask_size);
    let end = start + size;
    let first_chunk = start / CHUNK;
    let last_chunk = (end - UVec2::ONE) / CHUNK;
    let package =
        Package::open(&ground.world).with_context(|| format!("open {}", ground.world.display()))?;
    let linear: [f32; 256] = std::array::from_fn(|i| srgb_to_linear(i as u8));
    let mut colors = vec![Vec3::ZERO; (size.x * size.y) as usize];
    for chunk_z in first_chunk.y..=last_chunk.y {
        for chunk_x in first_chunk.x..=last_chunk.x {
            let key = baked_color_key(chunk_x, chunk_z);
            let tile = decode_image(
                &super::resource(&package, key)?,
                TextureOptions {
                    bc: false,
                    max_dimension: CHUNK,
                },
            )
            .with_context(|| format!("read world terrain color {key}"))?;
            ensure!(
                tile.layout == PixelLayout::Rgba8 && tile.size == [CHUNK; 2],
                "invalid world terrain color tile {key}"
            );
            let tile_start = UVec2::new(chunk_x, chunk_z) * CHUNK;
            let tile_end = tile_start + UVec2::splat(CHUNK);
            let region_start = tile_start.max(start);
            let region_end = tile_end.min(end);
            for z in region_start.y..region_end.y {
                for x in region_start.x..region_end.x {
                    let source =
                        ((z - tile_start.y) * tile.row_pitch + (x - tile_start.x) * 4) as usize;
                    let pixel = tile
                        .data
                        .get(source..source + 4)
                        .context("missing world terrain color pixel")?;
                    ensure!(pixel[3] == 255, "transparent world terrain color in {key}");
                    let index = ((z - start.y) * size.x + x - start.x) as usize;
                    colors[index] = Vec3::new(
                        linear[pixel[0] as usize],
                        linear[pixel[1] as usize],
                        linear[pixel[2] as usize],
                    );
                }
            }
        }
    }
    let crop_offset = Vec2::from_array(ground.lot_origin) - start.as_vec2() - Vec2::splat(0.5);
    let [width, height] = output_size;
    let x_step = Vec2::from_array(ground.lot_axes[0]) * (lot_size[0] as f32 / width as f32);
    let z_step = Vec2::from_array(ground.lot_axes[1]) * (lot_size[1] as f32 / height as f32);
    let mut data = Vec::with_capacity((width * height * 4) as usize);
    for z in 0..height {
        for x in 0..width {
            let at = crop_offset + (x as f32 + 0.5) * x_step + (z as f32 + 0.5) * z_step;
            let at = at.clamp(Vec2::ZERO, (size - UVec2::ONE).as_vec2());
            let p = at.as_uvec2();
            let next = (p + UVec2::ONE).min(size - UVec2::ONE);
            let fraction = at - p.as_vec2();
            let color = |x, z| colors[(z * size.x + x) as usize];
            let top = color(p.x, p.y).lerp(color(next.x, p.y), fraction.x);
            let bottom = color(p.x, next.y).lerp(color(next.x, next.y), fraction.x);
            data.extend(top.lerp(bottom, fraction.y).to_array().map(linear_to_srgb));
            data.push(255);
        }
    }
    Ok(PreparedTexture {
        size: output_size,
        row_pitch: width * 4,
        layout: PixelLayout::Rgba8,
        data,
    })
}

fn baked_color_key(chunk_x: u32, chunk_z: u32) -> Tgi {
    world_tile_key(0x0002_0000, chunk_x, chunk_z)
}

fn world_tile_key(instance_high: u32, chunk_x: u32, chunk_z: u32) -> Tgi {
    Tgi {
        type_id: types::DDS,
        group: 1,
        instance: (u64::from(instance_high) << 32)
            | (u64::from(chunk_z) << 24)
            | (u64::from(chunk_x) << 8),
    }
}

pub(super) fn linear_to_srgb(linear: f32) -> u8 {
    let srgb = if linear <= 0.0031308 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1. / 2.4) - 0.055
    };
    (srgb * 255.).round() as u8
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use oh_vfs::Source;

    use super::*;

    #[test]
    fn world_leaf_lookup_uses_its_own_dds_family_and_metre_coordinates() -> Result<()> {
        let expected: Tgi = "00B2D882:00000001:0009000006000300".parse()?;
        assert_eq!(world_tile_key(0x0009_0000, 3, 6), expected);
        assert_ne!(world_tile_key(DISTANT_LIGHT.prefix, 3, 6), expected);
        assert_ne!(baked_color_key(3, 6), expected);
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed Aurora Skies.world file in OPENHOOD_TEST_WORLD"]
    fn installed_aurora_needs_no_world_leaf_generation_when_drawing_starts() -> Result<()> {
        let path =
            std::env::var_os("OPENHOOD_TEST_WORLD").context("missing OPENHOOD_TEST_WORLD")?;
        let package = Package::open(path)?;
        let bytes = super::super::resource(&package, key(world_ground::TEXTURES))?;
        let (table, records) = world_ground::parse_chunk_table(&bytes)?;
        let origins = full_atlas_origins(table.size, &records)?;
        let leaf = WorldTileFamily {
            prefix: 0x0009_0000,
            format: texture::Format::Bc3,
            levels: 4,
        };
        // Even if every chunk has settled at detail 4, the resource check skips them all.
        let maps = read_world_tiles(&package, &origins, table.size, leaf, leaf.rgba_bytes(64))?;
        assert_eq!(maps.len(), 64);
        Ok(())
    }

    #[test]
    fn reads_default_tile_scale_from_world_specific_settings() {
        assert!(check_tile_scale(b"[WorldSpecificParams]\nGameEntryFlyThrough=1").is_ok());
        assert!(check_tile_scale(
            b"[Other]\nTerrainTileScale=5\n[worldspecificparams]\nTerrainTileScale=8.0 ; meters"
        )
        .is_ok());
        assert!(check_tile_scale(b"[WorldSpecificParams]\nTerrainTileScale=5").is_err());
        assert!(check_tile_scale(b"[WorldSpecificParams]\nTerrainTileScale=bad").is_err());
        // The numbers of a world stand in linear light, like the 0.25 of the game.
        let color = |numbers: &str| {
            let ini = format!("[LotRenderSettings]\r\n; r,g,b\r\nWallTopColor={numbers}\r\n");
            wall_top(ini.as_bytes())
        };
        assert_eq!(color("0.25 0.25 0.25").unwrap(), Some([137, 137, 137, 255]));
        assert_eq!(color("0.08 0.07 0.07").unwrap(), Some([80, 75, 75, 255]));
        assert!(color("0.08 0.07").is_err());
        assert_eq!(wall_top(b"[Other]\nWallTopColor=1 1 1").unwrap(), None);
    }

    #[test]
    #[ignore = "requires the installed Aurora Skies world in OPENHOOD_USER_DIR"]
    fn installed_aurora_close_terrain_reads_both_authored_blend_masks() -> Result<()> {
        let world = PathBuf::from(
            std::env::var_os("OPENHOOD_USER_DIR").context("missing OPENHOOD_USER_DIR")?,
        )
        .join("InstalledWorlds/Aurora Skies.world");
        let package = Package::open(&world)?;
        let descriptor =
            super::super::resource(&package, "D063545B:00000000:AE66005049690AF0".parse()?)?;
        let ground = read(&package, &lot::parse_description(&descriptor)?, &world)?;
        let close = read_close_world(&ground, None)?;
        assert_eq!(close.chunks.len(), 1);
        let chunk = &close.chunks[&(3, 6)];
        assert_eq!(chunk.layers.len(), 8);
        assert_eq!(chunk.masks.len(), 2);
        Ok(())
    }

    #[test]
    fn diffuse_mip_filter_combines_linear_rgb_and_alpha_before_world_blending() {
        let base = PreparedTexture {
            size: [2, 1],
            row_pitch: 8,
            layout: PixelLayout::Rgba8,
            data: vec![0, 0, 0, 0, 255, 0, 0, 255],
        };
        let blend = MipBlend {
            upper: PreparedTexture {
                size: [1, 1],
                row_pitch: 4,
                layout: PixelLayout::Rgba8,
                data: vec![0, 0, 255, 128],
            },
            weight: 0.5,
        };
        let linear = std::array::from_fn(|i| srgb_to_linear(i as u8));
        let result = sample_paint(&base, Some(&blend), Vec2::splat(0.5), &linear);
        assert_eq!(
            result.truncate().to_array().map(linear_to_srgb),
            [137, 0, 188]
        );
        assert!((result.w - 0.5 * (0.5 + 128.0 / 255.0)).abs() < 1e-6);
    }

    #[test]
    fn close_terrain_uses_texel_centers_and_clamps_blends_at_chunk_edges() {
        let image = PreparedTexture {
            size: [2, 2],
            row_pitch: 8,
            layout: PixelLayout::Rgba8,
            data: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        };
        let linear = std::array::from_fn(|i| srgb_to_linear(i as u8));
        let world_point = Vec2::new(1026., 774.);
        let uv = world_point / DEFAULT_TERRAIN_TILE_SCALE;
        let color = sample_diffuse(&image, uv, &linear);
        assert_eq!(color, Vec4::new(0., 0., 1., 1.));
        assert_eq!(
            sample_diffuse(&image, uv + Vec2::new(1., 32.), &linear),
            color
        );
        assert_eq!(
            sample_diffuse(&image, Vec2::new(0., 0.25), &linear),
            Vec4::new(0.5, 0.5, 0., 1.)
        );

        let mut mask = PackedMask {
            data: vec![128; (CHUNK * CHUNK * 2) as usize],
            pitch: CHUNK as usize * 2,
            channels: 2,
        };
        mask.data[..4].copy_from_slice(&[127, 128, 0, 128]);
        mask.data[(CHUNK as usize - 1) * 2] = 64;
        assert!((mask.sample(Vec2::new(0.25, 0.5), 0) - 1.).abs() < 0.001);
        assert!((mask.sample(Vec2::new(1., 0.5), 0) - 0.5).abs() < 0.001);
        assert!((mask.sample(Vec2::new(255.75, 0.5), 0) - 64. / 127.).abs() < 0.001);
        assert!((mask.sample(Vec2::new(1., 0.5), 1) + 1.).abs() < 0.001);
    }

    #[test]
    fn camera_masks_strip_row_padding_and_fill_unused_signed_channels() {
        let pitch = CHUNK as usize * 2 + 4;
        let mut data = vec![0; pitch * CHUNK as usize];
        data[..4].copy_from_slice(&[255, 127, 3, 200]);
        data[pitch..pitch + 2].copy_from_slice(&[254, 64]);
        let rgba = PackedMask {
            data,
            pitch,
            channels: 2,
        }
        .into_rgba(2);
        assert_eq!(rgba.len(), PACKED_MASK_BYTES);
        assert_eq!(&rgba[..8], &[255, 127, 128, 128, 3, 200, 128, 128]);
        let second_row = CHUNK as usize * 4;
        assert_eq!(&rgba[second_row..second_row + 4], &[254, 64, 128, 128]);
    }

    #[test]
    fn a_layer_without_a_texture_loses_only_its_own_mask_channel() {
        let mut masks = vec![vec![1, 2, 3, 4, 5, 6, 7, 8]; 2];
        clear_layer(&mut masks, 5);
        assert_eq!(masks[0], [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(masks[1], [1, 128, 3, 4, 5, 128, 7, 8]);
    }

    #[test]
    fn distant_world_origins_validate_complete_grid_and_ignore_table_order() -> Result<()> {
        let mut records: Vec<_> = (0..64)
            .rev()
            .map(|index| world_ground::PaintChunk {
                origin: [index % 8 * CHUNK, index / 8 * CHUNK],
                size: [CHUNK; 2],
                layers: &[0],
            })
            .collect();
        let origins = full_atlas_origins([2048; 2], &records)?;
        assert_eq!(origins.len(), 64);
        assert_eq!(
            &origins[..9],
            &[
                [0, 0],
                [256, 0],
                [512, 0],
                [768, 0],
                [1024, 0],
                [1280, 0],
                [1536, 0],
                [1792, 0],
                [0, 256],
            ]
        );
        assert_eq!(origins[63], [1792, 1792]);
        assert!(full_atlas_origins([1024; 2], &records).is_err());
        assert!(full_atlas_origins([2048; 2], &records[1..]).is_err());
        records[0].origin = records[1].origin;
        assert!(full_atlas_origins([2048; 2], &records).is_err());
        records[0].origin = [1792, 1792];
        records[0].size = [CHUNK / 2, CHUNK];
        assert!(full_atlas_origins([2048; 2], &records).is_err());
        // Moonlight Falls, Oasis Landing, Appaloosa Plains and Sims University
        // are smaller than the other worlds.
        records.retain(|record| record.origin.iter().all(|&at| at < 1536));
        let origins = full_atlas_origins([1536; 2], &records)?;
        assert_eq!(origins.len(), 36);
        assert_eq!(origins[5..7], [[1280, 0], [0, 256]]);
        assert!(full_atlas_origins([1536; 2], &records[1..]).is_err());
        assert!(full_atlas_origins([1536 + 1; 2], &records).is_err());
        assert!(full_atlas_origins([2304; 2], &records).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed base world"]
    fn installed_distant_world_paint_loads_all_authored_mips_in_source_grid_order() -> Result<()> {
        let game = PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?,
        );
        let path = game.join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let package = Package::open(&path)?;
        let descriptor = super::super::resource(
            &package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: 0x6c11_001b_a64b_daf0,
            },
        )?;
        let descriptor = lot::parse_description(&descriptor)?;
        let ground = read(&package, &descriptor, &path)?;
        let atlas = distant_world_paint(&ground, 66_934_016)?;
        assert_eq!(atlas.bytes, 66_934_016);
        assert!(atlas.issues.is_empty(), "{:?}", atlas.issues);
        let lights = atlas.light_maps.context("missing installed light maps")?;
        let normals = atlas.normal_maps.context("missing installed normal maps")?;
        assert_eq!(lights.radius, 500.);
        assert_eq!(lights.origins, atlas.origins);
        assert_eq!(normals.origins, atlas.origins);
        assert_eq!(atlas.origins.len(), 64);
        for (chains, prefix, levels) in [
            (&atlas.colors, 0x0002_0000, 4),
            (&lights.colors, 0x0007_0000, 4),
            (&normals.colors, 1, 9),
        ] {
            assert_eq!(chains.len(), 64);
            for (index, (origin, chain)) in atlas.origins.iter().zip(chains).enumerate() {
                assert_eq!(
                    *origin,
                    [index as u32 % 8 * CHUNK, index as u32 / 8 * CHUNK]
                );
                assert_eq!(chain.len(), levels);
                for (level, mip) in chain.iter().enumerate() {
                    let side = CHUNK >> level;
                    assert_eq!(mip.size, [side; 2]);
                    assert_eq!(mip.row_pitch, side * 4);
                    assert_eq!(mip.layout, PixelLayout::Rgba8);
                }
                if [0, 28, 36, 63].contains(&index) {
                    let key = world_tile_key(prefix, origin[0] / CHUNK, origin[1] / CHUNK);
                    let source = super::super::resource(&package, key)?;
                    let source = texture::parse(&source)?;
                    for (level, mip) in chain.iter().enumerate() {
                        assert_eq!(mip.data, source.to_rgba8(level)?);
                    }
                }
            }
        }
        assert!(distant_world_paint(&ground, 22_282_239).is_err());
        let color_only = distant_world_paint(&ground, 22_282_240)?;
        assert_eq!(color_only.bytes, 22_282_240);
        assert!(color_only.light_maps.is_none());
        assert!(color_only.normal_maps.is_none());
        assert_eq!(color_only.issues.len(), 2);
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed base world"]
    fn installed_color_crosses_the_world_chunk_boundary() -> Result<()> {
        let game = PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?,
        );
        let path = game.join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let package = Package::open(&path)?;
        let descriptor = super::super::resource(
            &package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: 0x6c11_001b_a64b_daf0,
            },
        )?;
        let descriptor = lot::parse_description(&descriptor)?;
        let ground = read(&package, &descriptor, &path)?;
        assert_eq!(
            ground
                .layers
                .iter()
                .map(|layer| layer.ordinal)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        assert!(ground.mask_origin[1] < 1024 && ground.mask_origin[1] + ground.mask_size[1] > 1024);

        let budget = 696_320;
        let mut composite = camera_composite(&ground, budget)?;
        assert_eq!(composite.origin, ground.lot_origin);
        assert_eq!(composite.axes, ground.lot_axes);
        assert_eq!(composite.detail, 1.);
        assert_eq!(composite.chunks.len(), 2);
        assert_eq!(composite.colors.len(), 2);
        for (index, chunk) in composite.chunks.iter().enumerate() {
            assert_eq!(chunk.origin, [1024, (3 + index as u32) * CHUNK]);
            assert_eq!(chunk.layers, [index as u32]);
            assert!(chunk.masks.is_empty());
            let mips = &composite.colors[index];
            assert_eq!(mips.len(), 4);
            for (mip, side) in mips.iter().zip([256, 128, 64, 32]) {
                assert_eq!(mip.size, [side; 2]);
                assert_eq!(mip.row_pitch, side * 4);
                assert_eq!(mip.data.len(), (side * side * 4) as usize);
            }
        }
        let error = camera_composite(&ground, budget - 1)
            .err()
            .context("composite exceeded its budget")?;
        assert!(format!("{error:#}").contains("budget"));

        composite.chunks.reverse();
        let light_maps = camera_light_maps(&ground, &composite.chunks, budget)?;
        assert_eq!(light_maps.radius, 500.);
        assert_eq!(light_maps.origins, [[1024, 1024], [1024, 768]]);
        assert_eq!(light_maps.colors.len(), 2);
        let source_instances = [0x0007_0000_0400_0400, 0x0007_0000_0300_0400];
        for (mips, instance) in light_maps.colors.iter().zip(source_instances) {
            let key = Tgi {
                type_id: types::DDS,
                group: 1,
                instance,
            };
            let source = super::super::resource(&package, key)?;
            let image = texture::parse(&source)?;
            assert_eq!(image.format(), texture::Format::Bc3);
            assert_eq!(mips.len(), 4);
            for (level, (mip, side)) in mips.iter().zip([256, 128, 64, 32]).enumerate() {
                assert_eq!(mip.size, [side; 2]);
                assert_eq!(mip.row_pitch, side * 4);
                assert_eq!(mip.data, image.to_rgba8(level)?);
            }
        }
        let error = camera_light_maps(&ground, &composite.chunks, budget - 1)
            .err()
            .context("light maps exceeded their budget")?;
        assert!(format!("{error:#}").contains("budget"));

        let normal_budget = 699_048;
        let normal_maps = camera_normal_maps(&ground, &composite.chunks, normal_budget)?;
        assert_eq!(normal_maps.origins, light_maps.origins);
        assert_eq!(normal_maps.colors.len(), 2);
        let normal_instances = [0x0000_0001_0400_0400, 0x0000_0001_0300_0400];
        for (mips, instance) in normal_maps.colors.iter().zip(normal_instances) {
            let source = super::super::resource(
                &package,
                Tgi {
                    type_id: types::DDS,
                    group: 1,
                    instance,
                },
            )?;
            let image = texture::parse(&source)?;
            assert_eq!(image.format(), texture::Format::Bc3);
            assert_eq!(mips.len(), 9);
            for (level, mip) in mips.iter().enumerate() {
                let side = CHUNK >> level;
                assert_eq!(mip.size, [side; 2]);
                assert_eq!(mip.row_pitch, side * 4);
                assert_eq!(mip.data, image.to_rgba8(level)?);
            }
        }
        let error = camera_normal_maps(&ground, &composite.chunks, normal_budget - 1)
            .err()
            .context("normal maps exceeded their budget")?;
        assert!(format!("{error:#}").contains("budget"));

        let size = [160, 240];
        let output = baked_color(&ground, descriptor.dimensions, size)?;
        assert_eq!(output.size, size);
        assert_eq!(output.data.len(), (size[0] * size[1] * 4) as usize);
        let (pixels, _) = output.data.as_chunks::<4>();
        assert!(pixels.iter().all(|pixel| pixel[3] == 255));
        assert!(pixels
            .iter()
            .any(|pixel| pixel[1] > pixel[0] && pixel[0] > pixel[2]));
        assert!(pixels.iter().any(|pixel| pixel != &pixels[0]));
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed base world"]
    fn installed_close_color_uses_the_original_packed_blends() -> Result<()> {
        let game = PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?,
        );
        let world = game.join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let package = Package::open(&world)?;
        let descriptor = super::super::resource(
            &package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: 0x6c11_001b_a64b_daf0,
            },
        )?;
        let description = lot::parse_description(&descriptor)?;
        let ground = read(&package, &description, &world)?;
        let packages = game.join("GameData/Shared/Packages");
        let vfs = Vfs::new(vec![
            Source::new(packages.join("FullBuild2.package"), 0),
            Source::new(packages.join("DeltaBuild0.package"), 1),
        ])?;
        let table_bytes = super::super::resource(&package, key(world_ground::TEXTURES))?;
        let (table, records) = world_ground::parse_chunk_table(&table_bytes)?;
        assert_eq!(table.size, [2048; 2]);
        assert_eq!(records.len(), 64);
        let raw_bytes = super::super::resource(&package, key(types::WORLD_TERRAIN_PAINT))?;
        let blend = world_ground::parse_blend_map(&raw_bytes)?;
        for z_chunk in [3, 4] {
            let origin = [1024, z_chunk * CHUNK];
            let chunk = records
                .iter()
                .find(|chunk| chunk.origin == origin)
                .context("missing target terrain chunk")?;
            assert_eq!(chunk.size, [CHUNK, CHUNK]);
            assert_eq!(chunk.layers, [0, 1, 2, 3, 9, 11]);
            for (plane, ordinals) in chunk.layers.chunks(4).enumerate() {
                let mask = read_mask(&package, 4, z_chunk, plane, ordinals.len())?;
                for z in 0..CHUNK {
                    for x in 0..CHUNK {
                        let start = z as usize * mask.pitch + x as usize * mask.channels;
                        for (channel, &ordinal) in ordinals.iter().enumerate() {
                            let sample = blend
                                .sample(usize::from(ordinal), [origin[0] + x, origin[1] + z])
                                .context("missing source weight")?;
                            assert_eq!(
                                mask.data[start + channel],
                                (128 + u16::from(sample) * 5 / 8) as u8
                            );
                        }
                    }
                }
            }
        }
        let mask = read_mask(&package, 4, 3, 0, 4)?;
        let cell = UVec2::new(1114, 1023) - UVec2::from_array(ground.mask_origin);
        let raw = ground
            .layers
            .iter()
            .find(|layer| layer.ordinal == 1)
            .context("missing grass layer")?
            .coverage[(cell.y * ground.mask_size[0] + cell.x) as usize];
        let packed = (128 + u16::from(raw) * 5 / 8) as u8;
        let expected = (f32::from(packed as i8) / 127.).max(-1.);
        assert!((mask.sample(Vec2::new(90.5, 255.5), 1) - expected).abs() < 0.001);

        let size = [160, 240];
        let paint = camera_paint(&vfs, &ground, 40 * 1024 * 1024)?;
        assert_eq!(paint.chunks.len(), 2);
        assert_eq!(paint.colors.len(), 6);
        assert_eq!(paint.origin, ground.lot_origin);
        assert_eq!(paint.axes, ground.lot_axes);
        for mips in &paint.colors {
            assert_eq!(mips.len(), 11);
            assert_eq!(mips[0].size, [1024; 2]);
            assert_eq!(mips[10].size, [1; 2]);
        }
        for (chunk, z) in paint.chunks.iter().zip([3, 4]) {
            assert_eq!(chunk.origin, [1024, z * CHUNK]);
            assert_eq!(chunk.layers, [0, 1, 2, 3, 4, 5]);
            assert_eq!(chunk.masks.len(), 2);
            assert_eq!(chunk.masks[0].len(), PACKED_MASK_BYTES);
            assert_eq!(chunk.masks[1].len(), PACKED_MASK_BYTES);
            let native = read_mask(&package, 4, z, 1, 2)?;
            for (packed, native) in chunk.masks[1]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(native.data.as_chunks::<2>().0)
            {
                assert_eq!(packed, &[native[0], native[1], 128, 128]);
            }
        }
        assert!(camera_paint(&vfs, &ground, 4 * PACKED_MASK_BYTES - 1).is_err());

        let close = close_color(&vfs, &ground, description.dimensions, size)?;
        let baked = baked_color(&ground, description.dimensions, size)?;
        assert_eq!(close.size, size);
        let (pixels, _) = close.data.as_chunks::<4>();
        assert!(pixels.iter().all(|pixel| pixel[3] == 255));
        assert!(pixels
            .iter()
            .any(|pixel| pixel[1] > pixel[0] && pixel[0] > pixel[2]));
        assert_ne!(close.data, baked.data);
        let mut wrong_world = ground;
        wrong_world.world = world.with_file_name("Unselected World.world");
        assert!(close_color(&vfs, &wrong_world, description.dimensions, size).is_err());
        assert!(baked_color(&wrong_world, description.dimensions, size).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with World Adventures"]
    fn installed_france_keeps_its_ground_sharp_without_an_absent_texture() -> Result<()> {
        let game = PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?,
        );
        let world = game.join("EP1/GameData/Shared/NonPackaged/Worlds/France.world");
        let package = Package::open(&world)?;
        let descriptor =
            super::super::resource(&package, "D063545B:00000000:B128002B8A0AC650".parse()?)?;
        let description = lot::parse_description(&descriptor)?;
        let mut ground = read(&package, &description, &world)?;
        let base = game.join("GameData/Shared/Packages");
        let vfs = Vfs::new(vec![
            Source::new(base.join("FullBuild0.package"), 0),
            Source::new(base.join("FullBuild2.package"), 1),
            Source::new(base.join("DeltaBuild0.package"), 2),
            Source::new(
                game.join("EP1/GameData/Shared/Packages/FullBuildep1.package"),
                3,
            ),
        ])?;
        let size = [64; 2];
        let close = close_color(&vfs, &ground, description.dimensions, size)?;
        let baked = baked_color(&ground, description.dimensions, size)?;
        assert_ne!(close.data, baked.data);

        // The texture of ordinal 6 is in no installed package.
        ground.mask_origin = [1024, 768];
        ground.mask_size = [CHUNK; 2];
        let paint = camera_paint(&vfs, &ground, 128 << 20)?;
        let [chunk] = paint.chunks.as_slice() else {
            anyhow::bail!("expected one chunk");
        };
        assert_eq!(chunk.layers.len(), 8);
        assert_eq!(chunk.layers[4], chunk.layers[0]);
        assert_eq!(paint.colors.len(), 7);
        for (plane, mask) in chunk.masks.iter().enumerate() {
            let native = read_mask(&package, 4, 3, plane, 4)?.into_rgba(4);
            for (mask, native) in mask
                .as_chunks::<4>()
                .0
                .iter()
                .zip(native.as_chunks::<4>().0)
            {
                let mut expected = *native;
                if plane == 1 {
                    expected[0] = 128;
                }
                assert_eq!(*mask, expected);
            }
        }
        Ok(())
    }
}
