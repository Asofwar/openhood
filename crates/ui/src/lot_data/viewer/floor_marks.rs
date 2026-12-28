//! Per-level burn masks and floor triangles in the active lot.
use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::types;
use oh_render::preview::{
    wgpu, BurntFloor, BurntMaterial, BurntVertex, PreviewRenderer, SceneRenderer,
};
use oh_vfs::Vfs;

use super::{
    interior_lightmaps::{self, LightmapRooms, LightmapSource, LightmapSurface},
    OpenLot,
};

/// One supported tile in the sampling region. A border tile can have zero
/// strength and still receive coverage from its neighbours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloorTile {
    pub cell: [u8; 2],
    pub level: i32,
    pub strength: u8,
    pub raised: u8,
    pub diagonal_wall: bool,
    pub heights: [f32; 4],
}

#[derive(Default)]
pub(super) struct FloorMarks {
    material: Option<BurntMaterial>,
    last: Vec<FloorTile>,
    levels: BTreeMap<u32, Level>,
}

struct Level {
    shape: Vec<FloorTile>,
    raw: Box<[u8; 4096]>,
    mask_dirty: bool,
    generation: Option<u64>,
    draw: Option<BurntFloor>,
}

impl OpenLot {
    /// Replace the entire live snapshot. The tile heights are for the same
    /// signed level and active package as the updated terrain, even over a basement.
    pub fn refresh_floor_marks(&mut self, tiles: Vec<FloorTile>) -> Result<()> {
        if self.floor_marks.last == tiles {
            return Ok(());
        }
        let mut levels = BTreeMap::<u32, Vec<FloorTile>>::new();
        for &tile in &tiles {
            ensure!(
                tile.cell.iter().all(|&v| v < 64)
                    && tile.raised <= 15
                    && tile.heights.iter().all(|h| h.is_finite()),
                "invalid burnt floor tile"
            );
            if let Some(level) = self.level_id(tile.level) {
                levels.entry(level).or_default().push(tile);
            }
        }
        self.floor_marks
            .levels
            .retain(|level, _| levels.contains_key(level));
        for (id, mut shape) in levels {
            let mut raw = Box::new([0; 4096]);
            for tile in &mut shape {
                let [x, z] = tile.cell.map(usize::from);
                raw[z * 64 + x] = std::mem::take(&mut tile.strength);
            }
            let level = self.floor_marks.levels.entry(id).or_insert_with(|| Level {
                shape: Vec::new(),
                raw: Box::new([0; 4096]),
                mask_dirty: false,
                generation: None,
                draw: None,
            });
            if level.shape != shape {
                level.shape = shape;
                level.draw = None;
            }
            level.mask_dirty |= level.raw != raw;
            level.raw = raw;
        }
        self.floor_marks.last = tiles;
        if self.floor_marks.levels.is_empty() {
            self.floor_marks.material = None;
        }
        Ok(())
    }
}

type Gpu<'a> = (&'a wgpu::Device, &'a wgpu::Queue);

impl FloorMarks {
    pub(super) fn draws(
        &mut self,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        vfs: &Vfs,
        (rooms, source): (&LightmapRooms, Option<&dyn LightmapSource>),
        selected: Option<&[u32]>,
    ) -> Result<Vec<&BurntFloor>> {
        let mut draws = Vec::new();
        for (&id, level) in &mut self.levels {
            if selected.is_some_and(|levels| !levels.contains(&id)) {
                continue;
            }
            let material = match &self.material {
                Some(material) => material,
                None => self.material.insert(load(gpu, vfs)?),
            };
            let source = source.unwrap_or(&interior_lightmaps::AmbientOnly);
            let generation = source.generation(id);
            if level.draw.is_none() || generation != level.generation {
                let (vertices, interior) = triangles(&level.shape, id, rooms, source);
                level.generation = generation;
                if vertices.is_empty() {
                    level.draw = None;
                    continue;
                }
                let lightmap = if interior {
                    let atlas = source
                        .atlas(id, LightmapSurface::Floors)
                        .context("floor light map unavailable")?;
                    Some(preview.upload_lightmap(
                        gpu.0,
                        gpu.1,
                        atlas.size,
                        &interior_lightmaps::rgba_texels(atlas)?,
                    )?)
                } else {
                    None
                };
                level.draw =
                    Some(renderer.burnt_floor(gpu.0, material, &vertices, lightmap.as_ref())?);
                level.mask_dirty = true;
            }
            if let Some(draw) = &level.draw {
                if level.mask_dirty {
                    draw.write_mask(gpu.1, &smooth(&level.raw));
                    level.mask_dirty = false;
                }
                draws.push(draw);
            }
        }
        Ok(draws)
    }
}

fn load(gpu: Gpu<'_>, vfs: &Vfs) -> Result<BurntMaterial> {
    let dds = |instance| {
        let key = Tgi {
            type_id: types::DDS,
            group: 0,
            instance,
        };
        let resource = vfs
            .get(&key)
            .with_context(|| format!("missing burnt floor DDS {key}"))?;
        vfs.read(&resource)
    };
    // objects_burnt and BurnedFloorNoise, with the player's package precedence.
    BurntMaterial::from_dds(
        gpu,
        &dds(0xa4d8_0fb4_5ae9_066b)?,
        &dds(0x4f31_2048_b510_2acd)?,
    )
}

