//! Light maps of room floors and wall sides and the second UV set that addresses them.
//!
//! On the minimum shader level the original lights room surfaces only from per-level light
//! maps and the room's `InteriorBuildingAmbientColor` (see `docs/formats/lot.md`). The room
//! light solver owns both the texels and their placement in the level atlases; this module
//! reads them through [`LightmapSource`], turns the placement into per-vertex coordinates and
//! switches room surfaces to the light-map shading. [`AmbientOnly`] covers lots without a
//! lighting job.

use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use glam::Vec2;
use oh_render::preview::{
    wgpu, GpuMesh, InteriorLightmapPart, LightmapUse, PreparedMesh, PreviewRenderer,
};

use oh_world::lot_shading::WallShadeBlock;

use super::outer_shading::{self, OuterShading};
use super::structures::{RoomSurfaces, WallSide};

/// `InteriorBuildingAmbientColor` of a room without light sources, linear RGB.
pub(super) const DEFAULT_AMBIENT: [f32; 3] = oh_world::lot_lighting_ambient::AMBIENT_BASE;
/// Fixed-point units of the floor light-map coordinates (the floor vertex shader scales by 1/32768).
pub(super) const FLOOR_UV_UNITS: f32 = 32768.;
/// Fixed-point units of the wall light-map coordinates (the wall vertex shader scales by 1/4096).
pub(super) const WALL_UV_UNITS: f32 = 4096.;
/// Height of the wall span the solver's wall rows cover, in meters.
const STORY: f32 = 3.;

/// Surface atlas of one level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LightmapSurface {
    /// Shared texel pool of every room wall side of the level.
    Walls,
    /// Floor atlas of the rooms.
    Floors,
    /// Floor atlas of the street and the open rooms, which are solved apart.
    OuterFloors,
}

/// One level atlas: ARGB texels (alpha in the top byte), row stride in texels and size.
#[derive(Clone, Copy, Debug)]
pub(super) struct LightmapAtlas<'a> {
    pub(super) texels: &'a [u32],
    pub(super) stride: usize,
    pub(super) size: [u32; 2],
}

/// Block of one wall side in the level's wall pool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WallBlock {
    /// First texel and size of the block, in texels.
    pub(super) origin: [u32; 2],
    pub(super) size: [u32; 2],
    /// Ends of the wall run the block covers, in lot cells.
    pub(super) start: [f32; 2],
    pub(super) end: [f32; 2],
}

/// Room light solver output consumed by the renderer.
///
/// The placement queries mirror the solver's planned `floor_texels`, `wall_parts` and
/// `texels_per_cell`; an adapter over the solver implements this trait.
pub(super) trait LightmapSource {
    fn atlas(&self, level: u32, surface: LightmapSurface) -> Option<LightmapAtlas<'_>>;
    /// Light-map texels per lot cell on the level.
    fn texels_per_cell(&self, level: u32, surface: LightmapSurface) -> u32;
    /// First texel of each of a cell's four floor triangles (toward −Z, +X, +Z and −X).
    /// Unsplit cells share one origin on the cell grid; cells split by diagonal walls get
    /// separate blocks.
    fn floor_texels(
        &self,
        level: u32,
        surface: LightmapSurface,
        cell: [u32; 2],
    ) -> Option<[[u32; 2]; 4]>;
    /// Block of the wall side through `point` (lot cells) running along `direction`.
    fn wall_block(
        &self,
        level: u32,
        point: [f32; 2],
        direction: [f32; 2],
        side: WallSide,
    ) -> Option<WallBlock>;
    /// Light of the lamps on an outer wall, with as many texels as `block` has:
    /// the atlas and the first of them.
    fn outer_wall(
        &self,
        _level: u32,
        _block: &WallShadeBlock,
    ) -> Option<(LightmapAtlas<'_>, [u32; 2])> {
        None
    }
    /// The room's `InteriorBuildingAmbientColor`; `None` falls back to [`DEFAULT_AMBIENT`].
    fn room_ambient(&self, level: u32, room: u32) -> Option<[f32; 3]>;
    /// Change counter of the level's maps; the renderer uploads them again when it moves.
    fn generation(&self, level: u32) -> Option<u64>;
    /// Whether the maps reached the state a still capture should show.
    fn ready(&self) -> bool {
        true
    }
}

/// Stand-in for the solver: one texel per level atlas with no source light and an ambient
/// weight of one, so room surfaces show their diffuse color times [`DEFAULT_AMBIENT`].
pub(super) struct AmbientOnly;

const AMBIENT_ONLY_TEXEL: [u32; 1] = [0xFF00_0000];

