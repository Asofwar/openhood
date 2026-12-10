use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, Roof},
    objd, types,
};
use oh_vfs::Vfs;
use oh_world::lot_detail::Status;

use super::roof_grid::RoofSurfaceGrid;

/// Saved roof pieces indexed by their building level. The native roof AO
/// pass queries exactly one level, even when a neighbouring roof overhangs it.
pub(in crate::lot_data) struct RoofAo {
    levels: BTreeMap<i32, Vec<u32>>,
    maps: BTreeMap<i32, RoofMap>,
}

/// R8 visibility texture and its half-metre lot-local projection.
pub(in crate::lot_data) struct RoofMap {
    pub side: u32,
    pub texels: Vec<u8>,
    uploaded: bool,
}

struct Tuning {
    sample_radius: isize,
    sample_step: usize,
    blur_radius: isize,
    blur_step: usize,
    max_ao: f32,
    neighborhood: f32,
    height: f32,
}

impl Tuning {
    fn read(vfs: &Vfs) -> Result<Self> {
        // TS3W resolves AO.ini as the lower-case resource name "ao".
        let key = Tgi {
            type_id: 0x1f88_6ead,
            group: 0,
            instance: 0x0832_6707_b4eb_37b5,
        };
        let Some(entry) = vfs.get(&key) else {
            // Constructor values retained when the optional INI cannot be opened.
            return Ok(Self {
                sample_radius: 5,
                sample_step: 4,
                blur_radius: 4,
                blur_step: 1,
                max_ao: 100.,
                neighborhood: 800.,
                height: 100.,
            });
        };
        let bytes = vfs.read(&entry)?;
        let text = std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}');
        let mut section = false;
        let mut params = BTreeMap::new();
        for line in text.lines() {
            let line = line.split(';').next().unwrap_or_default().trim();
            if line.starts_with('[') {
                section = line.eq_ignore_ascii_case("[RoofParams]");
            } else if section {
                if let Some((name, value)) = line.split_once('=') {
                    params.insert(name.trim().to_ascii_lowercase(), value.trim());
                }
            }
        }
        let number = |name: &str| -> Result<f32> {
            let value: f32 = params
                .get(&name.to_ascii_lowercase())
                .with_context(|| format!("missing RoofParams/{name}"))?
                .parse()?;
            ensure!(
                value.is_finite() && value >= 0.,
                "invalid RoofParams/{name}"
            );
            Ok(value)
        };
        let radius = |name| -> Result<isize> {
            let meters = number(name)?;
            // Two texels per metre; convert to an odd kernel width.
            ensure!(
                (1. ..=128.).contains(&meters),
                "unsupported RoofParams/{name}"
            );
            Ok(((meters * 2.) as isize) / 2)
        };
        let stride = |name| -> Result<usize> {
            let value = number(name)?;
            ensure!(
                value.fract() == 0. && (1. ..=256.).contains(&value),
                "invalid RoofParams/{name}"
            );
            Ok(value as usize)
        };
        Ok(Self {
            sample_radius: radius("SampleFilterWidthMeters")?,
            sample_step: stride("SampleFilterSkip")?,
            blur_radius: radius("BlurFilterWidthMeters")?,
            blur_step: stride("BlurFilterSkip")?,
            max_ao: number("MaxAO")?,
            neighborhood: number("NeighborhoodAOMultiplier")?,
            height: number("HeightAOMultiplier")?,
        })
    }
}

impl RoofAo {
    pub(in crate::lot_data) fn from_definition(roof: &Roof) -> Result<Self> {
        let mut levels = BTreeMap::<_, Vec<_>>::new();
        let mut unique = BTreeSet::new();
        for piece in &roof.pieces {
            let [start, end] = piece.floors;
            ensure!(start == end, "roof {} crosses building levels", piece.id);
            ensure!(unique.insert(piece.id), "duplicate roof ID {}", piece.id);
            levels.entry(start).or_default().push(piece.id);
        }
        Ok(Self {
            levels,
            maps: BTreeMap::new(),
        })
    }

    pub(in crate::lot_data) fn first_pass(&self, level: i32) -> Status {
        // TS3W 1.67 0x68A400: an empty per-level roof list skips sampling
        // and blur altogether. With roofs present the same completion point
        // is reached only after uploading their filtered occlusion texture.
        if let Some(map) = self.maps.get(&level) {
            if map.uploaded {
                Status::Complete
            } else {
                Status::Pending
            }
        } else if self.levels.contains_key(&level) {
            Status::Unknown
        } else {
            Status::Complete
        }
    }

