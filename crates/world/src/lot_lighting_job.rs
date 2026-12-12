//! The lot room lighting job: solvers per lot level, their rooms and the
//! room automaton, as `LotLightingManager` runs them for detail stage `0x14`.
//!
//! See `docs/scriptcore/World.md`, «Освещение комнат участка» and «Сборка
//! расчёта комнат в OpenHood».

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, Instant};

use crate::lot_detail::Status;
use crate::lot_lighting::marker_rect;
use crate::lot_lighting::{
    count_junctions, diagonal_neighbour, light_pass, light_walls, room_ready, rotate,
    target_detail, triangle_texels, FloorCell, FloorCursor, FloorPass, LightingCell,
    ObjectOccluder, OccluderCluster, PassAmbient, RoomCells, RoomLight, RoomOccluders, RoomPass,
    Solver, WallPart, WallTexelPool, DETAILS, V3,
};
use crate::lot_lighting::{pass_flag, wall_runs, POOL_SIZES};

/// Polls before a prepared room starts solving (`+0x168 = 5`, `0x69EB00`).
pub const START_POLLS: u32 = 5;
/// Frame budget of the room solves in the ordinary game (`0xADB120`).
pub const FRAME_BUDGET: Duration = Duration::from_millis(1000);
/// Floor and ceiling pass vectors `0x11D0390` and `0x11D03A0`.
const UP: V3 = [0.0, 1.0, 0.0];
const DOWN: V3 = [0.0, -1.0, 0.0];
/// Ceiling lift `0xFF32C4`.
const CEILING_LIFT: f32 = 3.0;

/// One lot level as its solver (`LightingSolver`) is built from the lot.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelInput {
    /// Solved lot level `+0x88`.
    pub level: i32,
    /// Lot size in cells `+0x264`, `+0x268`.
    pub size: [u32; 2],
    /// Cells `x + z·width`, `None` where the solver has no tile.
    pub cells: Vec<Option<LightingCell>>,
    /// Solver matrix `+0xF8`: three axes and the translation.
    pub matrix: [V3; 4],
    /// `y` of the solver origin `+0xD0`.
    pub origin_y: f32,
    /// Lights of each room (`+0xC8`, `0x6C7010`).
    pub lights: BTreeMap<u32, Vec<RoomLight>>,
    /// Object occluders of the level, which [`LevelInput::clusters`] index.
    pub occluders: Vec<ObjectOccluder>,
    /// Object occluder clusters of each room, one per object.
    pub clusters: BTreeMap<u32, Vec<OccluderCluster>>,
}

/// A lighting room's progress (`+0xF0`, `+0xF4`, `+0x104`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Prepared; solves when the countdown reaches zero.
    Waiting(u32),
    /// Solves detail `+0xF4` on the next poll.
    Solving,
    /// Reached its target detail.
    Done,
}

#[derive(Clone, Debug)]
struct RoomJob {
    id: u32,
    sunny: bool,
    phase: Phase,
    detail: usize,
    /// `+0x104`: the last applied detail, `None` while it is still 4.
    applied: Option<usize>,
}

#[derive(Clone, Debug)]
struct LevelJob {
    input: LevelInput,
    rooms: Vec<RoomJob>,
    pools: [WallTexelPool; 3],
    floor: Vec<Option<FloorCell>>,
    /// Wall pool texture and textures 0, 1, 2 for each detail.
    textures: [[Vec<u32>; 4]; 3],
}

/// The lot's lighting job; one per installed lot.
#[derive(Clone, Debug)]
pub struct LotLightingJob {
    shown: i32,
    active: bool,
    global_detail: u32,
    levels: Vec<LevelJob>,
    /// Room lit messages `0x03FE5DFD` not yet delivered: level and room index.
    messages: Vec<(usize, usize, usize)>,
}

impl LotLightingJob {
    /// Builds the solvers (`0xADC300`, `0x6A7CF0`) and their rooms. `sunny`
    /// is `mSunnyRoomIDs`; room 0 is always sunny (`0x6A6320`). `active`
    /// is the solver flag `+0x288`, `global_detail` the global level
    /// `0x1158B00`, `shown` the renderer's shown level `+0x29C`.
    pub fn new(
        levels: Vec<LevelInput>,
        sunny: &BTreeSet<u32>,
        shown: i32,
        active: bool,
        global_detail: u32,
    ) -> Self {
        let levels = levels
            .into_iter()
            .map(|input| LevelJob::new(input, sunny))
            .collect();
        Self {
            shown,
            active,
            global_detail,
            levels,
            messages: Vec::new(),
        }
    }