impl LightmapSource for AmbientOnly {
    /// Nothing is known of the lamps outdoors.
    fn atlas(&self, _level: u32, surface: LightmapSurface) -> Option<LightmapAtlas<'_>> {
        (surface != LightmapSurface::OuterFloors).then_some(LightmapAtlas {
            texels: &AMBIENT_ONLY_TEXEL,
            stride: 1,
            size: [1, 1],
        })
    }

    fn texels_per_cell(&self, _level: u32, _surface: LightmapSurface) -> u32 {
        0
    }

    fn floor_texels(
        &self,
        _level: u32,
        _surface: LightmapSurface,
        _cell: [u32; 2],
    ) -> Option<[[u32; 2]; 4]> {
        Some([[0, 0]; 4])
    }

    fn wall_block(
        &self,
        _level: u32,
        point: [f32; 2],
        direction: [f32; 2],
        _side: WallSide,
    ) -> Option<WallBlock> {
        let start = Vec2::from_array(point);
        Some(WallBlock {
            origin: [0, 0],
            size: [1, 1],
            start: point,
            end: (start + Vec2::from_array(direction)).to_array(),
        })
    }

    fn room_ambient(&self, _level: u32, _room: u32) -> Option<[f32; 3]> {
        None
    }

    fn generation(&self, _level: u32) -> Option<u64> {
        Some(0)
    }
}

/// Light-map state of an uploaded lot: its rooms and the map generations on the GPU.
#[derive(Debug, Default)]
pub(super) struct UploadedLightmaps {
    pub(super) rooms: LightmapRooms,
    pub(super) shading: OuterShading,
    generations: BTreeMap<u32, Option<u64>>,
}

impl UploadedLightmaps {
    pub(super) fn new(rooms: LightmapRooms, shading: OuterShading) -> Self {
        Self {
            rooms,
            shading,
            generations: BTreeMap::new(),
        }
    }

    /// Retry the same generations if an upload failed.
    pub(super) fn invalidate(&mut self) {
        self.generations.clear();
    }

    /// Records the generations of `levels` in `source` and tells whether any differs from
    /// the ones last recorded, so the maps need another upload.
    pub(super) fn update(
        &mut self,
        levels: impl IntoIterator<Item = u32>,
        source: &dyn LightmapSource,
    ) -> bool {
        let mut changed = false;
        for level in levels {
            let generation = source.generation(level);
            if self.generations.insert(level, generation) != Some(generation) {
                changed = true;
            }
        }
        changed
    }
}

/// Rooms the light-mapped surfaces belong to, for their ambient color.
#[derive(Debug, Default)]
pub(super) struct LightmapRooms {
    size: [u32; 2],
    cells: BTreeMap<u32, Vec<u16>>,
    walls: BTreeMap<u32, [u32; 2]>,
}

impl LightmapRooms {
    pub(super) fn new(rooms: &RoomSurfaces) -> Self {
        let mut cells = rooms.cell_rooms.clone();
        for (level, labels) in &mut cells {
            let interior = rooms.interior_cells.get(level);
            for (index, label) in labels.iter_mut().enumerate() {
                if interior.and_then(|cells| cells.get(index)) != Some(&true) {
                    *label = 0;
                }
            }
        }
        Self {
            size: rooms.size,
            cells,
            walls: rooms.wall_rooms.clone(),
        }
    }

    /// Installed lots use metre cells. Named exterior rooms still use outdoor light.
    pub(super) fn light_at(
        &self,
        level: u32,
        [x, _, z]: [f32; 3],
        source: &dyn LightmapSource,
    ) -> Option<[f32; 3]> {
        let room = self.floor(level, [x, z])?;
        Some(source.room_ambient(level, room).unwrap_or(DEFAULT_AMBIENT))
    }

    pub(super) fn floor(&self, level: u32, [x, z]: [f32; 2]) -> Option<u32> {
        let [width, depth] = self.size;
        if !x.is_finite() || !z.is_finite() {
            return None;
        }
        let (x, z) = (x.floor(), z.floor());
        if x < 0. || z < 0. || x >= width as f32 || z >= depth as f32 {
            return None;
        }
        let room = *self
            .cells
            .get(&level)?
            .get((x as u32 * depth + z as u32) as usize)?;
        (room != 0).then_some(u32::from(room))
    }

    fn wall(&self, wall: u32, side: WallSide) -> Option<u32> {
        let labels = self.walls.get(&wall)?;
        let label = labels[usize::from(side == WallSide::Back)];
        (label != 0).then_some(label)
    }
}

/// Second-UV anchor of one vertex, in lot cells before any translation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum LightmapAnchor {
    #[default]
    None,
    /// Floor point in fractional cells.
    Floor([f32; 2]),
    /// Wall point: the side it faces, its ground point and the wall's unit direction in
    /// cells, and its height above the wall's base in meters.
    Wall {
        side: WallSide,
        point: [f32; 2],
        direction: [f32; 2],
        height: f32,
    },
    /// Point of an outer wall in cells, where it looks to and its height on the lot.
    OuterWall {
        point: [f32; 2],
        normal: [f32; 2],
        height: f32,
    },
}

