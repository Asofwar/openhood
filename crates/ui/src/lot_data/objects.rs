use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet},
    f32::consts::TAU,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec3};
use oh_assets::{
    catalog::{Catalog, Localization},
    AssetRef, AssetServer, AssetState, Handle, LoadedAsset,
};
use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::Recipe,
    rcol::modl::{CameraFade, FadeRange},
    types,
};
use oh_render::preview::{
    CameraView, Instance, LampTiles, MipLevels, MirrorGlass, ObjectLamp, PrecipitationDraw,
    PreparedTexture, ViewFrustum, MAX_OBJECT_LAMPS, SHADOWLESS,
};
use oh_vfs::Vfs;
use oh_world::lot::LotSpec;
use oh_world::lot_detail::{ModelNode, PrimaryModel};
use oh_world::lot_lighting::{outdoor_lamps, RigLight};

use super::installed::room_lights::OutdoorLights;
use super::interior_lightmap_solver::SolverLightmaps;
use super::interior_lightmaps::{LightmapRooms, LightmapSource, DEFAULT_AMBIENT};
use crate::viewer_data::{
    load_placed_geometry, object_recipe, read_texture, ColorLod, PartFullBright, TextureOptions,
};

mod animation;
mod clocks;
mod created;
pub use clocks::ClockPose;
use clocks::{ClockBindings, PosedClock};
pub(super) use created::CreatedPlacement;
use created::Pose;
use plants::{PlantInstance, PlantState};
mod gpu;
mod materials;
mod media;
pub(super) mod mirrors;
mod plants;
mod tree_fade;
mod wall_objects;
use animation::TextureSequence;
pub use gpu::{LotObjectGpu, ObjectDrawStats, PreparedObjectDraw};
pub use materials::{ObjectMaterial, ObjectOverlay};
pub use media::{LiveMedia, MediaCommand};
pub(super) use tree_fade::TreeFading;
pub(super) use wall_objects::{place_line, Behind, Contact, Fills, Line, Stand, WallObjects};

/// Corners of the disc that stands for the crown of a tree in the rain.
const CROWN_CORNERS: usize = 16;

pub(super) struct ObjectModel {
    pub(super) lods: Vec<ColorLod>,
    pub(super) radius: f32,
    /// How the model fades in front of the camera.
    pub(super) fade: Option<CameraFade>,
}

pub(super) enum ObjectImage {
    /// With the smaller levels of its upload.
    Static(PreparedTexture, MipLevels),
    Animated(TextureSequence),
}

/// An image for the GPU, with its smaller levels if they are made already.
type Upload<'a> = (&'a PreparedTexture, Option<&'a MipLevels>);

impl ObjectImage {
    /// Makes the smaller levels here, on the loading thread, for the thread
    /// that draws the frames.
    pub(super) fn still(image: PreparedTexture) -> Self {
        let levels = image.srgb_mip_chain();
        Self::Static(image, levels)
    }

    pub(super) fn frame(&self, index: usize) -> Upload<'_> {
        match self {
            Self::Static(image, levels) => (image, Some(levels)),
            Self::Animated(sequence) => (&sequence.frames()[index], None),
        }
    }

    fn resident_bytes(&self) -> usize {
        match self {
            Self::Static(image, levels) => {
                image.data.len() + levels.iter().map(|(_, data)| data.len()).sum::<usize>()
            }
            Self::Animated(sequence) => sequence.resident_bytes(),
        }
    }
}

/// Opens the lot asset cache with a strict CPU residency budget for decoded data.
pub fn open_assets(
    vfs: Vfs,
    workers: usize,
    budget_bytes: usize,
    locale: u8,
    textures: TextureOptions,
) -> Result<AssetServer> {
    open(
        vfs,
        workers,
        budget_bytes,
        locale,
        textures,
        false,
        Recipes::default(),
    )
}

/// Colour recipes of the placements. The loading threads read them, and a
/// rebuilt lot adds its new ones.
pub(super) type Recipes = Arc<std::sync::RwLock<BTreeMap<Tgi, Recipe>>>;

pub(super) fn open(
    vfs: Vfs,
    workers: usize,
    budget_bytes: usize,
    locale: u8,
    textures: TextureOptions,
    demo: bool,
    recipes: Recipes,
) -> Result<AssetServer> {
    let localization = Catalog::new(&vfs, locale)?.localization();
    let mut server = AssetServer::with_resident_limit(vfs, workers, budget_bytes)?;
    register_decoders(&mut server, localization, textures, demo, recipes)?;
    oh_assets::character_assembly::register(&mut server)?;
    Ok(server)
}

/// Registers the background geometry decoder and shared image decoder for one device.
pub fn register(
    server: &mut AssetServer,
    localization: Localization,
    textures: TextureOptions,
) -> Result<()> {
    register_decoders(server, localization, textures, false, Recipes::default())
}

fn register_decoders(
    server: &mut AssetServer,
    localization: Localization,
    textures: TextureOptions,
    demo: bool,
    recipes: Recipes,
) -> Result<()> {
    let image_budget = server.metrics().budget_bytes;
    plants::register(server, textures)?;
    server.register(move |vfs, key| {
        let catalog = Catalog::with_localization(vfs, &localization);
        let generated = if demo { super::demo::model(key)? } else { None };
        let (lods, fade) = match generated {
            Some(lods) => (lods, None),
            None => {
                let (_, _, lods, fade) = load_placed_geometry(vfs, &catalog, key)?;
                (lods, fade)
            }
        };
        let radius = lods
            .iter()
            .map(|lod| Vec3::from_array(lod.mesh.center).length() + lod.mesh.radius)
            .fold(0., f32::max);
        let bytes = lods
            .iter()
            .map(|lod| {
                lod.mesh.buffer_bytes()
                    + std::mem::size_of_val(lod.mesh.indicators.as_slice())
                    + std::mem::size_of_val(lod.mesh.parts.as_slice())
                    + std::mem::size_of_val(lod.source_groups.as_ref())
                    + std::mem::size_of_val(lod.overlay_slots.as_ref())
                    + std::mem::size_of_val(lod.media_parts.as_ref())
                    + std::mem::size_of_val(lod.colors.as_slice())
                    + std::mem::size_of_val(lod.fullbright_parts.as_ref())
                    + std::mem::size_of_val(lod.fullbright_states.as_slice())
                    + std::mem::size_of_val(lod.diffuse_uses.parts.as_slice())
                    + std::mem::size_of_val(lod.diffuse_uses.states.as_slice())
                    + std::mem::size_of_val(lod.particle_jets.as_slice())
                    + lod
                        .particle_jets
                        .iter()
                        .map(|jet| std::mem::size_of_val(jet.vertices.as_slice()))
                        .sum::<usize>()
                    + std::mem::size_of_val(lod.vertex_colors.as_ref())
                    + lod
                        .lit_room
                        .as_ref()
                        .map_or(0, |room| std::mem::size_of_val(room.uvs.as_slice()))
                    + lod.glow.as_ref().map_or(0, |glow| {
                        let other = glow.uv_states.iter().map(|state| state.2.as_slice());
                        std::mem::size_of_val(glow.uvs.as_slice())
                            + other.map(std::mem::size_of_val).sum::<usize>()
                    })
                    + std::mem::size_of_val(lod.placement_diffuse.as_slice())
                    + std::mem::size_of_val(lod.mirror_parts.as_slice())
                    + lod.vertical_billboard.as_ref().map_or(0, |atlas| {
                        std::mem::size_of_val(atlas.frames.as_slice())
                            + atlas.grown.as_ref().map_or(0, |grown| grown.bytes())
                    })
                    + lod
                        .colors
                        .iter()
                        .map(|keys| std::mem::size_of_val(keys.as_slice()))
                        .sum::<usize>()
            })
            .sum();
        Ok(LoadedAsset::new(ObjectModel { lods, radius, fade }, bytes))
    })?;
    server.register(move |vfs, key| {
        let generated = if demo {
            super::demo::texture(key)
        } else {
            None
        };
        let recipe = match recipes.read() {
            Ok(recipes) => recipes.get(&key).cloned(),
            Err(_) => anyhow::bail!("the object recipes are lost"),
        };
        let image = match (generated, &recipe) {
            (Some(image), _) => ObjectImage::still(image),
            (None, Some(recipe)) => {
                ObjectImage::still(object_recipe::compose_program(vfs, recipe, textures)?)
            }
            (None, None) if key.type_id == types::ANIM => {
                let entry = vfs
                    .find(&key)
                    .with_context(|| format!("missing ANIM {key}"))?;
                ObjectImage::Animated(TextureSequence::decode(
                    &vfs.read(&entry)?,
                    textures,
                    image_budget,
                )?)
            }
            (None, None) => ObjectImage::still(read_image(vfs, key, textures)?),
        };
        let bytes = image.resident_bytes();
        Ok(LoadedAsset::new(image, bytes))
    })
}

/// Reads a package texture with the same limits and BC/RGBA selection as object images.
pub fn read_image(vfs: &Vfs, key: Tgi, textures: TextureOptions) -> Result<PreparedTexture> {
    read_texture(vfs, key, textures)
}

/// Adds the lamps of one object to the list of the scene. Returns the first and
/// their number, none of them once the list is full.
fn add_lamps(list: &mut Vec<ObjectLamp>, lamps: &[RigLight]) -> [u32; 2] {
    if lamps.is_empty() || list.len() + lamps.len() > MAX_OBJECT_LAMPS {
        return [0; 2];
    }
    let first = list.len() as u32;
    list.extend((lamps.iter()).map(|lamp| ObjectLamp::new(lamp.direction, lamp.color)));
    [first, lamps.len() as u32]
}

#[derive(Clone)]
struct Placement {
    native_id: Option<u64>,
    allow_hiding: bool,
    id: u32,
    level: u32,
    in_room: bool,
    light_generation: Option<u64>,
    /// The lamps that light it outdoors, as of that generation.
    lamps: Vec<RigLight>,
    key: Tgi,
    position: Vec3,
    scale: f32,
    yaw: f32,
    /// The rotation before the yaw of a model that does not stand upright.
    tilt: Option<Quat>,
    /// How many rugs lie under this one.
    rug: u16,
    transform: Instance,
    lod: Option<usize>,
    diffuse: Option<Tgi>,
}

impl Placement {
    /// A point of the scene in the space of the model.
    fn in_model(&self, point: Vec3) -> Vec3 {
        let turn = Quat::from_rotation_y(self.yaw) * self.tilt.unwrap_or(Quat::IDENTITY);
        turn.normalize().inverse() * (point - self.position) / self.scale
    }
}

/// The instance of a placement. A tilt rotates the model before its yaw;
/// without one the instance is the plain upright transform.
fn placement_instance(position: Vec3, scale: f32, yaw: f32, tilt: Option<Quat>) -> Instance {
    let instance = Instance::new(position.to_array(), scale, yaw);
    match tilt {
        Some(tilt) => instance.with_tilt(tilt.to_array()),
        None => instance,
    }
}

enum CullVolume {
    Sphere([f32; 3], f32),
    Bounds([[f32; 3]; 2]),
}

impl CullVolume {
    fn of(placement: &Placement, model: &ObjectModel) -> Self {
        let atlas = match model.lods.as_slice() {
            [lod] => lod.vertical_billboard.as_ref(),
            _ => None,
        };
        match atlas {
            Some(atlas) => Self::Bounds(atlas.culling_bounds(
                placement.position,
                placement.yaw,
                placement.scale,
            )),
            None => Self::Sphere(
                placement.position.to_array(),
                model.radius * placement.scale,
            ),
        }
    }

    fn visible(&self, view: &CameraView) -> bool {
        match *self {
            Self::Sphere(center, radius) => view.sphere_visible(center, radius),
            Self::Bounds(bounds) => view.aabb_visible(bounds),
        }
    }

    fn visible_in(&self, frustum: &ViewFrustum) -> bool {
        match *self {
            Self::Sphere(center, radius) => frustum.sphere_visible(center, radius),
            Self::Bounds(bounds) => frustum.aabb_visible(bounds),
        }
    }
}

/// How far from the camera the original still draws a model outside the lot
/// that is played: at the best of its three draw distances, 200 times the
/// radius of the model and at least 100 metres.
fn draw_distance(mesh: &oh_render::preview::PreparedMesh, scale: f32) -> f32 {
    200. * (mesh.radius * scale).max(0.5)
}

/// Visibility and load state keyed by the authored instance ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectStatus {
    Loading,
    /// The memory had no room for the model. It is asked for again.
    Waiting(Arc<str>),
    Missing(Arc<str>),
    Hidden,
    Ready,
}

/// The states of a frame by placement. A town has thousands of placements, and
/// each pass sets the state of every one.
#[derive(Debug, Default)]
pub struct ObjectStates(Vec<(u32, ObjectStatus)>);

impl ObjectStates {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn values(&self) -> impl Iterator<Item = &ObjectStatus> {
        self.0.iter().map(|(_, state)| state)
    }

    /// The states in the order of the instance IDs.
    pub(super) fn in_order(mut self) -> Vec<(u32, ObjectStatus)> {
        self.0.sort_by_key(|&(id, _)| id);
        self.0
    }

    /// The state of the next placement.
    fn push(&mut self, id: u32, state: ObjectStatus) {
        self.0.push((id, state));
    }

    fn set(&mut self, placement: usize, state: ObjectStatus) {
        self.0[placement].1 = state;
    }

    fn is_hidden(&self, placement: usize) -> bool {
        self.0[placement].1 == ObjectStatus::Hidden
    }
}

#[cfg(test)]
impl FromIterator<(u32, ObjectStatus)> for ObjectStates {
    fn from_iter<T: IntoIterator<Item = (u32, ObjectStatus)>>(states: T) -> Self {
        Self(states.into_iter().collect())
    }
}

/// By instance ID, for tests. It walks the list, so frames go by placement.
impl std::ops::Index<&u32> for ObjectStates {
    type Output = ObjectStatus;

    fn index(&self, id: &u32) -> &ObjectStatus {
        let found = self.0.iter().find(|(own, _)| own == id);
        &found.expect("the object has a state").1
    }
}

/// One authored object with the transform passed to the vertex shader.
pub struct ObjectInstance {
    pub id: u32,
    pub model: Tgi,
    pub transform: Instance,
    placement_index: usize,
    /// Below one for a tree that fades near the camera and a model the world
    /// fades. Zero leaves only the shadow of a tree.
    opacity: f32,
    /// A tree that is about to disappear lets clicks through.
    clickable: bool,
    /// Share of the picture that is left beside a grown plant. At zero it only
    /// takes the clicks.
    picture: f32,
    /// A plant that has no picture. Its mesh is never drawn and takes the clicks
    /// as long as the grown plant is there.
    pictureless: bool,
    /// The light of a room shows no reflections.
    in_room: bool,
    distance: f32,
}

/// Placement index of a visible instance that lets clicks through.
pub(super) const UNCLICKABLE: usize = usize::MAX;