    pub(in crate::lot_data) fn maps(&self) -> impl Iterator<Item = (i32, &RoofMap)> {
        self.maps.iter().map(|(&level, map)| (level, map))
    }

    pub(in crate::lot_data) fn mark_uploaded(&mut self, level: i32) {
        if let Some(map) = self.maps.get_mut(&level) {
            map.uploaded = true;
        }
    }

    pub(in crate::lot_data) fn read(package: &Package, ldes: Tgi, vfs: &Vfs) -> Result<Self> {
        let resource = |kind| super::resource(package, lot::companion_key(ldes, kind));
        let bytes = resource(types::LOT_ROOF)?;
        let roof = lot::parse_roof(&bytes)?;
        let mut result = Self::from_definition(&roof)?;
        if roof.pieces.is_empty() {
            return Ok(result);
        }
        let bytes = resource(types::LOT_KEYS)?;
        let keys = lot::parse_key_table(&bytes)?.keys;
        let desc_bytes = resource(types::LDES)?;
        let desc = lot::parse_description(&desc_bytes)?;
        let height_bytes = super::resource(
            package,
            Tgi {
                type_id: types::LOT_GRID,
                group: 0x0093_d6d4,
                instance: ldes.instance,
            },
        )?;
        let heights = lot::parse_height_grid(&height_bytes)?;
        let size = desc.dimensions;
        ensure!(
            size.iter().all(|&n| n > 0 && n <= 64),
            "unsupported roof AO lot dimensions"
        );
        ensure!(
            heights.size == size.map(|n| n + 1),
            "roof AO elevation grid dimensions"
        );
        let mut catalog = BTreeMap::new();
        let tuning = Tuning::read(vfs)?;
        for piece in &roof.pieces {
            if let std::collections::btree_map::Entry::Vacant(slot) = catalog.entry(piece.shape_ref)
            {
                let key = keys
                    .get(&piece.shape_ref)
                    .context("missing roof style ordinal")?;
                ensure!(key.type_id == types::ROOF_STYLE, "invalid roof style {key}");
                let source = vfs
                    .get(key)
                    .with_context(|| format!("missing roof style {key}"))?;
                slot.insert(objd::parse_roof_style(&vfs.read(&source)?)?);
            }
        }
        for &level in result.levels.keys() {
            let layer = level
                .checked_sub(desc.level_range[0])
                .and_then(|delta| u32::try_from(delta).ok())
                .filter(|layer| *layer < heights.levels)
                .context("roof level outside elevation grid")?;
            let mut sampling = RoofHeights::new(size);
            let mut supported = true;
            for p in roof.pieces.iter().filter(|p| p.floors[0] == level) {
                let style = &catalog[&p.shape_ref];
                if style.flags != 0 || !matches!(style.kind, 1 | 5 | 6) {
                    supported = false;
                    break;
                }
                let at = p.start.map(|v| v.floor() as u32);
                let base = heights
                    .sample(layer, at[0], at[1])
                    .context("roof elevation")?;
                if !sampling.sample_piece(p, style.kind, base)? {
                    supported = false;
                    break;
                }
            }
            if supported {
                if let Some(map) = sampling.solve(&tuning) {
                    result.maps.insert(level, map);
                }
            }
        }
        Ok(result)
    }
}

struct RoofHeights {
    size: [usize; 2],
    side: usize,
    values: Vec<f32>,
    range: [f32; 2],
}

const EMPTY: f32 = -1000.0;

impl RoofHeights {
    fn new(lot: [u32; 2]) -> Self {
        let size = lot.map(|n| n as usize * 2);
        let side = size[0].max(size[1]).next_power_of_two();
        Self {
            size,
            side,
            values: vec![EMPTY; side * side],
            range: [f32::INFINITY, EMPTY],
        }
    }

    /// Builds the roof height field at the native half-cell centres. Overlapping
    /// roofs retain the highest surface, independent of piece order.
    fn sample_piece(&mut self, p: &lot::RoofPiece, kind: u32, base: f32) -> Result<bool> {
        let lot = self.size.map(|v| (v / 2) as u32);
        let Some(grid) = RoofSurfaceGrid::new(lot, p, kind, base)? else {
            return Ok(false);
        };
        let lo = grid.min;
        let hi = grid.max;
        for z in lo[1]..hi[1] {
            for x in lo[0]..hi[0] {
                let [u, v] = [x - lo[0], z - lo[1]];
                let [[ax, az], _, [bx, bz]] = grid.cell_triangles(u, v)[0];
                let value = (grid.vertex(ax, az)[1] + grid.vertex(bx, bz)[1]) * 0.5;
                let cell = &mut self.values[z * self.side + x];
                *cell = cell.max(value);
                self.range[0] = self.range[0].min(value);
                self.range[1] = self.range[1].max(value);
            }
        }
        Ok(true)
    }