    /// Detail stage `0x14` (`0xADBBA0`): every solver ready (`0x6A5B50`).
    pub fn readiness(&self) -> Status {
        let ready = self.levels.iter().all(|level| {
            let solver = Solver {
                has_tiles: level.floor.iter().any(Option::is_some),
                level: level.input.level,
                textures: true,
            };
            solver.ready(level.rooms.iter().map(|room| {
                room_ready(
                    level.input.level,
                    self.shown,
                    room.sunny,
                    room.applied.is_some(),
                )
            }))
        });
        if ready {
            Status::Complete
        } else {
            Status::Pending
        }
    }

    /// One frame (`0xADB8F0`): the messages of the last frame reach the
    /// wall renderer (`0xC4F3C0` → `0x6A8870` → `0x69F5F0`), then rooms are
    /// polled and solved, level by level, until `budget` runs out.
    pub fn frame(&mut self, budget: Duration) {
        for (level, room, detail) in std::mem::take(&mut self.messages) {
            self.levels[level].rooms[room].applied = Some(detail);
        }
        let start = Instant::now();
        for l in 0..self.levels.len() {
            for r in 0..self.levels[l].rooms.len() {
                if start.elapsed() >= budget {
                    return;
                }
                let room = &mut self.levels[l].rooms[r];
                match room.phase {
                    Phase::Waiting(0) => room.phase = Phase::Solving,
                    Phase::Waiting(n) => room.phase = Phase::Waiting(n - 1),
                    Phase::Solving | Phase::Done => {}
                }
                if self.levels[l].rooms[r].phase != Phase::Solving {
                    continue;
                }
                let detail = self.levels[l].rooms[r].detail;
                self.levels[l].solve(r, detail, self.active);
                self.messages.push((l, r, detail));
                let (level, shown, active) = (self.levels[l].input.level, self.shown, self.active);
                let room = &mut self.levels[l].rooms[r];
                let target =
                    target_detail(level, shown, room.sunny, active, self.global_detail) as usize;
                if room.detail < target.min(2) {
                    room.detail += 1;
                } else {
                    room.phase = Phase::Done;
                }
            }
        }
    }

    /// Lightmap texture `k` (0 walls, 1 floors, 2 ceilings, 3 near lights)
    /// of `level` at `detail` and its row length.
    pub fn texture(&self, level: usize, detail: usize, k: usize) -> (&[u32], usize) {
        let job = &self.levels[level];
        (&job.textures[detail][k], job.stride(detail, k))
    }
}

impl LevelJob {
    fn new(input: LevelInput, sunny: &BTreeSet<u32>) -> Self {
        let mut input = input;
        let [w, d] = input.size;
        // `0x6A86F0`: a cell with a room that is not sunny gets the floor
        // and ceiling bits `0x600` in every layer.
        let is_sunny = |r: u32| r == 0 || sunny.contains(&r);
        for cell in input.cells.iter_mut().flatten() {
            if cell.rooms.iter().any(|&r| !is_sunny(r)) {
                for mask in &mut cell.masks {
                    *mask |= 0x600;
                }
            }
        }
        let mut ids = BTreeSet::new();
        for cell in input.cells.iter().flatten() {
            ids.extend(cell.rooms);
        }
        let rooms = ids
            .into_iter()
            .map(|id| RoomJob {
                id,
                sunny: id == 0 || sunny.contains(&id),
                phase: Phase::Waiting(START_POLLS),
                detail: 0,
                applied: None,
            })
            .collect();
        // `0x6A7CF0`: triangle texels with the cursor of record `+0x1E0`.
        let mut cursor = FloorCursor::new(2, w, d);
        let mask = |x: i32, z: i32| {
            if x < 0 || z < 0 || x >= w as i32 || z >= d as i32 {
                return None;
            }
            input.cells[(z as u32 * w + x as u32) as usize].map(|c| c.masks[0])
        };
        let mut floor = Vec::with_capacity(input.cells.len());
        for z in 0..d as i32 {
            for x in 0..w as i32 {
                floor.push(input.cells[(z as u32 * w + x as u32) as usize].map(|cell| {
                    let apart = diagonal_neighbour(mask, [x, z]);
                    FloorCell {
                        cell,
                        sunny: cell.rooms.map(|r| r == 0 || sunny.contains(&r)),
                        texels: triangle_texels(cell.masks[0], apart, [x, z], &mut cursor),
                        near_light: false,
                    }
                }));
            }
        }
        let textures = std::array::from_fn(|detail| {
            let [fw, fh] = DETAILS[detail].texture_size(false, w, d);
            let [pw, ph] = POOL_SIZES[detail];
            [
                vec![0; (pw * ph) as usize],
                vec![0; (fw * fh) as usize],
                vec![0; (fw * fh) as usize],
                vec![0; (fw * fh) as usize],
            ]
        });
        Self {
            input,
            rooms,
            pools: std::array::from_fn(WallTexelPool::new),
            floor,
            textures,
        }
    }

