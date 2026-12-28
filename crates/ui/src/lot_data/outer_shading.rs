//! Shading maps of the roofs and the outer walls of an open lot, and where the
//! surfaces of the building find their texels in them.

use std::collections::BTreeMap;

use glam::Vec2;
use oh_vfs::Vfs;
use oh_world::lot_lighting_job::LotLightingJob;
use oh_world::lot_roof::{Piece, Profiles};
use oh_world::lot_shading::{
    roof_shades, OuterWalls, RoofShade, ShadingRules, WallShade, WallShadeBlock,
};

use super::interior_lightmaps::LightmapSource;

/// How far a face of a wall may lie from the line its texels were made for, in
/// cells: half a thick wall and the offset of that line.
const REACH: f32 = 0.5;

/// The shading maps of one building.
#[derive(Debug, Default)]
pub(super) struct OuterShading {
    rules: ShadingRules,
    lowest_level: i32,
    /// Size of the lot in cells.
    size: [u32; 2],
    outer: OuterWalls,
    roofs: BTreeMap<i32, RoofShade>,
    walls: BTreeMap<i32, WallShade>,
}

/// The roofs that shade a building, as they are now.
pub(super) struct Roofs<'a> {
    pub(super) pieces: &'a [Piece],
    pub(super) profiles: Option<&'a Profiles>,
}

impl OuterShading {
    /// Shades the building of `job` by the rules of the installation, or by the
    /// ones the original falls back to without its file.
    pub(super) fn new(vfs: &Vfs, job: &LotLightingJob, lowest_level: i32, roofs: Roofs) -> Self {
        let ini = vfs.find(&ShadingRules::key());
        let rules = (ini.and_then(|entry| vfs.read(&entry).ok()))
            .map_or_else(ShadingRules::default, |ini| ShadingRules::parse(&ini));
        Self::with_rules(rules, job, lowest_level, roofs)
    }

    fn with_rules(
        rules: ShadingRules,
        job: &LotLightingJob,
        lowest_level: i32,
        roofs: Roofs,
    ) -> Self {
        let levels: Vec<_> = job.inputs().collect();
        let mut shading = Self {
            rules,
            lowest_level,
            size: levels.first().map_or([0; 2], |level| level.size),
            outer: OuterWalls::new(&rules, &levels),
            ..Self::default()
        };
        shading.update(roofs);
        shading
    }

    /// Makes the maps again for other roofs over the same walls.
    pub(super) fn update(&mut self, Roofs { pieces, profiles }: Roofs) {
        let roofs = roof_shades(&self.rules, self.size, pieces, profiles);
        self.roofs = roofs.into_iter().map(|map| (map.level, map)).collect();
        let walls = self.outer.shades(pieces, profiles);
        self.walls = walls.into_iter().map(|map| (map.level, map)).collect();
    }

    fn level(&self, level: u32) -> Option<i32> {
        self.lowest_level.checked_add_unsigned(level)
    }

    pub(super) fn roof(&self, level: u32) -> Option<&RoofShade> {
        self.roofs.get(&self.level(level)?)
    }

    pub(super) fn walls(&self, level: u32) -> Option<&WallShade> {
        self.walls.get(&self.level(level)?)
    }
}

/// Texels of a roof map: the shade in the alpha.
pub(super) fn roof_texels(map: &RoofShade) -> Vec<[u8; 4]> {
    map.texels.iter().map(|&shade| [0, 0, 0, shade]).collect()
}

/// Texels of a wall map: the shade in the alpha and in the color the light of the
/// lamps, from the light map of the same walls.
pub(super) fn wall_texels(
    map: &WallShade,
    level: u32,
    source: &dyn LightmapSource,
) -> Vec<[u8; 4]> {
    let mut texels: Vec<_> = map.texels.iter().map(|&shade| [0, 0, 0, shade]).collect();
    let width = map.size[0] as usize;
    for block in &map.blocks {
        let Some((light, origin)) = source.outer_wall(level, block) else {
            continue;
        };
        let columns = block.size[0] as usize;
        for row in 0..block.size[1] as usize {
            let to = (block.origin[1] as usize + row) * width + block.origin[0] as usize;
            let from = (origin[1] as usize + row) * light.stride + origin[0] as usize;
            let Some(lit) = light.texels.get(from..from + columns) else {
                break;
            };
            for (texel, light) in texels[to..to + columns].iter_mut().zip(lit) {
                let [b, g, r, _] = light.to_le_bytes();
                [texel[0], texel[1], texel[2]] = [r, g, b];
            }
        }
    }
    texels
}