/// Objects with identical geometry detail and material bindings.
pub struct ObjectGroup {
    clock: Option<PosedClock>,
    meteor: bool,
    pub key: Tgi,
    pub lod: u32,
    pub instances: Vec<ObjectInstance>,
    lod_index: usize,
    distance: f32,
    surface: materials::Surface,
    colors: Vec<Option<TextureFrame>>,
    overlays: Vec<Option<TextureFrame>>,
    /// The maps of what the parts reflect.
    shines: Vec<Option<TextureFrame>>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TextureFrame {
    key: Tgi,
    index: usize,
    /// The values are light, not an sRGB colour.
    linear: bool,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct BatchKey {
    burned_glass: bool,
    sculpture: Option<(Tgi, bool, [u32; 4])>,
    video: Option<Tgi>,
    clock: Option<(u64, Tgi, usize)>,
    meteor: bool,
    mesh: Tgi,
    lod: u32,
    colors: Vec<Option<TextureFrame>>,
    overlays: Vec<Option<TextureFrame>>,
    /// The maps of what the parts reflect.
    shines: Vec<Option<TextureFrame>>,
    fullbright_placement: Option<Tgi>,
    /// The selected geometry state, if this LOD has it.
    geometry: Option<u32>,
    /// The selected material state, if parts of this LOD mix otherwise in it.
    material: Option<u32>,
}

impl BatchKey {
    fn without_shines(&self) -> Self {
        Self {
            shines: Vec::new(),
            ..self.clone()
        }
    }

    fn images(&self) -> impl Iterator<Item = TextureFrame> + '_ {
        let layers = self.overlays.iter().chain(&self.shines);
        self.colors.iter().chain(layers).flatten().copied()
    }

    fn fullbright_part(&self, lod: &ColorLod, index: usize) -> Option<PartFullBright> {
        let part = lod.fullbright(index, self.material)?;
        let image = self.colors.get(index).copied().flatten()?;
        let matches_placement = self.fullbright_placement == Some(image.key)
            && allows_fullbright_placement(lod, index, part.texture);
        (image.key == part.texture || matches_placement).then_some(part)
    }
}

fn allows_fullbright_placement(lod: &ColorLod, index: usize, source: Tgi) -> bool {
    source.type_id == types::TXTC && lod.placement_diffuse[index]
}

impl ObjectGroup {
    pub(super) fn uses_placement_diffuse(&self) -> bool {
        self.surface
            .diffuse
            .is_some_and(|key| self.colors.iter().flatten().any(|image| image.key == key))
    }

    fn batch_key(&self, model: &ObjectModel) -> BatchKey {
        let lod = &model.lods[self.lod_index];
        let material = self.surface.material.filter(|name| {
            lod.blend_states.iter().any(|state| state.0 == *name)
                || lod.fullbright_states.iter().any(|state| state.0 == *name)
                || (lod.diffuse_uses.states.iter()).any(|state| state.0 == *name)
                || (lod.glow.iter()).any(|glow| glow.states.iter().any(|state| state.0 == *name))
        });
        let fullbright_placement = self.surface.diffuse.filter(|&key| {
            self.colors.iter().enumerate().any(|(index, image)| {
                image.is_some_and(|image| image.key == key)
                    && lod.fullbright(index, material).is_some_and(|part| {
                        key != part.texture && allows_fullbright_placement(lod, index, part.texture)
                    })
            })
        });
        BatchKey {
            burned_glass: self.surface.burned_glass,
            sculpture: self.surface.sculpture,
            video: self.surface.video,
            meteor: self.meteor,
            clock: self
                .clock
                .as_ref()
                .map(|clock| (clock.guid, clock.rig, clock.palette.len())),
            mesh: lod.key,
            lod: self.lod,
            colors: self.colors.clone(),
            overlays: self.overlays.clone(),
            shines: self.shines.clone(),
            fullbright_placement,
            geometry: self
                .surface
                .geometry
                .filter(|name| lod.geometry_states.iter().any(|state| state.0 == *name)),
            material,
        }
    }
}

/// Ready draw batches and statuses from a nonblocking scene update.
#[derive(Default)]
pub struct ObjectFrame {
    /// Rendered levels containing a pending model or an unfinished LOD switch.
    pub(super) pending_levels: BTreeSet<u32>,
    /// A tree is changing its opacity, so the next frame differs without input.
    trees_fading: bool,
    /// The card has no room for more, so no image leaves the memory.
    card_full: bool,
    /// An object waits for the memory that drawn images leave.
    pub(super) waits_for_memory: bool,
    plants: plants::PlantFrame,
    pub groups: Vec<ObjectGroup>,
    pub objects: ObjectStates,
    pub missing_textures: BTreeMap<Tgi, Arc<str>>,
    models: BTreeMap<Tgi, media::FrameModel>,
    live_images: BTreeMap<TextureFrame, Arc<PreparedTexture>>,
    images: BTreeMap<Tgi, SceneImage>,
    designs: BTreeMap<Tgi, Arc<PreparedTexture>>,
    resident_images: BTreeMap<TextureFrame, u64>,
}

struct SceneImage {
    value: AssetRef<ObjectImage>,
    index: usize,
    next_frame: Option<Duration>,
}

#[derive(Clone)]
struct ImageRequest {
    handle: Handle<ObjectImage>,
    started: Option<Instant>,
}

#[cfg(test)]
thread_local! {
    /// How many crowns the rain of this thread has built.
    static CROWNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl ObjectFrame {
    /// Kinds of plants in view whose texture found no room in the memory.
    pub(super) fn plants_without_memory(&self) -> usize {
        self.plants.waiting_for_memory
    }

    pub(super) fn omitted_reflections(&self) -> impl Iterator<Item = u32> + '_ {
        self.groups
            .iter()
            .filter(|group| {
                !self.models[&group.key].lods[group.lod_index]
                    .mirror_parts
                    .is_empty()
            })
            .flat_map(|group| group.instances.iter().map(|instance| instance.id))
    }

    fn planned_image(&self, frame: TextureFrame) -> (u64, Option<Upload<'_>>) {
        if let Some(&bytes) = self.resident_images.get(&frame) {
            (bytes, None)
        } else if let Some(image) = self.live_images.get(&frame) {
            (image.srgb_upload_bytes(), Some((image, None)))
        } else if let Some(image) = self.designs.get(&frame.key) {
            (image.srgb_upload_bytes(), Some((image.as_ref(), None)))
        } else {
            let upload = self.images[&frame.key].value.frame(frame.index);
            (upload.0.srgb_upload_bytes(), Some(upload))
        }
    }

    pub(super) fn next_animation_frame(&self) -> Option<Duration> {
        self.images
            .values()
            .filter_map(|image| image.next_frame)
            .chain(
                (self.trees_fading || self.plants.pending()).then_some(Duration::from_millis(16)),
            )
            .min()
    }
}

/// The walls of the opened level that the view lowers.
#[derive(Clone)]
pub(super) struct LoweredWalls {
    pub level: u32,
    /// Walls with a lowered end.
    pub walls: BTreeMap<u32, [bool; 2]>,
    /// Those of them that slope down from an outer wall. Doors stay on these.
    pub from_outer: BTreeSet<u32>,
    /// The view lowers every wall of the level.
    pub all: bool,
}

/// A door whose wall is down in the window. Until its own answer comes it keeps what
/// it showed last.
#[derive(Clone, Copy)]
struct LiveDoor {
    stays: bool,
    answered: bool,
}

/// The doors that the game can keep in sight in live mode while their walls are down.
#[derive(Clone, Default)]
struct LiveDoors {
    /// Names the current answers. Zero while every door hides with its wall.
    rule: u64,
    /// The next frame is one of the window. Other views leave the doors alone.
    window: bool,
    doors: BTreeMap<u64, LiveDoor>,
}

impl LiveDoors {
    fn stays(&self, door: u64) -> bool {
        self.doors.get(&door).is_some_and(|door| door.stays)
    }
}

/// Object placements, shared resource leases, and stable LOD state for one lot.
#[derive(Clone)]
pub struct LotObjects {
    media: media::Bindings,
    clock_bindings: ClockBindings,
    materials: materials::Bindings,
    placements: Vec<Placement>,
    /// The trailing placements are the latest published catalog models.
    created_count: usize,
    /// The size of the lot in metres. What the world publishes beyond it
    /// belongs to the street.
    extent: [f32; 2],
    /// By object and number of the placement among those of the object: each
    /// plant of a group has one.
    authored_indices: BTreeMap<(u64, u32), usize>,
    authored_poses: BTreeMap<usize, Pose>,
    models: BTreeMap<Tgi, Handle<ObjectModel>>,
    /// Requested replacements survive culling while the previous LOD remains bound.
    switching_lods: BTreeMap<u32, usize>,
    images: BTreeMap<Tgi, ImageRequest>,
    plant_images: BTreeMap<Tgi, Handle<plants::PlantImage>>,
    lod_distance: f32,
    world_heading: f32,
    /// Walls of the objects hidden with lowered walls, by placement ID.
    wall_objects: WallObjects,
    /// Owners of the slots that saved placements stand in, by placement ID.
    saved_parents: BTreeMap<u32, u64>,
    /// The same for the placements the world publishes, `None` for one that left its slot.
    live_parents: BTreeMap<u32, Option<u64>>,
    /// How many rugs lie under each rug that lies on another one, and the
    /// revision of that order.
    rugs: (u64, BTreeMap<u64, u16>),
    /// The object in the player's hand, which stays in sight.
    held: Option<u64>,
    /// Build mode lowers walls around their doors and windows.
    build_mode: bool,
    live_doors: LiveDoors,
    /// Placement IDs of fence models that a gate stands in place of.
    gates: BTreeSet<u32>,
    /// Placement IDs of the pieces of modular stairs.
    stairs: BTreeSet<u32>,
    /// Placement IDs out of sight with the lowered walls.
    behind_walls: BTreeSet<u32>,
    focus_visible: bool,
    /// Whether trees out of view matter for what falls near the camera.
    rains: bool,
    lot_visible: [bool; 2],
    exterior_lod: bool,
    /// Every placement uses its most detailed LOD.
    force_high_lod: bool,
    tree_fading: TreeFading,
    /// Opacity of the trees that are not opaque, by placement ID.
    tree_opacity: BTreeMap<u32, f32>,
    /// Time of the last main frame.
    trees_faded_at: Option<Instant>,
    /// For the picture of a lot models near its camera stay solid, and trees take
    /// the opacity of the view at once instead of fading to it.
    for_picture: bool,
    /// The last draw left objects out for want of memory on the card.
    card_full: bool,
}

#[derive(Clone, Copy)]
struct FrameAssets<'a> {
    server: &'a AssetServer,
    gpu: Option<&'a LotObjectGpu>,
    now: Instant,
    /// Time since the last main frame. Shadow and probe frames keep every tree.
    fade: Option<Duration>,
    /// Where a mirror sees the scene from. The main camera still chooses the
    /// detail, so that no object changes between the two.
    reflected: Option<Vec3>,
}

/// The objects of one picture for each of the views that make it.
pub(super) struct ViewFrames {
    pub casters: Option<ObjectFrame>,
    pub main: ObjectFrame,
    pub reflections: Vec<mirrors::Reflection>,
    /// The glass that faces the main camera, also where something covers it.
    pub glass: Vec<MirrorGlass>,
}

impl LotObjects {
    /// Creates lot-relative placements with a distance for the first LOD transition.
    pub fn new(lot: &LotSpec, lod_distance: f32) -> Result<Self> {
        lot.validate()?;
        ensure!(
            lod_distance.is_finite() && lod_distance > 0.,
            "invalid LOD distance"
        );
        let mut result = Self {
            placements: Vec::new(),
            media: media::Bindings::default(),
            created_count: 0,
            extent: lot.size.map(|side| side as f32 * lot.cell_size),
            authored_indices: BTreeMap::new(),
            authored_poses: BTreeMap::new(),
            clock_bindings: ClockBindings::default(),
            materials: materials::Bindings::default(),
            models: BTreeMap::new(),
            switching_lods: BTreeMap::new(),
            images: BTreeMap::new(),
            plant_images: BTreeMap::new(),
            lod_distance,
            world_heading: 0.,
            wall_objects: WallObjects::default(),
            saved_parents: BTreeMap::new(),
            live_parents: BTreeMap::new(),
            rugs: Default::default(),
            held: None,
            build_mode: false,
            live_doors: LiveDoors::default(),
            gates: BTreeSet::new(),
            stairs: BTreeSet::new(),
            behind_walls: BTreeSet::new(),
            focus_visible: true,
            rains: false,
            lot_visible: [true; 2],
            exterior_lod: false,
            force_high_lod: false,
            tree_fading: TreeFading::default(),
            tree_opacity: BTreeMap::new(),
            trees_faded_at: None,
            for_picture: false,
            card_full: false,
        };
        result.extend_lot(lot, Vec3::ZERO, |id| id);
        Ok(result)
    }

    pub(super) fn apply_placement_appearance(
        &mut self,
        materials: &BTreeMap<u32, Tgi>,
        plants: &BTreeMap<u32, Tgi>,
    ) {
        for placement in &mut self.placements {
            placement.diffuse = materials.get(&placement.id).copied();
            if let Some(model) = plants.get(&placement.id) {
                placement.key = *model;
            }
        }
    }

    pub(super) fn scale_stilts(&mut self, scales: &BTreeMap<u32, f32>) {
        if scales.is_empty() {
            return;
        }
        for placement in &mut self.placements {
            if let Some(&factor) = scales.get(&placement.id) {
                placement.transform = placement.transform.with_vertical_scale(factor);
                placement.scale *= factor.max(1.);
            }
        }
    }

    pub(super) fn bind_native_ids(&mut self, ids: &BTreeMap<u32, u64>, hideable: &BTreeSet<u32>) {
        self.authored_indices.clear();
        let mut numbers = BTreeMap::new();
        for (index, placement) in self.placements.iter_mut().enumerate() {
            placement.native_id = ids.get(&placement.id).copied();
            if let Some(guid) = placement.native_id {
                // The first of a group of plants stands where its object does.
                let number = numbers.entry(guid).or_insert(0);
                self.authored_indices.insert((guid, *number), index);
                *number += 1;
            }
            placement.allow_hiding = hideable.contains(&placement.id);
        }
        self.materials
            .bind(self.placements.iter().filter_map(|p| p.native_id));
    }

    pub(super) fn pick_owner(&self, index: usize) -> Option<(u64, u32)> {
        let placement = self.placements.get(index)?;
        Some((placement.native_id.unwrap_or_default(), placement.level))
    }

    pub(super) fn index_of_guid(&self, guid: u64) -> Option<usize> {
        if guid == 0 {
            return None;
        }
        self.authored_indices.get(&(guid, 0)).copied().or_else(|| {
            let first = self.placements.len() - self.created_count;
            self.placements[first..]
                .iter()
                .position(|p| p.native_id == Some(guid))
                .map(|i| first + i)
        })
    }

    /// Inspect resident models without culling against the last camera or
    /// requesting another asset. Keep each model pinned through the callback.
    pub(super) fn visit_models(
        &self,
        mut visit: impl FnMut(Option<u64>, u32, Instance, &oh_render::preview::PreparedMesh),
    ) {
        for placement in &self.placements {
            let Some(handle) = self.models.get(&placement.key) else {
                continue;
            };
            if let AssetState::Ready(model) = handle.state() {
                if let Some(lod) = model.lods.get(placement.lod.unwrap_or_default()) {
                    visit(
                        placement.native_id,
                        placement.level,
                        placement.transform,
                        &lod.mesh,
                    );
                }
            }
        }
    }

    /// Whether a placement follows an object of the world outside the lot. The
    /// lot is complete without it, and it disappears in the distance.
    fn on_the_street(&self, index: usize) -> bool {
        let position = self.placements[index].position;
        let live = index >= self.placements.len() - self.created_count
            || self.authored_poses.contains_key(&index);
        let [width, depth] = self.extent;
        live && !((0. ..=width).contains(&position.x) && (0. ..=depth).contains(&position.z))
    }