impl LightmapAnchor {
    /// Anchors a vertex of a wall from `from` to `to` (lot meters) whose base is at `base`.
    pub(super) fn wall(
        position: [f32; 3],
        normal: [f32; 3],
        (from, to): (Vec2, Vec2),
        base: f32,
        cell_size: f32,
    ) -> Self {
        let along = (to - from).normalize_or_zero();
        let point = Vec2::new(position[0], position[2]) / cell_size;
        let facing = Vec2::new(normal[0], normal[2]).dot(along.perp());
        Self::Wall {
            side: if facing >= 0. {
                WallSide::Front
            } else {
                WallSide::Back
            },
            point: point.to_array(),
            direction: along.to_array(),
            height: position[1] - base,
        }
    }
}

/// The cell and floor triangle (toward −Z, +X, +Z or −X) under `point` in fractional cells;
/// a point on the lot's far edge uses the last cell.
fn floor_triangle(lot: [u32; 2], point: Vec2) -> ([u32; 2], usize) {
    let cell: [u32; 2] = std::array::from_fn(|axis| {
        (point[axis].max(0.).floor() as u32).min(lot[axis].saturating_sub(1))
    });
    let local = point - Vec2::new(cell[0] as f32, cell[1] as f32) - Vec2::splat(0.5);
    let quarter = if local.y.abs() >= local.x.abs() {
        if local.y < 0. {
            0
        } else {
            2
        }
    } else if local.x > 0. {
        1
    } else {
        3
    };
    (cell, quarter)
}

/// Stored floor coordinates of `point` (fractional cells) in the block that starts at
/// texel `origin` for `cell`: `t` texels per cell from the block's corner.
fn floor_uv(
    size: [u32; 2],
    t: f32,
    (cell, origin): ([u32; 2], [u32; 2]),
    point: [f32; 2],
) -> [f32; 2] {
    std::array::from_fn(|axis| {
        let texel = origin[axis] as f32 + (point[axis] - cell[axis] as f32) * t;
        (texel / size[axis] as f32 * FLOOR_UV_UNITS).round()
    })
}

/// Stored wall coordinates of a point inside `block` of a pool of `size`.
///
/// This inverts the solver's sampling: column `x` of a block `W` wide holds the point
/// `start + direction · (x + 0.5) / W`, and row `y` of a block `H` high holds the height
/// `3y / H` meters above the floor, written `H − 1 − y` rows below the block's first row.
/// Coordinates are kept inside the outer sample centers so neighboring blocks never bleed in.
fn wall_uv(block: &WallBlock, size: [u32; 2], point: [f32; 2], height: f32) -> [f32; 2] {
    let start = Vec2::from_array(block.start);
    let run = Vec2::from_array(block.end) - start;
    let along = (Vec2::from_array(point) - start).dot(run) / run.length_squared().max(1e-6);
    let [width, rows] = block.size.map(|value| value as f32);
    let u = (along * width).clamp(0.5, width - 0.5);
    let v = (rows - 0.5 - height * rows / STORY).clamp(0.5, rows - 0.5);
    [
        (block.origin[0] as f32 + u) / size[0] as f32,
        (block.origin[1] as f32 + v) / size[1] as f32,
    ]
    .map(|value| (value * WALL_UV_UNITS).round())
}

/// Converts a solver atlas to RGBA8 rows, the order the GPU texture expects.
pub(super) fn rgba_texels(atlas: LightmapAtlas<'_>) -> Result<Vec<[u8; 4]>> {
    let [width, height] = atlas.size.map(|value| value as usize);
    ensure!(
        width > 0
            && height > 0
            && atlas.stride >= width
            && atlas.texels.len() >= atlas.stride * (height - 1) + width,
        "light map is smaller than its size"
    );
    Ok((0..height)
        .flat_map(|y| &atlas.texels[y * atlas.stride..y * atlas.stride + width])
        .map(|&argb| {
            let [b, g, r, a] = argb.to_le_bytes();
            [r, g, b, a]
        })
        .collect())
}

/// What one draw range shows of a building, with its level.
#[derive(Clone, Copy, Debug)]
pub(super) enum LitSurface {
    /// A floor in a room or, with its ID, a side of a wall.
    Room(u32, Option<u32>),
    OuterFloor(u32),
    Roof(u32),
    OuterWall(u32),
}

/// The map that a draw range reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Atlas {
    Solved(LightmapSurface),
    /// One black texel while the lamps outdoors are not solved.
    Dark,
    Roof,
    OuterWalls,
}

/// Light-map coordinates and binding of one draw range.
#[derive(Debug)]
struct PlacedPart {
    corners: Vec<(usize, [f32; 2])>,
    atlas: (u32, Atlas),
    room: Option<u32>,
    uv_scale: f32,
}

