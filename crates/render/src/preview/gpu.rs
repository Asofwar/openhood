use std::{collections::BTreeMap, ops::Range, sync::Arc};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use wgpu::{util::DeviceExt, *};

use super::{
    view::{BillboardInstance, CameraView, Instance, InstanceTransform, FOV_Y},
    PixelLayout, PreparedCube, PreparedMesh, PreparedTexture, Vertex,
};
use oh_formats::rcol::{Blend, Shine};

use crate::character_material::{ComposedMaterial, ComposedTexture, Map, MaterialSlot};
use crate::gpu_texture::{image, upload, upload_levels};

mod debug_lines;
mod drop_shadow;
mod heads;
mod particle_jet;
mod picking;
mod portrait;
mod precipitation;
mod rain_rings;
mod samples;
mod scene;
mod sea;
mod skinning;
mod terrain_paint;
mod world_terrain;
pub use heads::{HeadDraw, HeadLights, HeadPipeline};
pub use picking::{PickSample, PickedGeometry, ScenePicker};
pub use portrait::{PortraitProgram, PortraitSurface};
pub use precipitation::PrecipitationDraw;
pub use samples::supported_samples;
use samples::SampledDevice;
pub use scene::{
    mirror_view, BurntFloor, BurntMaterial, BurntVertex, CaptureLight, GhostFrame, GhostMaterial,
    GhostSurface, GlassSight, IndicatorDraw, MirrorGlass, ObjectLamp, OccultSurface, ParticleAlign,
    ParticleBlend, ParticleFluid, ParticleModel, ParticleModelDraw, ParticlePass, ParticleSprite,
    ParticleVelocityBasis, PendingSceneTiming, PlantDraw, PlantInstances, PlantMesh, PlantPart,
    PlantVertex, PoolMaterial, PoolMaterialSource, PreparedTerrainShadow, ReflectedParticles,
    SceneBatches, SceneEffects, SceneInstances, SceneLight, SceneMirror, SceneProbe, SceneRenderer,
    SceneTimes, SkyMaterialSource, StaticBatch, TerrainShadowFrame, MAX_OBJECT_LAMPS,
};
pub use sea::{SeaMaterialSource, SeaProfile};
pub use skinning::{Influence, Skinning, SkinningPipeline};
pub use terrain_paint::{TerrainPaintGpu, TerrainPaintLayer};
pub use world_terrain::{
    GpuFarTerrainAtlas, LampTile, LampTiles, WorldFarTerrainSource, WorldTerrainChunk,
    WorldTerrainLightMaps, WorldTerrainNormalMaps, WorldTerrainPaint,
};

const COLOR: TextureFormat = TextureFormat::Rgba8Unorm;
/// The stencil lets a fading model colour each pixel once.
const DEPTH: TextureFormat = TextureFormat::Depth24PlusStencil8;
const ATTRIBUTES: [VertexAttribute; 3] =
    vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
const INSTANCE_ATTRIBUTES: [VertexAttribute; 8] = vertex_attr_array![3 => Float32x4, 4 => Float32x2, 10 => Float32x4, 11 => Float32x3, 12 => Float32x3, 13 => Float32, 14 => Float32x4, 15 => Float32];
const BILLBOARD_ATTRIBUTES: [VertexAttribute; 3] =
    vertex_attr_array![5 => Float32x4, 6 => Float32x4, 7 => Float32x2];
const FULLBRIGHT_ATTRIBUTES: [VertexAttribute; 1] = vertex_attr_array![8 => Float32x3];
const LIGHTMAP_ATTRIBUTES: [VertexAttribute; 1] = vertex_attr_array![9 => Float32x2];

/// Orbit controls around a model's bounds.
#[derive(Debug)]
pub struct OrbitCamera {
    yaw: f32,
    pitch: f32,
    zoom: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            yaw: 0.65,
            pitch: 0.38,
            zoom: 1.0,
        }
    }
}

impl OrbitCamera {
    /// Applies pointer movement in logical pixels.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw - dx * 0.009).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + dy * 0.009).clamp(-1.5, 1.5);
    }

    /// Applies scroll input in logical pixels.
    pub fn zoom(&mut self, scroll: f32) {
        self.zoom = (self.zoom * (-scroll * 0.0025).exp()).clamp(0.45, 4.0);
    }

    fn eye(&self, aspect: f32, center: Vec3, radius: f32) -> (Vec3, f32) {
        let direction = Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        );
        let half_angle = (FOV_Y * 0.5).min((aspect * (FOV_Y * 0.5).tan()).atan());
        let distance = radius * self.zoom / (half_angle.sin() * 0.9);
        (center + distance * direction, distance)
    }

    /// Frames the scene bounds and returns the camera used for drawing and culling.
    pub fn view(&self, size: [u32; 2], center: [f32; 3], radius: f32) -> CameraView {
        let aspect = size[0] as f32 / size[1] as f32;
        let center = Vec3::from_array(center);
        let (eye, distance) = self.eye(aspect, center, radius);
        let far = distance + 2.0 * radius;
        CameraView::perspective(eye, center, aspect, 0.005 * radius, far)
    }
}

/// A model at or above this opacity is drawn solid.
pub const SOLID: f32 = 0.999;

/// A model at or below this opacity casts no shadow.
pub const SHADOWLESS: f32 = 0.01;

/// The parts of a Sim by the way they are drawn.
struct SimParts {
    body: Vec<usize>,
    /// Hair has soft edges.
    hair: Vec<usize>,
    /// These show their back faces too.
    two_sided: Vec<usize>,
}

/// Model geometry and material bindings resident on the GPU.
pub struct GpuMesh {
    vertex: Buffer,
    /// The opacity while the whole character is half transparent.
    fade: Option<f32>,
    /// The lot position, which orders characters by distance.
    place: Vec3,
    sim: Option<SimParts>,
    ghost: Option<scene::Ghost>,
    occult: Option<scene::Occult>,
    portrait: Vec<Option<portrait::Effect>>,
    /// Lighting and waterline for a character already skinned into lot space.
    room_instance: Option<(InstanceTransform, Buffer)>,
    vertex_count: usize,
    triangles: Buffer,
    lines: Buffer,
    materials: GpuMaterials,
    part_images: Vec<Option<usize>>,
    /// Bindings of the parts without an image whose material names a colour.
    plain_parts: Vec<(usize, BindGroup)>,
    bloom_parts: Vec<Option<BindGroup>>,
    fullbright: Option<FullBrightMesh>,
    particle_jets: Vec<particle_jet::Part>,
    draws: Vec<std::ops::Range<u32>>,
    drop_shadows: Vec<drop_shadow::Part>,
    rugs: Vec<usize>,
    mirrors: Option<MirrorParts>,
    terrain_paint: Option<terrain_paint::TerrainPaintGpu>,
    /// The world ground whose light maps light this street at night.
    street_light: Option<terrain_paint::TerrainPaintGpu>,
    sea_surface: Option<sea::SeaSurface>,
    is_terrain: bool,
    meteor_shadow: bool,
    is_baked_lot: bool,
    baked_lot_parts: Vec<Option<BindGroup>>,
    lighting_parts: Vec<Option<BindGroup>>,
    interior_lightmaps: Option<InteriorLightmapMesh>,
    emission: Option<EmissionMesh>,
    /// Parts that mix with the solid scene, from [`PreviewRenderer::set_mesh_blends`].
    overlays: Vec<Overlay>,
    center: Vec3,
    radius: f32,
}

struct FullBrightMesh {
    colors: Buffer,
    parts: Vec<Option<BindGroup>>,
}

/// UV set and materials of the parts that a map lights.
struct EmissionMesh {
    uvs: Buffer,
    parts: Vec<Option<BindGroup>>,
}

/// Second UV set and light-map materials of room surfaces.
struct InteriorLightmapMesh {
    uvs: Buffer,
    parts: Vec<Option<BindGroup>>,
    effects: Vec<(u32, Buffer, [f32; 2])>,
}

/// How a surface uses its light map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum LightmapUse {
    /// The map is all the light of a floor or a wall in a room.
    #[default]
    Room,
    /// The alpha of the map is the share of daylight that reaches a roof.
    Roof,
    /// The alpha of the map darkens an outer wall by up to a half, and its color
    /// is the light of the lamps at night.
    OuterWall,
    /// The color of the map is the light of the lamps at night on a floor outdoors.
    OuterFloor,
}

/// Light-map binding of one draw range of a building.
#[derive(Clone, Copy, Debug)]
pub struct InteriorLightmapPart {
    pub shows: LightmapUse,
    /// Index into the light maps passed with the parts.
    pub lightmap: usize,
    /// Resolved room for this draw range, absent outside a room.
    pub room: Option<u32>,
    /// `InteriorBuildingAmbientColor` of the room the surface belongs to, linear RGB.
    pub ambient: [f32; 3],
    /// Factor that turns the stored second UV set into light-map coordinates:
    /// 1/32768 for floors and 1/4096 for walls, as in the original vertex shaders.
    pub uv_scale: f32,
}

impl LightmapUse {
    /// The third word of the material. Zero is the room of the character editor.
    fn flag(self) -> f32 {
        match self {
            Self::Room => 1.,
            Self::Roof => 2.,
            Self::OuterWall => 3.,
            Self::OuterFloor => 4.,
        }
    }
}

/// One part of a model whose light is baked into a map of its second UV set.
#[derive(Clone, Copy, Debug)]
pub struct BakedLightPart {
    /// Index into the light maps passed with the parts.
    pub lightmap: usize,
    /// Factor of the light map, to which the technique adds 0.25.
    pub strength: [f32; 3],
}

/// A part that a map lights besides the sun and the sky.
#[derive(Clone, Copy, Debug)]
pub struct EmissionPart {
    /// Index into the maps passed with the parts.
    pub map: usize,
    /// Factor of the map in the light of the surface.
    pub light: f32,
    /// What the map adds to the bloom besides its light, as a factor.
    pub bloom: f32,
}

/// A part that mixes with the solid scene.
struct Overlay {
    part: usize,
    blend: Blend,
    /// The factors of an unlit material.
    binding: Option<BindGroup>,
}

/// Pipelines of the parts that mix with the solid scene.
struct OverlayPipelines {
    alpha: RenderPipeline,
    glass: RenderPipeline,
    pane: RenderPipeline,
    glow: RenderPipeline,
}

/// Pipelines that replace the regular material pipeline for selected draw ranges.
#[derive(Clone, Copy)]
pub(crate) struct SpecialPipelines<'a> {
    pub fullbright: &'a RenderPipeline,
    pub interior: &'a RenderPipeline,
    pub emission: &'a RenderPipeline,
    pub regular: &'a RenderPipeline,
    /// The regular pipeline a step nearer, where the batch can hold a rug.
    pub rug: Option<&'a RenderPipeline>,
}

/// Parameters of a verified authored FullBright part.
#[derive(Clone, Copy, Debug)]
pub struct FullBrightPart {
    /// Multiplier applied to each normalized vertex color component.
    pub tint_scale: [f32; 3],
    /// Authored emission weight used by the bloom pass.
    pub bloom_factor: f32,
    /// Enables the authored alpha test with a literal threshold when present.
    pub alpha_threshold: Option<f32>,
}

struct MirrorParts {
    ordinals: Vec<usize>,
    cube: Option<Arc<GpuCube>>,
    mode: MirrorMode,
}

/// Color variants of the original FlatMirror material.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MirrorMode {
    /// Preserve the reflection probe's RGB color.
    #[default]
    Sharp,
    /// Convert the reflection probe's color to grayscale.
    Exterior,
}

impl GpuMesh {
    /// Restore the terrain cells exposed by demolition while preserving
    /// the lot's material and terrain paint bindings.
    pub fn restore_ground_cells(&mut self, device: &Device, mesh: &PreparedMesh) -> Result<()> {
        self.replace_ground_cells(device, mesh)?;
        // The base texture already carries world ground. Keep live world
        // sampling when available, but drop every authored local layer.
        self.terrain_paint = self
            .terrain_paint
            .take()
            .and_then(|mut paint| paint.clear_local_layers().then_some(paint));
        Ok(())
    }

