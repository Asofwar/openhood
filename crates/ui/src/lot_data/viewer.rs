use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec3};
use oh_assets::{
    camera_profile::{InstalledCameraProfile, WORLD_FOV},
    AssetServer,
};
use oh_dbpf::Tgi;
use oh_render::{
    character_material::Compositor,
    preview::{
        wgpu, CameraView, CaptureLight, GammaCurve, GpuFarTerrainAtlas, GpuImage, GpuMesh,
        MirrorMode, ObjectLamp, PendingSceneTiming, PrecipitationDraw, PreparedMesh,
        PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneLight, SceneMirror,
        SceneProbe, SceneRenderer, SeaMaterialSource, SeaProfile, SkyGradient, StaticBatch,
        TerrainFog, TerrainPaintLayer, TerrainShadowCamera, TerrainShadowFrame, Vertex,
        ViewFrustum, WorldFarTerrainSource, WorldTerrainChunk, WorldTerrainLightMaps,
        WorldTerrainNormalMaps, WorldTerrainPaint,
    },
    terrain::{self, Paint},
};
use oh_vfs::{GameInstall, Source, Vfs};
use oh_world::lot::{CharacterFrame, LevelSpec, LotScene, LotSpec};
use oh_world::lot_detail::Status as LotDetailStatus;
use oh_world::lot_lighting::{outdoor_lamps, RigLight, OUTDOOR_LAMPS};

use super::{
    demo, installed,
    installed::{
        land_rim::{distant_neighbours, Rim},
        lot_context,
        terrain_lod::TerrainLod,
        world_ground::{CameraPaint, WorldGround},
        world_mesh::{self, Levels as WorldMeshLevels},
    },
    interior_lightmap_solver::{self, SolverLightmaps},
    interior_lightmaps,
    objects::{self, LotObjectGpu, LotObjects, ObjectStates, ObjectStatus},
    outer_shading, prepare_terrain_with_holes,
    structures::{
        self, prepare_with_openings, BuildingView, RoofDetails, RoofVisibility, StructureKind,
        Structures,
    },
};
use crate::viewer_data::{
    decode_image, load_default_diffuse_probe, load_default_specular_probe,
    load_sky_reflection_placeholder, TextureOptions,
};

const EXTERIOR_PROBE_INTERVAL: Duration = Duration::from_secs(900);

struct ExteriorProbe {
    target: SceneProbe,
    objects: LotObjects,
    /// When the last capture began. Without it the capture starts (again).
    requested_at: Option<Instant>,
    /// Views, light and next face of a capture that takes one face a frame.
    capture: Option<([CameraView; 6], SceneLight, usize)>,
    /// How long the capture has waited for objects without memory.
    wait: Option<PictureWait>,
    /// Which hours the captures are for, once the sky of the world is known.
    clock: Option<sky::ReflectionClock>,
}

struct WorldTerrainSelection {
    settings: TerrainLod,
    origin: [f32; 2],
    axes: [[f32; 2]; 2],
    origin_y: f32,
    origins: Vec<[u32; 2]>,
    current: Option<u8>,
}

struct WorldTerrainShadow {
    camera: TerrainShadowCamera,
    resolution: u32,
}

struct WorldContextMesh {
    mesh: GpuMesh,
    bounds: [[f32; 3]; 2],
    lot: Option<u64>,
    /// The tile that this distant land covers.
    tile: Option<[u32; 2]>,
    border: Option<Border>,
}

/// The border of a sharp mesh, which follows the detail of the tiles around it.
struct Border {
    rim: Rim,
    vertices: Vec<Vertex>,
    /// The distant neighbours that the mesh on the GPU has been made for.
    distant: u8,
}

struct SeaSurface {
    surface: WorldContextMesh,
    surface_y: f32,
}

#[derive(Clone, Copy)]
struct NeighborhoodSource<'a> {
    /// The terrain package supplies streets and sea even when the lot comes from a save.
    world: &'a Path,
    /// The package listing the lots and their current distance models.
    lots: &'a Path,
    /// The world a save overrides; it holds the distance models the save leaves out.
    base_world: Option<&'a Path>,
    instance: u64,
    origin: [f32; 3],
    heading: f32,
}

struct NeighborhoodModel {
    instance: u64,
    mesh: PreparedMesh,
    albedo: Vec<Tgi>,
    ao: Vec<Option<Tgi>>,
}

#[derive(Default)]
struct NeighborhoodPlan {
    models: Vec<NeighborhoodModel>,
    images: BTreeMap<Tgi, PreparedTexture>,
    remaining_bytes: usize,
}

struct DistantWorldContext {
    atlas: GpuFarTerrainAtlas,
    terrain: Vec<WorldContextMesh>,
    neighbors: Vec<WorldContextMesh>,
    issues: Vec<String>,
    remaining_bytes: usize,
}

/// A tile of the land, or the streets on it, at the two levels of detail.
struct ExteriorTerrainChunk {
    tile: [u32; 2],
    sparse: Option<WorldContextMesh>,
    dense: Option<WorldContextMesh>,
}

impl ExteriorTerrainChunk {
    /// Whether the tile shows its sharp mesh.
    fn is_sharp(&self, near: bool) -> bool {
        self.dense.is_some() && (near || self.sparse.is_none())
    }

    fn batch(
        &self,
        near: bool,
        visible: impl Fn([[f32; 3]; 2]) -> bool,
    ) -> Option<StaticBatch<'_>> {
        let (first, second) = if near {
            (&self.dense, &self.sparse)
        } else {
            (&self.sparse, &self.dense)
        };
        first
            .as_ref()
            .or(second.as_ref())?
            .batch_if_visible(visible)
    }
}

impl WorldContextMesh {
    fn new(mesh: GpuMesh, prepared: &PreparedMesh) -> Self {
        let bounds = prepared.vertices.iter().fold(
            [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]],
            |[mut min, mut max], vertex| {
                for (axis, value) in vertex.position.into_iter().enumerate() {
                    min[axis] = min[axis].min(value);
                    max[axis] = max[axis].max(value);
                }
                [min, max]
            },
        );
        Self {
            mesh,
            bounds,
            lot: None,
            tile: None,
            border: None,
        }
    }

    /// Lets the border of a sharp mesh move.
    fn with_rim(mut self, prepared: &PreparedMesh, rim: Rim) -> Self {
        if let Some([low, high]) = rim.heights() {
            self.bounds[0][1] = self.bounds[0][1].min(low);
            self.bounds[1][1] = self.bounds[1][1].max(high);
            self.border = Some(Border {
                rim,
                vertices: prepared.vertices.clone(),
                distant: 0,
            });
        }
        self
    }

    /// Joins the border to the given distant neighbours.
    fn level(&mut self, device: &wgpu::Device, distant: u8) -> Result<()> {
        if let Some(border) = &mut self.border {
            if border.distant != distant {
                border.rim.level(distant, &mut border.vertices);
                self.mesh.replace_vertices(device, &border.vertices)?;
                border.distant = distant;
            }
        }
        Ok(())
    }

    fn batch_if_visible(&self, visible: impl Fn([[f32; 3]; 2]) -> bool) -> Option<StaticBatch<'_>> {
        visible(self.bounds).then_some(StaticBatch {
            mesh: &self.mesh,
            parts: None,
        })
    }
}

impl WorldTerrainSelection {
    fn near_chunks(&self, camera: &CameraView) -> u8 {
        let [x, _, z] = camera.target();
        let world_target = std::array::from_fn(|axis| {
            self.origin[axis] + x * self.axes[0][axis] + z * self.axes[1][axis]
        });
        let eye_y = self.origin_y + camera.eye()[1];
        self.settings
            .near_chunks(world_target, eye_y, &self.origins)
    }

    fn update(&mut self, queue: &wgpu::Queue, terrain: &GpuMesh, camera: &CameraView) -> u8 {
        let mask = self.near_chunks(camera);
        if self.current != Some(mask) {
            terrain.set_world_terrain_near_detail(
                queue,
                mask,
                self.settings.near_baked_texel_metres(),
            );
            self.current = Some(mask);
        }
        mask
    }
}

impl ExteriorProbe {
    /// The reflection no longer shows the scene: it is taken again at once.
    fn scene_changed(&mut self) {
        self.requested_at = None;
        self.wait = None;
        if let Some(clock) = &mut self.clock {
            clock.restart();
        }
    }

    fn until_capture(&self) -> Duration {
        if self.capture.is_some() {
            return Duration::ZERO;
        }
        if let Some(clock) = &self.clock {
            return clock.until_due();
        }
        self.requested_at.map_or(Duration::ZERO, |requested_at| {
            EXTERIOR_PROBE_INTERVAL.saturating_sub(requested_at.elapsed())
        })
    }
}

/// Free-movement camera shared by the interactive viewer and reproducible routes.
#[derive(Clone, Copy, Debug)]
pub struct LotCamera {
    pub eye: Vec3,
    yaw: f32,
    /// Slope of the line from the eye to the target.
    pitch: f32,
    /// How far above the target the camera looks at the sky.
    sky: f32,
    focus_distance: f32,
    /// Holds the camera at its target, unless it flies free.
    limits: Option<OrbitLimits>,
    projection: LotProjection,
    clear_noon_fog: Option<ClearNoonFog>,
    clear_noon_sky: Option<SkyGradient>,
    clear_noon_gamma: Option<GammaCurve>,
    clear_noon_bloom: Option<(bool, f32)>,
    clear_noon_sun: Option<[f32; 3]>,
}

/// What holds a camera that turns around its target.
#[derive(Clone, Copy, Debug)]
pub struct OrbitLimits {
    /// Nearest and farthest distance to the target.
    pub distances: [f32; 2],
    /// Lowest and highest slope of the view in radians.
    pub pitch: [f32; 2],
    /// Slope from which on the eye stays and only the view goes up.
    pub horizon: f32,
    /// How far one click of the wheel goes in and out at the nearest distance.
    pub click: [f32; 2],
    /// How much farther a click goes for each metre beyond that distance.
    pub growth: f32,
}

#[derive(Clone, Copy, Debug)]
struct ClearNoonFog {
    authored: [f32; 3],
    horizon: [f32; 3],
    sea_surface_y: f32,
    water_color: Option<[f32; 3]>,
}

impl ClearNoonFog {
    fn at_focus(self, profile: InstalledCameraProfile, focus_distance: f32) -> Result<TerrainFog> {
        let parameters = profile
            .fog_parameters(self.authored, focus_distance)
            .context("DrawDistance fog properties are unavailable")?;
        self.over_water(parameters, self.horizon)
    }

    /// Fog above the sea and the tint below it, for the effective distances and the
    /// horizon of the sky. The color of the water stays that of a clear noon, as the
    /// sea itself does.
    fn over_water(self, parameters: [f32; 3], horizon: [f32; 3]) -> Result<TerrainFog> {
        let fog = TerrainFog::new(parameters, [0.; 3])?.with_weather(parameters, horizon, 0.)?;
        if let Some(water_color) = self.water_color {
            // The ordinary camera uses the effective fog end to tint the water and scale depth.
            let tint_weight = ((parameters[1] - 100.) / 2_000.).clamp(0., 1.);
            let tint = Vec3::from_array(horizon)
                .lerp(Vec3::from_array(water_color), tint_weight)
                .to_array();
            fog.with_underwater(self.sea_surface_y, 5. * tint_weight, 0.04, tint)
        } else {
            fog.above_water_only(self.sea_surface_y)
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum LotProjection {
    Preview,
    Installed(Option<InstalledCameraProfile>),
}

impl LotCamera {
    /// Sets an eye and a point to look toward.
    pub fn facing(eye: Vec3, target: Vec3) -> Self {
        let offset = target - eye;
        let direction = offset.normalize_or_zero();
        let distance = offset.length();
        Self {
            eye,
            yaw: direction.x.atan2(direction.z),
            pitch: direction.y.asin().clamp(-1.5, 1.5),
            sky: 0.,
            focus_distance: if distance.is_finite() && distance > 0. {
                distance
            } else {
                1.
            },
            limits: None,
            projection: LotProjection::Preview,
            clear_noon_fog: None,
            clear_noon_sky: None,
            clear_noon_gamma: None,
            clear_noon_bloom: None,
            clear_noon_sun: None,
        }
    }

    /// Sets the eye and focus point while preserving the projection and lighting.
    pub fn aim_at(&mut self, eye: Vec3, target: Vec3) {
        let facing = Self::facing(eye, target);
        self.eye = facing.eye;
        self.yaw = facing.yaw;
        self.pitch = facing.pitch;
        self.sky = facing.sky;
        self.focus_distance = facing.focus_distance;
    }

    /// Applies relative pointer motion. A camera with limits goes around its
    /// target, a free one turns its eye.
    pub fn look(&mut self, dx: f32, dy: f32) {
        let target = self.target();
        self.yaw = (self.yaw - dx * 0.008).rem_euclid(std::f32::consts::TAU);
        let pitch = self.pitch + self.sky - dy * 0.008;
        let Some(limits) = self.limits else {
            self.pitch = pitch.clamp(-1.5, 1.5);
            return;
        };
        let [down, up] = limits.pitch;
        let pitch = pitch.max(down).min(up);
        self.pitch = pitch.min(limits.horizon);
        self.sky = pitch - self.pitch;
        self.eye = target - self.toward_target() * self.focus_distance;
    }

    /// The point the camera turns around. The view may go above it.
    pub fn target(&self) -> Vec3 {
        self.eye + self.toward_target() * self.focus_distance
    }

    /// Turns around a target in another frame of coordinates as `other` does
    /// in its own.
    pub fn continue_from(&mut self, other: &Self, eye: Vec3, target: Vec3) {
        self.aim_at(eye, target);
        self.sky = other.sky;
        self.limits = other.limits;
    }

    /// Walks in the horizontal camera basis and moves up or down in world space.
    pub fn walk(&mut self, right: f32, up: f32, forward: f32, meters: f32) {
        self.eye += self.way([right, up, forward]).normalize_or_zero() * meters;
    }

    /// The way right, up and forward in the basis of [`Self::walk`].
    pub fn way(&self, [right, up, forward]: [f32; 3]) -> Vec3 {
        let heading = Vec3::new(self.yaw.sin(), 0., self.yaw.cos());
        heading * forward + heading.cross(Vec3::Y) * right + Vec3::Y * up
    }

    /// Makes [`Self::look`] and [`Self::wheel`] keep the target within these limits.
    pub fn keep_target(&mut self, limits: OrbitLimits) {
        self.limits = Some(limits);
    }

    /// Moves by clicks of the wheel, in with positive ones. A camera with
    /// limits keeps its target, a free one goes on past it.
    pub fn wheel(&mut self, clicks: f32) {
        let Some(limits) = self.limits else {
            self.eye += self.toward_target() * clicks * 0.88;
            return;
        };
        if clicks == 0. {
            return;
        }
        let OrbitLimits {
            distances: [near, far],
            click: [inward, outward],
            growth,
            ..
        } = limits;
        let now = self.focus_distance;
        let way = if clicks > 0. { inward } else { outward };
        // The speed grows with the distance, so the distance grows by a power.
        let base = now.max(near) - near + 1. / growth;
        let next = now + base * (-clicks * way * growth).exp_m1();
        // A view from outside the limits, such as the map, does not jump into them.
        let next = next.clamp(near.min(now), far.max(now));
        self.eye += self.toward_target() * (now - next);
        self.focus_distance = next;
        // The slopes belong to the distance.
        self.look(0., 0.);
    }

    /// Builds the scene projection for the viewport.
    pub fn view(self, size: [u32; 2]) -> Result<CameraView> {
        let direction = self.direction();
        let target = self.eye + direction * self.focus_distance;
        // A very small focus offset may round to zero after movement.
        let target = if target == self.eye {
            self.eye + direction
        } else {
            target
        };
        self.view_at(self.eye, target, self.focus_distance, size)
    }

    fn view_at(
        self,
        eye: Vec3,
        target: Vec3,
        focus_distance: f32,
        size: [u32; 2],
    ) -> Result<CameraView> {
        self.project(eye, target, focus_distance, size, None)
    }

    fn project(
        self,
        eye: Vec3,
        target: Vec3,
        focus_distance: f32,
        size: [u32; 2],
        photo_fov: Option<f32>,
    ) -> Result<CameraView> {
        let eye = eye.to_array();
        let target = target.to_array();
        let aspect = size[0] as f32 / size[1] as f32;
        let preview_depths = [0.08, 2_000.];
        match self.projection {
            LotProjection::Preview => match photo_fov {
                Some(fov) => CameraView::look_at_with_horizontal_fov(
                    eye,
                    target,
                    aspect,
                    preview_depths,
                    fov,
                ),
                None => CameraView::look_at(eye, target, aspect, preview_depths),
            },
            LotProjection::Installed(profile) => {
                let mut view = CameraView::look_at_with_horizontal_fov(
                    eye,
                    target,
                    aspect,
                    profile.map_or(preview_depths, |profile| {
                        profile.clipping_planes(focus_distance)
                    }),
                    photo_fov.unwrap_or(WORLD_FOV),
                )?;
                if let Some(sky) = self.clear_noon_sky {
                    view = view.with_sky_gradient(sky);
                }
                if let Some(sun) = self.clear_noon_sun {
                    view = view.with_sun_color(sun);
                }
                if let Some(curve) = self.clear_noon_gamma {
                    view = view.with_gamma_curve(curve);
                    if let Some((high_resolution, sea_surface_y)) = self.clear_noon_bloom {
                        if eye[1] >= sea_surface_y {
                            view = view.with_bloom(high_resolution);
                        }
                    }
                }
                if let Some((profile, fog)) = profile.zip(self.clear_noon_fog) {
                    view = view.with_terrain_fog(fog.at_focus(profile, focus_distance)?);
                }
                Ok(view)
            }
        }
    }

    /// World direction toward the right edge of the view.
    pub fn right(&self) -> Vec3 {
        self.direction().cross(Vec3::Y).normalize_or_zero()
    }

    fn direction(self) -> Vec3 {
        self.toward(self.pitch + self.sky)
    }

    fn toward_target(self) -> Vec3 {
        self.toward(self.pitch)
    }

    fn toward(self, pitch: f32) -> Vec3 {
        Vec3::new(
            self.yaw.sin() * pitch.cos(),
            pitch.sin(),
            self.yaw.cos() * pitch.cos(),
        )
    }
}

/// View options for one frame.
pub struct LotFrameOptions {
    pub view: BuildingView,
    pub roofs: RoofVisibility,
    pub light: SceneLight,
}

/// Draw and loading counters with the current resource diagnostics.
#[derive(Default)]
pub struct LotFrameStatus {
    pub placed: usize,
    /// Character streams submitted to the main pass after floor visibility checks.
    pub actors_drawn: usize,
    pub loading: usize,
    pub hidden: usize,
    pub drawn: usize,
    pub authored_diffuse: usize,
    pub batches: usize,
    pub object_draw_calls: usize,
    pub object_gpu_bytes: u64,
    pub cpu_cache_bytes: usize,
    pub resource_loads: u64,
    pub over_budget: usize,
    pub pending_resources: usize,
    /// Unresolved object models or LOD switches under this lot's detail roots.
    pub object_nodes_pending: bool,
    /// Failed model or texture loads for detail objects submitted by this lot.
    pub detail_load_failures: usize,
    /// Objects left out of this frame because the memory had no room for their model,
    /// and kinds of plants that are flat or absent for want of it.
    pub waiting_for_memory: usize,
    /// Delay until a material animation, reflection probe, or shadow caster needs a redraw.
    pub next_animation_frame: Option<std::time::Duration>,
    /// Whether this frame samples a captured exterior probe.
    pub used_exterior_probe: bool,
    /// Nearby world chunks in source order when both terrain representations are available.
    pub world_terrain_near_chunks: Option<u8>,
    /// Camera-visible tiles drawn with authored exterior world geometry.
    pub world_terrain_mesh_draws: usize,
    /// Camera-visible distant world tiles outside the lot terrain overlap.
    pub distant_world_terrain_mesh_draws: usize,
    /// Whether the authored sea surface was submitted in the main camera.
    pub sea_surface_drawn: bool,
    /// Whether the streets around the lot were submitted in the main camera.
    pub streets_drawn: bool,
    /// How often the scene was drawn once more for the mirrors in view.
    pub reflections_drawn: usize,
    /// Camera-visible neighboring lots drawn with their authored distance models.
    pub neighborhood_lod_draws: usize,
    /// Whether the frame drew a dedicated dynamic map for distant world terrain.
    pub used_world_terrain_shadow: bool,
    /// Surrounding authored terrain tiles submitted to the dedicated shadow map.
    pub world_terrain_shadow_casters: usize,
    pub expected_omissions: usize,
    pub issues: Vec<String>,
}

impl LotFrameStatus {
    /// Whether every model and texture of the view was drawn.
    pub fn settled(&self) -> bool {
        self.pending_resources == 0 && self.loading == 0 && !self.object_nodes_pending
    }
}

/// One fully prepared lot, its worker caches and the GPU payloads used by the viewer.
pub struct OpenLot {
    pub title: String,
    /// A houseboat can keep its objects visible alongside a second focused lot.
    pub houseboat: bool,
    pub levels: Vec<LevelSpec>,
    pub start: LotCamera,
    pub is_demo: bool,
    /// Installed world for lighting and surroundings; a saved lot's base world.
    context_world: Option<PathBuf>,
    world_origin: Option<[f32; 3]>,
    picking: picking::ScenePicking,
    wall_cutaway_focus: Option<[f32; 3]>,
    lot_extent: [f32; 2],
    terrain_elevation: Option<TerrainElevation>,
    terrain_update: terrain_update::TerrainUpdate,
    scene: LotScene,
    characters: BTreeMap<u32, (GpuMesh, bool)>,
    /// The lamps that light actors outdoors, each with its place in the list.
    actor_lamps: BTreeMap<u32, (usize, Vec<RigLight>)>,
    terrain: GpuMesh,
    exterior_terrain: Vec<ExteriorTerrainChunk>,
    distant_terrain: Vec<WorldContextMesh>,
    sea: Option<SeaSurface>,
    /// The pond of the lot itself.
    lot_water: Option<WorldContextMesh>,
    /// Lets an edit replace the pond, unless the lot has no surroundings.
    pond: Option<pond::Pond>,
    pools: pools::PoolWater,
    /// The streets on each exterior tile of the land, then those on each other tile.
    streets: Vec<ExteriorTerrainChunk>,
    /// The sharp land around the camera, away from the lot.
    near_land: Option<near_land::NearLand>,
    minspec_shaders: bool,
    /// The pictures of the sky were looked for.
    sky_material_tried: bool,
    /// The lot is on screen, not one beside it.
    watched: bool,
    profile_bloom: Option<bool>,
    /// Whether the running game lets the scene bloom at all.
    post_process: bool,
    neighborhood_lods: Vec<WorldContextMesh>,
    saved_exterior: Option<WorldContextMesh>,
    world_terrain_selection: Option<WorldTerrainSelection>,
    world_terrain_shadow: Option<WorldTerrainShadow>,
    structures: Option<(Structures, GpuMesh)>,
    build: Option<build_update::Building>,
    finishes_live: Option<finishes_live::Building>,
    recipes: objects::Recipes,
    /// Where the streams of an installed lot come from.
    origin: Option<rebuild::Origin>,
    wall_geometry: LotDetailStatus,
    lot_lighting: Option<room_light::RoomLight>,
    /// Lists the lamps of the game in [`Self::lot_lighting`].
    lamps: Option<installed::room_lights::LiveLights>,
    /// Shows their light on the ground.
    ground_light: Option<ground_light::GroundLight>,
    /// Solver level of lot level 0 for [`Self::lot_lighting`]: the lot's lowest level.
    lot_lighting_lowest_level: i32,
    /// Signed display level restored when no floor is explicitly opened.
    lot_lighting_display_level: i32,
    /// Room light maps on the structure mesh and the generations they came from.
    interior_lightmaps: interior_lightmaps::UploadedLightmaps,
    objects: LotObjects,
    assets: AssetServer,
    object_gpu: LotObjectGpu,
    indicators: indicators::Indicators,
    floor_marks: floor_marks::FloorMarks,
    weather: weather::Weather,
    rain: precipitation::Rain,
    rings: precipitation::Rings,
    individual_object_draws: bool,
    probe_yaw: f32,
    exterior_probe: Option<ExteriorProbe>,
    created: created_models::CreatedRows,
    /// Whether mirrors show the scene or only the environment probe.
    reflections: bool,
    /// What the mirrors of the last frame showed, one for each plane.
    mirror_pictures: Vec<RenderTarget>,
    glass_watch: mirrors::GlassWatch,
    /// Created models already reported as impossible to place.
    unplaced_models: BTreeSet<u64>,
    structure_issues: Vec<String>,
    expected_missing: Option<u32>,
    visible_parts: Vec<usize>,
    visible_levels: Vec<u32>,
}

struct TerrainElevation {
    origin_y: f32,
    minimum_world_y: f32,
}

/// Loads an installed world lot, an authored file or the built-in courtyard.
pub fn open_lot(
    preset: &str,
    sources: &[PathBuf],
    locale: u8,
    budget: usize,
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
) -> Result<OpenLot> {
    open_lot_with_install(preset, sources, (None, None), locale, budget, gpu, preview)
}

/// Opens a lot using explicit game and user-content roots when provided.
pub fn open_lot_with_install(
    preset: &str,
    sources: &[PathBuf],
    roots: (Option<&Path>, Option<&Path>),
    locale: u8,
    budget: usize,
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
) -> Result<OpenLot> {
    open_lot_with_edits(
        preset,
        (sources, Vec::new()),
        roots,
        locale,
        budget,
        gpu,
        preview,
    )
}

/// Decoded overrides keyed by lot resource. Missing bytes remove an existing entry.
pub type LotEdits = Vec<(Tgi, Option<Vec<u8>>)>;

/// The live world supplies decoded lot resources that supersede the on-disk save.
pub fn open_lot_with_edits(
    preset: &str,
    sources: (&[PathBuf], LotEdits),
    directories: (Option<&Path>, Option<&Path>),
    locale: u8,
    budget: usize,
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
) -> Result<OpenLot> {
    let running = AtomicBool::new(false);
    open_lot_until(
        preset,
        sources,
        directories,
        locale,
        budget,
        gpu,
        preview,
        (&running, &|| Box::new(())),
    )
}

/// Asks the host for its turn to submit GPU work, which lasts until the
/// returned value is dropped. A window may be set up on the same device.
pub type Turn<'a> = &'a dyn Fn() -> Box<dyn std::any::Any>;

/// Threads that compose the textures of one lot, first of its walls and floors
/// and then of its objects, which is most of the wait for it. Of the
/// threads of all lots only one at a time does not yield to the simulation and the
/// frames. The result does not depend on the number.
fn texture_threads() -> usize {
    threads_on(std::thread::available_parallelism().map_or(1, usize::from))
}

/// Half of the processors. Eight threads still show a lot sooner than four, for
/// some 50 MiB more at the peak; more were not measured.
fn threads_on(processors: usize) -> usize {
    (processors / 2).clamp(2, 8)
}

#[test]
fn a_lot_loads_on_half_of_the_processors_within_two_and_eight() {
    let threads = [1, 2, 4, 6, 16, 32].map(threads_on);
    assert_eq!(threads, [2, 2, 2, 3, 8, 8]);
}

fn ensure_wanted(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "the lot is no longer wanted");
    Ok(())
}

/// [`open_lot_with_edits`] for a thread of its own: it fails soon after
/// `stop` is set. The GPU work of the thread shares the device and the queue,
/// and it submits only within a turn.
#[allow(clippy::too_many_arguments)]
pub fn open_lot_until(
    preset: &str,
    (sources, edits): (&[PathBuf], LotEdits),
    (game_dir, user_dir): (Option<&Path>, Option<&Path>),
    locale: u8,
    budget: usize,
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    (stop, turn): (&AtomicBool, Turn<'_>),
) -> Result<OpenLot> {
    let mut scene = LotScene::default();
    let is_demo = preset == demo::PRESET;
    let mut issues = Vec::new();
    let mut mounts = Vec::new();
    let mut installed_parts = None;
    let mut world_source = None;
    let mut base_world_index = None;
    let mut fading = Ok(objects::TreeFading::default());
    let mut origin = None;
    let installed_world = preset.strip_prefix("world:");
    let title = if is_demo {
        scene.replace(demo::courtyard())?;
        demo::NAME.to_owned()
    } else if let Some(selected) = installed_world {
        let (world, key) = selected
            .rsplit_once('#')
            .context("expected world:<path>#<LDES key>")?;
        let world = Path::new(world);
        world_source = Some(world.to_path_buf());
        let configured_root = std::env::var_os("OPENHOOD_GAME_DIR")
            .filter(|root| !root.is_empty())
            .map(PathBuf::from);
        if let Some(root) = game_dir.or(configured_root.as_deref()) {
            fading = objects::TreeFading::read(root);
            match GameInstall::discover_with_user_content(root, user_dir) {
                Ok(install) => mounts.extend_from_slice(install.sources()),
                Err(error) => issues.push(format!("World lot asset sources: {error:#}")),
            }
        } else if sources.is_empty() {
            issues.push("Set OPENHOOD_GAME_DIR to load models from the installed catalog".into());
        }
        let installed = mounts.clone();
        let (base_world, explicit_index) = select_base_world(world, sources, &installed);
        base_world_index = explicit_index;
        let imported = installed::read_lot_edit(world, key.parse()?, base_world, edits)?;
        origin = Some(rebuild::Origin {
            world: world.to_path_buf(),
            key: key.parse()?,
            base_world: base_world.map(Path::to_path_buf),
        });
        scene.replace(imported.spec)?;
        issues.extend(imported.issues);
        installed_parts = Some(imported.catalog);
        if let Some(base_world) = base_world {
            let canonical_base = base_world.canonicalize().ok();
            // A second copy of the town would lie above the world of the save.
            mounts.retain(|source| {
                source.path() != base_world
                    && canonical_base.as_deref() != Some(source.path())
                    && !same_file_name(source.path(), base_world)
            });
            if base_world_index.is_none() {
                mounts.push(Source::new(base_world, -1));
            }
        }
        mounts.push(Source::new(world, 0));
        format!(
            "{} · {key}",
            world
                .file_stem()
                .unwrap_or(world.as_os_str())
                .to_string_lossy()
        )
    } else {
        ensure!(!preset.starts_with("demo:"), "unknown lot preset {preset}");
        let path = Path::new(preset);
        let data =
            std::fs::read(path).with_context(|| format!("cannot open {}", path.display()))?;
        scene.replace_json(&data)?;
        path.file_stem()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
    };
    mounts.extend(sources.iter().enumerate().map(|(index, path)| {
        let priority = if Some(index) == base_world_index {
            -1
        } else {
            // Above the world of the lot, which has 0.
            index as i32 + 1
        };
        Source::new(path, priority)
    }));
    let mut lot = prepare_open_lot(
        scene,
        title,
        is_demo,
        (mounts, locale, budget, installed_parts),
        world_source,
        gpu,
        preview,
        (stop, turn),
    )?;
    match fading {
        Ok(fading) => {
            let quality = TerrainLod::installed().tree_quality();
            lot.objects.set_tree_fading(fading.with_quality(quality));
        }
        Err(error) => issues.push(format!("Tree fading near the camera: {error:#}")),
    }
    lot.origin = origin;
    lot.structure_issues.extend(issues);
    Ok(lot)
}

fn same_file_name(left: &Path, right: &Path) -> bool {
    left.file_name()
        .zip(right.file_name())
        .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right))
}

fn select_base_world<'a>(
    save: &Path,
    explicit: &'a [PathBuf],
    installed: &'a [Source],
) -> (Option<&'a Path>, Option<usize>) {
    let Some(world) = saved_world_name(save) else {
        return (None, None);
    };
    let named = |path: &Path| {
        path.file_stem()
            .is_some_and(|stem| stem.eq_ignore_ascii_case(world))
    };
    let mut matches = explicit.iter().enumerate().filter(|(_, path)| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("world"))
            && named(path)
    });
    if let Some((index, path)) = matches.next() {
        return if matches.next().is_some() {
            (None, None)
        } else {
            (Some(path), Some(index))
        };
    }
    let world = oh_vfs::find_world(installed.iter(), named);
    (world.ok().flatten(), None)
}