fn place_part(
    (anchors, triangles): (&[LightmapAnchor], &[u32]),
    surface: LitSurface,
    (rooms, source): (&LightmapRooms, &dyn LightmapSource),
) -> Option<PlacedPart> {
    let (level, wall, surface) = match surface {
        LitSurface::Room(level, None) => (level, None, LightmapSurface::Floors),
        LitSurface::Room(level, wall) => (level, wall, LightmapSurface::Walls),
        LitSurface::OuterFloor(level) => (level, None, LightmapSurface::OuterFloors),
        LitSurface::Roof(_) | LitSurface::OuterWall(_) => return None,
    };
    let size = source.atlas(level, surface)?.size;
    let t = source.texels_per_cell(level, surface) as f32;
    let mut corners = Vec::with_capacity(triangles.len());
    // Each triangle takes its block from its centroid, so a vertex shared by triangles in
    // different blocks gets the coordinates of the last one.
    for triangle in triangles.as_chunks::<3>().0 {
        let anchors: [LightmapAnchor; 3] =
            std::array::from_fn(|corner| anchors[triangle[corner] as usize]);
        let centroid = |point: &dyn Fn(LightmapAnchor) -> Option<[f32; 2]>| {
            anchors.iter().try_fold(Vec2::ZERO, |sum, &anchor| {
                Some(sum + Vec2::from_array(point(anchor)?) / 3.)
            })
        };
        match wall {
            None => {
                let floor = |anchor| match anchor {
                    LightmapAnchor::Floor(point) => Some(point),
                    _ => None,
                };
                let (cell, quarter) = floor_triangle(rooms.size, centroid(&floor)?);
                let origin = source.floor_texels(level, surface, cell)?[quarter];
                for (&index, &anchor) in triangle.iter().zip(&anchors) {
                    let uv = floor_uv(size, t, (cell, origin), floor(anchor)?);
                    corners.push((index as usize, uv));
                }
            }
            Some(_) => {
                let LightmapAnchor::Wall {
                    side, direction, ..
                } = anchors[0]
                else {
                    return None;
                };
                let ground = |anchor| match anchor {
                    LightmapAnchor::Wall { point, .. } => Some(point),
                    _ => None,
                };
                let center = centroid(&ground)?.to_array();
                let block = source.wall_block(level, center, direction, side)?;
                for (&index, &anchor) in triangle.iter().zip(&anchors) {
                    let LightmapAnchor::Wall { point, height, .. } = anchor else {
                        return None;
                    };
                    corners.push((index as usize, wall_uv(&block, size, point, height)));
                }
            }
        }
    }
    let first = *triangles.first()?;
    let room = match (anchors[first as usize], wall) {
        (LightmapAnchor::Floor(_), None) => {
            let center = triangles.get(..3)?.iter().fold(Vec2::ZERO, |sum, &index| {
                match anchors[index as usize] {
                    LightmapAnchor::Floor(point) => sum + Vec2::from_array(point) / 3.,
                    _ => sum,
                }
            });
            rooms.floor(level, center.to_array())
        }
        (LightmapAnchor::Wall { side, .. }, Some(wall)) => rooms.wall(wall, side),
        _ => None,
    };
    Some(PlacedPart {
        corners,
        atlas: (level, Atlas::Solved(surface)),
        room,
        uv_scale: match surface {
            LightmapSurface::Floors | LightmapSurface::OuterFloors => 1. / FLOOR_UV_UNITS,
            LightmapSurface::Walls => 1. / WALL_UV_UNITS,
        },
    })
}

/// The coordinates of a floor outdoors in its atlas, or the dark until that is solved.
fn place_outer_floor(
    geometry: (&[LightmapAnchor], &[u32]),
    level: u32,
    rooms: &LightmapRooms,
    source: &dyn LightmapSource,
) -> PlacedPart {
    let lit = place_part(geometry, LitSurface::OuterFloor(level), (rooms, source));
    lit.unwrap_or(PlacedPart {
        corners: Vec::new(),
        atlas: (level, Atlas::Dark),
        room: None,
        uv_scale: 1.,
    })
}

