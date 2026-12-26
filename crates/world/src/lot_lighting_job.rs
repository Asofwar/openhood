//! The lot room lighting job: solvers per lot level, their rooms and the
//! room automaton, as `LotLightingManager` runs them for detail stage `0x14`.
//!
//! See `docs/scriptcore/World.md`, «Освещение комнат участка» and «Сборка
//! расчёта комнат в OpenHood».

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod weather;

use crate::lot_detail::Status;
use crate::lot_lighting::marker_rect;
use crate::lot_lighting::{
    count_junctions, diagonal_neighbour, light_pass, light_walls, room_ready, rotate,
    target_detail, triangle_texels, FloorCell, FloorCursor, FloorPass, LightingCell,
    ObjectOccluder, OccluderCluster, PassAmbient, RoomCells, RoomLight, RoomOccluders, RoomPass,
    Solver, WallPart, WallTexelPool, DETAILS, V3,
};
use crate::lot_lighting::{object_lighting, InteriorObjectLight, RigLight, WallOccluder};
use crate::lot_lighting::{pass_flag, wall_runs, LightShape, WindowSun, POOL_SIZES};
use crate::lot_lighting_ambient::{
    basis_maps, room_ambient, write_basis_cell, AmbientCell, AmbientRoom, BasisMaps,
    BASE_HEIGHT_START,
};

/// Polls before a prepared room starts solving (`+0x168 = 5`).
pub const START_POLLS: u32 = 5;
/// Time available for room lighting in a normal game frame.
pub const FRAME_BUDGET: Duration = Duration::from_millis(1000);
/// Normals for the floor and ceiling passes, respectively.
const UP: V3 = [0.0, 1.0, 0.0];
const DOWN: V3 = [0.0, -1.0, 0.0];
/// Height of the ceiling above the floor.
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
    /// Lights registered for each room (`+0xC8`).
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
    /// A change in daylight still needs applying, even if the floor is hidden.
    Relighting,
    /// Reached its target detail.
    Done,
}

/// One solve's inputs for surfaces and models, delivered together next frame.
#[derive(Clone, Debug)]
struct RoomLighting {
    detail: usize,
    gain: f32,
    ambient: Option<V3>,
    lights: Vec<RoomLight>,
    occluders: Vec<WallOccluder>,
}

#[derive(Clone, Debug)]
struct RoomJob {
    id: u32,
    sunny: bool,
    phase: Phase,
    detail: usize,
    /// `+0x104`: the last applied detail, `None` while it is still 4.
    applied: Option<RoomLighting>,
    /// The directional map pass is set up. It stays on once set, even if
    /// the solver later stops being active.
    basis: bool,
    /// Wall parts that took pool texels on first reaching each detail.
    walls: [Vec<WallPart>; 3],
}

#[derive(Clone, Debug)]
struct LevelJob {
    input: LevelInput,
    rooms: Vec<RoomJob>,
    pools: [WallTexelPool; 3],
    floor: Vec<Option<FloorCell>>,
    /// Wall pool texture and textures 0, 1, 2 for each detail. A clone of the
    /// job copies the ones it solves, when it does.
    textures: [[Arc<Vec<u32>>; 4]; 3],
    /// The solver's own directional light maps, made the first time a
    /// room is solved while the solver is active.
    basis: Option<BasisMaps>,
    /// Bumped when a room's result reaches the renderer.
    generation: u64,
}

/// The lot's lighting job; one per installed lot.
#[derive(Clone, Debug)]
pub struct LotLightingJob {
    shown: i32,
    active: bool,
    global_detail: u32,
    /// Last light direction, sun colour and optional sky colours seen by the windows.
    daylight: Option<(V3, V3, Option<[V3; 2]>)>,
    /// The installed NoLight rig used when nearby sources are dim.
    no_light: Vec<RigLight>,
    /// Rooms under fog of exploration.
    foggy: BTreeSet<u32>,
    effects: BTreeMap<u32, weather::Effect>,
    /// Dark lot rendering is on.
    dark_lot: bool,
    /// The objects that light the rooms or stand in their light.
    owners: Vec<u64>,
    /// Owners that have left the lot since its streams were written.
    gone: BTreeSet<u64>,
    levels: Vec<LevelJob>,
    /// Room lit messages `0x03FE5DFD` not yet delivered: level and room index.
    messages: Vec<(usize, usize, RoomLighting)>,
}

impl LotLightingJob {
    /// Builds each level's lighting solver and its rooms. `sunny` lists
    /// `mSunnyRoomIDs`. Room 0 is always sunny. `active` is the solver flag
    /// `+0x288`, `global_detail` the global lighting detail, and `shown` the
    /// level displayed by the renderer (`+0x29C`).
    pub fn new(
        levels: Vec<LevelInput>,
        sunny: &BTreeSet<u32>,
        shown: i32,
        active: bool,
        global_detail: u32,
    ) -> Self {
        let owners: BTreeSet<_> = levels
            .iter()
            .flat_map(|input| {
                let lights = input.lights.values().flatten();
                let clusters = input.clusters.values().flatten();
                let lights = lights.filter_map(|light| light.state.owner);
                lights.chain(clusters.filter_map(|cluster| cluster.owner))
            })
            .collect();
        let levels = levels
            .into_iter()
            .map(|input| LevelJob::new(input, sunny))
            .collect();
        Self {
            shown,
            active,
            global_detail,
            daylight: None,
            no_light: Vec::new(),
            foggy: BTreeSet::new(),
            effects: BTreeMap::new(),
            dark_lot: false,
            owners: owners.into_iter().collect(),
            gone: BTreeSet::new(),
            levels,
            messages: Vec::new(),
        }
    }

    /// Sets the rooms under fog of exploration and the dark lot flag the
    /// room ambient reads. Both are empty or off by default.
    pub fn with_ambient_state(mut self, foggy: BTreeSet<u32>, dark_lot: bool) -> Self {
        self.foggy = foggy;
        self.dark_lot = dark_lot;
        self
    }

