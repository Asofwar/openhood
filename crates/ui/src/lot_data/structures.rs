use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use glam::{Vec2, Vec3};
use oh_dbpf::Tgi;
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::preview::{
    prepare_mesh, wgpu, GpuImage, GpuMesh, PartLighting, PreparedMesh, PreparedTexture,
    PreviewRenderer,
};
use oh_world::lot::{Axis, GridRect, LotSpec, MaterialSpec, RoofShape, WallSpec};

mod cutaway;
pub(super) mod floor_openings;
mod gables;
mod roof_edits;
mod walls;

pub(super) use cutaway::{Gaze, WallClass};
pub(super) use gables::GableWall;
pub(super) use walls::HALF_WALL_HEIGHT;
use walls::{wall_joins, WallGeometry, WALL_TOP_COLOR};

use super::installed::openings::Geometry as Cuts;
use super::interior_lightmaps::{self, LightmapAnchor, LightmapRooms, LightmapSource, LitSurface};
use super::outer_shading::OuterShading;
use super::{load_lot_images, TextureErrors};

/// Surface type associated with an authored structure and one mesh draw range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureKind {
    Wall,
    Floor,
    Roof,
    /// Gable end walls under a roof. They are upper-level wall edges in the lot wall
    /// graph, so walls up keeps them when the roof slopes are hidden.
    Gable,
}

/// Stable attribution for a structure draw range.
pub struct StructurePart {
    pub kind: StructureKind,
    pub id: u32,
    pub level: u32,
    pub material: u32,
    facing: Option<(Vec2, Vec2, bool)>,
    /// Whether this copy of a wall stands at full height at its two ends. A wall has a
    /// copy for each way the views can lower it.
    raised: cutaway::Raised,
    /// This copy has no window openings. It is drawn instead of the other one with the
    /// same ends, except in build mode.
    closed: bool,
    /// Level whose floor or ground lies on this wall cap from above. The range is hidden
    /// whenever that level's floors are drawn, so the two never fight for depth.
    under: Option<u32>,
    /// Wall graph edge of a near gable end, whose `id` names its roof.
    edge: Option<u32>,
    /// Lighting model: interior for a floor inside a room or a wall side facing one,
    /// wall top for the cap of a wall, exterior otherwise.
    pub lighting: PartLighting,
}

impl StructurePart {
    /// The map that lights this range, if it has one.
    fn lit_surface(&self) -> Option<LitSurface> {
        let level = self.level;
        match (self.lighting, self.kind) {
            (PartLighting::Interior, StructureKind::Floor) => Some(LitSurface::Room(level, None)),
            (PartLighting::Interior, StructureKind::Wall) => {
                Some(LitSurface::Room(level, Some(self.id)))
            }
            (PartLighting::Interior, StructureKind::Gable) => {
                Some(LitSurface::Room(level, Some(self.edge?)))
            }
            (PartLighting::Exterior, StructureKind::Floor) => Some(LitSurface::OuterFloor(level)),
            (PartLighting::Exterior, StructureKind::Roof) => Some(LitSurface::Roof(level)),
            (PartLighting::Exterior, StructureKind::Wall | StructureKind::Gable) => {
                Some(LitSurface::OuterWall(level))
            }
            _ => None,
        }
    }

    /// Tells whether this range is a copy of a wall with one or both ends lowered.
    pub fn lowered(&self) -> bool {
        self.raised != [true; 2]
    }

    /// Level whose floor covers this wall-cap range from above, if any. The range is
    /// hidden whenever that floor is drawn.
    pub fn under_floor(&self) -> Option<u32> {
        self.under
    }
}

/// Height of a lowered wall end above the floor, in meters.
///
/// The original adds 0.2 m to a bottom that lies 0.01 m below the floor (local analysis
/// of TS3W.exe 1.67.2).
pub const WALLS_DOWN_HEIGHT: f32 = 0.19;

/// Shows the full building or opens a particular level by its authored ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildingView {
    /// Uses the lot-wide exterior model baked by the game in the save.
    SavedExterior,
    Exterior,
    /// Opens the level and leaves all of its walls up.
    WallsUp(u32),
    /// Opens the level and lowers the walls between the camera and its rooms.
    Cutaway(u32),
    /// Opens the level and lowers all of its walls to [`WALLS_DOWN_HEIGHT`].
    WallsDown(u32),
}

impl BuildingView {
    /// Returns the opened level, if this view opens one.
    pub fn opened_level(self) -> Option<u32> {
        match self {
            Self::WallsUp(level) | Self::Cutaway(level) | Self::WallsDown(level) => Some(level),
            Self::SavedExterior | Self::Exterior => None,
        }
    }
}

/// Controls roof visibility independently of the wall cutaway.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoofVisibility {
    Always,
    ExteriorOnly,
    Hidden,
}

/// Static mesh and draw metadata for one authored building.
pub struct Structures {
    /// Coincident floor and ceiling faces are selected from the viewer's
    /// half-space to keep the material below the slab independent.
    slab_faces: BTreeMap<usize, (f32, bool)>,
    materials: Vec<MaterialSpec>,
    mesh: PreparedMesh,
    parts: Vec<StructurePart>,
    roof_edits: roof_edits::RoofEdits,
    cutaway: cutaway::WallGrid,
    /// Walls whose window openings close while they slope down from an outer wall.
    closing: BTreeSet<u32>,
    elevations: BTreeMap<u32, f32>,
    /// Lowest terrain height of the lot; a level below it is a basement.
    ground: f32,
    /// Light-map anchor of every vertex of floors in rooms, walls and roofs.
    lightmap_anchors: Vec<LightmapAnchor>,
    /// Materials sampling the lot's distance-model atlas.
    baked: BTreeSet<u32>,
    /// What colors the materials of roofs that show their product.
    noise: BTreeMap<u32, RoofNoise>,
}

/// The map that gives a roof product its color. The atlas of the product is mostly
/// gray: the original multiplies it by this map, laid over the lot from above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RoofNoise {
    pub texture: Tgi,
    /// The map repeats after this distance.
    pub metres: f32,
}

/// Surface textures on the GPU by key, so that a change of the building
/// uploads only what is new.
#[derive(Clone, Default)]
pub(super) struct SurfaceImages {
    images: BTreeMap<Tgi, GpuImage>,
    /// Atlases made from the shape of the building: the key stays, the image does not.
    pub(super) changing: BTreeSet<Tgi>,
}

impl SurfaceImages {
    pub(super) fn holds(&self, key: Tgi) -> bool {
        self.images.contains_key(&key)
    }

    fn keep(&mut self, key: Tgi, image: &GpuImage) {
        if !self.changing.contains(&key) {
            self.images.insert(key, image.clone());
        }
    }

    /// Drops the textures that no surface shows any more or that look different now.
    pub(super) fn retain(&mut self, keep: impl Fn(Tgi) -> bool) {
        self.images.retain(|&key, _| keep(key));
    }
}

impl Structures {
    pub(crate) fn translate_horizontal(&mut self, [x, z]: [f32; 2]) {
        self.mesh.translate([x, 0., z]);
        self.roof_edits.translate([x, z]);
        for part in &mut self.parts {
            if let Some((origin, _, _)) = &mut part.facing {
                *origin += Vec2::new(x, z);
            }
        }
    }

    /// Returns the static geometry for all building parts.
    pub fn mesh(&self) -> &PreparedMesh {
        &self.mesh
    }

    /// Returns metadata in the same order as the draw ranges.
    pub fn parts(&self) -> &[StructurePart] {
        &self.parts
    }

    /// The textures [`Self::upload`] asks for, prepared on several threads.
    /// It finds the map short of some after `stop`.
    pub(super) fn prepare_textures(
        &self,
        threads: usize,
        stop: &std::sync::atomic::AtomicBool,
        prepare: impl Fn(Tgi) -> Result<PreparedTexture> + Sync,
    ) -> BTreeMap<Tgi, Result<PreparedTexture>> {
        self.prepare_new_textures(&SurfaceImages::default(), threads, stop, prepare)
    }

    /// [`Self::prepare_textures`] of those that `known` lacks.
    pub(super) fn prepare_new_textures(
        &self,
        known: &SurfaceImages,
        threads: usize,
        stop: &std::sync::atomic::AtomicBool,
        prepare: impl Fn(Tgi) -> Result<PreparedTexture> + Sync,
    ) -> BTreeMap<Tgi, Result<PreparedTexture>> {
        let parts = self.parts.iter().map(|part| part.material);
        let new: BTreeSet<_> = (self.materials.iter())
            .filter(|material| (material.texture).is_some_and(|key| !known.holds(key.0)))
            .map(|material| material.id)
            .collect();
        let used = parts.filter(|id| new.contains(id)).collect();
        super::prepare_lot_textures(&self.materials, &used, threads, stop, prepare)
    }

    /// The textures of the surfaces.
    pub(super) fn textures(&self) -> BTreeSet<Tgi> {
        let used: BTreeSet<_> = self.parts.iter().map(|part| part.material).collect();
        (self.materials.iter())
            .filter(|material| used.contains(&material.id))
            .filter_map(|material| Some(material.texture?.0))
            .chain(
                (self.noise.iter())
                    .filter_map(|(id, noise)| used.contains(id).then_some(noise.texture)),
            )
            .collect()
    }