    fn stride(&self, detail: usize, k: usize) -> usize {
        if k == 0 {
            POOL_SIZES[detail][0] as usize
        } else {
            let [w, d] = self.input.size;
            DETAILS[detail].texture_size(false, w, d)[0] as usize
        }
    }

    /// One automaton run of room `r` at `detail`: preparation (`0x6A2740`),
    /// step 0 (`0x6A18B0`), step 2 walls (`0x6A3A30`) and the floor passes
    /// of steps 3–7 (`0x6A3B80`).
    fn solve(&mut self, r: usize, detail: usize, active: bool) {
        let (id, sunny) = (self.rooms[r].id, self.rooms[r].sunny);
        let [w, d] = self.input.size;
        let m = self.input.matrix;
        // Preparation: the outdoor room covers the grid, others their cells.
        let (corner, size) = if id == 0 {
            ([0, 0], [w, d])
        } else {
            let mut lo = [u32::MAX; 2];
            let mut hi = [0u32; 2];
            for (i, cell) in self.input.cells.iter().enumerate() {
                if cell.is_some_and(|c| c.in_room(id)) {
                    let at = [i as u32 % w, i as u32 / w];
                    for k in 0..2 {
                        lo[k] = lo[k].min(at[k]);
                        hi[k] = hi[k].max(at[k]);
                    }
                }
            }
            (lo, [hi[0] - lo[0] + 1, hi[1] - lo[1] + 1])
        };
        let room_cells = RoomCells {
            cells: &self.input.cells,
            stride: w,
            room: id,
            corner,
            size,
        };
        let texels = DETAILS.map(|detail| detail.texels_per_cell);
        let mut parts: Vec<WallPart> = wall_runs(room_cells)
            .into_iter()
            .map(|run| {
                let cell = [corner[0] + run.cell[0], corner[1] + run.cell[1]];
                let height =
                    self.input.cells[(cell[1] * w + cell[0]) as usize].map_or(0.0, |c| c.height);
                WallPart::new(run.kind, cell, run.n, height, run.layers, texels, m)
            })
            .collect();
        let mut seen = HashSet::new();
        let mut walls = Vec::new();
        for part in &mut parts {
            if part.takes_texels(sunny) {
                part.place(&mut self.pools);
            }
            if part.layers[0] {
                let skip = part.skippable(&mut seen, corner, size);
                walls.push(part.occluder(!skip, m));
            }
        }
        count_junctions(&mut walls);
        let lights = self.input.lights.get(&id).map_or(&[][..], Vec::as_slice);
        let clusters = self.input.clusters.get(&id).map_or(&[][..], Vec::as_slice);
        mark_near_cells(
            &mut self.floor,
            [w, d],
            id,
            corner,
            size,
            clusters,
            &self.input.occluders,
        );
        let room = RoomPass {
            lights,
            occluders: RoomOccluders {
                walls: &walls,
                soft: DETAILS[detail].second_flag,
                clusters,
                objects: &self.input.occluders,
            },
            threshold: DETAILS[detail].light_threshold(),
            sunny,
            scale: 1.0,
            detail,
        };
        // Step 0: the ambient records `+0x640` (room colour) and `+0x660`.
        let base = self
            .floor
            .iter()
            .flatten()
            .map(|c| c.cell.height)
            .fold(f32::from_bits(0x7F7F_FFFF), f32::min)
            + self.input.origin_y;
        let ambient = PassAmbient {
            height: base,
            color: Some([0.0; 3]),
        };
        let wall_stride = self.stride(detail, 0);
        light_walls(
            &parts,
            room,
            ambient,
            &mut self.textures[detail][0],
            wall_stride,
        );
        let t = DETAILS[detail].texels_per_cell;
        let rect = [
            corner[0] as i32,
            corner[1] as i32,
            (corner[0] + size[0]) as i32 - 1,
            (corner[1] + size[1]) as i32 - 1,
        ];
        let flags = |k: usize| {
            if sunny {
                [false; 2]
            } else {
                [pass_flag(detail, k, false), pass_flag(detail, k, true)]
            }
        };
        let pass = |kind, normal, mode, lift, flags, add_ambient| FloorPass {
            kind,
            mode,
            texels: t,
            normal: rotate(m, normal),
            lift,
            shift: [0, 0],
            rect,
            flags,
            ambient,
            add_ambient,
        };
        let mut passes = vec![
            (1, pass(9, UP, 0, 0.0, flags(0), false)),
            (2, pass(10, DOWN, 0, CEILING_LIFT, flags(1), true)),
        ];
        // The near-light pass runs where the room has object occluder
        // clusters, not where it has lights.
        if !sunny && active && !clusters.is_empty() {
            passes.push((3, pass(9, UP, 1, 0.0, flags(2), false)));
        }
        let stride = self.stride(detail, 1);
        let floor = &self.floor;
        let tile = |x: i32, z: i32| {
            if x < 0 || z < 0 || x >= w as i32 || z >= d as i32 {
                return None;
            }
            floor[(z as u32 * w + x as u32) as usize]
        };
        for (k, pass) in passes {
            light_pass(
                &pass,
                room,
                id,
                tile,
                m,
                &mut self.textures[detail][k],
                stride,
            );
        }
    }
}