fn smooth(raw: &[u8; 4096]) -> [u8; 4096] {
    std::array::from_fn(|i| {
        let x = i % 64;
        let z = i / 64;
        let mut sum = 0u16;
        let mut count = 0;
        for row in z..=(z + 1).min(63) {
            for col in x..=(x + 1).min(63) {
                sum += u16::from(raw[row * 64 + col]);
                count += 1;
            }
        }
        raw[i].max((sum / count) as u8)
    })
}

fn triangles(
    shape: &[FloorTile],
    level: u32,
    rooms: &LightmapRooms,
    source: &dyn LightmapSource,
) -> (Vec<BurntVertex>, bool) {
    let mut out = Vec::new();
    let atlas = source.atlas(level, LightmapSurface::Floors);
    let mut interior = false;
    for tile in shape.iter().filter(|tile| !tile.diagonal_wall) {
        let [x, z] = tile.cell.map(f32::from);
        let mut room = [0.; 4];
        let mut scale = [0.; 2];
        if let Some(id) = rooms.floor(level, [x, z]) {
            let Some(atlas) = atlas else { continue };
            let t = source.texels_per_cell(level, LightmapSurface::Floors) as f32;
            scale = atlas.size.map(|size| t / size as f32);
            let [r, g, b] = source
                .room_ambient(level, id)
                .unwrap_or(interior_lightmaps::DEFAULT_AMBIENT);
            room = [r, g, b, 1.];
            interior = true;
        }
        let [nw, sw, se, ne] = tile.heights;
        let main = nw + se > sw + ne;
        let center = if main { nw + se } else { sw + ne } * 0.5;
        let points = [
            [x, nw, z],
            [x, sw, z + 1.],
            [x + 1., se, z + 1.],
            [x + 1., ne, z],
            [x + 0.5, center, z + 0.5],
        ];
        let mut face = |indices: [usize; 3], raised: bool| {
            let lift = if raised { 0.1875 } else { 0. };
            out.extend(indices.map(|i| {
                let [x, y, z] = points[i];
                BurntVertex {
                    position: [x, y + 0.01 + lift, z],
                    light_uv: [x * scale[0], z * scale[1]],
                    room,
                }
            }));
        };
        if matches!(tile.raised, 0 | 15) {
            let start = usize::from(!main);
            face([start, start + 1, start + 2], tile.raised == 15);
            face([start, start + 2, (start + 3) % 4], tile.raised == 15);
        } else {
            for (i, [a, b]) in [[3, 0], [2, 3], [1, 2], [0, 1]].into_iter().enumerate() {
                face([a, b, 4], tile.raised & (1 << i) != 0);
            }
        }
    }
    (out, interior)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires base-game packages and a local wgpu adapter"]
    fn installed_floor_marks_upload_both_dds_chains() -> Result<()> {
        let packages = std::path::PathBuf::from(std::env::var("OPENHOOD_GAME_DIR")?)
            .join("GameData/Shared/Packages");
        let dir = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(
            ["FullBuild0.package", "FullBuild2.package"]
                .map(|name| oh_vfs::Source::new(packages.join(name), 0))
                .to_vec(),
            &dir.path().join("base.idx"),
        )?;
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let _material = load((&device, &queue), &vfs)?;
        queue.submit([]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        assert_eq!(pollster::block_on(scope.pop()).map(|e| e.to_string()), None);
        Ok(())
    }

    #[test]
    fn mask_preserves_peaks_and_reduces_the_sample_count_at_the_far_edges() {
        let mut raw = [0; 4096];
        raw[2 * 64 + 3] = 255;
        raw[63 * 64 + 63] = 220;
        let mask = smooth(&raw);
        assert_eq!(mask[2 * 64 + 3], 255);
        assert_eq!(mask[64 + 2], 63);
        assert_eq!(mask[64 + 3], 63);
        assert_eq!(mask[2 * 64 + 2], 63);
        assert_eq!(mask[3 * 64 + 3], 0);
        assert_eq!(mask[62 * 64 + 62], 55);
        assert_eq!(mask[63 * 64 + 62], 110);
        assert_eq!(mask[62 * 64 + 63], 110);
        assert_eq!(mask[4095], 220);
    }

    #[test]
    fn floor_follows_the_high_diagonal_and_lifts_only_raised_sectors() {
        let tile = FloorTile {
            cell: [7, 3],
            level: 0,
            strength: 255,
            raised: 0,
            diagonal_wall: false,
            heights: [0., 1., 0., 2.],
        };
        let mesh = |tile| {
            triangles(
                &[tile],
                2,
                &LightmapRooms::default(),
                &interior_lightmaps::AmbientOnly,
            )
            .0
        };
        let whole = mesh(tile);
        assert_eq!(whole.len(), 6);
        assert_eq!(whole[0].position, [7., 1.01, 4.]);
        assert_eq!(whole[2].position, [8., 2.01, 3.]);
        let sectors = mesh(FloorTile { raised: 1, ..tile });
        assert_eq!(sectors.len(), 12);
        assert_eq!(sectors[2].position[1], 1.51 + 0.1875);
        assert_eq!(sectors[5].position[1], 1.51);
        assert!(mesh(FloorTile {
            diagonal_wall: true,
            ..tile
        })
        .is_empty());
    }
}
