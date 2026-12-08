//! Installed world paint sampled on its native metre grid around a lot.

use anyhow::{ensure, Context, Result};
use glam::{UVec2, Vec2, Vec3};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, lot::world_ground, types};
use oh_render::preview::{PixelLayout, PreparedTexture};
use oh_vfs::Vfs;

use crate::viewer_data::{read_texture, TextureOptions};

const CHUNK: u32 = 256;

/// World paint and the lot frame needed to place its native masks.
pub struct WorldGround {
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

/// One diffuse texture and coverage plane from a world's terrain paint.
pub struct GroundLayer {
    /// Layer ordinal in the world texture table.
    pub ordinal: usize,
    pub texture: Tgi,
    /// Coverage with world X varying fastest.
    pub coverage: Vec<u8>,
}

pub(super) fn read(package: &Package, lot: &lot::Description<'_>) -> Result<WorldGround> {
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

/// Projects the world's installed distant diffuse map into the lot's local UV frame.
pub fn baked_color(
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
    let start = UVec2::from_array(ground.mask_origin);
    let size = UVec2::from_array(ground.mask_size);
    let end = start + size;
    let first_chunk = start / CHUNK;
    let last_chunk = (end - UVec2::ONE) / CHUNK;
    let linear: [f32; 256] = std::array::from_fn(|i| {
        let s = i as f32 / 255.;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    });
    let mut colors = vec![Vec3::ZERO; (size.x * size.y) as usize];
    for chunk_z in first_chunk.y..=last_chunk.y {
        for chunk_x in first_chunk.x..=last_chunk.x {
            let key = baked_color_key(chunk_x, chunk_z);
            let tile = read_texture(
                vfs,
                key,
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
    Tgi {
        type_id: types::DDS,
        group: 1,
        instance: 0x0002_0000_0000_0000 | (u64::from(chunk_z) << 24) | (u64::from(chunk_x) << 8),
    }
}

fn linear_to_srgb(linear: f32) -> u8 {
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
        let ground = read(&package, &descriptor)?;
        assert_eq!(
            ground
                .layers
                .iter()
                .map(|layer| layer.ordinal)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        assert!(ground.mask_origin[1] < 1024 && ground.mask_origin[1] + ground.mask_size[1] > 1024);

        let vfs = Vfs::new(vec![Source::new(path, 0)])?;
        let size = [160, 240];
        let output = baked_color(&vfs, &ground, descriptor.dimensions, size)?;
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
}