/// Step 0 of a room solve: clears the near-light mark of the room's cells,
/// then marks the cells under each occluder of the room's clusters, one
/// cell wider on every side and bounded by the room.
fn mark_near_cells(
    floor: &mut [Option<FloorCell>],
    [w, d]: [u32; 2],
    room: u32,
    corner: [u32; 2],
    size: [u32; 2],
    clusters: &[OccluderCluster],
    occluders: &[ObjectOccluder],
) {
    let mut mark = |x: u32, z: u32, value: bool| {
        if x >= w || z >= d {
            return;
        }
        if let Some(tile) = &mut floor[(z * w + x) as usize] {
            if tile.cell.in_room(room) {
                tile.near_light = value;
            }
        }
    };
    for x in 0..size[0] {
        for z in 0..size[1] {
            mark(corner[0] + x, corner[1] + z, false);
        }
    }
    let last = [
        (corner[0] + size[0]).saturating_sub(1),
        (corner[1] + size[1]).saturating_sub(1),
    ];
    for cluster in clusters {
        for &member in &cluster.members {
            let [mut x0, mut z0, x1, z1] = marker_rect(&occluders[member].marker_points().0);
            x0 = x0.saturating_sub(1);
            z0 = z0.saturating_sub(1);
            let x1 = x1.wrapping_add(1).min(last[0]);
            let z1 = z1.wrapping_add(1).min(last[1]);
            for x in x0..=x1 {
                for z in z0..=z1 {
                    let (lx, lz) = (x.wrapping_sub(corner[0]), z.wrapping_sub(corner[1]));
                    if lx < size[0] && lz < size[1] {
                        mark(x, z, true);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(level: i32, rooms: [u32; 4]) -> LevelInput {
        let cell = LightingCell {
            rooms,
            masks: [0; 7],
            height: 0.0,
        };
        LevelInput {
            level,
            size: [2, 2],
            cells: vec![Some(cell); 4],
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]],
            origin_y: 0.0,
            lights: BTreeMap::new(),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        }
    }

    #[test]
    fn the_shown_level_is_ready_after_its_rooms_are_lit_and_applied() {
        let sunny = BTreeSet::new();
        let mut job = LotLightingJob::new(
            vec![level(0, [3, 3, 0, 0]), level(1, [4; 4])],
            &sunny,
            0,
            false,
            0,
        );
        assert_eq!(job.readiness(), Status::Pending);
        for _ in 0..=START_POLLS {
            job.frame(Duration::MAX);
            assert_eq!(job.readiness(), Status::Pending);
        }
        job.frame(Duration::MAX);
        assert_eq!(job.readiness(), Status::Complete);
        assert_eq!(job.texture(0, 0, 1).1, 16);
    }

    #[test]
    fn object_occluders_mark_nearby_cells_of_their_room() {
        let cell = LightingCell {
            rooms: [3; 4],
            masks: [0; 7],
            height: 0.0,
        };
        let mut input = level(0, [3; 4]);
        input.size = [4, 4];
        input.cells = vec![Some(cell); 16];
        let occluder = ObjectOccluder::rect(
            [3.2, 1.0, 3.2],
            [0.0, 1.0, 0.0],
            [4.0, 0.0, 0.0],
            [0.0, 0.0, 4.0],
            0.0,
            input.matrix,
        );
        input.occluders = vec![occluder];
        input.clusters = BTreeMap::from([(3, vec![OccluderCluster::new(&[occluder], vec![0])])]);
        let mut job = LevelJob::new(input, &BTreeSet::new());
        job.solve(0, 0, true);
        let near: Vec<bool> = job
            .floor
            .iter()
            .map(|tile| tile.is_some_and(|t| t.near_light))
            .collect();
        let expected: Vec<bool> = (0..16).map(|i| i % 4 >= 2 && i / 4 >= 2).collect();
        assert_eq!(near, expected);
    }

    #[test]
    fn a_level_without_tiles_or_above_the_shown_one_does_not_wait() {
        let sunny = BTreeSet::new();
        let mut empty = level(0, [0; 4]);
        empty.cells = vec![None; 4];
        let job = LotLightingJob::new(vec![empty, level(2, [5; 4])], &sunny, 0, false, 0);
        assert_eq!(job.readiness(), Status::Complete);
    }
}