fn saved_world_name(save: &Path) -> Option<&str> {
    if !save
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("nhd"))
    {
        return None;
    }
    let stem = save.file_stem()?.to_str()?;
    let (world, id) = stem.rsplit_once("_0x")?;
    if world.is_empty() || id.len() != 8 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(world)
}

/// Prepares the current Courtyard lot, including an authored lot restored from a save.
pub fn open_courtyard(
    lot: LotSpec,
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
) -> Result<OpenLot> {
    let mut scene = LotScene::default();
    scene.replace(lot)?;
    prepare_open_lot(
        scene,
        demo::NAME.to_owned(),
        true,
        (Vec::new(), 0, 128 * 1024 * 1024, None),
        None,
        gpu,
        preview,
        (&AtomicBool::new(false), &|| Box::new(())),
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_open_lot(
    mut scene: LotScene,
    title: String,
    is_demo: bool,
    (sources, locale, budget, installed_parts): (
        Vec<Source>,
        u8,
        usize,
        Option<installed::CatalogParts>,
    ),
    world_source: Option<PathBuf>,
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    (stop, turn): (&AtomicBool, Turn<'_>),
) -> Result<OpenLot> {
    ensure_wanted(stop)?;
    let (device, queue) = gpu;
    let mut lot = scene.snapshot().context("lot has no ECS snapshot")?;
    let limit = device.limits().max_texture_dimension_2d;
    let textures = TextureOptions {
        bc: device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        max_dimension: limit,
    };
    let vfs = Vfs::new(sources)?;
    let dimensions = lot.size.map(|side| (side * 8).clamp(64, 1024).min(limit));
    let mut structure_issues = Vec::new();
    let mut world_heading = None;
    let mut houseboat = false;
    let mut world_origin = None;
    let mut world_color = None;
    let mut world_ground = None;
    let mut water_mesh = None;
    let mut pools = pools::PoolWater::default();
    let mut installed_lot_instance = None;
    let installed_settings = installed_parts.as_ref().map(|_| TerrainLod::installed());
    let installed_camera = installed_settings
        .and_then(TerrainLod::draw_distance)
        .zip(std::env::var_os("OPENHOOD_GAME_DIR").filter(|path| !path.is_empty()))
        .and_then(|(quality, root)| {
            match InstalledCameraProfile::load(Path::new(&root), quality) {
                Ok(profile) => Some(profile),
                Err(error) => {
                    structure_issues.push(format!("World camera profile: {error:#}"));
                    None
                }
            }
        });
    let base_world = installed_parts
        .as_ref()
        .and_then(|parts| parts.base_world.clone());
    let mut furnished = Furnished::default();
    if let Some(mut parts) = installed_parts {
        installed_lot_instance = Some(parts.instance);
        world_heading = Some(parts.heading);
        houseboat = parts.houseboat;
        world_origin = Some(parts.origin);
        water_mesh = parts.water.take();
        match pools::Shown::default().follow(&parts.pools, gpu, preview, &vfs) {
            Ok(Some(new)) => pools.replace(new),
            Ok(None) => {}
            Err(error) => structure_issues.push(format!("Pool water: {error:#}")),
        }
        let ground = parts.world_ground.take();
        furnished = Furnished::new(parts, &mut lot, &vfs, &mut structure_issues);
        if let Some(ground) = ground {
            let ground_color = installed::world_ground::close_color(
                &vfs, &ground, lot.size, dimensions,
            )
            .or_else(|error| {
                structure_issues.push(format!("Close world ground material: {error:#}"));
                installed::world_ground::baked_color(&ground, lot.size, dimensions)
            });
            match ground_color {
                Ok(image) => world_color = Some(image),
                Err(error) => structure_issues.push(format!("World ground material: {error:#}")),
            }
            world_ground = Some(ground);
        }
        scene.replace(lot.clone())?;
    }
    let recipes = objects::Recipes::default();
    if let Ok(mut recipes) = recipes.write() {
        *recipes = std::mem::take(&mut furnished.appearance.recipes);
    }
    let assets = if is_demo {
        demo::open_assets(vfs, texture_threads(), budget, locale, textures)?
    } else {
        objects::open(
            vfs,
            texture_threads(),
            budget,
            locale,
            textures,
            false,
            Arc::clone(&recipes),
        )?
    };
    let load_texture = |key, options: TextureOptions| {
        let (roof, finishes) = (&furnished.roof_details, &furnished.finishes);
        build_update::material(roof, finishes, assets.vfs(), key, options)
    };
    ensure_wanted(stop)?;
    let mut paint_blends = BTreeMap::new();
    let floor_holes = furnished.floor_holes(&lot);
    let terrain = prepare_terrain_with_holes(&lot, 16, &floor_holes, |key| {
        if world_color.is_some() {
            let source = installed::paint_mip::read(
                assets.vfs(),
                key,
                lot.size,
                dimensions,
                installed::lot_paint::TILE_METRES,
            )?;
            if let Some(blend) = source.blend {
                paint_blends.insert(key, blend);
            }
            Ok(source.base)
        } else {
            load_texture(key, textures)
        }
    })?;
    structure_issues.extend(
        terrain
            .texture_errors
            .iter()
            .map(|(id, err)| format!("Terrain material {id}: {err}")),
    );
    let compositor = Compositor::new(device, budget);
    // The only work that opening a lot submits.
    let paint_base = |base| {
        let _turn = turn();
        let paint = Paint {
            output_size: dimensions,
            base,
            layers: &[],
        };
        terrain::paint(device, queue, &compositor, &paint)
    };
    let upload_terrain = |color| {
        let materials = preview.bind_terrain_color(device, color);
        preview.upload(
            device,
            &terrain.mesh,
            &materials,
            &vec![Some(0); terrain.mesh.parts.len()],
        )
    };
    let world_origin_y = world_origin.map(|origin| origin[1]);
    let terrain_elevation = world_origin_y.and_then(|origin_y| {
        terrain
            .mesh
            .vertices
            .iter()
            .map(|vertex| origin_y + vertex.position[1])
            .min_by(f32::total_cmp)
            .map(|minimum_world_y| TerrainElevation {
                origin_y,
                minimum_world_y,
            })
    });
    let mut world_terrain_selection = None;
    let mut ground_maps = None;
    let mut exterior_terrain_source = None;
    let live_terrain = world_color.as_ref().and_then(|base| {
        let result = (|| {
            let paint_budget = budget
                .checked_sub(base.data.len())
                .context("world ground leaves no budget for camera paint")?;
            let mut remaining = paint_budget;
            let (mask_size, mips) = read_live_paint(assets.vfs(), &lot, &mut remaining)?;
            let layers = live_layers(&lot, &mips);
            let color = paint_base(base)?;
            let mut mesh = upload_terrain(color)?;
            if let Some(((ground, origin_y), settings)) = world_ground
                .as_ref()
                .zip(world_origin_y)
                .zip(installed_settings)
            {
                let mut attach =
                    |paint: &CameraPaint, far: Option<&CameraPaint>, issues: &mut Vec<String>| {
                        let chunks = world_paint_chunks(paint);
                        let source = world_paint_source(paint, &chunks);
                        let far_chunks = far.map(world_paint_chunks);
                        let far_source = far
                            .zip(far_chunks.as_deref())
                            .map(|(far, chunks)| world_paint_source(far, chunks));
                        let composite = far.or_else(|| {
                            paint
                                .chunks
                                .first()
                                .filter(|chunk| chunk.masks.is_empty())
                                .map(|_| paint)
                        });
                        if let Some(composite) = composite {
                            let map_budget = remaining
                                .saturating_sub(world_paint_bytes(paint))
                                .saturating_sub(far.map_or(0, world_paint_bytes));
                            let light_maps = installed::world_ground::camera_light_maps(
                                ground,
                                &composite.chunks,
                                map_budget,
                            );
                            let light_maps = match light_maps {
                                Ok(maps) => Some(maps),
                                Err(error) => {
                                    issues.push(format!("World terrain light maps: {error:#}"));
                                    None
                                }
                            };
                            let lights = light_maps.as_ref().map(|maps| WorldTerrainLightMaps {
                                radius: maps.radius,
                                colors: &maps.colors,
                                origins: &maps.origins,
                            });
                            let normal_budget =
                                map_budget.saturating_sub(light_maps.as_ref().map_or(0, |maps| {
                                    maps.colors
                                        .iter()
                                        .flatten()
                                        .map(|image| image.data.len())
                                        .sum()
                                }));
                            match installed::world_ground::camera_normal_maps(
                                ground,
                                &composite.chunks,
                                normal_budget,
                            ) {
                                Ok(maps) => {
                                    let normals = WorldTerrainNormalMaps {
                                        normals: &maps.colors,
                                        origins: &maps.origins,
                                    };
                                    match preview.set_world_terrain_paint_with_maps(
                                        gpu,
                                        &mut mesh,
                                        &layers,
                                        mask_size,
                                        (
                                            &source,
                                            far_source.as_ref(),
                                            lights.as_ref(),
                                            Some(&normals),
                                        ),
                                        paint_budget,
                                    ) {
                                        Ok(()) => {
                                            ground_maps = light_maps;
                                            return Ok(());
                                        }
                                        Err(error) => issues.push(format!(
                                            "World terrain upload with normal maps: {error:#}"
                                        )),
                                    }
                                }
                                Err(error) => {
                                    issues.push(format!("World terrain normal maps: {error:#}"))
                                }
                            }
                            if let Some(lights) = lights.as_ref() {
                                match preview.set_world_terrain_sources(
                                    gpu,
                                    &mut mesh,
                                    &layers,
                                    mask_size,
                                    (&source, far_source.as_ref(), Some(lights)),
                                    paint_budget,
                                ) {
                                    Ok(()) => {
                                        ground_maps = light_maps;
                                        return Ok(());
                                    }
                                    Err(error) => issues.push(format!(
                                        "World terrain upload with light maps: {error:#}"
                                    )),
                                }
                            }
                        }
                        preview.set_world_terrain_sources(
                            gpu,
                            &mut mesh,
                            &layers,
                            mask_size,
                            (&source, far_source.as_ref(), None),
                            paint_budget,
                        )
                    };
                let close = installed::world_ground::camera_paint(assets.vfs(), ground, remaining);
                let result: Result<()> = close
                    .and_then(|near| {
                        let far_budget = remaining.saturating_sub(world_paint_bytes(&near));
                        let combined =
                            installed::world_ground::camera_composite(ground, far_budget)
                                .and_then(|far| attach(&near, Some(&far), &mut structure_issues));
                        match combined {
                            Ok(()) => {
                                world_terrain_selection = Some(WorldTerrainSelection {
                                    settings,
                                    origin: near.origin,
                                    axes: near.axes,
                                    origin_y,
                                    origins: near.chunks.iter().map(|chunk| chunk.origin).collect(),
                                    current: None,
                                });
                                Ok(())
                            }
                            Err(error) => {
                                structure_issues
                                    .push(format!("World terrain LOD transition: {error:#}"));
                                attach(&near, None, &mut structure_issues)?;
                                exterior_terrain_source = Some((
                                    WorldMeshLevels::Dense,
                                    near.chunks
                                        .iter()
                                        .map(|chunk| chunk.origin)
                                        .collect::<Vec<_>>(),
                                ));
                                Ok(())
                            }
                        }
                    })
                    .or_else(|close_error| {
                        structure_issues.push(format!(
                            "Close world ground camera sampling: {close_error:#}"
                        ));
                        let far = installed::world_ground::camera_composite(ground, remaining)?;
                        attach(&far, None, &mut structure_issues)?;
                        exterior_terrain_source = Some((
                            WorldMeshLevels::Sparse,
                            far.chunks.iter().map(|chunk| chunk.origin).collect(),
                        ));
                        Ok(())
                    });
                match result {
                    Ok(()) => return Ok(mesh),
                    Err(error) => {
                        structure_issues.push(format!("World ground camera sampling: {error:#}"))
                    }
                }
            }
            if !layers.is_empty() {
                preview.set_terrain_paint(gpu, &mut mesh, &layers, mask_size, paint_budget)?;
            }
            Ok::<_, anyhow::Error>(mesh)
        })();
        match result {
            Ok(mesh) => Some(mesh),
            Err(error) => {
                structure_issues.push(format!("Local paint camera sampling: {error:#}"));
                None
            }
        }
    });
    let terrain_base_bytes = terrain
        .mesh
        .buffer_bytes()
        .saturating_add(dimensions[0] as usize * dimensions[1] as usize * 4);
    let mut terrain = match (&world_color, live_terrain) {
        (_, Some(mesh)) => mesh,
        (Some(image), None) => {
            let blends = lot
                .terrain
                .layers
                .iter()
                .map(|layer| {
                    let material = lot
                        .materials
                        .iter()
                        .find(|item| item.id == layer.material)?;
                    paint_blends.get(&material.texture?.0)
                })
                .collect::<Vec<_>>();
            let composed =
                installed::lot_paint::compose(&terrain.paint_layers(), &blends, lot.size, image);
            let base = match &composed {
                Ok(base) => base,
                Err(error) => {
                    structure_issues.push(format!("Local lot paint: {error:#}"));
                    image
                }
            };
            upload_terrain(paint_base(base)?)?
        }
        (None, None) => {
            let color = {
                let _turn = turn();
                terrain.paint(device, queue, &compositor, dimensions)?
            };
            upload_terrain(color)?
        }
    };
    terrain.mark_as_terrain();
    let mut context_budget = budget
        .saturating_sub(terrain_base_bytes)
        .saturating_sub(terrain.terrain_paint_bytes());
    let mut saved_exterior = None;
    if let Some((path, instance)) = world_source
        .as_deref()
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("nhd"))
        })
        .zip(installed_lot_instance)
    {
        let load = || -> Result<_> {
            let sources = lot_context::DistanceSources::open(path, base_world.as_deref())?;
            let model = lot_context::selected_model(sources.for_lot(instance), instance)?;
            let plan = plan_lot_models(
                &sources,
                vec![model],
                textures,
                context_budget,
                true,
                &mut Vec::new(),
            )?;
            let remaining = plan.remaining_bytes;
            let mesh = upload_neighborhood_lods(gpu, preview, plan, true, &mut Vec::new())?
                .pop()
                .context("empty saved exterior model")?;
            Ok((mesh, remaining))
        };
        match load() {
            Ok((mesh, remaining)) => {
                saved_exterior = Some(mesh);
                context_budget = remaining;
            }
            Err(error) => structure_issues.push(format!("Saved lot exterior: {error:#}")),
        }
    }
    ensure_wanted(stop)?;
    let mut exterior_terrain = Vec::new();
    let mut distant_terrain = Vec::new();
    let mut lamp_map = None;
    let mut sea = None;
    let mut lot_water = None;
    let mut pond = None;
    let mut streets = Vec::new();
    let mut neighborhood_lods = Vec::new();
    // Terrain may come from the installed world while the save replaces individual lots.
    let context_world = world_ground
        .as_ref()
        .map(|ground| ground.world.clone())
        .or_else(|| world_source.clone());
    if let Some(((world, ground), origin_y)) = context_world
        .as_deref()
        .zip(world_ground.as_ref())
        .zip(world_origin_y)
    {
        let source = world_terrain_selection
            .as_ref()
            .map(|selection| (WorldMeshLevels::Both, selection.origins.as_slice()))
            .or_else(|| {
                exterior_terrain_source
                    .as_ref()
                    .map(|(levels, origins)| (*levels, origins.as_slice()))
            });
        let mut mesh_budget = context_budget;
        let mut overlap = &[][..];
        let levels = source.map_or(WorldMeshLevels::Sparse, |(levels, _)| levels);
        if let Some((levels, origins)) = source {
            match prepare_exterior_terrain(
                gpu.0,
                preview,
                (ground, origin_y),
                (levels, origins),
                &terrain,
                mesh_budget,
            ) {
                Ok((chunks, exterior_bytes)) => {
                    exterior_terrain = chunks;
                    overlap = origins;
                    mesh_budget -= exterior_bytes;
                }
                Err(error) => {
                    structure_issues.push(format!("Exterior world terrain geometry: {error:#}"))
                }
            }
        } else {
            structure_issues
                .push("Exterior world terrain geometry: world paint is unavailable".into());
        }
        if let Some(((instance, origin), heading)) =
            installed_lot_instance.zip(world_origin).zip(world_heading)
        {
            let source = NeighborhoodSource {
                world,
                lots: world_source.as_deref().unwrap_or(world),
                base_world: base_world.as_deref(),
                instance,
                origin,
                heading,
            };
            match prepare_distant_world(
                gpu,
                preview,
                ground,
                source,
                overlap,
                textures,
                mesh_budget,
            ) {
                Ok(context) => {
                    match preview.lamp_map(device, &context.atlas) {
                        Ok(map) => lamp_map = map,
                        Err(error) => structure_issues.push(format!("Lamp maps: {error:#}")),
                    }
                    distant_terrain = context.terrain;
                    neighborhood_lods = context.neighbors;
                    structure_issues.extend(context.issues);
                    let mut remaining = context.remaining_bytes;
                    match prepare_streets(
                        gpu,
                        preview,
                        assets.vfs(),
                        source,
                        (levels, overlap),
                        (&terrain, &context.atlas),
                        remaining,
                    ) {
                        Ok(Some((chunks, bytes))) => {
                            streets = chunks;
                            remaining -= bytes;
                        }
                        Ok(None) => {}
                        Err(error) => structure_issues.push(format!("World streets: {error:#}")),
                    }
                    match prepare_sea(gpu, preview, assets.vfs(), source, remaining) {
                        Ok((mesh, bytes)) => {
                            sea = Some(mesh);
                            remaining -= bytes;
                        }
                        Err(error) => {
                            structure_issues.push(format!("World sea surface: {error:#}"))
                        }
                    }
                    let mut lot_pond = pond::Pond {
                        world: world.to_owned(),
                        heading,
                        budget: remaining,
                        shown: None,
                    };
                    match lot_pond.follow(water_mesh.take(), gpu, preview, assets.vfs()) {
                        Ok(Some(water)) => (lot_pond.shown, lot_water) = water.into_parts(),
                        Ok(None) => {}
                        Err(error) => structure_issues.push(format!("Lot water: {error:#}")),
                    }
                    pond = Some(lot_pond);
                }
                Err(error) => {
                    structure_issues.push(format!("Distant world terrain: {error:#}"));
                    if !overlap.is_empty() {
                        match plan_neighborhood_lods(
                            source,
                            overlap,
                            textures,
                            mesh_budget,
                            false,
                            &mut structure_issues,
                        )
                        .and_then(|plan| {
                            upload_neighborhood_lods(
                                gpu,
                                preview,
                                plan,
                                false,
                                &mut structure_issues,
                            )
                        }) {
                            Ok(neighbors) => neighborhood_lods = neighbors,
                            Err(error) => structure_issues
                                .push(format!("Neighborhood distance models: {error:#}")),
                        }
                    }
                }
            }
        }
    }
    let mut images = build_update::SurfaceImages::default();
    images.changing = build_update::changing_images(&furnished.roof_details);
    let structures = prepare_with_openings(
        &lot,
        &furnished.roof_details,
        &furnished.finishes.walls,
        &furnished.finishes.floors,
        &furnished.room_surfaces,
        &furnished.wall_heights,
        &furnished.cuts,
    )?
    .map(|structures| -> Result<_> {
        // Room light maps follow on the first frame, see `OpenLot::refresh_interior_lightmaps`.
        let mut prepared =
            structures.prepare_textures(texture_threads(), stop, |key| load_texture(key, textures));
        ensure_wanted(stop)?;
        let (mesh, issues) =
            structures.upload_keeping(device, queue, preview, &mut images, |key| {
                // Two materials can share a texture; the second prepares its own.
                prepared
                    .remove(&key)
                    .unwrap_or_else(|| load_texture(key, textures))
            })?;
        structure_issues.extend(
            issues
                .into_iter()
                .map(|(id, err)| format!("Surface material {id}: {err}")),
        );
        Ok((structures, mesh))
    })
    .transpose()?;
    if furnished.wall_geometry == LotDetailStatus::Complete {
        let structures = structures.as_ref().map(|(structures, _)| structures);
        furnish::name_missing_walls(&lot, structures, &mut structure_issues);
    }
    let ground_light = (world_ground.as_ref().zip(world_origin_y).zip(ground_maps)).and_then(
        |((ground, origin_y), maps)| {
            ground_light::GroundLight::new(ground, origin_y, maps)
                .map_err(|error| structure_issues.push(format!("Light on the ground: {error:#}")))
                .ok()
        },
    );
    let near_land = (world_ground.as_ref())
        .zip(world_origin.zip(world_heading))
        .zip(installed_settings)
        .filter(|_| !distant_terrain.is_empty())
        .map(|((ground, place), settings)| {
            near_land::NearLand::new(ground, place, settings, &distant_terrain)
        });
    let objects = furnished.viewed_placements(&lot, world_heading.unwrap_or_default())?;
    let minspec_shaders = installed_settings.is_some_and(TerrainLod::force_minspec_shaders);
    let mirror_mode = if minspec_shaders {
        MirrorMode::Exterior
    } else {
        MirrorMode::Sharp
    };
    let mut object_gpu =
        LotObjectGpu::new(device, u32::try_from(lot.objects.len())?, budget as u64)?
            .with_mirror_mode(mirror_mode);
    object_gpu.set_lamp_map(lamp_map);
    let mut exterior_probe = None;
    if world_heading.is_some() {
        let result = (|| -> Result<()> {
            let (input, bytes) = load_default_specular_probe(assets.vfs(), limit, budget as u64)?;
            let probe = preview.upload_cube(device, queue, &input)?;
            object_gpu.set_reflection_probe(probe, bytes)
        })();
        if let Err(error) = result {
            structure_issues.push(format!("DefaultSpecProbe: {error:#}"));
        }
        let result = (|| -> Result<ExteriorProbe> {
            let objects = furnished.placements(&lot)?;
            let target = SceneProbe::new(device, preview, 64)?;
            object_gpu.reserve_scene_probe(target.resident_bytes())?;
            Ok(ExteriorProbe {
                target,
                objects,
                requested_at: None,
                capture: None,
                wait: None,
                clock: None,
            })
        })();
        match result {
            Ok(probe) => exterior_probe = Some(probe),
            Err(error) => structure_issues.push(format!("Exterior reflection probe: {error:#}")),
        }
    }
    let [width, depth] = lot.size.map(|size| size as f32 * lot.cell_size);
    let extent = width.max(depth);
    let elevation = lot
        .levels
        .iter()
        .map(|level| level.elevation)
        .min_by(f32::total_cmp)
        .unwrap_or(lot.terrain.heights[0]);
    let center = Vec3::new(
        width * 0.5,
        elevation + (extent * 0.08).min(0.75),
        depth * 0.5,
    );
    let mut start = LotCamera::facing(
        center + Vec3::new(extent * 0.69, extent * 0.63, extent * 0.9),
        center,
    );
    if installed_settings.is_some() {
        start.projection = LotProjection::Installed(installed_camera);
    }
    let terrain_update = terrain_update::TerrainUpdate::new(lot.size, lot.cell_size, floor_holes);
    let levels = rebuild::sorted_levels(&lot);
    let expected_missing = if is_demo {
        lot.objects
            .iter()
            .find(|object| object.model.0 == demo::MISSING_MODEL)
            .map(|object| object.id)
    } else {
        None
    };
    let world_terrain_shadow = installed_settings
        .filter(|_| terrain.has_world_terrain_light_maps() || !distant_terrain.is_empty())
        .map(|settings| WorldTerrainShadow {
            camera: TerrainShadowCamera::default(),
            resolution: settings.shadow_map_resolution(),
        });
    let interior_lightmaps = interior_lightmaps::UploadedLightmaps::new(
        interior_lightmaps::LightmapRooms::new(&furnished.room_surfaces),
        furnished.outer_shading(assets.vfs()),
    );
    let (wall_geometry, lighting) = (furnished.wall_geometry, furnished.lighting.take());
    let lamps = furnished.lamps.take();
    let (lowest_level, display_level) = (furnished.lowest_level, furnished.display_level);
    let (build, finishes_live) = installed_lot_instance
        .map(|_| furnished.buildings(textures, images))
        .unzip();
    Ok(OpenLot {
        context_world,
        world_origin,
        picking: picking::ScenePicking::new(installed_lot_instance),
        wall_cutaway_focus: None,
        lot_extent: [width, depth],
        terrain_elevation,
        terrain_update,
        title,
        levels,
        start,
        is_demo,
        scene,
        characters: BTreeMap::new(),
        actor_lamps: BTreeMap::new(),
        terrain,
        exterior_terrain,
        distant_terrain,
        sea,
        lot_water,
        pond,
        pools,
        streets,
        near_land,
        minspec_shaders,
        sky_material_tried: false,
        watched: true,
        profile_bloom: installed_settings.and_then(TerrainLod::bloom_high_resolution),
        post_process: true,
        neighborhood_lods,
        saved_exterior,
        world_terrain_selection,
        world_terrain_shadow,
        structures,
        wall_geometry,
        lot_lighting: lighting.map(room_light::RoomLight::new),
        lamps,
        ground_light,
        lot_lighting_lowest_level: lowest_level,
        lot_lighting_display_level: display_level,
        interior_lightmaps,
        build,
        finishes_live,
        recipes,
        origin: None,
        objects,
        assets,
        object_gpu,
        indicators: indicators::Indicators::default(),
        floor_marks: floor_marks::FloorMarks::default(),
        weather: weather::Weather::default(),
        rain: precipitation::Rain::default(),
        rings: precipitation::Rings::default(),
        individual_object_draws: false,
        probe_yaw: world_heading.unwrap_or_default(),
        houseboat,
        exterior_probe,
        created: Default::default(),
        reflections: true,
        mirror_pictures: Vec::new(),
        glass_watch: Default::default(),
        unplaced_models: BTreeSet::new(),
        structure_issues,
        expected_missing,
        visible_parts: Vec::new(),
        visible_levels: Vec::new(),
    })
}