/// The coordinates of a roof or an outer wall in the shading map of its level.
fn place_outside(
    (anchors, triangles): (&[LightmapAnchor], &[u32]),
    (level, atlas): (u32, Atlas),
    shading: &OuterShading,
) -> Option<PlacedPart> {
    let anchor = |index: u32| anchors[index as usize];
    let mut corners = Vec::with_capacity(triangles.len());
    match atlas {
        Atlas::Solved(_) | Atlas::Dark => return None,
        Atlas::Roof => {
            let extent = shading.roof(level)?.extent();
            for &index in triangles {
                let LightmapAnchor::Floor(point) = anchor(index) else {
                    return None;
                };
                corners.push((index as usize, point.map(|v| v / extent)));
            }
        }
        Atlas::OuterWalls => {
            let map = shading.walls(level)?;
            for triangle in triangles.as_chunks::<3>().0 {
                let walls = triangle.map(|index| match anchor(index) {
                    LightmapAnchor::OuterWall {
                        point,
                        normal,
                        height,
                    } => Some((point, normal, height)),
                    _ => None,
                });
                let [Some(a), Some(b), Some(c)] = walls else {
                    return None;
                };
                let middle = [0, 1].map(|i| (a.0[i] + b.0[i] + c.0[i]) / 3.);
                let block = outer_shading::wall_block(map, middle, a.1)?;
                for (&index, (point, _, height)) in triangle.iter().zip([a, b, c]) {
                    let uv = outer_shading::wall_uv(map, block, point, height);
                    corners.push((index as usize, uv));
                }
            }
        }
    }
    Some(PlacedPart {
        corners,
        atlas: (level, atlas),
        room: None,
        uv_scale: 1.,
    })
}

/// Whether a roof or an outer wall has its place in the shading maps.
#[cfg(test)]
pub(super) fn shaded(
    geometry: (&[LightmapAnchor], &[u32]),
    surface: Option<LitSurface>,
    shading: &OuterShading,
) -> bool {
    match surface {
        Some(LitSurface::Roof(level)) => {
            place_outside(geometry, (level, Atlas::Roof), shading).is_some()
        }
        Some(LitSurface::OuterWall(level)) => {
            place_outside(geometry, (level, Atlas::OuterWalls), shading).is_some()
        }
        _ => false,
    }
}

/// Size and RGBA8 texels of a map.
type MapTexels = ([u32; 2], Vec<[u8; 4]>);

/// The texels of a map, if it has any.
fn atlas_texels(
    (level, atlas): (u32, Atlas),
    shading: &OuterShading,
    source: &dyn LightmapSource,
) -> Result<Option<MapTexels>> {
    Ok(match atlas {
        Atlas::Solved(surface) => match source.atlas(level, surface) {
            Some(atlas) => Some((atlas.size, rgba_texels(atlas)?)),
            None => None,
        },
        Atlas::Dark => Some(([1, 1], vec![[0; 4]])),
        Atlas::Roof => {
            (shading.roof(level)).map(|map| ([map.side as u32; 2], outer_shading::roof_texels(map)))
        }
        Atlas::OuterWalls => (shading.walls(level))
            .map(|map| (map.size, outer_shading::wall_texels(map, level, source))),
    })
}