/// The part of the map for the face through `point` that looks along `normal`.
pub(super) fn wall_block(
    map: &WallShade,
    point: [f32; 2],
    normal: [f32; 2],
) -> Option<&WallShadeBlock> {
    let point = Vec2::from_array(point);
    let normal = Vec2::from_array(normal).normalize_or_zero();
    let distance = |block: &WallShadeBlock| {
        let start = Vec2::from_array(block.start);
        let run = Vec2::from_array(block.end) - start;
        let offset = point - start;
        let along = offset.dot(run) / run.length_squared();
        let away = offset.perp_dot(run).abs() / run.length();
        let faces = Vec2::from_array(block.normal).dot(normal) > 0.99;
        (faces && (-0.001..=1.001).contains(&along) && away <= REACH).then_some(away)
    };
    (map.blocks.iter())
        .filter_map(|block| Some((distance(block)?, block)))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, block)| block)
}

/// Coordinates of a point of a wall face in the map: from the middle of the first
/// column to the middle of the last one, and from the middle of the lowest row to
/// the middle of the highest one.
pub(super) fn wall_uv(
    map: &WallShade,
    block: &WallShadeBlock,
    point: [f32; 2],
    height: f32,
) -> [f32; 2] {
    let start = Vec2::from_array(block.start);
    let run = Vec2::from_array(block.end) - start;
    let along = (Vec2::from_array(point) - start).dot(run) / run.length_squared();
    let up = if block.height > 0. {
        (height - block.bottom) / block.height
    } else {
        0.
    };
    let [columns, rows] = block.size.map(|size| size as f32 - 1.);
    let texel = [
        along.clamp(0., 1.) * columns,
        (1. - up.clamp(0., 1.)) * rows,
    ];
    std::array::from_fn(|i| (block.origin[i] as f32 + 0.5 + texel[i]) / map.size[i] as f32)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use oh_world::lot_lighting::{LightingCell, GLOBAL_DETAIL};
    use oh_world::lot_lighting_job::LevelInput;
    use oh_world::lot_roof::RoofShape;

    use super::*;
    use crate::lot_data::interior_lightmaps::{LightmapAtlas, LightmapSurface, WallBlock};
    use crate::lot_data::structures::WallSide;

    /// A wall of two cells from (2, 3) to (4, 3) that looks along −Z, on a floor
    /// at one metre, behind another wall in the map.
    fn map() -> WallShade {
        let block = |origin, start, end, normal| WallShadeBlock {
            origin,
            size: [9, 13],
            start,
            end,
            normal,
            bottom: 1.,
            height: 3.,
        };
        WallShade {
            level: 0,
            size: [32, 32],
            texels: (0..32 * 32).map(|i| (i % 251) as u8).collect(),
            blocks: vec![
                block([0, 0], [2., 3.1], [4., 3.1], [0., 1.]),
                block([9, 13], [2., 2.95], [4., 2.95], [0., -1.]),
            ],
        }
    }

    #[test]
    fn a_roof_edit_replaces_the_maps_of_the_roofs() {
        let cell = LightingCell {
            rooms: [0; 4],
            masks: [0; 7],
            height: 0.,
        };
        let ground = LevelInput {
            level: 0,
            size: [16, 16],
            cells: vec![Some(cell); 256],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.; 3]],
            origin_y: 0.,
            lights: BTreeMap::new(),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        };
        let job = LotLightingJob::new(vec![ground], &BTreeSet::new(), 0, true, GLOBAL_DETAIL);
        let gable = |start: [f32; 2]| {
            let shape = RoofShape {
                kind: 1,
                start,
                end: start.map(|v| v + 6.),
                rise: 0.5,
                square_ridge_x: true,
            };
            Piece::new(shape, 1, 3., [16., 16.]).unwrap()
        };
        let roofs = |pieces| Roofs {
            pieces,
            profiles: None,
        };
        let one = [gable([1., 1.])];
        let two = [gable([1., 1.]), gable([9., 9.])];
        let mut shading = OuterShading::with_rules(ShadingRules::default(), &job, 0, roofs(&one));
        let before = shading.roof(1).cloned().unwrap();
        shading.update(roofs(&two));
        assert_ne!(shading.roof(1), Some(&before));
        shading.update(roofs(&one));
        assert_eq!(shading.roof(1), Some(&before));
        shading.update(roofs(&[]));
        assert_eq!(shading.roof(1), None);
    }

    #[test]
    fn a_face_finds_the_side_it_looks_to() {
        let map = map();
        let origin = |point, normal| wall_block(&map, point, normal).map(|block| block.origin);
        assert_eq!(origin([3., 2.9], [0., -1.]), Some([9, 13]));
        assert_eq!(origin([3., 3.1], [0., 1.]), Some([0, 0]));
        assert_eq!(origin([4.5, 2.9], [0., -1.]), None);
        assert_eq!(origin([3., 2.], [0., -1.]), None);
        assert_eq!(origin([3., 2.9], [1., 0.]), None);
    }

    #[test]
    fn a_wall_reaches_from_middle_to_middle_of_its_outer_texels() {
        let map = map();
        let uv = |point, height| wall_uv(&map, &map.blocks[1], point, height).map(|v| v * 32.);
        assert_eq!(uv([2., 2.9], 1.), [9.5, 25.5]);
        assert_eq!(uv([4., 2.9], 4.), [17.5, 13.5]);
        // Caps above the storey take the highest row.
        assert_eq!(uv([3., 2.9], 5.), [13.5, 13.5]);
    }

    /// Lamps that light the second wall only.
    struct Lamps(Vec<u32>);

    impl LightmapSource for Lamps {
        fn atlas(&self, _: u32, _: LightmapSurface) -> Option<LightmapAtlas<'_>> {
            None
        }
        fn texels_per_cell(&self, _: u32, _: LightmapSurface) -> u32 {
            0
        }
        fn floor_texels(&self, _: u32, _: LightmapSurface, _: [u32; 2]) -> Option<[[u32; 2]; 4]> {
            None
        }
        fn wall_block(&self, _: u32, _: [f32; 2], _: [f32; 2], _: WallSide) -> Option<WallBlock> {
            None
        }
        fn outer_wall(
            &self,
            _: u32,
            block: &WallShadeBlock,
        ) -> Option<(LightmapAtlas<'_>, [u32; 2])> {
            let atlas = LightmapAtlas {
                texels: &self.0,
                stride: 16,
                size: [16, 16],
            };
            (block.origin == [9, 13]).then_some((atlas, [2, 1]))
        }
        fn room_ambient(&self, _: u32, _: u32) -> Option<[f32; 3]> {
            None
        }
        fn generation(&self, _: u32) -> Option<u64> {
            None
        }
    }

    #[test]
    fn lamps_color_the_texels_of_their_wall_and_keep_the_shade() {
        let map = map();
        let lamps = Lamps((0..16 * 16).map(|i| 0xFF01_0200 + i).collect());
        let texels = wall_texels(&map, 0, &lamps);
        let at = |x: usize, y: usize| texels[y * 32 + x];
        let shade = |x: usize, y: usize| map.texels[y * 32 + x];
        assert_eq!(at(0, 0), [0, 0, 0, shade(0, 0)]);
        // Texel (1, 2) of the wall lies at (3, 3) of the light map.
        assert_eq!(at(10, 15), [1, 2, 51, shade(10, 15)]);
        assert_eq!(at(18, 13), [0, 0, 0, shade(18, 13)]);
    }
}