    /// Cut and close cells of the terrain under a changed building. All of
    /// its paint stays.
    pub fn replace_ground_cells(&mut self, device: &Device, mesh: &PreparedMesh) -> Result<()> {
        ensure!(
            mesh.parts.len() == self.draws.len(),
            "mismatched terrain materials"
        );
        let buffer = |label: &str, data: &[u32]| {
            device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::cast_slice(data),
                usage: BufferUsages::INDEX,
            })
        };
        self.triangles = buffer("Restored ground triangles", &mesh.triangles);
        self.lines = buffer("Restored ground lines", &mesh.lines);
        self.draws.clone_from(&mesh.parts);
        self.vertex_count = mesh.vertices.len();
        self.update_terrain_vertices(device, mesh)
    }

    /// Omit one draw in this uploaded variant, retaining every other part's
    /// ordinal for color, picking, shadow and reflection passes.
    pub fn suppress_part(&mut self, part: usize) {
        if let Some(range) = self.draws.get_mut(part) {
            range.end = range.start;
        }
    }

    /// Draw one part from a range that [`PreparedMesh::append_triangles`] gave.
    pub fn set_part_draw(&mut self, part: usize, range: Range<u32>) {
        if let Some(draw) = self.draws.get_mut(part) {
            *draw = range;
        }
    }

    /// Refresh a fixed lot grid while retaining its indices, material bindings
    /// and terrain paint textures. The updated bounds also feed scene picking.
    pub fn update_terrain_vertices(&mut self, device: &Device, mesh: &PreparedMesh) -> Result<()> {
        self.update_lot_vertices(device, mesh)
    }

    /// Replace positions and normals of a fixed-topology lot mesh while
    /// keeping its draw ranges, index buffers, light maps and textures.
    pub fn update_lot_vertices(&mut self, device: &Device, mesh: &PreparedMesh) -> Result<()> {
        ensure!(
            mesh.vertices.len() == self.vertex_count && mesh.parts == self.draws,
            "lot edit changed mesh topology"
        );
        self.replace_vertices(device, &mesh.vertices)?;
        self.center = mesh.center.into();
        self.radius = mesh.radius;
        Ok(())
    }

    /// Replaces the vertices of a mesh that keeps its triangles and nearly its bounds.
    pub fn replace_vertices(&mut self, device: &Device, vertices: &[Vertex]) -> Result<()> {
        ensure!(
            vertices.len() == self.vertex_count,
            "the mesh has another number of vertices"
        );
        self.vertex = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Edited lot vertices"),
            contents: bytemuck::cast_slice(vertices),
            usage: BufferUsages::VERTEX,
        });
        Ok(())
    }

    /// Sets room lighting on a stream already transformed into lot coordinates.
    /// Pass ambient RGB, direct RGB and the light direction, in that order.
    /// A missing light restores the shared outdoor transform.
    pub fn set_room_light(
        &mut self,
        device: &Device,
        queue: &Queue,
        light: Option<[[f32; 3]; 3]>,
    ) -> Result<()> {
        self.set_character_light(device, queue, light, [0; 2], None)
    }

    /// Update illumination and the optional pool clip plane together so
    /// exterior characters can have a waterline without room lighting. `lamps`
    /// are those of [`Instance::with_lamps`] and count only without a room light.
    pub fn set_character_light(
        &mut self,
        device: &Device,
        queue: &Queue,
        light: Option<[[f32; 3]; 3]>,
        lamps: [u32; 2],
        waterline: Option<f32>,
    ) -> Result<()> {
        if light.is_none() && waterline.is_none() && lamps[1] == 0 {
            self.room_instance = None;
            return Ok(());
        }
        let mut instance = Instance::IDENTITY.with_lamps(lamps);
        if let Some([ambient, direct, direction]) = light {
            ensure!(
                [ambient, direct, direction]
                    .iter()
                    .flatten()
                    .all(|x| x.is_finite()),
                "invalid room light"
            );
            instance = instance.with_object_light(ambient, direct, direction);
        }
        let mut transform = instance.transform;
        if let Some(y) = waterline {
            ensure!(y.is_finite(), "invalid pool plane");
            transform.waterline = y;
        }
        let bytes = bytemuck::bytes_of(&transform);
        if let Some((prev, buffer)) = &mut self.room_instance {
            if *prev != transform {
                queue.write_buffer(buffer, 0, bytes);
                *prev = transform;
            }
        } else {
            let buffer = device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Skinned mesh room light"),
                contents: bytes,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            });
            self.room_instance = Some((transform, buffer));
        }
        Ok(())
    }

    /// Mixes a character at `position` with the scene behind it. A solid one
    /// stays in the ordinary pass.
    pub fn set_opacity(&mut self, opacity: f32, position: [f32; 3]) {
        self.fade = (opacity < SOLID).then_some(opacity);
        self.place = position.into();
    }

    /// Draws the mesh the way the original draws Sims: without back faces, except
    /// on the `two_sided` parts, and with soft edges on the `hair` parts. Shadow
    /// maps keep both sides.
    pub fn set_sim(&mut self, hair: &[usize], two_sided: &[usize]) {
        let (hair, rest): (_, Vec<_>) = (0..self.draws.len()).partition(|part| hair.contains(part));
        let (two_sided, body) = rest.into_iter().partition(|part| two_sided.contains(part));
        self.sim = Some(SimParts {
            body,
            hair,
            two_sided,
        });
    }

    /// The parts of a Sim that the main color passes draw. Shadow maps keep
    /// those of a ghost too.
    fn sim_parts(&self) -> Option<&SimParts> {
        let ghost = self.ghost.as_ref().map(|ghost| &ghost.solid);
        let occult = self.occult.as_ref().map(|occult| &occult.plain);
        ghost.or(occult).or(self.sim.as_ref())
    }

    /// Puts other color maps on the same parts, as bound by
    /// [`PreviewRenderer::bind_character_colors`]. What was added to the mesh
    /// since its upload stays.
    pub fn set_character_colors(
        &mut self,
        materials: GpuMaterials,
        part_images: Vec<Option<usize>>,
    ) -> Result<()> {
        ensure!(
            part_images.len() == self.draws.len()
                && part_images
                    .iter()
                    .flatten()
                    .all(|&index| index < materials.bindings.len()),
            "mesh draw ranges do not match the material bindings"
        );
        self.materials = materials;
        self.part_images = part_images;
        Ok(())
    }

    fn has_solid_part(&self, part: usize) -> bool {
        !self.meteor_shadow
            && !self.particle_jets.iter().any(|jet| jet.ordinal == part)
            && (!self.is_baked_lot || self.part_images[part].is_some())
            && self
                .drop_shadows
                .binary_search_by_key(&part, |shadow| shadow.ordinal)
                .is_err()
            && !self.is_overlay(part)
            && self
                .mirrors
                .as_ref()
                .is_none_or(|mirrors| mirrors.ordinals.binary_search(&part).is_err())
    }

    fn is_overlay(&self, part: usize) -> bool {
        self.overlays.iter().any(|overlay| overlay.part == part)
    }

    /// Glass takes the pointer like a solid part, even where it is clear. A
    /// glow that is off is not there.
    fn catches_pointer(&self, part: usize) -> bool {
        let overlay = self.overlays.iter().find(|overlay| overlay.part == part);
        overlay.map_or_else(
            || self.has_solid_part(part),
            |overlay| !(matches!(overlay.blend, Blend::Glow { .. }) && overlay.blend.is_empty()),
        )
    }

    /// The overlays that change the scene.
    fn visible_overlays(&self) -> impl Iterator<Item = &Overlay> {
        self.overlays
            .iter()
            .filter(|overlay| !overlay.blend.is_empty())
    }

    /// Select the depth-only technique on this batch's copy of the model.
    pub fn mark_as_meteor_shadow(&mut self) {
        self.meteor_shadow = true;
        self.drop_shadows.clear();
        self.mirrors = None;
    }

    /// Marks a ground surface so its baked color can receive terrain fog.
    pub fn mark_as_terrain(&mut self) {
        self.is_terrain = true;
    }

    /// Marks installed distance-lot geometry for the baked atlas color pass.
    /// Only parts with a bound source atlas are drawn. These meshes do not cast shadows.
    pub fn mark_as_baked_lot(&mut self) {
        self.is_baked_lot = true;
    }

    fn casts_scene_shadows(&self) -> bool {
        self.casts_terrain_shadows()
            && !self
                .terrain_paint
                .as_ref()
                .is_some_and(|paint| paint.world_context)
    }

    fn casts_terrain_shadows(&self) -> bool {
        !self.is_baked_lot
            && self.sea_surface.is_none()
            && self.fade.is_none_or(|opacity| opacity > SHADOWLESS)
    }

    /// Shares the source ground's world textures and chunk LOD state without its local paint.
    /// The receiving mesh uses the source mesh's lot-local coordinate frame.
    /// Returns false if the source has no live world terrain.
    pub fn inherit_world_terrain(&mut self, source: &GpuMesh) -> bool {
        let Some(paint) = source
            .terrain_paint
            .as_ref()
            .and_then(terrain_paint::TerrainPaintGpu::world_only)
        else {
            return false;
        };
        self.terrain_paint = Some(paint);
        self.mark_as_terrain();
        true
    }

    /// Makes a mesh with its own world paint part of the land beyond the lots, like
    /// [`Self::inherit_world_terrain`] does with the paint of another mesh.
    /// Returns false if the mesh has no live world terrain.
    pub fn show_only_world_terrain(&mut self) -> bool {
        let paint = self.terrain_paint.as_ref();
        let Some(paint) = paint.and_then(terrain_paint::TerrainPaintGpu::world_only) else {
            return false;
        };
        self.terrain_paint = Some(paint);
        self.mark_as_terrain();
        true
    }

    /// Lights this street at night by the light maps of the ground of `source`, which
    /// it shares. The mesh uses the lot-local coordinate frame of the source mesh.
    /// Returns false if the source has no light maps.
    pub fn light_street_by(&mut self, source: &GpuMesh) -> bool {
        self.street_light = source
            .terrain_paint
            .as_ref()
            .filter(|paint| paint.light_maps)
            .and_then(terrain_paint::TerrainPaintGpu::world_only);
        self.street_light.is_some()
    }

    /// The live paint of this terrain, to be repainted away from the frames.
    pub fn terrain_paint(&self) -> Option<TerrainPaintGpu> {
        self.terrain_paint.clone()
    }

    /// Shows a repainted copy of this mesh's [`GpuMesh::terrain_paint`].
    pub fn replace_terrain_paint(&mut self, paint: TerrainPaintGpu) {
        self.terrain_paint = Some(paint);
    }

    /// Returns whether scene draws use a live terrain paint material on this mesh.
    pub fn has_terrain_paint(&self) -> bool {
        self.terrain_paint.is_some()
    }

    /// Returns the paint payload charged to this mesh, excluding inherited world terrain.
    pub fn terrain_paint_bytes(&self) -> usize {
        self.terrain_paint.as_ref().map_or(0, |paint| paint.bytes)
    }

    /// Returns whether scene draws also use the live world ground beneath local paint.
    pub fn has_world_terrain_paint(&self) -> bool {
        self.terrain_paint.as_ref().is_some_and(|paint| paint.world)
    }

    /// Returns whether authored distant-terrain lighting is resident for this mesh.
    pub fn has_world_terrain_light_maps(&self) -> bool {
        self.terrain_paint
            .as_ref()
            .is_some_and(|paint| paint.light_maps)
    }

    /// Returns whether this mesh stores authored normal maps for its distant terrain.
    pub fn has_world_terrain_normal_maps(&self) -> bool {
        self.terrain_paint
            .as_ref()
            .is_some_and(|paint| paint.normal_maps)
    }

    /// Selects which source chunks use their nearby color layers for subsequent draws.
    ///
    /// Bit order is the same as the nearby chunk list supplied to the upload.
    pub fn set_world_terrain_near_chunks(&self, queue: &Queue, near_chunks: u8) {
        self.set_world_terrain_near_detail(queue, near_chunks, 0.);
    }

    /// Selects nearby chunks and the texel size of their baked low-detail color.
    ///
    /// A positive `baked_texel_metres` blurs nearby color layers to at least that world
    /// footprint, as the low-detail mode bakes them into one texture per chunk.
    pub fn set_world_terrain_near_detail(
        &self,
        queue: &Queue,
        near_chunks: u8,
        baked_texel_metres: f32,
    ) {
        if let Some(lod) = self
            .terrain_paint
            .as_ref()
            .and_then(|paint| paint.lod.as_ref())
        {
            lod.set_near_chunks(queue, near_chunks, baked_texel_metres);
        }
    }

    /// Replaces one light map of the world terrain, counted in the order of its origins.
    pub fn update_world_light_map(
        &self,
        queue: &Queue,
        layer: u32,
        mips: &[PreparedTexture],
    ) -> Result<()> {
        let paint = self.terrain_paint.as_ref().context("no terrain paint")?;
        paint.update_light_map(queue, layer, mips)
    }

    /// Marks authored mirror parts using the Sharp color mode.
    pub fn set_mirror_parts(&mut self, parts: &[usize], cube: Option<Arc<GpuCube>>) -> Result<()> {
        self.set_mirror_parts_with_mode(parts, cube, MirrorMode::Sharp)
    }

    /// Marks authored mirror parts and attaches an optional shared reflection probe.
    ///
    /// The marked parts are omitted from solid color and shadow drawing when the probe
    /// is unavailable. A probe adds color drawing only. Triangle ordinals stay intact.
    pub fn set_mirror_parts_with_mode(
        &mut self,
        parts: &[usize],
        cube: Option<Arc<GpuCube>>,
        mode: MirrorMode,
    ) -> Result<()> {
        ensure!(
            parts.iter().all(|&part| part < self.draws.len()),
            "unknown mirror part"
        );
        let mut ordinals = parts.to_vec();
        ordinals.sort_unstable();
        ordinals.dedup();
        self.mirrors = (!ordinals.is_empty()).then_some(MirrorParts {
            ordinals,
            cube,
            mode,
        });
        Ok(())
    }

    /// Returns the world-space eye used to draw this mesh at the given viewport size.
    pub fn camera_eye(&self, camera: &OrbitCamera, [width, height]: [u32; 2]) -> [f32; 3] {
        camera
            .eye(width as f32 / height as f32, self.center, self.radius)
            .0
            .to_array()
    }
}