/// Computes the stored second UV set of room surfaces, uploads the level atlases they use
/// and switches those draw ranges to the light-map shading.
///
/// A surface keeps the regular interior material when any of its vertices has no placement
/// in the source. The ambient color of a floor range comes from the room under its first
/// triangle.
pub(super) fn upload(
    (device, queue, renderer): (&wgpu::Device, &wgpu::Queue, &PreviewRenderer),
    gpu: &mut GpuMesh,
    (mesh, surfaces, anchors): (&PreparedMesh, &[Option<LitSurface>], &[LightmapAnchor]),
    (rooms, shading, source): (&LightmapRooms, &OuterShading, &dyn LightmapSource),
) -> Result<()> {
    ensure!(
        anchors.len() == mesh.vertices.len() && surfaces.len() == mesh.parts.len(),
        "light-map anchors do not match the mesh"
    );
    let mut uvs = vec![[0.; 2]; anchors.len()];
    let mut atlases = BTreeMap::new();
    let mut images = Vec::new();
    let mut parts = Vec::with_capacity(surfaces.len());
    for (surface, range) in surfaces.iter().zip(&mesh.parts) {
        let triangles = &mesh.triangles[range.start as usize..range.end as usize];
        let geometry = (anchors, triangles);
        let placed = surface.and_then(|surface| match surface {
            LitSurface::Room(..) => place_part(geometry, surface, (rooms, source)),
            LitSurface::OuterFloor(level) => {
                Some(place_outer_floor(geometry, level, rooms, source))
            }
            LitSurface::Roof(level) => place_outside(geometry, (level, Atlas::Roof), shading),
            LitSurface::OuterWall(level) => {
                place_outside(geometry, (level, Atlas::OuterWalls), shading)
            }
        });
        let Some(placed) = placed else {
            parts.push(None);
            continue;
        };
        let lightmap = match atlases.get(&placed.atlas) {
            Some(&index) => index,
            None => {
                let Some((size, texels)) = atlas_texels(placed.atlas, shading, source)? else {
                    parts.push(None);
                    continue;
                };
                images.push(renderer.upload_lightmap(device, queue, size, &texels)?);
                atlases.insert(placed.atlas, images.len() - 1);
                images.len() - 1
            }
        };
        for (index, uv) in placed.corners {
            uvs[index] = uv;
        }
        let ambient = placed
            .room
            .and_then(|room| source.room_ambient(placed.atlas.0, room))
            .unwrap_or(DEFAULT_AMBIENT);
        parts.push(Some(InteriorLightmapPart {
            shows: match placed.atlas.1 {
                Atlas::Solved(LightmapSurface::OuterFloors) | Atlas::Dark => {
                    LightmapUse::OuterFloor
                }
                Atlas::Solved(_) => LightmapUse::Room,
                Atlas::Roof => LightmapUse::Roof,
                Atlas::OuterWalls => LightmapUse::OuterWall,
            },
            lightmap,
            room: placed.room,
            ambient,
            uv_scale: placed.uv_scale,
        }));
    }
    let images: Vec<_> = images.iter().collect();
    renderer.set_mesh_interior_lightmaps(device, gpu, &uvs, &images, &parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Solver double with a linear floor grid of four texels per cell and one wall block.
    struct Grid {
        floor: Vec<u32>,
        walls: Vec<u32>,
        outdoors: bool,
    }

    impl LightmapSource for Grid {
        fn atlas(&self, level: u32, surface: LightmapSurface) -> Option<LightmapAtlas<'_>> {
            let solved = surface != LightmapSurface::OuterFloors || self.outdoors;
            (level == 0 && solved).then(|| match surface {
                LightmapSurface::Floors | LightmapSurface::OuterFloors => LightmapAtlas {
                    texels: &self.floor,
                    stride: 256,
                    size: [256, 128],
                },
                LightmapSurface::Walls => LightmapAtlas {
                    texels: &self.walls,
                    stride: 1024,
                    size: [1024, 512],
                },
            })
        }

        fn texels_per_cell(&self, _level: u32, _surface: LightmapSurface) -> u32 {
            4
        }

        fn floor_texels(
            &self,
            _level: u32,
            _surface: LightmapSurface,
            [x, z]: [u32; 2],
        ) -> Option<[[u32; 2]; 4]> {
            // Cell (7, 7) is split by a diagonal: its +X and +Z triangles use the block at
            // (128, 0) and its −X triangle the next one, one texel inside each.
            Some(if [x, z] == [7, 7] {
                [[28, 28], [129, 1], [129, 1], [135, 1]]
            } else {
                [[4 * x, 4 * z]; 4]
            })
        }

        fn wall_block(
            &self,
            _level: u32,
            point: [f32; 2],
            _direction: [f32; 2],
            side: WallSide,
        ) -> Option<WallBlock> {
            // One wall from (2, 2) to (3, 2); only its front side is in a room.
            (side == WallSide::Front && (point[1] - 2.).abs() < 0.2).then_some(WallBlock {
                origin: [5, 13],
                size: [5, 13],
                start: [2., 2.],
                end: [3., 2.],
            })
        }

        fn room_ambient(&self, _level: u32, room: u32) -> Option<[f32; 3]> {
            (room == 3).then_some([0.2, 0.25, 0.3])
        }

        fn generation(&self, level: u32) -> Option<u64> {
            (level == 0).then_some(1)
        }
    }

    fn grid() -> Grid {
        Grid {
            floor: vec![0; 256 * 128],
            walls: vec![0; 1024 * 512],
            outdoors: false,
        }
    }

    #[test]
    fn floor_coordinates_follow_the_solver_cells_in_32768ths() {
        let uv = |cell, origin, point| floor_uv([256, 128], 4., (cell, origin), point);
        // Cell (3, 5) starts at texel (12, 20); the middle of the cell is two texels in.
        assert_eq!(
            uv([3, 5], [12, 20], [3., 5.]),
            [12. / 256. * 32768., 20. / 128. * 32768.]
        );
        assert_eq!(
            uv([3, 5], [12, 20], [3.5, 5.5]),
            [14. / 256. * 32768., 22. / 128. * 32768.]
        );
        // A split block keeps the cell's texel offsets from its own corner.
        assert_eq!(
            uv([7, 7], [129, 1], [8., 7.5]),
            [133. / 256. * 32768., 3. / 128. * 32768.]
        );
    }

    #[test]
    fn floor_triangles_follow_the_solver_quarters() {
        let at = |x, z| floor_triangle([20, 30], Vec2::new(x, z));
        assert_eq!(at(3.5, 5.1), ([3, 5], 0));
        assert_eq!(at(3.9, 5.5), ([3, 5], 1));
        assert_eq!(at(3.5, 5.9), ([3, 5], 2));
        assert_eq!(at(3.1, 5.5), ([3, 5], 3));
        // The far lot edge stays on the last cell.
        assert_eq!(at(20., 29.5).0, [19, 29]);
    }

    #[test]
    fn wall_coordinates_hit_sample_texel_centers_inside_the_block() {
        let block = grid()
            .wall_block(0, [2.5, 2.1], [1., 0.], WallSide::Front)
            .unwrap();
        let texel = |point, height| {
            let [u, v] = wall_uv(&block, [1024, 512], point, height);
            [u / WALL_UV_UNITS * 1024., v / WALL_UV_UNITS * 512.]
        };
        // Bottom row center at the wall base, top row center clamped at the top.
        assert_eq!(texel([2.5, 2.1], 0.), [7.5, 25.5]);
        assert_eq!(texel([2.5, 2.1], 3.), [7.5, 13.5]);
        // Row y is sampled 3y/13 meters up.
        let [_, v] = texel([2.5, 2.1], 3. * 4. / 13.);
        assert!((v - 21.5).abs() < 1e-2);
        // Ends clamp to the outer sample columns.
        assert_eq!(texel([1.9, 2.1], 1.)[0], 5.5);
        assert_eq!(texel([3.1, 2.1], 1.)[0], 9.5);
    }

    #[test]
    fn wall_anchors_pick_the_side_from_the_normal() {
        let ends = (Vec2::new(4., 4.), Vec2::new(6., 4.));
        let front = LightmapAnchor::wall([5., 1., 4.2], [0., 0., 1.], ends, 0.5, 2.);
        assert_eq!(
            front,
            LightmapAnchor::Wall {
                side: WallSide::Front,
                point: [2.5, 2.1],
                direction: [1., 0.],
                height: 0.5,
            }
        );
        let back = LightmapAnchor::wall([5., 0., 3.8], [0., 0., -1.], ends, 0., 2.);
        assert!(matches!(
            back,
            LightmapAnchor::Wall {
                side: WallSide::Back,
                ..
            }
        ));
    }

    #[test]
    fn parts_take_their_room_and_fall_back_without_placement() {
        let source = grid();
        let rooms = LightmapRooms {
            size: [20, 30],
            cells: BTreeMap::from([(0, {
                let mut cells = vec![0; 600];
                cells[3 * 30 + 5] = 3;
                cells
            })]),
            walls: BTreeMap::from([(7, [3, 0])]),
        };
        let triangle = [0, 1, 2];
        let floor = [[3., 5.], [4., 5.], [4., 6.]].map(LightmapAnchor::Floor);
        // The +X triangle of the split cell reads its own block.
        let split = [[7.5, 7.5], [8., 7.], [8., 8.]].map(LightmapAnchor::Floor);
        let placed = place_part(
            (&split, &triangle),
            LitSurface::Room(0, None),
            (&rooms, &source),
        )
        .unwrap();
        assert_eq!(
            placed
                .corners
                .iter()
                .map(|corner| corner.1)
                .collect::<Vec<_>>(),
            [[131., 3.], [133., 1.], [133., 5.]]
                .map(|[u, v]: [f32; 2]| [u / 256. * 32768., v / 128. * 32768.])
        );
        let placed = place_part(
            (&floor, &triangle),
            LitSurface::Room(0, None),
            (&rooms, &source),
        )
        .unwrap();
        assert_eq!(placed.room, Some(3));
        assert_eq!(placed.uv_scale, 1. / 32768.);
        assert_eq!(
            placed.corners[1].1,
            [16. / 256. * 32768., 20. / 128. * 32768.]
        );
        let wall = |side, z| LightmapAnchor::Wall {
            side,
            point: [2.5, z],
            direction: [1., 0.],
            height: 1.,
        };
        let front = [wall(WallSide::Front, 2.1); 3];
        let placed = place_part(
            (&front, &triangle),
            LitSurface::Room(0, Some(7)),
            (&rooms, &source),
        )
        .unwrap();
        assert_eq!(placed.room, Some(3));
        assert_eq!(placed.atlas, (0, Atlas::Solved(LightmapSurface::Walls)));
        let back = [wall(WallSide::Back, 1.9); 3];
        assert!(place_part(
            (&back, &triangle),
            LitSurface::Room(0, Some(7)),
            (&rooms, &source)
        )
        .is_none());
        // A floor anchor on a wall part and a level without atlases are rejected.
        assert!(place_part(
            (&floor, &triangle),
            LitSurface::Room(0, Some(7)),
            (&rooms, &source)
        )
        .is_none());
        assert!(place_part(
            (&floor, &triangle),
            LitSurface::Room(1, None),
            (&rooms, &source)
        )
        .is_none());
    }

    #[test]
    fn a_floor_outdoors_waits_dark_for_the_lamps_there() {
        let mut source = grid();
        let rooms = LightmapRooms {
            size: [20, 30],
            ..LightmapRooms::default()
        };
        let floor = [[3., 5.], [4., 5.], [4., 6.]].map(LightmapAnchor::Floor);
        let place = |source: &Grid| place_outer_floor((&floor, &[0, 1, 2]), 0, &rooms, source);
        // The lamps outdoors are not solved yet.
        let placed = place(&source);
        assert_eq!(placed.atlas, (0, Atlas::Dark));
        assert!(placed.corners.is_empty());
        source.outdoors = true;
        let placed = place(&source);
        assert_eq!(
            placed.atlas,
            (0, Atlas::Solved(LightmapSurface::OuterFloors))
        );
        assert_eq!(placed.room, None);
        assert_eq!(
            placed.corners[1].1,
            [16. / 256. * 32768., 20. / 128. * 32768.]
        );
        assert_eq!(placed.uv_scale, 1. / 32768.);
    }

    #[test]
    fn ambient_only_lights_every_surface_with_the_default_ambient() {
        assert!(AmbientOnly.atlas(2, LightmapSurface::OuterFloors).is_none());
        let atlas = AmbientOnly.atlas(2, LightmapSurface::Walls).unwrap();
        assert_eq!(rgba_texels(atlas).unwrap(), [[0, 0, 0, 255]]);
        let origin = AmbientOnly
            .floor_texels(0, LightmapSurface::Floors, [7, 3])
            .unwrap()[2];
        let t = AmbientOnly.texels_per_cell(0, LightmapSurface::Floors) as f32;
        assert_eq!(floor_uv([1, 1], t, ([7, 3], origin), [7.5, 3.25]), [0., 0.]);
        let block = AmbientOnly
            .wall_block(0, [1., 1.], [0., 1.], WallSide::Back)
            .unwrap();
        assert_eq!(
            wall_uv(&block, [1, 1], [1., 1.5], 2.),
            [0.5 * WALL_UV_UNITS; 2]
        );
        assert_eq!(LightmapRooms::default().floor(0, [0., 0.]), None);
        assert_eq!(AmbientOnly.room_ambient(0, 3), None);
    }

    #[test]
    fn maps_upload_again_only_when_a_level_generation_moves() {
        let mut uploaded = UploadedLightmaps::default();
        assert!(uploaded.update([0, 1], &grid()));
        assert!(!uploaded.update([0, 1], &grid()));
        uploaded.invalidate();
        assert!(uploaded.update([0, 1], &grid()));
        assert!(uploaded.update([0], &AmbientOnly));
        assert!(!uploaded.update([0], &AmbientOnly));
        // A level the source does not know yet stays unknown until it appears.
        assert!(uploaded.update([2], &AmbientOnly));
        assert!(AmbientOnly.ready());
    }

    #[test]
    fn packing_matches_the_solver_byte_order() {
        let atlas = |texels, size| LightmapAtlas {
            texels,
            stride: 1,
            size,
        };
        assert_eq!(
            rgba_texels(atlas(&[0x40FF_8000], [1, 1])).unwrap(),
            [[255, 128, 0, 64]]
        );
        assert!(rgba_texels(atlas(&[0], [2, 1])).is_err());
    }

    #[test]
    fn positions_in_named_exterior_rooms_have_no_indoor_light() {
        let rooms = LightmapRooms::new(&RoomSurfaces {
            size: [2, 2],
            cell_rooms: BTreeMap::from([(0, vec![3, 3, 6, 4])]),
            interior_cells: BTreeMap::from([(0, vec![true, true, false, true])]),
            ..RoomSurfaces::default()
        });
        assert_eq!(rooms.floor(0, [1.5, 0.5]), None);
        assert_eq!(rooms.floor(0, [0.5, 1.5]), Some(3));
        assert_eq!(rooms.floor(0, [f32::NAN, 0.5]), None);
    }

    #[test]
    fn objects_in_interior_rooms_take_the_room_ambient() {
        // Cells x * 2 + z: room 3 (interior) at (0, 0) and (0, 1), exterior room 6 at
        // (1, 0), and room 4 (interior, no solver ambient) at (1, 1).
        let rooms = LightmapRooms::new(&RoomSurfaces {
            size: [2, 2],
            cell_rooms: BTreeMap::from([(0, vec![3, 3, 6, 4])]),
            interior_cells: BTreeMap::from([(0, vec![true, true, false, true])]),
            ..RoomSurfaces::default()
        });
        let lights = grid();
        assert_eq!(
            rooms.light_at(0, [0.5, 0., 1.5], &lights),
            Some([0.2, 0.25, 0.3])
        );
        assert_eq!(rooms.light_at(0, [1.5, 0., 0.5], &lights), None);
        assert_eq!(
            rooms.light_at(0, [1.5, 2., 1.5], &lights),
            Some(DEFAULT_AMBIENT)
        );
        assert_eq!(rooms.light_at(0, [2.5, 0., 0.5], &lights), None);
        assert_eq!(rooms.light_at(1, [0.5, 0., 1.5], &lights), None);
    }
}