    /// Sets the installed NoLight fill for indoor objects.
    pub fn with_no_light_rig(mut self, rig: Vec<RigLight>) -> Self {
        self.no_light = rig;
        self
    }

    /// Detail stage `0x14` completes when every level's solver is ready.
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

    /// Whether every room's final solve has reached the renderer. A still capture
    /// needs this, whereas the scene loader only needs [`Self::readiness`].
    pub fn settled(&self) -> bool {
        self.messages.is_empty()
            && self
                .levels
                .iter()
                .all(|level| level.rooms.iter().all(|room| room.phase == Phase::Done))
    }

    /// Queue only rooms whose ambient base depends on the lot flag.
    /// Pending input and already-applied maps remain valid through the switch.
    pub fn set_dark_lot(&mut self, dark: bool) {
        if self.dark_lot == dark {
            return;
        }
        self.dark_lot = dark;
        for level in &mut self.levels {
            for room in &mut level.rooms {
                if !room.sunny && room.phase == Phase::Done {
                    room.phase = Phase::Relighting;
                }
            }
        }
    }

    /// The objects that [`Self::set_gone`] can take the light of.
    pub fn owners(&self) -> &[u64] {
        &self.owners
    }

    /// Names all owners whose object has left the lot. Their rooms are solved
    /// without them, and again with them once an undone sale brings them back.
    /// Returns whether the owners changed.
    pub fn set_gone(&mut self, gone: &[u64]) -> bool {
        let gone: BTreeSet<_> = gone.iter().copied().collect();
        if self.gone == gone {
            return false;
        }
        let changed: BTreeSet<_> = self.gone.symmetric_difference(&gone).copied().collect();
        let changed = |owner: Option<u64>| owner.is_some_and(|id| changed.contains(&id));
        for LevelJob { input, rooms, .. } in &mut self.levels {
            for room in rooms {
                let lights = input.lights.get(&room.id).into_iter().flatten();
                let clusters = input.clusters.get(&room.id).into_iter().flatten();
                let mut owners = (lights.map(|light| light.state.owner))
                    .chain(clusters.map(|cluster| cluster.owner));
                if !matches!(room.phase, Phase::Waiting(_)) && owners.any(changed) {
                    room.phase = Phase::Relighting;
                }
            }
        }
        self.gone = gone;
        true
    }

    /// Updates daylight on the existing window copies. Only rooms with a
    /// changed window need a new solve, at their current detail.
    pub fn set_window_daylight(&mut self, direction: V3, color: V3, sky: Option<[V3; 2]>) {
        let daylight = (direction, color, sky);
        if self.daylight == Some(daylight) {
            return;
        }
        self.daylight = Some(daylight);
        for level in &mut self.levels {
            for room in &mut level.rooms {
                let Some(lights) = level.input.lights.get_mut(&room.id) else {
                    continue;
                };
                for light in lights {
                    let LightShape::Window(window, _) = &mut light.shape else {
                        continue;
                    };
                    let sun = WindowSun::new(
                        window.axes,
                        direction,
                        color,
                        window.sun.tint,
                        sky,
                        window.circle,
                    );
                    if window.sun != sun {
                        window.sun = sun;
                        if !matches!(room.phase, Phase::Waiting(_)) {
                            room.phase = Phase::Relighting;
                        }
                    }
                }
            }
        }
    }