fn prepare_exterior_terrain(
    device: &wgpu::Device,
    preview: &PreviewRenderer,
    (ground, origin_y): (&WorldGround, f32),
    (levels, origins): (WorldMeshLevels, &[[u32; 2]]),
    local: &GpuMesh,
    budget: usize,
) -> Result<(Vec<ExteriorTerrainChunk>, usize)> {
    let mut chunks = world_mesh::load(&ground.world, ground, origin_y, origins, levels)?;
    ensure!(
        !chunks.is_empty()
            && chunks
                .iter()
                .map(|chunk| chunk.origin)
                .eq(origins.iter().copied()),
        "world mesh and paint tile origins disagree"
    );
    let bytes = chunks
        .iter()
        .flat_map(|chunk| chunk.sparse.iter().chain(&chunk.dense))
        .try_fold(0usize, |bytes, mesh| bytes.checked_add(mesh.buffer_bytes()))
        .context("exterior terrain mesh size overflow")?;
    ensure!(
        bytes <= budget,
        "exterior terrain mesh exceeds the payload budget"
    );
    let materials = preview.bind_images(std::iter::empty());
    let upload = |prepared: &PreparedMesh| -> Result<WorldContextMesh> {
        let mut mesh = preview.upload(
            device,
            prepared,
            &materials,
            &vec![None; prepared.parts.len()],
        )?;
        ensure!(
            mesh.inherit_world_terrain(local),
            "local terrain has no GPU world paint source"
        );
        Ok(WorldContextMesh::new(mesh, prepared))
    };
    let meshes = chunks
        .iter_mut()
        .map(|chunk| {
            let rim = std::mem::take(&mut chunk.rim);
            let sharp = |mesh| Ok::<_, anyhow::Error>(upload(mesh)?.with_rim(mesh, rim));
            Ok(ExteriorTerrainChunk {
                tile: chunk.origin,
                sparse: chunk.sparse.as_ref().map(upload).transpose()?,
                dense: chunk.dense.as_ref().map(sharp).transpose()?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((meshes, bytes))
}

fn exterior_terrain_batches(
    chunks: &[ExteriorTerrainChunk],
    near_mask: u8,
    visible: impl Fn([[f32; 3]; 2]) -> bool,
) -> impl Iterator<Item = StaticBatch<'_>> {
    chunks
        .iter()
        .enumerate()
        .filter_map(move |(index, chunk)| chunk.batch(names(near_mask, index), &visible))
}

/// Whether the mask of near tiles names this one. It knows those of the lot only,
/// which come first.
fn names(near_mask: u8, index: usize) -> bool {
    index < 8 && near_mask & (1 << index) != 0
}

fn prepare_distant_world(
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    ground: &WorldGround,
    source: NeighborhoodSource<'_>,
    overlap: &[[u32; 2]],
    textures: TextureOptions,
    budget: usize,
) -> Result<DistantWorldContext> {
    let paint = installed::world_ground::distant_world_paint(ground, budget)?;
    let origins: Vec<_> = paint
        .origins
        .iter()
        .copied()
        .filter(|origin| !overlap.contains(origin))
        .collect();
    let chunks = world_mesh::load_distant(&ground.world, ground, source.origin[1], &origins)?;
    ensure!(
        chunks
            .iter()
            .map(|chunk| chunk.origin)
            .eq(origins.iter().copied()),
        "distant world mesh and paint tile origins disagree"
    );
    let mesh_bytes = chunks
        .iter()
        .try_fold(0usize, |bytes, chunk| {
            bytes.checked_add(chunk.mesh.buffer_bytes())
        })
        .context("distant world geometry size overflow")?;
    let atlas_source = WorldFarTerrainSource {
        origin: ground.lot_origin,
        axes: ground.lot_axes,
        origins: &paint.origins,
        colors: &paint.colors,
        light_maps: paint.light_maps.as_ref().map(|maps| WorldTerrainLightMaps {
            radius: maps.radius,
            colors: &maps.colors,
            origins: &maps.origins,
        }),
        normal_maps: paint
            .normal_maps
            .as_ref()
            .map(|maps| WorldTerrainNormalMaps {
                normals: &maps.colors,
                origins: &maps.origins,
            }),
    };
    let atlas_bytes = atlas_source.payload_bytes(&gpu.0.limits())?;
    ensure!(
        atlas_bytes >= paint.bytes,
        "distant world atlas payload is smaller than the decoded maps"
    );
    let neighbor_budget = budget
        .checked_sub(mesh_bytes)
        .and_then(|bytes| bytes.checked_sub(atlas_bytes))
        .context("distant world geometry and paint exceed the remaining world context budget")?;
    let mut issues = paint.issues;
    let neighbors = plan_neighborhood_lods(
        source,
        &paint.origins,
        textures,
        neighbor_budget,
        true,
        &mut issues,
    )?;
    let atlas = preview.upload_world_far_atlas(gpu, &atlas_source, atlas_bytes)?;
    let materials = preview.bind_images(std::iter::empty());
    let terrain = chunks
        .iter()
        .map(|chunk| {
            let mut mesh = preview.upload(
                gpu.0,
                &chunk.mesh,
                &materials,
                &vec![None; chunk.mesh.parts.len()],
            )?;
            preview.bind_world_far_tile(gpu.0, &mut mesh, &atlas, chunk.origin)?;
            let mut tile = WorldContextMesh::new(mesh, &chunk.mesh);
            tile.tile = Some(chunk.origin);
            Ok(tile)
        })
        .collect::<Result<Vec<_>>>()?;
    let remaining_bytes = neighbors.remaining_bytes;
    let neighbors = upload_neighborhood_lods(gpu, preview, neighbors, true, &mut issues)?;
    Ok(DistantWorldContext {
        atlas,
        terrain,
        neighbors,
        issues,
        remaining_bytes,
    })
}

fn prepare_sea(
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    vfs: &Vfs,
    source: NeighborhoodSource<'_>,
    budget: usize,
) -> Result<(SeaSurface, usize)> {
    let sea = installed::sea_mesh::load(source.world, source.origin, source.heading)?;
    let place = (source.world, source.heading);
    let (surface, bytes) = upload_water(gpu, preview, vfs, place, (&sea.mesh, false), budget)?;
    let surface_y = sea.surface_y;
    Ok((SeaSurface { surface, surface_y }, bytes))
}

/// Uploads the sea or, for `lot`, the lot's own water, returning the bytes used.
/// The place is the installed world and the heading of the lot in it.
fn upload_water(
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    vfs: &Vfs,
    (world, heading): (&Path, f32),
    (prepared, lot): (&PreparedMesh, bool),
    budget: usize,
) -> Result<(WorldContextMesh, usize)> {
    let root = installed::game_root()?;
    let material_budget = budget
        .checked_sub(prepared.buffer_bytes())
        .context("water geometry exceeds the remaining world context budget")?;
    let limits = gpu.0.limits();
    let material = installed::sea_material::load(
        (&root, world),
        vfs,
        limits.max_texture_dimension_2d,
        material_budget as u64,
    )?;
    let source = SeaMaterialSource {
        waves: &material.waves,
        reflection: &material.reflection,
        profile: SeaProfile {
            water_tint: material.water_color,
            horizon: material.horizon,
            // The fixed reference frame uses GameTimeData.x = 0.
            wave_offset: [0.; 2],
            transparency_range: material.shore_depth_start,
            transparency_min: material.shore_depth_end,
            lot_wave_scales: material.pond_scales,
            lot_wave_slopes: material.pond_slopes,
            lot_heading: heading,
        },
    };
    let resident = source.payload_bytes(&limits)?;
    debug_assert!(resident as u64 >= material.bytes);
    ensure!(
        resident <= material_budget,
        "water material exceeds the remaining world context budget"
    );
    let materials = preview.bind_images(std::iter::empty());
    let mut mesh = preview.upload(
        gpu.0,
        prepared,
        &materials,
        &vec![None; prepared.parts.len()],
    )?;
    if lot {
        preview.set_lot_water_surface(gpu, &mut mesh, &source, material_budget)?;
    } else {
        preview.set_sea_surface(gpu, &mut mesh, &source, material_budget)?;
    }
    let bytes = prepared.buffer_bytes() + resident;
    Ok((WorldContextMesh::new(mesh, prepared), bytes))
}

/// Uploads the streets near the selected lot with their textures, returning the bytes used.
fn prepare_streets(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    vfs: &Vfs,
    source: NeighborhoodSource<'_>,
    close: (WorldMeshLevels, &[[u32; 2]]),
    (lot, atlas): (&GpuMesh, &GpuFarTerrainAtlas),
    budget: usize,
) -> Result<Option<(Vec<ExteriorTerrainChunk>, usize)>> {
    let place = (source.origin, source.heading);
    let Some(streets) = installed::roads::load(source.world, vfs, place.0, place.1, close)? else {
        return Ok(None);
    };
    let bytes = streets.bytes();
    ensure!(
        bytes <= budget,
        "streets exceed the remaining world context budget"
    );
    // The ground of the lot knows the lamps of now, the atlas those of the world file.
    let light = |mesh: &mut GpuMesh, tile| {
        if !(close.1.contains(&tile) && mesh.light_street_by(lot)) {
            preview.light_street_by_far_tile(device, mesh, atlas, tile)?;
        }
        Ok(())
    };
    let chunks = upload_streets((device, queue), preview, streets, light)?;
    Ok(Some((chunks, bytes)))
}

fn upload_streets(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    streets: installed::roads::PreparedRoads,
    light: impl Fn(&mut GpuMesh, [u32; 2]) -> Result<()>,
) -> Result<Vec<ExteriorTerrainChunk>> {
    let materials = preview.upload_images(device, queue, &streets.textures);
    let assignments: Vec<_> = (0..streets.textures.len()).map(Some).collect();
    let upload = |prepared: &PreparedMesh, tile| -> Result<WorldContextMesh> {
        let mut mesh = preview.upload(device, prepared, &materials, &assignments)?;
        light(&mut mesh, tile)?;
        Ok(WorldContextMesh::new(mesh, prepared))
    };
    (streets.chunks.into_iter())
        .map(|chunk| {
            let tile = chunk.tile;
            let sharp =
                |mesh| Ok::<_, anyhow::Error>(upload(mesh, tile)?.with_rim(mesh, chunk.rim));
            Ok(ExteriorTerrainChunk {
                tile,
                sparse: (chunk.sparse.as_ref())
                    .map(|mesh| upload(mesh, tile))
                    .transpose()?,
                dense: chunk.dense.as_ref().map(sharp).transpose()?,
            })
        })
        .collect()
}

fn plan_neighborhood_lods(
    source: NeighborhoodSource<'_>,
    origins: &[[u32; 2]],
    textures: TextureOptions,
    remaining: usize,
    complete: bool,
    issues: &mut Vec<String>,
) -> Result<NeighborhoodPlan> {
    let sources = lot_context::DistanceSources::open(source.lots, source.base_world)?;
    let context = lot_context::read(
        &sources,
        source.instance,
        source.origin,
        source.heading,
        origins,
    )?;
    if complete {
        ensure!(context.issues.is_empty(), "{}", context.issues.join("; "));
    }
    issues.extend(context.issues);
    plan_lot_models(
        &sources,
        context.models,
        textures,
        remaining,
        complete,
        issues,
    )
}

fn plan_lot_models(
    sources: &lot_context::DistanceSources,
    models: Vec<lot_context::ContextModel>,
    textures: TextureOptions,
    mut remaining: usize,
    complete: bool,
    issues: &mut Vec<String>,
) -> Result<NeighborhoodPlan> {
    let mut plan = NeighborhoodPlan {
        remaining_bytes: remaining,
        ..Default::default()
    };
    // The atlas is part of the same saved model, even if the VFS has an override.
    for model in models {
        let lot_instance = model.instance;
        let package = sources.for_lot(lot_instance);
        let result = (|| -> Result<_> {
            let mut prepared = model.mesh;
            ensure!(
                model.textures.len() == prepared.parts.len()
                    && model.ao_textures.len() == prepared.parts.len(),
                "distance model texture ordinals do not match draw ranges"
            );
            let mut available = remaining
                .checked_sub(prepared.buffer_bytes())
                .context("distance model mesh exceeds the remaining world context budget")?;
            let mut staged = BTreeMap::new();
            let mut stage_atlas = |key| -> Result<()> {
                if plan.images.contains_key(&key) || staged.contains_key(&key) {
                    return Ok(());
                }
                let entry = package
                    .entries()
                    .iter()
                    .find(|entry| entry.tgi == key)
                    .with_context(|| format!("missing baked atlas {key} in selected world"))?;
                let image = decode_image(&package.read(entry)?, textures)
                    .with_context(|| format!("decode baked atlas {key}"))?;
                available = available
                    .checked_sub(image.data.len())
                    .context("distance model atlas exceeds the remaining world context budget")?;
                staged.insert(key, image);
                Ok(())
            };
            let mut albedo = Vec::new();
            let mut ranges = Vec::new();
            let mut ao_keys = Vec::new();
            let source_parts = model.textures.into_iter().zip(model.ao_textures);
            for (range, (key, ao)) in prepared.parts.iter().zip(source_parts) {
                let Some(key) = key.filter(|_| !range.is_empty()) else {
                    continue;
                };
                stage_atlas(key)?;
                albedo.push(key);
                ranges.push(range.clone());
                ao_keys.push(ao);
            }
            ensure!(
                !ranges.is_empty(),
                "distance model has no drawable baked atlas parts"
            );
            for key in &mut ao_keys {
                if let Some(ao) = *key {
                    if let Err(error) = stage_atlas(ao) {
                        if complete {
                            return Err(error.context("AO atlas"));
                        }
                        issues.push(format!(
                            "Neighbor lot {lot_instance:016X} AO atlas: {error:#}"
                        ));
                        *key = None;
                    }
                }
            }
            prepared.parts = ranges;
            Ok((
                NeighborhoodModel {
                    instance: lot_instance,
                    mesh: prepared,
                    albedo,
                    ao: ao_keys,
                },
                staged,
                available,
            ))
        })();
        match result {
            Ok((model, staged, available)) => {
                plan.models.push(model);
                plan.images.extend(staged);
                remaining = available;
            }
            Err(error) if complete => {
                return Err(error.context(format!("Neighbor lot {lot_instance:016X}")))
            }
            Err(error) => issues.push(format!("Neighbor lot {lot_instance:016X}: {error:#}")),
        }
    }
    plan.remaining_bytes = remaining;
    Ok(plan)
}

fn upload_neighborhood_lods(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    plan: NeighborhoodPlan,
    complete: bool,
    issues: &mut Vec<String>,
) -> Result<Vec<WorldContextMesh>> {
    let images: BTreeMap<Tgi, GpuImage> = plan
        .images
        .into_iter()
        .map(|(key, image)| (key, preview.upload_baked_lot_image(device, queue, &image)))
        .collect();
    let mut models = Vec::with_capacity(plan.models.len());
    for model in plan.models {
        let result = (|| -> Result<_> {
            let materials = preview.bind_images(model.albedo.iter().map(|key| &images[key]));
            let assignments: Vec<_> = (0..model.albedo.len()).map(Some).collect();
            let mut mesh = preview.upload(device, &model.mesh, &materials, &assignments)?;
            mesh.mark_as_baked_lot();
            if model.ao.iter().any(Option::is_some) {
                let ao: Vec<_> = model
                    .ao
                    .iter()
                    .map(|key| key.as_ref().map(|key| &images[key]))
                    .collect();
                preview.set_baked_lot_ao(device, &mut mesh, &ao)?;
            }
            let mut surface = WorldContextMesh::new(mesh, &model.mesh);
            surface.lot = Some(model.instance);
            Ok(surface)
        })();
        match result {
            Ok(mesh) => models.push(mesh),
            Err(error) if complete => {
                return Err(error.context(format!("Neighbor lot {:016X}", model.instance)))
            }
            Err(error) => issues.push(format!("Neighbor lot {:016X}: {error:#}", model.instance)),
        }
    }
    Ok(models)
}

fn world_paint_chunks(paint: &CameraPaint) -> Vec<WorldTerrainChunk<'_>> {
    paint
        .chunks
        .iter()
        .map(|chunk| WorldTerrainChunk {
            origin: chunk.origin,
            layers: &chunk.layers,
            masks: &chunk.masks,
        })
        .collect()
}

fn world_paint_source<'a>(
    paint: &'a CameraPaint,
    chunks: &'a [WorldTerrainChunk<'a>],
) -> WorldTerrainPaint<'a> {
    WorldTerrainPaint {
        origin: paint.origin,
        axes: paint.axes,
        detail: paint.detail,
        colors: &paint.colors,
        chunks,
    }
}