    /// Uploads static draw ranges and their materials, using color fallback on lookup errors.
    pub fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &PreviewRenderer,
        load_texture: impl FnMut(Tgi) -> Result<PreparedTexture>,
    ) -> Result<(GpuMesh, TextureErrors)> {
        let mut known = SurfaceImages::default();
        self.upload_keeping(device, queue, renderer, &mut known, load_texture)
    }

    /// [`Self::upload`] with the textures that an earlier mesh of the lot
    /// brought to the GPU. Adds the new ones to them.
    pub(super) fn upload_keeping(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &PreviewRenderer,
        known: &mut SurfaceImages,
        mut load_texture: impl FnMut(Tgi) -> Result<PreparedTexture>,
    ) -> Result<(GpuMesh, TextureErrors)> {
        let used: BTreeSet<_> = self.parts.iter().map(|part| part.material).collect();
        let keys: BTreeMap<_, _> = (self.materials.iter())
            .filter(|material| used.contains(&material.id))
            .map(|material| (material.id, material.texture.map(|key| key.0)))
            .collect();
        let held: BTreeMap<u32, GpuImage> = (keys.iter())
            .filter_map(|(&id, &key)| Some((id, known.images.get(&key?)?.clone())))
            .collect();
        let missing = used
            .iter()
            .copied()
            .filter(|id| !held.contains_key(id))
            .collect();
        let (images, mut errors) = load_lot_images(&self.materials, &missing, &mut load_texture);
        let slots: BTreeMap<_, _> = keys
            .keys()
            .enumerate()
            .map(|(index, &id)| (id, index))
            .collect();
        let assignments: Vec<_> = self
            .parts
            .iter()
            .map(|part| Some(slots[&part.material]))
            .collect();
        // The distance-model atlas stores its colors without sRGB encoding like the
        // other baked lot atlases.
        let mut images: Vec<_> = keys
            .iter()
            .map(|(id, key)| {
                if let Some(image) = held.get(id) {
                    return image.clone();
                }
                let image = &images[id];
                if self.baked.contains(id) {
                    return renderer.upload_baked_lot_image(device, queue, image);
                }
                let image = renderer.upload_image(device, queue, image);
                if let Some(key) = key.filter(|_| !errors.contains_key(id)) {
                    known.keep(key, &image);
                }
                image
            })
            .collect();
        for (id, noise) in &self.noise {
            // The replacement for an unreadable atlas keeps its plain color.
            let Some(&slot) = slots.get(id).filter(|_| !errors.contains_key(id)) else {
                continue;
            };
            let map = match known.images.get(&noise.texture) {
                Some(map) => map.clone(),
                None => match load_texture(noise.texture) {
                    Ok(data) => {
                        let map = renderer.upload_image(device, queue, &data);
                        known.keep(noise.texture, &map);
                        map
                    }
                    Err(error) => {
                        errors.insert(*id, format!("roof color map: {error:#}"));
                        continue;
                    }
                },
            };
            images[slot] = renderer.color_by_noise(device, &images[slot], &map, noise.metres);
        }
        let materials = renderer.bind_images(&images);
        let mut gpu = renderer.upload(device, &self.mesh, &materials, &assignments)?;
        let lighting: Vec<_> = self.parts.iter().map(|part| part.lighting).collect();
        renderer.set_mesh_part_lighting(device, &mut gpu, &lighting)?;
        Ok((gpu, errors))
    }

    /// Lights room surfaces of `gpu`, uploaded from these structures, from the light maps
    /// of `lightmaps`, replacing any earlier light maps. Surfaces the source does not place
    /// keep the regular interior model.
    pub(super) fn upload_lightmaps(
        &self,
        (device, queue, renderer): (&wgpu::Device, &wgpu::Queue, &PreviewRenderer),
        gpu: &mut GpuMesh,
        lightmaps: (&LightmapRooms, &OuterShading, &dyn LightmapSource),
    ) -> Result<()> {
        let surfaces: Vec<_> = self.parts.iter().map(StructurePart::lit_surface).collect();
        interior_lightmaps::upload(
            (device, queue, renderer),
            gpu,
            (&self.mesh, &surfaces, &self.lightmap_anchors),
            lightmaps,
        )
    }

    /// How many roof and outer wall ranges have texels in `shading`, and of how many.
    #[cfg(test)]
    pub(super) fn shaded_ranges(&self, shading: &OuterShading) -> [[usize; 2]; 2] {
        let mut counts = [[0; 2]; 2];
        for (part, range) in self.parts.iter().zip(&self.mesh.parts) {
            let surface = part.lit_surface();
            let kind = match surface {
                Some(LitSurface::Roof(_)) => 0,
                Some(LitSurface::OuterWall(_)) => 1,
                _ => continue,
            };
            let triangles = &self.mesh.triangles[range.start as usize..range.end as usize];
            let geometry = (self.lightmap_anchors.as_slice(), triangles);
            counts[kind][1] += 1;
            counts[kind][0] += usize::from(interior_lightmaps::shaded(geometry, surface, shading));
        }
        counts
    }

    /// Tells whether a level's floors and walls are drawn in `view`.
    ///
    /// Exterior views show the building from outside, so only levels at or above the
    /// ground count as shown; an opened level shows itself and every level below it.
    pub fn level_shown(&self, view: BuildingView, level: u32) -> bool {
        let Some(&elevation) = self.elevations.get(&level) else {
            return false;
        };
        match view.opened_level() {
            None => elevation >= self.ground,
            Some(open) => self
                .elevations
                .get(&open)
                .is_some_and(|&top| open == level || elevation < top),
        }
    }

    /// Tells whether a level below the lot's terrain is shown in `view`.
    pub fn basement_shown(&self, view: BuildingView) -> bool {
        self.elevations
            .iter()
            .any(|(&level, &elevation)| elevation < self.ground && self.level_shown(view, level))
    }

    /// Selects existing draw ranges from a world-space eye position.
    pub fn visible_parts(
        &self,
        eye: [f32; 3],
        view: BuildingView,
        roofs: RoofVisibility,
        visible: &mut Vec<usize>,
    ) -> Result<()> {
        let gaze = Gaze::from_eye(eye);
        let lowered = self.lowered_walls(gaze, view);
        self.visible_parts_from(gaze, view, (&lowered, false), roofs, visible)
    }

    /// The walls of the opened level with a lowered end, and which of their `from` and
    /// `to` ends stay up.
    pub(super) fn lowered_walls(
        &self,
        gaze: Gaze,
        view: BuildingView,
    ) -> BTreeMap<u32, cutaway::Raised> {
        match view {
            BuildingView::Cutaway(level) => self.cutaway.cutaway(level, gaze),
            BuildingView::WallsDown(level) => self.cutaway.walls_down(level),
            _ => BTreeMap::new(),
        }
    }

    /// The walls among `lowered` that slope down from a point of an outer wall.
    pub(super) fn slopes_from_outer_walls(
        &self,
        level: u32,
        lowered: &BTreeMap<u32, cutaway::Raised>,
    ) -> BTreeSet<u32> {
        (lowered.iter())
            .filter(|(&wall, &raised)| self.cutaway.slopes_from_outer_wall(level, wall, raised))
            .map(|(&wall, _)| wall)
            .collect()
    }

    /// `lowered` is what [`Self::lowered_walls`] gives for the same gaze and view. Build
    /// mode leaves windows in sight, and so their openings.
    pub(super) fn visible_parts_from(
        &self,
        gaze: Gaze,
        view: BuildingView,
        (lowered, build_mode): (&BTreeMap<u32, cutaway::Raised>, bool),
        roofs: RoofVisibility,
        visible: &mut Vec<usize>,
    ) -> Result<()> {
        if view == BuildingView::SavedExterior {
            visible.clear();
            return Ok(());
        }
        let selected = match view.opened_level() {
            Some(level) => Some((
                level,
                *self
                    .elevations
                    .get(&level)
                    .context("unknown cutaway level")?,
            )),
            None => None,
        };
        // The levels below the opened one keep their walls up.
        let raised = |wall: u32, level: u32| {
            (lowered.get(&wall).copied())
                .filter(|_| selected.is_some_and(|(open, _)| open == level))
                .unwrap_or([true; 2])
        };
        let eye = gaze.eye;
        let viewer_height = eye[1];
        let eye = Vec2::new(eye[0], eye[2]);
        visible.clear();
        visible.extend(self.parts.iter().enumerate().filter_map(|(index, part)| {
            if part.kind == StructureKind::Floor && self.roof_edits.erased(index) {
                return None;
            }
            if matches!(part.kind, StructureKind::Roof | StructureKind::Gable)
                && self.roof_edits.removed(part.id)
            {
                return None;
            }
            if self
                .slab_faces
                .get(&index)
                .is_some_and(|&(height, top)| (viewer_height >= height) != top)
            {
                return None;
            }
            if part.kind == StructureKind::Roof {
                return match roofs {
                    RoofVisibility::Always => Some(index),
                    RoofVisibility::ExteriorOnly if selected.is_none() => Some(index),
                    _ => None,
                };
            }
            if part.kind == StructureKind::Gable {
                let slopes = match roofs {
                    RoofVisibility::Always => true,
                    RoofVisibility::ExteriorOnly => selected.is_none(),
                    RoofVisibility::Hidden => false,
                };
                // Without the slopes a gable is seen like a wall, but only while both of
                // its ends are up: it has no lowered copy.
                let open = selected.is_none_or(|(level, elevation)| {
                    if part.level == level {
                        part.edge
                            .is_some_and(|edge| raised(edge, level) == [true; 2])
                    } else {
                        self.elevations
                            .get(&part.level)
                            .is_some_and(|&own| own < elevation)
                    }
                });
                // The sloped cap of a gable wall lies under the roof slope, so it is
                // drawn only while the slopes are hidden.
                let shown = if part.lighting == PartLighting::WallTop {
                    !slopes && open
                } else {
                    slopes || open
                };
                // Outer and inner gable copies share a plane; show the one facing the eye.
                let facing = part.facing.is_none_or(|(origin, normal, front)| {
                    ((eye - origin).dot(normal) >= 0.) == front
                });
                return (shown && facing).then_some(index);
            }
            // A cap range under a floor is hidden wherever that floor is drawn.
            if let Some(under) = part.under {
                let floor_shown = selected.is_none_or(|(level, elevation)| {
                    under == level || self.elevations[&under] < elevation
                });
                if floor_shown {
                    return None;
                }
            }
            // Only walls have lowered copies; floors are shared by every view.
            if part.kind == StructureKind::Wall {
                let closes = !build_mode
                    && self.closing.contains(&part.id)
                    && (self.cutaway).slopes_from_outer_wall(part.level, part.id, part.raised);
                if part.raised != raised(part.id, part.level) || part.closed != closes {
                    return None;
                }
            }
            if part
                .facing
                .is_some_and(|(origin, normal, front)| ((eye - origin).dot(normal) >= 0.) != front)
            {
                return None;
            }
            let above = selected.is_some_and(|(level, elevation)| {
                part.level != level && self.elevations[&part.level] >= elevation
            });
            (!above).then_some(index)
        }));
        Ok(())
    }
}