    pub(super) fn set_focus_visibility(&mut self, visible: bool) {
        self.focus_visible = visible;
    }

    pub(super) fn set_rain(&mut self, falls: bool) {
        self.rains = falls;
    }

    pub(super) fn set_lot_visibility(&mut self, inside: bool, outside: bool) {
        self.lot_visible = [inside, outside];
    }

    /// Forgets what the view of the player and a passing fade hide.
    pub(super) fn show_for_picture(&mut self) {
        self.set_focus_visibility(true);
        self.set_lot_visibility(true, true);
        self.set_exterior_lod(false);
        self.set_faded_models(&[]);
        self.tree_opacity.clear();
        self.for_picture = true;
    }

    pub(super) fn set_exterior_lod(&mut self, shell: bool) {
        self.exterior_lod = shell;
    }

    /// Draws every placement with its most detailed LOD, as the game does
    /// for the active lot's objects when its texture setting asks for it.
    #[cfg(test)]
    pub(super) fn placements_len(&self) -> usize {
        self.placements.len()
    }

    #[cfg(test)]
    pub(super) fn created_transform_point(&self, index: usize, point: [f32; 3]) -> [f32; 3] {
        self.placements[index].transform.transform_point(point)
    }

    pub(super) fn set_force_high_lod(&mut self, force: bool) {
        self.force_high_lod = force;
    }

    /// Keep the original placement transform intact so clearing a highlight
    /// or the entire season restores the previous object on the next frame.
    pub(super) fn apply_weather(
        &self,
        frame: &mut ObjectFrame,
        weather: &oh_world::lot_weather::Snapshot,
    ) {
        let env = weather.environment;
        if weather.models.is_empty()
            && env.snow == 0.
            && env.foliage_color == 0.
            && env.leaf_loss == 0.
        {
            return;
        }
        let pictures = frame
            .groups
            .iter_mut()
            .flat_map(|group| &mut group.instances)
            .map(|instance| {
                let plant = instance.transform.uses_billboard_frames();
                (instance.placement_index, plant, &mut instance.transform)
            });
        let plants = frame
            .plants
            .instances
            .iter_mut()
            .map(|plant| (plant.placement_index, true, &mut plant.transform));
        for (placement_index, plant, transform) in pictures.chain(plants) {
            let placement = &self.placements[placement_index];
            let model = placement.native_id.and_then(|guid| {
                let index = weather
                    .models
                    .binary_search_by_key(&guid, |model| model.guid)
                    .ok()?;
                weather.models.get(index)
            });
            let color = if model.is_some_and(|m| m.highlight != 0) {
                [1.; 3]
            } else {
                [0.; 3]
            };
            let snow = if placement.in_room || model.is_some_and(|m| m.exclude_snow != 0) {
                0.
            } else {
                env.snow
            };
            let weights = if plant {
                [snow, env.leaf_loss, env.foliage_color]
            } else {
                [snow, 0., 0.]
            };
            *transform = transform.with_weather(color, weights);
        }
    }

