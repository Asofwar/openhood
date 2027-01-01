//! Room light solver adapter for the interior light-map renderer.
//!
//! The renderer reads room light maps through
//! [`LightmapSource`](super::interior_lightmaps::LightmapSource);
//! [`SolverLightmaps`] implements it over a [`LotLightingJob`].

use glam::{Mat3, Vec2, Vec3};
use oh_world::lot_lighting::{InteriorObjectLight, WallPart, DETAILS, POOL_SIZES};
use oh_world::lot_lighting_job::LotLightingJob;
use oh_world::lot_shading::WallShadeBlock;

use super::interior_lightmaps::{LightmapAtlas, LightmapSource, LightmapSurface, WallBlock};
use super::structures::WallSide;

/// Wall pool texture `k` of the solver.
const WALLS: usize = 0;
/// Floor texture `k` of the solver.
const FLOORS: usize = 1;
/// How far a wall vertex may lie from its solver part's line, in cells. Parts sit 0.05
/// cells inside their edge and wall faces half a wall thickness outside it.
const PART_REACH: f32 = 0.5;

/// Room light maps of a [`LotLightingJob`].
///
/// A shared atlas can only show a detail applied to every room it serves: the interior
/// ones of its level or, for the floors outdoors, the street and the sunny ones.
pub(super) struct SolverLightmaps<'a> {
    job: &'a LotLightingJob,
    /// Solver level of lot level 0: the lot's lowest level.
    lowest_level: i32,
}

impl<'a> SolverLightmaps<'a> {
    pub(super) fn new(job: &'a LotLightingJob, lowest_level: i32) -> Self {
        Self { job, lowest_level }
    }

    fn index(&self, level: u32) -> Option<usize> {
        let level = self.lowest_level.checked_add_unsigned(level)?;
        self.job.level_index(level)
    }

    /// Object rigs sample the model bounds centre, separately from the surface atlas.
    pub(super) fn object_light(
        &self,
        level: u32,
        room: u32,
        center: [f32; 3],
        owner: Option<u64>,
    ) -> Option<InteriorObjectLight> {
        self.job
            .object_light(self.index(level)?, room, center, owner)
    }

    /// Whether a point belongs to no room, not even to one under the open sky.
    pub(super) fn outdoors(&self, level: u32, [x, _, z]: [f32; 3]) -> bool {
        let room = (self.index(level)).and_then(|index| self.job.object_light_room(index, [x, z]));
        room.is_none_or(|(room, _)| room == 0)
    }

    /// Solver index and detail the renderer shows for `surface` on `level`.
    fn detail(&self, level: u32, surface: LightmapSurface) -> Option<(usize, usize)> {
        let index = self.index(level)?;
        let detail = match surface {
            LightmapSurface::Walls | LightmapSurface::Floors => self.job.interior_detail(index),
            LightmapSurface::OuterFloors => self.job.outdoor_detail(index),
        };
        Some((index, detail?))
    }
}

/// World-to-lot transform of a solver matrix (three axes, then the translation).
fn world_to_lot(matrix: [[f32; 3]; 4]) -> Option<impl Fn(Vec3, bool) -> Vec3> {
    let [x, y, z, origin] = matrix.map(Vec3::from_array);
    let axes = Mat3::from_cols(x, y, z);
    (axes.determinant().abs() > 1e-6).then(|| {
        let inverse = axes.inverse();
        move |value: Vec3, point: bool| inverse * if point { value - origin } else { value }
    })
}