/// Color bindings shared by the detail levels of a model.
#[derive(Clone)]
pub struct GpuMaterials {
    bindings: Arc<[GpuImage]>,
    composed: Arc<[Arc<ComposedMaterial>]>,
    /// What covers the skin on the map of the same index, if it has skin.
    garments: Arc<[Option<BindGroup>]>,
    _terrain: Option<Arc<ComposedTexture>>,
}

/// One uploaded color image that can be shared across models or detail levels.
#[derive(Clone, Debug)]
pub struct GpuImage {
    binding: BindGroup,
    view: TextureView,
    /// The map that colors a roof, and the metres over which it repeats.
    noise: Option<(TextureView, f32)>,
    /// `diffuse_use` of the shader.
    diffuse_use: [f32; 4],
}

impl GpuImage {
    /// The number of levels it was uploaded with, the base included.
    pub fn level_count(&self) -> u32 {
        self.view.texture().mip_level_count()
    }
}

/// Role of the second sampler when resolving a live object material.
#[derive(Clone, Copy, Debug)]
pub enum SceneSurface<'a> {
    /// Optional dirt overlay.
    Object,
    /// An object whose material has a factor for the image and holes where the
    /// alpha of the image is below the cutoff. Optional dirt overlay.
    Material {
        color: [f32; 3],
        cutoff: f32,
        /// What an object outdoors reflects, and the map of its share.
        shine: Option<(&'a GpuImage, Shine)>,
    },
    /// Emissive movie frame.
    Screen,
    /// Color or ice noise and an optional authored bump map.
    Sculpture { ice: bool, parameters: [f32; 4] },
}

/// One uploaded static reflection probe, shared across meshes and detail levels.
pub struct GpuCube(BindGroup, TextureView);

/// Reusable instance transform buffer with optional billboard attributes.
pub struct InstanceBuffer {
    buffer: Buffer,
    billboards: Option<Buffer>,
    /// The light maps of the world that light the billboards at night.
    lamp_map: Option<LampMap>,
    capacity: usize,
}

/// The light maps of a distant atlas, for the billboards on all its chunks.
#[derive(Clone)]
pub struct LampMap {
    binding: BindGroup,
    tiles: LampTiles,
}

impl LampMap {
    /// Returns the chunks for [`Instance::with_lamp_tile`].
    pub fn tiles(&self) -> &LampTiles {
        &self.tiles
    }
}

impl InstanceBuffer {
    /// Sets the light maps that [`Instance::with_lamp_tile`] points into.
    pub fn set_lamp_map(&mut self, map: Option<LampMap>) {
        self.lamp_map = map;
    }

    /// Returns the light maps of [`Self::set_lamp_map`].
    pub fn lamp_map(&self) -> Option<&LampMap> {
        self.lamp_map.as_ref()
    }

    /// Chooses the program of billboards that reads the light maps, if there are any.
    fn lit_billboards<'a>(
        &self,
        pass: &mut RenderPass<'_>,
        plain: &'a RenderPipeline,
        lit: Option<&'a RenderPipeline>,
    ) -> &'a RenderPipeline {
        match (&self.billboards, &self.lamp_map, lit) {
            (Some(_), Some(map), Some(lit)) => {
                pass.set_bind_group(3, &map.binding, &[]);
                lit
            }
            _ => plain,
        }
    }

    /// Allocates only instance transforms for the given capacity.
    pub fn new(device: &Device, capacity: usize) -> Result<Self> {
        let size = Self::allocation_bytes(capacity, false)?;
        let buffer = Self::allocate(device, "Lot instance transforms", size)?;
        Ok(Self {
            buffer,
            billboards: None,
            lamp_map: None,
            capacity,
        })
    }

    /// Allocates transforms and authored atlas frame selections for the given capacity.
    pub fn new_with_billboards(device: &Device, capacity: usize) -> Result<Self> {
        let mut buffer = Self::new(device, capacity)?;
        buffer.enable_billboards(device)?;
        Ok(buffer)
    }

    /// Returns the checked GPU buffer reservation for the specified capacity.
    pub fn allocation_bytes(capacity: usize, billboards: bool) -> Result<u64> {
        let count = u64::try_from(capacity.max(1))?;
        let billboard_stride = if billboards {
            std::mem::size_of::<BillboardInstance>()
        } else {
            0
        };
        let stride = std::mem::size_of::<InstanceTransform>() + billboard_stride;
        count
            .checked_mul(stride as u64)
            .context("instance buffer size overflow")
    }

    /// Allocates billboard attributes on demand without replacing the transform buffer.
    pub fn enable_billboards(&mut self, device: &Device) -> Result<()> {
        if self.billboards.is_none() {
            let size = Self::allocation_bytes(self.capacity, true)? - self.buffer.size();
            self.billboards = Some(Self::allocate(
                device,
                "Lot instance billboard frames",
                size,
            )?);
        }
        Ok(())
    }

    fn allocate(device: &Device, label: &str, size: u64) -> Result<Buffer> {
        ensure!(
            size <= device.limits().max_buffer_size,
            "instance buffer exceeds the GPU limit"
        );
        Ok(device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }))
    }

    /// Returns whether this buffer includes inputs for atlas frame selection.
    pub fn supports_billboards(&self) -> bool {
        self.billboards.is_some()
    }

    /// Releases optional atlas data while retaining the transform stream.
    pub fn disable_billboards(&mut self) {
        self.billboards = None;
    }

    /// Returns the number of bytes reserved by both instance buffers.
    pub fn bytes(&self) -> u64 {
        self.buffer.size() + self.billboards.as_ref().map_or(0, Buffer::size)
    }

    fn bind_billboards(&self, pass: &mut RenderPass<'_>, pipeline: &RenderPipeline) {
        if let Some(buffer) = &self.billboards {
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(2, buffer.slice(..));
        }
    }

    fn write(
        &self,
        queue: &Queue,
        transforms: &[Instance],
        batches: &[InstanceBatch<'_>],
    ) -> Result<()> {
        ensure!(
            transforms.len() <= self.capacity,
            "instance capacity exceeded"
        );
        ensure!(
            batches
                .iter()
                .all(|batch| batch.instances.start < batch.instances.end
                    && batch.instances.end as usize <= transforms.len()),
            "invalid instance batch range"
        );
        write_instance_stream(queue, &self.buffer, transforms, |instance| {
            &instance.transform
        })?;
        let stride = std::mem::size_of::<InstanceTransform>() as u64;
        let fading = |batch: &&InstanceBatch<'_>| {
            batch.opacity > 0.
                && batch.opacity < 1.
                && batch.mesh.visible_overlays().next().is_some()
        };
        for batch in batches.iter().filter(fading) {
            let range = batch.instances.start as usize..batch.instances.end as usize;
            let mut faded: Vec<_> = transforms[range].iter().map(|i| i.transform).collect();
            for transform in &mut faded {
                transform.opacity = batch.opacity;
            }
            let start = u64::from(batch.instances.start) * stride;
            queue.write_buffer(&self.buffer, start, bytemuck::cast_slice(&faded));
        }
        if let Some(buffer) = &self.billboards {
            write_instance_stream(queue, buffer, transforms, |instance| &instance.billboard)?;
        }
        Ok(())
    }
}

fn write_instance_stream<T: bytemuck::Pod>(
    queue: &Queue,
    buffer: &Buffer,
    transforms: &[Instance],
    field: impl Fn(&Instance) -> &T,
) -> Result<()> {
    let stride = std::mem::size_of::<T>();
    let Some(size) = BufferSize::new(transforms.len() as u64 * stride as u64) else {
        return Ok(());
    };
    let mut staging = queue
        .write_buffer_with(buffer, 0, size)
        .context("cannot stage instance data")?;
    for (index, instance) in transforms.iter().enumerate() {
        let start = index * stride;
        staging
            .slice(start..start + stride)
            .copy_from_slice(bytemuck::bytes_of(field(instance)));
    }
    Ok(())
}

/// One mesh and a contiguous range of its transforms in the frame.
pub struct InstanceBatch<'a> {
    pub mesh: &'a GpuMesh,
    pub instances: std::ops::Range<u32>,
    /// One for a solid batch. The scene pass blends a batch below one over the
    /// solid geometry. At zero it only casts a shadow.
    pub opacity: f32,
}

enum InstanceDraw {
    Batched(Range<u32>),
    Individual(Range<u32>),
}

impl InstanceDraw {
    fn encode(&self, pass: &mut RenderPass<'_>, indices: &Range<u32>) {
        match self {
            Self::Batched(instances) => pass.draw_indexed(indices.clone(), 0, instances.clone()),
            Self::Individual(instances) => {
                for instance in instances.clone() {
                    pass.draw_indexed(indices.clone(), 0, instance..instance + 1);
                }
            }
        }
    }
}

/// Color and depth attachments for the model viewport.
#[derive(Clone)]
pub struct RenderTarget {
    pub color: TextureView,
    depth: TextureView,
    pub size: [u32; 2],
}

impl RenderTarget {
    /// Allocates the viewport's color and depth at the given physical size.
    pub fn new(device: &Device, size: [u32; 2]) -> Self {
        let color = image(
            device,
            size,
            COLOR,
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
        );
        let depth = image(device, size, DEPTH, TextureUsages::RENDER_ATTACHMENT);
        Self {
            color: color.create_view(&TextureViewDescriptor::default()),
            depth: depth.create_view(&TextureViewDescriptor::default()),
            size,
        }
    }
}

/// Preview pipelines sharing geometry, camera and texture bindings.
pub struct PreviewRenderer {
    portrait: std::sync::OnceLock<portrait::Pipeline>,
    jet_layout: BindGroupLayout,
    jet_instances: std::sync::Mutex<Option<Buffer>>,
    filled: RenderPipeline,
    filled_billboards: RenderPipeline,
    surfaces: SurfacePipelines,
    wire: RenderPipeline,
    debug_lines: std::sync::OnceLock<RenderPipeline>,
    mirrors: MirrorPipeline,
    matrix: Buffer,
    view: BindGroup,
    view_layout: BindGroupLayout,
    material_layout: BindGroupLayout,
    terrain_paint_layout: BindGroupLayout,
    garment_layout: BindGroupLayout,
    sea_layout: BindGroupLayout,
    pool_layout: BindGroupLayout,
    rain_rings: rain_rings::RainRings,
    world_only_parameters: terrain_paint::WorldOnlyParameters,
    far_tile_parameters: Buffer,
    sampler: Sampler,
    bloom_sampler: Sampler,
    no_bloom: Buffer,
    overlay_params: Buffer,
    neutral: BindGroup,
    neutral_view: TextureView,
    /// Diffuse map of an unlit material without one.
    white_view: TextureView,
    identity: Buffer,
    /// Fills the texel of a part that has a colour instead of an image.
    queue: Queue,
}

/// What the scene pass draws with programs of the preview.
struct SurfacePipelines {
    sharp: RenderPipeline,
    exterior: RenderPipeline,
    sharp_rgb: RenderPipeline,
    exterior_rgb: RenderPipeline,
    drop_shadow: RenderPipeline,
}

struct MirrorPipeline {
    camera_layout: BindGroupLayout,
    cube_layout: BindGroupLayout,
    sampler: Sampler,
    camera_buffer: Buffer,
    camera: BindGroup,
}