/// Builds wall surfaces, floors and roofs once from validated lot coordinates.
pub fn prepare_structures(lot: &LotSpec) -> Result<Option<Structures>> {
    prepare_structures_with_details(
        lot,
        &RoofDetails::default(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        &RoomSurfaces::default(),
        &BTreeMap::new(),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum WallSide {
    Front,
    Back,
}

/// Bottom and top elevations of a wall at its `from` and `to` ends, for walls whose
/// ends stand at different heights (saved walls under a sloped floor or roof).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WallHeights {
    pub bottom: [f32; 2],
    pub top: [f32; 2],
    /// The fence preset whose own low wall this is; `None` for an ordinary wall.
    pub half_wall: Option<Tgi>,
}

/// The cells of the lot whose ground is drawn, with X fastest.
#[derive(Debug)]
pub(super) struct IntactGround {
    /// The level that stands on the ground.
    pub level: u32,
    pub cells: Vec<bool>,
}

impl IntactGround {
    /// Whether the ground is drawn in the cell of `probe` and passes through height `y`
    /// at `line`, a point on the edge of that cell.
    fn covers(&self, lot: &LotSpec, probe: Vec2, line: Vec2, y: f32) -> bool {
        let [width, depth] = lot.size;
        let cell = (probe / lot.cell_size).floor();
        if cell.cmplt(Vec2::ZERO).any() || cell.x >= width as f32 || cell.y >= depth as f32 {
            return false;
        }
        let [x, z] = [cell.x as u32, cell.y as u32];
        if self.cells.get((z * width + x) as usize) != Some(&true) {
            return false;
        }
        let height = |x: u32, z: u32| lot.terrain.heights.get((z * (width + 1) + x) as usize);
        let [Some(&a), Some(&b), Some(&c), Some(&d)] = [
            height(x, z),
            height(x + 1, z),
            height(x, z + 1),
            height(x + 1, z + 1),
        ] else {
            return false;
        };
        let at = (line / lot.cell_size - cell).clamp(Vec2::ZERO, Vec2::ONE);
        let [near, far] = [a + (b - a) * at.x, c + (d - c) * at.x];
        (near + (far - near) * at.y - y).abs() < 1e-3
    }
}

/// Room data that decides how building surfaces are cut away and lit.
#[derive(Debug, Default)]
pub(super) struct RoomSurfaces {
    /// Whether the front and back sides of each wall give the cutaway a room to show.
    pub inside_walls: BTreeMap<u32, [bool; 2]>,
    /// Catalog class of each wall that is not an ordinary one.
    pub wall_classes: BTreeMap<u32, WallClass>,
    /// Whether the front and back sides of each wall face a room.
    pub interior_walls: BTreeMap<u32, [bool; 2]>,
    /// Lot size in cells for [`Self::interior_cells`].
    pub size: [u32; 2],
    /// Per level, whether each cell lies entirely inside a room, X-major with Z fastest.
    pub interior_cells: BTreeMap<u32, Vec<bool>>,
    /// Per level, the room of each cell in the same order, 0 unless one room fills the cell.
    pub cell_rooms: BTreeMap<u32, Vec<u16>>,
    /// Room labels of the front and back sides of each wall.
    pub wall_rooms: BTreeMap<u32, [u32; 2]>,
    /// The color of the wall tops in this world; `None` is the one of the game.
    pub wall_top: Option<[u8; 4]>,
    /// The ground over the levels below it, `None` for a lot that is not of the game.
    pub ground: Option<IntactGround>,
}

impl RoomSurfaces {
    /// Tells whether every cell under `bounds` on `level` lies inside a room.
    pub fn interior_floor(&self, level: u32, bounds: GridRect) -> bool {
        let Some(cells) = self.interior_cells.get(&level) else {
            return false;
        };
        let [width, depth] = self.size;
        let ([min_x, min_z], [max_x, max_z]) = (bounds.min, bounds.max);
        min_x < max_x
            && min_z < max_z
            && max_x <= width
            && max_z <= depth
            && (min_x..max_x)
                .all(|x| (min_z..max_z).all(|z| cells.get((x * depth + z) as usize) == Some(&true)))
    }
}

pub(super) type RoofWallFace = ([[f32; 3]; 3], [[f32; 2]; 3]);

pub(super) struct RoofWalls {
    pub roof_id: u32,
    pub material: u32,
    pub faces: Vec<RoofWallFace>,
    /// Point on the end plane, its outward normal, and whether these faces are the outer
    /// copy. Each copy is drawn only while the eye is on its side of the plane.
    pub facing: Option<(Vec2, Vec2, bool)>,
}

pub(super) struct RoofSurface {
    pub id: u32,
    pub level: u32,
    pub material: u32,
    pub faces: Vec<RoofWallFace>,
}

#[derive(Default)]
pub(super) struct RoofDetails {
    /// Original geometry and catalog curves for live slope changes.
    pub pieces: BTreeMap<u32, oh_world::lot_roof::Piece>,
    pub profiles: Option<oh_world::lot_roof::Profiles>,
    /// Original flat covering by floor id, tile coordinates and sector mask.
    pub flat: BTreeMap<u32, ([u32; 3], u8)>,
    pub surfaces: Vec<RoofSurface>,
    /// What colors the slopes with the texture of their product, by material id.
    pub noise: BTreeMap<u32, RoofNoise>,
    pub walls: Vec<RoofWalls>,
    /// Near gable ends drawn as finished walls with a sloped cap.
    pub near: Vec<GableWall>,
    /// Roofs laid out with the regions of their product's atlas.
    pub atlas_gables: BTreeSet<u32>,
    /// Stored distance-model atlas of the saved roof surfaces.
    pub atlas: Option<(Tgi, Vec<u8>)>,
    /// The same atlas with its background padded around the gable triangles; it takes
    /// precedence over [`Self::atlas`] when present.
    pub gable_atlas: Option<(Tgi, oh_render::preview::PreparedTexture)>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct FloorDetail {
    pub ceiling: [Option<u32>; 4],
    /// Absolute elevations at NW, SW, SE and NE.
    pub elevations: Option<[f32; 4]>,
    /// Native center elevation for a tessellated, nonplanar floor.
    pub center_elevation: Option<f32>,
    /// Painted sectors adjacent to the north, east, south and west edges.
    pub sectors: Option<[Option<u32>; 4]>,
}

/// Marks terrain cells that a ground-level floor covers completely in the terrain's own plane.
///
/// Such a floor shares its depth with the ground under it, so drawing both lets the ground
/// paint show through the tiles. Cells with partial sector coverage or a floor that is not
/// coplanar with the terrain keep their ground. The result has one entry per cell, X fastest.
pub(super) fn floor_covered_terrain_cells(
    lot: &LotSpec,
    floor_details: &BTreeMap<u32, FloorDetail>,
    ground_level: u32,
) -> Vec<bool> {
    const TOLERANCE: f32 = 1e-4;
    let [width, depth] = lot.size;
    let mut holes = vec![false; (width * depth) as usize];
    let ground = |x: u32, z: u32| {
        lot.terrain
            .heights
            .get((z * (width + 1) + x) as usize)
            .copied()
    };
    for floor in lot
        .floors
        .iter()
        .filter(|floor| floor.level == ground_level)
    {
        let detail = floor_details.get(&floor.id);
        if detail
            .and_then(|detail| detail.sectors)
            .is_some_and(|sectors| sectors.contains(&None))
        {
            continue;
        }
        let Some(level) = lot.levels.iter().find(|level| level.id == floor.level) else {
            continue;
        };
        let [min_x, min_z] = floor.bounds.min;
        let [max_x, max_z] = floor.bounds.max;
        let explicit = detail.and_then(|detail| detail.elevations);
        if explicit.is_some() && (max_x - min_x, max_z - min_z) != (1, 1) {
            continue;
        }
        for z in min_z..max_z.min(depth) {
            for x in min_x..max_x.min(width) {
                let floor_heights = explicit.unwrap_or([level.elevation; 4]);
                let corners = [[x, z], [x, z + 1], [x + 1, z + 1], [x + 1, z]];
                let coplanar = corners
                    .iter()
                    .zip(floor_heights)
                    .all(|(&[cx, cz], height)| {
                        ground(cx, cz).is_some_and(|ground| (ground - height).abs() <= TOLERANCE)
                    });
                if coplanar {
                    holes[(z * width + x) as usize] = true;
                }
            }
        }
    }
    holes
}

pub(super) fn prepare_structures_with_details(
    lot: &LotSpec,
    roofs: &RoofDetails,
    wall_finishes: &BTreeMap<u32, [u32; 2]>,
    floor_details: &BTreeMap<u32, FloorDetail>,
    room_surfaces: &RoomSurfaces,
    wall_heights: &BTreeMap<u32, WallHeights>,
) -> Result<Option<Structures>> {
    prepare_with_openings(
        lot,
        roofs,
        wall_finishes,
        floor_details,
        room_surfaces,
        wall_heights,
        &Cuts::default(),
    )
}

pub(super) fn prepare_with_openings(
    lot: &LotSpec,
    roofs: &RoofDetails,
    wall_finishes: &BTreeMap<u32, [u32; 2]>,
    floor_details: &BTreeMap<u32, FloorDetail>,
    room_surfaces: &RoomSurfaces,
    wall_heights: &BTreeMap<u32, WallHeights>,
    cuts: &Cuts,
) -> Result<Option<Structures>> {
    lot.validate()?;
    let elevations: BTreeMap<_, _> = lot
        .levels
        .iter()
        .map(|level| (level.id, level.elevation))
        .collect();
    let rooms: BTreeMap<_, _> = lot
        .rooms
        .iter()
        .map(|room| (room.id, room.bounds))
        .collect();
    let mut level_bounds: BTreeMap<u32, GridRect> = BTreeMap::new();
    for floor in &lot.floors {
        level_bounds
            .entry(floor.level)
            .and_modify(|bounds| {
                for axis in 0..2 {
                    bounds.min[axis] = bounds.min[axis].min(floor.bounds.min[axis]);
                    bounds.max[axis] = bounds.max[axis].max(floor.bounds.max[axis]);
                }
            })
            .or_insert(floor.bounds);
    }
    let center = |bounds: GridRect| {
        (grid_point(bounds.min, lot.cell_size) + grid_point(bounds.max, lot.cell_size)) * 0.5
    };
    let mut mesh = Mesh::default();
    let mut parts = Vec::new();
    let mut baked = BTreeSet::new();
    let mut materials = lot.materials.clone();
    let cap_material = materials
        .iter()
        .map(|material| material.id + 1)
        .max()
        .unwrap_or(0);
    materials.push(MaterialSpec {
        id: cap_material,
        color: room_surfaces.wall_top.unwrap_or(WALL_TOP_COLOR),
        texture: None,
    });
    let wall_heights = |wall: &WallSpec| {
        wall_heights.get(&wall.id).copied().unwrap_or_else(|| {
            let elevation = elevations[&wall.level];
            WallHeights {
                bottom: [elevation; 2],
                top: [elevation + wall.height; 2],
                half_wall: None,
            }
        })
    };
    let joins = wall_joins(&lot.walls, lot.cell_size, wall_heights);
    // Flat floors as (level, plane height, min corner, max corner), for wall caps.
    let flat_floors: Vec<_> = lot
        .floors
        .iter()
        .filter_map(|floor| {
            let plane = elevations[&floor.level];
            let flat = floor_details
                .get(&floor.id)
                .and_then(|detail| detail.elevations)
                .is_none_or(|heights| heights.iter().all(|&y| (y - plane).abs() < 1e-3));
            flat.then(|| {
                (
                    floor.level,
                    plane,
                    grid_point(floor.bounds.min, lot.cell_size),
                    grid_point(floor.bounds.max, lot.cell_size),
                )
            })
        })
        .collect();
    let mut under_levels = vec![None];
    for &(level, ..) in &flat_floors {
        if !under_levels.contains(&Some(level)) {
            under_levels.push(Some(level));
        }
    }
    let ground = (room_surfaces.ground.as_ref()).filter(|g| elevations.contains_key(&g.level));
    if let Some(ground) = ground.filter(|g| !under_levels.contains(&Some(g.level))) {
        under_levels.push(Some(ground.level));
    }
    let class_of = |wall: &WallSpec| match room_surfaces.wall_classes.get(&wall.id) {
        Some(&class) => class,
        None if wall_heights(wall).half_wall.is_some() => WallClass::LOW,
        None => WallClass::default(),
    };
    let edge = |wall: &WallSpec| {
        let from = grid_point(wall.from, lot.cell_size);
        let side = (grid_point(wall.to, lot.cell_size) - from)
            .perp()
            .normalize();
        let inside = center(
            wall.room
                .map(|id| rooms[&id])
                .or_else(|| level_bounds.get(&wall.level).copied())
                .unwrap_or(GridRect {
                    min: [0, 0],
                    max: lot.size,
                }),
        );
        let interior = (inside - from).dot(side);
        cutaway::Edge {
            wall: wall.id,
            level: wall.level,
            ends: [wall.from, wall.to],
            class: class_of(wall),
            // A lot without room labels has its rooms toward the middle.
            inside: room_surfaces
                .inside_walls
                .get(&wall.id)
                .copied()
                .unwrap_or([1., -1.].map(|side| interior * side > lot.cell_size * 1e-5)),
        }
    };
    // Near gable ends are edges of the same wall graph.
    let gable_edge = |wall: &GableWall| cutaway::Edge {
        wall: wall.id,
        level: wall.level,
        ends: [wall.from, wall.to],
        class: (room_surfaces.wall_classes.get(&wall.id))
            .copied()
            .unwrap_or_default(),
        inside: (room_surfaces.inside_walls.get(&wall.id))
            .copied()
            .unwrap_or([!wall.front_outside, wall.front_outside]),
    };
    let edges = lot.walls.iter().map(edge);
    let cutaway = cutaway::WallGrid::new(
        lot.size,
        lot.cell_size,
        edges.chain(roofs.near.iter().map(gable_edge)),
    );
    for (wall, ends) in lot.walls.iter().zip(&joins) {
        let from = grid_point(wall.from, lot.cell_size);
        let to = grid_point(wall.to, lot.cell_size);
        let along = to - from;
        let side = along.perp().normalize();
        let class = class_of(wall);
        let geometry = WallGeometry {
            wall,
            from,
            to,
            heights: wall_heights(wall),
            ends,
        };
        // A window closes its opening where its wall slopes down from an outer wall.
        let closed = (cuts.without_windows.get(&wall.id)).map(|openings| WallSpec {
            openings: openings.clone(),
            ..wall.clone()
        });
        let closed = closed
            .as_ref()
            .map(|wall| WallGeometry { wall, ..geometry });
        let interior_sides = room_surfaces
            .interior_walls
            .get(&wall.id)
            .copied()
            .unwrap_or_default();
        // A storey-high wall ends on the floor plane of the level above; the half of
        // its cap under that floor gets its own range, hidden along with the floor.
        // The top of a basement wall lies in the plane of the ground in the same way. That
        // the ground covers it is our rule: how the original orders the two is not known.
        let grass = ground.filter(|ground| wall.level < ground.level);
        let covering = |point: Vec2, line: Vec2, y: f32| {
            let floor = flat_floors
                .iter()
                .find(|(level, plane, min, max)| {
                    *level != wall.level
                        && (plane - y).abs() < 1e-3
                        && point.cmpgt(*min).all()
                        && point.cmplt(*max).all()
                })
                .map(|&(level, ..)| level);
            floor.or_else(|| {
                grass
                    .filter(|ground| ground.covers(lot, point, line, y))
                    .map(|ground| ground.level)
            })
        };
        let mut face =
            |material, facing, sides: &[WallSide], (raised, windows), lighting, under| {
                let raised: cutaway::Raised = raised;
                let closed = closed.as_ref().filter(|_| windows);
                let geometry = closed.unwrap_or(&geometry);
                let top = |up: bool| match up {
                    true => wall.height,
                    false => WALLS_DOWN_HEIGHT.min(wall.height),
                };
                let top = raised.map(top);
                let first = mesh.indices.len();
                for &face_side in sides {
                    geometry.side_faces(&mut mesh, face_side, top);
                }
                if sides.is_empty() {
                    // The cap's height where the probe point projects onto the wall line.
                    let covering = |point: Vec2| {
                        let fraction = (point - from).dot(along) / along.length_squared();
                        let y = geometry.y(fraction, wall.height);
                        covering(point, from + along * fraction, y)
                    };
                    // No floor above is drawn over a lowered wall.
                    geometry.cap(&mut mesh, top, |point| match raised {
                        [true, true] => covering(point) == under,
                        _ => under.is_none(),
                    });
                    // The end faces belong to no floor, so they are built once.
                    if under.is_none() {
                        geometry.close_above_openings(&mut mesh, top);
                    }
                }
                push_part(
                    &mut mesh,
                    &mut parts,
                    first,
                    StructurePart {
                        kind: StructureKind::Wall,
                        id: wall.id,
                        level: wall.level,
                        material,
                        facing,
                        raised,
                        closed: closed.is_some(),
                        under,
                        edge: None,
                        lighting,
                    },
                );
            };
        let copies = [[true, true], [false, false], [true, false], [false, true]];
        let copies = match (class.lowers(), class.slopes()) {
            (false, _) => &copies[..1],
            (true, false) => &copies[..2],
            (true, true) => &copies[..],
        };
        let closes = |raised| {
            closed.is_some() && cutaway.slopes_from_outer_wall(wall.level, wall.id, raised)
        };
        let copies = (copies.iter().map(|&raised| (raised, false)))
            .chain(copies.iter().map(|&raised| (raised, true)))
            .filter(|&(raised, windows)| !windows || closes(raised));
        for copy in copies {
            match wall_finishes.get(&wall.id) {
                Some(&[front, back]) => {
                    face(
                        front,
                        Some((from, side, true)),
                        &[WallSide::Front],
                        copy,
                        room_lighting(interior_sides[0]),
                        None,
                    );
                    face(
                        back,
                        Some((from, side, false)),
                        &[WallSide::Back],
                        copy,
                        room_lighting(interior_sides[1]),
                        None,
                    );
                }
                None => face(
                    wall.material,
                    None,
                    &[WallSide::Front, WallSide::Back],
                    copy,
                    room_lighting(interior_sides[0] && interior_sides[1]),
                    None,
                ),
            }
            // Caps take the game's WallTop light from above, never the interior model.
            for under in &under_levels {
                face(cap_material, None, &[], copy, PartLighting::WallTop, *under);
            }
        }
    }
    let mut roof_edits = roof_edits::RoofEdits::new(roofs);
    let mut slab_faces = BTreeMap::new();
    for floor in &lot.floors {
        let elevation = elevations[&floor.level];
        let detail = floor_details.get(&floor.id);
        let heights = detail
            .and_then(|detail| detail.elevations)
            .unwrap_or([elevation; 4]);
        let flat = roofs.flat.get(&floor.id).copied();
        // A deck or an object can protect only one sector even when all
        // four sectors originally used the same flat-roof finish.
        let sectors = detail
            .and_then(|detail| detail.sectors)
            .or_else(|| flat.map(|_| [Some(floor.material); 4]));
        let interior = room_surfaces.interior_floor(floor.level, floor.bounds);
        let min = grid_point(floor.bounds.min, lot.cell_size);
        let max = grid_point(floor.bounds.max, lot.cell_size);
        let uv = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]];
        let positions = std::array::from_fn::<_, 4, _>(|i| {
            xyz(min + (max - min) * Vec2::from_array(uv[i]), heights[i])
        });
        let mut face =
            |positions: &[Vec3], uv: &[[f32; 2]], material, sectors: u8, top: Option<bool>| {
                let ordinal = parts.len();
                let first = mesh.indices.len();
                floor_openings::push(&mut mesh, positions, uv, floor.level, &cuts.floors);
                push_part(
                    &mut mesh,
                    &mut parts,
                    first,
                    StructurePart {
                        kind: StructureKind::Floor,
                        id: floor.id,
                        level: floor.level,
                        material,
                        facing: None,
                        raised: [true; 2],
                        closed: false,
                        under: None,
                        edge: None,
                        lighting: room_lighting(interior),
                    },
                );
                if parts.len() > ordinal {
                    if let Some(top) = top {
                        let height =
                            positions.iter().map(|p| p.y).sum::<f32>() / positions.len() as f32;
                        slab_faces.insert(ordinal, (height, top));
                    }
                    if let Some((tile, bits)) = flat.filter(|(_, bits)| sectors & *bits != 0) {
                        roof_edits.watch_flat(ordinal, tile, sectors & bits);
                    }
                }
            };
        let ceiling = detail.map_or([None; 4], |d| d.ceiling);
        if sectors.is_some() || ceiling.iter().any(Option::is_some) {
            let sectors = sectors.unwrap_or([Some(floor.material); 4]);
            let mut center = (positions[0] + positions[2]) * 0.5;
            if let Some(y) = detail.and_then(|item| item.center_elevation) {
                center.y = y;
            }
            for (sector, (([a, b], material), underside)) in [[3, 0], [2, 3], [1, 2], [0, 1]]
                .into_iter()
                .zip(sectors)
                .zip(ceiling)
                .enumerate()
            {
                if let Some(material) = material {
                    face(
                        &[positions[a], positions[b], center],
                        &[uv[a], uv[b], [0.5, 0.5]],
                        material,
                        1 << sector,
                        underside.map(|_| true),
                    );
                    if let Some(lower) = underside {
                        face(
                            &[positions[b], positions[a], center],
                            &[uv[b], uv[a], [0.5, 0.5]],
                            lower,
                            1 << sector,
                            Some(false),
                        );
                    }
                }
            }
        } else {
            face(&positions, &uv, floor.material, 0xf, None);
        }
    }
    for roof in &lot.roofs {
        let elevation = elevations[&roof.level] + roof.offset;
        let first = mesh.indices.len();
        if roofs.atlas_gables.contains(&roof.id) {
            atlas_gable_faces(&mut mesh, roof.bounds, lot.cell_size, elevation, roof.shape);
        } else {
            horizontal_faces(&mut mesh, roof.bounds, lot.cell_size, elevation, roof.shape);
        }
        push_part(
            &mut mesh,
            &mut parts,
            first,
            StructurePart {
                kind: StructureKind::Roof,
                id: roof.id,
                level: roof.level,
                material: roof.material,
                facing: None,
                raised: [true; 2],
                closed: false,
                under: None,
                edge: None,
                lighting: PartLighting::Exterior,
            },
        );
    }
    // Near gable ends are wall graph edges with their own finishes and a sloped cap.
    for wall in &roofs.near {
        let (from, to) = (
            grid_point(wall.from, lot.cell_size),
            grid_point(wall.to, lot.cell_size),
        );
        let normal = (to - from).perp().normalize();
        let finishes = wall_finishes.get(&wall.id).copied().unwrap_or([0; 2]);
        let interior_sides = (room_surfaces.interior_walls.get(&wall.id))
            .copied()
            .unwrap_or_default();
        for (side, material) in finishes.into_iter().enumerate() {
            let first = mesh.indices.len();
            wall.side_faces(&mut mesh, lot.cell_size, side);
            push_part(
                &mut mesh,
                &mut parts,
                first,
                StructurePart {
                    kind: StructureKind::Gable,
                    id: wall.roof_id,
                    level: wall.level,
                    material,
                    facing: Some((from, normal, side == 0)),
                    raised: [true; 2],
                    closed: false,
                    under: None,
                    edge: Some(wall.id),
                    lighting: room_lighting(interior_sides[side]),
                },
            );
        }
        let first = mesh.indices.len();
        wall.cap(&mut mesh, lot.cell_size);
        push_part(
            &mut mesh,
            &mut parts,
            first,
            StructurePart {
                kind: StructureKind::Gable,
                id: wall.roof_id,
                level: wall.level,
                material: cap_material,
                facing: None,
                raised: [true; 2],
                closed: false,
                under: None,
                edge: Some(wall.id),
                lighting: PartLighting::WallTop,
            },
        );
    }
    for roof in &lot.roofs {
        for walls in roofs.walls.iter().filter(|walls| walls.roof_id == roof.id) {
            baked.insert(walls.material);
            let first = mesh.indices.len();
            for (positions, uv) in &walls.faces {
                push_face(&mut mesh, &positions.map(Vec3::from_array), uv);
            }
            push_part(
                &mut mesh,
                &mut parts,
                first,
                StructurePart {
                    kind: StructureKind::Gable,
                    id: roof.id,
                    level: roof.level,
                    material: walls.material,
                    facing: walls.facing,
                    raised: [true; 2],
                    closed: false,
                    under: None,
                    edge: None,
                    lighting: PartLighting::Exterior,
                },
            );
        }
    }
    // The slopes of an edited lot show the texture of their product instead.
    if let Some((atlas, _)) = &roofs.atlas {
        let shows = |material: &&MaterialSpec| material.texture.is_some_and(|key| key.0 == *atlas);
        baked.extend(
            lot.materials
                .iter()
                .filter(shows)
                .map(|material| material.id),
        );
    }
    for roof in &roofs.surfaces {
        let first = mesh.indices.len();
        for (positions, uv) in &roof.faces {
            push_face(&mut mesh, &positions.map(Vec3::from_array), uv);
        }
        push_part(
            &mut mesh,
            &mut parts,
            first,
            StructurePart {
                kind: StructureKind::Roof,
                id: roof.id,
                level: roof.level,
                material: roof.material,
                facing: None,
                raised: [true; 2],
                closed: false,
                under: None,
                edge: None,
                lighting: PartLighting::Exterior,
            },
        );
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let lightmap_anchors = lightmap_anchors((lot, &roofs.near), &mesh, &parts, |wall| {
        let [start, end] = wall_heights(wall).bottom;
        start.min(end)
    });
    Ok(Some(Structures {
        slab_faces,
        materials,
        mesh: prepare_mesh(&mesh)?,
        parts,
        roof_edits,
        cutaway,
        closing: cuts.without_windows.keys().copied().collect(),
        elevations,
        ground: lot
            .terrain
            .heights
            .iter()
            .copied()
            .fold(f32::INFINITY, f32::min),
        lightmap_anchors,
        baked,
        noise: roofs.noise.clone(),
    }))
}

/// Anchors the vertices of floors, walls and roofs for their light-map coordinates.
fn lightmap_anchors(
    (lot, gables): (&LotSpec, &[GableWall]),
    mesh: &Mesh,
    parts: &[StructurePart],
    wall_elevation: impl Fn(&WallSpec) -> f32,
) -> Vec<LightmapAnchor> {
    let walls: BTreeMap<_, _> = (lot.walls.iter())
        .map(|wall| (wall.id, (wall.from, wall.to, wall_elevation(wall))))
        .chain((gables.iter()).map(|wall| (wall.id, (wall.from, wall.to, wall.base))))
        .collect();
    let mut anchors = vec![LightmapAnchor::None; mesh.positions.len()];
    for (part, range) in parts.iter().zip(&mesh.parts) {
        let wall = match part.lit_surface() {
            None => continue,
            Some(LitSurface::Room(_, None) | LitSurface::OuterFloor(_) | LitSurface::Roof(_)) => {
                None
            }
            Some(LitSurface::Room(_, Some(wall))) => match walls.get(&wall) {
                Some(wall) => Some(*wall),
                None => continue,
            },
            Some(LitSurface::OuterWall(_)) => {
                for &index in &mesh.indices[range.indices.clone()] {
                    let index = index as usize;
                    let ([x, height, z], [nx, _, nz]) =
                        (mesh.positions[index], mesh.normals[index]);
                    anchors[index] = LightmapAnchor::OuterWall {
                        point: [x, z].map(|value| value / lot.cell_size),
                        normal: [nx, nz],
                        height,
                    };
                }
                continue;
            }
        };
        for &index in &mesh.indices[range.indices.clone()] {
            let index = index as usize;
            let position = mesh.positions[index];
            anchors[index] = match wall {
                Some((from, to, base)) => LightmapAnchor::wall(
                    position,
                    mesh.normals[index],
                    (
                        grid_point(from, lot.cell_size),
                        grid_point(to, lot.cell_size),
                    ),
                    base,
                    lot.cell_size,
                ),
                None => LightmapAnchor::Floor(
                    [position[0], position[2]].map(|value| value / lot.cell_size),
                ),
            };
        }
    }
    anchors
}

fn grid_point([x, z]: [u32; 2], size: f32) -> Vec2 {
    Vec2::new(x as f32, z as f32) * size
}

fn xyz(point: Vec2, y: f32) -> Vec3 {
    Vec3::new(point.x, y, point.y)
}

/// Lighting of a floor or wall side that may belong to a room.
fn room_lighting(interior: bool) -> PartLighting {
    if interior {
        PartLighting::Interior
    } else {
        PartLighting::Exterior
    }
}

fn push_part(mesh: &mut Mesh, parts: &mut Vec<StructurePart>, first: usize, part: StructurePart) {
    if first < mesh.indices.len() {
        mesh.parts.push(MeshPart {
            name: part.id,
            indices: first..mesh.indices.len(),
            flags: 0,
            materials: Vec::new(),
            textures: Vec::new(),
        });
        parts.push(part);
    }
}

fn horizontal_faces(
    mesh: &mut Mesh,
    bounds: GridRect,
    cell: f32,
    elevation: f32,
    shape: RoofShape,
) {
    let footprint_min = grid_point(bounds.min, cell);
    let footprint_max = grid_point(bounds.max, cell);
    let (gable, overhang) = match shape {
        RoofShape::Flat => (None, 0.),
        RoofShape::Gable { axis, rise } => (Some((axis, rise)), 0.),
        RoofShape::GableSurface {
            axis,
            rise,
            overhang,
        } => (Some((axis, rise)), overhang),
    };
    let min = footprint_min - Vec2::splat(overhang);
    let max = footprint_max + Vec2::splat(overhang);
    let span = footprint_max - footprint_min;
    let mut surface = |uv: [[f32; 2]; 4], heights: [f32; 4]| {
        let positions = std::array::from_fn::<_, 4, _>(|i| {
            xyz(
                min + (max - min) * Vec2::from_array(uv[i]),
                elevation + heights[i],
            )
        });
        push_face(mesh, &positions, &uv);
    };
    let [a, b, c, d] = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]];
    match gable {
        None => surface([a, b, c, d], [0.; 4]),
        Some((Axis::X, rise)) => {
            let [e, f] = [[0., 0.5], [1., 0.5]];
            let edge = -2. * rise * overhang / span.y;
            surface([a, e, f, d], [edge, rise, rise, edge]);
            surface([e, b, c, f], [rise, edge, edge, rise]);
            if overhang > 0. {
                return;
            }
            let middle = (min.y + max.y) * 0.5;
            for (x, z0, z1) in [(min.x, min.y, max.y), (max.x, max.y, min.y)] {
                gable_end(
                    mesh,
                    Vec2::new(x, z0),
                    Vec2::new(x, z1),
                    Vec2::new(x, middle),
                    elevation,
                    rise,
                );
            }
        }
        Some((Axis::Z, rise)) => {
            let [e, f] = [[0.5, 0.], [0.5, 1.]];
            let edge = -2. * rise * overhang / span.x;
            surface([a, b, f, e], [edge, edge, rise, rise]);
            surface([e, f, c, d], [rise, rise, edge, edge]);
            if overhang > 0. {
                return;
            }
            let middle = (min.x + max.x) * 0.5;
            for (z, x0, x1) in [(min.y, max.x, min.x), (max.y, min.x, max.x)] {
                gable_end(
                    mesh,
                    Vec2::new(x0, z),
                    Vec2::new(x1, z),
                    Vec2::new(middle, z),
                    elevation,
                    rise,
                );
            }
        }
    }
}