    fn solve(&self, tuning: &Tuning) -> Option<RoofMap> {
        let [low, high] = self.range;
        if !low.is_finite() || high <= low {
            return None;
        }
        let mut samples = kernel(tuning.sample_radius, tuning.sample_step);
        // The height pass walks columns; the blur walks rows.
        for (x, z, _) in &mut samples {
            std::mem::swap(x, z);
        }
        let blur = kernel(tuning.blur_radius, tuning.blur_step);
        let mut raw = vec![0; self.values.len()];
        let mut texels = vec![255; self.values.len()];
        let inverse_range = (high - low).recip();
        for z in 0..self.size[1] {
            for x in 0..self.size[0] {
                let index = z * self.side + x;
                let center = self.values[index];
                if center == EMPTY {
                    raw[index] = 255;
                    continue;
                }
                let mut weighted = [0.; 3];
                let mut total = 0.;
                self.neighbours(x, z, &samples, |j, nx, nz, w| {
                    let value = self.values[j];
                    if center - value < 1.5 {
                        weighted[0] += nx as f32 * w;
                        weighted[1] += nz as f32 * w;
                        weighted[2] += value * w;
                        total += w;
                    }
                });
                if total > 0. {
                    weighted = weighted.map(|n| n / total);
                }
                let cx = (weighted[0] + 0.5).floor() as usize;
                let cz = (weighted[1] + 0.5).floor() as usize;
                let reference = self.values[cz * self.side + cx];
                let local_ao =
                    ((weighted[2] - reference) * tuning.neighborhood).clamp(0., tuning.max_ao);
                let height_ao = (1. - (center - low) * inverse_range) * tuning.height;
                raw[index] = (255. - (height_ao + local_ao)).max(0.) as u8;
            }
        }
        for z in 0..self.size[1] {
            for x in 0..self.size[0] {
                let index = z * self.side + x;
                let center = self.values[index];
                let mut weighted = 0.255;
                let mut total = 0.001;
                self.neighbours(x, z, &blur, |j, _, _, weight| {
                    let other = self.values[j];
                    if other > EMPTY && (center <= EMPTY || (other - center).abs() < 1.5) {
                        weighted += f32::from(raw[j]) * weight;
                        total += weight;
                    }
                });
                texels[index] = (weighted / total).min(255.) as u8;
            }
        }
        Some(RoofMap {
            side: self.side as u32,
            texels,
            uploaded: false,
        })
    }

    fn neighbours(
        &self,
        x: usize,
        z: usize,
        weights: &[(isize, isize, f32)],
        mut visit: impl FnMut(usize, usize, usize, f32),
    ) {
        for &(dx, dz, weight) in weights {
            if let (Some(nx), Some(nz)) = (x.checked_add_signed(dx), z.checked_add_signed(dz)) {
                if nx < self.size[0] && nz < self.size[1] {
                    visit(nz * self.side + nx, nx, nz, weight);
                }
            }
        }
    }
}

fn kernel(radius: isize, stride: usize) -> Vec<(isize, isize, f32)> {
    let sigma = radius as f32 / 3.;
    let variance = sigma * sigma;
    let mut samples = Vec::new();
    for z in (-radius..=radius).step_by(stride) {
        for x in (-radius..=radius).step_by(stride) {
            let d = (x * x + z * z) as f32;
            let weight = (-d / (2. * variance)).exp() / (std::f32::consts::TAU * variance);
            samples.push((x, z, weight));
        }
    }
    samples
}

#[cfg(test)]
mod tests {
    use anyhow::Context;
    use oh_dbpf::{Package, Tgi};
    use oh_formats::{lot, types};
    use std::path::PathBuf;

    use super::*;