enum Draw<'a> {
    Wire(&'a GpuMesh),
    Solid(&'a GpuMesh, Option<&'a [usize]>),
    Portrait(&'a [(&'a GpuMesh, Option<&'a Skinning>)]),
    Instances(&'a InstanceBuffer, &'a [InstanceBatch<'a>]),
}

impl PreviewRenderer {
    /// Creates the lit triangle pipeline and portable line-list pipeline.
    pub fn new(device: &Device, queue: &Queue) -> Self {
        let matrix = device.create_buffer(&BufferDescriptor {
            label: Some("Preview camera"),
            size: 64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Preview view layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(64),
                },
                count: None,
            }],
        });
        let view = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Preview view"),
            layout: &view_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: matrix.as_entire_binding(),
            }],
        });
        let material_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Preview material layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 4,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(80),
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 5,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 6,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 12,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Preview diffuse sampler"),
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            ..Default::default()
        });
        let bloom_sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Preview authored bloom sampler"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let no_bloom = material_uniform(device, 0., [1.; 3], None, [0.; 4]);
        let neutral_view = plain_view(device, queue, [185, 193, 204]);
        let neutral = material_binding(
            device,
            &material_layout,
            (&sampler, &bloom_sampler),
            (&neutral_view, &neutral_view),
            &no_bloom,
        );
        let white_view = plain_view(device, queue, [255; 3]);
        let shader = preview_shader(device);
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Preview pipeline layout"),
            bind_group_layouts: &[Some(&view_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        let single = &SampledDevice::single(device);
        let filled = pipeline(
            single,
            &layout,
            &shader,
            PrimitiveTopology::TriangleList,
            "surface",
            false,
            ColorWrites::ALL,
        );
        let filled_billboards = pipeline(
            single,
            &layout,
            &shader,
            PrimitiveTopology::TriangleList,
            "surface",
            true,
            ColorWrites::ALL,
        );
        let wire = pipeline(
            single,
            &layout,
            &shader,
            PrimitiveTopology::LineList,
            "wire",
            false,
            ColorWrites::ALL,
        );
        let identity = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Preview identity transform"),
            contents: bytemuck::bytes_of(&Instance::IDENTITY.transform),
            usage: BufferUsages::VERTEX,
        });
        let mirrors = MirrorPipeline::new(device);
        let surfaces =
            SurfacePipelines::new(single, &mirrors, (&view_layout, &material_layout), &shader);
        Self {
            jet_layout: particle_jet::layout(device),
            jet_instances: std::sync::Mutex::new(None),
            filled,
            filled_billboards,
            surfaces,
            wire,
            debug_lines: Default::default(),
            mirrors,
            matrix,
            view,
            view_layout,
            material_layout,
            terrain_paint_layout: terrain_paint::layout(device),
            garment_layout: scene::garment_layout(device),
            sea_layout: sea::layout(device),
            pool_layout: scene::pool_layout(device),
            rain_rings: rain_rings::RainRings::new(device, queue),
            world_only_parameters: terrain_paint::WorldOnlyParameters::new(device),
            far_tile_parameters: device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Direct far terrain tile mode"),
                contents: bytemuck::bytes_of(&[0.0f32, 0., 0., 1.]),
                usage: BufferUsages::UNIFORM,
            }),
            sampler,
            bloom_sampler,
            no_bloom,
            // The auxiliary slot uses a positive UV scale for lightmaps.
            // A negative scale selects a same-UV object overlay.
            overlay_params: device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Object diffuse overlay parameters"),
                contents: bytemuck::bytes_of(&[
                    [0.0f32, 1., 1., 1.],
                    [0., 0., 0., -1.],
                    [0.; 4],
                    [0.; 4],
                    [0.; 4],
                ]),
                usage: BufferUsages::UNIFORM,
            }),
            neutral,
            neutral_view,
            white_view,
            portrait: Default::default(),
            identity,
            queue: queue.clone(),
        }
    }

    /// Uploads every authored face and mip of a static RGB reflection probe.
    pub fn upload_cube(
        &self,
        device: &Device,
        queue: &Queue,
        cube: &PreparedCube,
    ) -> Result<Arc<GpuCube>> {
        self.mirrors.upload(device, queue, cube)
    }

    /// Uploads the images shared by all LODs.
    pub fn upload_images(
        &self,
        device: &Device,
        queue: &Queue,
        images: &[PreparedTexture],
    ) -> GpuMaterials {
        GpuMaterials {
            bindings: images
                .iter()
                .map(|image| self.upload_image(device, queue, image))
                .collect(),
            composed: Arc::from([]),
            garments: Arc::from([]),
            _terrain: None,
        }
    }

    /// Uploads one sRGB image through the common BC or RGBA path.
    pub fn upload_image(&self, device: &Device, queue: &Queue, data: &PreparedTexture) -> GpuImage {
        self.bind_material_texture(device, &upload(device, queue, data, true))
    }

    /// [`Self::upload_image`] with the [`PreparedTexture::srgb_mip_chain`] made
    /// before, on another thread: it takes most of the time of an upload.
    pub fn upload_image_levels(
        &self,
        device: &Device,
        queue: &Queue,
        data: &PreparedTexture,
        levels: &[([u32; 2], Vec<u8>)],
    ) -> GpuImage {
        self.bind_material_texture(device, &upload_levels(device, queue, data, true, levels))
    }

    /// Uploads a baked-lot atlas for sampling its stored color values directly.
    pub fn upload_baked_lot_image(
        &self,
        device: &Device,
        queue: &Queue,
        data: &PreparedTexture,
    ) -> GpuImage {
        self.bind_material_texture(device, &upload(device, queue, data, false))
    }

    /// Creates indexed material slots from already uploaded color images.
    pub fn bind_images<'a>(&self, images: impl IntoIterator<Item = &'a GpuImage>) -> GpuMaterials {
        GpuMaterials {
            bindings: images.into_iter().cloned().collect(),
            composed: Arc::from([]),
            garments: Arc::from([]),
            _terrain: None,
        }
    }

    /// Bind the selected diffuse image and optional DirtOverlay without copying pixels.
    pub fn bind_object_images<'a>(
        &self,
        device: &Device,
        slots: impl IntoIterator<Item = (&'a GpuImage, Option<&'a GpuImage>)>,
    ) -> GpuMaterials {
        self.bind_scene_images(
            device,
            slots
                .into_iter()
                .map(|(base, overlay)| (base, overlay, SceneSurface::Object)),
        )
    }

    /// Bind video frames and sculpture materials to their existing draw
    /// slots, sharing the uploaded image with all other object variants.
    pub fn bind_scene_images<'a>(
        &self,
        device: &Device,
        slots: impl IntoIterator<Item = (&'a GpuImage, Option<&'a GpuImage>, SceneSurface<'a>)>,
    ) -> GpuMaterials {
        let bindings = slots
            .into_iter()
            .map(|(base, overlay, style)| {
                let params = match style {
                    SceneSurface::Object if overlay.is_none() => return base.clone(),
                    SceneSurface::Object => None,
                    SceneSurface::Material { .. } => {
                        let layer = if overlay.is_some() { -1. } else { 0. };
                        Some([[0., 1., 1., 1.], [0., 0., 0., layer]])
                    }
                    SceneSurface::Screen => Some([[0.0f32; 4], [0., 0., 3., 0.]]),
                    SceneSurface::Sculpture {
                        parameters: [x, y, z, a],
                        ice,
                    } => {
                        let mode = if ice { 5. } else { 4. };
                        let has_normal = if overlay.is_some() { 1. } else { 0. };
                        Some([[0., x, y, z], [a, 0., mode, has_normal]])
                    }
                };
                let diffuse_use = match style {
                    SceneSurface::Material {
                        color: [r, g, b],
                        cutoff,
                        ..
                    } => [r, g, b, 1. + cutoff],
                    _ => [0.; 4],
                };
                let shine = match style {
                    SceneSurface::Material { shine, .. } => shine,
                    _ => None,
                };
                let [gloss, gloss_probe] = shine.map_or([[0.; 4]; 2], |(_, shine)| {
                    let [r, g, b] = shine.color;
                    let probe = [shine.offset, shine.level, 0., 0.];
                    [[r, g, b, 1. + shine.power], probe]
                });
                let uniform = params.map(|[first, second]| {
                    let values = [first, second, diffuse_use, gloss, gloss_probe];
                    device.create_buffer_init(&util::BufferInitDescriptor {
                        label: Some("Live scene material"),
                        contents: bytemuck::bytes_of(&values),
                        usage: BufferUsages::UNIFORM,
                    })
                });
                let aux = match (style, overlay) {
                    (SceneSurface::Sculpture { .. }, Some(normal)) => {
                        let tex = normal.view.texture();
                        tex.create_view(&TextureViewDescriptor {
                            label: Some("Sculpture normal data"),
                            format: Some(tex.format().remove_srgb_suffix()),
                            ..Default::default()
                        })
                    }
                    (_, Some(layer)) => layer.view.clone(),
                    (_, None) => self.neutral_view.clone(),
                };
                GpuImage {
                    view: base.view.clone(),
                    noise: None,
                    diffuse_use,
                    binding: noise_binding(
                        device,
                        &self.material_layout,
                        (&self.sampler, &self.bloom_sampler),
                        (&base.view, &aux, shine.map_or(&aux, |(map, _)| &map.view)),
                        uniform.as_ref().unwrap_or(&self.overlay_params),
                    ),
                }
            })
            .collect();
        GpuMaterials {
            bindings,
            composed: Arc::from([]),
            garments: Arc::from([]),
            _terrain: None,
        }
    }

    /// Binds composed color maps by part and variant. Unfilled draws use the neutral material.
    ///
    /// The returned bindings hold the composed textures and their budget reservations.
    pub fn bind_character_colors(
        &self,
        device: &Device,
        materials: &[Arc<ComposedMaterial>],
        slots: &[MaterialSlot],
    ) -> Result<(GpuMaterials, Vec<Option<usize>>)> {
        let mut indices = BTreeMap::new();
        let mut bindings = Vec::new();
        let mut retained = Vec::new();
        let mut garments = Vec::new();
        for material in materials.iter().filter(|m| m.slot().map == Map::Color) {
            ensure!(
                indices.insert(material.slot(), bindings.len()).is_none(),
                "two composed maps target the same color slot"
            );
            bindings.push(self.bind_material_texture(device, material.texture()));
            retained.push(material.clone());
            garments.push(material.garment().map(|garment| {
                let view = garment.create_view(&Default::default());
                device.create_bind_group(&BindGroupDescriptor {
                    label: Some("Garment over skin"),
                    layout: &self.garment_layout,
                    entries: &[BindGroupEntry {
                        binding: 0,
                        resource: BindingResource::TextureView(&view),
                    }],
                })
            }));
        }
        let part_images = slots
            .iter()
            .map(|slot| indices.get(slot).copied())
            .collect();
        Ok((
            GpuMaterials {
                bindings: bindings.into(),
                composed: retained.into(),
                garments: garments.into(),
                _terrain: None,
            },
            part_images,
        ))
    }

    /// Binds the composed terrain color at index zero and retains its GPU allocation.
    pub fn bind_terrain_color(&self, device: &Device, color: ComposedTexture) -> GpuMaterials {
        GpuMaterials {
            bindings: Arc::from([self.bind_material_texture(device, color.texture())]),
            composed: Arc::from([]),
            garments: Arc::from([]),
            _terrain: Some(Arc::new(color)),
        }
    }

    fn bind_material_texture(&self, device: &Device, texture: &Texture) -> GpuImage {
        let view = texture.create_view(&TextureViewDescriptor::default());
        let binding = material_binding(
            device,
            &self.material_layout,
            (&self.sampler, &self.bloom_sampler),
            (&view, &self.neutral_view),
            &self.no_bloom,
        );
        GpuImage {
            binding,
            view,
            noise: None,
            diffuse_use: [0.; 4],
        }
    }

    /// Multiplies `image` by `noise`, which lies on the lot from above and repeats
    /// every `metres`. For surfaces lit by [`PartLighting::Exterior`] and for a
    /// [`LightmapUse::Roof`].
    pub fn color_by_noise(
        &self,
        device: &Device,
        image: &GpuImage,
        noise: &GpuImage,
        metres: f32,
    ) -> GpuImage {
        let params = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Roof noise material"),
            contents: bytemuck::bytes_of(&[
                [0.0f32, 1., 1., 1.],
                [0., 0., -metres, 0.],
                [0.; 4],
                [0.; 4],
                [0.; 4],
            ]),
            usage: BufferUsages::UNIFORM,
        });
        GpuImage {
            binding: noise_binding(
                device,
                &self.material_layout,
                (&self.sampler, &self.bloom_sampler),
                (&image.view, &self.neutral_view, &noise.view),
                &params,
            ),
            view: image.view.clone(),
            noise: Some((noise.view.clone(), metres)),
            diffuse_use: [0.; 4],
        }
    }

    /// Attaches installed AO images by baked-lot draw ordinal, reusing the uploaded albedo.
    /// An absent AO image leaves the part unoccluded.
    pub fn set_baked_lot_ao(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        images: &[Option<&GpuImage>],
    ) -> Result<()> {
        ensure!(
            mesh.is_baked_lot && images.len() == mesh.draws.len(),
            "baked-lot AO images do not match a marked mesh"
        );
        mesh.baked_lot_parts = images
            .iter()
            .zip(&mesh.part_images)
            .map(|(&ao, &albedo)| {
                let (ao, albedo) = ao.zip(albedo)?;
                Some(material_binding(
                    device,
                    &self.material_layout,
                    (&self.sampler, &self.bloom_sampler),
                    (&mesh.materials.bindings[albedo].view, &ao.view),
                    &self.no_bloom,
                ))
            })
            .collect();
        Ok(())
    }

    /// Assigns authored bloom factors by mesh draw ordinal for the main bloom-enabled scene.
    /// Parts with no diffuse image keep the default zero contribution.
    pub fn set_mesh_bloom_factors(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        factors: &[Option<f32>],
    ) -> Result<()> {
        ensure!(
            factors.len() == mesh.draws.len()
                && factors
                    .iter()
                    .flatten()
                    .all(|factor| factor.is_finite() && *factor >= 0.),
            "invalid mesh bloom factors"
        );
        mesh.bloom_parts = factors
            .iter()
            .zip(&mesh.part_images)
            .map(|(&factor, &image)| {
                let (factor, image) = factor.filter(|&factor| factor > 0.).zip(image)?;
                let params = material_uniform(device, factor, [1.; 3], None, [0.; 4]);
                Some(material_binding(
                    device,
                    &self.material_layout,
                    (&self.sampler, &self.bloom_sampler),
                    (&mesh.materials.bindings[image].view, &self.neutral_view),
                    &params,
                ))
            })
            .collect();
        Ok(())
    }

    /// Selects the lighting model of each draw ordinal of a lot structure mesh.
    ///
    /// The scene pass keeps the probe-free model for [`PartLighting::Interior`] surfaces,
    /// so open interiors are not lit by the exterior diffuse probe, and lights
    /// [`PartLighting::WallTop`] surfaces from above without shadows. Parts with no
    /// diffuse image keep the default material.
    pub fn set_mesh_part_lighting(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        lighting: &[PartLighting],
    ) -> Result<()> {
        ensure!(
            lighting.len() == mesh.draws.len(),
            "part lighting does not match the mesh draws"
        );
        let mut params: BTreeMap<PartLighting, Buffer> = BTreeMap::new();
        mesh.lighting_parts = lighting
            .iter()
            .zip(&mesh.part_images)
            .map(|(&lighting, &image)| {
                let flag = lighting.flag()?;
                let image = image?;
                let params = params
                    .entry(lighting)
                    .or_insert_with(|| part_lighting_uniform(device, flag));
                Some(material_binding(
                    device,
                    &self.material_layout,
                    (&self.sampler, &self.bloom_sampler),
                    (&mesh.materials.bindings[image].view, &self.neutral_view),
                    params,
                ))
            })
            .collect();
        Ok(())
    }

    /// Uploads one linear RGBA8 light map; the alpha channel weights the room ambient color.
    pub fn upload_lightmap(
        &self,
        device: &Device,
        queue: &Queue,
        size: [u32; 2],
        texels: &[[u8; 4]],
    ) -> Result<GpuImage> {
        ensure!(
            size[0] > 0 && size[1] > 0 && texels.len() == size[0] as usize * size[1] as usize,
            "light map size does not match its texels"
        );
        let data = PreparedTexture {
            size,
            row_pitch: size[0] * 4,
            layout: PixelLayout::Rgba8,
            data: texels.as_flattened().to_vec(),
        };
        Ok(self.bind_material_texture(device, &upload(device, queue, &data, false)))
    }

    /// Lights room floors and walls from light maps in the main scene pass.
    ///
    /// `uvs` holds the stored second UV set of every vertex. Parts without an entry or
    /// without a diffuse image keep the regular interior material.
    pub fn set_mesh_interior_lightmaps(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        uvs: &[[f32; 2]],
        lightmaps: &[&GpuImage],
        parts: &[Option<InteriorLightmapPart>],
    ) -> Result<()> {
        ensure!(
            uvs.len() == mesh.vertex_count
                && uvs.as_flattened().iter().all(|value| value.is_finite()),
            "invalid light-map coordinates"
        );
        ensure!(
            parts.len() == mesh.draws.len()
                && parts.iter().flatten().all(|part| {
                    part.lightmap < lightmaps.len()
                        && part.uv_scale.is_finite()
                        && part.ambient.iter().all(|value| value.is_finite())
                }),
            "invalid interior light-map parts"
        );
        let mut effects = Vec::new();
        // Most walls and floors of a room share a finish and with it the binding.
        let mut made = BTreeMap::new();
        let parts: Vec<_> = parts
            .iter()
            .zip(&mesh.part_images)
            .map(|(&part, &image)| {
                let (part, image) = part.zip(image)?;
                let [r, g, b] = part.ambient;
                let look = [r, g, b, part.uv_scale].map(f32::to_bits);
                let key = (image, part.lightmap, part.room, part.shows, look);
                if let Some(binding) = made.get(&key) {
                    return Some(BindGroup::clone(binding));
                }
                let GpuImage { view, noise, .. } = &mesh.materials.bindings[image];
                let noise = noise.as_ref().filter(|_| part.shows == LightmapUse::Roof);
                let (noise, metres) =
                    noise.map_or((&self.neutral_view, 0.), |(view, metres)| (view, *metres));
                let params = device.create_buffer_init(&util::BufferInitDescriptor {
                    label: Some("Preview interior light-map material"),
                    contents: bytemuck::bytes_of(&[
                        [0.0f32, r, g, b],
                        [0., metres, part.shows.flag(), part.uv_scale],
                        [0.; 4],
                        [0.; 4],
                        [0.; 4],
                    ]),
                    usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                });
                let binding = noise_binding(
                    device,
                    &self.material_layout,
                    (&self.sampler, &self.bloom_sampler),
                    (view, &lightmaps[part.lightmap].view, noise),
                    &params,
                );
                if let Some(room) = part.room {
                    effects.push((room, params, [0.; 2]));
                }
                made.insert(key, binding.clone());
                Some(binding)
            })
            .collect();
        if parts.iter().all(Option::is_none) {
            mesh.interior_lightmaps = None;
            return Ok(());
        }
        let uvs = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Preview light-map coordinates"),
            contents: bytemuck::cast_slice(uvs),
            usage: BufferUsages::VERTEX,
        });
        mesh.interior_lightmaps = Some(InteriorLightmapMesh {
            uvs,
            parts,
            effects,
        });
        Ok(())
    }

    /// Lights parts of a model by a baked map alone. `uvs` holds the second UV
    /// set of every vertex, and `lightmaps` holds linear values.
    pub fn set_mesh_baked_light(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        uvs: &[[f32; 2]],
        lightmaps: &[&GpuImage],
        parts: &[Option<BakedLightPart>],
    ) -> Result<()> {
        ensure!(
            uvs.len() == mesh.vertex_count
                && parts.len() == mesh.draws.len()
                && parts.iter().flatten().all(|part| {
                    part.lightmap < lightmaps.len()
                        && part.strength.iter().all(|value| value.is_finite())
                }),
            "invalid baked light"
        );
        let parts = parts
            .iter()
            .zip(&mesh.part_images)
            .map(|(&part, &image)| {
                let (part, image) = part.zip(image)?;
                let [r, g, b] = part.strength;
                // The zero in the third word tells it from the maps of a lot.
                let params = device.create_buffer_init(&util::BufferInitDescriptor {
                    label: Some("Baked light material"),
                    contents: bytemuck::bytes_of(&[
                        [0.0f32, r, g, b],
                        [0., 0., 0., 1.],
                        [0.; 4],
                        [0.; 4],
                        [0.; 4],
                    ]),
                    usage: BufferUsages::UNIFORM,
                });
                Some(material_binding(
                    device,
                    &self.material_layout,
                    (&self.sampler, &self.bloom_sampler),
                    (
                        &mesh.materials.bindings[image].view,
                        &lightmaps[part.lightmap].view,
                    ),
                    &params,
                ))
            })
            .collect();
        mesh.interior_lightmaps = Some(InteriorLightmapMesh {
            uvs: device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Baked light coordinates"),
                contents: bytemuck::cast_slice(uvs),
                usage: BufferUsages::VERTEX,
            }),
            parts,
            effects: Vec::new(),
        });
        Ok(())
    }

    /// Lights parts outdoors by maps as well, as the lit windows of a building. `uvs`
    /// holds the texture coordinates of every vertex, and `maps` holds linear values.
    pub fn set_mesh_emission(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        uvs: &[[f32; 2]],
        maps: &[&GpuImage],
        parts: &[Option<EmissionPart>],
    ) -> Result<()> {
        ensure!(
            uvs.len() == mesh.vertex_count
                && parts.len() == mesh.draws.len()
                && parts.iter().flatten().all(|part| {
                    part.map < maps.len() && part.light.is_finite() && part.bloom.is_finite()
                }),
            "invalid mesh emission"
        );
        let parts = parts
            .iter()
            .zip(&mesh.part_images)
            .map(|(&part, &image)| {
                let (part, image) = part.zip(image)?;
                let factors = [part.light, part.bloom, 0.];
                let diffuse_use = mesh.materials.bindings[image].diffuse_use;
                let params = material_uniform(device, 0., factors, None, diffuse_use);
                Some(material_binding(
                    device,
                    &self.material_layout,
                    (&self.sampler, &self.bloom_sampler),
                    (&mesh.materials.bindings[image].view, &maps[part.map].view),
                    &params,
                ))
            })
            .collect();
        mesh.emission = Some(EmissionMesh {
            uvs: device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Emission coordinates"),
                contents: bytemuck::cast_slice(uvs),
                usage: BufferUsages::VERTEX,
            }),
            parts,
        });
        Ok(())
    }

    /// Mixes parts with the solid scene as their materials say, instead of
    /// drawing them like the rest of the mesh.
    pub fn set_mesh_blends(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        parts: &[(usize, Blend)],
    ) -> Result<()> {
        ensure!(
            parts.iter().all(|(part, _)| *part < mesh.draws.len()),
            "invalid blended part"
        );
        mesh.overlays = parts
            .iter()
            .map(|&(part, blend)| {
                let factors = match blend {
                    Blend::Alpha | Blend::Pane => None,
                    Blend::Glass { diffuse } => Some([diffuse, [0.; 4], [0.; 4], [0.; 4], [0.; 4]]),
                    Blend::Glow {
                        diffuse,
                        contour,
                        fade,
                    } => Some([diffuse, [contour, fade, 0., 0.], [0.; 4], [0.; 4], [0.; 4]]),
                };
                let binding = factors.map(|factors| {
                    let params = device.create_buffer_init(&util::BufferInitDescriptor {
                        label: Some("Blended material"),
                        contents: bytemuck::bytes_of(&factors),
                        usage: BufferUsages::UNIFORM,
                    });
                    let view = mesh.part_images[part].map_or(&self.white_view, |index| {
                        &mesh.materials.bindings[index].view
                    });
                    material_binding(
                        device,
                        &self.material_layout,
                        (&self.sampler, &self.bloom_sampler),
                        (view, &self.neutral_view),
                        &params,
                    )
                });
                Overlay {
                    part,
                    blend,
                    binding,
                }
            })
            .collect();
        Ok(())
    }

    fn draw_overlays(
        &self,
        pass: &mut RenderPass<'_>,
        mesh: &GpuMesh,
        instances: &Range<u32>,
        pipelines: &OverlayPipelines,
    ) {
        pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
        for overlay in mesh.visible_overlays() {
            let part = overlay.part;
            pass.set_pipeline(match overlay.blend {
                Blend::Alpha => &pipelines.alpha,
                Blend::Glass { .. } => &pipelines.glass,
                Blend::Pane => &pipelines.pane,
                Blend::Glow { .. } => &pipelines.glow,
            });
            let binding = overlay
                .binding
                .as_ref()
                .unwrap_or_else(|| self.solid_binding(mesh, part, false));
            pass.set_bind_group(1, binding, &[]);
            InstanceDraw::Batched(instances.clone()).encode(pass, &mesh.draws[part]);
        }
    }

    /// Glass throws a shadow like any solid part, a glow throws none.
    fn draw_overlay_shadows(
        &self,
        pass: &mut RenderPass<'_>,
        mesh: &GpuMesh,
        instances: &InstanceDraw,
    ) {
        pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
        for overlay in &mesh.overlays {
            if !matches!(overlay.blend, Blend::Glow { .. }) {
                let part = overlay.part;
                pass.set_bind_group(1, self.solid_binding(mesh, part, false), &[]);
                instances.encode(pass, &mesh.draws[part]);
            }
        }
    }

    /// Update only the two per-room material channels that changed. The
    /// atlas, draw ranges and all the ordinary light values stay resident.
    pub fn set_mesh_room_effects(
        &self,
        queue: &Queue,
        mesh: &mut GpuMesh,
        mut shading: impl FnMut(u32) -> (bool, f32),
    ) {
        let Some(maps) = &mut mesh.interior_lightmaps else {
            return;
        };
        for (room, buffer, last) in &mut maps.effects {
            let (black, flash) = shading(*room);
            let next = [f32::from(u8::from(black)), flash.clamp(0., 1.)];
            if *last != next {
                queue.write_buffer(buffer, 16, bytemuck::bytes_of(&next));
                *last = next;
            }
        }
    }

    /// Attaches unlit FullBright materials to the selected draw ordinals.
    /// An empty color slice gives every vertex a white tint.
    pub fn set_mesh_fullbright(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        colors: &[[f32; 3]],
        parts: &[Option<FullBrightPart>],
    ) -> Result<()> {
        ensure!(
            (colors.is_empty() || colors.len() == mesh.vertex_count)
                && colors
                    .iter()
                    .flatten()
                    .all(|channel| (0.0..=1.0).contains(channel)),
            "invalid mesh vertex colors"
        );
        ensure!(
            parts.len() == mesh.draws.len()
                && parts.iter().flatten().all(|part| {
                    part.tint_scale
                        .into_iter()
                        .chain([part.bloom_factor])
                        .all(|value| value.is_finite() && value >= 0.)
                        && part.alpha_threshold.is_none_or(f32::is_finite)
                }),
            "invalid mesh FullBright parameters"
        );
        if !parts
            .iter()
            .zip(&mesh.part_images)
            .any(|(part, image)| part.is_some() && image.is_some())
        {
            mesh.fullbright = None;
            return Ok(());
        }
        ensure!(
            mesh.vertex_count as u64 <= device.limits().max_buffer_size / 12,
            "mesh vertex colors exceed the GPU buffer limit"
        );
        let white = colors.is_empty().then(|| vec![[1.; 3]; mesh.vertex_count]);
        let colors = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Preview FullBright vertex colors"),
            contents: bytemuck::cast_slice(white.as_deref().unwrap_or(colors)),
            usage: BufferUsages::VERTEX,
        });
        let parts = parts
            .iter()
            .zip(&mesh.part_images)
            .map(|(&part, &image)| {
                let (part, image) = part.zip(image)?;
                let params = material_uniform(
                    device,
                    part.bloom_factor,
                    part.tint_scale,
                    part.alpha_threshold,
                    [0.; 4],
                );
                Some(material_binding(
                    device,
                    &self.material_layout,
                    (&self.sampler, &self.bloom_sampler),
                    (&mesh.materials.bindings[image].view, &self.neutral_view),
                    &params,
                ))
            })
            .collect();
        mesh.fullbright = Some(FullBrightMesh { colors, parts });
        Ok(())
    }

    /// Uploads shared distant world tile arrays and validates their complete GPU payload budget.
    pub fn upload_world_far_atlas(
        &self,
        gpu: (&Device, &Queue),
        source: &WorldFarTerrainSource<'_>,
        budget: usize,
    ) -> Result<GpuFarTerrainAtlas> {
        world_terrain::upload_far_atlas(gpu, source, budget)
    }

    /// Binds one authored chunk from the distant atlas to a mesh with chunk-local UVs.
    /// The mesh participates in color and probe depth without becoming a shadow caster.
    pub fn bind_world_far_tile(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        atlas: &GpuFarTerrainAtlas,
        origin: [u32; 2],
    ) -> Result<()> {
        mesh.terrain_paint = Some(terrain_paint::bind_far_tile(
            device,
            &self.terrain_paint_layout,
            &self.far_tile_parameters,
            atlas,
            origin,
        )?);
        mesh.mark_as_terrain();
        Ok(())
    }

    /// Lights a street on one chunk of the distant atlas at night, like
    /// [`GpuMesh::light_street_by`]. Returns false if the atlas has no light there.
    pub fn light_street_by_far_tile(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        atlas: &GpuFarTerrainAtlas,
        origin: [u32; 2],
    ) -> Result<bool> {
        mesh.street_light = atlas
            .tiles
            .get(&origin)
            .filter(|tile| tile.light_map)
            .map(|_| {
                terrain_paint::bind_far_tile(
                    device,
                    &self.terrain_paint_layout,
                    &self.far_tile_parameters,
                    atlas,
                    origin,
                )
            })
            .transpose()?;
        Ok(mesh.street_light.is_some())
    }

    /// Prepares the light maps of the distant atlas for billboards.
    /// Returns nothing if the atlas has none.
    pub fn lamp_map(&self, device: &Device, atlas: &GpuFarTerrainAtlas) -> Result<Option<LampMap>> {
        // The tiles share the textures and the place of the lot, so any of them will do.
        let Some((&origin, _)) = atlas.tiles.iter().find(|(_, tile)| tile.light_map) else {
            return Ok(None);
        };
        let paint = terrain_paint::bind_far_tile(
            device,
            &self.terrain_paint_layout,
            &self.far_tile_parameters,
            atlas,
            origin,
        )?;
        Ok(Some(LampMap {
            binding: paint.binding,
            tiles: atlas.lamp_tiles.clone(),
        }))
    }

    /// Attaches installed reflective water to a static mesh with world XZ UVs and depth in normal X.
    /// Water uses the main translucent pass and is excluded from shadow and probe captures.
    pub fn set_sea_surface(
        &self,
        gpu: (&Device, &Queue),
        mesh: &mut GpuMesh,
        source: &SeaMaterialSource<'_>,
        budget: usize,
    ) -> Result<()> {
        mesh.sea_surface = Some(sea::upload(
            gpu,
            (&self.sea_layout, self.rain_rings.normals()),
            source,
            budget,
            sea::WaterKind::Sea,
        )?);
        Ok(())
    }

    /// Attaches the water of a lot, its pond, to a mesh laid out like the sea's.
    /// It shows the sky and lets the ground through; no pick stops at it.
    pub fn set_lot_water_surface(
        &self,
        gpu: (&Device, &Queue),
        mesh: &mut GpuMesh,
        source: &SeaMaterialSource<'_>,
        budget: usize,
    ) -> Result<()> {
        mesh.sea_surface = Some(sea::upload(
            gpu,
            (&self.sea_layout, self.rain_rings.normals()),
            source,
            budget,
            sea::WaterKind::Lot,
        )?);
        Ok(())
    }

    /// Attaches installed paint mip chains and masks to a static terrain mesh.
    ///
    /// Scene color and reflection-probe draws composite the paint over the existing
    /// base material. The shadow pass continues to use the base material alone.
    pub fn set_terrain_paint(
        &self,
        gpu: (&Device, &Queue),
        mesh: &mut GpuMesh,
        layers: &[TerrainPaintLayer<'_>],
        mask_size: [u32; 2],
        budget: usize,
    ) -> Result<()> {
        let paint = terrain_paint::upload(
            gpu,
            &self.terrain_paint_layout,
            &self.world_only_parameters,
            layers,
            mask_size,
            (None, None, None, None),
            budget,
        )?;
        mesh.terrain_paint = Some(paint);
        Ok(())
    }

    /// The paint with other local layers over the same world ground.
    pub fn repaint_terrain(
        &self,
        gpu: (&Device, &Queue),
        paint: &TerrainPaintGpu,
        layers: &[TerrainPaintLayer<'_>],
        mask_size: [u32; 2],
    ) -> Result<TerrainPaintGpu> {
        paint.repaint(gpu, &self.terrain_paint_layout, layers, mask_size)
    }

    /// Attaches source world ground mips and their signed masks beneath any local paint.
    ///
    /// A failed upload leaves the previous terrain material in place.
    pub fn set_world_terrain_paint(
        &self,
        gpu: (&Device, &Queue),
        mesh: &mut GpuMesh,
        layers: &[TerrainPaintLayer<'_>],
        mask_size: [u32; 2],
        world: &WorldTerrainPaint<'_>,
        budget: usize,
    ) -> Result<()> {
        self.set_world_terrain_sources(gpu, mesh, layers, mask_size, (world, None, None), budget)
    }

    /// Attaches the nearby layer textures and distant composites for the same world chunks.
    ///
    /// A failed upload leaves the previous terrain material in place.
    pub fn set_world_terrain_lod_paint(
        &self,
        gpu: (&Device, &Queue),
        mesh: &mut GpuMesh,
        layers: &[TerrainPaintLayer<'_>],
        mask_size: [u32; 2],
        (near, far): (&WorldTerrainPaint<'_>, &WorldTerrainPaint<'_>),
        budget: usize,
    ) -> Result<()> {
        self.set_world_terrain_sources(
            gpu,
            mesh,
            layers,
            mask_size,
            (near, Some(far), None),
            budget,
        )
    }

    /// Attaches world terrain sources and optional authored distant light maps.
    ///
    /// The maps affect the scene's distant world color with dynamic shadows disabled.
    pub fn set_world_terrain_sources(
        &self,
        gpu: (&Device, &Queue),
        mesh: &mut GpuMesh,
        layers: &[TerrainPaintLayer<'_>],
        mask_size: [u32; 2],
        (primary, far, lights): (
            &WorldTerrainPaint<'_>,
            Option<&WorldTerrainPaint<'_>>,
            Option<&WorldTerrainLightMaps<'_>>,
        ),
        budget: usize,
    ) -> Result<()> {
        self.set_world_terrain_paint_with_maps(
            gpu,
            mesh,
            layers,
            mask_size,
            (primary, far, lights, None),
            budget,
        )
    }

    /// Attaches world ground paint and optional authored distant light and normal maps.
    ///
    /// A failed upload leaves the previous terrain material in place.
    pub fn set_world_terrain_paint_with_maps(
        &self,
        gpu: (&Device, &Queue),
        mesh: &mut GpuMesh,
        layers: &[TerrainPaintLayer<'_>],
        mask_size: [u32; 2],
        (primary, far, lights, normals): (
            &WorldTerrainPaint<'_>,
            Option<&WorldTerrainPaint<'_>>,
            Option<&WorldTerrainLightMaps<'_>>,
            Option<&WorldTerrainNormalMaps<'_>>,
        ),
        budget: usize,
    ) -> Result<()> {
        mesh.terrain_paint = Some(terrain_paint::upload(
            gpu,
            &self.terrain_paint_layout,
            &self.world_only_parameters,
            layers,
            mask_size,
            (Some(primary), far, lights, normals),
            budget,
        )?);
        Ok(())
    }

    /// Uploads one LOD and associates its draw ranges with existing images.
    pub fn upload(
        &self,
        device: &Device,
        mesh: &PreparedMesh,
        materials: &GpuMaterials,
        part_images: &[Option<usize>],
    ) -> Result<GpuMesh> {
        self.upload_mesh(device, mesh, materials, part_images, BufferUsages::VERTEX)
    }

    fn upload_mesh(
        &self,
        device: &Device,
        mesh: &PreparedMesh,
        materials: &GpuMaterials,
        part_images: &[Option<usize>],
        vertex_usage: BufferUsages,
    ) -> Result<GpuMesh> {
        ensure!(
            part_images.len() == mesh.parts.len()
                && part_images
                    .iter()
                    .flatten()
                    .all(|&index| index < materials.bindings.len()),
            "mesh draw ranges do not match the material bindings"
        );
        let buffer = |label, contents: &[u8], usage| {
            ensure!(
                contents.len() as u64 <= device.limits().max_buffer_size,
                "model buffer exceeds the GPU limit"
            );
            Ok(device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            }))
        };
        let vertex = buffer(
            "Preview vertices",
            bytemuck::cast_slice(&mesh.vertices),
            vertex_usage,
        )?;
        let triangles = buffer(
            "Preview triangles",
            bytemuck::cast_slice(&mesh.triangles),
            BufferUsages::INDEX,
        )?;
        let lines = buffer(
            "Preview lines",
            bytemuck::cast_slice(&mesh.lines),
            BufferUsages::INDEX,
        )?;
        let plain_parts = mesh
            .plain_colors
            .iter()
            .filter(|(part, _)| part_images.get(*part).is_some_and(Option::is_none))
            .map(|&(part, color)| {
                let texel = color.map(super::linear_to_srgb);
                let view = plain_view(device, &self.queue, texel);
                let binding = material_binding(
                    device,
                    &self.material_layout,
                    (&self.sampler, &self.bloom_sampler),
                    (&view, &view),
                    &self.no_bloom,
                );
                (part, binding)
            })
            .collect();
        Ok(GpuMesh {
            vertex,
            fade: None,
            place: Vec3::ZERO,
            sim: None,
            ghost: None,
            occult: None,
            room_instance: None,
            portrait: Vec::new(),
            vertex_count: mesh.vertices.len(),
            triangles,
            lines,
            materials: materials.clone(),
            part_images: part_images.to_vec(),
            plain_parts,
            bloom_parts: Vec::new(),
            fullbright: None,
            particle_jets: Vec::new(),
            draws: mesh.parts.clone(),
            drop_shadows: self.bind_drop_shadows(device, mesh, materials, part_images),
            rugs: mesh.rugs.clone(),
            mirrors: None,
            terrain_paint: None,
            street_light: None,
            sea_surface: None,
            is_terrain: false,
            meteor_shadow: false,
            is_baked_lot: false,
            baked_lot_parts: Vec::new(),
            lighting_parts: Vec::new(),
            interior_lightmaps: None,
            emission: None,
            overlays: Vec::new(),
            center: mesh.center.into(),
            radius: mesh.radius,
        })
    }

    /// Draws a frame into the off-screen viewport.
    pub fn draw(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        mesh: &GpuMesh,
        camera: &OrbitCamera,
        wire: bool,
    ) {
        let view = camera.view(target.size, mesh.center.to_array(), mesh.radius);
        let draw = if wire {
            Draw::Wire(mesh)
        } else {
            Draw::Solid(mesh, None)
        };
        self.draw_frame(device, queue, target, &view, draw);
    }

    /// Draws the selected solid parts without rebuilding or uploading the mesh.
    pub fn draw_parts(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        mesh: &GpuMesh,
        camera: &OrbitCamera,
        parts: &[usize],
    ) -> Result<()> {
        ensure!(
            parts.iter().all(|&index| index < mesh.draws.len()),
            "unknown mesh part"
        );
        let view = camera.view(target.size, mesh.center.to_array(), mesh.radius);
        self.draw_frame(device, queue, target, &view, Draw::Solid(mesh, Some(parts)));
        Ok(())
    }

    /// Uploads transforms once and draws one indexed call per material part of each batch.
    pub fn draw_instances(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        view: &CameraView,
        instances: (&InstanceBuffer, &[Instance]),
        batches: &[InstanceBatch<'_>],
    ) -> Result<usize> {
        let (buffer, transforms) = instances;
        buffer.write(queue, transforms, batches)?;
        self.draw_frame(
            device,
            queue,
            target,
            view,
            Draw::Instances(buffer, batches),
        );
        Ok(batches.iter().map(|batch| batch.mesh.draws.len()).sum())
    }

    /// Draw one separately posed character into transparent RGBA, retaining
    /// the uploaded indices and original material bindings.
    pub fn draw_portrait(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        mesh: &GpuMesh,
        pose: &Skinning,
        view: &CameraView,
    ) -> Result<()> {
        self.draw_group_portrait(device, queue, target, &[(mesh, Some(pose))], view)
    }

    /// Keep all posed characters and static backdrop models in one depth pass.
    pub fn draw_group_portrait(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        models: &[(&GpuMesh, Option<&Skinning>)],
        view: &CameraView,
    ) -> Result<()> {
        ensure!(!models.is_empty(), "empty portrait scene");
        for &(mesh, pose) in models {
            ensure!(
                pose.is_none_or(|skin| mesh.vertex.size() == skin.vertices().size()),
                "mismatched portrait mesh"
            );
        }
        self.draw_frame(device, queue, target, view, Draw::Portrait(models));
        Ok(())
    }

    fn draw_frame(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        view: &CameraView,
        draw: Draw<'_>,
    ) {
        self.write_camera(queue, view, 0.0);
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("Preview commands"),
        });
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("Model preview"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(if matches!(draw, Draw::Portrait(..)) {
                            Color::TRANSPARENT
                        } else {
                            Color {
                                r: 0.09,
                                g: 0.11,
                                b: 0.14,
                                a: 1.0,
                            }
                        }),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.0),
                        store: StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.view, &[]);
            match draw {
                Draw::Portrait(models) => {
                    pass.set_vertex_buffer(1, self.identity.slice(..));
                    for &(mesh, pose) in models {
                        let vertices = pose.map_or(&mesh.vertex, Skinning::vertices);
                        pass.set_vertex_buffer(0, vertices.slice(..));
                        let rest = pose.map_or(&mesh.vertex, Skinning::source);
                        pass.set_vertex_buffer(2, rest.slice(..));
                        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
                        for (part, range) in mesh.draws.iter().enumerate() {
                            if mesh.has_solid_part(part) {
                                if let Some((effect, pipeline)) = mesh
                                    .portrait
                                    .get(part)
                                    .and_then(Option::as_ref)
                                    .zip(self.portrait.get())
                                {
                                    pass.set_pipeline(pipeline.of(effect));
                                    pass.set_bind_group(2, &effect.binding, &[]);
                                } else {
                                    pass.set_pipeline(&self.filled);
                                }
                                pass.set_bind_group(1, self.solid_binding(mesh, part, false), &[]);
                                pass.draw_indexed(range.clone(), 0, 0..1);
                            }
                        }
                    }
                }
                Draw::Wire(mesh) => {
                    pass.set_vertex_buffer(0, mesh.vertex.slice(..));
                    pass.set_vertex_buffer(1, self.identity.slice(..));
                    pass.set_pipeline(&self.wire);
                    pass.set_bind_group(1, &self.neutral, &[]);
                    pass.set_index_buffer(mesh.lines.slice(..), IndexFormat::Uint32);
                    for draw in &mesh.draws {
                        pass.draw_indexed(draw.start * 2..draw.end * 2, 0, 0..1);
                    }
                }
                Draw::Solid(mesh, parts) => {
                    pass.set_vertex_buffer(1, self.identity.slice(..));
                    pass.set_pipeline(&self.filled);
                    self.draw_solid(
                        &mut pass,
                        mesh,
                        parts,
                        InstanceDraw::Batched(0..1),
                        false,
                        None,
                    );
                    self.draw_mirrors(
                        &mut pass,
                        &self.surfaces,
                        (mesh, parts, InstanceDraw::Batched(0..1)),
                        None,
                        false,
                    );
                    let draw = (mesh, parts, InstanceDraw::Batched(0..1));
                    self.draw_drop_shadows(&mut pass, &self.surfaces, draw);
                }
                Draw::Instances(buffer, batches) => {
                    pass.set_vertex_buffer(1, buffer.buffer.slice(..));
                    pass.set_pipeline(&self.filled);
                    buffer.bind_billboards(&mut pass, &self.filled_billboards);
                    for batch in batches.iter().filter(|batch| batch.opacity > 0.) {
                        self.draw_solid(
                            &mut pass,
                            batch.mesh,
                            None,
                            InstanceDraw::Batched(batch.instances.clone()),
                            false,
                            None,
                        );
                    }
                    for batch in batches {
                        self.draw_mirrors(
                            &mut pass,
                            &self.surfaces,
                            (
                                batch.mesh,
                                None,
                                InstanceDraw::Batched(batch.instances.clone()),
                            ),
                            None,
                            false,
                        );
                    }
                    for batch in batches {
                        let instances = InstanceDraw::Batched(batch.instances.clone());
                        let draw = (batch.mesh, None, instances);
                        self.draw_drop_shadows(&mut pass, &self.surfaces, draw);
                    }
                }
            }
        }
        queue.submit([encoder.finish()]);
    }

    /// Its programs for a scene pass with several samples.
    fn surface_pipelines(&self, device: &SampledDevice<'_>) -> SurfacePipelines {
        let layouts = (&self.view_layout, &self.material_layout);
        SurfacePipelines::new(device, &self.mirrors, layouts, &preview_shader(device))
    }

    fn write_camera(&self, queue: &Queue, view: &CameraView, probe_yaw: f32) {
        queue.write_buffer(&self.matrix, 0, bytemuck::bytes_of(&view.matrix));
        let [x, y, z] = view.eye();
        queue.write_buffer(
            &self.mirrors.camera_buffer,
            0,
            bytemuck::bytes_of(&[x, y, z, probe_yaw]),
        );
    }

    fn draw_mirrors(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: &SurfacePipelines,
        (mesh, parts, instances): (&GpuMesh, Option<&[usize]>, InstanceDraw),
        probe: Option<&GpuCube>,
        preserve_alpha: bool,
    ) {
        if mesh.sea_surface.is_some() {
            return;
        }
        let Some(mirrors) = &mesh.mirrors else {
            return;
        };
        let Some(cube) = probe.or(mirrors.cube.as_deref()) else {
            return;
        };
        pass.set_pipeline(match (mirrors.mode, preserve_alpha) {
            (MirrorMode::Sharp, false) => &pipelines.sharp,
            (MirrorMode::Exterior, false) => &pipelines.exterior,
            (MirrorMode::Sharp, true) => &pipelines.sharp_rgb,
            (MirrorMode::Exterior, true) => &pipelines.exterior_rgb,
        });
        pass.set_bind_group(0, &self.view, &[]);
        pass.set_bind_group(1, &cube.0, &[]);
        pass.set_bind_group(2, &self.mirrors.camera, &[]);
        pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
        for &part in &mirrors.ordinals {
            if parts.is_none_or(|parts| parts.contains(&part)) {
                instances.encode(pass, &mesh.draws[part]);
            }
        }
    }

    fn solid_binding<'a>(
        &'a self,
        mesh: &'a GpuMesh,
        part: usize,
        use_bloom: bool,
    ) -> &'a BindGroup {
        if mesh.is_baked_lot {
            mesh.baked_lot_parts.get(part).and_then(Option::as_ref)
        } else if use_bloom {
            mesh.bloom_parts.get(part).and_then(Option::as_ref)
        } else {
            None
        }
        .or_else(|| mesh.lighting_parts.get(part).and_then(Option::as_ref))
        .or_else(|| mesh.part_images[part].map(|index| &mesh.materials.bindings[index].binding))
        .or_else(|| {
            let mut plain = mesh.plain_parts.iter();
            plain.find_map(|(plain, binding)| (*plain == part).then_some(binding))
        })
        .unwrap_or(&self.neutral)
    }

    /// The room light and waterline of a surface, or none of both.
    fn surface_instance<'a>(&'a self, mesh: &'a GpuMesh) -> &'a Buffer {
        mesh.room_instance
            .as_ref()
            .map_or(&self.identity, |(_, buffer)| buffer)
    }

    fn draw_solid(
        &self,
        pass: &mut RenderPass<'_>,
        mesh: &GpuMesh,
        parts: Option<&[usize]>,
        instances: InstanceDraw,
        use_bloom: bool,
        special: Option<SpecialPipelines<'_>>,
    ) {
        if mesh.sea_surface.is_some() {
            return;
        }
        pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
        let draw_part = |part: usize| {
            if !mesh.has_solid_part(part) {
                return;
            }
            if let Some(special) = special {
                let fullbright = mesh.fullbright.as_ref().and_then(|material| {
                    let binding = material.parts[part].as_ref()?;
                    Some((special.fullbright, &material.colors, binding))
                });
                let interior = mesh.interior_lightmaps.as_ref().and_then(|material| {
                    let binding = material.parts[part].as_ref()?;
                    Some((special.interior, &material.uvs, binding))
                });
                let emission = mesh.emission.as_ref().and_then(|material| {
                    let binding = material.parts[part].as_ref()?;
                    Some((special.emission, &material.uvs, binding))
                });
                if let Some((pipeline, stream, binding)) = fullbright.or(interior).or(emission) {
                    pass.set_pipeline(pipeline);
                    pass.set_vertex_buffer(3, stream.slice(..));
                    pass.set_bind_group(1, binding, &[]);
                    instances.encode(pass, &mesh.draws[part]);
                    pass.set_pipeline(special.regular);
                    return;
                }
            }
            let binding = self.solid_binding(mesh, part, use_bloom);
            pass.set_bind_group(1, binding, &[]);
            let rug = special
                .filter(|_| mesh.rugs.contains(&part))
                .and_then(|special| Some((special.rug?, special.regular)));
            if let Some((rug, _)) = rug {
                pass.set_pipeline(rug);
            }
            instances.encode(pass, &mesh.draws[part]);
            if let Some((_, regular)) = rug {
                pass.set_pipeline(regular);
            }
        };
        if let Some(parts) = parts {
            parts.iter().copied().for_each(draw_part);
        } else {
            (0..mesh.draws.len()).for_each(draw_part);
        }
    }
}