    /// An attached particle group uses the same light anchor across all
    /// sprites and LODs, even when only the effect is inside the frustum.
    pub(super) fn particle_light_anchor(
        &self,
        owner: u64,
    ) -> Result<(u32, [f32; 3]), &'static str> {
        let placement = self
            .placements
            .iter()
            .find(|p| p.native_id == Some(owner))
            .ok_or("missing-placement")?;
        let handle = self.models.get(&placement.key).ok_or("loading")?;
        let model = match handle.state() {
            AssetState::Loading => return Err("loading"),
            AssetState::Failed(_) => return Err("missing-model"),
            AssetState::Ready(model) => model,
        };
        let lod = model.lods.first().ok_or("missing-lod")?;
        Ok((
            placement.level,
            placement.transform.transform_point(lod.mesh.center),
        ))
    }

    /// The bounds centre becomes available when the model finishes loading. Keep
    /// one rig across LOD changes, and refresh it after a lighting message.
    pub(super) fn apply_interior_light(
        &mut self,
        frame: &mut ObjectFrame,
        rooms: &LightmapRooms,
        source: &SolverLightmaps<'_>,
    ) {
        for instance in frame
            .groups
            .iter_mut()
            .flat_map(|group| &mut group.instances)
        {
            let placement = &mut self.placements[instance.placement_index];
            if !placement.in_room
                || instance.transform.uses_billboard_frames()
                || instance.transform.is_meteor_shadow()
            {
                continue;
            }
            let level = placement.level;
            let Some(generation) = source.generation(level) else {
                continue;
            };
            if placement.light_generation != Some(generation) {
                let p = placement.position;
                let Some(room) = rooms.floor(level, [p.x, p.z]) else {
                    continue;
                };
                let model = &frame.models[&instance.model];
                let center = placement
                    .transform
                    .transform_point(model.lods[0].mesh.center);
                placement.transform =
                    match source.object_light(level, room, center, placement.native_id) {
                        Some(light) => placement.transform.with_object_light(
                            light.ambient,
                            light.direct,
                            light.direction,
                        ),
                        None => placement.transform.with_interior_light(DEFAULT_AMBIENT),
                    };
                placement.light_generation = Some(generation);
            }
            instance.transform = placement.transform;
        }
    }

    /// Points the instances outdoors at the lamps that light them, which `list`
    /// collects for the scene. A placement looks for its lamps again once it
    /// moved or a light outdoors changed.
    pub(super) fn apply_outdoor_lamps(
        &mut self,
        frame: &mut ObjectFrame,
        source: &SolverLightmaps<'_>,
        outdoors: &OutdoorLights,
        list: &mut Vec<ObjectLamp>,
    ) {
        for instance in (frame.groups.iter_mut()).flat_map(|group| &mut group.instances) {
            let placement = &mut self.placements[instance.placement_index];
            if placement.in_room
                || instance.transform.uses_billboard_frames()
                || instance.transform.is_meteor_shadow()
            {
                continue;
            }
            if placement.light_generation != Some(outdoors.change) {
                let model = &frame.models[&instance.model];
                let mesh = &model.lods[0].mesh;
                let center = placement.transform.transform_point(mesh.center);
                let lit = mesh.takes_lamps && source.outdoors(placement.level, center);
                placement.lamps = match lit {
                    true => outdoor_lamps(outdoors.near(center), center, false),
                    false => Vec::new(),
                };
                placement.light_generation = Some(outdoors.change);
            }
            let span = add_lamps(list, &placement.lamps);
            instance.transform = instance.transform.with_lamps(span);
        }
    }

    /// Lights the pictures of trees outdoors at night by the light maps of the world,
    /// as the original does. It gives them no list of lamps.
    pub(super) fn apply_lamp_tiles(&self, frame: &mut ObjectFrame, tiles: &LampTiles) {
        for instance in (frame.groups.iter_mut()).flat_map(|group| &mut group.instances) {
            let placement = &self.placements[instance.placement_index];
            if placement.in_room || !instance.transform.uses_billboard_frames() {
                continue;
            }
            let [x, _, z] = placement.transform.transform_point([0.; 3]);
            if let Some(tile) = tiles.at([x, z]) {
                instance.transform = instance.transform.with_lamp_tile(tile);
            }
        }
    }

    /// Marks placements hidden with lowered walls.
    pub(super) fn set_wall_objects(&mut self, walls: WallObjects) {
        self.wall_objects = walls;
    }

    /// Reads how a created product touches its walls, once per product.
    pub(super) fn learn_wall_object(
        &mut self,
        product: Tgi,
        read: impl FnOnce() -> Option<Contact>,
    ) {
        self.wall_objects.learn(product, read);
    }

    /// Binds saved placements to the objects whose slots they stand in.
    pub(super) fn set_saved_parents(&mut self, parents: BTreeMap<u32, u64>) {
        self.saved_parents = parents;
    }

    pub(super) fn set_held(&mut self, guid: u64) {
        self.held = (guid != 0).then_some(guid);
    }

    pub(super) fn set_build_mode(&mut self, build: bool) {
        self.build_mode = build;
    }

    pub(super) fn build_mode(&self) -> bool {
        self.build_mode
    }

    /// See [`super::viewer::OpenLot::set_live_doors`].
    pub(super) fn set_live_doors(&mut self, rule: Option<u64>, answers: &[(u64, bool)]) {
        let live = &mut self.live_doors;
        live.window = rule.is_some();
        let Some(rule) = rule else {
            return;
        };
        if live.rule != rule {
            live.rule = rule;
            live.doors
                .values_mut()
                .for_each(|door| door.answered = false);
        }
        for &(guid, stays) in answers {
            // The wall of a door without an entry is up again.
            if let Some(door) = live.doors.get_mut(&guid) {
                *door = LiveDoor {
                    stays,
                    answered: true,
                };
            }
        }
    }

    /// See [`super::viewer::OpenLot::waiting_doors`].
    pub(super) fn waiting_doors(&self) -> impl Iterator<Item = u64> + '_ {
        (self.live_doors.doors.iter())
            .filter(|(_, door)| !door.answered)
            .map(|(&guid, _)| guid)
    }

    /// Hides the marked wall objects whose walls have a lowered end, and everything in
    /// their slots. Walls on the levels below stay up, and so do the objects on them.
    pub(super) fn set_lowered_walls(&mut self, walls: Option<LoweredWalls>) {
        self.behind_walls = match walls {
            Some(walls) => self.hidden_with_walls(&walls),
            None => {
                if self.live_doors.window {
                    self.live_doors.doors.clear();
                }
                BTreeSet::new()
            }
        };
    }

    #[cfg(test)]
    pub(super) fn walls_of_guid(&self, guid: u64) -> Option<Vec<u32>> {
        let id = self.placements[self.index_of_guid(guid)?].id;
        Some(self.wall_objects.get(id)?.walls.clone())
    }

    fn is_held(&self, placement: &Placement) -> bool {
        self.held.is_some() && self.held == placement.native_id
    }

    /// `door_stays` tells that live mode keeps the placement, a door, in sight.
    fn behind_lowered_wall(
        &self,
        placement: &Placement,
        lowered: &LoweredWalls,
        door_stays: bool,
    ) -> bool {
        if lowered.level != placement.level || self.is_held(placement) {
            return false;
        }
        let Some(behind) = self.wall_objects.get(placement.id) else {
            return false;
        };
        let door = behind.fills == Some(Fills::Door);
        let stays = (self.build_mode && behind.fills.is_some()) || (door && door_stays);
        let hides =
            |wall| lowered.walls.contains_key(wall) && !(door && lowered.from_outer.contains(wall));
        (behind.low_wall && lowered.all) || (!stays && behind.walls.iter().any(hides))
    }

    /// The owner of the slot a placement stands in.
    fn parent(&self, id: u32) -> Option<u64> {
        match self.live_parents.get(&id) {
            Some(live) => *live,
            None => self.saved_parents.get(&id).copied(),
        }
    }

    /// The door that `placement` is, if its wall is down in the window and its rooms or
    /// the scripts can keep it in sight.
    fn live_door(&self, placement: &Placement, lowered: &LoweredWalls) -> Option<(u64, LiveDoor)> {
        let live = &self.live_doors;
        if !live.window || live.rule == 0 || lowered.level != placement.level {
            return None;
        }
        let behind = self.wall_objects.get(placement.id)?;
        if behind.fills != Some(Fills::Door)
            || !(behind.walls.iter()).any(|wall| lowered.walls.contains_key(wall))
        {
            return None;
        }
        let guid = placement.native_id?;
        let known = live.doors.get(&guid).copied();
        Some((
            guid,
            known.unwrap_or_else(|| LiveDoor {
                stays: !self.behind_walls.contains(&placement.id),
                answered: false,
            }),
        ))
    }

    /// Placements out of sight with the lowered walls: the wall objects themselves, what
    /// stands in their slots, and so on down.
    fn hidden_with_walls(&mut self, lowered: &LoweredWalls) -> BTreeSet<u32> {
        let mut hidden = BTreeSet::new();
        let mut owners = BTreeSet::new();
        let mut attached = Vec::new();
        let mut doors = BTreeMap::new();
        for placement in &self.placements {
            let door = self.live_door(placement, lowered);
            doors.extend(door);
            let stays = match (door, placement.native_id) {
                (Some((_, door)), _) => door.stays,
                (None, Some(guid)) => !self.live_doors.window && self.live_doors.stays(guid),
                (None, None) => false,
            };
            if self.behind_lowered_wall(placement, lowered, stays) {
                hidden.insert(placement.id);
                owners.extend(placement.native_id);
            } else if let Some(parent) = self.parent(placement.id) {
                if !self.is_held(placement) {
                    attached.push((placement.id, placement.native_id, parent));
                }
            }
        }
        if self.live_doors.window {
            self.live_doors.doors = doors;
        }
        loop {
            let before = hidden.len();
            for &(id, native_id, parent) in &attached {
                if owners.contains(&parent) && hidden.insert(id) {
                    owners.extend(native_id);
                }
            }
            if hidden.len() == before {
                return hidden;
            }
        }
    }

    pub(super) fn set_gates(&mut self, ids: BTreeSet<u32>) {
        self.gates = ids;
    }

    pub(super) fn set_stairs(&mut self, ids: BTreeSet<u32>) {
        self.stairs = ids;
    }

    /// Adds a tree near the camera that the view leaves out, for its crown
    /// keeps the rain out all the same.
    fn cover_with_plant(
        &self,
        plants: &mut plants::PlantFrame,
        placement_index: usize,
        model: &ObjectModel,
        eye: Vec3,
        gpu: Option<&LotObjectGpu>,
    ) {
        let placement = &self.placements[placement_index];
        let crown = match model.lods.as_slice() {
            [lod] => lod.vertical_billboard.as_ref().zip(Some(lod.key)),
            _ => None,
        };
        let Some(((atlas, kind), gpu)) = crown.zip(gpu) else {
            return;
        };
        let Some(grown) = &atlas.grown else {
            return;
        };
        let bounds = atlas.culling_bounds(placement.position, placement.yaw, placement.scale);
        if self.materials.suppressed(placement.native_id)
            || plants.shows(placement_index)
            || !PrecipitationDraw::covers(eye.to_array(), bounds)
        {
            return;
        }
        let distance = eye.distance(placement.position);
        let closeness = self.tree_fading.closeness(atlas.plant_type, distance);
        match gpu.plant_state(kind) {
            _ if closeness <= 0. => {}
            PlantState::Ready => plants.instances.push(PlantInstance {
                kind,
                placement_index,
                distance,
                transform: placement.transform,
                portions: grown.portions(closeness).0,
                opacity: 1.,
                out_of_view: true,
            }),
            state => plants.want(kind, grown, (distance, false), state),
        }
    }

    /// Adds a level sheet for every tree crown and stair piece near the
    /// camera: the objects that keep rain out. A grown tree does so with its
    /// own leaves. The picture of another is one upright rectangle, which
    /// covers nothing, so its crown is a disc over its box.
    pub(super) fn rain_sheets(
        &self,
        frame: &ObjectFrame,
        eye: [f32; 3],
        sheets: &mut Vec<[[f32; 3]; 3]>,
    ) {
        let mut fan = |corners: &[[f32; 3]]| {
            let [low, high] = [f32::min, f32::max].map(|pick| {
                (corners.iter().copied())
                    .reduce(|a, b| std::array::from_fn(|axis| pick(a[axis], b[axis])))
                    .unwrap_or(eye)
            });
            if PrecipitationDraw::covers(eye, [low, high]) {
                let pairs = corners[1..].windows(2);
                sheets.extend(pairs.map(|pair| [corners[0], pair[0], pair[1]]));
            }
        };
        let grown: BTreeSet<_> = (frame.plants.instances.iter())
            .filter(|plant| !plant.portions.is_empty())
            .map(|plant| plant.placement_index)
            .collect();
        for (index, placement) in self.placements.iter().enumerate() {
            if self.materials.suppressed(placement.native_id) || grown.contains(&index) {
                continue;
            }
            let Some(model) = frame.models.get(&placement.key) else {
                continue;
            };
            let crown = match model.lods.as_slice() {
                [lod] => lod.vertical_billboard.as_ref(),
                _ => None,
            };
            if let Some(crown) = crown {
                // Most trees of a town are far from the rain the camera sees.
                let around =
                    crown.culling_bounds(placement.position, placement.yaw, placement.scale);
                if !PrecipitationDraw::covers(eye, around) {
                    continue;
                }
                #[cfg(test)]
                CROWNS.with(|crowns| crowns.set(crowns.get() + 1));
                // The box of the tree itself: one round the turned tree is wider.
                let [low, high] = crown.culling_bounds(Vec3::ZERO, 0., placement.scale);
                let [x, z] = [0, 2].map(|axis| [low[axis], high[axis]]);
                let turned = Instance::new(placement.position.to_array(), 1., placement.yaw);
                fan(&std::array::from_fn::<_, CROWN_CORNERS, _>(|corner| {
                    let (sin, cos) = (corner as f32 / CROWN_CORNERS as f32 * TAU).sin_cos();
                    let at = |[low, high]: [f32; 2], side| (low + high + side * (high - low)) / 2.;
                    turned.transform_point([at(x, cos), high[1], at(z, sin)])
                }));
            } else if self.stairs.contains(&placement.id) {
                let mut points = (model.lods.iter().take(1))
                    .flat_map(|lod| &lod.mesh.vertices)
                    .map(|vertex| Vec3::from_array(vertex.position));
                let Some(first) = points.next() else {
                    continue;
                };
                let (low, high) = points.fold((first, first), |(low, high), at| {
                    (low.min(at), high.max(at))
                });
                let corners = [
                    [low.x, low.z],
                    [high.x, low.z],
                    [high.x, high.z],
                    [low.x, high.z],
                ];
                fan(&corners.map(|[x, z]| placement.transform.transform_point([x, high.y, z])));
            }
        }
    }

    /// The models of the lot with their storeys and places.
    #[cfg(test)]
    pub(super) fn placed(&self) -> Vec<(Tgi, u32, [f32; 3], f32)> {
        (self.placements.iter())
            .map(|p| (p.key, p.level, p.position.to_array(), p.yaw))
            .collect()
    }

    /// Takes the saved placements of the rebuilt lot. Models, images and the
    /// state that the frames set stay, so nothing leaves the picture to load
    /// again. The created tail comes back with the next frame.
    pub(super) fn replace_saved(&mut self, mut new: Self) {
        let place = |p: &Placement| (p.native_id, p.key, p.position.to_array().map(f32::to_bits));
        let shown: BTreeMap<_, _> = (self.placements.iter())
            .map(|p| (place(p), (p.id, p.lod)))
            .collect();
        let mut ids = BTreeMap::new();
        for placement in &mut new.placements {
            if let Some(&(id, lod)) = shown.get(&place(placement)) {
                placement.lod = lod;
                ids.insert(id, placement.id);
            }
        }
        self.switching_lods = std::mem::take(&mut self.switching_lods)
            .into_iter()
            .filter_map(|(id, lod)| Some((*ids.get(&id)?, lod)))
            .collect();
        self.tree_opacity = std::mem::take(&mut self.tree_opacity)
            .into_iter()
            .filter_map(|(id, opacity)| Some((*ids.get(&id)?, opacity)))
            .collect();
        new.wall_objects.remember(&mut self.wall_objects);
        self.placements = new.placements;
        self.created_count = 0;
        self.authored_indices = new.authored_indices;
        self.authored_poses.clear();
        self.wall_objects = new.wall_objects;
        self.saved_parents = new.saved_parents;
        self.live_parents.clear();
        self.gates = new.gates;
        self.stairs = new.stairs;
        self.behind_walls.clear();
        self.materials.replace_owners(new.materials);
    }

    /// The dynamically published tail has its own lifetime. Discard
    /// saved placements when the lot manager has removed the building.
    pub(super) fn clear_saved_placements(&mut self) {
        let end = self.placements.len().saturating_sub(self.created_count);
        self.placements.drain(..end);
        self.wall_objects.clear();
        self.saved_parents.clear();
        self.live_doors.doors.clear();
        self.switching_lods.clear();
    }

    pub(super) fn set_clock_poses(&mut self, poses: &[ClockPose]) {
        self.clock_bindings.set(poses);
    }

    pub(super) fn apply_particle_jet_rates(
        &self,
        frame: &mut ObjectFrame,
        read: &super::viewer::ParticleJetReader<'_>,
    ) {
        for group in &mut frame.groups {
            if group.meteor
                || frame.models[&group.key].lods[group.lod_index]
                    .particle_jets
                    .is_empty()
            {
                continue;
            }
            for object in &mut group.instances {
                let placement = &self.placements[object.placement_index];
                let (seconds, control) = read(placement.native_id.unwrap_or_default());
                object.transform = object.transform.with_particle_jet(seconds, control);
            }
        }
    }

    pub(super) fn set_tree_fading(&mut self, fading: TreeFading) {
        self.tree_fading = fading;
    }

    /// ID, category, position and box width along world X of every loaded tree.
    #[cfg(test)]
    pub(super) fn trees(&self) -> Vec<(u32, oh_formats::speedtree::PlantType, Vec3, f32)> {
        let tree = |placement: &Placement| {
            let AssetState::Ready(model) = self.models.get(&placement.key)?.state() else {
                return None;
            };
            let atlas = model.lods[0].vertical_billboard.as_ref()?;
            Some((
                placement.id,
                atlas.plant_type,
                placement.position,
                atlas.width(placement.yaw + self.world_heading, placement.scale),
            ))
        };
        self.placements.iter().filter_map(tree).collect()
    }

    /// Placement ID and owner.
    #[cfg(test)]
    pub(super) fn owner(&self, index: usize) -> Option<(u32, u64)> {
        let placement = &self.placements[index];
        Some((placement.id, placement.native_id?))
    }

    pub(super) fn tree_fading(&self) -> TreeFading {
        self.tree_fading
    }

    /// Placement IDs and positions of the loaded plants that have no picture, the
    /// densest last.
    #[cfg(test)]
    pub(super) fn plants_without_picture(&self) -> Vec<(u32, Vec3)> {
        let bare = |placement: &Placement| {
            let state = self.models.get(&placement.key).map(Handle::state);
            let Some(AssetState::Ready(model)) = state else {
                return None;
            };
            let lod = &model.lods[0];
            let plant = lod.vertical_billboard.as_ref()?;
            let plant = plant.frames.is_empty().then_some(lod.mesh.vertices.len())?;
            Some((plant, (placement.id, placement.position)))
        };
        let mut plants: Vec<_> = self.placements.iter().filter_map(bare).collect();
        plants.sort_by_key(|&(density, _)| density);
        plants.into_iter().map(|(_, plant)| plant).collect()
    }

    #[cfg(test)]
    pub(super) fn tree_opacity(&self, id: u32) -> f32 {
        self.tree_opacity.get(&id).copied().unwrap_or(1.)
    }

    pub(super) fn set_world_heading(&mut self, heading: f32) {
        self.world_heading = heading;
    }

    /// Notes how many objects the last draw left out for want of memory on the
    /// card. Their images stay with the CPU.
    pub(super) fn set_left_out(&mut self, objects: usize) {
        self.card_full = objects > 0;
    }

    pub(super) fn release_probe_resources(&mut self) {
        self.models.clear();
        self.images.clear();
    }

    pub(crate) fn set_neighborhood_lots<'a>(
        &mut self,
        lots: impl Iterator<Item = (&'a LotSpec, Vec3)>,
    ) {
        self.placements.clear();
        self.created_count = 0;
        self.authored_indices.clear();
        self.authored_poses.clear();
        self.tree_opacity.clear();
        let mut ids = 1..;
        for (lot, origin) in lots {
            self.extend_lot(lot, origin, |_| ids.next().unwrap());
        }
        let models: BTreeSet<_> = self.placements.iter().map(|object| object.key).collect();
        self.models.retain(|key, _| models.contains(key));
    }

    fn extend_lot(
        &mut self,
        lot: &LotSpec,
        origin: Vec3,
        mut placement_id: impl FnMut(u32) -> u32,
    ) {
        let elevations: BTreeMap<_, _> = lot
            .levels
            .iter()
            .map(|level| (level.id, level.elevation))
            .collect();
        self.placements.extend(lot.objects.iter().map(|object| {
            let mut position = origin + Vec3::from_array(object.position);
            position.y += elevations[&object.level];
            Placement {
                native_id: None,
                allow_hiding: false,
                id: placement_id(object.id),
                level: object.level,
                in_room: object.room.is_some(),
                light_generation: None,
                lamps: Vec::new(),
                key: object.model.0,
                position,
                scale: object.scale,
                yaw: object.yaw,
                tilt: object.tilt.map(Quat::from_array),
                rug: 0,
                transform: placement_instance(
                    position,
                    object.scale,
                    object.yaw,
                    object.tilt.map(Quat::from_array),
                ),
                lod: None,
                diffuse: None,
            }
        }));
    }

    /// Queues new resources, reports missing ones, and groups visible instances.
    pub fn update(&mut self, server: &AssetServer, view: &CameraView) -> ObjectFrame {
        self.update_levels(server, view, None)
    }

    /// Updates the frame using only the selected authored levels when provided.
    pub fn update_levels(
        &mut self,
        server: &AssetServer,
        view: &CameraView,
        levels: Option<&[u32]>,
    ) -> ObjectFrame {
        self.update_at(server, view, levels, Instant::now())
    }

    pub(super) fn update_at(
        &mut self,
        server: &AssetServer,
        view: &CameraView,
        levels: Option<&[u32]>,
        now: Instant,
    ) -> ObjectFrame {
        self.update_views(server, (view, None, None), levels, now, None)
            .main
    }

    /// Updates the batches of the main view, of the light that `frustum` belongs
    /// to and, if `reflect` is set, of the mirrors that the main view sees. It
    /// names the glass known to be hidden. They have one image request lifetime.
    pub(super) fn update_views(
        &mut self,
        server: &AssetServer,
        (view, frustum, reflect): (&CameraView, Option<&ViewFrustum>, Option<&[MirrorGlass]>),
        levels: Option<&[u32]>,
        now: Instant,
        gpu: Option<&LotObjectGpu>,
    ) -> ViewFrames {
        let eye = Vec3::from_array(view.eye());
        let heading = Quat::from_rotation_y(self.world_heading);
        let in_world =
            |view: &CameraView| (heading * Vec3::from_array(view.direction())).to_array();
        let direction = in_world(view);
        let assets = FrameAssets {
            server,
            gpu,
            now,
            fade: None,
            reflected: None,
        };
        let shadow = frustum.map(|frustum| {
            self.update_visible(assets, eye, Some(direction), levels, |volume| {
                volume.visible_in(frustum)
            })
        });
        let faded_at = self.trees_faded_at.replace(now).unwrap_or(now);
        let main_assets = FrameAssets {
            fade: Some(if self.for_picture {
                Duration::MAX
            } else {
                now.saturating_duration_since(faded_at)
            }),
            ..assets
        };
        let (main, mut images) =
            self.update_visible(main_assets, eye, Some(direction), levels, |volume| {
                volume.visible(view)
            });
        let casters = shadow.map(|(frame, shadow_images)| {
            images.extend(shadow_images);
            frame
        });
        let (glass, planes) = reflect
            .map(|hidden| main.mirrors(&self.placements, view, hidden))
            .unwrap_or_default();
        let reflections = planes.into_iter().filter_map(|plane| {
            let mirrored = plane.seen_by(view)?;
            let assets = FrameAssets {
                reflected: Some(mirrored.eye().into()),
                ..assets
            };
            let (frame, reflected_images) =
                self.update_visible(assets, eye, Some(in_world(&mirrored)), levels, |volume| {
                    volume.visible(&mirrored)
                });
            images.extend(reflected_images);
            Some(plane.showing(mirrored, frame))
        });
        let reflections = reflections.collect();
        self.images.retain(|key, _| images.contains(key));
        ViewFrames {
            casters,
            main,
            reflections,
            glass,
        }
    }

    /// Groups all authored levels visible from the six faces of a shared probe origin.
    pub(super) fn update_probe(
        &mut self,
        server: &AssetServer,
        views: &[CameraView; 6],
        gpu: &LotObjectGpu,
    ) -> ObjectFrame {
        let (frame, active_images) = self.update_visible(
            FrameAssets {
                server,
                gpu: Some(gpu),
                now: Instant::now(),
                fade: None,
                reflected: None,
            },
            Vec3::from_array(views[0].eye()),
            None,
            None,
            |volume| views.iter().any(|view| volume.visible(view)),
        );
        self.images.retain(|key, _| active_images.contains(key));
        frame
    }

    /// Leaves the instances that one face of the probe sees.
    pub(super) fn keep_visible(&self, frame: &mut ObjectFrame, view: &CameraView) {
        let models = &frame.models;
        frame.groups.retain_mut(|group| {
            let model = &models[&group.key];
            group.instances.retain(|instance| {
                let placement = &self.placements[instance.placement_index];
                CullVolume::of(placement, model).visible(view)
            });
            !group.instances.is_empty()
        });
    }

    fn update_visible(
        &mut self,
        assets: FrameAssets<'_>,
        eye: Vec3,
        world_direction: Option<[f32; 3]>,
        levels: Option<&[u32]>,
        visible: impl Fn(CullVolume) -> bool,
    ) -> (ObjectFrame, BTreeSet<Tgi>) {
        let mut frame = ObjectFrame {
            designs: self.materials.images.clone(),
            card_full: self.card_full,
            ..Default::default()
        };
        let server = assets.server;
        self.media.prepare(server, &mut frame);
        let mut distances: BTreeMap<Tgi, f32> = BTreeMap::new();
        // The plants of a group are neighbours and have one model.
        let mut known = None;
        for placement in self.placements.iter().filter(|placement| {
            if known == Some(placement.key) {
                return false;
            }
            let missing = !self.models.contains_key(&placement.key)
                && !frame.models.contains_key(&placement.key);
            known = (!missing).then_some(placement.key);
            missing
        }) {
            distances
                .entry(placement.key)
                .and_modify(|distance| {
                    *distance = distance.min(eye.distance(placement.position));
                })
                .or_insert_with(|| eye.distance(placement.position));
        }
        let mut pending: Vec<_> = distances.into_iter().collect();
        pending.sort_by(|a, b| a.1.total_cmp(&b.1));
        for (key, distance) in pending {
            self.models
                .insert(key, server.load_at_distance(key, distance));
        }
        let mut missing_models = BTreeMap::new();
        for (&key, handle) in &mut self.models {
            server.renew(handle);
            match handle.state() {
                AssetState::Loading => {}
                AssetState::Failed(error) => {
                    let status = if handle.is_refused() {
                        ObjectStatus::Waiting(error)
                    } else {
                        ObjectStatus::Missing(error)
                    };
                    missing_models.insert(key, status);
                }
                AssetState::Ready(model) => {
                    frame
                        .models
                        .entry(key)
                        .or_insert(media::FrameModel::Catalog(model));
                }
            }
        }
        frame.objects.0.reserve(self.placements.len());
        let mut grouped = BTreeMap::new();
        let mut tree_opacity = std::mem::take(&mut self.tree_opacity);
        // The plants of a group are neighbours and have one model.
        let mut last = None;
        for (placement_index, placement) in self.placements.iter().enumerate() {
            let (_, model) = *last.insert(
                last.filter(|&(key, _)| key == placement.key)
                    .unwrap_or_else(|| (placement.key, frame.models.get(&placement.key))),
            );
            let primary = if model.is_some() {
                PrimaryModel::Assigned {
                    geometry_ready: true,
                }
            } else if missing_models.contains_key(&placement.key) {
                PrimaryModel::Failed
            } else {
                PrimaryModel::Loading
            };
            let node = ModelNode {
                primary: Some(primary),
                ..ModelNode::default()
            };
            let street = self.on_the_street(placement_index);
            if node.blocks_lot() && !street {
                frame.pending_levels.insert(placement.level);
            }
            let faded = self.materials.opacity(placement.native_id);
            let status = if levels.is_some_and(|levels| !levels.contains(&placement.level))
                || self.behind_walls.contains(&placement.id)
                || self.gates.contains(&placement.id)
                || (!self.focus_visible && placement.allow_hiding)
                || !self.lot_visible[usize::from(!placement.in_room)]
                || self.materials.suppressed(placement.native_id)
                // The one per cent of its colour that is left cannot be seen.
                || faded <= SHADOWLESS
            {
                ObjectStatus::Hidden
            } else if let Some(model) = model {
                let distance = eye.distance(placement.position);
                let volume = || CullVolume::of(placement, model);
                let (mut opacity, mut clickable) = (1., true);
                let mut far_away = 1.;
                let mut picture = 1.;
                let atlas = match model.lods.as_slice() {
                    [lod] => lod.vertical_billboard.as_ref(),
                    _ => None,
                };
                let kind = model.lods[0].key;
                if let Some(atlas) = atlas {
                    // Trees out of view fade too, so none appears half-faded.
                    let by_distance = || {
                        let heading = placement.yaw + self.world_heading;
                        self.tree_fading.by_distance(
                            atlas.plant_type,
                            eye,
                            placement.position,
                            || atlas.width(heading, placement.scale),
                        )
                    };
                    let fade = (assets.fade).and_then(|elapsed| Some((elapsed, by_distance()?)));
                    if let Some((elapsed, by_distance)) = fade {
                        let current = tree_opacity.remove(&placement.id).unwrap_or(1.);
                        let step = self.tree_fading.step(current, by_distance, elapsed);
                        opacity = step.opacity;
                        clickable = step.clickable;
                        frame.trees_fading |= step.moving;
                        if opacity < 1. {
                            tree_opacity.insert(placement.id, opacity);
                        }
                    }
                    // The camera of a picture stands off by the size of the lot. What
                    // the original leaves out there is unknown, so nothing is.
                    if !self.for_picture {
                        far_away = self.tree_fading.far_away(atlas.plant_type, distance);
                        opacity *= far_away;
                    }
                } else if let Some(fade) = model.fade.as_ref().filter(|fade| {
                    assets.fade.is_some()
                        && !self.for_picture
                        && (fade.range != FadeRange::Unset || self.stairs.contains(&placement.id))
                }) {
                    opacity = self.tree_fading.by_boxes(fade, placement.in_model(eye));
                    clickable = opacity >= tree_fade::UNCLICKABLE;
                }
                // A meteor can project into view even from outside the camera volume.
                // Probe captures have no dynamic shadow map of their own.
                let meteor = placement.transform.is_meteor_shadow();
                let far = far_away <= 0.
                    || street
                        && atlas.is_none()
                        && !meteor
                        && distance > draw_distance(&model.lods[0].mesh, placement.scale);
                if (meteor && world_direction.is_some()) || (!meteor && !far && visible(volume())) {
                    // Shadow and probe frames keep the pictures.
                    let grown = atlas
                        .filter(|_| assets.fade.is_some())
                        .and_then(|atlas| Some((atlas, atlas.grown.as_ref()?, assets.gpu?)));
                    let mut plant_status = if assets.gpu.is_some() {
                        ObjectStatus::Hidden
                    } else {
                        ObjectStatus::Missing("no baked vertical billboard".into())
                    };
                    if let Some((atlas, grown, gpu)) = grown {
                        let closeness = self.tree_fading.closeness(atlas.plant_type, distance);
                        match gpu.plant_state(kind) {
                            _ if closeness <= 0. => {}
                            PlantState::Ready => {
                                let (portions, share) = grown.portions(closeness);
                                picture = share;
                                plant_status = ObjectStatus::Ready;
                                frame.plants.instances.push(PlantInstance {
                                    kind,
                                    placement_index,
                                    distance,
                                    transform: placement.transform,
                                    portions,
                                    opacity: opacity * faded,
                                    out_of_view: false,
                                });
                            }
                            state => {
                                if state == PlantState::Waiting {
                                    plant_status = ObjectStatus::Loading;
                                }
                                frame.plants.want(kind, grown, (distance, true), state);
                            }
                        }
                    }
                    if atlas.is_some_and(|atlas| atlas.frames.is_empty()) {
                        if plant_status == ObjectStatus::Ready {
                            add_to_group(
                                &mut grouped,
                                None,
                                model,
                                0,
                                distance,
                                self.surface(placement, kind),
                                ObjectInstance {
                                    id: placement.id,
                                    model: placement.key,
                                    transform: placement.transform,
                                    placement_index,
                                    opacity: opacity * faded,
                                    clickable,
                                    picture: 0.,
                                    pictureless: true,
                                    in_room: placement.in_room,
                                    distance,
                                },
                            );
                        }
                        frame.objects.push(placement.id, plant_status);
                        continue;
                    }
                    let lod = if self.exterior_lod {
                        model.lods.len() - 1
                    } else if self.force_high_lod && !street {
                        0
                    } else {
                        select_lod(
                            placement.lod,
                            model.lods.len(),
                            |index| model.lods[index].distances,
                            distance / placement.scale,
                            self.lod_distance,
                        )
                    };
                    let transform = if let Some(atlas) = model.lods[lod]
                        .vertical_billboard
                        .as_ref()
                        .filter(|_| !meteor)
                    {
                        let view = assets.reflected.unwrap_or(eye) - placement.position;
                        let facing = Instance::new(
                            placement.position.to_array(),
                            placement.scale,
                            view.x.atan2(view.z),
                        );
                        match world_direction {
                            Some(direction) => atlas.instance(
                                facing,
                                direction,
                                placement.yaw + self.world_heading,
                            ),
                            None => facing,
                        }
                    } else {
                        placement.transform
                    };
                    let clock = match self.clock_bindings.pose(
                        server.vfs(),
                        &model.lods[lod],
                        placement.native_id,
                    ) {
                        Ok(pose) => pose,
                        Err(error) => {
                            frame
                                .objects
                                .push(placement.id, ObjectStatus::Missing(error));
                            continue;
                        }
                    };
                    add_to_group(
                        &mut grouped,
                        clock,
                        model,
                        lod,
                        distance,
                        self.surface(placement, model.lods[lod].key),
                        ObjectInstance {
                            id: placement.id,
                            model: placement.key,
                            transform,
                            placement_index,
                            opacity: opacity * faded,
                            clickable,
                            picture,
                            pictureless: false,
                            in_room: placement.in_room,
                            distance,
                        },
                    );
                    ObjectStatus::Loading
                } else {
                    ObjectStatus::Hidden
                }
            } else if let Some(status) = missing_models.get(&placement.key) {
                status.clone()
            } else {
                ObjectStatus::Loading
            };
            // Keep a pending switch alive through culling without choosing a new LOD.
            if status == ObjectStatus::Hidden && placement.lod.is_some() {
                if let (Some(model), Some(&lod)) = (model, self.switching_lods.get(&placement.id)) {
                    add_to_group(
                        &mut grouped,
                        None,
                        model,
                        lod,
                        eye.distance(placement.position),
                        self.surface(placement, model.lods[lod].key),
                        ObjectInstance {
                            id: placement.id,
                            model: placement.key,
                            transform: placement.transform,
                            placement_index,
                            opacity: faded,
                            clickable: true,
                            picture: 1.,
                            pictureless: false,
                            in_room: placement.in_room,
                            distance: eye.distance(placement.position),
                        },
                    );
                }
            }
            frame.objects.push(placement.id, status);
            if let Some(model) = model.filter(|_| self.rains && assets.fade.is_some()) {
                self.cover_with_plant(&mut frame.plants, placement_index, model, eye, assets.gpu);
            }
        }
        self.tree_opacity = tree_opacity;
        self.switching_lods.clear();
        if assets.fade.is_some() {
            let missing = frame.plants.load_images(server, &mut self.plant_images);
            frame.missing_textures.extend(missing);
        }
        let mut active_images = BTreeSet::new();
        let mut groups: Vec<_> = grouped.into_values().collect();
        groups.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        let mut ready = BTreeMap::new();
        let mut fallback = BTreeMap::new();
        for mut group in groups {
            let resolved = resolve_colors(
                &mut group,
                &self.media,
                assets,
                &mut frame,
                &mut self.images,
                &mut active_images,
            );
            group.instances.retain(|instance| {
                let placement = &mut self.placements[instance.placement_index];
                // Initial image requests have no installed LOD to replace.
                let node = ModelNode {
                    current_lod: placement.lod,
                    requested_lod: placement.lod.map(|_| group.lod_index),
                    ..ModelNode::default()
                };
                if !resolved && node.blocks_lot() {
                    self.switching_lods.insert(instance.id, group.lod_index);
                    frame.pending_levels.insert(placement.level);
                }
                if frame.objects.is_hidden(instance.placement_index) {
                    if resolved {
                        placement.lod = Some(group.lod_index);
                    }
                    return false;
                }
                true
            });
            if group.instances.is_empty() {
                continue;
            }
            if resolved {
                self.accept_group(&mut frame, &mut ready, group);
            } else {
                // Keep the last drawable LOD while a different level's images load.
                let model = &frame.models[&group.key];
                for instance in group.instances {
                    let placement = &self.placements[instance.placement_index];
                    if let Some(previous) = placement
                        .lod
                        .filter(|&previous| previous != group.lod_index)
                    {
                        let clock = match self.clock_bindings.pose(
                            server.vfs(),
                            &model.lods[previous],
                            placement.native_id,
                        ) {
                            Ok(pose) => pose,
                            Err(error) => {
                                frame
                                    .objects
                                    .set(instance.placement_index, ObjectStatus::Missing(error));
                                continue;
                            }
                        };
                        add_to_group(
                            &mut fallback,
                            clock,
                            model,
                            previous,
                            eye.distance(placement.position),
                            self.surface(placement, model.lods[previous].key),
                            instance,
                        );
                    }
                }
            }
        }
        for mut group in fallback.into_values() {
            if resolve_colors(
                &mut group,
                &self.media,
                assets,
                &mut frame,
                &mut self.images,
                &mut active_images,
            ) {
                self.accept_group(&mut frame, &mut ready, group);
            }
        }
        frame.groups = ready.into_values().collect();
        frame
            .groups
            .sort_by(|a, b| a.distance.total_cmp(&b.distance));
        (frame, active_images)
    }

    fn accept_group(
        &mut self,
        frame: &mut ObjectFrame,
        ready: &mut BTreeMap<BatchKey, ObjectGroup>,
        mut group: ObjectGroup,
    ) {
        for instance in &group.instances {
            self.placements[instance.placement_index].lod = Some(group.lod_index);
            frame
                .objects
                .set(instance.placement_index, ObjectStatus::Ready);
        }
        let key = group.batch_key(&frame.models[&group.key]);
        if let Some(existing) = ready.get_mut(&key) {
            existing.distance = existing.distance.min(group.distance);
            existing.instances.append(&mut group.instances);
        } else {
            ready.insert(key, group);
        }
    }
}