/// The block of the wall part that holds `point` on the side `side` of a wall running along
/// `direction`, with parts already in lot cells: start, direction and horizontal normal.
fn match_part(
    parts: impl Iterator<Item = (Vec2, Vec2, Vec2, [u32; 2], [u32; 2])>,
    point: Vec2,
    direction: Vec2,
    side: WallSide,
) -> Option<WallBlock> {
    let front = matches!(side, WallSide::Front);
    parts
        .filter_map(|(start, run, normal, origin, size)| {
            let length = run.length_squared();
            if length < 1e-6 || run.perp_dot(direction).abs() > 1e-3 * run.length() {
                return None;
            }
            if (normal.dot(direction.perp()) >= 0.) != front {
                return None;
            }
            let offset = point - start;
            let along = offset.dot(run) / length;
            let away = offset.perp_dot(run).abs() / length.sqrt();
            let slack = 1e-3;
            ((-slack..=1. + slack).contains(&along) && away <= PART_REACH).then_some((
                away,
                WallBlock {
                    origin,
                    size,
                    start: start.to_array(),
                    end: (start + run).to_array(),
                },
            ))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, block)| block)
}

fn horizontal(value: Vec3) -> Vec2 {
    Vec2::new(value.x, value.z)
}

impl LightmapSource for SolverLightmaps<'_> {
    fn atlas(&self, level: u32, surface: LightmapSurface) -> Option<LightmapAtlas<'_>> {
        let (index, detail) = self.detail(level, surface)?;
        let k = match surface {
            LightmapSurface::Walls => WALLS,
            LightmapSurface::Floors | LightmapSurface::OuterFloors => FLOORS,
        };
        let (texels, stride) = self.job.texture(index, detail, k);
        let size = match surface {
            LightmapSurface::Walls => POOL_SIZES[detail],
            LightmapSurface::Floors | LightmapSurface::OuterFloors => [
                u32::try_from(stride).ok()?,
                u32::try_from(texels.len().checked_div(stride)?).ok()?,
            ],
        };
        (size[0] > 0 && size[1] > 0).then_some(LightmapAtlas {
            texels,
            stride,
            size,
        })
    }

    fn texels_per_cell(&self, level: u32, surface: LightmapSurface) -> u32 {
        self.detail(level, surface)
            .map_or(0, |(_, detail)| DETAILS[detail].texels_per_cell)
    }

    /// Only the double-width pass uses the cursor's separate triangle blocks.
    fn floor_texels(
        &self,
        level: u32,
        surface: LightmapSurface,
        [x, z]: [u32; 2],
    ) -> Option<[[u32; 2]; 4]> {
        let (index, detail) = self.detail(level, surface)?;
        let texels = self.job.floor_texels(index, x, z)?;
        let layout = DETAILS[detail];
        let t = layout.texels_per_cell;
        Some(if layout.double_width {
            texels.map(|texel| texel.map(u32::from))
        } else {
            [[t * x, t * z]; 4]
        })
    }

    fn wall_block(
        &self,
        level: u32,
        point: [f32; 2],
        direction: [f32; 2],
        side: WallSide,
    ) -> Option<WallBlock> {
        let (index, detail) = self.detail(level, LightmapSurface::Walls)?;
        let to_lot = world_to_lot(self.job.lot_to_world(index)?)?;
        let parts = self
            .job
            .wall_parts(index, detail)
            .map(|(_, part): (u32, &WallPart)| {
                let start = to_lot(Vec3::from_array(part.start), true);
                let run = to_lot(Vec3::from_array(part.direction), false);
                let [nx, ny, nz, _] = part.normal;
                let normal = to_lot(Vec3::new(nx, ny, nz), false);
                let block = part.details[detail];
                let [x0, y0, _, _] = block.rect;
                (
                    horizontal(start),
                    horizontal(run),
                    horizontal(normal),
                    [x0, y0],
                    block.size,
                )
            });
        match_part(
            parts,
            Vec2::from_array(point),
            Vec2::from_array(direction),
            side,
        )
    }

    /// The finest maps of the outdoors have the texels of the shading maps.
    fn outer_wall(
        &self,
        level: u32,
        block: &WallShadeBlock,
    ) -> Option<(LightmapAtlas<'_>, [u32; 2])> {
        const FINEST: usize = DETAILS.len() - 1;
        let index = self.index(level)?;
        if self.job.applied_detail(index, 0) != Some(FINEST) {
            return None;
        }
        let same = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let (_, part) = self.job.wall_parts(index, FINEST).find(|(room, part)| {
            *room == 0
                && same(part.start[0], block.start[0])
                && same(part.start[2], block.start[1])
                && same(part.start[0] + part.direction[0], block.end[0])
                && same(part.start[2] + part.direction[2], block.end[1])
                && part.details[FINEST].size == block.size
        })?;
        let (texels, stride) = self.job.texture(index, FINEST, WALLS);
        let atlas = LightmapAtlas {
            texels,
            stride,
            size: POOL_SIZES[FINEST],
        };
        let [x, y, _, _] = part.details[FINEST].rect;
        Some((atlas, [x, y]))
    }

    fn room_ambient(&self, level: u32, room: u32) -> Option<[f32; 3]> {
        self.job.room_ambient(self.index(level)?, room)
    }

    fn generation(&self, level: u32) -> Option<u64> {
        self.job.generation(self.index(level)?)
    }

    /// Captures wait for the final maps, beyond the first usable scene detail.
    fn ready(&self) -> bool {
        self.job.settled()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::Duration;

    use oh_world::lot_detail::Status;
    use oh_world::lot_lighting::{
        Light, LightShape, LightState, LightingCell, RoomLight, GLOBAL_DETAIL,
    };
    use oh_world::lot_lighting_job::LevelInput;

    use super::*;
    use crate::lot_data::interior_lightmaps::UploadedLightmaps;

    const IDENTITY: [[f32; 3]; 4] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.; 3]];

    fn input(level: i32, size: [u32; 2], room: u32) -> LevelInput {
        let cell = LightingCell {
            rooms: [room; 4],
            masks: [0; 7],
            height: 0.,
        };
        LevelInput {
            level,
            size,
            cells: vec![Some(cell); (size[0] * size[1]) as usize],
            matrix: IDENTITY,
            origin_y: 0.,
            lights: BTreeMap::new(),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        }
    }

    fn solved(levels: Vec<LevelInput>) -> LotLightingJob {
        let mut job = LotLightingJob::new(levels, &BTreeSet::new(), -1, true, GLOBAL_DETAIL);
        for _ in 0..64 {
            job.frame(Duration::MAX);
        }
        assert_eq!(job.readiness(), Status::Complete);
        job
    }

    #[test]
    fn lot_levels_map_to_solver_levels_from_the_lowest_one() {
        let job = solved(vec![input(-1, [3, 2], 3), input(0, [3, 2], 4)]);
        let maps = SolverLightmaps::new(&job, -1);
        assert_eq!(maps.index(0), Some(0));
        assert_eq!(maps.index(1), Some(1));
        assert_eq!(maps.index(2), None);
        assert!(maps.generation(0).is_some_and(|value| value > 0));
        assert_eq!(maps.generation(2), None);
        assert!(maps.ready());
        // A room without light sources gets the engine's default ambient color.
        assert!(maps.room_ambient(0, 3).is_some());
        assert_eq!(maps.room_ambient(0, 4), None);
    }

    #[test]
    fn atlases_and_floor_texels_follow_the_applied_detail() {
        let job = solved(vec![input(-1, [3, 2], 3)]);
        let maps = SolverLightmaps::new(&job, -1);
        assert_eq!(job.level_detail(0), Some(2));
        assert_eq!(maps.texels_per_cell(0, LightmapSurface::Floors), 4);
        assert_eq!(maps.texels_per_cell(5, LightmapSurface::Floors), 0);
        let walls = maps.atlas(0, LightmapSurface::Walls).unwrap();
        assert_eq!(walls.size, [1024, 512]);
        assert_eq!(walls.stride, 1024);
        let floors = maps.atlas(0, LightmapSurface::Floors).unwrap();
        // Double width at the highest detail: pow2(2 · 4 · 3) by pow2(4 · 2), at least 16.
        assert_eq!(floors.size, [32, 16]);
        assert_eq!(floors.texels.len(), 32 * 16);
        assert_eq!(
            maps.floor_texels(0, LightmapSurface::Floors, [2, 1]),
            Some([[8, 4]; 4])
        );
        assert_eq!(maps.floor_texels(0, LightmapSurface::Floors, [3, 0]), None);
    }

    #[test]
    fn a_still_waits_for_the_last_applied_detail_and_uploads_it_once() {
        let mut job = LotLightingJob::new(
            vec![input(-1, [3, 2], 3)],
            &BTreeSet::new(),
            -1,
            true,
            GLOBAL_DETAIL,
        );
        let mut uploaded = UploadedLightmaps::default();
        let mut uploads = Vec::new();
        let mut first_ready = None;
        for _ in 0..16 {
            job.frame(Duration::MAX);
            let maps = SolverLightmaps::new(&job, -1);
            if uploaded.update([0], &maps) && maps.atlas(0, LightmapSurface::Floors).is_some() {
                uploads.push(maps.texels_per_cell(0, LightmapSurface::Floors));
            }
            if maps.ready() {
                first_ready.get_or_insert(maps.texels_per_cell(0, LightmapSurface::Floors));
            }
        }
        assert_eq!(uploads, [1, 2, 4]);
        assert_eq!(first_ready, Some(4));
    }

    #[test]
    fn a_sunny_street_cannot_select_an_empty_indoor_atlas_below_the_shown_level() {
        let mut ground = input(0, [2, 1], 3);
        ground.cells[1].as_mut().unwrap().rooms = [0; 4];
        let mut job = LotLightingJob::new(
            vec![ground, input(1, [2, 1], 4)],
            &BTreeSet::new(),
            1,
            true,
            GLOBAL_DETAIL,
        );
        for _ in 0..16 {
            job.frame(Duration::MAX);
        }
        let maps = SolverLightmaps::new(&job, 0);
        assert_eq!(job.applied_detail(0, 0), Some(2));
        assert_eq!(job.applied_detail(0, 3), Some(0));
        assert_eq!(maps.texels_per_cell(0, LightmapSurface::Floors), 1);
        assert_eq!(maps.texels_per_cell(1, LightmapSurface::Floors), 4);
        assert_ne!(maps.atlas(0, LightmapSurface::Floors).unwrap().texels[0], 0);
    }

    /// The ground of a lot: cell 0 belongs to `room`, cell 1 to the street, which
    /// has a lamp.
    fn lit_street(room: u32) -> LevelInput {
        let mut ground = input(0, [2, 1], room);
        ground.cells[1].as_mut().unwrap().rooms = [0; 4];
        let lamp = RoomLight {
            light: Light {
                position: [1.5, 2., 0.5],
                intensity: 10.,
                gain: 1.,
                color: [1.; 3],
            },
            shape: LightShape::BareBulb,
            state: LightState::new(3, [1.; 3], true),
        };
        ground.lights = BTreeMap::from([(0, vec![lamp])]);
        ground
    }

    #[test]
    fn floors_outdoors_take_their_own_detail() {
        // Levels, the shown one and the detail of the rooms on the ground.
        let cases = [
            ("the ground shown", vec![lit_street(3)], 0, Some(2)),
            (
                "an upper storey shown",
                vec![lit_street(3), input(1, [2, 1], 4)],
                1,
                Some(0),
            ),
            ("no rooms on the ground", vec![lit_street(0)], 0, None),
        ];
        for (name, levels, shown, rooms) in cases {
            let sunny = BTreeSet::new();
            let mut job = LotLightingJob::new(levels, &sunny, shown, true, GLOBAL_DETAIL);
            job.settle();
            let maps = SolverLightmaps::new(&job, 0);
            assert_eq!(job.interior_detail(0), rooms, "{name}");
            let street = LightmapSurface::OuterFloors;
            assert_eq!(maps.texels_per_cell(0, street), 4, "{name}");
            let [x, z] = maps.floor_texels(0, street, [1, 0]).unwrap()[0].map(|v| v as usize);
            assert_eq!([x, z], [4, 0], "{name}");
            let floors = maps.atlas(0, street).unwrap();
            let lit = floors.texels[(z + 1) * floors.stride + x + 1];
            assert_ne!(lit & 0x00FF_FFFF, 0, "{name}");
        }
    }

    #[test]
    fn split_floor_triangles_only_use_the_double_width_atlas_at_full_detail() {
        let mut ground = input(-1, [4, 4], 3);
        ground.cells[5].as_mut().unwrap().masks[0] = 0x10;
        let mut job = LotLightingJob::new(vec![ground], &BTreeSet::new(), -1, true, GLOBAL_DETAIL);
        for _ in 0..=oh_world::lot_lighting_job::START_POLLS {
            job.frame(Duration::MAX);
        }
        for step in [1, 2] {
            job.frame(Duration::MAX);
            let maps = SolverLightmaps::new(&job, -1);
            assert_eq!(
                maps.floor_texels(0, LightmapSurface::Floors, [1, 1]),
                Some([[step; 2]; 4])
            );
        }
        job.frame(Duration::MAX);
        let maps = SolverLightmaps::new(&job, -1);
        let texels = maps
            .floor_texels(0, LightmapSurface::Floors, [1, 1])
            .unwrap();
        assert_eq!(texels[0], [4, 4]);
        assert!(texels[1][0] > 16);
    }

    #[test]
    fn world_parts_come_back_to_lot_cells() {
        // Lot X runs along world −Z, lot Z along world +X, shifted by (10, 0, 20).
        let matrix = [[0., 0., -1.], [0., 1., 0.], [1., 0., 0.], [10., 0., 20.]];
        let to_lot = world_to_lot(matrix).unwrap();
        let lot = Vec3::new(2., 1.5, 3.);
        let world = Vec3::new(10. + 3., 1.5, 20. - 2.);
        assert!((to_lot(world, true) - lot).length() < 1e-5);
        assert!((to_lot(Vec3::new(0., 0., -1.), false) - Vec3::X).length() < 1e-5);
        assert!(world_to_lot([[0.; 3]; 4]).is_none());
    }

    #[test]
    fn wall_vertices_find_the_part_on_their_side() {
        // Two parts along the z-min edge of cells (2, 2) and (3, 2), facing −Z and +Z.
        let part = |x: f32, z: f32, normal: f32, origin| {
            (
                Vec2::new(x, z),
                Vec2::X,
                Vec2::new(0., normal),
                origin,
                [5, 13],
            )
        };
        let parts = || {
            [
                part(2., 2.05, 1., [0, 0]),
                part(2., 1.95, -1., [5, 0]),
                part(3., 2.05, 1., [10, 0]),
            ]
            .into_iter()
        };
        let block = |point: [f32; 2], side| {
            match_part(parts(), Vec2::from_array(point), Vec2::X, side).map(|block| block.origin)
        };
        // A wall along +X: its front faces +Z (the perp of +X).
        assert_eq!(block([2.5, 2.07], WallSide::Front), Some([0, 0]));
        assert_eq!(block([2.5, 1.93], WallSide::Back), Some([5, 0]));
        assert_eq!(block([3.5, 2.07], WallSide::Front), Some([10, 0]));
        assert_eq!(block([3.5, 1.93], WallSide::Back), None);
        // Perpendicular walls and far points do not match.
        assert_eq!(
            match_part(parts(), Vec2::new(2.5, 2.07), Vec2::Y, WallSide::Front),
            None
        );
        assert_eq!(block([2.5, 3.], WallSide::Front), None);
        let found = match_part(parts(), Vec2::new(2.5, 2.07), Vec2::X, WallSide::Front).unwrap();
        assert_eq!((found.start, found.end), ([2., 2.05], [3., 2.05]));
    }
}