fn world_paint_bytes(paint: &CameraPaint) -> usize {
    let colors: usize = paint
        .colors
        .iter()
        .flatten()
        .map(|image| image.data.len())
        .sum();
    colors
        + paint
            .chunks
            .iter()
            .flat_map(|chunk| &chunk.masks)
            .map(Vec::len)
            .sum::<usize>()
}

/// The paint of a lot over the images from [`read_live_paint`].
fn live_layers<'a>(
    lot: &'a LotSpec,
    mips: &'a [Vec<PreparedTexture>],
) -> Vec<TerrainPaintLayer<'a>> {
    let layers = lot.terrain.layers.iter().zip(mips);
    layers
        .map(|(layer, mips)| TerrainPaintLayer {
            mips,
            coverage: &layer.coverage,
        })
        .collect()
}

fn read_live_paint(
    vfs: &Vfs,
    lot: &LotSpec,
    budget: &mut usize,
) -> Result<([u32; 2], Vec<Vec<PreparedTexture>>)> {
    let layers = &lot.terrain.layers;
    if layers.is_empty() {
        return Ok(([0; 2], Vec::new()));
    }
    ensure!(lot.cell_size == 1.0, "expected local paint on a metre grid");
    let mask_size = lot.size.map(|side| side * 4 + 1);
    let mut mips = Vec::with_capacity(layers.len());
    for layer in layers {
        ensure!(
            layer.coverage_size == Some(mask_size),
            "expected local paint coverage sampled every quarter metre"
        );
        let key = lot
            .materials
            .iter()
            .find(|material| material.id == layer.material)
            .and_then(|material| material.texture)
            .context("missing local paint texture")?;
        let chain = installed::paint_mip::read_chain(vfs, key.0, *budget)?;
        *budget -= chain.iter().map(|image| image.data.len()).sum::<usize>();
        mips.push(chain);
    }
    let used: usize = mips
        .iter()
        .map(|chain| installed::paint_mip::bytes(chain))
        .sum();
    let whole = *budget + used;
    installed::paint_mip::match_sizes(&mut mips, whole)?;
    *budget = whole
        - mips
            .iter()
            .map(|chain| installed::paint_mip::bytes(chain))
            .sum::<usize>();
    Ok((mask_size, mips))
}

mod build_update;
mod created_models;
mod finishes_live;
mod furnish;
mod ground_light;
mod rebuild;
pub use finishes_live::SurfaceMaterial;
use furnish::Furnished;
pub use rebuild::{LiveSurfaces, LotRebuild, Rebuilt, RebuiltBuilding};
mod floor_marks;
mod indicators;
mod mirrors;
mod near_land;
mod photo;
mod picking;
mod pond;
mod pools;
mod precipitation;
mod room_light;
mod scene_detail;
mod sky;
mod terrain_update;
#[cfg(test)]
mod towns_tests;
mod weather;
pub use super::installed::LiveLight;
pub use super::objects::{ClockPose, LiveMedia, MediaCommand, ObjectMaterial, ObjectOverlay};
pub use created_models::CreatedModel;
pub use floor_marks::FloorTile;
pub use indicators::SlotModel;
pub use near_land::{LandJob, LandPiece};
pub use photo::{PhotoLeases, PhotoView, PictureWait};
use picking::Surface;
pub use picking::{SceneHit, SceneHitKind};

/// Read the current shader time and optional rate control for a full model GUID.
pub type ParticleJetReader<'a> = dyn Fn(u64) -> (f32, Option<[f32; 4]>) + 'a;

/// Inputs borrowed only for one draw. Mesh jets and Swarm have separate clocks.
#[derive(Clone, Copy, Default)]
pub struct LotParticles<'a> {
    pub swarm: Option<&'a oh_render::preview::ParticlePass>,
    pub jet_rate: Option<&'a ParticleJetReader<'a>>,
}

enum ScenePass<'a> {
    Live(Option<LotParticles<'a>>),
    Cas,
    Photograph,
}

impl ScenePass<'_> {
    fn terrain_shadow(
        &self,
        shadow: &mut WorldTerrainShadow,
        camera: &CameraView,
        light: [f32; 3],
    ) -> Option<TerrainShadowFrame> {
        // Only the live camera retains its sub-metre shadow anchor across frames.
        let projection = match self {
            Self::Live(_) => shadow.camera.projection(camera, light),
            Self::Cas => return None,
            Self::Photograph => TerrainShadowCamera::default().projection(camera, light),
        }?;
        Some(TerrainShadowFrame {
            projection,
            resolution: shadow.resolution,
        })
    }
}

// Detail traversal starts at ground level and ends at the first missing root.
fn detail_roots(levels: &[LevelSpec], lowest: i32) -> impl Iterator<Item = u32> + '_ {
    (0..).map_while(move |level| installed::rendered_level(levels, lowest, level).map(|l| l.id))
}

fn world_camera_pose(
    camera: &CameraView,
    origin: [f32; 3],
    yaw: f32,
) -> Option<([f32; 3], [f32; 3])> {
    let rotation = Quat::from_rotation_y(yaw);
    let [eye, target] = [camera.eye(), camera.target()]
        .map(|p| Vec3::from_array(origin) + rotation * Vec3::from_array(p));
    (eye.is_finite() && target.is_finite() && eye != target)
        .then_some((eye.to_array(), target.to_array()))
}

impl OpenLot {
    /// Whether the signed lot level participates in the detailed lot wait.
    pub fn has_detail_root(&self, level: i32) -> bool {
        usize::try_from(level).is_ok_and(|index| {
            detail_roots(&self.levels, self.lot_lighting_lowest_level)
                .nth(index)
                .is_some()
        })
    }

    /// Converts a signed lot level to a rendered level ID, skipping missing floors.
    pub fn level_id(&self, lot_level: i32) -> Option<u32> {
        installed::rendered_level(&self.levels, self.lot_lighting_lowest_level, lot_level)
            .map(|level| level.id)
    }

    /// Whether `view` opens a level below the ground.
    fn opened_underground(&self, view: BuildingView) -> bool {
        (view.opened_level())
            .and_then(|id| self.lot_lighting_lowest_level.checked_add_unsigned(id))
            .is_some_and(|level| level < 0)
    }

    /// Returns the room light at a lot-local position, or none outdoors.
    pub fn interior_light_at(&self, level_id: u32, position: [f32; 3]) -> Option<[f32; 3]> {
        let source = interior_lightmap_solver::SolverLightmaps::new(
            self.lot_lighting.as_ref()?,
            self.lot_lighting_lowest_level,
        );
        self.interior_lightmaps
            .rooms
            .light_at(level_id, position, &source)
    }

    /// Samples the minimum shader light at a lot-local bounds centre. Returns
    /// none outdoors or before this room's first lighting message.
    pub fn interior_object_light_at(
        &self,
        level_id: u32,
        center: [f32; 3],
        owner: Option<u64>,
    ) -> Option<oh_world::lot_lighting::InteriorObjectLight> {
        let source = interior_lightmap_solver::SolverLightmaps::new(
            self.lot_lighting.as_ref()?,
            self.lot_lighting_lowest_level,
        );
        let room = self
            .interior_lightmaps
            .rooms
            .floor(level_id, [center[0], center[2]])?;
        source.object_light(level_id, room, center, owner)
    }

    /// Finds the lamps that light an actor outdoors. Returns their span for
    /// [`GpuMesh::set_character_light`], valid until the next call for the actor.
    pub fn light_actor_outdoors(&mut self, id: u32, level: u32, center: [f32; 3]) -> [u32; 2] {
        let lamps = (self.lot_lighting.as_ref().zip(self.lamps.as_ref()))
            .filter(|(job, _)| {
                SolverLightmaps::new(job, self.lot_lighting_lowest_level).outdoors(level, center)
            })
            .map_or_else(Vec::new, |(_, lamps)| {
                outdoor_lamps(lamps.outdoors().near(center), center, true)
            });
        let old = self.actor_lamps.remove(&id);
        if lamps.is_empty() {
            return [0; 2];
        }
        let place = old.map_or_else(
            || {
                let taken: BTreeSet<_> = self.actor_lamps.values().map(|(at, _)| *at).collect();
                (0..).find(|at| !taken.contains(at)).unwrap_or_default()
            },
            |(place, _)| place,
        );
        let span = [place * OUTDOOR_LAMPS, lamps.len()].map(|n| n as u32);
        self.actor_lamps.insert(id, (place, lamps));
        span
    }

    /// The list of lamps of a frame, so far with those of the actors.
    fn actor_lamp_list(&self) -> Vec<ObjectLamp> {
        let places = self.actor_lamps.values().map(|(place, _)| place + 1).max();
        let mut list = vec![ObjectLamp::default(); places.unwrap_or(0) * OUTDOOR_LAMPS];
        for (place, lamps) in self.actor_lamps.values() {
            for (slot, lamp) in list[place * OUTDOOR_LAMPS..].iter_mut().zip(lamps) {
                *slot = ObjectLamp::new(lamp.direction, lamp.color);
            }
        }
        list
    }

    /// IDs of the saved models in this lot, including linked placements.
    pub fn material_owners(&self) -> &[u64] {
        self.objects.material_owners()
    }

    /// Start a complete media snapshot. Its previous leases allow the visitor
    /// to skip unchanged frames and meshes, even for large portraits.
    pub fn begin_scene_media(&self) -> LiveMedia {
        self.objects.begin_scene_media()
    }