type GroupKey = (Tgi, usize, materials::Surface, Option<u64>, [bool; 2]);

fn add_to_group(
    groups: &mut BTreeMap<GroupKey, ObjectGroup>,
    clock: Option<PosedClock>,
    model: &ObjectModel,
    lod: usize,
    distance: f32,
    surface: materials::Surface,
    instance: ObjectInstance,
) {
    let meteor = instance.transform.is_meteor_shadow();
    let group = groups
        .entry((
            instance.model,
            lod,
            surface.clone(),
            clock.as_ref().map(|pose| pose.guid),
            [meteor, instance.in_room],
        ))
        .or_insert_with(|| ObjectGroup {
            clock,
            meteor,
            key: instance.model,
            lod: model.lods[lod].id,
            lod_index: lod,
            distance,
            surface,
            instances: Vec::new(),
            colors: Vec::new(),
            overlays: Vec::new(),
            shines: Vec::new(),
        });
    group.distance = group.distance.min(distance);
    group.instances.push(instance);
}

fn resolve_colors(
    group: &mut ObjectGroup,
    media: &media::Bindings,
    assets: FrameAssets<'_>,
    frame: &mut ObjectFrame,
    handles: &mut BTreeMap<Tgi, ImageRequest>,
    active: &mut BTreeSet<Tgi>,
) -> bool {
    let mut ready = true;
    let lod = &frame.models[&group.key].lods[group.lod_index];
    if group.meteor {
        // The depth-only override samples no material or atlas.
        group.colors.resize(lod.mesh.parts.len(), None);
        return true;
    }
    // The first entries follow part ordinals. One optional ramp per jet
    // follows them, sharing the frame's texture cache and residency budget.
    let parts = lod
        .colors
        .iter()
        .zip(&lod.placement_diffuse)
        .map(|(keys, &preset)| (keys.as_slice(), preset));
    let ramps = lod
        .particle_jets
        .iter()
        .map(|jet| (jet.material.ramp.as_slice(), false));
    let light = |part| {
        if let Some(room) = &lod.lit_room {
            return Some(room.parts.iter().find(|lit| lit.part == part)?.map);
        }
        let glow = lod.glow.as_ref()?;
        Some(glow.emission(part, group.surface.material)?.map)
    };
    // The overlay uses a second sampler. It must not replace the saved preset
    // or be treated as one of the jet's optional ramps.
    let overlays: Vec<_> = (0..lod.mesh.parts.len())
        .map(|part| {
            if let Some((color, ..)) = group.surface.sculpture {
                if media.replacement(group.surface.media, lod, part) == Some(color) {
                    return group.surface.normal;
                }
            }
            light(part).or_else(|| group.surface.overlay(lod, part))
        })
        .collect();
    // Drawn images move to the card and leave their memory to the others. Only
    // when the card is full too, nothing comes free, and the rest is drawn alone.
    let frees = assets.gpu.is_some() && !frame.card_full;
    let mut refused = false;
    let mut held = Vec::new();
    let base_count = lod.colors.len() + lod.particle_jets.len();
    let shines: Vec<_> = (0..lod.mesh.parts.len())
        .filter(|_| assets.gpu.is_some_and(LotObjectGpu::shows_shine))
        .map(|part| {
            Some(
                lod.diffuse_uses
                    .part(part, group.surface.material)?
                    .shine?
                    .map,
            )
        })
        .collect();
    let shine_base = base_count + overlays.len();
    let layers = overlays.iter().chain(&shines);
    let layers = layers.map(|key| (key.as_slice(), false));
    for (index, (candidates, placement_diffuse)) in parts.chain(ramps).chain(layers).enumerate() {
        if index < lod.colors.len() {
            if group.surface.burned_glass
                && lod.media_parts.get(index).is_some_and(|part| part.glass)
            {
                group.colors.push(None);
                continue;
            }
            if let Some((texture, image)) =
                media.texture(group.surface.media, lod, index, assets.server.vfs())
            {
                frame
                    .live_images
                    .entry(texture)
                    .or_insert_with(|| Arc::clone(image));
                group.colors.push(Some(texture));
                continue;
            }
        }
        let linear = index >= base_count && light(index - base_count).is_some();
        let replacement = media.replacement(group.surface.media, lod, index);
        let authored = group
            .surface
            .sources(lod, index, placement_diffuse, candidates);
        let sources = replacement.into_iter().chain(authored);
        let mut color = None;
        for key in sources {
            let texture = TextureFrame {
                key,
                index: 0,
                linear,
            };
            if index >= shine_base
                && (assets.gpu).is_some_and(|gpu| {
                    !gpu.takes_shine() && gpu.resident_static_image(texture).is_none()
                })
            {
                break;
            }
            active.insert(key);
            if let Some(bytes) = assets
                .gpu
                .and_then(|gpu| gpu.resident_static_image(texture))
            {
                if let Some(request) = handles.remove(&key) {
                    request.handle.discard();
                }
                frame.resident_images.insert(texture, bytes);
                color = Some(texture);
                break;
            }
            if frame.designs.contains_key(&key) {
                color = Some(texture);
                break;
            }
            if frame.missing_textures.contains_key(&key) {
                continue;
            }
            if let Entry::Vacant(entry) = frame.images.entry(key) {
                let request = handles.entry(key).or_insert_with(|| ImageRequest {
                    handle: assets.server.load_at_distance(key, group.distance),
                    started: None,
                });
                assets.server.renew(&mut request.handle);
                match request.handle.state() {
                    // An object that the card already has stays in sight meanwhile.
                    AssetState::Loading
                        if index >= shine_base
                            && group.colors[index - shine_base].is_some_and(|color| {
                                frame.resident_images.contains_key(&color)
                            }) =>
                    {
                        break;
                    }
                    AssetState::Loading => {
                        ready = false;
                        break;
                    }
                    // Without room for its map an object is drawn as if it did not shine.
                    AssetState::Failed(_) if index >= shine_base && request.handle.is_refused() => {
                        break;
                    }
                    AssetState::Failed(_) if frees && request.handle.is_refused() => {
                        ready = false;
                        refused = true;
                        break;
                    }
                    AssetState::Failed(error) => {
                        frame.missing_textures.insert(key, error);
                        continue;
                    }
                    AssetState::Ready(image) => {
                        let (index, next_frame) = match &*image {
                            ObjectImage::Static(..) => {
                                held.push(key);
                                (0, None)
                            }
                            ObjectImage::Animated(sequence) => {
                                let start = *request.started.get_or_insert(assets.now);
                                let elapsed = assets.now.saturating_duration_since(start);
                                (
                                    sequence.frame_index(elapsed),
                                    sequence.time_until_next_frame(elapsed),
                                )
                            }
                        };
                        entry.insert(SceneImage {
                            value: image,
                            index,
                            next_frame,
                        });
                    }
                }
            }
            color = Some(TextureFrame {
                key,
                index: frame.images[&key].index,
                linear,
            });
            break;
        }
        if index < base_count {
            group.colors.push(color);
        } else if index >= shine_base {
            if color.is_some() && group.colors[index - shine_base].is_some() {
                group.shines.resize(lod.mesh.parts.len(), None);
                group.shines[index - shine_base] = color;
            }
        } else if color.is_some() && group.colors[index - base_count].is_some() {
            group.overlays.resize(lod.mesh.parts.len(), None);
            group.overlays[index - base_count] = color;
        }
    }
    if refused {
        frame.waits_for_memory = true;
        // Objects that keep one image and wait for another could fill the
        // memory for good. The cache keeps these while nobody needs the room.
        for key in held {
            handles.remove(&key);
        }
    }
    ready
}