    #[test]
    #[ignore = "requires the Aurora Skies P01 saved world"]
    fn roof_ao_first_pass_distinguishes_roofless_aurora_levels() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("save NHD")?;
        let package = Package::open(PathBuf::from(path))?;
        let key = Tgi {
            type_id: types::LOT_ROOF,
            group: 0,
            instance: 0xae66_0050_4969_0af0,
        };
        let bytes = super::super::resource(&package, key)?;
        let roof = lot::parse_roof(&bytes)?;
        let ao = RoofAo::from_definition(&roof)?;
        assert_eq!(ao.levels.len(), 3);
        assert_eq!(ao.levels[&1].len(), 3);
        assert_eq!(ao.levels[&2].len(), 10);
        assert_eq!(ao.levels[&3].len(), 4);
        assert_eq!(ao.first_pass(0), Status::Complete);
        for level in [1, 2, 3] {
            assert_eq!(ao.first_pass(level), Status::Unknown);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed base game and Aurora Skies P01 save"]
    fn solves_aurora_roof_maps_before_publication() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("save NHD")?;
        let game = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("game directory")?);
        let package = Package::open(PathBuf::from(path))?;
        let packages = game.join("GameData/Shared/Packages");
        let temp = tempfile::tempdir()?;
        let sources = vec![
            oh_vfs::Source::new(packages.join("FullBuild0.package"), 0),
            oh_vfs::Source::new(packages.join("DeltaBuild0.package"), 1),
        ];
        let vfs = Vfs::with_cache(sources, &temp.path().join("roof.idx"))?;
        let mut ao = RoofAo::read(
            &package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: 0xae66_0050_4969_0af0,
            },
            &vfs,
        )?;
        assert_eq!(
            ao.maps().map(|(level, _)| level).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(ao.first_pass(0), Status::Complete);
        for level in 1..=3 {
            let map = &ao.maps[&level];
            assert_eq!(map.side, 128);
            assert_eq!(map.texels.len(), 128 * 128);
            // The native blur's background terms (0.255f / 0.001f)
            // truncate to 254 even where no surface contributes.
            assert_eq!(map.texels[0], 254);
            assert!(map.texels.iter().any(|v| *v < 155));
            assert_eq!(ao.first_pass(level), Status::Pending);
            ao.mark_uploaded(level);
            assert_eq!(ao.first_pass(level), Status::Complete);
        }
        Ok(())
    }

    #[test]
    #[ignore = "compares the construction data with the original Aurora Skies saved distance mesh"]
    fn all_seventeen_roof_grids_match_saved_surface_triangles() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("save NHD")?;
        let package = Package::open(PathBuf::from(path))?;
        let ldes = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 0xae66_0050_4969_0af0,
        };
        let get = |kind, group| {
            super::super::resource(
                &package,
                Tgi {
                    type_id: kind,
                    group,
                    ..ldes
                },
            )
        };
        let desc_bytes = get(types::LDES, 0)?;
        let desc = lot::parse_description(&desc_bytes)?;
        let height_bytes = get(types::LOT_GRID, 0x0093_d6d4)?;
        let heights = lot::parse_height_grid(&height_bytes)?;
        let roof = lot::parse_roof(&get(types::LOT_ROOF, 0)?)?;
        let model_bytes = get(types::MODL, 0x00b0_c507)?;
        let model = oh_formats::rcol::parse(&model_bytes)?;
        let mesh = model.decode_lod(&model.lods()?[0], |key| {
            super::super::resource(&package, key).ok()
        })?;
        assert_eq!(roof.pieces.len(), 17);
        for piece in &roof.pieces {
            let kind = match piece.shape_ref {
                938 => 5,
                939 => 1,
                940 => 6,
                ordinal => anyhow::bail!("unexpected roof style ordinal {ordinal}"),
            };
            let layer = u32::try_from(piece.floors[0] - desc.level_range[0])?;
            let base = heights
                .sample(layer, piece.start[0] as u32, piece.start[1] as u32)
                .context("missing elevation")?;
            let grid = RoofSurfaceGrid::new(desc.dimensions, piece, kind, base)?
                .context("missing grid")?;
            let on_surface = |[x, y, z]: [f32; 3]| {
                let u = 2. * x - grid.min[0] as f32;
                let v = 2. * z - grid.min[1] as f32;
                u >= 0.
                    && v >= 0.
                    && u <= (grid.max[0] - grid.min[0]) as f32
                    && v <= (grid.max[1] - grid.min[1]) as f32
                    && u.fract().abs() < 0.001
                    && v.fract().abs() < 0.001
                    && (y - grid.vertex(u as usize, v as usize)[1]).abs() < 0.001
            };
            let count = mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .filter(|tri| {
                    let points = tri.map(|i| mesh.positions[i as usize]);
                    let rise = (points[1][1] - points[0][1])
                        .abs()
                        .max((points[2][1] - points[0][1]).abs());
                    rise > 0.01 && points.into_iter().all(on_surface)
                })
                .count();
            assert!(
                count >= 6,
                "roof {} matches only {count} original triangles",
                piece.id
            );
        }
        Ok(())
    }
}