    /// Resumes refinement for rooms exposed by opening another floor. Completed
    /// maps remain available while higher detail is being built.
    pub fn set_shown_level(&mut self, shown: i32) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        for level in &mut self.levels {
            for room in &mut level.rooms {
                let target = target_detail(
                    level.input.level,
                    shown,
                    room.sunny,
                    self.active,
                    self.global_detail,
                )
                .min(2) as usize;
                if room.phase == Phase::Done && room.detail < target {
                    room.detail += 1;
                    room.phase = Phase::Solving;
                } else if room.phase == Phase::Solving && room.detail > target {
                    // The pending step would refine a room that is no longer shown.
                    room.detail -= 1;
                    room.phase = Phase::Done;
                }
            }
        }
    }

    /// Deliver the previous frame's messages to the wall renderer, then
    /// poll and solve rooms one level at a time until the frame's `budget`
    /// runs out.
    pub fn frame(&mut self, budget: Duration) {
        self.deliver();
        let start = Instant::now();
        for l in 0..self.levels.len() {
            for r in 0..self.levels[l].rooms.len() {
                if start.elapsed() >= budget {
                    return;
                }
                let room = &mut self.levels[l].rooms[r];
                match room.phase {
                    Phase::Waiting(0) | Phase::Relighting => room.phase = Phase::Solving,
                    Phase::Waiting(n) => room.phase = Phase::Waiting(n - 1),
                    Phase::Solving | Phase::Done => {}
                }
                if self.levels[l].rooms[r].phase != Phase::Solving {
                    continue;
                }
                let detail = self.levels[l].rooms[r].detail;
                let state = AmbientState {
                    foggy: self.foggy.contains(&self.levels[l].rooms[r].id),
                    gain: self
                        .effects
                        .get(&self.levels[l].rooms[r].id)
                        .map_or(1., |effect| effect.gain),
                    dark_lot: self.dark_lot,
                };
                let result = self.levels[l].solve(r, detail, self.active, state, &self.gone);
                self.messages.push((l, r, result));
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

    fn deliver(&mut self) {
        for (level, room, result) in std::mem::take(&mut self.messages) {
            self.levels[level].rooms[room].applied = Some(result);
            self.levels[level].generation += 1;
        }
    }

    /// Solves the rooms without light at the lowest detail, which takes a tenth
    /// of the time of [`Self::settle`]. The refinement is left to that.
    pub fn light_every_room(&mut self) {
        let dark = |job: &Self| {
            let mut rooms = job.levels.iter().flat_map(|level| &level.rooms);
            rooms.any(|room| room.applied.is_none())
        };
        while dark(self) {
            self.frame(Duration::MAX);
            self.deliver();
        }
    }

    /// Solves everything that is left. Takes long: not for the thread that
    /// draws the frames, which gives a clone away and takes it back with
    /// [`Self::adopt`].
    pub fn settle(&mut self) {
        while !self.settled() {
            self.frame(Duration::MAX);
        }
    }

    /// Takes the maps of a settled clone. Whatever changed here since it was
    /// made is left to solve again.
    pub fn adopt(&mut self, solved: Self) {
        let now = std::mem::replace(self, solved);
        if let Some((direction, color, sky)) = now.daylight {
            self.set_window_daylight(direction, color, sky);
        }
        self.set_dark_lot(now.dark_lot);
        self.set_gone(&now.gone.into_iter().collect::<Vec<_>>());
        let gain = |effects: &BTreeMap<u32, weather::Effect>, room| {
            effects.get(&room).map_or(1., |effect| effect.gain)
        };
        for room in self.levels.iter_mut().flat_map(|level| &mut level.rooms) {
            if !room.sunny
                && room.phase == Phase::Done
                && gain(&self.effects, room.id) != gain(&now.effects, room.id)
            {
                room.phase = Phase::Relighting;
            }
        }
        self.effects = now.effects;
        self.set_shown_level(now.shown);
    }

    /// Lights the rooms of a rebuilt lot as the frames asked of the old one,
    /// and keeps the light of the storeys that the edit left alone.
    pub fn follow(&mut self, mut old: Self) {
        old.deliver();
        if let Some((direction, color, sky)) = old.daylight {
            self.set_window_daylight(direction, color, sky);
        }
        self.set_dark_lot(old.dark_lot);
        self.set_gone(&old.gone.into_iter().collect::<Vec<_>>());
        self.foggy = old.foggy;
        self.effects = old.effects;
        self.set_shown_level(old.shown);
        for (at, old) in old.levels.into_iter().enumerate() {
            let Some(level) = self.levels.get_mut(at) else {
                break;
            };
            let sunny = |level: &LevelJob| -> Vec<_> {
                level
                    .rooms
                    .iter()
                    .map(|room| (room.id, room.sunny))
                    .collect()
            };
            if level.input == old.input && sunny(level) == sunny(&old) {
                *level = old;
            }
        }
    }

    /// Lightmap texture `k` (0 walls, 1 floors, 2 ceilings, 3 near lights)
    /// of `level` at `detail` and its row length.
    pub fn texture(&self, level: usize, detail: usize, k: usize) -> (&[u32], usize) {
        let job = &self.levels[level];
        (&job.textures[detail][k], job.stride(detail, k))
    }

    /// The four directional light maps of `level`, 64 × 64 texels each,
    /// once the solver has been active.
    pub fn basis_maps(&self, level: usize) -> Option<&BasisMaps> {
        self.levels[level].basis.as_ref()
    }

    /// Wall parts of `level` that hold texels in the wall pool of `detail`,
    /// with their room. Each part's `details[detail].rect` is its block in the pool
    /// texture `texture(level, detail, 0)` ([`POOL_SIZES`]`[detail]`).
    /// A full pool starts over from the first strip. Lighting changes on
    /// unchanged geometry reuse the same allocation.
    pub fn wall_parts(
        &self,
        level: usize,
        detail: usize,
    ) -> impl Iterator<Item = (u32, &WallPart)> {
        self.levels
            .get(level)
            .into_iter()
            .flat_map(|job| job.rooms.iter())
            .flat_map(move |room| {
                room.walls
                    .get(detail)
                    .into_iter()
                    .flatten()
                    .map(move |part| (room.id, part))
            })
    }

    /// Texel origins of the four triangles of cell `(x, z)` of `level`
    /// (`[u, v]` at four texels a cell, as the floor cursor laid them out).
    /// A plain cell has `[4x, 4z]` for all four; triangles split from it
    /// by walls get blocks in the right half of the double-width floor map.
    /// The floor passes of a detail with `t` texels a cell use `[t·x, t·z]`
    /// for plain cells and these origins for split ones.
    pub fn floor_texels(&self, level: usize, x: u32, z: u32) -> Option<[[u16; 2]; 4]> {
        let job = self.levels.get(level)?;
        let [w, d] = job.input.size;
        if x >= w || z >= d {
            return None;
        }
        job.floor[(z * w + x) as usize].map(|cell| cell.texels)
    }

    /// The detail last applied to room `room` of `level` (its lightmaps are
    /// in `texture(level, detail, k)`), or `None` before the first apply.
    pub fn applied_detail(&self, level: usize, room: u32) -> Option<usize> {
        self.levels
            .get(level)?
            .rooms
            .iter()
            .find(|r| r.id == room)?
            .applied
            .as_ref()
            .map(|result| result.detail)
    }

    /// The highest detail applied to any room of `level`.
    pub fn level_detail(&self, level: usize) -> Option<usize> {
        self.levels
            .get(level)?
            .rooms
            .iter()
            .filter_map(|r| r.applied.as_ref().map(|result| result.detail))
            .max()
    }

    /// Finest atlas already applied to all indoor rooms on this level. The street
    /// can be refined independently and has no texels for those rooms.
    pub fn interior_detail(&self, level: usize) -> Option<usize> {
        self.levels
            .get(level)?
            .rooms
            .iter()
            .filter(|room| !room.sunny)
            .map(|room| room.applied.as_ref().map(|result| result.detail))
            .min()
            .flatten()
    }

    /// Number of solved levels; level indices run `0..level_count()`.
    pub fn level_count(&self) -> usize {
        self.levels.len()
    }

    /// The lot level (`LevelInput::level`) of solver index `index`.
    pub fn lot_level(&self, index: usize) -> Option<i32> {
        self.levels.get(index).map(|job| job.input.level)
    }

    /// The solver index of lot level `level`.
    pub fn level_index(&self, level: i32) -> Option<usize> {
        self.levels.iter().position(|job| job.input.level == level)
    }

    /// Lot-to-world matrix of solver `index` (three axes, then the
    /// translation). Wall part starts and directions are already in world
    /// space through it; floor texels are in lot cells.
    pub fn lot_to_world(&self, index: usize) -> Option<[V3; 4]> {
        self.levels.get(index).map(|job| job.input.matrix)
    }

    /// Change counter of solver `index` for GPU uploads. The last solve must
    /// invalidate the previous maps when its message arrives a frame later.
    pub fn generation(&self, index: usize) -> Option<u64> {
        self.levels.get(index).map(|job| job.generation)
    }

    /// Ambient colour of room `room` on `level` at the last applied detail.
    /// Sunny rooms and unknown rooms have none.
    pub fn room_ambient(&self, level: usize, room: u32) -> Option<V3> {
        let room = self
            .levels
            .get(level)?
            .rooms
            .iter()
            .find(|r| r.id == room)?;
        room.applied.as_ref()?.ambient
    }

    /// Room number and sunny flag for the sector under a model's centre in
    /// solver space. A centre on either diagonal belongs to the Z sector,
    /// including the exact centre, which belongs to the negative Z sector.
    pub fn object_light_room(&self, level: usize, [x, z]: [f32; 2]) -> Option<(u32, bool)> {
        let level = self.levels.get(level)?;
        let [width, depth] = level.input.size;
        if !(0.0..width as f32).contains(&x) || !(0.0..depth as f32).contains(&z) {
            return None;
        }
        let index = z as usize * width as usize + x as usize;
        let cell = level.floor.get(index)?.as_ref()?;
        let [dx, dz] = [x.fract() - 0.5, z.fract() - 0.5];
        let sector = if dx.abs() > dz.abs() {
            if dx > 0. {
                1
            } else {
                3
            }
        } else if dz > 0. {
            2
        } else {
            0
        };
        Some((cell.cell.rooms[sector], cell.sunny[sector]))
    }

    /// Minimum shader light at a model's centre in solver space, once the room
    /// has been applied. The owner id distinguishes a lamp from the objects it lights.
    pub fn object_light(
        &self,
        level: usize,
        room: u32,
        center: V3,
        owner: Option<u64>,
    ) -> Option<InteriorObjectLight> {
        let level = self.levels.get(level)?;
        let job = level.rooms.iter().find(|r| r.id == room && !r.sunny)?;
        let result = job.applied.as_ref()?;
        let mut object = object_lighting(
            &result.lights,
            &result.occluders,
            center,
            owner,
            &self.no_light,
        );
        object.direct = object.direct.map(|v| v * result.gain);
        object.ambient = object.ambient.map(|v| v * result.gain);
        Some(object)
    }
}

/// Room state the ambient reads besides the lights.
#[derive(Clone, Copy, Debug)]
struct AmbientState {
    foggy: bool,
    dark_lot: bool,
    gain: f32,
}

impl LevelJob {
    fn new(input: LevelInput, sunny: &BTreeSet<u32>) -> Self {
        let mut input = input;
        let [w, d] = input.size;
        // A cell with a room that is not sunny gets the floor and ceiling
        // bits `0x600` in every layer.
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
                basis: false,
                walls: Default::default(),
            })
            .collect();
        // Allocate triangle texels with the cursor in record `+0x1E0`.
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
            .map(Arc::new)
        });
        Self {
            input,
            rooms,
            pools: std::array::from_fn(WallTexelPool::new),
            floor,
            textures,
            basis: None,
            generation: 0,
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

    /// Run the lighting stages for room `r` at `detail`. Preparation and
    /// step 0 precede the wall pass in step 2 and the floor passes in
    /// steps 3–7.
    fn solve(
        &mut self,
        r: usize,
        detail: usize,
        active: bool,
        state: AmbientState,
        gone: &BTreeSet<u64>,
    ) -> RoomLighting {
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
        let placed = &mut self.rooms[r].walls[detail];
        let mut block = 0;
        for part in &mut parts {
            if part.takes_texels(sunny) {
                // Room geometry is immutable. Reallocating for every sky change
                // would wrap the pool over rooms that are not being relit.
                if let Some(previous) = placed.get(block) {
                    part.details = previous.details;
                } else {
                    part.place(&mut self.pools);
                    placed.push(*part);
                }
                block += 1;
            }
            if part.layers[0] {
                let skip = part.skippable(&mut seen, corner, size);
                walls.push(part.occluder(!skip, m));
            }
        }
        count_junctions(&mut walls);
        let stands = |owner: Option<u64>| !owner.is_some_and(|owner| gone.contains(&owner));
        let lights = self.input.lights.get(&id).into_iter().flatten();
        let lights: Vec<_> = lights
            .filter(|light| stands(light.state.owner))
            .copied()
            .collect();
        let lights = lights.as_slice();
        let clusters = self.input.clusters.get(&id).into_iter().flatten();
        let clusters: Vec<_> = clusters
            .filter(|cluster| stands(cluster.owner))
            .cloned()
            .collect();
        let clusters = clusters.as_slice();
        mark_near_cells(
            &mut self.floor,
            [w, d],
            id,
            corner,
            size,
            clusters,
            &self.input.occluders,
        );
        let threshold = DETAILS[detail].light_threshold();
        // Step 0: an active solver makes its directional maps; the room
        // ambient and brightness scale of a room that is not sunny.
        if active && self.basis.is_none() {
            self.basis = Some(basis_maps());
        }
        let ambient_room = AmbientRoom {
            foggy: state.foggy,
            dark_lot: state.dark_lot,
            threshold,
        };
        let (color, room_scale) = if sunny {
            ([0.0; 3], 1.0)
        } else {
            let cells = &self.input.cells;
            let samples = (0..size[0]).step_by(2).flat_map(|x| {
                (0..size[1]).step_by(2).filter_map(move |z| {
                    let at = [corner[0] + x, corner[1] + z];
                    let cell = cells.get((at[1] * w + at[0]) as usize).copied().flatten()?;
                    let triangles = cell.rooms.iter().filter(|&&room| room == id).count() as u32;
                    Some(AmbientCell {
                        at,
                        height: cell.height,
                        triangles,
                    })
                })
            });
            let a = room_ambient(ambient_room, lights, RoomLight::color, samples, &parts, m);
            (a.color.map(|v| v * state.gain), a.scale * state.gain)
        };
        if !sunny && active {
            self.rooms[r].basis = true;
        }
        let room = RoomPass {
            lights,
            occluders: RoomOccluders {
                walls: &walls,
                soft: DETAILS[detail].second_flag,
                clusters,
                objects: &self.input.occluders,
            },
            threshold,
            sunny,
            scale: room_scale,
            detail,
        };
        // The ambient records: the lowest floor of the solver and the room
        // colour.
        let base = self
            .floor
            .iter()
            .flatten()
            .map(|c| c.cell.height)
            .fold(BASE_HEIGHT_START, |m, h| if m > h { h } else { m })
            + self.input.origin_y;
        let ambient = PassAmbient {
            height: base,
            color: Some(color),
        };
        let wall_stride = self.stride(detail, 0);
        light_walls(
            &parts,
            room,
            ambient,
            Arc::make_mut(&mut self.textures[detail][0]).as_mut_slice(),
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
                Arc::make_mut(&mut self.textures[detail][k]).as_mut_slice(),
                stride,
            );
        }
        // Step 7, directional maps: one texel per room cell of the frame.
        if self.rooms[r].basis {
            if let Some(maps) = self.basis.as_mut() {
                for x in rect[0]..=rect[2] {
                    for z in rect[1]..=rect[3] {
                        let Some(cell) = tile(x, z) else { continue };
                        if !cell.cell.in_room(id) {
                            continue;
                        }
                        write_basis_cell(
                            maps,
                            lights,
                            RoomLight::origin,
                            [x as u32, z as u32],
                            cell.cell.height,
                            m,
                        );
                    }
                }
            }
        }
        RoomLighting {
            detail,
            gain: state.gain,
            ambient: (!sunny).then_some(color),
            lights: if sunny { Vec::new() } else { lights.to_vec() },
            occluders: walls,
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

/// Lightmap texels along one cell edge at `detail` (1, 2 or 4).
pub fn texels_per_cell(detail: usize) -> u32 {
    DETAILS.get(detail).map_or(0, |d| d.texels_per_cell)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lot_lighting::GLOBAL_DETAIL;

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
    fn live_room_markers_relight_their_room_and_clear_without_a_reload() {
        let mut job = LotLightingJob::new(vec![level(0, [3; 4])], &BTreeSet::new(), 0, false, 0);
        for _ in 0..=START_POLLS + 4 {
            job.frame(Duration::MAX);
        }
        let ambient = job.room_ambient(0, 3).unwrap();
        let marker = crate::lot_weather::Room {
            id: 3,
            fog: 1,
            ..Default::default()
        };
        job.set_room_effects(&[marker], 0., 0);
        assert!(!job.settled());
        job.frame(Duration::MAX);
        job.frame(Duration::MAX);
        assert_eq!(
            job.room_ambient(0, 3),
            Some(ambient.map(|v| v * crate::lot_lighting_ambient::FOG_BRIGHTNESS))
        );
        job.set_room_effects(&[marker], 1., 0);
        assert!(job.settled());
        job.set_room_effects(&[], 2., 0);
        job.frame(Duration::MAX);
        job.frame(Duration::MAX);
        assert_eq!(job.room_ambient(0, 3), Some(ambient));
    }

    /// Room 3 with a window to the sky, below room 5 without one.
    fn window_job() -> LotLightingJob {
        use crate::lot_lighting::{Light, LightState, Window};
        let axes = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let position = [1., 1.5, 2.];
        let window = Window {
            position,
            axes,
            half: [1.; 2],
            area: 4.,
            shaft: 0.,
            color: [0.7; 3],
            gain: 1.,
            enabled: true,
            circle: false,
            sun: WindowSun::new(axes, [0., 1., 0.], [1.; 3], [0.8, 0.5, 0.2], None, false),
        };
        let light = RoomLight {
            light: Light {
                position,
                intensity: 1.,
                gain: 1.,
                color: [1.; 3],
            },
            shape: LightShape::Window(window, false),
            state: LightState::new(7, [1.; 3], true),
        };
        let mut lit = level(0, [3; 4]);
        lit.lights.insert(3, vec![light]);
        let levels = vec![lit, level(1, [5; 4])];
        LotLightingJob::new(levels, &BTreeSet::new(), 0, true, GLOBAL_DETAIL)
    }

    #[test]
    fn a_clone_solved_elsewhere_brings_the_same_maps_at_once() {
        let maps = |job: &LotLightingJob| {
            [0, 1].map(|level| [0, 1, 2, 3].map(|k| job.texture(level, 2, k).0.to_vec()))
        };
        let mut by_frames = window_job();
        for _ in 0..START_POLLS + 4 {
            by_frames.frame(Duration::MAX);
        }
        assert!(by_frames.settled());
        let mut job = window_job();
        let mut solved = job.clone();
        solved.settle();
        assert_eq!(job.applied_detail(0, 3), None);
        job.adopt(solved);
        assert!(job.settled());
        assert_eq!(job.applied_detail(0, 3), Some(2));
        assert!(maps(&job) == maps(&by_frames));
        // Maps that nobody writes to are not copied with the job.
        let copy = job.clone();
        assert_eq!(
            copy.texture(0, 2, 0).0.as_ptr(),
            job.texture(0, 2, 0).0.as_ptr()
        );
    }

    #[test]
    fn an_edit_keeps_the_light_of_the_other_storeys_and_no_room_goes_dark() {
        let mut old = window_job();
        old.set_dark_lot(true);
        old.settle();
        // The edit moves the room of the upper storey.
        let mut lower = window_job();
        lower.levels.truncate(1);
        let lower = lower.levels.remove(0).input;
        let edited = || {
            let levels = vec![lower.clone(), level(1, [6, 6, 5, 5])];
            LotLightingJob::new(levels, &BTreeSet::new(), 1, true, GLOBAL_DETAIL)
        };
        let mut job = edited();
        job.follow(old.clone());
        assert_eq!(job.applied_detail(0, 3), Some(2));
        assert_eq!(
            job.texture(0, 2, 0).0.as_ptr(),
            old.texture(0, 2, 0).0.as_ptr()
        );
        assert_eq!(job.applied_detail(1, 6), None);
        job.light_every_room();
        assert_eq!(job.applied_detail(1, 5), Some(0));
        assert_eq!(job.applied_detail(1, 6), Some(0));
        assert_eq!(job.applied_detail(0, 3), Some(2));
        // The rest of the work leads to the light of a new opening.
        job.settle();
        let mut opened = edited();
        opened.set_dark_lot(true);
        opened.set_shown_level(0);
        opened.settle();
        for detail in 0..3 {
            for map in 0..4 {
                let map = |job: &LotLightingJob| job.texture(1, detail, map).0.to_vec();
                assert!(map(&job) == map(&opened));
            }
        }
        assert_eq!(job.room_ambient(1, 6), opened.room_ambient(1, 6));
    }

    #[test]
    fn what_changed_while_a_clone_was_solved_is_solved_afterwards() {
        let foggy = crate::lot_weather::Room {
            id: 5,
            fog: 1,
            ..Default::default()
        };
        let sky = Some([[1., 0., 0.]; 2]);
        let change = |job: &mut LotLightingJob| {
            job.set_window_daylight([0., 1., 0.], [1.; 3], sky);
            job.set_room_effects(&[foggy], 0., 0);
            job.set_dark_lot(true);
        };
        let mut expected = window_job();
        change(&mut expected);
        expected.settle();

        let mut job = window_job();
        let mut solved = job.clone();
        change(&mut job);
        solved.settle();
        let first = solved.room_ambient(0, 3);
        job.adopt(solved);
        assert!(!job.settled());
        assert_eq!(
            job.room_ambient(0, 3),
            first,
            "the old light stays meanwhile"
        );
        let mut solved = job.clone();
        solved.settle();
        job.adopt(solved);
        assert!(job.settled());
        for (level, room) in [(0, 3), (1, 5)] {
            assert_eq!(
                job.room_ambient(level, room),
                expected.room_ambient(level, room)
            );
        }
        assert_ne!(job.room_ambient(0, 3), first);

        // A floor opened meanwhile keeps its place in the queue.
        let mut job = LotLightingJob::new(
            vec![level(0, [3; 4]), level(1, [5; 4])],
            &BTreeSet::new(),
            0,
            true,
            GLOBAL_DETAIL,
        );
        let mut solved = job.clone();
        job.set_shown_level(1);
        solved.settle();
        let coarse = solved.applied_detail(1, 5);
        job.adopt(solved);
        assert!(!job.settled());
        job.settle();
        assert!(job.applied_detail(1, 5) > coarse);
    }

    /// The streams of the lot keep a lamp that scripts destroyed or that was
    /// sold, so the job has to hear of it.
    #[test]
    fn a_lamp_that_is_gone_takes_its_light_along_until_it_is_back() {
        use crate::lot_lighting::{Light, LightState};
        let lamp = |owner| RoomLight {
            light: Light {
                position: [1., 2., 1.],
                intensity: 20.,
                gain: 1.,
                color: [1.; 3],
            },
            state: LightState {
                owner: Some(owner),
                ..LightState::new(3, [1.; 3], true)
            },
            shape: LightShape::BareBulb,
        };
        let job = |lamps: &[u64], tables: &[u64]| {
            let [mut input, other] = [level(0, [3; 4]), level(1, [5; 4])];
            let lamps: Vec<_> = lamps.iter().map(|&owner| lamp(owner)).collect();
            input.lights = BTreeMap::from([(3, lamps)]);
            for &owner in tables {
                let table = ObjectOccluder::rect(
                    [1., 1., 1.],
                    [0., 1., 0.],
                    [1., 0., 0.],
                    [0., 0., 1.],
                    0.,
                    input.matrix,
                );
                input.occluders.push(table);
                let members = vec![input.occluders.len() - 1];
                let cluster = OccluderCluster {
                    owner: Some(owner),
                    ..OccluderCluster::new(&input.occluders, members)
                };
                input.clusters.entry(3).or_default().push(cluster);
            }
            LotLightingJob::new(vec![input, other], &BTreeSet::new(), 0, true, GLOBAL_DETAIL)
        };
        let picture = |job: &LotLightingJob| {
            // The views read the maps of the walls, the floors and the ceilings.
            let maps: Vec<_> = (0..3).map(|k| job.texture(0, 2, k).0.to_vec()).collect();
            (maps, job.room_ambient(0, 3))
        };
        let settled = |mut job: LotLightingJob| {
            job.settle();
            picture(&job)
        };
        let whole = settled(job(&[11, 12], &[13]));
        let mut open = job(&[11, 12], &[13]);
        assert_eq!(open.owners(), [11, 12, 13]);
        open.settle();
        let elsewhere = open.generation(1);
        for (gone, lamps, tables) in [
            (&[11][..], &[12][..], &[13][..]),
            (&[13], &[11, 12], &[]),
            (&[11, 12, 13], &[], &[]),
        ] {
            open.set_gone(gone);
            assert!(!open.settled());
            open.settle();
            assert!(picture(&open) == settled(job(lamps, tables)), "{gone:?}");
            assert!(picture(&open) != whole, "{gone:?}");
            open.set_gone(gone);
            assert!(open.settled(), "the same list is no work");
        }
        // The rebuilt building of an edit reads the same streams.
        let mut rebuilt = job(&[11, 12], &[13]);
        rebuilt.follow(open.clone());
        rebuilt.settle();
        assert!(picture(&rebuilt) == picture(&open));
        // A sale while a clone was solved is solved afterwards.
        let mut solved = job(&[11, 12], &[13]);
        solved.settle();
        open.adopt(solved);
        assert!(!open.settled());
        open.settle();
        assert!(picture(&open) == picture(&rebuilt));
        // Undo.
        open.set_gone(&[]);
        open.settle();
        assert!(picture(&open) == whole);
        rebuilt.set_gone(&[]);
        assert_eq!(rebuilt.generation(1), elsewhere, "other rooms stay");
    }

    #[test]
    fn dark_lot_relights_the_indoor_room_once_and_restores_its_ambient() {
        let mut job = LotLightingJob::new(
            vec![level(0, [3; 4]), level(1, [5; 4])],
            &BTreeSet::from([5]),
            1,
            false,
            0,
        );
        for _ in 0..=START_POLLS + 4 {
            job.frame(Duration::MAX);
        }
        assert!(job.settled());
        let ambient = job.room_ambient(0, 3).unwrap();
        let generation = job.generation(1);
        job.set_dark_lot(true);
        assert!(!job.settled());
        assert_eq!(job.room_ambient(0, 3), Some(ambient));
        job.frame(Duration::MAX);
        job.frame(Duration::MAX);
        assert_ne!(job.room_ambient(0, 3), Some(ambient));
        job.set_dark_lot(true);
        assert!(job.settled());
        job.set_dark_lot(false);
        job.frame(Duration::MAX);
        job.frame(Duration::MAX);
        assert_eq!(job.room_ambient(0, 3), Some(ambient));
        assert_eq!(job.generation(1), generation);
    }

    #[test]
    fn object_light_uses_the_owners_floor_and_sector_before_the_first_solve() {
        let mut bottom = level(-1, [5; 4]);
        bottom.cells[1] = None;
        let job = LotLightingJob::new(
            vec![bottom, level(1, [0, 7, 4, 3])],
            &BTreeSet::from([7]),
            1,
            true,
            0,
        );
        let below = job.level_index(-1).unwrap();
        let above = job.level_index(1).unwrap();
        assert_eq!(job.object_light_room(below, [0.8, 0.5]), Some((5, false)));
        assert_eq!(job.object_light_room(below, [1.8, 0.5]), None);
        assert_eq!(job.object_light_room(above, [0.8, 0.5]), Some((7, true)));
        assert_eq!(job.object_light_room(above, [0.5, 0.5]), Some((0, true)));
        assert_eq!(job.object_light_room(above, [0.25, 0.75]), Some((4, false)));
        assert_eq!(job.object_light_room(above, [0.1, 0.5]), Some((3, false)));
        assert_eq!(job.object_light_room(above, [-0.1, 0.5]), None);
        assert_eq!(job.object_light_room(above, [0.5, f32::NAN]), None);
        assert_eq!(job.object_light_room(above, [0.5, 2.0]), None);
        assert_eq!(job.object_light_room(2, [0.5, 0.5]), None);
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
        job.solve(
            0,
            0,
            true,
            AmbientState {
                foggy: false,
                gain: 1.,
                dark_lot: false,
            },
            &BTreeSet::new(),
        );
        let near: Vec<bool> = job
            .floor
            .iter()
            .map(|tile| tile.is_some_and(|t| t.near_light))
            .collect();
        let expected: Vec<bool> = (0..16).map(|i| i % 4 >= 2 && i / 4 >= 2).collect();
        assert_eq!(near, expected);
    }

    #[test]
    fn active_solvers_fill_directional_maps_for_rooms_that_are_not_sunny() {
        let sunny = BTreeSet::new();
        let mut job = LotLightingJob::new(
            vec![level(0, [3, 3, 0, 0]), level(1, [4; 4])],
            &sunny,
            0,
            true,
            crate::lot_lighting::GLOBAL_DETAIL,
        );
        assert!(job.basis_maps(0).is_none());
        while job.readiness() != Status::Complete {
            job.frame(Duration::MAX);
        }
        let maps = job.basis_maps(0).expect("active solver maps");
        // Room 3 has no lights: its cells are black and opaque.
        assert!(maps
            .iter()
            .all(|map| map[0] == 0xFF00_0000 && map[1] == 0xFF00_0000));
        assert!(maps.iter().all(|map| map[64] == 0xFF00_0000));
        assert!(maps.iter().all(|map| map[2] == 0));

        let inactive = LotLightingJob::new(vec![level(0, [3; 4])], &sunny, 0, false, 2);
        assert!(inactive.basis_maps(0).is_none());
    }

    #[test]
    fn a_level_without_tiles_or_above_the_shown_one_does_not_wait() {
        let sunny = BTreeSet::new();
        let mut empty = level(0, [0; 4]);
        empty.cells = vec![None; 4];
        let job = LotLightingJob::new(vec![empty, level(2, [5; 4])], &sunny, 0, false, 0);
        assert_eq!(job.readiness(), Status::Complete);
    }

    #[test]
    fn the_last_solve_reaches_the_renderer_on_the_following_frame() {
        let mut job = LotLightingJob::new(vec![level(0, [7; 4])], &BTreeSet::new(), 0, true, 0);
        for _ in 0..=START_POLLS {
            job.frame(Duration::MAX);
        }
        let written = job.generation(0);
        assert_eq!(job.applied_detail(0, 7), None);
        assert_eq!(job.room_ambient(0, 7), None);
        job.frame(Duration::ZERO);
        assert!(job.generation(0) > written);
        assert_eq!(job.applied_detail(0, 7), Some(0));
        assert_eq!(job.room_ambient(0, 7), Some([0.15, 0.15, 0.3]));
        let applied = job.generation(0);
        job.frame(Duration::MAX);
        assert_eq!(job.generation(0), applied);
    }

    #[test]
    fn object_light_uses_sources_at_the_mesh_center_and_skips_its_own_lamp() {
        use crate::lot_lighting::{Light, LightState};

        let mut input = level(0, [7; 4]);
        let light = RoomLight {
            light: Light {
                position: [1., 2., 1.],
                intensity: 20.,
                gain: 0.5,
                color: [0.5, 0.25, 0.],
            },
            state: LightState {
                owner: Some(11),
                ..LightState::new(3, [1., 0.5, 0.], true)
            },
            shape: LightShape::BareBulb,
        };
        input.lights.insert(7, vec![light]);
        let mut job = LotLightingJob::new(vec![input], &BTreeSet::new(), 0, true, 0);
        let center = [1.; 3];
        assert!(job.object_light(0, 7, center, None).is_none());
        for _ in 0..START_POLLS + 2 {
            job.frame(Duration::MAX);
        }
        let object = job.object_light(0, 7, center, Some(12)).unwrap();
        let red = 20. * 0.5 * 0.075 * 4.2 * 4.2 * 0.05;
        let near =
            |v: f32, expected: f32| assert!((v - expected).abs() < 1e-5, "{v} vs {expected}");
        near(object.direction[1], 1.);
        near(object.direct[0], red * 0.2);
        near(object.direct[1], red * 0.1);
        near(object.ambient[0], 0.1 + red * (0.3 + 0.125));
        near(object.ambient[2], 0.1);
        let lamp = job.object_light(0, 7, center, Some(11)).unwrap();
        assert_eq!(lamp.ambient, [0.5, 0.25, 0.]);
        assert_eq!(lamp.direct, [0.; 3]);
        let close = job.object_light(0, 7, [1., 1.95, 1.], None).unwrap();
        near(close.direct[0], 0.3);
        near(close.ambient[0], 0.4);
        near(close.direct[1], 0.15);
        let far = job.object_light(0, 7, [1., -20., 1.], None).unwrap();
        assert_eq!(far.direct, [0.; 3]);
        assert_eq!(far.ambient, [0.; 3]);
        assert!(job.object_light(0, 8, center, None).is_none());
    }

    #[test]
    fn a_wall_replaces_the_blocked_lamp_with_the_dim_room_rig() {
        use crate::lot_lighting::{Light, LightState};

        let lights = [RoomLight {
            light: Light {
                position: [1., 1., 1.5],
                intensity: 20.,
                gain: 1.,
                color: [1.; 3],
            },
            state: LightState::new(3, [1.; 3], true),
            shape: LightShape::BareBulb,
        }];
        let rig = [RigLight {
            direction: [0., 1., 0.],
            color: [1., 0., 0.],
        }];
        let mut wall = WallOccluder::new(
            0,
            [0, 1],
            2,
            0.,
            level(0, [1; 4]).matrix,
            [0., 0., 1.],
            false,
            false,
        );
        let center = [1., 1., 0.5];
        let dim = object_lighting(&lights, &[wall], center, None, &rig);
        let red = 4.2 * 0.05;
        assert!((dim.direction[1] - 1.).abs() < 1e-5);
        assert!((dim.direct[0] - red * 0.2).abs() < 1e-5);
        assert!((dim.ambient[0] - 0.1 - red * 0.425).abs() < 1e-5);
        assert_eq!(dim.ambient[1], 0.1);
        wall.skippable = true;
        let bright = object_lighting(&lights, &[wall], center, None, &rig);
        assert!((bright.direction[2] - 1.).abs() < 1e-5);
        assert!(bright.direct[1] > 0.2);
    }

    #[test]
    fn exposing_another_floor_resumes_only_its_missing_detail() {
        let mut job = LotLightingJob::new(
            vec![level(-1, [7; 4]), level(0, [8; 4])],
            &BTreeSet::new(),
            0,
            true,
            2,
        );
        for _ in 0..16 {
            job.frame(Duration::MAX);
        }
        assert!(job.settled());
        assert_eq!(job.interior_detail(0), Some(0));
        let upstairs = job.generation(1);
        job.set_shown_level(-1);
        assert_eq!(job.readiness(), Status::Complete);
        assert!(!job.settled());
        job.frame(Duration::MAX);
        job.set_shown_level(0);
        job.frame(Duration::MAX);
        assert!(job.settled());
        assert_eq!(job.interior_detail(0), Some(1));
        job.set_shown_level(-1);
        job.frame(Duration::MAX);
        assert!(!job.settled());
        job.frame(Duration::MAX);
        assert!(job.settled());
        assert_eq!(job.interior_detail(0), Some(2));
        assert_eq!(job.generation(1), upstairs);
    }

    #[test]
    fn level_accessors_map_lot_levels_and_count_solves() {
        let sunny = BTreeSet::new();
        let mut job = LotLightingJob::new(
            vec![level(0, [3; 4]), level(1, [4; 4])],
            &sunny,
            0,
            true,
            crate::lot_lighting::GLOBAL_DETAIL,
        );
        assert_eq!(job.level_count(), 2);
        assert_eq!(job.lot_level(1), Some(1));
        assert_eq!(job.level_index(1), Some(1));
        assert_eq!(job.level_index(7), None);
        assert!(job.lot_to_world(0).is_some());
        assert_eq!(job.generation(0), Some(0));
        while job.readiness() != Status::Complete {
            job.frame(Duration::MAX);
        }
        assert!(job.generation(0).unwrap() > 0);
    }

    #[test]
    fn layout_accessors_report_texels_details_and_wall_blocks() {
        let sunny = BTreeSet::new();
        let mut job = LotLightingJob::new(
            vec![level(0, [3; 4])],
            &sunny,
            0,
            true,
            crate::lot_lighting::GLOBAL_DETAIL,
        );
        assert_eq!(job.applied_detail(0, 3), None);
        for _ in 0..64 {
            job.frame(Duration::MAX);
        }
        assert_eq!(job.readiness(), Status::Complete);
        assert_eq!(job.applied_detail(0, 3), Some(2));
        assert_eq!(job.level_detail(0), Some(2));
        assert_eq!(job.applied_detail(0, 9), None);
        assert_eq!(job.floor_texels(0, 1, 1), Some([[4, 4]; 4]));
        assert_eq!(job.floor_texels(0, 2, 0), None);
        assert_eq!(job.floor_texels(1, 0, 0), None);
        assert_eq!([0, 1, 2, 3].map(texels_per_cell), [1, 2, 4, 0]);
        for (detail, &[pw, ph]) in POOL_SIZES.iter().enumerate() {
            for (room, part) in job.wall_parts(0, detail) {
                assert_eq!(room, 3);
                let [x0, y0, x1, y1] = part.details[detail].rect;
                assert!(x0 <= x1 && x1 <= pw && y0 <= y1 && y1 <= ph);
            }
        }
    }
}