impl SurfacePipelines {
    fn new(
        device: &SampledDevice<'_>,
        mirrors: &MirrorPipeline,
        (view_layout, material_layout): (&BindGroupLayout, &BindGroupLayout),
        shader: &ShaderModule,
    ) -> Self {
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Preview mirror pipeline layout"),
            bind_group_layouts: &[
                Some(view_layout),
                Some(&mirrors.cube_layout),
                Some(&mirrors.camera_layout),
            ],
            immediate_size: 0,
        });
        let mirror_pipeline = |fragment, write_mask| {
            pipeline(
                device,
                &layout,
                shader,
                PrimitiveTopology::TriangleList,
                fragment,
                false,
                write_mask,
            )
        };
        let rgb = ColorWrites::RED | ColorWrites::GREEN | ColorWrites::BLUE;
        Self {
            sharp: mirror_pipeline("mirror_surface", ColorWrites::ALL),
            exterior: mirror_pipeline("mirror_surface_exterior", ColorWrites::ALL),
            sharp_rgb: mirror_pipeline("mirror_surface", rgb),
            exterior_rgb: mirror_pipeline("mirror_surface_exterior", rgb),
            drop_shadow: drop_shadow::pipeline(
                device,
                view_layout,
                material_layout,
                &mirrors.camera_layout,
            ),
        }
    }
}