fn atlas_gable_faces(
    mesh: &mut Mesh,
    bounds: GridRect,
    cell: f32,
    elevation: f32,
    shape: RoofShape,
) {
    let RoofShape::GableSurface {
        axis,
        rise,
        overhang,
    } = shape
    else {
        return;
    };
    let wall_min = grid_point(bounds.min, cell);
    let wall_max = grid_point(bounds.max, cell);
    let min = wall_min - Vec2::splat(overhang);
    let max = wall_max + Vec2::splat(overhang);
    let across = match axis {
        Axis::X => Vec2::Y,
        Axis::Z => Vec2::X,
    };
    let center = (wall_min + wall_max).dot(across) * 0.5;
    let half_span = (wall_max - wall_min).dot(across) * 0.5;
    let height =
        |point: Vec2| elevation + rise * (1. - (point.dot(across) - center).abs() / half_span);

    const STEP: f32 = 0.5;
    const DEPTH: f32 = 0.25;
    const CELL_CORNERS: [Vec2; 4] = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE];
    let [width, depth] = ((max - min) / STEP).as_uvec2().to_array();
    let odd_origin = (((min.x + min.y) / STEP) as i32).rem_euclid(2) == 1;
    let odd_cell = |x, z| ((x + z) % 2 == 1) ^ odd_origin;
    let cells = || (0..depth).flat_map(|z| (0..width).map(move |x| (x, z)));
    let points_at = |x, z| {
        let corner = min + STEP * Vec2::new(x as f32, z as f32);
        CELL_CORNERS.map(|offset| {
            let point = corner + STEP * offset;
            xyz(point, height(point))
        })
    };
    for (x, z) in cells() {
        let points = points_at(x, z);
        let ridge_y = elevation + rise;
        // The single roof's ridge flag compares each corner with the ridge height.
        let ridge_tile = points.iter().any(|point| (point.y - ridge_y).abs() < 0.001);
        let first_texel = if ridge_tile {
            Vec2::new(204.5, 0.5)
        } else {
            Vec2::new(0.5, 306.5)
        };
        let downhill_is_negative = Vec2::new(points[0].x, points[0].z).dot(across) < center;
        let uv = CELL_CORNERS.map(|Vec2 { x, y: z }| {
            let local = match (axis, downhill_is_negative) {
                (Axis::Z, true) => Vec2::new(z, 1. - x),
                (Axis::Z, false) => Vec2::new(1. - z, x),
                (Axis::X, true) => Vec2::new(1. - x, 1. - z),
                (Axis::X, false) => Vec2::new(x, z),
            };
            ((first_texel + 100. * local) / 512.).to_array()
        });
        let corners = if odd_cell(x, z) {
            [2, 3, 1, 0]
        } else {
            [0, 2, 3, 1]
        };
        push_face(mesh, &corners.map(|i| points[i]), &corners.map(|i| uv[i]));
    }

    let lo = 408.5 / 512.;
    let hi = 508.5 / 512.;
    let uv = [[lo, lo], [lo, hi], [hi, hi], [hi, lo]];
    let corners = [min, Vec2::new(min.x, max.y), max, Vec2::new(max.x, min.y)];
    for (from, to) in corners.into_iter().zip(corners.into_iter().cycle().skip(1)) {
        let edge = to - from;
        let segments = (edge.length() / STEP) as u32;
        let step = edge / segments as f32;
        for index in 0..segments {
            let a = from + step * index as f32;
            let b = from + step * (index + 1) as f32;
            let (top_a, top_b) = (height(a), height(b));
            push_face(
                mesh,
                &[
                    xyz(a, top_a),
                    xyz(a, top_a - DEPTH),
                    xyz(b, top_b - DEPTH),
                    xyz(b, top_b),
                ],
                &uv,
            );
        }
    }

    let lo = 0.5 / 512.;
    let atlas = [[lo, lo], [hi, lo], [lo, hi], [hi, hi]];
    for (x, z) in cells() {
        let points = points_at(x, z).map(|point| point - Vec3::Y * DEPTH);
        // UVs can differ across the shared diagonal, so each triangle has its own corners.
        let (triangles, coordinates) = if odd_cell(x, z) {
            ([[0, 1, 2], [1, 3, 2]], [[0, 3, 2], [0, 1, 3]])
        } else {
            ([[1, 3, 0], [3, 2, 0]], [[0, 1, 2], [1, 3, 2]])
        };
        for (triangle, uv) in triangles.into_iter().zip(coordinates) {
            push_face(mesh, &triangle.map(|i| points[i]), &uv.map(|i| atlas[i]));
        }
    }
}