/// Picks the LOD drawn at a camera distance. A model whose every LOD has an
/// authored, non-empty distance range keeps the current LOD while its range
/// holds the distance; the ranges overlap, which keeps a switch from
/// flickering. Otherwise the LOD changes at `first` and at each doubling of it.
fn select_lod(
    previous: Option<usize>,
    count: usize,
    range: impl Fn(usize) -> Option<[f32; 2]>,
    distance: f32,
    first: f32,
) -> usize {
    let authored = |index| range(index).is_some_and(|[near, far]: [f32; 2]| far > near);
    if count > 0 && (0..count).all(authored) {
        let holds =
            |index: usize| range(index).is_some_and(|[near, far]| (near..=far).contains(&distance));
        if let Some(lod) = previous.filter(|&lod| lod < count && holds(lod)) {
            return lod;
        }
        return (0..count).find(|&index| holds(index)).unwrap_or_else(|| {
            // Outside every range: the farthest LOD that starts before the distance.
            (0..count)
                .rev()
                .find(|&index| range(index).is_some_and(|[near, _]| near <= distance))
                .unwrap_or(0)
        });
    }
    let (mut lod, enter, leave) = previous.map_or((0, 1., 1.), |lod| (lod, 1.1, 0.9));
    while lod + 1 < count && distance > first * 2f32.powi(lod as i32) * enter {
        lod += 1;
    }
    while lod > 0 && distance < first * 2f32.powi(lod as i32 - 1) * leave {
        lod -= 1;
    }
    lod
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_vfs::GameInstall;
    use oh_world::lot_lighting::OUTDOOR_LAMPS;

    #[test]
    fn authored_ranges_keep_the_detailed_lod_until_the_model_switches() {
        // The common two-LOD object: detailed to 200 m, coarse from 150 m.
        let two = [Some([0., 200.]), Some([150., f32::MAX])];
        let pick = |previous, distance| select_lod(previous, 2, |i| two[i], distance, 32.);
        assert_eq!(pick(None, 40.), 0);
        assert_eq!(pick(Some(0), 120.), 0);
        assert_eq!(pick(Some(0), 199.), 0);
        assert_eq!(pick(Some(0), 210.), 1);
        assert_eq!(pick(Some(1), 170.), 1);
        assert_eq!(pick(Some(1), 140.), 0);
        assert_eq!(pick(None, 170.), 0);
        // A gap between ranges keeps the farthest LOD that has started.
        let gap = [Some([0., 10.]), Some([20., 30.])];
        assert_eq!(select_lod(None, 2, |i| gap[i], 15., 32.), 0);
        assert_eq!(select_lod(None, 2, |i| gap[i], 40., 32.), 1);
        // Without authored ranges the doubling distances still apply.
        let none = |_| None;
        assert_eq!(select_lod(None, 3, none, 40., 32.), 1);
        assert_eq!(select_lod(None, 3, none, 70., 32.), 2);
        let mixed = [Some([0., 200.]), None];
        assert_eq!(select_lod(None, 2, |i| mixed[i], 40., 32.), 1);
        // Empty ranges carry no distances either.
        let empty = [Some([0., 0.]), Some([0., 0.])];
        assert_eq!(select_lod(None, 2, |i| empty[i], 40., 32.), 1);
        assert_eq!(select_lod(None, 2, |i| empty[i], 20., 32.), 0);
        assert_eq!(select_lod(None, 1, |_| Some([0., 0.]), 40., 32.), 0);
    }
    use std::path::PathBuf;
    use std::sync::Mutex;

    #[test]
    fn particle_jet_follows_the_full_saved_guid_in_a_shared_batch() -> Result<()> {
        use crate::lot_data::demo;
        use oh_formats::rcol::ParticleJet;
        let mut lot = demo::courtyard();
        lot.objects.truncate(2);
        lot.objects[1].model = lot.objects[0].model;
        lot.objects[0].position = [5., 0., 5.];
        lot.objects[1].position = [6., 0., 5.];
        let mut objects = LotObjects::new(&lot, 32.)?;
        let first = 19u64;
        let second = first | (1 << 45);
        objects.bind_native_ids(
            &BTreeMap::from([(lot.objects[0].id, first), (lot.objects[1].id, second)]),
            &BTreeSet::new(),
        );
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 1024)?;
        server.register(|_, key| {
            let mut lods = demo::model(key)?.unwrap();
            for lod in &mut lods {
                lod.colors.iter_mut().for_each(Vec::clear);
                lod.particle_jets.push(ParticleJet {
                    part: 0,
                    first_vertex: 0,
                    material: Default::default(),
                    vertices: Vec::new(),
                });
            }
            Ok(LoadedAsset::new(
                ObjectModel {
                    lods,
                    radius: 2.,
                    fade: None,
                },
                1,
            ))
        })?;
        let camera = CameraView::look_at([5., 3., 12.], [5., 3., 5.], 1., [0.1, 40.])?;
        let start = Instant::now();
        let mut frame = loop {
            let frame = objects.update(&server, &camera);
            if !frame.groups.is_empty() {
                break frame;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "jet group never became visible"
            );
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(frame.groups.len(), 1);
        let reads = std::cell::RefCell::new(BTreeSet::new());
        objects.apply_particle_jet_rates(&mut frame, &|guid| {
            reads.borrow_mut().insert(guid);
            (3., (guid == second).then_some([1., 0., 51., 1.]))
        });
        assert_eq!(reads.into_inner(), BTreeSet::from([first, second]));
        assert_eq!(frame.groups[0].instances.len(), 2);
        assert_eq!(
            frame.groups[0].colors.len(),
            frame.models[&frame.groups[0].key].lods[frame.groups[0].lod_index]
                .mesh
                .parts
                .len()
                + 1
        );
        Ok(())
    }

    /// Two mirrors in one plane and a box behind the camera.
    #[test]
    fn mirrors_in_view_show_what_stands_behind_the_camera() -> Result<()> {
        use crate::lot_data::demo;
        let mut lot = demo::courtyard();
        let mirror = lot.objects[0].model;
        let mut models = lot.objects.iter().map(|object| object.model);
        let other = models.find(|model| *model != mirror).context("one model")?;
        lot.objects.truncate(3);
        lot.objects[1].model = other;
        lot.objects[2].model = mirror;
        // The glass looks along positive Z.
        for (object, position) in
            lot.objects
                .iter_mut()
                .zip([[11., 1., 5.5], [11., 0., 12.], [12., 1., 5.5]])
        {
            object.position = position;
            object.yaw = 0.;
            object.room = Some(1);
        }
        let [left, behind, _] = [0, 1, 2].map(|index| lot.objects[index].id);
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 1024)?;
        server.register(move |_, key| {
            let mut lods = demo::model(key)?.unwrap();
            for lod in &mut lods {
                lod.colors.iter_mut().for_each(Vec::clear);
                if key == mirror.0 {
                    let corner = |[x, y]: [f32; 2]| oh_render::preview::Vertex {
                        position: [x, y, 0.],
                        normal: [0., 0., 1.],
                        uv: [0.; 2],
                    };
                    let quad = [[-0.4, 0.], [0.4, 0.], [0.4, 1.], [-0.4, 1.]];
                    lod.mesh.vertices = quad.map(corner).to_vec();
                    lod.mesh.triangles = vec![0, 1, 2, 0, 2, 3];
                    lod.mesh.parts.fill(0..0);
                    lod.mesh.parts[0] = 0..6;
                    lod.mirror_parts = vec![0];
                }
            }
            Ok(LoadedAsset::new(
                ObjectModel {
                    lods,
                    radius: 1.,
                    fade: None,
                },
                1,
            ))
        })?;
        let toward = |z| CameraView::look_at([11., 1.5, 8.], [11., 1.5, z], 1., [0.1, 40.]);
        let drawn = |frame: &ObjectFrame| -> BTreeSet<u32> {
            let groups = frame.groups.iter();
            groups
                .flat_map(|group| group.instances.iter().map(|instance| instance.id))
                .collect()
        };
        let mut objects = LotObjects::new(&lot, 32.)?;
        let mut hidden = Vec::new();
        let mut views = |camera: &CameraView, reflect: bool, hidden: &[MirrorGlass]| {
            let reflect = reflect.then_some(hidden);
            objects.update_views(&server, (camera, None, reflect), None, Instant::now(), None)
        };
        let start = Instant::now();
        // The mirrors come first, and then what they show.
        while (views(&toward(5.)?, true, &[]).reflections.iter())
            .all(|reflection| !drawn(&reflection.frame).contains(&behind))
        {
            ensure!(start.elapsed() < Duration::from_secs(5), "never loaded");
            std::thread::sleep(Duration::from_millis(1));
        }
        let ViewFrames {
            main,
            reflections,
            glass,
            ..
        } = views(&toward(5.)?, true, &[]);
        assert!(drawn(&main).contains(&left) && !drawn(&main).contains(&behind));
        let [reflection] = reflections.as_slice() else {
            panic!("{} views of one plane", reflections.len());
        };
        assert_eq!(reflection.glass.len(), 2);
        assert!(!reflection.outdoors);
        assert_eq!(reflection.view.eye(), [11., 1.5, 3.]);
        // Glass behind other things needs no view, but is still asked about.
        assert_eq!(glass.len(), 2);
        hidden.push(glass[0]);
        let half = views(&toward(5.)?, true, &hidden);
        assert_eq!(half.reflections[0].glass.len(), 1);
        assert_eq!(half.reflections[0].glass[0].0, glass[1]);
        hidden.push(glass[1]);
        let none = views(&toward(5.)?, true, &hidden);
        assert!(none.reflections.is_empty());
        assert_eq!(none.glass, glass);
        // The option is off, or no mirror is in the picture.
        assert!(views(&toward(5.)?, false, &[]).reflections.is_empty());
        assert!(views(&toward(12.)?, true, &[]).reflections.is_empty());
        // A mirror that is placed outdoors shows the land too.
        lot.objects[2].room = None;
        let mut objects = LotObjects::new(&lot, 32.)?;
        let camera = toward(5.)?;
        let start = Instant::now();
        let outdoors = loop {
            let view = (&camera, None, Some(&[][..]));
            let frames = objects.update_views(&server, view, None, Instant::now(), None);
            if frames.reflections.len() == 2 {
                break frames
                    .reflections
                    .iter()
                    .map(|r| r.outdoors)
                    .collect::<Vec<_>>();
            }
            ensure!(start.elapsed() < Duration::from_secs(5), "never loaded");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(outdoors.contains(&true) && outdoors.contains(&false));
        Ok(())
    }

    #[test]
    fn a_building_fades_for_the_main_camera_and_keeps_its_shadow() -> Result<()> {
        use crate::lot_data::demo;
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        lot.objects[0].position = [5., 0., 5.];
        lot.objects[0].yaw = TAU / 4.;
        lot.objects[0].scale = 1.;
        let mut objects = LotObjects::new(&lot, 32.)?;
        objects.tree_fading = TreeFading::default();
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 1024)?;
        server.register(|_, key| {
            let mut lods = demo::model(key)?.unwrap();
            for lod in &mut lods {
                lod.colors.iter_mut().for_each(Vec::clear);
            }
            let bounds = [[-10., 0., -2.], [10., 8., 2.]];
            let model = ObjectModel {
                lods,
                radius: 10.,
                fade: Some(CameraFade {
                    range: FadeRange::RabbitHole,
                    bounds,
                    boxes: vec![bounds],
                }),
            };
            Ok(LoadedAsset::new(model, 1))
        })?;
        let start = Instant::now();
        let mut drawn = |eye: Vec3, fade: Option<Duration>| -> Result<(f32, bool)> {
            loop {
                let assets = FrameAssets {
                    server: &server,
                    gpu: None,
                    now: Instant::now(),
                    fade,
                    reflected: None,
                };
                let (frame, _) = objects.update_visible(assets, eye, None, None, |_| true);
                if let Some(group) = frame.groups.first() {
                    let instance = &group.instances[0];
                    return Ok((instance.opacity, instance.clickable));
                }
                ensure!(start.elapsed() < Duration::from_secs(5), "never loaded");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let main = Some(Duration::ZERO);
        // Turned by a quarter, the building is 20 metres long along Z. Without the
        // file it fades over two metres.
        let beside = |metres: f32| Vec3::new(7. + metres, 1., 13.);
        assert_eq!(drawn(beside(2.1), main)?, (1., true));
        let (half, clickable) = drawn(beside(1.), main)?;
        assert!((half - 0.5).abs() < 1e-3 && clickable);
        assert!(!drawn(beside(0.4), main)?.1);
        assert_eq!(drawn(beside(-1.), main)?, (0., false));
        // Shadows and mirrors keep the building.
        assert_eq!(drawn(beside(-1.), None)?, (1., true));
        assert_eq!(drawn(beside(2.1), main)?, (1., true));
        Ok(())
    }

    #[test]
    fn only_stairs_fade_without_a_range_and_no_model_in_the_picture_of_a_lot() -> Result<()> {
        use crate::lot_data::demo;
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        lot.objects[0].position = [5., 0., 5.];
        lot.objects[0].yaw = TAU / 4.;
        lot.objects[0].scale = 1.;
        let mut objects = LotObjects::new(&lot, 32.)?;
        objects.tree_fading = TreeFading::default();
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 1024)?;
        server.register(|_, key| {
            let mut lods = demo::model(key)?.unwrap();
            for lod in &mut lods {
                lod.colors.iter_mut().for_each(Vec::clear);
            }
            let bounds = [[-1., 0., -2.], [1., 8., 2.]];
            let model = ObjectModel {
                lods,
                radius: 2.,
                fade: Some(CameraFade {
                    range: FadeRange::Unset,
                    bounds,
                    boxes: vec![bounds],
                }),
            };
            Ok(LoadedAsset::new(model, 1))
        })?;
        let start = Instant::now();
        let drawn = |metres: f32, stairs: &[u32], picture: bool| -> Result<f32> {
            let mut objects = objects.clone();
            objects.set_stairs(stairs.iter().copied().collect());
            if picture {
                objects.show_for_picture();
            }
            loop {
                let assets = FrameAssets {
                    server: &server,
                    gpu: None,
                    now: Instant::now(),
                    fade: Some(Duration::ZERO),
                    reflected: None,
                };
                // Turned by a quarter, the piece ends two metres from its place.
                let eye = Vec3::new(7. + metres, 1., 5.);
                let (frame, _) = objects.update_visible(assets, eye, None, None, |_| true);
                if let Some(group) = frame.groups.first() {
                    return Ok(group.instances[0].opacity);
                }
                ensure!(start.elapsed() < Duration::from_secs(5), "never loaded");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let stairs = [lot.objects[0].id];
        for (metres, opacity) in [(1.1, 1.), (0.5, 0.5), (-0.5, 0.)] {
            assert!((drawn(metres, &stairs, false)? - opacity).abs() < 1e-3);
            assert_eq!(drawn(metres, &[], false)?, 1.);
            assert_eq!(drawn(metres, &stairs, true)?, 1.);
        }
        Ok(())
    }

    #[test]
    fn a_probe_face_draws_only_the_objects_it_sees() -> Result<()> {
        use crate::lot_data::demo;
        let mut lot = demo::courtyard();
        lot.objects.truncate(2);
        lot.objects[1].model = lot.objects[0].model;
        lot.objects[0].position = [5., 0., 1.];
        lot.objects[1].position = [5., 0., 11.];
        let mut objects = LotObjects::new(&lot, 32.)?;
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 1024)?;
        server.register(|_, key| {
            let mut lods = demo::model(key)?.unwrap();
            for lod in &mut lods {
                lod.colors.iter_mut().for_each(Vec::clear);
            }
            Ok(LoadedAsset::new(
                ObjectModel {
                    lods,
                    radius: 2.,
                    fade: None,
                },
                1,
            ))
        })?;
        // The probe looks from 30 metres above the camera.
        let camera = CameraView::look_at([5., -29., 6.], [5., -29., 7.], 1., [0.1, 40.])?;
        let views = oh_render::preview::SceneProbe::views(&camera, 0.)?;
        let start = Instant::now();
        let mut seen = Vec::new();
        loop {
            let load = || FrameAssets {
                server: &server,
                gpu: None,
                now: Instant::now(),
                fade: None,
                reflected: None,
            };
            let all = |volume: CullVolume| views.iter().any(|view| volume.visible(view));
            let (whole, _) = objects.update_visible(load(), Vec3::new(5., 1., 6.), None, None, all);
            if whole.groups.is_empty() {
                ensure!(start.elapsed() < Duration::from_secs(5), "never loaded");
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            for view in &views {
                let (mut frame, _) =
                    objects.update_visible(load(), Vec3::new(5., 1., 6.), None, None, all);
                objects.keep_visible(&mut frame, view);
                assert!(frame.groups.iter().all(|group| !group.instances.is_empty()));
                seen.push(
                    frame
                        .groups
                        .iter()
                        .map(|g| g.instances.len())
                        .sum::<usize>(),
                );
            }
            break;
        }
        seen.sort_unstable();
        assert_eq!(seen, [0, 0, 0, 0, 1, 1]);
        Ok(())
    }

    #[test]
    fn hidden_model_blocks_its_level_only_until_primary_failure() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.objects.truncate(1);
        let mut objects = LotObjects::new(&lot, 32.)?;
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 1024)?;
        let gate = Arc::new(Mutex::new(()));
        let blocked = gate.lock().unwrap();
        let decoder = gate.clone();
        server.register::<ObjectModel, _>(move |_, _| {
            let _guard = decoder.lock().unwrap();
            anyhow::bail!("missing model")
        })?;
        let view = CameraView::look_at([0., 0., 8.], [0.; 3], 1., [0.1, 50.])?;
        let hidden = objects.update_levels(&server, &view, Some(&[]));
        let object = &lot.objects[0];
        assert_eq!(hidden.objects[&object.id], ObjectStatus::Hidden);
        assert_eq!(hidden.pending_levels, BTreeSet::from([object.level]));
        drop(blocked);
        let start = Instant::now();
        loop {
            let frame = objects.update(&server, &view);
            if matches!(frame.objects[&object.id], ObjectStatus::Missing(_)) {
                assert!(frame.pending_levels.is_empty());
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "model never failed"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    /// Everything a lot shows is asked for at once when it opens, more than the
    /// memory holds. What found no room has to come when the rest is drawn.
    #[test]
    fn an_object_without_memory_becomes_whole_when_there_is_room() -> Result<()> {
        use crate::lot_data::demo;
        const PART: usize = 4;
        let tgi = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        let id = lot.objects[0].id;
        let mut server = AssetServer::with_resident_limit(Vfs::new(Vec::new())?, 1, 2 * PART)?;
        server.register(|_, key| Ok(LoadedAsset::new((), key.instance as usize)))?;
        server.register(move |_, key| {
            let mut lods = demo::model(key)?.context("no demo model")?;
            for colors in &mut lods[0].colors {
                *colors = vec![tgi(types::DDS, 1)];
            }
            Ok(LoadedAsset::new(
                ObjectModel {
                    lods,
                    radius: 2.,
                    fade: None,
                },
                PART,
            ))
        })?;
        server.register(|_, _| {
            let image = PreparedTexture {
                size: [1, 1],
                row_pitch: 4,
                layout: oh_render::preview::PixelLayout::Rgba8,
                data: vec![0; 4],
            };
            Ok(LoadedAsset::new(ObjectImage::still(image), PART))
        })?;
        let mut objects = LotObjects::new(&lot, 32.)?;
        let object = &objects.placements[0];
        let eye = object.position + Vec3::new(0., 2., 8.);
        let view = CameraView::look_at(eye.into(), object.position.into(), 1., [0.1, 50.])?;
        let start = Instant::now();
        let mut until = |done: &dyn Fn(&ObjectFrame) -> bool| -> Result<()> {
            while !done(&objects.update(&server, &view)) {
                ensure!(start.elapsed() < Duration::from_secs(5), "nothing changed");
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        };
        // First there is no room for the model, then none for its image.
        for bytes in [2 * PART, PART] {
            let others = server.load::<()>(tgi(0, bytes as u64));
            while matches!(others.state(), AssetState::Loading) {
                std::thread::yield_now();
            }
            assert!(matches!(others.state(), AssetState::Ready(_)));
            until(&|frame| {
                assert!(!matches!(frame.objects[&id], ObjectStatus::Missing(_)));
                matches!(frame.objects[&id], ObjectStatus::Waiting(_))
                    || !frame.missing_textures.is_empty()
            })?;
        }
        until(&|frame| {
            frame.objects[&id] == ObjectStatus::Ready
                && frame.missing_textures.is_empty()
                && frame.groups[0].colors.iter().all(Option::is_some)
        })
    }

    #[test]
    fn a_loaded_image_brings_the_smaller_levels_of_its_upload() -> Result<()> {
        let image = || PreparedTexture {
            size: [8, 6],
            row_pitch: 32,
            layout: oh_render::preview::PixelLayout::Rgba8,
            data: (0..192).collect(),
        };
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 1024)?;
        server.register(move |_, _| Ok(LoadedAsset::new(ObjectImage::still(image()), 4)))?;
        let key = Tgi {
            type_id: types::DDS,
            group: 0,
            instance: 1,
        };
        let handle = server.load::<ObjectImage>(key);
        let value = loop {
            match handle.state() {
                AssetState::Ready(value) => break value,
                AssetState::Failed(error) => anyhow::bail!("{error}"),
                AssetState::Loading => std::thread::yield_now(),
            }
        };
        let expected = image();
        assert_eq!(value.resident_bytes() as u64, expected.srgb_upload_bytes());
        let mut frame = ObjectFrame::default();
        let (index, next_frame) = (0, None);
        let scene = SceneImage {
            value,
            index,
            next_frame,
        };
        frame.images.insert(key, scene);
        let (bytes, upload) = frame.planned_image(TextureFrame {
            key,
            index,
            linear: false,
        });
        let (base, levels) = upload.context("nothing to upload")?;
        assert_eq!(bytes, expected.srgb_upload_bytes());
        assert_eq!(base.data, expected.data);
        assert_eq!(levels, Some(&expected.srgb_mip_chain()));
        assert_eq!(levels.map(Vec::len), Some(3));
        Ok(())
    }

    #[test]
    fn an_object_outdoors_takes_the_lamps_near_it() -> Result<()> {
        use crate::lot_data::demo;
        use oh_world::lot_lighting::{Light, LightShape, LightState, RoomLight};
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        let mut objects = LotObjects::new(&lot, 32.)?;
        objects.placements[0].in_room = false;
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 1024)?;
        server.register(|_, key| {
            let mut lods = demo::model(key)?.unwrap();
            for colors in &mut lods[0].colors {
                colors.clear();
            }
            let (radius, fade) = (2., None);
            Ok(LoadedAsset::new(ObjectModel { lods, radius, fade }, 1))
        })?;
        let [x, y, z] = objects.placements[0].position.to_array();
        let view = CameraView::look_at([x + 6., y + 3., z], [x, y, z], 1., [0.1, 100.])?;
        let mut frame = loop {
            let frame = objects.update(&server, &view);
            if !frame.groups.is_empty() {
                break frame;
            }
            std::thread::yield_now();
        };
        let job = oh_world::lot_lighting_job::LotLightingJob::new(
            Vec::new(),
            &BTreeSet::new(),
            0,
            false,
            0,
        );
        let source = SolverLightmaps::new(&job, 0);
        let bulb = RoomLight {
            light: Light {
                position: [x, y + 3., z],
                intensity: 40.,
                gain: 1.,
                color: [1.; 3],
            },
            shape: LightShape::BareBulb,
            state: LightState::new(3, [1.; 3], true),
        };
        let mut outdoors = OutdoorLights {
            lights: vec![bulb],
            change: 1,
            ..Default::default()
        };
        let mut lamps = |frame: &mut ObjectFrame, objects: &mut LotObjects, change, on| {
            outdoors.change = change;
            outdoors.lights[0].state.on = on;
            let mut list = vec![ObjectLamp::default(); OUTDOOR_LAMPS];
            objects.apply_outdoor_lamps(frame, &source, &outdoors, &mut list);
            let instance = &frame.groups[0].instances[0];
            let span = [OUTDOOR_LAMPS as u32, (list.len() - OUTDOOR_LAMPS) as u32];
            let lit = objects.placements[0].transform.with_lamps(span);
            let points = format!("{:?}", instance.transform) == format!("{lit:?}");
            (list.len() - OUTDOOR_LAMPS, points)
        };
        assert_eq!(lamps(&mut frame, &mut objects, 1, true), (1, true));
        assert_eq!(lamps(&mut frame, &mut objects, 2, false).0, 0);
        objects.placements[0].in_room = true;
        assert_eq!(lamps(&mut frame, &mut objects, 3, true).0, 0);

        // The picture of a tree takes the light map under it instead.
        let axes = [[1., 0.], [0., 1.]];
        let tiles = LampTiles::new([512., 256.], axes, [([512, 256], 4)]);
        let elsewhere = LampTiles::new([512., 256.], axes, [([0, 256], 4)]);
        let plain = objects.placements[0].transform;
        let tree = plain.with_billboard_frames([0.; 4], [0.; 4], 0., 0.3);
        let tile = tiles.at([x, z]).expect("the chunk of the lot");
        let mut lit = |objects: &LotObjects, from: Instance, tiles| {
            frame.groups[0].instances[0].transform = from;
            objects.apply_lamp_tiles(&mut frame, tiles);
            format!("{:?}", frame.groups[0].instances[0].transform)
        };
        assert_eq!(
            lit(&objects, tree, &tiles),
            format!("{tree:?}"),
            "in a room"
        );
        objects.placements[0].in_room = false;
        let wanted = tree.with_lamp_tile(tile);
        assert_ne!(format!("{wanted:?}"), format!("{tree:?}"));
        assert_eq!(lit(&objects, tree, &tiles), format!("{wanted:?}"));
        assert_eq!(lit(&objects, tree, &elsewhere), format!("{tree:?}"));
        assert_eq!(lit(&objects, plain, &tiles), format!("{plain:?}"));
        Ok(())
    }

    #[test]
    fn first_texture_load_does_not_block_but_lod_replacement_does_even_when_hidden() -> Result<()> {
        use crate::lot_data::demo;
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        let object = &lot.objects[0];
        let mut objects = LotObjects::new(&lot, 32.)?;
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 1024)?;
        server.register(|_, key| {
            let mut lods = demo::model(key)?.unwrap();
            for colors in &mut lods[0].colors {
                colors.clear();
            }
            Ok(LoadedAsset::new(
                ObjectModel {
                    lods,
                    radius: 2.,
                    fade: None,
                },
                1,
            ))
        })?;
        let gate = Arc::new(Mutex::new(()));
        let blocked = gate.lock().unwrap();
        let decoder = gate.clone();
        server.register(move |_, key| {
            let _guard = decoder.lock().unwrap();
            Ok(LoadedAsset::new(
                ObjectImage::still(demo::texture(key).unwrap()),
                4,
            ))
        })?;
        let position = objects.placements[0].position;
        let view = |distance: f32| {
            CameraView::look_at(
                (position + Vec3::Z * distance).to_array(),
                position.to_array(),
                1.,
                [0.1, 500.],
            )
        };
        let near = view(5.)?;
        let far = view(200.)?;
        let start = Instant::now();
        loop {
            let frame = objects.update(&server, &far);
            if !frame.models.is_empty() {
                assert_eq!(frame.objects[&object.id], ObjectStatus::Loading);
                assert!(frame.pending_levels.is_empty());
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "model never loaded"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(objects.update(&server, &near).groups[0].lod, 0);
        let switching = objects.update(&server, &far);
        assert_eq!(switching.groups[0].lod, 0);
        assert_eq!(switching.objects[&object.id], ObjectStatus::Ready);
        assert!(switching.pending_levels.contains(&object.level));
        let hidden = objects.update_levels(&server, &far, Some(&[]));
        assert!(hidden.groups.is_empty());
        assert!(hidden.pending_levels.contains(&object.level));
        drop(blocked);
        while !objects
            .update_levels(&server, &far, Some(&[]))
            .pending_levels
            .is_empty()
        {
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "LOD never switched"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(objects.placements[0].lod, Some(1));
        Ok(())
    }

    #[test]
    fn particle_light_uses_the_attached_models_level_and_transformed_bounds() -> Result<()> {
        use crate::lot_data::demo;
        let server = demo::open_assets(
            Vfs::new(Vec::new())?,
            1,
            8 * 1024 * 1024,
            0,
            TextureOptions {
                bc: false,
                max_dimension: 64,
            },
        )?;
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        let mut objects = LotObjects::new(&lot, 32.)?;
        let owner = 0x1_0000_0001;
        objects.bind_native_ids(
            &BTreeMap::from([(lot.objects[0].id, owner)]),
            &BTreeSet::new(),
        );
        assert_eq!(objects.particle_light_anchor(1), Err("missing-placement"));
        assert_eq!(objects.particle_light_anchor(owner), Err("loading"));
        let start = Instant::now();
        loop {
            let (frame, _) = objects.update_visible(
                FrameAssets {
                    server: &server,
                    gpu: None,
                    now: Instant::now(),
                    fade: None,
                    reflected: None,
                },
                Vec3::ZERO,
                None,
                Some(&[]),
                |_| false,
            );
            let placement = &objects.placements[0];
            if let Some(model) = frame.models.get(&placement.key) {
                let center = placement
                    .transform
                    .transform_point(model.lods[0].mesh.center);
                assert_eq!(
                    objects.particle_light_anchor(owner),
                    Ok((placement.level, center))
                );
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "model never loaded"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    #[test]
    fn only_the_low_quality_leaves_out_a_tree_far_away() -> Result<()> {
        use crate::lot_data::{demo, installed::vegetation::VerticalBillboard};
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 8 * 1024 * 1024)?;
        server.register(move |_, key| {
            let mut lods = demo::model(key)?.context("demo model")?;
            lods.truncate(1);
            let bounds = [[-1., 0., -1.], [1., 5., 1.]];
            lods[0].vertical_billboard = Some(VerticalBillboard::of_bounds(bounds));
            let model = ObjectModel {
                lods,
                radius: 5.,
                fade: None,
            };
            Ok(LoadedAsset::new(model, 1))
        })?;
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        lot.objects[0].position = [6., 0., 7.];
        let objects = LotObjects::new(&lot, 32.)?;
        let start = Instant::now();
        let drawn = |quality: u8, metres: f32, picture: bool| -> Result<Option<f32>> {
            let mut objects = objects.clone();
            objects.set_tree_fading(TreeFading::default().with_quality(Some(quality)));
            if picture {
                objects.show_for_picture();
            }
            loop {
                let assets = FrameAssets {
                    server: &server,
                    gpu: None,
                    now: Instant::now(),
                    fade: Some(Duration::ZERO),
                    reflected: None,
                };
                let eye = Vec3::new(6. + metres, 0., 7.);
                let (frame, _) = objects.update_visible(assets, eye, None, None, |_| true);
                if !frame.models.is_empty() {
                    let group = frame.groups.first();
                    return Ok(group.map(|group| group.instances[0].opacity));
                }
                ensure!(start.elapsed() < Duration::from_secs(5), "never loaded");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        assert_eq!(drawn(1, 190., false)?, Some(1.));
        assert!((drawn(1, 210., false)?.context("gone too soon")? - 0.5).abs() < 1e-3);
        assert_eq!(drawn(1, 230., false)?, None);
        for metres in [210., 230.] {
            assert_eq!(drawn(1, metres, true)?, Some(1.));
        }
        for quality in 2..=4 {
            assert_eq!(drawn(quality, 1000., false)?, Some(1.));
        }
        Ok(())
    }

    #[test]
    fn crowns_and_stairs_cover_the_rain_but_other_objects_do_not() -> Result<()> {
        use crate::lot_data::{
            demo,
            installed::vegetation::{Portion, VerticalBillboard},
        };
        let tree = |key: Tgi| key.instance == 0x7777;
        let mut server = AssetServer::new(Vfs::new(Vec::new())?, 1, 8 * 1024 * 1024)?;
        server.register(move |_, key| {
            let mut lods = demo::model(if tree(key) {
                demo::courtyard().objects[0].model.0
            } else {
                key
            })?
            .context("demo model")?;
            lods.truncate(1);
            // An upright rectangle, three metres wide and five high.
            let bounds = [[-1., 0., -1.], [2., 5., 1.]];
            lods[0].vertical_billboard = tree(key).then(|| VerticalBillboard::of_bounds(bounds));
            Ok(LoadedAsset::new(
                ObjectModel {
                    lods,
                    radius: 5.,
                    fade: None,
                },
                1,
            ))
        })?;
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        let mut object = lot.objects[0].clone();
        (object.position, object.yaw, object.scale) = ([6., 0.5, 7.], 0., 1.);
        let mut plant = object.clone();
        plant.id += 1;
        plant.model.0.instance = 0x7777;
        plant.position = [20., 1., 7.];
        lot.objects = vec![object, plant];
        // The tree turns, and its crown with it.
        lot.objects[1].yaw = TAU / 4.;
        let mut objects = LotObjects::new(&lot, 32.)?;
        let eye = [12., 2., 7.];
        let camera = CameraView::look_at(eye, [12., 2., 6.], 1., [0.1, 40.])?;
        let start = Instant::now();
        let mut frame = objects.update(&server, &camera);
        while frame.models.len() < 2 {
            ensure!(start.elapsed() < Duration::from_secs(5), "no models");
            std::thread::sleep(Duration::from_millis(1));
            frame = objects.update(&server, &camera);
        }
        let area = |[a, b, c]: [[f32; 3]; 3]| {
            ((b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2])).abs() / 2.
        };
        let mut crown = Vec::new();
        objects.rain_sheets(&frame, eye, &mut crown);
        assert_eq!(CROWNS.with(|crowns| crowns.replace(0)), 1);
        let top = objects.placements[1].position.y + 5.;
        // The view does not hold the tree, and it covers all the same.
        assert_eq!(crown.len(), CROWN_CORNERS - 2);
        assert!(crown.iter().flatten().all(|corner| corner[1] == top));
        let ellipse = TAU / 2. * 1.5 * 1.;
        let covered: f32 = crown.iter().copied().map(area).sum();
        assert!((0.95..1.).contains(&(covered / ellipse)), "{covered}");
        let edges = |axis: usize| {
            [f32::min, f32::max].map(|pick| {
                (crown.iter().flatten().map(|corner| corner[axis]))
                    .reduce(pick)
                    .unwrap()
            })
        };
        for (edge, wanted) in [(edges(0), [19., 21.]), (edges(2), [5., 8.])] {
            assert!((edge[0] - wanted[0]).abs() < 1e-4, "{edge:?}");
            assert!((edge[1] - wanted[1]).abs() < 1e-4, "{edge:?}");
        }
        objects.placements[1].yaw = 0.6;
        let mut turned = Vec::new();
        objects.rain_sheets(&frame, eye, &mut turned);
        let same: f32 = turned.into_iter().map(area).sum();
        assert!((same - covered).abs() < 1e-3, "{same} {covered}");
        let mut far = Vec::new();
        CROWNS.with(|crowns| crowns.set(0));
        objects.rain_sheets(&frame, [120., 2., 7.], &mut far);
        assert!(far.is_empty());
        assert_eq!(
            CROWNS.with(|crowns| crowns.get()),
            0,
            "a crown out of reach"
        );
        // A tree with leaves of its own needs no disc, seen or not.
        for (portions, disc) in [(1, false), (0, true)] {
            let leaves = Portion {
                indices: 0..3,
                bark: false,
                threshold: 0.33,
            };
            frame.plants.instances = vec![PlantInstance {
                kind: objects.placements[1].key,
                placement_index: 1,
                distance: 8.,
                transform: objects.placements[1].transform,
                portions: vec![leaves; portions],
                opacity: 1.,
                out_of_view: true,
            }];
            let mut sheets = Vec::new();
            objects.rain_sheets(&frame, eye, &mut sheets);
            assert_eq!(!sheets.is_empty(), disc);
        }
        // The same object as a piece of stairs is a level sheet over its box.
        objects.set_stairs(BTreeSet::from([lot.objects[0].id]));
        let mut sheets = Vec::new();
        objects.rain_sheets(&frame, eye, &mut sheets);
        assert_eq!(sheets.len(), crown.len() + 2);
        let step = &sheets[..2];
        assert!(step.iter().copied().map(area).all(|area| area > 0.));
        let top = step[0][0][1];
        assert!(top > 0.5 && step.iter().flatten().all(|corner| corner[1] == top));
        Ok(())
    }

    #[test]
    fn focus_visibility_only_hides_eligible_instances_and_preserves_wall_filtering() -> Result<()> {
        use crate::lot_data::demo;
        let server = demo::open_assets(
            Vfs::new(Vec::new())?,
            1,
            8 * 1024 * 1024,
            0,
            TextureOptions {
                bc: false,
                max_dimension: 64,
            },
        )?;
        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        let (id, level) = (lot.objects[0].id, lot.objects[0].level);
        let mut other = lot.objects[0].clone();
        other.id = u32::MAX;
        lot.objects.push(other);
        let mut objects = LotObjects::new(&lot, 32.)?;
        objects.bind_native_ids(&BTreeMap::new(), &BTreeSet::from([id]));
        let frame = |objects: &mut LotObjects| {
            objects
                .update_visible(
                    FrameAssets {
                        server: &server,
                        gpu: None,
                        now: Instant::now(),
                        fade: None,
                        reflected: None,
                    },
                    Vec3::ZERO,
                    None,
                    None,
                    |_| true,
                )
                .0
        };
        assert!(!matches!(
            frame(&mut objects).objects[&id],
            ObjectStatus::Hidden
        ));
        objects.set_focus_visibility(false);
        let hidden = frame(&mut objects);
        assert!(matches!(hidden.objects[&id], ObjectStatus::Hidden));
        assert!(!matches!(hidden.objects[&u32::MAX], ObjectStatus::Hidden));
        let on_walls = |walls, low_wall| {
            let mut objects = WallObjects::default();
            let behind = Behind {
                walls,
                low_wall,
                ..Behind::default()
            };
            objects.insert_saved(u32::MAX, behind);
            objects
        };
        let lowered = |level, wall, all| {
            Some(LoweredWalls {
                level,
                walls: BTreeMap::from([(wall, [true, false])]),
                from_outer: BTreeSet::new(),
                all,
            })
        };
        objects.set_wall_objects(on_walls(vec![4, 5], false));
        objects.set_lowered_walls(lowered(level + 1, 5, true));
        let below = frame(&mut objects);
        assert!(!matches!(below.objects[&u32::MAX], ObjectStatus::Hidden));
        objects.set_gates(BTreeSet::from([u32::MAX]));
        let gate = frame(&mut objects);
        assert!(matches!(gate.objects[&u32::MAX], ObjectStatus::Hidden));
        objects.set_gates(BTreeSet::new());
        // An object goes with any of its walls, and never without one.
        objects.set_lowered_walls(lowered(level, 6, true));
        let other = frame(&mut objects);
        assert!(!matches!(other.objects[&u32::MAX], ObjectStatus::Hidden));
        // A part of a low wall goes when the view lowers all walls.
        for (low_wall, all) in [(false, true), (true, false), (true, true)] {
            objects.set_wall_objects(on_walls(Vec::new(), low_wall));
            objects.set_lowered_walls(lowered(level, 6, all));
            let hidden = matches!(frame(&mut objects).objects[&u32::MAX], ObjectStatus::Hidden);
            assert_eq!(hidden, low_wall && all);
        }
        objects.set_wall_objects(on_walls(vec![4, 5], false));
        objects.set_lowered_walls(lowered(level, 5, false));
        objects.set_focus_visibility(true);
        let restored = frame(&mut objects);
        assert!(!matches!(restored.objects[&id], ObjectStatus::Hidden));
        assert!(matches!(restored.objects[&u32::MAX], ObjectStatus::Hidden));
        objects.set_lowered_walls(None);
        objects.set_lot_visibility(false, false);
        assert!(matches!(
            frame(&mut objects).objects[&id],
            ObjectStatus::Hidden
        ));
        objects.set_lot_visibility(true, true);
        assert!(!matches!(
            frame(&mut objects).objects[&id],
            ObjectStatus::Hidden
        ));
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed EPs and OPENHOOD_SAVED_LOT_NHD for Aurora Skies"]
    fn saved_aurora_tree_models_use_their_authored_atlases() -> Result<()> {
        let world = PathBuf::from(
            std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("missing save world")?,
        );
        let root = PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("missing game installation")?,
        );
        let user_dir = std::env::var_os("OPENHOOD_USER_DIR").map(PathBuf::from);
        let mut sources = GameInstall::discover_with_user_content(&root, user_dir.as_deref())?
            .sources()
            .to_vec();
        sources.push(oh_vfs::Source::new(&world, 0));
        let vfs = Vfs::new(sources)?;
        let catalog = Catalog::new(&vfs, 0)?;
        let lot = crate::lot_data::installed::read_lot(
            &world,
            "D063545B:00000000:AE66005049690AF0".parse()?,
        )?;
        let appearance = &lot.catalog.object_appearance;
        let mut objects = LotObjects::new(&lot.spec, 32.)?;
        objects.apply_placement_appearance(&appearance.diffuse, &appearance.plant_models);
        let mut resolved = BTreeSet::new();
        let expected = BTreeSet::from([0x989ddc, 0x989de1, 0x98a1b7, 0x98a887]);
        for (object, placement) in lot.spec.objects.iter().zip(objects.placements) {
            if !expected.contains(&object.model.0.instance) {
                continue;
            }
            let (tree, _, lods, _) = load_placed_geometry(&vfs, &catalog, placement.key)?;
            assert_eq!(tree.type_id, types::SPT2);
            let lod = &lods[0];
            assert!(lod.vertical_billboard.is_some());
            let atlas = read_texture(
                &vfs,
                lod.colors[0][0],
                TextureOptions {
                    bc: true,
                    max_dimension: 8192,
                },
            )?;
            assert!(!atlas.data.is_empty());
            resolved.insert(object.model.0.instance);
        }
        assert_eq!(resolved, expected);
        Ok(())
    }
}