impl MirrorPipeline {
    fn new(device: &Device) -> Self {
        let cube_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Preview mirror cube layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 2,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 3,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Preview mirror sampler"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let camera_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Preview material camera layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 3,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(16),
                },
                count: None,
            }],
        });
        let camera_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("Preview mirror camera"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Preview mirror camera"),
            layout: &camera_layout,
            entries: &[BindGroupEntry {
                binding: 3,
                resource: camera_buffer.as_entire_binding(),
            }],
        });
        Self {
            camera_layout,
            cube_layout,
            sampler,
            camera_buffer,
            camera,
        }
    }

    fn upload(&self, device: &Device, queue: &Queue, cube: &PreparedCube) -> Result<Arc<GpuCube>> {
        let texture = upload_cube_texture(device, queue, cube)?;
        Ok(Arc::new(self.bind_cube(device, &texture)))
    }

    fn bind_cube(&self, device: &Device, texture: &Texture) -> GpuCube {
        let view = cube_texture_view(texture);
        let binding = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Static reflection probe"),
            layout: &self.cube_layout,
            entries: &[
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        GpuCube(binding, view)
    }
}

pub(super) fn cube_texture_view(texture: &Texture) -> TextureView {
    texture.create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..Default::default()
    })
}

pub(super) fn upload_cube_texture(
    device: &Device,
    queue: &Queue,
    cube: &PreparedCube,
) -> Result<Texture> {
    upload_cube_texture_in_format(device, queue, cube, TextureFormat::Rgba8Unorm)
}