fn gable_end(mesh: &mut Mesh, left: Vec2, right: Vec2, ridge: Vec2, elevation: f32, rise: f32) {
    push_face(
        mesh,
        &[
            xyz(left, elevation),
            xyz(right, elevation),
            xyz(ridge, elevation + rise),
        ],
        &[[0., 1.], [1., 1.], [0.5, 0.]],
    );
}

fn push_face(mesh: &mut Mesh, positions: &[Vec3], uv: &[[f32; 2]]) {
    let Some(normal) = (positions[1] - positions[0])
        .cross(positions[2] - positions[0])
        .try_normalize()
    else {
        return;
    };
    let first = mesh.positions.len() as u32;
    mesh.positions
        .extend(positions.iter().map(|point| point.to_array()));
    mesh.normals
        .extend(positions.iter().map(|_| normal.to_array()));
    mesh.uvs.extend_from_slice(uv);
    for corner in 1..positions.len() as u32 - 1 {
        mesh.indices
            .extend([first, first + corner, first + corner + 1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_world::lot::LevelSpec;

    #[test]
    fn roof_atlas_orients_both_sides_of_an_x_axis_ridge() {
        let mut mesh = Mesh::default();
        atlas_gable_faces(
            &mut mesh,
            GridRect {
                min: [1, 1],
                max: [3, 5],
            },
            1.,
            3.,
            RoofShape::GableSurface {
                axis: Axis::X,
                rise: 1.,
                overhang: 0.5,
            },
        );
        for (row, expected) in [
            (0, [100.5, 406.5]),
            (4, [304.5, 100.5]),
            (5, [204.5, 0.5]),
            (9, [0.5, 306.5]),
        ] {
            let first = 4 * 6 * row;
            let index = (first..first + 4)
                .find(|&i| {
                    let [x, _, z] = mesh.positions[i];
                    x == 0.5 && z == 0.5 + row as f32 * 0.5
                })
                .unwrap();
            assert_eq!(mesh.uvs[index], expected.map(|texel| texel / 512.));
            assert!(mesh.normals[index][1] > 0.);
        }
    }

    #[test]
    fn each_of_two_gables_is_laid_out_with_the_atlas() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        let mut first = lot.roofs[0].clone();
        first.shape = RoofShape::GableSurface {
            axis: Axis::X,
            rise: 1.25,
            overhang: 0.5,
        };
        let mut second = first.clone();
        second.id = 2;
        second.bounds = GridRect {
            min: [8, 8],
            max: [12, 14],
        };
        second.shape = RoofShape::GableSurface {
            axis: Axis::Z,
            rise: 1.,
            overhang: 0.5,
        };
        lot.roofs = vec![first, second];
        let details = RoofDetails {
            atlas_gables: BTreeSet::from([1, 2]),
            ..RoofDetails::default()
        };
        let structures = prepare_structures_with_details(
            &lot,
            &details,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &RoomSurfaces::default(),
            &BTreeMap::new(),
        )?
        .unwrap();
        let mesh = &structures.mesh;
        for id in [1, 2] {
            let (index, _) = (structures.parts.iter().enumerate())
                .find(|(_, part)| part.kind == StructureKind::Roof && part.id == id)
                .unwrap();
            let range = &mesh.parts[index];
            let uvs: Vec<_> = mesh.triangles[range.start as usize..range.end as usize]
                .iter()
                .map(|&vertex| mesh.vertices[vertex as usize].uv.map(|part| part * 512.))
                .collect();
            // A corner of the plain, the ridge and the edge tile.
            for texel in [[100.5, 406.5], [304.5, 100.5], [408.5, 408.5]] {
                assert!(uvs.contains(&texel), "roof {id}: {texel:?}");
            }
            assert!(!uvs.contains(&[0., 0.]), "roof {id} is stretched");
        }
        Ok(())
    }

    #[test]
    fn only_slopes_with_the_saved_atlas_are_read_without_srgb() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        let key = |id: u32| Tgi {
            type_id: oh_formats::types::DDS,
            group: 0,
            instance: id.into(),
        };
        let [saved, product] = [900, 901];
        for id in [saved, product] {
            lot.materials.push(MaterialSpec {
                id,
                color: [128, 128, 128, 255],
                texture: Some(oh_world::lot::AssetKey(key(id))),
            });
        }
        let surface = |id, material| RoofSurface {
            id,
            level: lot.roofs[0].level,
            material,
            faces: vec![([[6., 3., 4.], [6., 3., 14.], [9., 4., 9.]], [[0.; 2]; 3])],
        };
        let mut details = RoofDetails {
            surfaces: vec![surface(88, saved), surface(89, product)],
            atlas: Some((key(saved), Vec::new())),
            ..RoofDetails::default()
        };
        let baked = |details: &RoofDetails| -> Result<_> {
            let structures = prepare_structures_with_details(
                &lot,
                details,
                &BTreeMap::new(),
                &BTreeMap::new(),
                &RoomSurfaces::default(),
                &BTreeMap::new(),
            )?;
            Ok(structures.unwrap().baked)
        };
        assert_eq!(baked(&details)?, BTreeSet::from([saved]));
        details.atlas = None;
        assert!(baked(&details)?.is_empty());
        Ok(())
    }

    #[test]
    fn walls_up_keeps_gable_ends_without_the_roof_slopes() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let roof = &lot.roofs[0];
        let gables = RoofDetails {
            walls: vec![RoofWalls {
                roof_id: roof.id,
                material: roof.material,
                faces: vec![(
                    [[6., 3.12, 4.], [6., 3.12, 14.], [6., 4.37, 9.]],
                    [[0.; 2]; 3],
                )],
                facing: None,
            }],
            ..RoofDetails::default()
        };
        let structures = prepare_structures_with_details(
            &lot,
            &gables,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &RoomSurfaces::default(),
            &BTreeMap::new(),
        )?
        .unwrap();
        let kinds = |view, roofs| -> Result<Vec<StructureKind>> {
            let mut visible = Vec::new();
            structures.visible_parts([0., 30., 0.], view, roofs, &mut visible)?;
            Ok(visible
                .into_iter()
                .map(|index| structures.parts[index].kind)
                .filter(|kind| matches!(kind, StructureKind::Roof | StructureKind::Gable))
                .collect())
        };
        use StructureKind::{Gable, Roof};
        assert_eq!(
            kinds(BuildingView::Exterior, RoofVisibility::Always)?,
            [Roof, Gable]
        );
        assert_eq!(
            kinds(BuildingView::Exterior, RoofVisibility::Hidden)?,
            [Gable]
        );
        assert!(kinds(BuildingView::Cutaway(1), RoofVisibility::ExteriorOnly)?.is_empty());
        assert!(kinds(BuildingView::WallsDown(1), RoofVisibility::Hidden)?.is_empty());
        Ok(())
    }

    #[test]
    fn the_inner_side_of_a_gable_takes_the_light_of_its_room() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let wall = GableWall {
            roof_id: lot.roofs[0].id,
            id: 900,
            level: 2,
            from: [6, 4],
            to: [6, 5],
            base: 3.12,
            top: [3.17, 3.42],
            height: 3.,
            front_outside: true,
            free: [false; 2],
            openings: Vec::new(),
        };
        // The graph names room 7 behind the wall and nothing in front of it.
        let rooms = RoomSurfaces {
            interior_walls: BTreeMap::from([(900, [false, true])]),
            wall_rooms: BTreeMap::from([(900, [0, 7])]),
            ..RoomSurfaces::default()
        };
        let structures = prepare_structures_with_details(
            &lot,
            &RoofDetails {
                near: vec![wall],
                ..RoofDetails::default()
            },
            &BTreeMap::from([(900, [11, 12])]),
            &BTreeMap::new(),
            &rooms,
            &BTreeMap::new(),
        )?
        .unwrap();
        for (material, lighting) in [(11, PartLighting::Exterior), (12, PartLighting::Interior)] {
            let index = (structures.parts.iter())
                .position(|part| part.kind == StructureKind::Gable && part.material == material)
                .context("missing gable side")?;
            let part = &structures.parts[index];
            assert_eq!(part.lighting, lighting);
            let range = &structures.mesh.parts[index];
            for &vertex in &structures.mesh.triangles[range.start as usize..range.end as usize] {
                let anchor = structures.lightmap_anchors[vertex as usize];
                let inner = matches!(
                    anchor,
                    LightmapAnchor::Wall { side: WallSide::Back, height, .. } if height >= 0.
                );
                assert_eq!(inner, lighting == PartLighting::Interior);
            }
        }
        Ok(())
    }

    #[test]
    fn a_gable_below_the_selected_storey_stays_and_its_own_storey_opens_it() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let roof = &lot.roofs[0];
        let wall = GableWall {
            roof_id: roof.id,
            id: 900,
            level: 1,
            from: [6, 4],
            to: [6, 5],
            base: 0.12,
            top: [0.17, 0.42],
            height: 3.,
            front_outside: true,
            free: [true, false],
            openings: Vec::new(),
        };
        let structures = prepare_structures_with_details(
            &lot,
            &RoofDetails {
                near: vec![wall],
                ..RoofDetails::default()
            },
            &BTreeMap::from([(900, [11, 12])]),
            &BTreeMap::new(),
            &RoomSurfaces::default(),
            &BTreeMap::new(),
        )?
        .unwrap();
        let sides = |x, view| -> Result<Vec<u32>> {
            let mut visible = Vec::new();
            let roofs = RoofVisibility::ExteriorOnly;
            structures.visible_parts([x, 10., 4.5], view, roofs, &mut visible)?;
            Ok(visible
                .into_iter()
                .map(|index| &structures.parts[index])
                .filter(|part| part.kind == StructureKind::Gable)
                .filter(|part| part.lighting != PartLighting::WallTop)
                .map(|part| part.material)
                .collect())
        };
        // The outside of the wall faces -X.
        assert_eq!(sides(-5., BuildingView::Cutaway(2))?, [11]);
        assert_eq!(sides(-5., BuildingView::WallsDown(2))?, [11]);
        assert_eq!(sides(15., BuildingView::Cutaway(1))?, [12]);
        assert!(sides(-5., BuildingView::Cutaway(1))?.is_empty());
        assert!(sides(15., BuildingView::WallsDown(1))?.is_empty());
        Ok(())
    }

    #[test]
    fn a_gable_wall_keeps_its_finishes_and_shows_its_cap_only_without_the_slopes() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let roof = &lot.roofs[0];
        let wall = GableWall {
            roof_id: roof.id,
            id: 900,
            level: roof.level,
            from: [6, 4],
            to: [6, 5],
            base: 3.,
            top: [3.05, 3.3],
            height: 3.,
            front_outside: true,
            free: [true, false],
            openings: Vec::new(),
        };
        let finishes = BTreeMap::from([(900, [11, 12])]);
        let structures = prepare_structures_with_details(
            &lot,
            &RoofDetails {
                near: vec![wall],
                ..RoofDetails::default()
            },
            &finishes,
            &BTreeMap::new(),
            &RoomSurfaces::default(),
            &BTreeMap::new(),
        )?
        .unwrap();
        // Finished sides are regular textures, not the distance-model atlas.
        assert!(structures.baked.is_empty());
        let gable = |eye, roofs| -> Result<Vec<(u32, PartLighting)>> {
            let mut visible = Vec::new();
            structures.visible_parts(eye, BuildingView::Exterior, roofs, &mut visible)?;
            Ok(visible
                .into_iter()
                .map(|index| &structures.parts[index])
                .filter(|part| part.kind == StructureKind::Gable)
                .map(|part| (part.material, part.lighting))
                .collect())
        };
        let cap = structures
            .parts
            .iter()
            .find(|part| {
                part.lighting == PartLighting::WallTop && part.kind == StructureKind::Gable
            })
            .context("missing gable cap")?
            .material;
        // The front of a +Z wall faces -X, so an eye at -X sees the front finish.
        let outside = [-5., 10., 4.5];
        assert_eq!(
            gable(outside, RoofVisibility::Hidden)?,
            [(11, PartLighting::Exterior), (cap, PartLighting::WallTop)]
        );
        assert_eq!(
            gable([15., 10., 4.5], RoofVisibility::Hidden)?,
            [(12, PartLighting::Exterior), (cap, PartLighting::WallTop)]
        );
        assert_eq!(
            gable(outside, RoofVisibility::Always)?,
            [(11, PartLighting::Exterior)]
        );
        Ok(())
    }

    #[test]
    fn gable_copies_are_each_drawn_only_from_their_own_side() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let roof = &lot.roofs[0];
        // The end plane is x = 6 and its outside is toward -x. The outer copy is wound
        // to face -x and the inner copy is the same triangle wound the other way.
        let outer = [[6., 3.12, 4.], [6., 3.12, 14.], [6., 4.37, 9.]];
        let inner = [outer[1], outer[0], outer[2]];
        let gable = |positions, front| RoofWalls {
            roof_id: roof.id,
            material: roof.material,
            faces: vec![(positions, [[0.; 2]; 3])],
            facing: Some((Vec2::new(6., 4.), Vec2::NEG_X, front)),
        };
        let structures = prepare_structures_with_details(
            &lot,
            &RoofDetails {
                walls: vec![gable(outer, true), gable(inner, false)],
                ..RoofDetails::default()
            },
            &BTreeMap::new(),
            &BTreeMap::new(),
            &RoomSurfaces::default(),
            &BTreeMap::new(),
        )?
        .unwrap();
        let mesh = structures.mesh();
        for (eye, expected_normal_x) in [([0., 30., 9.], -1.), ([10., 30., 9.], 1.)] {
            let mut visible = Vec::new();
            structures.visible_parts(
                eye,
                BuildingView::Exterior,
                RoofVisibility::Hidden,
                &mut visible,
            )?;
            let gables: Vec<_> = visible
                .into_iter()
                .filter(|&index| structures.parts[index].kind == StructureKind::Gable)
                .collect();
            assert_eq!(gables.len(), 1, "exactly one copy from {eye:?}");
            let range = mesh.parts[gables[0]].clone();
            for &index in &mesh.triangles[range.start as usize..range.end as usize] {
                let vertex = &mesh.vertices[index as usize];
                // The visible copy's winding normal points at the eye.
                assert_eq!(vertex.normal, [expected_normal_x, 0., 0.]);
                assert!((eye[0] - vertex.position[0]) * vertex.normal[0] > 0.);
            }
        }
        Ok(())
    }

    #[test]
    fn saved_exterior_omits_all_separately_drawn_building_parts() -> Result<()> {
        let structures = prepare_structures(&crate::lot_data::demo::courtyard())?.unwrap();
        let mut visible = vec![0, 1];
        structures.visible_parts(
            [0.; 3],
            BuildingView::SavedExterior,
            RoofVisibility::Always,
            &mut visible,
        )?;
        assert!(visible.is_empty());
        Ok(())
    }

    #[test]
    fn a_textured_wall_uses_only_the_material_on_the_viewed_side() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let wall = &lot.walls[0];
        let materials = [lot.materials[0].id, lot.materials[1].id];
        let structures = prepare_structures_with_details(
            &lot,
            &RoofDetails::default(),
            &BTreeMap::from([(wall.id, materials)]),
            &BTreeMap::new(),
            &RoomSurfaces::default(),
            &BTreeMap::new(),
        )?
        .unwrap();
        let start = grid_point(wall.from, lot.cell_size);
        let end = grid_point(wall.to, lot.cell_size);
        let normal = (end - start).perp().normalize();
        let cap = structures.materials.last().unwrap();
        assert_eq!(cap.color, WALL_TOP_COLOR);
        let mut visible = Vec::new();
        for (offset, material) in [normal, -normal].into_iter().zip(materials) {
            let p = (start + end) * 0.5 + offset;
            structures.visible_parts(
                [p.x, 0., p.y],
                BuildingView::Exterior,
                RoofVisibility::Always,
                &mut visible,
            )?;
            let drawn: Vec<_> = visible
                .iter()
                .map(|&i| &structures.parts[i])
                .filter(|part| part.kind == StructureKind::Wall && part.id == wall.id)
                .map(|part| part.material)
                .collect();
            // The textureless top cap is drawn from both sides.
            assert_eq!(drawn, [material, cap.id]);
        }
        Ok(())
    }

    #[test]
    fn room_surfaces_mark_inner_wall_sides_and_room_floors_as_interior() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let wall = &lot.walls[0];
        let floor = &lot.floors[0];
        let materials = [lot.materials[0].id, lot.materials[1].id];
        let [width, depth] = lot.size;
        let mut cells = vec![false; (width * depth) as usize];
        for x in floor.bounds.min[0]..floor.bounds.max[0] {
            for z in floor.bounds.min[1]..floor.bounds.max[1] {
                cells[(x * depth + z) as usize] = true;
            }
        }
        let rooms = RoomSurfaces {
            interior_walls: BTreeMap::from([(wall.id, [true, false])]),
            size: lot.size,
            interior_cells: BTreeMap::from([(floor.level, cells)]),
            ..RoomSurfaces::default()
        };
        assert!(rooms.interior_floor(floor.level, floor.bounds));
        let caps = [None, Some([79, 75, 75, 255])].map(|wall_top| RoomSurfaces {
            wall_top,
            ..RoomSurfaces::default()
        });
        for (surfaces, color) in caps.iter().zip([WALL_TOP_COLOR, [79, 75, 75, 255]]) {
            let structures = prepare_structures_with_details(
                &lot,
                &RoofDetails::default(),
                &BTreeMap::new(),
                &BTreeMap::new(),
                surfaces,
                &BTreeMap::new(),
            )?
            .context("no building")?;
            assert_eq!(structures.materials.last().map(|m| m.color), Some(color));
        }
        let wider = GridRect {
            min: floor.bounds.min,
            max: [width + 1, floor.bounds.max[1]],
        };
        assert!(!rooms.interior_floor(floor.level, wider));
        assert!(!rooms.interior_floor(floor.level + 1, floor.bounds));
        let structures = prepare_structures_with_details(
            &lot,
            &RoofDetails::default(),
            &BTreeMap::from([(wall.id, materials)]),
            &BTreeMap::new(),
            &rooms,
            &BTreeMap::new(),
        )?
        .unwrap();
        let (mut sides, mut caps) = (0, 0);
        for part in structures.parts() {
            match part.kind {
                StructureKind::Wall if part.id == wall.id => match part.facing {
                    Some((_, _, front)) => {
                        assert_eq!(part.lighting, room_lighting(front));
                        sides += 1;
                    }
                    // The top cap takes the WallTop light even over an interior side.
                    None => {
                        assert_eq!(part.lighting, PartLighting::WallTop);
                        caps += 1;
                    }
                },
                StructureKind::Floor if part.id == floor.id => {
                    assert_eq!(part.lighting, PartLighting::Interior)
                }
                _ => assert_ne!(part.lighting, PartLighting::Interior),
            }
        }
        // Each side and the cap have a full-height, a lowered and two sloped copies; the
        // full cap is split where the floor of the level above lies on it.
        assert_eq!((sides, caps), (8, 5));
        Ok(())
    }

    #[test]
    fn a_wall_cap_under_the_floor_above_is_drawn_only_while_that_floor_is_hidden() -> Result<()> {
        // Wall 10 is 3 m high on level 1 (0.12 m) along z = 5, and level 2 (3.12 m)
        // has a floor on the z > 5 side, so the inner cap half shares its plane.
        let lot = crate::lot_data::demo::courtyard();
        let structures = prepare_structures(&lot)?.unwrap();
        let mesh = structures.mesh();
        let cap_depths = |view| -> Result<Vec<f32>> {
            let mut visible = Vec::new();
            structures.visible_parts([12., 30., 9.], view, RoofVisibility::Hidden, &mut visible)?;
            Ok(visible
                .iter()
                .filter(|&&i| {
                    let part = &structures.parts[i];
                    part.id == 10 && part.lighting == PartLighting::WallTop && !part.lowered()
                })
                .flat_map(|&i| mesh.parts[i].clone())
                .map(|i| mesh.vertices[mesh.triangles[i as usize] as usize].position)
                .inspect(|position| assert!((position[1] - 3.12).abs() < 1e-5))
                .map(|position| position[2])
                .collect())
        };
        let half = walls::WALL_THICKNESS * 0.5;
        let exterior = cap_depths(BuildingView::Exterior)?;
        assert!(!exterior.is_empty());
        assert!(exterior
            .iter()
            .all(|&z| z <= 5. + 1e-5 && z >= 5. - half - 1e-5));
        let opened = cap_depths(BuildingView::Cutaway(1))?;
        assert!(opened.iter().any(|&z| z > 5. + half - 1e-5));
        assert!(opened.iter().any(|&z| z < 5. - half + 1e-5));
        Ok(())
    }

    #[test]
    fn the_ground_hides_the_half_of_a_basement_wall_cap_that_it_covers() -> Result<()> {
        // Level 2 stands on the ground at 3.12 m, where wall 10 of the level below ends.
        // The ground is cut open on the z > 5 side of the wall.
        let mut lot = crate::lot_data::demo::courtyard();
        lot.floors.retain(|floor| floor.level != 2);
        let [width, depth] = lot.size;
        let cells: Vec<_> = (0..width * depth).map(|cell| cell / width < 5).collect();
        let sides = |lot: &LotSpec, view| -> Result<[bool; 2]> {
            let surfaces = RoomSurfaces {
                ground: Some(IntactGround {
                    level: 2,
                    cells: cells.clone(),
                }),
                ..RoomSurfaces::default()
            };
            let structures = prepare_structures_with_details(
                lot,
                &RoofDetails::default(),
                &BTreeMap::new(),
                &BTreeMap::new(),
                &surfaces,
                &BTreeMap::new(),
            )?
            .unwrap();
            let mesh = structures.mesh();
            let mut visible = Vec::new();
            structures.visible_parts([12., 30., 9.], view, RoofVisibility::Hidden, &mut visible)?;
            let depths = (visible.iter())
                .filter(|&&i| {
                    let part = &structures.parts[i];
                    part.id == 10 && part.lighting == PartLighting::WallTop && !part.lowered()
                })
                .flat_map(|&i| mesh.parts[i].clone())
                .map(|i| mesh.vertices[mesh.triangles[i as usize] as usize].position[2]);
            let depths: Vec<_> = depths.collect();
            Ok([
                depths.iter().any(|&z| z < 5. - 1e-3),
                depths.iter().any(|&z| z > 5. + 1e-3),
            ])
        };
        // The ground is somewhere else.
        lot.terrain.heights.fill(0.);
        assert_eq!(sides(&lot, BuildingView::Exterior)?, [true; 2]);
        lot.terrain.heights.fill(3.12);
        assert_eq!(sides(&lot, BuildingView::Exterior)?, [false, true]);
        assert_eq!(sides(&lot, BuildingView::WallsUp(2))?, [false, true]);
        // A view from below the ground keeps the top.
        assert_eq!(sides(&lot, BuildingView::WallsUp(1))?, [true; 2]);
        Ok(())
    }

    fn visible_wall_heights(structures: &Structures, visible: &[usize]) -> Vec<(u32, u32, f32)> {
        let mesh = structures.mesh();
        visible
            .iter()
            .map(|&i| (&structures.parts[i], &mesh.parts[i]))
            .filter(|(part, _)| part.kind == StructureKind::Wall)
            .map(|(part, range)| {
                let top = range
                    .clone()
                    .map(|i| mesh.vertices[mesh.triangles[i as usize] as usize].position[1])
                    .fold(f32::NEG_INFINITY, f32::max);
                (
                    part.id,
                    part.level,
                    top - structures.elevations[&part.level],
                )
            })
            .collect()
    }

    #[test]
    fn wall_focus_opens_a_gap_only_in_the_open_cutaway() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.walls.truncate(3);
        let level = lot.walls[0].level;
        let segments = [[[3, 4], [3, 3]], [[3, 4], [4, 4]], [[4, 4], [5, 4]]];
        for (wall, [from, to]) in lot.walls.iter_mut().zip(segments) {
            wall.level = level;
            wall.room = None;
            wall.from = from;
            wall.to = to;
            wall.openings.clear();
        }
        // Without rooms nothing but the focus opens the walls.
        let ids = lot.walls.iter().map(|wall| wall.id);
        let rooms = RoomSurfaces {
            inside_walls: ids.map(|id| (id, [false; 2])).collect(),
            ..RoomSurfaces::default()
        };
        let structures = prepare_structures_with_details(
            &lot,
            &RoofDetails::default(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &rooms,
            &BTreeMap::new(),
        )?
        .unwrap();
        let ids = |view, focus| -> Result<BTreeSet<(u32, [bool; 2])>> {
            let mut visible = Vec::new();
            let gaze = Gaze {
                focus,
                ..Gaze::from_eye([6., 1., 3.25])
            };
            let lowered = structures.lowered_walls(gaze, view);
            structures.visible_parts_from(
                gaze,
                view,
                (&lowered, false),
                RoofVisibility::Hidden,
                &mut visible,
            )?;
            Ok(visible
                .into_iter()
                .map(|i| &structures.parts[i])
                .filter(|p| p.kind == StructureKind::Wall)
                .map(|p| (p.id, p.raised))
                .collect())
        };
        let [first, second, third] = [0, 1, 2].map(|i| lot.walls[i].id);
        let point = Some([2.5, 1., 3.25]);
        assert_eq!(
            ids(BuildingView::Cutaway(level), None)?,
            [first, second, third].map(|id| (id, [true; 2])).into()
        );
        assert_eq!(
            ids(BuildingView::Cutaway(level), point)?,
            [
                (first, [false; 2]),
                (second, [false, true]),
                (third, [true; 2])
            ]
            .into()
        );
        for view in [
            BuildingView::Exterior,
            BuildingView::SavedExterior,
            BuildingView::WallsUp(level),
            BuildingView::WallsDown(level),
        ] {
            assert_eq!(ids(view, point)?, ids(view, None)?);
        }
        Ok(())
    }

    #[test]
    fn a_half_wall_is_lowered_but_never_cut_away() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        let level = lot.walls[0].level;
        lot.walls.truncate(2);
        for (wall, x) in lot.walls.iter_mut().zip([3, 5]) {
            wall.level = level;
            wall.room = None;
            wall.from = [x, 3];
            wall.to = [x, 4];
            wall.openings.clear();
        }
        let [low, high] = [lot.walls[0].id, lot.walls[1].id];
        let floor = lot.levels.iter().find(|l| l.id == level).unwrap().elevation;
        let heights = BTreeMap::from([(
            low,
            WallHeights {
                bottom: [floor; 2],
                top: [floor + HALF_WALL_HEIGHT; 2],
                half_wall: Some("0418FE2A:00000000:AEA22B2BC2D2228D".parse()?),
            },
        )]);
        let structures = prepare_structures_with_details(
            &lot,
            &RoofDetails::default(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &RoomSurfaces::default(),
            &heights,
        )?
        .unwrap();
        let ids = |x: f32, view, focus| -> Result<BTreeSet<(u32, bool)>> {
            let mut visible = Vec::new();
            let gaze = Gaze {
                focus,
                ..Gaze::from_eye([x, 9., 3.5])
            };
            let lowered = structures.lowered_walls(gaze, view);
            structures.visible_parts_from(
                gaze,
                view,
                (&lowered, false),
                RoofVisibility::Hidden,
                &mut visible,
            )?;
            let parts = visible.into_iter().map(|i| &structures.parts[i]);
            Ok(parts
                .filter(|p| p.kind == StructureKind::Wall)
                .map(|p| (p.id, p.lowered()))
                .collect())
        };
        // Each side of the camera's plane, then a focus path across both walls.
        for (x, focus) in [(-9., None), (30., None), (30., Some([1.5, floor, 3.5]))] {
            let shown = ids(x, BuildingView::Cutaway(level), focus)?;
            assert!(shown.contains(&(low, false)), "{x} {focus:?}: {shown:?}");
        }
        let shown = ids(30., BuildingView::WallsDown(level), None)?;
        assert_eq!(shown, [(low, true), (high, true)].into());
        Ok(())
    }

    #[test]
    fn walls_down_lowers_only_the_opened_level() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        let mut levels = lot.levels.clone();
        levels.sort_by(|a, b| a.elevation.total_cmp(&b.elevation));
        let [lower, upper] = [levels[0].id, levels[1].id];
        lot.walls
            .retain(|wall| [lower, upper].contains(&wall.level));
        assert!([lower, upper]
            .iter()
            .all(|level| lot.walls.iter().any(|wall| wall.level == *level)));
        let structures = prepare_structures(&lot)?.unwrap();
        let mut visible = Vec::new();
        let view = BuildingView::WallsDown(upper);
        structures.visible_parts([0., 30., 0.], view, RoofVisibility::Hidden, &mut visible)?;
        let parts = visible.iter().map(|&i| &structures.parts[i]);
        let shown: BTreeSet<_> = parts
            .filter(|part| part.kind == StructureKind::Wall)
            .map(|part| (part.level, part.lowered()))
            .collect();
        assert_eq!(shown, [(lower, false), (upper, true)].into());
        Ok(())
    }

    #[test]
    fn walls_down_lowers_every_wall_of_the_shown_levels() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let structures = prepare_structures(&lot)?.unwrap();
        let mut visible = Vec::new();
        let center = [lot.size[0] as f32 * 0.5, 30., lot.size[1] as f32 * 0.5];
        for (view, lowered) in [
            (BuildingView::WallsDown(1), true),
            (BuildingView::Cutaway(1), false),
        ] {
            structures.visible_parts(center, view, RoofVisibility::Hidden, &mut visible)?;
            let walls = visible_wall_heights(&structures, &visible);
            assert!(walls.iter().all(|&(_, level, _)| level == 1));
            assert_eq!(
                walls
                    .iter()
                    .all(|&(.., top)| top <= WALLS_DOWN_HEIGHT + 1e-5),
                lowered
            );
            if lowered {
                let mut ids: Vec<_> = walls.iter().map(|&(id, ..)| id).collect();
                ids.sort_unstable();
                ids.dedup();
                let expected = lot.walls.iter().filter(|wall| wall.level == 1).count();
                assert_eq!(ids.len(), expected);
            }
        }
        structures.visible_parts(
            center,
            BuildingView::Exterior,
            RoofVisibility::Hidden,
            &mut visible,
        )?;
        assert!(visible_wall_heights(&structures, &visible)
            .iter()
            .all(|&(.., top)| top > WALLS_DOWN_HEIGHT));
        Ok(())
    }

    #[test]
    fn walls_down_keeps_the_floors_of_the_cutaway() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let structures = prepare_structures(&lot)?.unwrap();
        let eye = [lot.size[0] as f32 * 0.5, 30., -10.];
        let floors = |view| -> Result<Vec<usize>> {
            let mut visible = Vec::new();
            structures.visible_parts(eye, view, RoofVisibility::Hidden, &mut visible)?;
            Ok(visible
                .into_iter()
                .filter(|&i| structures.parts[i].kind == StructureKind::Floor)
                .collect())
        };
        let cutaway = floors(BuildingView::Cutaway(1))?;
        assert!(!cutaway.is_empty());
        assert_eq!(floors(BuildingView::WallsDown(1))?, cutaway);
        Ok(())
    }

    #[test]
    fn a_sloped_wall_is_closed_above_its_opening_once() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        for wall in &mut lot.walls {
            wall.openings = vec![oh_world::lot::Opening {
                along: [0., 1.],
                vertical: [1., 2.],
            }];
        }
        let structures = prepare_structures(&lot)?.unwrap();
        let parts = &structures.parts;
        assert!(parts.iter().any(|part| part.under.is_some()));
        let sloped = |part: &&StructurePart| {
            part.kind == StructureKind::Wall && part.raised[0] != part.raised[1]
        };
        assert!(parts.iter().any(|part| sloped(&part)));
        assert!(parts.iter().filter(sloped).all(|part| part.under.is_none()));
        Ok(())
    }

    #[test]
    fn a_window_closes_only_where_its_wall_slopes_down_from_an_outer_wall() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        for wall in &mut lot.walls {
            wall.openings = vec![oh_world::lot::Opening {
                along: [0.25, 0.75],
                vertical: [0., 2.],
            }];
        }
        let id = lot.walls[0].id;
        let build = |cuts: &Cuts, class: Option<WallClass>| {
            let surfaces = RoomSurfaces {
                wall_classes: (lot.walls.iter())
                    .filter_map(|wall| Some((wall.id, class?)))
                    .collect(),
                ..Default::default()
            };
            let none = &BTreeMap::new();
            let roofs = &RoofDetails::default();
            prepare_with_openings(
                &lot,
                roofs,
                none,
                &BTreeMap::new(),
                &surfaces,
                &BTreeMap::new(),
                cuts,
            )
        };
        // Triangles of the wall drawn for each way to lower it.
        let sizes = |structures: Option<Structures>, build_mode| {
            let structures = structures.unwrap();
            let level = lot.walls[0].level;
            [[true; 2], [false; 2], [true, false], [false, true]].map(|raised| {
                let lowered = BTreeMap::from([(id, raised)]);
                let mut visible = Vec::new();
                structures
                    .visible_parts_from(
                        Gaze::from_eye([0., 30., 0.]),
                        BuildingView::Cutaway(level),
                        (&lowered, build_mode),
                        RoofVisibility::Hidden,
                        &mut visible,
                    )
                    .unwrap();
                (visible.iter())
                    .filter(|&&i| structures.parts[i].kind == StructureKind::Wall)
                    .filter(|&&i| structures.parts[i].id == id)
                    .map(|&i| structures.mesh.parts[i].len())
                    .sum::<usize>()
            })
        };
        let window = Cuts {
            without_windows: BTreeMap::from([(id, Vec::new())]),
            ..Cuts::default()
        };
        let open = sizes(build(&Cuts::default(), None)?, false);
        let closed = sizes(build(&window, None)?, false);
        assert_eq!(closed[..2], open[..2]);
        assert_ne!(closed[2], open[2]);
        assert_ne!(closed[3], open[3]);
        assert!(open.iter().all(|&size| size > 0) && closed.iter().all(|&size| size > 0));
        // Build mode leaves the window in sight, and so its opening.
        assert_eq!(sizes(build(&window, None)?, true), open);
        // Attic walls make no outer wall, so the opening stays.
        let attic = Some(WallClass {
            category: 2,
            cuts: true,
        });
        assert_eq!(
            sizes(build(&window, attic)?, false),
            sizes(build(&Cuts::default(), attic)?, false)
        );
        Ok(())
    }

    #[test]
    fn a_lowered_wall_keeps_its_door_gap() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.walls.truncate(1);
        let wall = &mut lot.walls[0];
        wall.height = 3.;
        wall.openings = vec![oh_world::lot::Opening {
            along: [0.25, 0.5],
            vertical: [0., 2.],
        }];
        let level = wall.level;
        let structures = prepare_structures(&lot)?.unwrap();
        let mut visible = Vec::new();
        structures.visible_parts(
            [0., 30., 0.],
            BuildingView::WallsDown(level),
            RoofVisibility::Hidden,
            &mut visible,
        )?;
        let mesh = structures.mesh();
        let from = grid_point(lot.walls[0].from, lot.cell_size);
        let to = grid_point(lot.walls[0].to, lot.cell_size);
        let along = |v: u32| {
            let p = mesh.vertices[mesh.triangles[v as usize] as usize].position;
            (Vec2::new(p[0], p[2]) - from).dot(to - from) / (to - from).length_squared()
        };
        let mut drawn = 0;
        let covered = visible
            .iter()
            .filter(|&&i| structures.parts[i].kind == StructureKind::Wall)
            .flat_map(|&i| mesh.parts[i].clone().step_by(3))
            .any(|first| {
                drawn += 1;
                let at: Vec<_> = (first..first + 3).map(along).collect();
                let lo = at.iter().copied().fold(f32::INFINITY, f32::min);
                let hi = at.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                lo < 0.375 && hi > 0.375
            });
        assert!(drawn > 0);
        assert!(!covered, "the lowered wall must not close the door gap");
        Ok(())
    }

    #[test]
    fn a_basement_counts_as_shown_only_once_its_level_is_opened() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.levels.insert(
            0,
            LevelSpec {
                id: 7,
                elevation: -3.,
            },
        );
        let structures = prepare_structures(&lot)?.unwrap();
        assert!(!structures.basement_shown(BuildingView::Exterior));
        assert!(!structures.basement_shown(BuildingView::SavedExterior));
        assert!(structures.basement_shown(BuildingView::Cutaway(7)));
        assert!(structures.basement_shown(BuildingView::WallsDown(1)));
        assert!(structures.level_shown(BuildingView::Cutaway(1), 1));
        assert!(!structures.level_shown(BuildingView::Cutaway(1), 2));
        assert!(structures.level_shown(BuildingView::Exterior, 2));
        assert!(!structures.level_shown(BuildingView::Exterior, 7));
        assert!(!structures.level_shown(BuildingView::Exterior, 99));
        Ok(())
    }

    #[test]
    fn a_wall_can_use_its_own_elevation_within_a_level() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.walls.truncate(1);
        let wall = &mut lot.walls[0];
        wall.height = 3.;
        wall.openings.clear();
        let (id, level) = (wall.id, wall.level);
        let structures = prepare_structures_with_details(
            &lot,
            &RoofDetails::default(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &RoomSurfaces::default(),
            &BTreeMap::from([(
                id,
                WallHeights {
                    bottom: [0.75; 2],
                    top: [0.75 + lot.walls[0].height; 2],
                    half_wall: None,
                },
            )]),
        )?
        .unwrap();
        let (ordinal, part) = structures
            .parts()
            .iter()
            .enumerate()
            .find(|(_, part)| part.kind == StructureKind::Wall && part.id == id)
            .unwrap();
        assert_eq!(part.level, level);
        let mesh = structures.mesh();
        let mut heights: Vec<_> = mesh.parts[ordinal]
            .clone()
            .map(|i| mesh.vertices[mesh.triangles[i as usize] as usize].position[1])
            .collect();
        heights.sort_by(f32::total_cmp);
        heights.dedup();
        assert_eq!(heights, [0.75, 3.75]);
        Ok(())
    }

    #[test]
    fn a_mixed_floor_draws_only_its_painted_sectors_at_the_correct_elevation() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.floors.truncate(1);
        let floor = &lot.floors[0];
        for (heights, center_elevation, expected_y) in [
            ([0., 1., 1., 0.], None, 0.5),
            ([0., 1., 0., 2.], Some(1.5), 1.5),
        ] {
            let structures = prepare_structures_with_details(
                &lot,
                &RoofDetails::default(),
                &BTreeMap::new(),
                &BTreeMap::from([(
                    floor.id,
                    FloorDetail {
                        ceiling: [None; 4],
                        elevations: Some(heights),
                        center_elevation,
                        sectors: Some([Some(floor.material), None, None, None]),
                    },
                )]),
                &RoomSurfaces::default(),
                &BTreeMap::new(),
            )?
            .unwrap();
            let floor_parts: Vec<_> = structures
                .parts()
                .iter()
                .enumerate()
                .filter(|(_, part)| part.kind == StructureKind::Floor)
                .collect();
            assert_eq!(floor_parts.len(), 1);
            let mesh = structures.mesh();
            let triangle = mesh.parts[floor_parts[0].0].clone();
            assert_eq!(triangle.len(), 3);
            let vertices: Vec<_> = triangle
                .map(|index| mesh.vertices[mesh.triangles[index as usize] as usize].position)
                .collect();
            let min = grid_point(floor.bounds.min, lot.cell_size);
            let max = grid_point(floor.bounds.max, lot.cell_size);
            assert!(vertices.contains(&[min.x, heights[0], min.y]));
            assert!(vertices.contains(&[max.x, heights[3], min.y]));
            assert!(vertices.contains(&[(min.x + max.x) * 0.5, expected_y, (min.y + max.y) * 0.5]));
        }
        Ok(())
    }
    #[test]
    fn only_full_coplanar_ground_floors_hide_their_terrain_cells() {
        let mut lot = crate::lot_data::demo::courtyard();
        let [width, depth] = lot.size;
        let ground = 0.25;
        lot.levels = vec![
            oh_world::lot::LevelSpec {
                id: 0,
                elevation: ground,
            },
            oh_world::lot::LevelSpec {
                id: 1,
                elevation: 3.,
            },
        ];
        lot.terrain.heights = vec![ground; ((width + 1) * (depth + 1)) as usize];
        let template = lot.floors[0].clone();
        let cell = |id, level, x, z| oh_world::lot::FloorSpec {
            id,
            level,
            bounds: GridRect {
                min: [x, z],
                max: [x + 1, z + 1],
            },
            ..template.clone()
        };
        lot.floors = vec![
            cell(0, 0, 0, 0),
            cell(1, 0, 1, 0),
            cell(2, 0, 2, 0),
            cell(3, 1, 3, 0),
        ];
        let details = BTreeMap::from([
            (
                1,
                FloorDetail {
                    sectors: Some([Some(0), None, Some(0), Some(0)]),
                    ..Default::default()
                },
            ),
            (
                2,
                FloorDetail {
                    elevations: Some([ground + 0.5; 4]),
                    ..Default::default()
                },
            ),
        ]);
        let holes = floor_covered_terrain_cells(&lot, &details, 0);
        assert_eq!(holes.len(), (width * depth) as usize);
        assert_eq!(&holes[..4], [true, false, false, false]);
        assert_eq!(holes.iter().filter(|hole| **hole).count(), 1);
        lot.terrain.heights[1] = ground + 0.01;
        assert!(!floor_covered_terrain_cells(&lot, &details, 0)[0]);
        lot.levels[1].elevation = ground;
        let shifted = floor_covered_terrain_cells(&lot, &details, 1);
        assert_eq!(&shifted[..4], [false, false, false, true]);
    }
}