    pub fn set_scene_media(&mut self, media: LiveMedia) {
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_scene_media(&media);
        }
        self.objects.set_scene_media(&media);
    }

    /// Load an immutable design image once and share it between both views.
    /// Replaced keys disappear with the next material snapshot.
    pub fn set_design_images(
        &mut self,
        rows: &[ObjectMaterial],
        mut load: impl FnMut(Tgi) -> Result<Option<PreparedTexture>>,
    ) -> Result<()> {
        let keys: BTreeSet<_> = rows
            .iter()
            .filter(|row| row.lod.type_id == 0)
            .map(|row| row.diffuse)
            .chain(self.objects.design_stairs().values().copied())
            .collect();
        let images = self.objects.design_images();
        images.retain(|key, _| keys.contains(key));
        for key in keys {
            if let std::collections::btree_map::Entry::Vacant(entry) = images.entry(key) {
                if let Some(image) = load(key)? {
                    entry.insert(std::sync::Arc::new(image));
                }
            }
        }
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.design_images().clone_from(images);
        }
        Ok(())
    }

    /// A complete snapshot. Absent entries resume using their saved color preset.
    pub fn set_object_materials(&mut self, materials: &[ObjectMaterial]) {
        self.objects.set_object_materials(materials);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_object_materials(materials);
        }
    }

    /// Reads the order of the rugs that lie on others. `read` gets the last
    /// revision and gives the present one, with all rows if it is another.
    pub fn refresh_rugs(&mut self, read: impl FnOnce(u64) -> (u64, Vec<(u64, u16)>)) {
        self.objects.refresh_rugs(read);
    }

    /// The geometry state of each owner whose scripts selected one.
    pub fn set_geometry_states(&mut self, rows: &[(u64, u32)]) {
        self.objects.set_geometry_states(rows);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_geometry_states(rows);
        }
    }

    /// The material state of each owner whose scripts selected one.
    pub fn set_material_states(&mut self, rows: &[(u64, u32)]) {
        self.objects.set_material_states(rows);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_material_states(rows);
        }
    }

    /// Half-transparent models by owner. As with fading trees, the reflection
    /// probe keeps them solid.
    pub fn set_faded_models(&mut self, rows: &[(u64, f32)]) {
        self.objects.set_faded_models(rows);
    }

    /// Replace the per-mesh suppression list without detaching an object's children.
    pub fn set_suppressed_models(&mut self, ids: &[u64]) {
        self.objects.set_suppressed_models(ids);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_suppressed_models(ids);
        }
    }

    /// Replace live scratch and selected material maps in both views of the lot.
    pub fn set_object_overlays(&mut self, overlays: &[ObjectOverlay]) {
        self.objects.set_object_overlays(overlays);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_object_overlays(overlays);
        }
    }

    /// Updates the lot node shared by the main view and exterior lighting probe.
    pub fn set_focus_visibility(&mut self, visible: bool) {
        self.objects.set_focus_visibility(visible);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_focus_visibility(visible);
        }
    }

    /// Draws every object with its most detailed LOD regardless of distance,
    /// as the game does for the active lot when its texture quality asks for it.
    pub fn set_force_high_lod(&mut self, force: bool) {
        self.objects.set_force_high_lod(force);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_force_high_lod(force);
        }
    }

    /// Replaces this frame's live controllers. Unbound placements keep sharing their authored mesh.
    pub fn set_clock_poses(&mut self, poses: &[ClockPose]) {
        self.objects.set_clock_poses(poses);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_clock_poses(poses);
        }
    }

    /// Switch the ambient baseline without unloading geometry or losing daylight.
    pub fn set_dark_lot(&mut self, enabled: bool) {
        if let Some(job) = &mut self.lot_lighting {
            job.set_dark_lot(enabled);
        }
    }

    /// Lights the rooms with the lamps as the game has them now, all of them in
    /// each call. Returns the number of rooms to solve for a change.
    pub fn set_lights(&mut self, lights: &[LiveLight]) -> Option<usize> {
        let (job, lamps) = (self.lot_lighting.as_mut()?, self.lamps.as_mut()?);
        let vfs = self.assets.vfs();
        lamps.show((lights, self.weather.hour()), job, |key| {
            installed::room_lights::installed_lights(vfs, key)
        })
    }

    /// Lights what stands outdoors with the lamps outside every lot and those
    /// outdoors on other lots, all of them in each call. Returns how many lights they have after a change.
    pub fn set_town_lights(&mut self, lights: &[LiveLight]) -> Option<usize> {
        let (lamps, vfs) = (self.lamps.as_mut()?, self.assets.vfs());
        lamps.show_town(lights, |key| {
            installed::room_lights::installed_lights(vfs, key)
        })
    }

    /// Lights the ground with the lamps outside every lot and those on the
    /// ground floor of all other lots, all of them in each call. Until the first
    /// call the ground shows the light stored with the world.
    pub fn set_ground_lights(&mut self, lights: &[LiveLight]) {
        let Some(lamps) = &mut self.lamps else {
            return;
        };
        let vfs = self.assets.vfs();
        lamps.show_ground(lights, |key| {
            installed::room_lights::installed_lights(vfs, key)
        });
    }

    /// Reports whether the selected lot's room lighting has been built.
    pub fn lot_lighting_readiness(&self) -> LotDetailStatus {
        self.lot_lighting
            .as_ref()
            .map_or(LotDetailStatus::Unknown, |job| job.readiness())
    }

    /// Advance once per draw, including offscreen viewers without a scene loader.
    fn advance_lot_lighting(
        &mut self,
        camera: &CameraView,
        options: &LotFrameOptions,
    ) -> Result<()> {
        if let Some(job) = &mut self.lot_lighting {
            let shown = options
                .view
                .opened_level()
                .and_then(|id| self.lot_lighting_lowest_level.checked_add_unsigned(id))
                .unwrap_or(self.lot_lighting_display_level);
            job.set_shown_level(shown);
            if let Some(sun) = self.weather.window_sun(self.probe_yaw) {
                job.follow_sun(&sun);
            } else if !job.follows_sun() {
                let direction = Vec3::from_array(options.light.toward_light)
                    .try_normalize()
                    .context("invalid room sunlight direction")?;
                let sky = camera.sky_gradient().map(|sky| {
                    let [_, _, dark, light] = sky.colors();
                    [light, dark]
                });
                job.set_window_daylight(direction.to_array(), camera.sun_color(), sky);
            }
            if let Err(error) = job.advance(self.watched) {
                self.structure_issues
                    .push(format!("Room lighting: {error:#}"));
                self.lot_lighting = None;
            }
        }
        Ok(())
    }

    /// GPU bytes for the models and images of the objects, which the main view
    /// shares with the reflection.
    pub fn set_object_gpu_budget(&mut self, bytes: u64) {
        self.object_gpu.set_budget(bytes);
    }

    /// Tells whether this lot is on screen. The loading of a neighbour gives
    /// way to it.
    pub fn set_watched(&mut self, watched: bool) {
        self.watched = watched;
        self.assets.set_watched(watched);
    }

    /// Reports whether the installed lot's wall chunks were prepared and uploaded.
    ///
    /// A wall that is left out or not cut to shape is among
    /// [`Self::structure_issues`]. It does not change any more, so that nobody
    /// has to wait for it.
    pub fn wall_geometry_readiness(&self) -> LotDetailStatus {
        self.wall_geometry
    }

    /// What the lot leaves out or draws otherwise than the original, found when
    /// it was opened and edited.
    pub fn structure_issues(&self) -> &[String] {
        &self.structure_issues
    }

    /// Submits instances separately for comparison with the viewer's batched draws.
    pub fn set_individual_object_draws(&mut self, enabled: bool) {
        self.individual_object_draws = enabled;
    }

    /// Whether the installed sea geometry and its authored material are resident.
    pub fn has_sea_surface(&self) -> bool {
        self.sea.is_some()
    }

    /// Whether streets around the installed lot were built from the world's roads.
    pub fn has_streets(&self) -> bool {
        !self.streets.is_empty()
    }

    /// Number of neighboring lot distance models with authored textures uploaded.
    pub fn neighborhood_lod_count(&self) -> usize {
        self.neighborhood_lods.len()
    }

    /// Number of exterior tiles with authored geometry uploaded.
    pub fn world_terrain_mesh_chunks(&self) -> usize {
        self.exterior_terrain.len() + self.distant_terrain.len()
    }

    /// Whether terrain samples installed paint mip chains in the current camera.
    pub fn uses_live_terrain_paint(&self) -> bool {
        self.terrain.has_terrain_paint()
    }

    /// Whether the installed world ground samples its original mip chains in the viewport.
    pub fn uses_live_world_terrain_paint(&self) -> bool {
        self.terrain.has_world_terrain_paint()
    }

    /// Whether the installed world's distant light maps are resident for rendering.
    pub fn has_world_terrain_light_maps(&self) -> bool {
        self.terrain.has_world_terrain_light_maps()
    }

    /// Whether the installed world's distant normal maps are resident for rendering.
    pub fn has_world_terrain_normal_maps(&self) -> bool {
        self.terrain.has_world_terrain_normal_maps()
    }

    /// Whether a completed capture supplies diffuse light to the distant world terrain.
    pub fn has_captured_exterior_diffuse(&self) -> bool {
        self.exterior_probe
            .as_ref()
            .is_some_and(|probe| probe.target.has_captured_exterior_diffuse())
    }

    /// Whether the exterior capture has loaded its authored sky cube.
    pub fn has_capture_sky(&self) -> bool {
        self.exterior_probe
            .as_ref()
            .is_some_and(|probe| probe.target.has_capture_sky())
    }

    /// Computes the installed clear-noon sun direction in the lot coordinate frame.
    pub fn clear_noon_direction(&self) -> Result<[f32; 3]> {
        let world = self
            .context_world
            .as_deref()
            .context("clear-noon lighting requires an installed world lot")?;
        installed::clear_noon_direction(world, self.probe_yaw)
    }

    /// Enables the installed clear-noon terrain atmosphere and returns the sun direction.
    pub fn configure_clear_noon_lighting(&mut self) -> Result<[f32; 3]> {
        let world = self
            .context_world
            .as_deref()
            .context("clear-noon lighting requires an installed world lot")?;
        let (root, package) = installed::clear_noon_world(world)?;
        let direction = installed::daylight::clear_noon(&root, self.probe_yaw)?;
        self.start.clear_noon_sun = match installed::daylight::clear_noon_sun_color(&root) {
            Ok(color) => Some(color),
            Err(error) => {
                self.structure_issues
                    .push(format!("Clear-noon sunlight: {error:#}"));
                None
            }
        };
        self.start.clear_noon_gamma = match installed::daylight::clear_noon_gamma(&root)
            .and_then(|channels| channels.map(GammaCurve::new).transpose())
        {
            Ok(curve) => curve,
            Err(error) => {
                self.structure_issues
                    .push(format!("Clear-noon GammaBlit: {error:#}"));
                None
            }
        };
        if let Some(probe) = &mut self.exterior_probe {
            probe
                .target
                .set_raw_capture_color(self.start.clear_noon_gamma.is_some());
            probe.requested_at = None;
        }
        self.start.clear_noon_bloom = None;
        let sky = (|| -> Result<SkyGradient> {
            let sky = installed::daylight::clear_noon_sky(&root, self.probe_yaw)?;
            let origin = self
                .world_origin
                .context("world-space lot origin is unavailable")?;
            let sea_surface_y = installed::sea_level(&package)? - origin[1];
            let gradient = SkyGradient::new(sky.colors, sky.toward_sun)?
                .with_world_dome(origin, self.probe_yaw)?
                .with_minimum_y(sea_surface_y - 0.5)?;
            let Some(high_resolution) = TerrainLod::installed().bloom_high_resolution() else {
                return Ok(gradient);
            };
            match sky.bloom_weight {
                Ok(Some(weight)) => {
                    let gradient = gradient.with_bloom_weight(weight)?;
                    self.start.clear_noon_bloom = Some((high_resolution, sea_surface_y));
                    Ok(gradient)
                }
                Ok(None) => Ok(gradient),
                Err(error) => {
                    self.structure_issues
                        .push(format!("Clear-noon Bloom: {error:#}"));
                    Ok(gradient)
                }
            }
        })();
        self.start.clear_noon_sky = match sky {
            Ok(sky) => Some(sky),
            Err(error) => {
                self.structure_issues
                    .push(format!("Clear-noon sky: {error:#}"));
                None
            }
        };
        if let Some(probe) = self
            .exterior_probe
            .as_mut()
            .filter(|_| self.terrain.has_world_terrain_normal_maps())
        {
            let result = (|| -> Result<()> {
                let Some(dome) = installed::daylight::clear_noon_probe_dome(&root)? else {
                    return Ok(());
                };
                let (fallback, _) = load_default_diffuse_probe(self.assets.vfs(), 64, 256 * 1024)?;
                probe.target.configure_exterior_diffuse(dome, fallback)?;
                if let Err(error) = self
                    .object_gpu
                    .reserve_scene_probe(probe.target.resident_bytes())
                {
                    probe.target.clear_exterior_diffuse();
                    return Err(error);
                }
                probe.requested_at = None;
                Ok(())
            })();
            if let Err(error) = result {
                self.structure_issues
                    .push(format!("Clear-noon exterior diffuse probe: {error:#}"));
            }
        }
        if let Some((probe, sky)) = self.exterior_probe.as_mut().zip(self.start.clear_noon_sky) {
            let result = (|| -> Result<()> {
                let (reference, _) =
                    load_sky_reflection_placeholder(self.assets.vfs(), 256, 2 * 1024 * 1024)?;
                self.object_gpu.reserve_scene_probe(
                    probe.target.resident_bytes_with_capture_sky(&reference),
                )?;
                probe.target.configure_capture_sky(sky, reference);
                probe.requested_at = None;
                Ok(())
            })();
            if let Err(error) = result {
                self.structure_issues
                    .push(format!("Clear-noon capture sky: {error:#}"));
            }
        }
        let fog = (|| -> Result<ClearNoonFog> {
            let LotProjection::Installed(Some(profile)) = self.start.projection else {
                anyhow::bail!("DrawDistance profile is unavailable");
            };
            let elevation = self
                .terrain_elevation
                .as_ref()
                .context("world-space terrain heights are unavailable")?;
            let sea_level = installed::sea_level(&package)?;
            let (authored, horizon) = installed::daylight::clear_noon_fog(&root)?;
            let water_color = match installed::daylight::clear_noon_water_color(&root) {
                Ok(color) => Some(color),
                Err(error) => {
                    if elevation.minimum_world_y < sea_level {
                        self.structure_issues
                            .push(format!("Clear-noon submerged terrain fog: {error:#}"));
                    }
                    None
                }
            };
            let fog = ClearNoonFog {
                authored,
                horizon,
                sea_surface_y: sea_level - elevation.origin_y,
                water_color,
            };
            fog.at_focus(profile, self.start.focus_distance)?;
            Ok(fog)
        })();
        self.start.clear_noon_fog = match fog {
            Ok(fog) => Some(fog),
            Err(error) => {
                self.structure_issues
                    .push(format!("Clear-noon terrain fog: {error:#}"));
                None
            }
        };
        Ok(direction)
    }
    /// Whether the selected save includes a drawable, textured exterior model.
    pub fn has_saved_exterior(&self) -> bool {
        self.saved_exterior.is_some()
    }

    /// Returns the prepared building and its camera-dependent visibility metadata.
    pub fn structures(&self) -> Option<&Structures> {
        self.structures.as_ref().map(|(structures, _)| structures)
    }

    /// Repitch the imported slopes and their gable ends once per edit.
    pub fn refresh_roofs(
        &mut self,
        device: &wgpu::Device,
        copy: impl FnOnce(u64, &[u32], &mut [f32], &mut u32, &[[u32; 3]], &mut [u8]) -> u64,
    ) -> Result<()> {
        if let Some((structures, gpu)) = &mut self.structures {
            if structures.refresh_roofs(device, gpu, copy)? {
                self.weather.changed_structure();
                if self.lot_lighting.is_some() {
                    let (pieces, profiles) = structures.shown_roofs();
                    let roofs = outer_shading::Roofs {
                        pieces: &pieces,
                        profiles: profiles.as_ref(),
                    };
                    self.interior_lightmaps.shading.update(roofs);
                    self.interior_lightmaps.invalidate();
                }
            }
        }
        Ok(())
    }

    /// Reads the same ECS lot used to prepare terrain and other render assets.
    pub fn simulation_lot(&mut self) -> Option<LotSpec> {
        self.scene.snapshot()
    }

    /// Shared part decoders for transient character previews.
    pub fn character_assets(&self) -> &AssetServer {
        &self.assets
    }

    /// Borrows this lot's package mount, with the same installation and user overrides.
    pub fn asset_vfs(&self) -> &Vfs {
        self.assets.vfs()
    }

    /// Publishes a simulation frame and returns the same snapshot for GPU upload.
    pub fn publish_character(&mut self, snapshot: CharacterFrame) -> Result<&CharacterFrame> {
        let id = snapshot.id;
        self.scene.publish_character(snapshot)?;
        self.scene
            .character(id)
            .context("missing published character snapshot")
    }
    /// Adds a character vertex stream already transformed into lot coordinates.
    pub fn set_character(&mut self, mesh: GpuMesh) {
        self.set_actor_mesh(demo::actions::ACTOR, mesh);
    }

    /// Registers a skinned world-space vertex stream for a stable actor ID.
    pub fn set_actor_mesh(&mut self, id: u32, mesh: GpuMesh) {
        self.characters.insert(id, (mesh, true));
    }

    /// Updates a previously uploaded character stream at its current position.
    pub fn actor_mesh_mut(&mut self, id: u32) -> Option<&mut GpuMesh> {
        self.characters.get_mut(&id).map(|(mesh, _)| mesh)
    }

    /// The character stream together with the files that its materials need.
    pub fn actor_mesh_and_assets(&mut self, id: u32) -> Option<(&mut GpuMesh, &Vfs)> {
        let (mesh, _) = self.characters.get_mut(&id)?;
        Some((mesh, self.assets.vfs()))
    }

    /// Drops both the GPU geometry and the corresponding simulation snapshot.
    pub fn remove_actor(&mut self, id: u32) {
        self.characters.remove(&id);
        self.actor_lamps.remove(&id);
        self.picking.actors.remove(&id);
        self.scene.remove_character(id);
    }

    /// Controls whether a registered actor participates in color and shadow passes.
    pub fn set_actor_visible(&mut self, id: u32, visible: bool) {
        if let Some((_, active)) = self.characters.get_mut(&id) {
            *active = visible;
        }
    }

    /// Uploads the room light maps again when the source changed them since the last upload.
    fn refresh_interior_lightmaps(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
    ) -> Result<()> {
        // Without a room light solver (no room data) rooms get ambient-only light maps.
        let solver = self.lot_lighting.as_ref().map(|job| {
            interior_lightmap_solver::SolverLightmaps::new(job, self.lot_lighting_lowest_level)
        });
        let source: &dyn interior_lightmaps::LightmapSource = match &solver {
            Some(solver) => solver,
            None => &interior_lightmaps::AmbientOnly,
        };
        let levels = self.levels.iter().map(|level| level.id);
        if self.interior_lightmaps.update(levels, source) {
            let (rooms, shading) = (
                &self.interior_lightmaps.rooms,
                &self.interior_lightmaps.shading,
            );
            if let Some((structures, mesh)) = &mut self.structures {
                if let Err(error) = structures.upload_lightmaps(
                    (device, queue, preview),
                    mesh,
                    (rooms, shading, source),
                ) {
                    self.interior_lightmaps.invalidate();
                    return Err(error);
                }
            }
        }
        if !self.minspec_shaders {
            if let (Some(job), Some((_, mesh))) = (&self.lot_lighting, &mut self.structures) {
                preview.set_mesh_room_effects(queue, mesh, |room| job.room_shading(room));
            }
        }
        Ok(())
    }

    /// Whether the room light maps reached the state a still capture should show.
    pub fn interior_lightmaps_ready(&self) -> bool {
        match &self.lot_lighting {
            Some(job) => interior_lightmaps::LightmapSource::ready(
                &interior_lightmap_solver::SolverLightmaps::new(
                    job,
                    self.lot_lighting_lowest_level,
                ),
            ),
            None => interior_lightmaps::LightmapSource::ready(&interior_lightmaps::AmbientOnly),
        }
    }

    /// Draws terrain, cutaway surfaces and background-loaded objects in one scene.
    pub fn draw(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        options: &LotFrameOptions,
    ) -> Result<(LotFrameStatus, Option<PendingSceneTiming>)> {
        self.draw_with_particles(gpu, preview, renderer, target, camera, (options, None))
    }

    /// Returns the attached object's minimum lighting rig. Only a confirmed
    /// sunny sector selects the exterior rig (`Ok(None)`). Loading and
    /// unclassified objects must not silently inherit the exterior light.
    pub fn particle_object_light(
        &self,
        owner: u64,
        actor: Option<(u32, [f32; 3])>,
    ) -> Result<Option<oh_world::lot_lighting::InteriorObjectLight>, &'static str> {
        if !self.minspec_shaders {
            return Err("shader-profile");
        }
        self.effect_room_light(owner, actor)
    }

    /// The light of the room an effect's parent stands in, for any shader
    /// profile. `Ok(None)` is the sun, as in [`Self::particle_object_light`].
    pub fn effect_room_light(
        &self,
        owner: u64,
        actor: Option<(u32, [f32; 3])>,
    ) -> Result<Option<oh_world::lot_lighting::InteriorObjectLight>, &'static str> {
        // A live Sim supplies its current level and transformed model centre.
        let (level, center) = match actor {
            Some(anchor) => anchor,
            None => self.objects.particle_light_anchor(owner)?,
        };
        let job = self.lot_lighting.as_ref().ok_or("missing-lighting")?;
        let index = self
            .lot_lighting_lowest_level
            .checked_add_unsigned(level)
            .and_then(|level| job.level_index(level))
            .ok_or("missing-level")?;
        let (room, sunny) = job
            .object_light_room(index, [center[0], center[2]])
            .ok_or("missing-room")?;
        if sunny {
            return Ok(None);
        }
        let light = job
            .object_light(index, room, center, actor.is_none().then_some(owner))
            .ok_or("pending-room-light")?;
        Ok(Some(light))
    }

    /// V2 has no room or floor ID. Use the exterior variant only where the
    /// footprint has no interior room on any floor.
    pub fn uses_minspec_exterior_particle_light(&self, position: [f32; 3]) -> bool {
        self.minspec_shaders && self.outside_all_rooms(position)
    }

    /// Whether no floor has an interior room at this place of the footprint.
    pub fn outside_all_rooms(&self, [x, _, z]: [f32; 3]) -> bool {
        !self.levels.iter().any(|level| {
            self.interior_lightmaps
                .rooms
                .floor(level.id, [x, z])
                .is_some()
        })
    }

    /// For tests: gives the courtyard, which no world package has placed, a corner
    /// in world space. A real lot would leave its place.
    #[doc(hidden)]
    pub fn place_in_world(&mut self, origin: [f32; 3]) {
        self.world_origin = Some(origin);
    }

    /// Maps a saved world-space effect into the active lot's rendering coordinates.
    pub fn particle_position(&self, world: [f32; 3], require_inside: bool) -> Option<[f32; 3]> {
        let relative = Vec3::from_array(world) - Vec3::from_array(self.world_origin?);
        let local = self.world_vector_to_lot(relative);
        (local.is_finite() && (!require_inside || self.contains(local))).then_some(local.to_array())
    }

    /// Whether a point in lot coordinates is over the lot and not beside it.
    pub fn contains(&self, local: Vec3) -> bool {
        let [width, depth] = self.lot_extent;
        (0. ..=width).contains(&local.x) && (0. ..=depth).contains(&local.z)
    }

    /// Rotates a world-space velocity into lot coordinates without applying translation.
    pub fn world_vector_to_lot(&self, world: Vec3) -> Vec3 {
        Quat::from_rotation_y(-self.probe_yaw) * world
    }

    /// The way back from [`Self::world_vector_to_lot`].
    pub fn lot_vector_to_world(&self, local: Vec3) -> Vec3 {
        Quat::from_rotation_y(self.probe_yaw) * local
    }

    /// Applies the active floor's world-space cutaway point in the same
    /// lot frame as the camera. Clearing it restores the ordinary cut planes.
    pub fn set_wall_cutaway_focus(&mut self, point: Option<[f32; 3]>) {
        self.wall_cutaway_focus = point.and_then(|world| self.particle_position(world, false));
    }

    /// Uses the live game's eye and target, retaining this lot's projection and weather.
    pub fn view_from_world_pose(
        &self,
        eye: [f32; 3],
        target: [f32; 3],
        size: [u32; 2],
    ) -> Result<CameraView> {
        self.view_from_world_lens(eye, target, size, None)
    }

    /// A live scripted camera may override the usual horizontal field of view.
    pub fn view_from_world_lens(
        &self,
        eye: [f32; 3],
        target: [f32; 3],
        size: [u32; 2],
        lens: Option<f32>,
    ) -> Result<CameraView> {
        let local = |world| {
            self.particle_position(world, false)
                .map(Vec3::from_array)
                .context("saved camera requires a finite world pose and a lot origin")
        };
        let eye = local(eye)?;
        let target = local(target)?;
        self.start
            .project(eye, target, eye.distance(target), size, lens)
    }

    /// Converts the displayed lot camera's planes into the saved world's coordinates.
    pub fn camera_world_planes(&self, camera: &CameraView) -> Option<[[f32; 4]; 6]> {
        camera.world_planes(self.world_origin?, self.probe_yaw)
    }

    /// Returns the displayed eye and target, preserving the full focus distance.
    pub fn camera_world_pose(&self, camera: &CameraView) -> Option<([f32; 3], [f32; 3])> {
        world_camera_pose(camera, self.world_origin?, self.probe_yaw)
    }

    /// Returns the eye and unit forward direction in the saved world's coordinates.
    pub fn camera_world_view(&self, camera: &CameraView) -> Option<([f32; 3], [f32; 3])> {
        let origin = Vec3::from_array(self.world_origin?);
        let rotation = Quat::from_rotation_y(self.probe_yaw);
        let eye = Vec3::from_array(camera.eye());
        let forward = (Vec3::from_array(camera.target()) - eye).try_normalize()?;
        let world_eye = origin + rotation * eye;
        let world_forward = rotation * forward;
        world_eye
            .is_finite()
            .then_some((world_eye.to_array(), world_forward.to_array()))
    }

    /// Draws published particles with the active lot, ahead of scene postprocessing.
    pub fn draw_with_particles(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        (options, particles): (&LotFrameOptions, Option<&oh_render::preview::ParticlePass>),
    ) -> Result<(LotFrameStatus, Option<PendingSceneTiming>)> {
        self.draw_with_particle_sources(
            gpu,
            preview,
            renderer,
            target,
            camera,
            (
                options,
                LotParticles {
                    swarm: particles,
                    jet_rate: None,
                },
            ),
        )
    }

    /// Draw the visible model groups with their current jet rates. Only
    /// selected jet LODs need to read the scene model, even on the first draw.
    pub fn draw_with_particle_sources(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        (options, particles): (&LotFrameOptions, LotParticles<'_>),
    ) -> Result<(LotFrameStatus, Option<PendingSceneTiming>)> {
        self.draw_view(
            gpu,
            preview,
            renderer,
            target,
            camera,
            (options, ScenePass::Live(Some(particles))),
        )
    }

    /// Whether mirrors show the scene or only the environment probe.
    pub fn set_reflections(&mut self, shown: bool) {
        self.reflections = shown;
    }

    /// Draw only the room and actors selected by the CAS scene channel.
    /// Keep the lot and its display lists intact for the return to the world.
    pub fn draw_cas(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        options: &LotFrameOptions,
    ) -> Result<(LotFrameStatus, Option<PendingSceneTiming>)> {
        self.draw_view(
            gpu,
            preview,
            renderer,
            target,
            camera,
            (options, ScenePass::Cas),
        )
    }

    fn draw_view(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        (options, pass): (&LotFrameOptions, ScenePass<'_>),
    ) -> Result<(LotFrameStatus, Option<PendingSceneTiming>)> {
        self.picking.begin_frame();
        let ground_level = self.level_id(0);
        let live = matches!(pass, ScenePass::Live(_));
        let cas = matches!(pass, ScenePass::Cas);
        // As in the original, a level under the ground is seen without the ground and
        // everything around the lot, in front of black.
        let underground = !cas && self.opened_underground(options.view);
        let lit = camera;
        let black;
        let camera = if underground {
            black = lit.clone().with_black_backdrop();
            &black
        } else {
            lit
        };
        let LotParticles {
            swarm: particles,
            jet_rate,
        } = match pass {
            ScenePass::Live(particles) => {
                self.load_sky_material(gpu, renderer);
                self.advance_lot_lighting(camera, options)?;
                self.advance_ground_light(gpu.1);
                self.refresh_interior_lightmaps(gpu, preview)?;
                particles.unwrap_or_default()
            }
            ScenePass::Photograph | ScenePass::Cas => LotParticles::default(),
        };
        let solver = self.lot_lighting.as_ref().filter(|_| !cas).map(|job| {
            interior_lightmap_solver::SolverLightmaps::new(job, self.lot_lighting_lowest_level)
        });
        let lighting_redraw = (!cas && !self.interior_lightmaps_ready()).then_some(Duration::ZERO);
        let world_terrain_near_chunks = self
            .world_terrain_selection
            .as_mut()
            .filter(|_| !cas)
            .map(|selection| selection.update(gpu.1, &self.terrain, camera));
        if let Some(land) = self.near_land.as_mut().filter(|_| !cas) {
            land.look(camera);
        }
        if !cas {
            near_land::level_land(
                gpu.0,
                (&mut self.exterior_terrain, &mut self.streets),
                world_terrain_near_chunks.unwrap_or_default(),
                &self.distant_terrain,
                self.near_land.as_mut(),
            )?;
        }
        let uses_distant_terrain = !cas
            && !underground
            && options.light.shadows
            && (self
                .world_terrain_selection
                .as_ref()
                .is_none_or(|selection| {
                    world_terrain_near_chunks != Some((1u8 << selection.origins.len()) - 1)
                })
                || self
                    .distant_terrain
                    .iter()
                    .any(|mesh| camera.aabb_visible(mesh.bounds)));
        let world_shadow = self
            .world_terrain_shadow
            .as_mut()
            .filter(|shadow| {
                uses_distant_terrain && shadow.resolution <= gpu.0.limits().max_texture_dimension_2d
            })
            .and_then(|shadow| pass.terrain_shadow(shadow, camera, options.light.toward_light));
        let terrain = StaticBatch {
            mesh: &self.terrain,
            parts: None,
        };
        let mut surfaces = Vec::with_capacity(
            2 + self.characters.len()
                + self.exterior_terrain.len()
                + self.distant_terrain.len()
                + self.neighborhood_lods.len(),
        );
        if !cas {
            surfaces.push(terrain);
            self.picking.surface(Surface::LotTerrain);
        }
        let gaze = structures::Gaze {
            eye: camera.eye(),
            direction: Some(camera.direction()),
            focus: self.wall_cutaway_focus,
        };
        let lowered = (self.structures.as_ref())
            .map(|(structures, _)| structures.lowered_walls(gaze, options.view))
            .unwrap_or_default();
        if !cas && options.view == BuildingView::SavedExterior {
            let shell = self
                .saved_exterior
                .as_ref()
                .context("missing saved exterior model")?;
            if self.weather.exterior() {
                surfaces.push(StaticBatch {
                    mesh: &shell.mesh,
                    parts: None,
                });
                self.picking.surface(Surface::Shell);
            }
        } else if let Some((structures, mesh)) = self.structures.as_ref().filter(|_| !cas) {
            structures.visible_parts_from(
                gaze,
                options.view,
                (&lowered, self.objects.build_mode()),
                options.roofs,
                &mut self.visible_parts,
            )?;
            self.weather.filter(structures, &mut self.visible_parts);
            surfaces.push(StaticBatch {
                mesh,
                parts: Some(&self.visible_parts),
            });
            self.picking.surface(Surface::Structure);
        }
        let selected = match options.view {
            BuildingView::SavedExterior => Some(&[][..]),
            BuildingView::Exterior => None,
            BuildingView::WallsUp(level)
            | BuildingView::Cutaway(level)
            | BuildingView::WallsDown(level) => {
                let elevation = self
                    .levels
                    .iter()
                    .find(|entry| entry.id == level)
                    .context("unknown lot level")?
                    .elevation;
                self.visible_levels.clear();
                self.visible_levels.extend(
                    self.levels
                        .iter()
                        .filter(|entry| entry.id == level || entry.elevation < elevation)
                        .map(|entry| entry.id),
                );
                Some(self.visible_levels.as_slice())
            }
        };
        let first_actor = surfaces.len();
        let mut actors_drawn = 0;
        for (&id, (mesh, visible)) in &self.characters {
            if options.view != BuildingView::SavedExterior
                && *visible
                && self
                    .weather
                    .actor(self.scene.character(id), &self.interior_lightmaps.rooms)
                && selected
                    .zip(self.scene.character(id))
                    .is_none_or(|(levels, frame)| levels.contains(&frame.level))
            {
                surfaces.push(StaticBatch { mesh, parts: None });
                self.picking.surface(Surface::Actor(id));
                actors_drawn += 1;
            }
        }
        // Every building view keeps the exterior probe: exterior surfaces of an opened
        // level are lit like those of the full building, while room surfaces choose
        // their own model in the shader.
        // The saved shell has it only from the sky of a running game.
        let sky_lit = (self.exterior_probe.as_ref()).is_some_and(|probe| probe.clock.is_some());
        let exterior = !cas && (sky_lit || options.view != BuildingView::SavedExterior);
        if let Some(probe) = self.exterior_probe.as_mut().filter(|_| live) {
            if exterior {
                if let Err(error) = probe.target.prepare_diffuse_fallback(gpu) {
                    self.structure_issues
                        .push(format!("CASDiffuseProbe: {error:#}"));
                }
            } else {
                probe.objects.release_probe_resources();
                probe.wait = None;
                if probe.capture.take().is_some() {
                    probe.requested_at = None;
                }
            }
            if let Some(clock) = &probe.clock {
                probe.target.set_capture_blend(clock.weight());
            }
            let polled = probe.target.poll(gpu, preview, || {
                probe.clock.as_mut().map_or(1., |clock| {
                    clock.arrived();
                    clock.weight()
                })
            });
            match polled {
                Ok(_) => {}
                Err(error) => {
                    if let Some(clock) = &mut probe.clock {
                        clock.failed();
                    }
                    self.structure_issues
                        .push(format!("Exterior probe filter: {error:#}"));
                }
            }
        }
        if let Some(probe) = self.exterior_probe.as_mut().filter(|probe| {
            live && exterior && !probe.target.is_pending() && probe.until_capture().is_zero()
        }) {
            let result = (|| -> Result<()> {
                // A change of the scene has cleared the time: start again.
                let (views, light, face) = match probe.capture.take() {
                    Some(begun) if probe.requested_at.is_some() => begun,
                    _ => {
                        let mut light = options.light;
                        if let Some(sky) = probe.clock.as_mut().and_then(|clock| clock.begin()) {
                            light.toward_light =
                                sky::to_lot(sky.toward_light, self.probe_yaw).to_array();
                            let sunlight = self.weather.state.environment.lighting.sunlight;
                            probe.target.set_capture_light(CaptureLight {
                                dome: sky.ambient,
                                sun: Some(sky.light.map(|channel| channel * sunlight)),
                            });
                            let origin = self.world_origin.unwrap_or_default();
                            let sea = self.sea.as_ref().map(|sea| sea.surface_y);
                            let gradient = sky::gradient(
                                &sky,
                                (origin, self.probe_yaw),
                                sea,
                                self.minspec_shaders,
                            )?;
                            probe.target.set_capture_gradient(gradient);
                        }
                        (SceneProbe::views(camera, self.probe_yaw)?, light, 0)
                    }
                };
                self.created.show_in_probe(&mut probe.objects)?;
                let mut frame = probe
                    .objects
                    .update_probe(&self.assets, &views, &self.object_gpu);
                if photo::probe_waits(&mut probe.wait, &frame.objects, Instant::now())? {
                    probe.capture = (face > 0).then_some((views, light, face));
                    let refused = |state: &_| matches!(state, ObjectStatus::Waiting(_));
                    if frame.waits_for_memory || frame.objects.values().any(refused) {
                        // The probe draws once it has everything. Until then its
                        // images go to the card, or they would fill the memory.
                        let held = self.object_gpu.prepare(gpu, preview, &frame)?;
                        probe.objects.set_left_out(held.stats.omitted_by_budget);
                    }
                    return Ok(());
                }
                let view = &views[face];
                probe.objects.keep_visible(&mut frame, view);
                if let Some(source) = &solver {
                    probe.objects.apply_interior_light(
                        &mut frame,
                        &self.interior_lightmaps.rooms,
                        source,
                    );
                }
                probe.objects.apply_weather(&mut frame, &self.weather.state);
                if let Some(read) = jet_rate {
                    probe.objects.apply_particle_jet_rates(&mut frame, read);
                }
                let mut visible_parts = Vec::new();
                let mut capture_surfaces = vec![StaticBatch {
                    mesh: &self.terrain,
                    parts: None,
                }];
                capture_surfaces.extend(exterior_terrain_batches(
                    &self.exterior_terrain,
                    world_terrain_near_chunks.unwrap_or_default(),
                    |bounds| view.aabb_visible(bounds),
                ));
                capture_surfaces.extend(near_land::distant_batches(
                    (&self.distant_terrain, self.near_land.as_ref()),
                    |bounds| view.aabb_visible(bounds),
                ));
                capture_surfaces.extend(
                    (self.neighborhood_lods.iter()).filter_map(|mesh| {
                        mesh.batch_if_visible(|bounds| view.aabb_visible(bounds))
                    }),
                );
                capture_surfaces.extend(near_land::street_batches(
                    (&self.streets, self.near_land.as_ref()),
                    world_terrain_near_chunks.unwrap_or_default(),
                    |bounds| view.aabb_visible(bounds),
                ));
                if let Some((structures, mesh)) = &self.structures {
                    structures.visible_parts(
                        views[0].eye(),
                        BuildingView::Exterior,
                        RoofVisibility::Always,
                        &mut visible_parts,
                    )?;
                    self.weather.filter(structures, &mut visible_parts);
                    capture_surfaces.push(StaticBatch {
                        mesh,
                        parts: Some(&visible_parts),
                    });
                }
                capture_surfaces.extend(self.characters.iter().filter_map(
                    |(&id, (mesh, visible))| {
                        (*visible
                            && self
                                .weather
                                .actor(self.scene.character(id), &self.interior_lightmaps.rooms))
                        .then_some(StaticBatch { mesh, parts: None })
                    },
                ));
                let prepared = self.object_gpu.prepare(gpu, preview, &frame)?;
                let scene = SceneBatches {
                    surfaces: &capture_surfaces,
                    objects: Some(
                        prepared
                            .scene_instances_with_individual_draws(self.individual_object_draws),
                    ),
                };
                renderer.capture_probe_face(
                    gpu,
                    preview,
                    &mut probe.target,
                    (&views, self.probe_yaw, face),
                    &scene,
                    light,
                )?;
                if face == 0 {
                    probe.requested_at = Some(Instant::now());
                }
                if face + 1 < views.len() {
                    probe.capture = Some((views, light, face + 1));
                } else {
                    probe.objects.release_probe_resources();
                    probe.wait = None;
                }
                Ok(())
            })();
            if let Err(error) = result {
                self.structure_issues
                    .push(format!("Exterior reflection probe: {error:#}"));
                probe.requested_at = Some(Instant::now());
                if let Some(clock) = &mut probe.clock {
                    clock.failed();
                }
                probe.objects.release_probe_resources();
                probe.wait = None;
            }
        }
        let exterior_probe = self.exterior_probe.as_ref().filter(|_| exterior);
        let captured_probe = exterior_probe
            .filter(|probe| probe.target.is_ready())
            .map(|probe| &probe.target);
        let probe_redraw = self
            .exterior_probe
            .as_ref()
            .filter(|_| !cas)
            .and_then(|probe| {
                if probe.target.is_pending() {
                    Some(Duration::from_millis(16))
                } else {
                    exterior.then(|| probe.until_capture().max(Duration::from_millis(16)))
                }
            });
        let shadow_frustum =
            world_shadow.and_then(|shadow| ViewFrustum::from_projection(shadow.projection));
        self.objects.hide_unbound(cas);
        // The view of a basement leaves out everything outdoors.
        let precipitation = if self.weather.exterior() {
            self.weather.state.environment.precipitation
        } else {
            Default::default()
        };
        self.objects.set_rain(live && precipitation.falls());
        let watches_glass = self.reflections && (live || cas);
        let objects::ViewFrames {
            casters,
            main: mut frame,
            mut reflections,
            glass: faced,
        } = if options.view == BuildingView::SavedExterior {
            objects::ViewFrames {
                casters: shadow_frustum
                    .as_ref()
                    .map(|_| objects::ObjectFrame::default()),
                main: objects::ObjectFrame::default(),
                reflections: Vec::new(),
                glass: Vec::new(),
            }
        } else {
            let lowered = (options.view.opened_level())
                .filter(|_| self.structures.is_some())
                .map(|level| objects::LoweredWalls {
                    level,
                    from_outer: (self.structures.as_ref())
                        .map(|(structures, _)| structures.slopes_from_outer_walls(level, &lowered))
                        .unwrap_or_default(),
                    walls: lowered.clone(),
                    all: matches!(options.view, BuildingView::WallsDown(_)),
                });
            self.objects.set_lowered_walls(lowered);
            let reflect = watches_glass.then(|| {
                let shown = (options.view, options.roofs, cas);
                self.glass_watch.hidden(gpu.0, shown)
            });
            self.objects.update_views(
                &self.assets,
                (camera, shadow_frustum.as_ref(), reflect),
                selected,
                Instant::now(),
                Some(&self.object_gpu),
            )
        };
        let mut lamps = self.actor_lamp_list();
        // The minimum shaders of objects, unlike those of Sims, know no lamps outdoors.
        let outdoors = (self.lamps.as_ref())
            .filter(|_| !self.minspec_shaders)
            .map(|lamps| lamps.outdoors());
        for frame in
            std::iter::once(&mut frame).chain(reflections.iter_mut().map(|other| &mut other.frame))
        {
            if let Some(source) = &solver {
                let rooms = &self.interior_lightmaps.rooms;
                self.objects.apply_interior_light(frame, rooms, source);
                if let Some(outdoors) = outdoors {
                    (self.objects).apply_outdoor_lamps(frame, source, outdoors, &mut lamps);
                }
            }
            // The pictures of the minimum shaders read no light map either.
            if let Some(map) = (self.object_gpu.lamp_map()).filter(|_| !self.minspec_shaders) {
                self.objects.apply_lamp_tiles(frame, map.tiles());
            }
            self.objects.apply_weather(frame, &self.weather.state);
            if let Some(read) = jet_rate {
                self.objects.apply_particle_jet_rates(frame, read);
            }
        }
        renderer.set_object_lamps(gpu.1, &lamps);
        // The walls stand as the player sees them, but a mirror sees their
        // other faces.
        let mut reflected_parts = Vec::new();
        for reflection in &reflections {
            let mut parts = Vec::new();
            if let Some((structures, _)) = self.structures.as_ref().filter(|_| !cas) {
                structures.visible_parts_from(
                    structures::Gaze {
                        eye: reflection.view.eye(),
                        direction: Some(reflection.view.direction()),
                        focus: self.wall_cutaway_focus,
                    },
                    options.view,
                    (&lowered, self.objects.build_mode()),
                    options.roofs,
                    &mut parts,
                )?;
                self.weather.filter(structures, &mut parts);
            }
            reflected_parts.push(parts);
        }
        let other_frames = reflections.iter().map(|reflection| &reflection.frame);
        let others_redraw = (other_frames.chain(&casters))
            .flat_map(|frame| {
                let loading = frame
                    .objects
                    .values()
                    .any(|status| matches!(status, ObjectStatus::Loading));
                frame
                    .next_animation_frame()
                    .into_iter()
                    .chain(loading.then_some(Duration::from_millis(32)))
            })
            .min();
        let fallback = self.object_gpu.reflection_probe();
        let has_reflection_probe = captured_probe.is_some() || fallback.is_some();
        let mut indicators = if live && exterior && has_reflection_probe {
            self.indicators.draws(selected)
        } else {
            Vec::new()
        };
        indicators.retain(|draw| draw.visible(camera));
        let ground_visible =
            selected.is_none_or(|levels| ground_level.is_some_and(|level| levels.contains(&level)));
        let mut burnt = if cas {
            Vec::new()
        } else {
            self.floor_marks.draws(
                gpu,
                preview,
                renderer,
                self.assets.vfs(),
                (
                    &self.interior_lightmaps.rooms,
                    solver
                        .as_ref()
                        .map(|s| s as &dyn interior_lightmaps::LightmapSource),
                ),
                selected,
            )?
        };
        if !cas {
            burnt.extend(self.weather.draws(weather::Pass {
                gpu,
                renderer,
                vfs: self.assets.vfs(),
                structures: self.structures.as_ref().map(|(structures, _)| structures),
                ground_visible,
                roof_visible: match options.roofs {
                    RoofVisibility::Always => true,
                    RoofVisibility::ExteriorOnly => options.view.opened_level().is_none(),
                    RoofVisibility::Hidden => false,
                },
                issues: &mut self.structure_issues,
            }));
        }
        let [water_seconds, water_step] = self.pools.run(Instant::now());
        if live {
            let vfs = self.assets.vfs();
            (self.rings).update(gpu, preview, vfs, &precipitation, water_step);
        }
        let probe = exterior_probe.map(|probe| &probe.target);
        let mut pictures = std::mem::take(&mut self.mirror_pictures);
        // One picture waits for the next mirror while the option is on.
        pictures.truncate(reflections.len().max(usize::from(self.reflections)));
        let reflections_drawn = reflections.len();
        let mut glass = Vec::new();
        let drawn = reflections.into_iter().zip(&reflected_parts);
        for (index, (reflection, parts)) in drawn.enumerate() {
            let view = &reflection.view;
            let land = reflection.outdoors && !cas && !underground;
            let shows = |bounds| view.aabb_visible(bounds);
            let mut reflected = Vec::new();
            if !cas && !underground {
                reflected.push(StaticBatch {
                    mesh: &self.terrain,
                    parts: None,
                });
            }
            if let Some((_, mesh)) = self.structures.as_ref().filter(|_| !cas) {
                reflected.push(StaticBatch {
                    mesh,
                    parts: Some(parts),
                });
            }
            reflected.extend(surfaces[first_actor..].iter().map(|actor| StaticBatch {
                mesh: actor.mesh,
                parts: None,
            }));
            if land {
                reflected.extend(exterior_terrain_batches(
                    &self.exterior_terrain,
                    world_terrain_near_chunks.unwrap_or_default(),
                    shows,
                ));
                reflected.extend(near_land::distant_batches(
                    (&self.distant_terrain, self.near_land.as_ref()),
                    shows,
                ));
                reflected.extend(
                    (self.neighborhood_lods.iter()).filter_map(|mesh| mesh.batch_if_visible(shows)),
                );
                reflected.extend(near_land::street_batches(
                    (&self.streets, self.near_land.as_ref()),
                    world_terrain_near_chunks.unwrap_or_default(),
                    shows,
                ));
                reflected.extend(
                    (self.sea.iter())
                        .filter(|sea| view.eye()[1] > sea.surface_y)
                        .map(|sea| &sea.surface)
                        .chain(&self.lot_water)
                        .filter_map(|mesh| mesh.batch_if_visible(shows)),
                );
            }
            if exterior && has_reflection_probe {
                reflected.extend(self.pools.batches(selected, view));
            }
            let prepared = self.object_gpu.prepare(gpu, preview, &reflection.frame)?;
            if pictures
                .get(index)
                .is_none_or(|old| old.size != target.size)
            {
                pictures.truncate(index);
                pictures.push(RenderTarget::new(gpu.0, target.size));
            }
            let reflected_particles = particles
                .map(|particles| particles.reflected(gpu.0, view))
                .transpose()?
                .flatten();
            // Submitted before the next view puts its instances into the
            // shared buffers.
            renderer.draw_with_effects(
                gpu,
                preview,
                &pictures[index],
                (view, self.probe_yaw, probe, None),
                &SceneBatches {
                    surfaces: &reflected,
                    objects: Some(
                        prepared
                            .scene_instances_with_individual_draws(self.individual_object_draws),
                    ),
                },
                (
                    SceneLight {
                        timestamps: false,
                        ..options.light
                    },
                    oh_render::preview::SceneEffects {
                        burnt: &burnt,
                        reflected_particles: reflected_particles.as_ref(),
                        fallback: fallback.as_deref(),
                        water_seconds,
                        ..Default::default()
                    },
                ),
            )?;
            glass.extend(reflection.glass.into_iter().map(|piece| (index, piece)));
        }
        let mirrors: Vec<_> = glass
            .into_iter()
            .map(|(index, (glass, probe_share))| SceneMirror {
                picture: &pictures[index],
                glass,
                probe_share,
            })
            .collect();
        let (prepared, prepared_casters) = self.object_gpu.prepare_with_terrain_shadow(
            gpu,
            preview,
            &frame,
            casters.as_ref(),
            self.picking.placements(),
        )?;
        self.objects.set_left_out(
            prepared.stats.omitted_by_budget
                + (prepared_casters.as_ref()).map_or(0, |draw| draw.stats.omitted_by_budget),
        );
        let mut world_terrain_shadow_casters = 0;
        let terrain_shadow = world_shadow
            .zip(prepared_casters)
            .zip(shadow_frustum.as_ref())
            .map(|((shadow, casters), frustum)| {
                let local_count = surfaces.len();
                surfaces.extend(exterior_terrain_batches(
                    &self.exterior_terrain,
                    world_terrain_near_chunks.unwrap_or_default(),
                    |bounds| frustum.aabb_visible(bounds),
                ));
                surfaces.extend(near_land::distant_batches(
                    (&self.distant_terrain, self.near_land.as_ref()),
                    |bounds| frustum.aabb_visible(bounds),
                ));
                world_terrain_shadow_casters = surfaces.len() - local_count;
                // Submit before uploading the main camera's instances into the shared buffers.
                let shadow =
                    renderer.prepare_terrain_shadow(
                        gpu,
                        preview,
                        shadow,
                        &SceneBatches {
                            surfaces: &surfaces,
                            objects: Some(casters.scene_instances_with_individual_draws(
                                self.individual_object_draws,
                            )),
                        },
                        options.light.timestamps,
                    );
                surfaces.truncate(local_count);
                shadow
            })
            .transpose()?;
        let used_world_terrain_shadow = terrain_shadow.is_some();
        let local_surface_count = surfaces.len();
        surfaces.extend(exterior_terrain_batches(
            if cas { &[] } else { &self.exterior_terrain },
            world_terrain_near_chunks.unwrap_or_default(),
            |bounds| camera.aabb_visible(bounds),
        ));
        let overlap_end = surfaces.len();
        if !cas {
            surfaces.extend(near_land::distant_batches(
                (&self.distant_terrain, self.near_land.as_ref()),
                |bounds| camera.aabb_visible(bounds),
            ));
        }
        self.picking.world_terrain(surfaces.len());
        // The pointer still finds the ground that is not drawn, behind everything else.
        let mut ground = Vec::new();
        let (local_surface_count, overlap_end) = if underground {
            ground.push(surfaces.remove(0));
            ground.extend(surfaces.drain(local_surface_count - 1..));
            self.picking.hide_ground(surfaces.len());
            (surfaces.len(), surfaces.len())
        } else {
            (local_surface_count, overlap_end)
        };
        let distant_world_terrain_mesh_draws = surfaces.len() - overlap_end;
        let world_terrain_mesh_draws = surfaces.len() - local_surface_count;
        let local_and_terrain_count = surfaces.len();
        let around_lot = !cas && !underground;
        surfaces.extend(
            self.neighborhood_lods
                .iter()
                .filter(|_| around_lot)
                .filter_map(|mesh| {
                    let batch = mesh.batch_if_visible(|bounds| camera.aabb_visible(bounds))?;
                    self.picking.surface(Surface::Neighbor(mesh.lot));
                    Some(batch)
                }),
        );
        let neighborhood_lod_draws = surfaces.len() - local_and_terrain_count;
        let before_streets = surfaces.len();
        if around_lot {
            surfaces.extend(
                near_land::street_batches(
                    (&self.streets, self.near_land.as_ref()),
                    world_terrain_near_chunks.unwrap_or_default(),
                    |bounds| camera.aabb_visible(bounds),
                )
                .inspect(|_| self.picking.surface(Surface::Street)),
            );
        }
        let streets_drawn = surfaces.len() > before_streets;
        let sea = self
            .sea
            .as_ref()
            .filter(|_| around_lot)
            .filter(|sea| camera.eye()[1] > sea.surface_y)
            .and_then(|sea| {
                sea.surface
                    .batch_if_visible(|bounds| camera.aabb_visible(bounds))
            });
        let sea_surface_drawn = sea.is_some();
        if sea_surface_drawn {
            self.picking.surface(Surface::Sea);
        }
        surfaces.extend(sea);
        let lot_water = (self.lot_water.as_ref())
            .filter(|_| around_lot)
            .and_then(|mesh| mesh.batch_if_visible(|bounds| camera.aabb_visible(bounds)));
        if lot_water.is_some() {
            self.picking.surface(Surface::Sea);
        }
        surfaces.extend(lot_water);
        let mut pools_drawn = false;
        if exterior && has_reflection_probe {
            for batch in self.pools.batches(selected, camera) {
                self.picking.surface(Surface::Sea);
                surfaces.push(batch);
                pools_drawn = true;
            }
        }
        let instances =
            prepared.scene_instances_with_individual_draws(self.individual_object_draws);
        let object_draw_calls = instances.draw_calls();
        let batches = SceneBatches {
            surfaces: &surfaces,
            objects: Some(instances),
        };
        let around = precipitation::Surroundings {
            camera,
            ground: precipitation.ground - self.world_origin.map_or(0., |[_, y, _]| y),
            sea: self.sea.as_ref().map(|sea| sea.surface_y),
        };
        let falls = live && (self.rain).update(gpu, preview, &self.assets, &precipitation, &around);
        let mut rain_cover = Vec::new();
        if falls {
            let building = self.rain.cover(camera.eye(), self.structures.as_ref())?;
            self.rain
                .cover_objects(&self.objects, &frame, around.sea, camera.eye());
            rain_cover.extend(building.map(|mesh| StaticBatch {
                mesh,
                parts: Some(self.rain.parts()),
            }));
            rain_cover.extend(
                (self.saved_exterior.iter())
                    .filter(|_| building.is_none())
                    .chain(&self.neighborhood_lods)
                    .filter_map(|mesh| {
                        mesh.batch_if_visible(|bounds| {
                            PrecipitationDraw::covers(camera.eye(), bounds)
                        })
                    }),
            );
        }
        let sight = (watches_glass)
            .then(|| self.glass_watch.ask(gpu.0, faced))
            .flatten();
        let timing = renderer.draw_with_effects(
            gpu,
            preview,
            target,
            (camera, self.probe_yaw, probe, terrain_shadow),
            &batches,
            (
                options.light,
                oh_render::preview::SceneEffects {
                    burnt: &burnt,
                    particles,
                    reflected_particles: None,
                    indicators: &indicators,
                    precipitation: falls
                        .then(|| self.rain.draw(&precipitation, &rain_cover))
                        .flatten(),
                    fallback: fallback.as_deref(),
                    water_seconds,
                    plants: prepared.plants(),
                    mirrors: &mirrors,
                    sight: sight.as_ref(),
                },
            ),
        )?;
        self.picking.submit(
            gpu,
            preview,
            (camera, target.size, probe),
            &SceneBatches {
                surfaces: &surfaces,
                objects: Some(prepared.pick_instances(self.individual_object_draws)),
            },
            &ground,
            particles,
        )?;
        drop(mirrors);
        self.mirror_pictures = pictures;
        self.glass_watch.asked(sight, camera);
        let glass_redraw = (watches_glass)
            .then(|| self.glass_watch.redraw(camera))
            .flatten();
        let metrics = self.assets.metrics();
        let mut status = LotFrameStatus {
            actors_drawn,
            reflections_drawn,
            world_terrain_near_chunks,
            world_terrain_mesh_draws,
            distant_world_terrain_mesh_draws,
            sea_surface_drawn,
            streets_drawn,
            neighborhood_lod_draws,
            used_world_terrain_shadow,
            world_terrain_shadow_casters,
            placed: frame.objects.len(),
            drawn: prepared.stats.instances,
            authored_diffuse: frame
                .groups
                .iter()
                .filter(|group| group.uses_placement_diffuse())
                .map(|group| group.instances.len())
                .sum(),
            batches: prepared.stats.batches,
            object_draw_calls,
            object_gpu_bytes: prepared.stats.resident_bytes,
            cpu_cache_bytes: metrics.resident_bytes,
            resource_loads: metrics.loads,
            over_budget: prepared.stats.omitted_by_budget,
            pending_resources: metrics.pending,
            waiting_for_memory: frame.plants_without_memory(),
            object_nodes_pending: detail_roots(&self.levels, self.lot_lighting_lowest_level)
                .any(|id| frame.pending_levels.contains(&id) || self.indicators.pending(id)),
            next_animation_frame: frame
                .next_animation_frame()
                .into_iter()
                .chain(probe_redraw)
                .chain(lighting_redraw)
                .chain(others_redraw)
                .chain(glass_redraw)
                .chain(pools_drawn.then_some(Duration::from_millis(16)))
                .min(),
            used_exterior_probe: captured_probe.is_some(),
            issues: self.structure_issues.clone(),
            ..Default::default()
        };
        status.issues.extend(self.rain.issue());
        status.issues.extend(self.rings.issue());
        if live && exterior {
            self.indicators
                .report(&mut status.issues, has_reflection_probe);
        }
        if !has_reflection_probe {
            if exterior && !self.pools.is_empty() {
                (status.issues).push("Pool water: no reflection probe is available".into());
            }
            status.issues.extend(
                frame
                    .omitted_reflections()
                    .map(|id| format!("Object {id}: FlatMirror reflection probe is unavailable")),
            );
        }
        for (id, state) in frame.objects.in_order() {
            match state {
                ObjectStatus::Loading => status.loading += 1,
                ObjectStatus::Hidden => status.hidden += 1,
                ObjectStatus::Waiting(error) => {
                    status.waiting_for_memory += 1;
                    status.detail_load_failures += 1;
                    status.issues.push(format!("Object {id}: {error}"));
                }
                ObjectStatus::Missing(error) => {
                    if Some(id) == self.expected_missing {
                        status.expected_omissions += 1;
                        status
                            .issues
                            .push(format!("Object {id} is an expected demo omission. {error}"));
                    } else {
                        status.detail_load_failures += 1;
                        status.issues.push(format!("Object {id}: {error}"));
                    }
                }
                ObjectStatus::Ready => {}
            }
        }
        status.detail_load_failures += frame.missing_textures.len();
        status.issues.extend(
            frame
                .missing_textures
                .into_iter()
                .map(|(key, error)| format!("Image {key}: {error}")),
        );
        Ok((status, timing))
    }
}

#[cfg(test)]
mod camera_tests {
    use super::*;

    #[test]
    fn detail_roots_skip_basements_and_end_at_first_missing_floor() {
        let levels = [0, 1, 2, 3, 5].map(|id| LevelSpec {
            id,
            elevation: id as f32 - 2.,
        });
        assert!(detail_roots(&levels, -2).eq([2, 3]));
        assert!(detail_roots(&levels, -4).next().is_none());
        assert!(detail_roots(&levels, 1).next().is_none());
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn standalone_draw_refines_an_opened_basement_without_a_loader() -> Result<()> {
        use oh_render::preview::CascadeSettings;
        use oh_world::lot_lighting::{
            Light, LightShape, LightState, LightingCell, RoomLight, Window, WindowSun,
            GLOBAL_DETAIL,
        };
        use oh_world::lot_lighting_job::{LevelInput, LotLightingJob};

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let check = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(
            &device,
            &preview,
            CascadeSettings {
                resolution: 64,
                ..Default::default()
            },
        )?;
        let target = RenderTarget::new(&device, [96, 64]);
        let gpu = (&device, &queue);
        let mut lot = open_lot(demo::PRESET, &[], 0, 32 * 1024 * 1024, gpu, &preview)?;
        let camera = lot.start.view(target.size)?;
        let options = LotFrameOptions {
            view: BuildingView::WallsDown(1),
            roofs: RoofVisibility::Hidden,
            light: SceneLight::default(),
        };
        let cell = LightingCell {
            rooms: [3; 4],
            masks: [0, 1, 0, 0, 0, 0, 0],
            height: 0.,
        };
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
        let input = LevelInput {
            level: -1,
            size: [2, 2],
            cells: vec![Some(cell); 4],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.; 3]],
            origin_y: 0.,
            lights: BTreeMap::from([(3, vec![light])]),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        };
        lot.lot_lighting_lowest_level = -2;
        assert_eq!(lot.level_id(-1), Some(1));
        assert_eq!(lot.level_id(-3), None);
        let rooms = structures::RoomSurfaces {
            size: [2, 2],
            cell_rooms: BTreeMap::from([(1, vec![3; 4])]),
            interior_cells: BTreeMap::from([(1, vec![true; 4])]),
            ..Default::default()
        };
        lot.interior_lightmaps = interior_lightmaps::UploadedLightmaps::new(
            interior_lightmaps::LightmapRooms::new(&rooms),
            Default::default(),
        );
        lot.lot_lighting = Some(room_light::RoomLight::new(LotLightingJob::new(
            vec![input],
            &BTreeSet::new(),
            0,
            true,
            GLOBAL_DETAIL,
        )));
        // Every frame shows the light of before or the complete new one.
        let settle = |lot: &mut OpenLot, camera: &CameraView| {
            let point = [0.5, 1., 0.5];
            let old = lot.interior_light_at(1, point);
            let begin = Instant::now();
            loop {
                let (status, _) = lot.draw(gpu, &preview, &renderer, &target, camera, &options)?;
                if lot.interior_lightmaps_ready() {
                    return anyhow::Ok(());
                }
                assert_eq!(lot.interior_light_at(1, point), old);
                assert_eq!(status.next_animation_frame, Some(Duration::ZERO));
                assert!(begin.elapsed() < Duration::from_secs(10));
            }
        };
        settle(&mut lot, &camera)?;
        assert_eq!(lot.lot_lighting_readiness(), LotDetailStatus::Complete);
        assert_eq!(
            lot.lot_lighting.as_ref().unwrap().applied_detail(0, 3),
            Some(2)
        );
        let point = [0.5, 1., 0.5];
        let before = lot.interior_light_at(1, point).unwrap();
        let object = lot.interior_object_light_at(1, point, None).unwrap();
        // Live actors have no static placement. Their attachments share the
        // evaluated light at the transformed model centre on the active floor.
        let minspec = lot.minspec_shaders;
        lot.minspec_shaders = true;
        assert_eq!(lot.particle_object_light(7, None), Err("missing-placement"));
        assert_eq!(
            lot.particle_object_light(7, Some((1, point))),
            Ok(Some(object))
        );
        assert_eq!(
            lot.particle_object_light(7, Some((2, point))),
            Err("missing-level")
        );
        lot.minspec_shaders = minspec;
        let first_block = |lot: &OpenLot| {
            lot.lot_lighting
                .as_ref()
                .unwrap()
                .wall_parts(0, 2)
                .next()
                .unwrap()
                .1
                .details[2]
                .rect
        };
        let rect = first_block(&lot);
        assert_eq!(lot.interior_light_at(2, point), None);
        assert_eq!(lot.interior_object_light_at(2, point, None), None);
        let sky = SkyGradient::new([[0.; 3], [0.; 3], [0.; 3], [1., 0., 0.]], [0., 1., 0.])?;
        let camera = camera.with_sky_gradient(sky);
        settle(&mut lot, &camera)?;
        let after = lot.interior_light_at(1, point).unwrap();
        assert!(after[0] > before[0], "{before:?} -> {after:?}");
        assert_ne!(lot.interior_object_light_at(1, point, None), Some(object));
        assert_eq!(first_block(&lot), rect);

        // A light change missed by the frame budget must survive a floor change.
        let job = lot.lot_lighting.as_mut().unwrap();
        job.set_window_daylight([0., 1., 0.], [1.; 3], None);
        job.frame(Duration::ZERO);
        job.set_shown_level(0);
        assert!(!job.settled());
        job.frame(Duration::MAX);
        job.frame(Duration::MAX);
        assert!(job.settled());
        assert_eq!(job.applied_detail(0, 3), Some(2));
        assert_ne!(job.room_ambient(0, 3), Some(after));
        device.poll(wgpu::PollType::wait_indefinitely())?;
        assert!(pollster::block_on(check.pop()).is_none());
        Ok(())
    }

    /// Top of the original's wall under a point, by its distance model.
    fn distance_top(faces: &[[Vec3; 3]], [from, to]: [[u32; 2]; 2], along: f32) -> Option<f32> {
        let [a, b] = [from, to].map(|p| glam::Vec2::new(p[0] as f32, p[1] as f32));
        let line = (b - a).normalize();
        let mut top: Option<f32> = None;
        for face in faces {
            let flat = face.map(|p| glam::Vec2::new(p.x, p.z) - a);
            if flat.iter().any(|p| p.perp_dot(line).abs() > 0.02) {
                continue;
            }
            for i in 0..3 {
                let j = (i + 1) % 3;
                let [p, q] = [i, j].map(|k| flat[k].dot(line) - along * a.distance(b));
                if p * q <= 0. && p != q {
                    let y = face[i].y + (face[j].y - face[i].y) * p / (p - q);
                    top = Some(top.map_or(y, |top| top.max(y)));
                }
            }
        }
        top
    }

    /// Reads every lot of every installed world, as entering the lot does.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, reads OPENHOOD_USER_DIR too"]
    fn every_lot_of_the_installed_worlds_is_read() -> Result<()> {
        let mut pending = vec![PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        )];
        if let Some(user) = std::env::var_os("OPENHOOD_USER_DIR") {
            pending.push(PathBuf::from(user).join("InstalledWorlds"));
        }
        let mut worlds = Vec::new();
        while let Some(dir) = pending.pop() {
            for file in std::fs::read_dir(dir)? {
                let path = file?.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("world"))
                {
                    worlds.push(path);
                }
            }
        }
        worlds.sort();
        let mut refused = 0;
        for world in &worlds {
            let package = oh_dbpf::Package::open(world)?;
            let lots = package
                .entries()
                .iter()
                .map(|entry| entry.tgi)
                .filter(|key| key.type_id == oh_formats::types::LDES);
            let (mut read, mut errors) = (0, BTreeMap::<String, Vec<Tgi>>::new());
            for key in lots {
                match installed::read_lot(world, key) {
                    Ok(_) => read += 1,
                    Err(error) => errors.entry(format!("{error:#}")).or_default().push(key),
                }
            }
            println!("LOTS\t{}\t{read}\t{errors:?}", world.display());
            refused += errors.len();
        }
        ensure!(!worlds.is_empty() && refused == 0, "{refused} refusals");
        Ok(())
    }

    /// Every wall edge of a save becomes a wall, and the walls under roofs and
    /// under the open sky are as high as in the original's distance models.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_SAVED_LOT_NHD"]
    fn every_saved_wall_edge_is_built_as_high_as_in_the_original() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save =
            std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("set OPENHOOD_SAVED_LOT_NHD")?;
        let save = Path::new(&save);
        let installed = GameInstall::discover_with_user_content(Path::new(&root), None)?;
        let mut mounts = installed.sources().to_vec();
        let (base, _) = select_base_world(save, &[], installed.sources());
        mounts.push(Source::new(save, 0));
        let vfs = Vfs::new(mounts)?;
        let package = oh_dbpf::Package::open(save)?;
        let mut lots: Vec<_> = package
            .entries()
            .iter()
            .map(|entry| entry.tgi)
            .filter(|key| key.type_id == oh_formats::types::LDES)
            .collect();
        lots.sort_unstable();
        let mut dropped = Vec::new();
        let (mut compared, mut differ) = (0, 0);
        let (mut windows, mut stray) = (0, 0);
        // Fence edges without a wall, half walls, and lots with half walls.
        let mut fences = [0; 3];
        let mut built_fences = 0;
        let mut gates = 0;
        let (mut heights, mut holes) = (BTreeSet::new(), Vec::new());
        for key in lots {
            let read = match installed::read_lot_edit(save, key, base, Vec::new()) {
                Ok(read) => read,
                Err(error) => {
                    eprintln!("LOT {:016X} unreadable: {error:#}", key.instance);
                    continue;
                }
            };
            let (mut spec, mut parts) = (read.spec, read.catalog);
            let (edges, objects) = (spec.walls.len(), spec.objects.len());
            let (standing, mut issues) = std::mem::take(&mut parts.finishes.fences).apply(
                &mut spec,
                &mut parts.wall_heights,
                &vfs,
                &mut parts.object_appearance,
            );
            built_fences += spec.objects.len() - objects;
            let built = spec.walls.len();
            let halves = (parts.wall_heights.values())
                .filter(|heights| heights.half_wall.is_some())
                .count();
            fences[0] += edges - built;
            fences[1] += halves;
            fences[2] += usize::from(halves > 0);
            // Walls without a floor plane above them.
            let mut upper: Vec<_> = (spec.walls.iter())
                .filter(|wall| wall.level > 0 && wall.id & 0x8000_0000 == 0)
                // A half wall ends inside a sheet of a full storey, by its cutout.
                .filter(|wall| parts.wall_heights[&wall.id].half_wall.is_none())
                .filter(|wall| spec.levels.iter().all(|level| level.id != wall.level + 1))
                .filter_map(|wall| {
                    let heights = parts.wall_heights.get(&wall.id)?;
                    Some((wall.id, [wall.from, wall.to], heights.top))
                })
                .collect();
            let finishes =
                installed::apply_surface_finishes(&mut spec, parts.finishes, parts.ground_floors);
            issues.extend(
                read.issues
                    .into_iter()
                    .filter(|issue| issue.contains("wall") && !issue.contains("identified")),
            );
            let mut open = 0;
            let appearance = &parts.object_appearance;
            let (saved, ..) = installed::openings::collect(
                (&spec, &[]),
                &vfs,
                parts.lowest_level,
                &appearance.wall_locations,
                &appearance.native_ids,
            );
            let saved = saved.with_fences(standing);
            if let Some(roof) = parts.roof {
                let (roofs, details) = roof.apply(&mut spec, &vfs);
                issues.extend(roofs);
                match roof.active_gables(
                    &mut spec,
                    &parts.upper_edges,
                    &finishes.walls,
                    &details,
                    &vfs,
                ) {
                    Ok(mut gables) => {
                        let near = &mut gables.near;
                        let cuts = saved.apply(&mut spec, near, &vfs, parts.lowest_level, &[]);
                        stray += cuts.issues.len();
                        gates += cuts.gates.len();
                        windows += near.iter().filter(|g| !g.openings.is_empty()).count();
                        upper.retain(|(id, ..)| spec.walls.iter().any(|wall| wall.id == *id));
                        open = upper.len();
                        let near = &gables.near;
                        upper.extend(near.iter().map(|g| (g.id, [g.from, g.to], g.top)));
                        for wall in &gables.near {
                            heights.insert((wall.height * 100.).round() as i32);
                            if wall.height < 2.9 {
                                eprintln!("  low {} {} {}", wall.id, wall.level, wall.height);
                            }
                            holes.extend(
                                (wall.openings.iter())
                                    .map(|hole| hole.vertical[1] - hole.vertical[0])
                                    .max_by(f32::total_cmp),
                            );
                        }
                        for (reason, count) in gables.skipped {
                            issues
                                .push(format!("Built {count} walls under a roof uncut: {reason}"));
                        }
                    }
                    Err(error) => issues.push(format!("gables: {error:#}")),
                }
                let faces = roof.distance_walls().unwrap_or_default();
                for (_, ends, tops) in &upper {
                    for along in [0.02, 0.98] {
                        let ours = tops[0] + (tops[1] - tops[0]) * along;
                        if let Some(theirs) = distance_top(&faces, *ends, along) {
                            compared += 1;
                            if (ours - theirs).abs() > 0.16 {
                                differ += 1;
                                eprintln!("  {ends:?} at {along}: {ours} not {theirs}");
                            }
                        }
                    }
                }
            }
            eprintln!(
                "LOT {:016X} walls {built}, open {open}, gables {}: {issues:?}",
                key.instance,
                upper.len() - open
            );
            dropped.extend(issues.into_iter().filter(|issue| issue.contains("wall")));
        }
        eprintln!("compared {compared} tops, {differ} differ");
        assert!(dropped.is_empty(), "{dropped:?}");
        assert_eq!(fences, [5081, 837, 21]);
        eprintln!("{built_fences} fence segments and posts, {gates} behind gates");
        assert!(compared > 2700, "{compared}");
        // Two walls of AE66005049690B40 start under the end of a higher roof;
        // the original raises them to it there.
        assert_eq!(differ, 6);
        // The other masks lie on no edge of the wall graph.
        assert_eq!((windows, stray), (39, 105));
        eprintln!("storeys {heights:?} cm, holes {holes:?}");
        // The height of a storey maps the finish and the window masks.
        assert!(
            heights.iter().all(|cm| (290..=310).contains(cm)),
            "{heights:?}"
        );
        assert!(
            holes.iter().all(|hole| (0.8..2.9).contains(hole)),
            "{holes:?}"
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed Sunset Valley world"]
    fn installed_finishes_are_the_same_bytes_from_several_threads() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let root = PathBuf::from(root);
        let world = root.join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let mut lot = installed::read_lot(&world, "D063545B:00000000:6C11001BA64BDAF0".parse()?)?;
        let parts = lot.catalog;
        let finishes =
            installed::apply_surface_finishes(&mut lot.spec, parts.finishes, parts.ground_floors);
        let mut mounts = GameInstall::discover_with_user_content(&root, None)?
            .sources()
            .to_vec();
        mounts.push(Source::new(&world, 0));
        let vfs = Vfs::new(mounts)?;
        let options = TextureOptions {
            bc: true,
            max_dimension: 8192,
        };
        let roof = RoofDetails::default();
        let prepare = |key| build_update::material(&roof, &finishes, &vfs, key, options);
        let materials = &lot.spec.materials;
        let used = materials.iter().map(|material| material.id).collect();
        let parallel = crate::lot_data::prepare_lot_textures(
            materials,
            &used,
            4,
            &AtomicBool::new(false),
            prepare,
        );
        let mut composed = 0;
        for (&key, texture) in &parallel {
            match (prepare(key), texture) {
                (Ok(alone), Ok(texture)) => {
                    assert_eq!(
                        (alone.size, alone.row_pitch, alone.layout),
                        (texture.size, texture.row_pitch, texture.layout)
                    );
                    assert!(alone.data == texture.data, "{key} differs");
                    composed += u32::from(finishes.recipes.contains_key(&key));
                }
                (Err(alone), Err(error)) => {
                    assert_eq!(format!("{alone:#}"), format!("{error:#}"));
                }
                _ => panic!("{key} loads on one side only"),
            }
        }
        eprintln!(
            "{composed} composed finishes of {} textures match",
            parallel.len()
        );
        assert!(composed > 10, "{composed}");
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed Sunset Valley world"]
    fn monotone_ground_floors_replace_the_terrain_under_them() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let world =
            PathBuf::from(root).join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let mut lot = installed::read_lot(&world, "D063545B:00000000:6C11001BA64BDAF0".parse()?)?;
        let parts = lot.catalog;
        let finishes =
            installed::apply_surface_finishes(&mut lot.spec, parts.finishes, parts.ground_floors);
        let ground = parts.lowest_level.unsigned_abs();
        let holes = structures::floor_covered_terrain_cells(&lot.spec, &finishes.floors, ground);
        let ground_cells = lot
            .spec
            .floors
            .iter()
            .filter(|floor| floor.level == ground)
            .count();
        let mixed = finishes
            .floors
            .values()
            .filter(|detail| {
                detail
                    .sectors
                    .is_some_and(|sectors| sectors.contains(&None))
            })
            .count();
        let hidden = holes.iter().filter(|hole| **hole).count();
        assert_eq!((ground_cells, mixed, hidden), (177, 16, 161));
        // Kitchen and porch path cells lose their terrain. The partly paved flower-bed
        // cells and the yard keep it.
        assert!(holes[4 * 20 + 10] && holes[20 + 6]);
        assert!(!holes[20 + 5]);
        assert!(!holes[25 * 20 + 18]);
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_SAVED_LOT_NHD, OPENHOOD_TEST_WORLD and OPENHOOD_GAME_DIR"]
    fn saved_aurora_camera_reads_all_local_and_world_paint_layers() -> Result<()> {
        let path = |name| std::env::var_os(name).map(PathBuf::from).context(name);
        let save = path("OPENHOOD_SAVED_LOT_NHD")?;
        let base = path("OPENHOOD_TEST_WORLD")?;
        let install = GameInstall::discover(&path("OPENHOOD_GAME_DIR")?)?;
        let mut sources = install.sources().to_vec();
        sources.push(Source::new(&base, -1));
        let dir = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(sources, &dir.path().join("paint.idx"))?;
        let imported = installed::read_lot_with_ground_context(
            &save,
            "D063545B:00000000:AE66005049690AF0".parse()?,
            Some(&base),
        )?;
        let mut remaining = 128 << 20;
        let (size, colors) = read_live_paint(&vfs, &imported.spec, &mut remaining)?;
        assert_eq!(size, [257; 2]);
        assert_eq!(colors.len(), 6);
        assert!(colors
            .iter()
            .all(|mips| mips.len() == 11 && mips[0].size == [1024; 2]));
        let ground = imported
            .catalog
            .world_ground
            .context("missing saved lot terrain")?;
        let paint = installed::world_ground::camera_paint(&vfs, &ground, remaining)?;
        assert_eq!(paint.chunks.len(), 1);
        assert_eq!(paint.chunks[0].layers.len(), 8);
        assert_eq!(paint.chunks[0].masks.len(), 2);
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_SAVED_LOT_NHD and OPENHOOD_TEST_WORLD for Aurora Skies"]
    fn saved_neighbors_use_rebuilt_models_and_keep_unmodified_world_models() -> Result<()> {
        let save =
            PathBuf::from(std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("missing saved NHD")?);
        let base = PathBuf::from(std::env::var_os("OPENHOOD_TEST_WORLD").context("missing world")?);
        let imported = installed::read_lot_with_ground_context(
            &save,
            "D063545B:00000000:AE66005049690AF0".parse()?,
            Some(&base),
        )?;
        let lot = imported.catalog;
        let ground = lot.world_ground.context("missing saved lot terrain")?;
        assert_eq!(ground.world, base);
        let source = NeighborhoodSource {
            world: &ground.world,
            lots: &save,
            base_world: lot.base_world.as_deref(),
            instance: lot.instance,
            origin: lot.origin,
            heading: lot.heading,
        };
        let mut issues = Vec::new();
        let origins: Vec<_> = (0..64).map(|i| [(i % 8) * 256, (i / 8) * 256]).collect();
        let plan = plan_neighborhood_lods(
            source,
            &origins,
            TextureOptions {
                bc: true,
                max_dimension: 8192,
            },
            256 << 20,
            true,
            &mut issues,
        )?;
        assert!(issues.is_empty());
        let triangles = |id| {
            plan.models
                .iter()
                .find(|model| model.instance == id)
                .map(|model| model.mesh.triangles.len() / 3)
        };
        assert_eq!(triangles(0xae66_0050_4969_0b10), Some(300));
        assert_eq!(triangles(0xae66_0050_4969_0ac0), Some(12));
        assert_eq!(triangles(lot.instance), None);
        assert_eq!(plan.models.len(), 83);
        let save = oh_dbpf::Package::open(&save)?;
        let mut saved_atlases = 0;
        for (key, image) in &plan.images {
            if let Some(entry) = save.entries().iter().find(|entry| entry.tgi == *key) {
                let bytes = save.read(entry)?;
                let texture = oh_formats::texture::parse(&bytes)?;
                assert!(image.data == texture.mips()[0].data(), "stale atlas {key}");
                saved_atlases += 1;
            }
        }
        assert_eq!(saved_atlases, 7 * 2);
        Ok(())
    }

    #[test]
    #[ignore = "requires the Aurora Skies save and installed world"]
    fn saved_aurora_ground_uses_the_base_world_mesh() -> Result<()> {
        let save =
            PathBuf::from(std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("missing saved NHD")?);
        let base =
            PathBuf::from(std::env::var_os("OPENHOOD_USER_DIR").context("missing user content")?)
                .join("InstalledWorlds/Aurora Skies.world");
        let imported = installed::read_lot_with_ground_context(
            &save,
            "D063545B:00000000:AE66005049690AF0".parse()?,
            Some(&base),
        )?;
        let ground = imported
            .catalog
            .world_ground
            .context("missing saved lot terrain")?;
        assert_eq!(ground.world, base);
        let [x, z] = ground.mask_origin;
        let [w, d] = ground.mask_size;
        let mut origins = Vec::new();
        for tz in z / 256..=(z + d - 1) / 256 {
            for tx in x / 256..=(x + w - 1) / 256 {
                origins.push([tx * 256, tz * 256]);
            }
        }
        let meshes = world_mesh::load(
            &ground.world,
            &ground,
            imported.catalog.origin[1],
            &origins,
            WorldMeshLevels::Both,
        )?;
        assert_eq!(meshes.len(), origins.len());
        assert!(meshes
            .iter()
            .all(|chunk| chunk.dense.is_some() && chunk.sparse.is_some()));
        Ok(())
    }

    #[test]
    #[ignore = "requires the Aurora Skies save under OPENHOOD_SAVED_LOT_NHD"]
    fn saved_lot_exterior_uses_its_own_mesh_and_atlas() -> Result<()> {
        let path =
            std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("set OPENHOOD_SAVED_LOT_NHD")?;
        let sources = lot_context::DistanceSources::open(Path::new(&path), None)?;
        let key: Tgi = "00B2D882:00B0C507:AE66005049690AF0".parse()?;
        let model = lot_context::selected_model(sources.for_lot(key.instance), key.instance)?;
        let mut issues = Vec::new();
        let plan = plan_lot_models(
            &sources,
            vec![model],
            TextureOptions {
                bc: false,
                max_dimension: 8192,
            },
            16 << 20,
            true,
            &mut issues,
        )?;
        let model = &plan.models[0];
        let atlas = &plan.images[&key];
        assert!(issues.is_empty());
        assert_eq!(model.mesh.triangles.len(), 3010 * 3);
        assert_eq!(atlas.size, [1024, 512]);
        let ao: Tgi = "00B2D882:007E7555:AE66005049690AF0".parse()?;
        assert!(model.ao.iter().all(|binding| *binding == Some(ao)));
        assert_eq!(plan.images[&ao].size, [512, 256]);
        assert!(model.albedo.iter().all(|&albedo| albedo == key));
        assert_eq!(
            atlas.data.len(),
            (atlas.size[0] * atlas.size[1] * 4) as usize
        );
        println!(
            "exterior vertices={} triangles={} parts={} atlas={}x{}",
            model.mesh.vertices.len(),
            model.mesh.triangles.len() / 3,
            model.mesh.parts.len(),
            atlas.size[0],
            atlas.size[1]
        );
        Ok(())
    }

    #[test]
    fn a_save_of_a_town_installed_twice_uses_the_installation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let worlds = base.join("game/GameData/Shared/NonPackaged/Worlds");
        let store = base.join("user/InstalledWorlds");
        for folder in [&worlds, &store] {
            std::fs::create_dir_all(folder)?;
            std::fs::write(folder.join("Town.world"), [])?;
        }
        let install =
            GameInstall::discover(&base.join("game"))?.with_user_content(&base.join("user"))?;
        let save = Path::new("Town_0x12345678.nhd");
        assert_eq!(
            select_base_world(save, &[], install.sources()),
            (Some(worlds.join("Town.world").as_path()), None)
        );
        Ok(())
    }

    #[test]
    fn saved_world_context_matches_a_unique_explicit_package() {
        let sources = [
            PathBuf::from("unrelated/Studio.world"),
            PathBuf::from("InstalledWorlds/Scenic Bay.WORLD"),
            PathBuf::from("other/Scenic Bay.package"),
        ];
        let save = Path::new("Saves/scenic bay_0x1234aBcD.NHD");
        let installed = |paths: &[PathBuf]| -> Vec<_> {
            paths.iter().map(|path| Source::new(path, 0)).collect()
        };
        let matching_base_world =
            |save: &Path, paths: &[PathBuf]| select_base_world(save, paths, &[]).1;
        assert_eq!(matching_base_world(save, &sources), Some(1));
        assert_eq!(
            select_base_world(save, &[], &installed(&sources)),
            (Some(sources[1].as_path()), None)
        );
        assert_eq!(
            matching_base_world(Path::new("scenic bay_0x12345678.world"), &sources),
            None
        );
        assert_eq!(
            matching_base_world(Path::new("scenic bay_0x1234567.nhd"), &sources),
            None
        );
        assert_eq!(
            matching_base_world(Path::new("scenic bay_0x1234567z.nhd"), &sources),
            None
        );
        let ambiguous = [
            sources[1].clone(),
            PathBuf::from("another/Scenic Bay.world"),
        ];
        assert_eq!(matching_base_world(save, &ambiguous), None);
        assert_eq!(
            select_base_world(save, &ambiguous, &installed(&sources)),
            (None, None)
        );
        assert_eq!(
            select_base_world(save, &sources, &installed(&ambiguous)),
            (Some(sources[1].as_path()), Some(1))
        );
    }

    const LIMITS: OrbitLimits = OrbitLimits {
        distances: [2.5, 30.],
        pitch: [-1.4, 0.],
        horizon: -0.2,
        click: [0.5, 0.7],
        growth: 0.3,
    };

    #[test]
    fn a_full_turn_around_the_target_ends_in_the_same_view() {
        let target = Vec3::new(3., 1., 4.);
        let start = Vec3::new(9., 8., 10.);
        let mut camera = LotCamera::facing(start, target);
        camera.keep_target(LIMITS);
        let step = std::f32::consts::TAU / 0.008 / 100.;
        for turn in 1..=100 {
            camera.look(step, 0.);
            assert!(camera.target().distance(target) < 1e-3);
            assert!((camera.eye.distance(target) - start.distance(target)).abs() < 1e-3);
            if turn == 50 {
                let opposite = Vec3::new(-3., 8., -2.);
                assert!(camera.eye.distance(opposite) < 1e-2, "{}", camera.eye);
            }
        }
        assert!(camera.eye.distance(start) < 1e-2, "{}", camera.eye);
        // A camera without a target still turns its eye.
        let mut free = LotCamera::facing(start, target);
        free.look(step, 40.);
        assert_eq!(free.eye, start);
        assert!(free.target().distance(target) > 0.1);
    }

    #[test]
    fn a_turn_stops_at_the_slopes_and_shows_the_sky_without_going_down() {
        let target = Vec3::new(3., 1., 4.);
        let mut camera = LotCamera::facing(Vec3::new(9., 8., 10.), target);
        camera.keep_target(LIMITS);
        let slope = |camera: &LotCamera| camera.direction().y.asin();
        let distance = camera.focus_distance;
        let height = |slope: f32| target.y - distance * slope.sin();
        camera.look(0., 1000.);
        assert!((slope(&camera) + 1.4).abs() < 1e-3);
        assert!((camera.eye.y - height(-1.4)).abs() < 1e-3);
        // The view goes up to the horizon, the eye stops above the target.
        camera.look(0., -1000.);
        assert!(slope(&camera).abs() < 1e-3);
        assert!((camera.eye.y - height(-0.2)).abs() < 1e-3);
        assert!(camera.target().distance(target) < 1e-3);
        // The first motion down turns the view back at once.
        camera.look(0., 0.4 / 0.008);
        assert!((slope(&camera) + 0.4).abs() < 1e-3);
        assert!((camera.eye.y - height(-0.4)).abs() < 1e-3);
        assert!(camera.target().distance(target) < 1e-3);
    }

    #[test]
    fn the_wheel_keeps_the_target_and_the_distances_to_it() {
        let target = Vec3::new(3., 1., 4.);
        let mut camera = LotCamera::facing(Vec3::new(9., 8., 10.), target);
        camera.keep_target(LIMITS);
        let turn = |camera: &mut LotCamera, clicks| {
            (0..40).for_each(|_| camera.wheel(clicks));
            assert!(camera.target().distance(target) < 1e-3);
            camera.eye.distance(target)
        };
        assert!((turn(&mut camera, 1.) - 2.5).abs() < 1e-3);
        assert!((turn(&mut camera, -1.) - 30.).abs() < 1e-3);
        // Parts of a click, as a smooth wheel gives them, add up to it.
        let mut parts = camera;
        camera.wheel(1.);
        (0..10).for_each(|_| parts.wheel(0.1));
        assert!(parts.eye.distance(camera.eye) < 1e-2);
        // The map view allows no other distance, all the way in and out.
        let mut map = LotCamera::facing(target + Vec3::new(0., 700., 400.), target);
        let far = map.eye.distance(target);
        map.keep_target(OrbitLimits {
            distances: [far, far],
            ..LIMITS
        });
        for clicks in [1., -1., 0.1] {
            assert!((turn(&mut map, clicks) - far).abs() < 0.01);
        }
        // A view from beyond the limits comes into them without a jump,
        // and in fewer clicks than the way has metres.
        let mut map = LotCamera::facing(target + Vec3::new(0., 700., 400.), target);
        map.keep_target(LIMITS);
        let far = map.eye.distance(target);
        map.wheel(-1.);
        assert!((map.eye.distance(target) - far).abs() < 0.01);
        map.wheel(1.);
        let first = far - map.eye.distance(target);
        assert!((50. ..200.).contains(&first), "{first}");
        let clicks = (0..).take_while(|_| {
            map.wheel(1.);
            map.eye.distance(target) > 30.
        });
        assert!((10..40).contains(&clicks.count()));
    }

    #[test]
    fn installed_camera_uses_clip_planes_at_the_focus_distance() -> Result<()> {
        let mut camera = LotCamera::facing(Vec3::ZERO, Vec3::Z);
        camera.projection = LotProjection::Installed(Some(InstalledCameraProfile::parse(
            "option DrawDistance
             setting $High
             prop $ConfigGroup ClipPlaneDistances 0.25, 0.75, 200, 3000
             prop $ConfigGroup ClipPlaneExponent 2
             prop $ConfigGroup ClipPlaneZoomClose 100
             prop $ConfigGroup ClipPlaneZoomDistant 200
             end",
            oh_assets::camera_profile::DrawDistance::High,
        )?));
        camera.aim_at(Vec3::ZERO, Vec3::Z * 150.);
        let view = camera.view([120, 80])?;
        assert!(!view.sphere_visible([0., 0., 0.2], 0.));
        assert!(view.sphere_visible([0., 0., 0.4], 0.));
        assert!(view.sphere_visible([0., 0., 890.], 0.));
        assert!(!view.sphere_visible([0., 0., 910.], 0.));
        assert!(view.sphere_visible([4., 0., 10.], 0.));
        assert!(!view.sphere_visible([4.3, 0., 10.], 0.));
        Ok(())
    }

    #[test]
    fn world_camera_pose_transforms_both_points_at_their_real_distance() -> Result<()> {
        let camera = CameraView::look_at([2., 3., 4.], [12., -1., 18.], 1., [0.25, 40.])?;
        let (eye, target) =
            world_camera_pose(&camera, [11., 5., -3.], std::f32::consts::FRAC_PI_2).unwrap();
        assert!(Vec3::from_array(eye).distance(Vec3::new(15., 8., -5.)) < 1e-5);
        assert!(Vec3::from_array(target).distance(Vec3::new(29., 4., -15.)) < 1e-5);
        assert!(world_camera_pose(&camera, [f32::NAN; 3], 0.).is_none());
        Ok(())
    }

    #[test]
    fn focus_point_follows_short_camera_movement() -> Result<()> {
        let eye = Vec3::new(2., 4., 8.);
        let target = Vec3::new(2., 4., 20.);
        let mut camera = LotCamera::facing(eye, target);
        assert_eq!(camera.view([120, 80])?.target(), target.to_array());

        camera.walk(0., 1., 0., 0.25);
        camera.wheel(0.5 / 0.88);
        let offset = Vec3::new(0., 0.25, 0.5);
        assert_eq!(
            camera.view([120, 80])?.target(),
            (target + offset).to_array()
        );

        let coincident = LotCamera::facing(eye, eye).view([120, 80])?;
        assert_eq!(coincident.target(), (eye + Vec3::Z).to_array());
        Ok(())
    }

    #[test]
    fn terrain_selection_uses_rotated_world_target_and_world_eye_height() -> Result<()> {
        let selection = WorldTerrainSelection {
            settings: TerrainLod::default(),
            origin: [1100., 1180.],
            axes: [[0., -1.], [1., 0.]],
            origin_y: 45.888_916,
            origins: vec![[1024, 768], [1024, 1024]],
            current: None,
        };
        // Rotation puts the target at (1120, 1120), below the 1152 m snap
        // boundary on both axes. Without it only the second chunk is near.
        let target = [60., 0., 20.];
        let camera = |height| CameraView::look_at([12., height, 8.], target, 1.0, [0.08, 1_000.]);
        assert_eq!(selection.near_chunks(&camera(554.)?), 0b11);
        assert_eq!(selection.near_chunks(&camera(575.)?), 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn opening_a_lot_submits_within_one_turn() -> Result<()> {
        use std::cell::Cell;

        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let turns = Cell::new(0);
        open_lot_until(
            demo::PRESET,
            (&[], Vec::new()),
            (None, None),
            0,
            256 << 20,
            (&device, &queue),
            &preview,
            (&AtomicBool::new(false), &|| {
                turns.set(turns.get() + 1);
                Box::new(())
            }),
        )?;
        assert_eq!(turns.get(), 1);
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed game, Aurora save, and a wgpu adapter"]
    fn a_saved_tree_leaves_the_view_of_a_close_camera() -> Result<()> {
        use anyhow::Context;
        use glam::Vec3;
        use oh_formats::speedtree::PlantType;
        use oh_render::preview::{CascadeSettings, SceneLight, SceneRenderer};
        use std::path::Path;

        let package =
            std::env::var("OPENHOOD_SAVED_LOT_NHD").context("set OPENHOOD_SAVED_LOT_NHD")?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let spec = format!("world:{package}#D063545B:00000000:AE66005049690AF0");
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
                ..Default::default()
            }))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let target = RenderTarget::new(&device, [960, 540]);
        let mut lot = open_lot_with_install(
            &spec,
            &[],
            (Some(Path::new(&game)), None),
            0,
            256 << 20,
            (&device, &queue),
            &preview,
        )?;
        let options = LotFrameOptions {
            view: BuildingView::Exterior,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
        };
        let settle = |lot: &mut OpenLot, eye: Vec3, at: Vec3| {
            let camera = CameraView::look_at(eye.to_array(), at.to_array(), 16. / 9., [0.1, 300.])?;
            // The water of the lot always asks for the next frame, so its wish
            // says nothing about the trees.
            let mut quiet = 0;
            // For one view: a debug build takes most of a second for a frame.
            let deadline = Instant::now() + Duration::from_secs(300);
            loop {
                let (status, _) = lot.draw(
                    (&device, &queue),
                    &preview,
                    &renderer,
                    &target,
                    &camera,
                    &options,
                )?;
                device.poll(wgpu::PollType::wait_indefinitely())?;
                if status.loading == 0 && status.pending_resources == 0 {
                    quiet += 1;
                    if quiet == 60 {
                        return anyhow::Ok(());
                    }
                } else {
                    quiet = 0;
                }
                ensure!(Instant::now() < deadline, "the lot did not settle");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let start = Vec3::from_array(lot.start.view(target.size)?.eye());
        settle(&mut lot, start, Vec3::ZERO)?;
        let trees = lot.objects.trees();
        let (id, position, width) = trees
            .iter()
            .filter(|tree| tree.1 == PlantType::Large)
            .map(|&(id, _, position, width)| (id, position, width))
            .max_by(|a, b| a.2.total_cmp(&b.2))
            .context("no large tree on the lot")?;
        println!("{} fading trees, widest {width:.2} m", trees.len());
        let look = position + Vec3::Y * 2.;
        let mut opacity_at = |distance: f32| -> Result<f32> {
            let eye = position + Vec3::new(0., 2., distance);
            settle(&mut lot, eye, look)?;
            Ok(lot.objects.tree_opacity(id))
        };
        let cushion = width * 0.6;
        assert_eq!(opacity_at(cushion + 11.)?, 1.);
        let near = opacity_at(cushion + 9.)?;
        assert!((near - 0.9).abs() < 0.01, "{near}");
        assert_eq!(opacity_at(cushion + 7.)?, 0.);
        assert_eq!(opacity_at(cushion + 11.)?, 1.);
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed game, Aurora save, and a wgpu adapter"]
    fn grown_plants_replace_the_pictures_near_the_camera() -> Result<()> {
        use anyhow::Context;
        use glam::Vec3;
        use oh_render::preview::{CascadeSettings, SceneLight, SceneRenderer};
        use std::path::Path;

        let package =
            std::env::var("OPENHOOD_SAVED_LOT_NHD").context("set OPENHOOD_SAVED_LOT_NHD")?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let spec = format!("world:{package}#D063545B:00000000:AE66005049690AF0");
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
                ..Default::default()
            }))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let target = RenderTarget::new(&device, [960, 540]);
        let mut lot = open_lot_with_install(
            &spec,
            &[],
            (Some(Path::new(&game)), None),
            0,
            256 << 20,
            (&device, &queue),
            &preview,
        )?;
        let options = LotFrameOptions {
            view: BuildingView::Exterior,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
        };
        let settle = |lot: &mut OpenLot, eye: Vec3, at: Vec3, frames: usize| {
            let camera = CameraView::look_at(eye.to_array(), at.to_array(), 16. / 9., [0.1, 300.])?;
            // The water of the lot always asks for the next frame, so count
            // enough of them for the plants, which come two kinds at a time.
            let mut quiet = 0;
            // For one view: a debug build takes most of a second for a frame.
            let deadline = Instant::now() + Duration::from_secs(300);
            loop {
                let (status, _) = lot.draw(
                    (&device, &queue),
                    &preview,
                    &renderer,
                    &target,
                    &camera,
                    &options,
                )?;
                device.poll(wgpu::PollType::wait_indefinitely())?;
                if status.loading == 0 && status.pending_resources == 0 {
                    quiet += 1;
                    if quiet == frames {
                        return anyhow::Ok(status);
                    }
                } else {
                    quiet = 0;
                }
                ensure!(Instant::now() < deadline, "the lot did not settle");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let start = Vec3::from_array(lot.start.view(target.size)?.eye());
        settle(&mut lot, start, Vec3::ZERO, 60)?;
        let bushes = lot.objects.plants_without_picture();
        let &(_, bush) = bushes.last().context("no plant without a picture")?;
        let ids = bushes.iter().map(|&(id, _)| (id, u64::from(id))).collect();
        lot.objects.bind_native_ids(&ids, &Default::default());
        // From the garden, not out of the house that it stands at.
        let eye = bush + Vec3::new(0., 3., -6.);
        let fading = lot.objects.tree_fading();
        lot.objects.set_tree_fading(fading.pictures_only());
        let flat = settle(&mut lot, eye, bush, 60)?;
        // At how many points of the view the cursor finds such a plant.
        let clicks = |lot: &mut OpenLot| -> Result<usize> {
            let mut hits = 0;
            for (x, y) in (0..9).flat_map(|x| (0..9).map(move |y| (x, y))) {
                lot.set_pick_cursor(Some([x, y].map(|at| 0.4 + 0.025 * at as f32)));
                settle(lot, eye, bush, 1)?;
                let hit = lot.picked()?.filter(|hit| hit.kind == SceneHitKind::Object);
                hits += usize::from(hit.is_some_and(|hit| hit.guid != 0));
            }
            Ok(hits)
        };
        let before = clicks(&mut lot)?;
        lot.objects.set_tree_fading(fading);
        let grown = settle(&mut lot, eye, bush, 60)?;
        let after = clicks(&mut lot)?;
        println!("{after} of 81 points find a bush");
        assert_eq!(before, 0);
        assert!(after > 5);
        println!(
            "{} plants without a picture, {} and {} MB on the GPU, {} hidden, then {}",
            bushes.len(),
            flat.object_gpu_bytes >> 20,
            grown.object_gpu_bytes >> 20,
            flat.hidden,
            grown.hidden,
        );
        assert!(grown.hidden < flat.hidden);
        assert_eq!(grown.over_budget, 0);
        assert_eq!(grown.detail_load_failures, flat.detail_load_failures);
        Ok(())
    }
}