pub(super) fn upload_srgb_cube_texture(
    device: &Device,
    queue: &Queue,
    cube: &PreparedCube,
) -> Result<Texture> {
    upload_cube_texture_in_format(device, queue, cube, TextureFormat::Rgba8UnormSrgb)
}

fn upload_cube_texture_in_format(
    device: &Device,
    queue: &Queue,
    cube: &PreparedCube,
    format: TextureFormat,
) -> Result<Texture> {
    let mip_count = cube.faces[0].len();
    let size = cube.faces[0].first().map_or(0, |mip| mip.size[0]);
    let limits = device.limits();
    ensure!(
        size > 0
            && size <= limits.max_texture_dimension_2d
            && limits.max_texture_array_layers >= 6
            && mip_count <= (u32::BITS - size.leading_zeros()) as usize,
        "invalid lighting probe dimensions or mip count"
    );
    for face in &cube.faces {
        ensure!(
            face.len() == mip_count,
            "inconsistent lighting probe mip counts"
        );
        for (index, mip) in face.iter().enumerate() {
            let side = (size >> index).max(1);
            let packed_size = u64::from(side) * u64::from(side) * 4;
            ensure!(
                mip.layout == PixelLayout::Rgba8
                    && mip.size == [side; 2]
                    && u64::from(mip.row_pitch) == u64::from(side) * 4
                    && mip.data.len() as u64 == packed_size,
                "invalid lighting probe mip payload"
            );
        }
    }
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("Static lighting probe"),
        size: Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 6,
        },
        mip_level_count: mip_count as u32,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    for (face, levels) in cube.faces.iter().enumerate() {
        for (level, mip) in levels.iter().enumerate() {
            queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: Origin3d {
                        x: 0,
                        y: 0,
                        z: face as u32,
                    },
                    aspect: TextureAspect::All,
                },
                &mip.data,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mip.row_pitch),
                    rows_per_image: None,
                },
                Extent3d {
                    width: mip.size[0],
                    height: mip.size[1],
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    Ok(texture)
}

fn preview_shader(device: &Device) -> ShaderModule {
    device.create_shader_module(ShaderModuleDescriptor {
        label: Some("Preview shader"),
        source: ShaderSource::Wgsl(include_str!("preview.wgsl").into()),
    })
}

fn pipeline(
    device: &SampledDevice<'_>,
    layout: &PipelineLayout,
    shader: &ShaderModule,
    topology: PrimitiveTopology,
    fragment: &str,
    billboards: bool,
    write_mask: ColorWrites,
) -> RenderPipeline {
    let vertices = vertex_layouts(billboards);
    let vertex = (vertex_entry(billboards), &vertices[..]);
    vertex_pipeline(
        device, layout, shader, topology, vertex, fragment, write_mask,
    )
}

fn vertex_pipeline(
    device: &SampledDevice<'_>,
    layout: &PipelineLayout,
    shader: &ShaderModule,
    topology: PrimitiveTopology,
    (vertex, buffers): (&str, &[Option<VertexBufferLayout<'_>>]),
    fragment: &str,
    write_mask: ColorWrites,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: PrimitiveState {
            topology,
            ..Default::default()
        },
        depth_stencil: Some(DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                write_mask,
                blend: (fragment == "portrait_surface").then_some(BlendState::ALPHA_BLENDING),
                ..COLOR.into()
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn vertex_entry(billboards: bool) -> &'static str {
    if billboards {
        "billboard_vertex"
    } else {
        "vertex"
    }
}

fn vertex_layouts(billboards: bool) -> [Option<VertexBufferLayout<'static>>; 3] {
    [
        Some(VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }),
        Some(VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceTransform>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        }),
        billboards.then_some(VertexBufferLayout {
            array_stride: std::mem::size_of::<BillboardInstance>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes: &BILLBOARD_ATTRIBUTES,
        }),
    ]
}

fn fullbright_vertex_layouts() -> [Option<VertexBufferLayout<'static>>; 4] {
    let [vertex, instances, _] = vertex_layouts(false);
    [
        vertex,
        instances,
        None,
        Some(VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 3]>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &FULLBRIGHT_ATTRIBUTES,
        }),
    ]
}

pub(crate) fn lightmap_vertex_layouts() -> [Option<VertexBufferLayout<'static>>; 4] {
    let [vertex, instances, _] = vertex_layouts(false);
    [
        vertex,
        instances,
        None,
        Some(VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 2]>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &LIGHTMAP_ATTRIBUTES,
        }),
    ]
}

/// One opaque texel of an sRGB colour.
fn plain_view(device: &Device, queue: &Queue, [r, g, b]: [u8; 3]) -> TextureView {
    let texture = PreparedTexture {
        size: [1, 1],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: vec![r, g, b, 255],
    };
    upload(device, queue, &texture, true).create_view(&Default::default())
}

fn material_uniform(
    device: &Device,
    factor: f32,
    [r, g, b]: [f32; 3],
    alpha_threshold: Option<f32>,
    diffuse_use: [f32; 4],
) -> Buffer {
    device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("Preview bloom material"),
        contents: bytemuck::bytes_of(&[
            [factor, r, g, b],
            [
                alpha_threshold.unwrap_or(0.),
                f32::from(u8::from(alpha_threshold.is_some())),
                0.,
                0.,
            ],
            diffuse_use,
            [0.; 4],
            [0.; 4],
        ]),
        usage: BufferUsages::UNIFORM,
    })
}

/// Builds the default material parameters with a [`PartLighting`] flag in `alpha_test.z`.
fn part_lighting_uniform(device: &Device, flag: f32) -> Buffer {
    device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("Preview part lighting material"),
        contents: bytemuck::bytes_of(&[
            [0.0f32, 1., 1., 1.],
            [0., 0., flag, 0.],
            [0.; 4],
            [0.; 4],
            [0.; 4],
        ]),
        usage: BufferUsages::UNIFORM,
    })
}

/// Lighting model of a lot structure surface in the scene pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum PartLighting {
    /// Exterior probe ambient plus shadowed sunlight along the surface normal.
    #[default]
    Exterior,
    /// A room floor or a wall side facing a room: the probe-free model.
    Interior,
    /// The top cap of a wall: the exterior light of an upward-facing surface,
    /// without shadows, blended with the horizon colour by fog.
    WallTop,
}

impl PartLighting {
    /// Value of the `alpha_test.z` flag read by `shaded_scene`; `None` for the default.
    fn flag(self) -> Option<f32> {
        match self {
            Self::Exterior => None,
            Self::Interior => Some(1.),
            Self::WallTop => Some(2.),
        }
    }
}

fn material_binding(
    device: &Device,
    layout: &BindGroupLayout,
    (sampler, bloom_sampler): (&Sampler, &Sampler),
    (view, auxiliary): (&TextureView, &TextureView),
    bloom: &Buffer,
) -> BindGroup {
    let views = (view, auxiliary, auxiliary);
    noise_binding(device, layout, (sampler, bloom_sampler), views, bloom)
}

/// [`material_binding`] of a material that `noise` colors or whose shine it holds. The uniform
/// turns it on.
fn noise_binding(
    device: &Device,
    layout: &BindGroupLayout,
    (sampler, bloom_sampler): (&Sampler, &Sampler),
    (view, auxiliary, noise): (&TextureView, &TextureView, &TextureView),
    bloom: &Buffer,
) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("Preview diffuse material"),
        layout,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(view),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::Sampler(sampler),
            },
            BindGroupEntry {
                binding: 4,
                resource: bloom.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 5,
                resource: BindingResource::Sampler(bloom_sampler),
            },
            BindGroupEntry {
                binding: 6,
                resource: BindingResource::TextureView(auxiliary),
            },
            BindGroupEntry {
                binding: 12,
                resource: BindingResource::TextureView(noise),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billboard_inputs_keep_the_regular_transform_stream_unchanged() -> Result<()> {
        // The shared stream includes the pool clip plane. Only the two
        // atlas rectangles and blend/depth pair use the optional stream.
        assert_eq!(InstanceBuffer::allocation_bytes(40, false)?, 3520);
        assert_eq!(InstanceBuffer::allocation_bytes(40, true)?, 5120);
        let yaw = 0.4f32;
        let (sin, cos) = yaw.sin_cos();
        let mut instance = Instance::new([1.0, 2.0, 3.0], 4.0, yaw).with_object_light(
            [5., 6., 7.],
            [8., 9., 10.],
            [11., 12., 13.],
        );
        instance.transform.waterline = 14.;
        let framed =
            instance.with_billboard_frames([0.0, 0.1, 0.5, 0.8], [0.5, 0.2, 1.0, 0.9], 0.3, 0.6);
        assert!(!instance.uses_billboard_frames());
        assert!(framed.uses_billboard_frames());
        assert_eq!(
            bytemuck::bytes_of(&instance.transform),
            bytemuck::bytes_of(&[
                1., 2., 3., 4., sin, cos, 5., 6., 7., 1., 8., 9., 10., 11., 12., 13., 14., 0., 0.,
                0., 1., 1.,
            ]),
        );
        assert_eq!(
            bytemuck::bytes_of(&instance.transform),
            bytemuck::bytes_of(&framed.transform),
        );
        assert_eq!(
            bytemuck::bytes_of(&framed.billboard),
            bytemuck::bytes_of(&[0.0f32, 0.1, 0.5, 0.8, 0.5, 0.2, 1.0, 0.9, 0.3, 0.6]),
        );
        Ok(())
    }

    #[test]
    fn instance_vertex_layouts_match_the_packed_streams() {
        use VertexFormat::{Float32, Float32x2, Float32x3, Float32x4};
        let check =
            |layout: &VertexBufferLayout<'_>, stride: u64, fields: &[(u32, u64, VertexFormat)]| {
                assert_eq!(layout.step_mode, VertexStepMode::Instance);
                assert_eq!(layout.array_stride, stride);
                assert_eq!(layout.attributes.len(), fields.len());
                for (attr, expected) in layout.attributes.iter().zip(fields) {
                    assert_eq!((attr.shader_location, attr.offset, attr.format), *expected);
                }
            };
        for billboards in [false, true] {
            let [_, transform, atlas] = vertex_layouts(billboards);
            check(
                &transform.unwrap(),
                88,
                &[
                    (3, 0, Float32x4),
                    (4, 16, Float32x2),
                    (10, 24, Float32x4),
                    (11, 40, Float32x3),
                    (12, 52, Float32x3),
                    (13, 64, Float32),
                    (14, 68, Float32x4),
                    (15, 84, Float32),
                ],
            );
            assert_eq!(atlas.is_some(), billboards);
            if let Some(layout) = atlas {
                check(
                    &layout,
                    40,
                    &[(5, 0, Float32x4), (6, 16, Float32x4), (7, 32, Float32x2)],
                );
            }
        }
    }
}
