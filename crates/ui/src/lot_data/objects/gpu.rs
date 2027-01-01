use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

use anyhow::{ensure, Result};
use oh_dbpf::Tgi;
use oh_render::preview::{
    wgpu, BakedLightPart, CameraView, EmissionPart, FullBrightPart, GpuCube, GpuImage, GpuMesh,
    Instance, InstanceBatch, InstanceBuffer, LampMap, MirrorMode, PlantDraw, PlantInstances,
    PreviewRenderer, RenderTarget, SceneInstances,
};

use super::{
    clocks::PosedClock,
    plants::{PlantCache, PlantState},
    BatchKey, ObjectFrame, ObjectInstance, TextureFrame, Upload,
};
use crate::viewer_data::ColorLod;
use oh_formats::rcol::DiffuseUse;
use oh_render::preview::{Influence, SceneSurface, Skinning, SkinningPipeline, Vertex};

/// Counters for one draw and the cache's resident resource payload.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ObjectDrawStats {
    pub instances: usize,
    pub batches: usize,
    pub draw_calls: usize,
    pub omitted_by_budget: usize,
    pub mesh_uploads: usize,
    pub texture_uploads: usize,
    pub resident_bytes: u64,
}

/// The bytes of a cached resource and the number of the draw that last used it.
type Use = (u64, u64);

/// Shared geometry, images and transforms for instanced lot drawing.
pub struct LotObjectGpu {
    budget: u64,
    capacity: usize,
    buffer: InstanceBuffer,
    transforms: Vec<Instance>,
    shadow_transforms: Vec<Instance>,
    meshes: BTreeMap<BatchKey, (GpuMesh, Use, Option<Skinning>)>,
    skinning: Option<SkinningPipeline>,
    images: BTreeMap<TextureFrame, (GpuImage, Use)>,
    draws: u64,
    reflection_probe: Option<(Arc<GpuCube>, u64)>,
    mirror_mode: MirrorMode,
    scene_probe_bytes: u64,
    indicator_bytes: u64,
    plants: PlantCache,
    /// The room that a map of a reflection lacked in the last main view.
    shine_lacks: Option<u64>,
}

/// A prepared and budgeted instance stream for the common scene passes.
pub struct PreparedObjectDraw<'a> {
    buffer: &'a InstanceBuffer,
    transforms: &'a [Instance],
    /// The drawn batches and after them those that only take clicks.
    batches: Vec<InstanceBatch<'a>>,
    drawn: usize,
    plants: &'a PlantCache,
    plant_draws: Vec<PlantDraw<'a>>,
    pub stats: ObjectDrawStats,
}

impl PreparedObjectDraw<'_> {
    /// Borrows the instance stream for drawing alongside structures and terrain.
    pub fn scene_instances(&self) -> SceneInstances<'_> {
        self.scene_instances_with_individual_draws(false)
    }

    pub fn scene_instances_with_individual_draws(
        &self,
        individual_draws: bool,
    ) -> SceneInstances<'_> {
        SceneInstances {
            batches: &self.batches[..self.drawn],
            ..self.pick_instances(individual_draws)
        }
    }

    /// The instances for the cursor, also where a grown plant replaces its picture.
    pub(in crate::lot_data) fn pick_instances(&self, individual_draws: bool) -> SceneInstances<'_> {
        SceneInstances {
            buffer: self.buffer,
            transforms: self.transforms,
            batches: &self.batches,
            individual_draws,
        }
    }

    /// Plants with branches and leaves for [`oh_render::preview::SceneEffects`].
    pub(in crate::lot_data) fn plants(&self) -> Option<PlantInstances<'_>> {
        self.plants.instances(&self.plant_draws)
    }
}

#[derive(Default)]
struct DrawPlan {
    batches: Vec<(BatchKey, Range<u32>)>,
    /// Each fading object has a batch of its own.
    fading: Vec<FadingObject>,
    /// Pictures of grown plants, each drawn by its share.
    pictures: Vec<Picture>,
    /// Pictures that only take clicks.
    pick_only: Vec<(BatchKey, Range<u32>)>,
    stats: ObjectDrawStats,
}

struct FadingObject {
    key: BatchKey,
    instance: u32,
    opacity: f32,
    distance: f32,
}

struct Picture {
    object: FadingObject,
    placement_index: usize,
    /// How much of the picture the grown plant leaves.
    share: f32,
    /// There is only a mesh for the clicks.
    pictureless: bool,
}

impl DrawPlan {
    fn keys(&mut self) -> impl Iterator<Item = &mut BatchKey> {
        let pictures = self.pictures.iter_mut().map(|picture| &mut picture.object);
        let single = self.fading.iter_mut().chain(pictures);
        (self.batches.iter_mut().map(|(key, _)| key)).chain(single.map(|object| &mut object.key))
    }

    /// Draws the pictures by their share. A plant whose triangles did not fit
    /// into this frame shows its whole picture instead.
    fn place_pictures(&mut self, dropped: &BTreeSet<usize>) {
        for picture in std::mem::take(&mut self.pictures) {
            if picture.pictureless && dropped.contains(&picture.placement_index) {
                continue;
            }
            let share = if dropped.contains(&picture.placement_index) {
                1.
            } else {
                picture.share
            };
            let mut object = picture.object;
            if share > 0. {
                object.opacity *= share;
                self.fading.push(object);
            } else {
                let instances = object.instance..object.instance + 1;
                self.pick_only.push((object.key, instances));
            }
        }
    }

    /// The batches to draw, blended ones from far to near, and how many they are.
    /// After them come those that only take clicks.
    fn into_batches(self) -> (Vec<(BatchKey, Range<u32>, f32)>, usize) {
        let mut fading = self.fading;
        fading.sort_by(|a, b| b.distance.total_cmp(&a.distance));
        let mut solid = self.batches;
        solid.sort_by(|a, b| a.0.cmp(&b.0));
        let mut batches: Vec<_> = (solid.into_iter())
            .map(|(key, instances)| (key, instances, 1.))
            .collect();
        batches.extend(fading.into_iter().map(|object| {
            let instances = object.instance..object.instance + 1;
            (object.key, instances, object.opacity)
        }));
        let drawn = batches.len();
        // The cursor passes over what is transparent, so these are not.
        let clicks = self.pick_only.into_iter();
        batches.extend(clicks.map(|(key, instances)| (key, instances, 1.)));
        (batches, drawn)
    }
}

struct CachePlan<'a> {
    meshes: BTreeMap<BatchKey, (&'a ColorLod, Option<&'a PosedClock>)>,
    images: BTreeMap<TextureFrame, (u64, Option<Upload<'a>>)>,
    bytes: u64,
    /// The drawn batches with a map of what they reflect, from near to far. The
    /// plan holds them without it until [`Self::add_shines`].
    shining: Vec<BatchKey>,
}

/// GPU bytes of object color images, including the mip levels generated on upload.
fn mesh_bytes(lod: &ColorLod, key: &BatchKey) -> u64 {
    let parts = (0..lod.mesh.parts.len()).filter_map(|index| key.fullbright_part(lod, index));
    let vertex_bytes = if parts.clone().any(|part| part.tint_scale.is_some()) {
        lod.mesh.vertices.len() as u64 * std::mem::size_of::<[f32; 3]>() as u64
    } else {
        0
    };
    // Each selected material uses the shared two-vec4 uniform layout.
    lod.mesh.buffer_bytes() as u64
        + lod
            .lit_room
            .as_ref()
            .map_or(0, |room| std::mem::size_of_val(room.uvs.as_slice()) as u64)
        + (lod.glow.as_ref()).map_or(0, |glow| std::mem::size_of_val(glow.uvs.as_slice()) as u64)
        + if key.meteor {
            0
        } else {
            PreviewRenderer::particle_jet_bytes(&lod.particle_jets)
        }
        + vertex_bytes
        + key.clock.map_or(0, |(_, _, joints)| {
            lod.mesh.vertices.len() as u64 * (size_of::<Vertex>() + size_of::<Influence>()) as u64
                + joints as u64 * 2 * size_of::<[f32; 16]>() as u64
        })
        + parts.count() as u64 * std::mem::size_of::<[f32; 8]>() as u64
}

impl<'a> CachePlan<'a> {
    /// What the plan takes once it also holds this mesh and its images.
    fn bytes_with(
        &self,
        frame: &ObjectFrame,
        lod: &ColorLod,
        key: &BatchKey,
        images: &BTreeSet<TextureFrame>,
    ) -> u64 {
        let mesh = if self.meshes.contains_key(key) {
            0
        } else {
            mesh_bytes(lod, key)
        };
        let images: u64 = images
            .iter()
            .filter(|key| !self.images.contains_key(*key))
            .map(|&key| frame.planned_image(key).0)
            .sum();
        self.bytes.saturating_add(mesh).saturating_add(images)
    }

    fn draw(
        &mut self,
        frame: &'a ObjectFrame,
        (capacity, budget): (usize, u64),
        transforms: &mut Vec<Instance>,
        mut placements: Option<&mut Vec<usize>>,
    ) -> DrawPlan {
        let mut plan = DrawPlan::default();
        for group in &frame.groups {
            let count = group.instances.len().min(capacity - transforms.len());
            if count == 0 {
                plan.stats.omitted_by_budget += group.instances.len();
                continue;
            }
            let model = &frame.models[&group.key];
            let lod = &model.lods[group.lod_index];
            let key = group.batch_key(model);
            let plain = key.without_shines();
            let image_keys: BTreeSet<_> = plain.images().collect();
            let bytes = self.bytes_with(frame, lod, &plain, &image_keys);
            if bytes > budget {
                plan.stats.omitted_by_budget += group.instances.len();
                continue;
            }
            self.bytes = bytes;
            if !key.shines.is_empty() {
                self.shining.push(key.clone());
            }
            self.meshes
                .entry(plain)
                .or_insert((lod, group.clock.as_ref()));
            for image in image_keys {
                self.images
                    .entry(image)
                    .or_insert_with(|| frame.planned_image(image));
            }
            let start = transforms.len() as u32;
            let (pictures, shown): (Vec<_>, Vec<_>) = group.instances[..count]
                .iter()
                .partition(|instance| instance.picture < 1.);
            let (opaque, fading): (Vec<_>, Vec<_>) = shown
                .into_iter()
                .partition(|instance| instance.opacity >= 1.);
            for instance in opaque.iter().chain(&fading).chain(&pictures) {
                if let Some(indices) = placements.as_deref_mut() {
                    indices.push(if instance.clickable {
                        instance.placement_index
                    } else {
                        super::UNCLICKABLE
                    });
                }
                transforms.push(instance.transform);
            }
            let end = start + opaque.len() as u32;
            let object = |(instance, object): (u32, &&ObjectInstance)| FadingObject {
                key: key.clone(),
                instance,
                opacity: object.opacity,
                distance: object.distance,
            };
            plan.fading.extend((end..).zip(&fading).map(object));
            let first = end + fading.len() as u32;
            plan.pictures
                .extend((first..).zip(&pictures).map(|(index, instance)| Picture {
                    object: object((index, instance)),
                    placement_index: instance.placement_index,
                    share: instance.picture,
                    pictureless: instance.pictureless,
                }));
            if !opaque.is_empty() {
                plan.batches.push((key, start..end));
            }
            plan.stats.omitted_by_budget += group.instances.len() - count;
        }
        plan
    }

    /// Gives the maps of reflections the room that the objects leave, the nearest
    /// `wishes` first. The others are drawn as if they did not shine. Returns the
    /// least room that one of them lacked.
    fn add_shines(
        &mut self,
        frame: &'a ObjectFrame,
        wishes: Vec<BatchKey>,
        budget: u64,
        plans: &mut [&mut DrawPlan],
    ) -> Option<u64> {
        let mut users = BTreeMap::<BatchKey, BTreeSet<BatchKey>>::new();
        if !wishes.is_empty() {
            for key in plans.iter_mut().flat_map(|plan| plan.keys()) {
                let users = users.entry(key.without_shines()).or_default();
                users.insert(key.clone());
            }
        }
        let mut granted = BTreeSet::new();
        let mut lacked = None;
        for key in wishes {
            let plain = key.without_shines();
            let Some(&(lod, clock)) = self.meshes.get(&plain) else {
                continue;
            };
            // The mesh is there twice if others still draw it without this map.
            let shared = (users.get(&plain).into_iter().flatten())
                .any(|user| *user != key && !granted.contains(user));
            let images: BTreeSet<_> = (key.images())
                .filter(|image| !self.images.contains_key(image))
                .collect();
            let bytes = (images.iter().map(|&image| frame.planned_image(image).0)).sum::<u64>()
                + if shared { mesh_bytes(lod, &key) } else { 0 };
            if self.bytes.saturating_add(bytes) > budget {
                lacked = Some(lacked.map_or(bytes, |least: u64| least.min(bytes)));
                continue;
            }
            self.bytes += bytes;
            for image in images {
                self.images.insert(image, frame.planned_image(image));
            }
            if !shared {
                self.meshes.remove(&plain);
            }
            self.meshes.insert(key.clone(), (lod, clock));
            granted.insert(key);
        }
        for key in plans.iter_mut().flat_map(|plan| plan.keys()) {
            if !key.shines.is_empty() && !granted.contains(key) {
                key.shines.clear();
            }
        }
        lacked
    }
}

/// Drops what the draw does not need until the budget holds, and no more, the
/// longest unused first: the main view and the reflection share the cache, and
/// what one of them drops the other uploads again in the same frame.
fn make_room<M, I>(
    mut over: u64,
    (meshes, mesh_use): (&mut BTreeMap<BatchKey, M>, impl Fn(&M) -> Use),
    (images, image_use): (&mut BTreeMap<TextureFrame, I>, impl Fn(&I) -> Use),
    mesh_needed: impl Fn(&BatchKey) -> bool,
    image_needed: impl Fn(&TextureFrame) -> bool,
) {
    if over == 0 {
        return;
    }
    let mut users = BTreeMap::<TextureFrame, usize>::new();
    for image in meshes.keys().flat_map(BatchKey::images) {
        *users.entry(image).or_default() += 1;
    }
    let mut unused: Vec<_> = images
        .iter()
        .filter(|(key, _)| !image_needed(key) && !users.contains_key(key))
        .map(|(key, image)| (image_use(image), *key))
        .collect();
    unused.sort_by_key(|((_, used), _)| *used);
    for ((bytes, _), key) in unused {
        if over == 0 {
            return;
        }
        images.remove(&key);
        over = over.saturating_sub(bytes);
    }
    let mut unused: Vec<_> = meshes
        .iter()
        .filter(|(key, _)| !mesh_needed(key))
        .map(|(key, mesh)| (mesh_use(mesh), key.clone()))
        .collect();
    unused.sort_by_key(|((_, used), _)| *used);
    for ((bytes, _), key) in unused {
        if over == 0 {
            return;
        }
        meshes.remove(&key);
        over = over.saturating_sub(bytes);
        // The mesh's bindings hold its images, so they go together.
        for image in key.images() {
            if let Some(count) = users.get_mut(&image) {
                *count -= 1;
                if *count == 0 && !image_needed(&image) {
                    if let Some(image) = images.remove(&image) {
                        over = over.saturating_sub(image_use(&image).0);
                    }
                }
            }
        }
    }
}

/// Uses the smaller levels a loading thread has made. This is the frame thread.
fn upload_image(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    renderer: &PreviewRenderer,
    (data, levels): Upload<'_>,
    linear: bool,
) -> GpuImage {
    if linear {
        return renderer.upload_baked_lot_image(device, queue, data);
    }
    match levels {
        Some(levels) => renderer.upload_image_levels(device, queue, data, levels),
        None => renderer.upload_image(device, queue, data),
    }
}

impl LotObjectGpu {
    pub(super) fn resident_static_image(&self, frame: TextureFrame) -> Option<u64> {
        (frame.key.type_id != oh_formats::types::ANIM)
            .then(|| self.images.get(&frame).map(|(_, (bytes, _))| *bytes))
            .flatten()
    }

    pub(super) fn plant_state(&self, kind: Tgi) -> PlantState {
        self.plants.state(kind)
    }

    pub(in crate::lot_data) fn set_budget(&mut self, bytes: u64) {
        self.budget = bytes;
    }

    /// Reserves instance space inside the given total GPU payload budget.
    pub fn new(device: &wgpu::Device, capacity: u32, budget: u64) -> Result<Self> {
        let capacity = capacity as usize;
        let bytes = InstanceBuffer::allocation_bytes(capacity, false)?;
        ensure!(
            bytes <= budget,
            "instance buffer exceeds the lot object budget"
        );
        let buffer = InstanceBuffer::new(device, capacity)?;
        Ok(Self {
            budget,
            capacity,
            buffer,
            transforms: Vec::new(),
            shadow_transforms: Vec::new(),
            meshes: BTreeMap::new(),
            skinning: None,
            images: BTreeMap::new(),
            draws: 0,
            reflection_probe: None,
            mirror_mode: MirrorMode::Sharp,
            scene_probe_bytes: 0,
            indicator_bytes: 0,
            plants: PlantCache::default(),
            shine_lacks: None,
        })
    }

    /// Additional models share the same budget, caches and probe as saved placements.
    pub(in crate::lot_data) fn reserve_instances(
        &mut self,
        device: &wgpu::Device,
        count: usize,
    ) -> Result<()> {
        if count <= self.capacity {
            return Ok(());
        }
        let bytes = InstanceBuffer::allocation_bytes(count, false)?;
        let fixed = self.fixed_bytes() - self.buffer.bytes();
        ensure!(
            fixed.saturating_add(bytes) <= self.budget,
            "created instances exceed the lot object budget"
        );
        let mut buffer = InstanceBuffer::new(device, count)?;
        buffer.set_lamp_map(self.buffer.lamp_map().cloned());
        self.buffer = buffer;
        self.capacity = count;
        Ok(())
    }

    /// Lights the pictures of trees at night by the light maps of the world.
    pub(in crate::lot_data) fn set_lamp_map(&mut self, map: Option<LampMap>) {
        self.buffer.set_lamp_map(map);
    }

    pub(in crate::lot_data) fn lamp_map(&self) -> Option<&LampMap> {
        self.buffer.lamp_map()
    }

    /// The minimum shader tier has no reflections on objects.
    pub(super) fn shows_shine(&self) -> bool {
        matches!(self.mirror_mode, MirrorMode::Sharp)
    }

    /// Whether the card has room for another map of a reflection. Otherwise the
    /// map would only take the memory of the CPU from the other images.
    pub(super) fn takes_shine(&self) -> bool {
        self.shine_lacks.is_none()
    }

    pub(in crate::lot_data) fn with_mirror_mode(mut self, mode: MirrorMode) -> Self {
        self.mirror_mode = mode;
        self
    }

    pub(in crate::lot_data) fn set_reflection_probe(
        &mut self,
        probe: Arc<GpuCube>,
        bytes: u64,
    ) -> Result<()> {
        ensure!(
            self.resident_bytes().saturating_add(bytes) <= self.budget,
            "DefaultSpecProbe exceeds the lot object budget"
        );
        self.reflection_probe = Some((probe, bytes));
        Ok(())
    }

    pub(in crate::lot_data) fn reflection_probe(&self) -> Option<Arc<GpuCube>> {
        self.reflection_probe
            .as_ref()
            .map(|(cube, _)| Arc::clone(cube))
    }

    pub(in crate::lot_data) fn reserve_scene_probe(&mut self, bytes: u64) -> Result<()> {
        let other_bytes = self.resident_bytes() - self.scene_probe_bytes;
        ensure!(
            other_bytes.saturating_add(bytes) <= self.budget,
            "exterior reflection probe exceeds the lot object budget"
        );
        self.scene_probe_bytes = bytes;
        Ok(())
    }

    pub(in crate::lot_data) fn reserve_indicators(&mut self, bytes: u64) -> Result<()> {
        let other = self.fixed_bytes() - self.indicator_bytes;
        ensure!(
            other.saturating_add(bytes) <= self.budget,
            "actor indicators exceed the lot object budget"
        );
        self.indicator_bytes = bytes;
        Ok(())
    }

    /// Updates the working set within budget and draws visible groups in one pass.
    pub fn draw(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        renderer: &PreviewRenderer,
        target: &RenderTarget,
        view: &CameraView,
        frame: &ObjectFrame,
    ) -> Result<ObjectDrawStats> {
        let mut prepared = self.prepare(gpu, renderer, frame)?;
        let inputs = prepared.scene_instances();
        prepared.stats.draw_calls = renderer.draw_instances(
            gpu.0,
            gpu.1,
            target,
            view,
            (inputs.buffer, inputs.transforms),
            inputs.batches,
        )?;
        Ok(prepared.stats)
    }

    /// Updates cached GPU geometry and images without submitting a scene pass.
    pub fn prepare(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        renderer: &PreviewRenderer,
        frame: &ObjectFrame,
    ) -> Result<PreparedObjectDraw<'_>> {
        let (draw, _) = self.prepare_view(gpu, renderer, frame, None, None, false)?;
        Ok(draw)
    }

    /// Prepares the main view. `placements` is there only while a cursor needs it.
    pub(in crate::lot_data) fn prepare_with_terrain_shadow(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        renderer: &PreviewRenderer,
        frame: &ObjectFrame,
        shadow: Option<&ObjectFrame>,
        placements: Option<&mut Vec<usize>>,
    ) -> Result<(PreparedObjectDraw<'_>, Option<PreparedObjectDraw<'_>>)> {
        self.prepare_view(gpu, renderer, frame, shadow, placements, true)
    }

    fn prepare_view(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        renderer: &PreviewRenderer,
        frame: &ObjectFrame,
        shadow: Option<&ObjectFrame>,
        placements: Option<&mut Vec<usize>>,
        main_view: bool,
    ) -> Result<(PreparedObjectDraw<'_>, Option<PreparedObjectDraw<'_>>)> {
        let (device, queue) = gpu;
        let transform_bytes = InstanceBuffer::allocation_bytes(self.capacity, false)?;
        let billboard_bytes =
            InstanceBuffer::allocation_bytes(self.capacity, true)? - transform_bytes;
        let mut shared = CachePlan {
            meshes: BTreeMap::new(),
            images: BTreeMap::new(),
            bytes: self.fixed_bytes() - self.buffer.bytes() + transform_bytes,
            shining: Vec::new(),
        };
        shared.bytes -= self.plants.bytes();
        self.transforms.clear();
        self.shadow_transforms.clear();
        let limits = (self.capacity, self.budget);
        let mut main = shared.draw(frame, limits, &mut self.transforms, placements);
        // Main-view atlas frames have priority over additional shadow casters.
        let has_billboards = self.buffer.supports_billboards();
        let fits_billboards = |bytes: u64| {
            billboard_bytes <= device.limits().max_buffer_size
                && bytes.saturating_add(billboard_bytes) <= self.budget
        };
        let main_billboards = (has_billboards
            || self.transforms.iter().any(Instance::uses_billboard_frames))
            && fits_billboards(shared.bytes);
        if main_billboards {
            shared.bytes += billboard_bytes;
        }
        let wishes = std::mem::take(&mut shared.shining);
        let mut shadow =
            shadow.map(|frame| shared.draw(frame, limits, &mut self.shadow_transforms, None));
        let need_billboards = main_billboards
            || (self
                .shadow_transforms
                .iter()
                .any(Instance::uses_billboard_frames)
                && fits_billboards(shared.bytes));
        // The maps of reflections come last, also after the grown plants.
        let mut reserved = self.plants.bytes();
        if need_billboards && !main_billboards {
            reserved += billboard_bytes;
        }
        let shine_limit = self.budget.saturating_sub(reserved);
        let mut plans: Vec<_> = std::iter::once(&mut main).chain(&mut shadow).collect();
        let lacked = shared.add_shines(frame, wishes, shine_limit, &mut plans);
        // A reflection or a probe sees other objects and decides nothing here.
        if main_view {
            let room = shine_limit.saturating_sub(shared.bytes);
            self.shine_lacks = lacked.or(self.shine_lacks.filter(|&bytes| bytes > room));
        }
        if !need_billboards {
            self.buffer.disable_billboards();
        }
        let new_buffer_bytes = if need_billboards && !has_billboards {
            billboard_bytes
        } else {
            0
        };
        let new_mesh_bytes: u64 = shared
            .meshes
            .iter()
            .filter(|(key, _)| !self.meshes.contains_key(*key))
            .map(|(key, (lod, _))| mesh_bytes(lod, key))
            .sum();
        let new_image_bytes: u64 = shared
            .images
            .iter()
            .filter(|(key, _)| !self.images.contains_key(*key))
            .map(|(_, (bytes, _))| *bytes)
            .sum();
        // Grown plants take what the other objects leave.
        let plant_limit = self.budget.saturating_sub(shared.bytes);
        self.plants.shrink_to(plant_limit, &frame.plants);
        // Scene images carry a distinct revision in the high-bit namespace.
        // Drop superseded video frames without waiting for budget pressure.
        self.images.retain(|key, _| {
            key.index & super::media::LIVE_BIT == 0 || shared.images.contains_key(key)
        });
        // Bind groups also retain references to their sampled images.
        self.meshes.retain(|key, _| {
            !key.colors
                .iter()
                .flatten()
                .any(|image| image.index & super::media::LIVE_BIT != 0)
                || shared.meshes.contains_key(key)
        });
        main.stats.omitted_by_budget +=
            self.plants
                .prepare(gpu, renderer, &frame.plants, (self.capacity, plant_limit))?;
        main.place_pictures(&self.plants.dropped(&frame.plants));
        self.draws += 1;
        for key in shared.meshes.keys() {
            if let Some((_, (_, used), _)) = self.meshes.get_mut(key) {
                *used = self.draws;
            }
        }
        for key in shared.images.keys() {
            if let Some((_, (_, used))) = self.images.get_mut(key) {
                *used = self.draws;
            }
        }
        let over = self
            .resident_bytes()
            .saturating_add(new_mesh_bytes)
            .saturating_add(new_image_bytes)
            .saturating_add(new_buffer_bytes)
            .saturating_sub(self.budget);
        make_room(
            over,
            (&mut self.meshes, |(_, size, _)| *size),
            (&mut self.images, |(_, size)| *size),
            |key| shared.meshes.contains_key(key),
            |key| shared.images.contains_key(key),
        );
        if new_buffer_bytes > 0 {
            self.buffer.enable_billboards(device)?;
        }
        for (key, (bytes, data)) in shared.images {
            if let std::collections::btree_map::Entry::Vacant(entry) = self.images.entry(key) {
                let (data, levels) = data.ok_or_else(|| {
                    anyhow::anyhow!("evicted texture still needed by the GPU draw plan")
                })?;
                main.stats.texture_uploads += 1;
                let image = upload_image((device, queue), renderer, (data, levels), key.linear);
                entry.insert((image, (bytes, self.draws)));
            }
        }
        for (key, (lod, clock)) in shared.meshes {
            if let Some((_, _, buffers)) = self.meshes.get(&key) {
                if let (Some(clock), Some(buffers), Some(pipeline)) =
                    (clock, buffers, &self.skinning)
                {
                    pipeline.dispatch(device, queue, buffers, &clock.palette)?;
                }
                continue;
            }
            let mut slots = Vec::new();
            let mut indices = BTreeMap::new();
            let assignments: Vec<_> = key
                .colors
                .iter()
                .enumerate()
                .map(|(part, image)| {
                    let overlay = key.overlays.get(part).copied().flatten();
                    let overlay = overlay.filter(|image| !image.linear);
                    image.map(|base| {
                        let diffuse = lod.diffuse_uses.part(part, key.material);
                        let bits = diffuse.map(|diffuse| {
                            let [r, g, b] = diffuse.color;
                            [r, g, b, diffuse.cutoff].map(f32::to_bits)
                        });
                        let shine = key.shines.get(part).copied().flatten();
                        let shine = shine.zip(diffuse.and_then(|diffuse| diffuse.shine));
                        let shine_key = shine.map(|(map, shine)| {
                            let [r, g, b] = shine.color;
                            let numbers = [r, g, b, shine.power, shine.offset, shine.level];
                            (map, numbers.map(f32::to_bits))
                        });
                        *indices
                            .entry((base, overlay, bits, shine_key))
                            .or_insert_with(|| {
                                let style = if key.video == Some(base.key) {
                                    SceneSurface::Screen
                                } else if let Some((_, ice, bits)) =
                                    key.sculpture.filter(|s| s.0 == base.key)
                                {
                                    SceneSurface::Sculpture {
                                        ice,
                                        parameters: bits.map(f32::from_bits),
                                    }
                                } else if let Some(DiffuseUse { color, cutoff, .. }) = diffuse {
                                    SceneSurface::Material {
                                        color,
                                        cutoff,
                                        shine: shine
                                            .map(|(map, shine)| (&self.images[&map].0, shine)),
                                    }
                                } else {
                                    SceneSurface::Object
                                };
                                slots.push((
                                    &self.images[&base].0,
                                    overlay.map(|image| &self.images[&image].0),
                                    style,
                                ));
                                slots.len() - 1
                            })
                    })
                })
                .collect();
            let materials = renderer.bind_scene_images(device, slots);
            let (assignments, ramps) = assignments
                .split_at_checked(lod.mesh.parts.len())
                .ok_or_else(|| anyhow::anyhow!("incomplete model texture bindings"))?;
            let (mut mesh, skin) = if let Some(clock) = clock {
                if self.skinning.is_none() {
                    self.skinning = Some(SkinningPipeline::new(device)?);
                }
                let pipeline = self
                    .skinning
                    .as_ref()
                    .expect("skinning pipeline initialized");
                let (mesh, buffers) = pipeline.upload(
                    device,
                    renderer,
                    &lod.mesh,
                    (&materials, assignments),
                    &clock.weights()?,
                    clock.palette.len(),
                )?;
                pipeline.dispatch(device, queue, &buffers, &clock.palette)?;
                (mesh, Some(buffers))
            } else {
                (
                    renderer.upload(device, &lod.mesh, &materials, assignments)?,
                    None,
                )
            };
            for (name, part, range) in &lod.geometry_states {
                if key.geometry == Some(*name) {
                    mesh.set_part_draw(*part, range.clone());
                }
            }
            if let Some(room) = &lod.lit_room {
                let mut maps = Vec::new();
                let mut parts = vec![None; lod.mesh.parts.len()];
                for lit in &room.parts {
                    let map = key.overlays.get(lit.part).copied().flatten();
                    if let Some(map) = map.filter(|image| image.linear) {
                        parts[lit.part] = Some(BakedLightPart {
                            lightmap: maps.len(),
                            strength: lit.strength,
                        });
                        maps.push(&self.images[&map].0);
                    }
                }
                renderer.set_mesh_baked_light(device, &mut mesh, &room.uvs, &maps, &parts)?;
            }
            if let Some(glow) = lod.glow.as_ref().filter(|_| lod.lit_room.is_none()) {
                let mut maps = Vec::new();
                let parts: Vec<_> = (0..lod.mesh.parts.len())
                    .map(|part| {
                        let emission = glow.emission(part, key.material)?;
                        let map = key.overlays.get(part).copied().flatten();
                        maps.push(&self.images[&map.filter(|image| image.linear)?].0);
                        Some(EmissionPart {
                            map: maps.len() - 1,
                            light: emission.light,
                            bloom: emission.bloom,
                        })
                    })
                    .collect();
                if !maps.is_empty() {
                    let uvs = glow.uvs(key.material);
                    renderer.set_mesh_emission(device, &mut mesh, &uvs, &maps, &parts)?;
                }
            }
            if key.burned_glass {
                // BurnedWindowGlass produces a degenerate clip position for
                // every vertex. Retain the window frame around the opening.
                for (part, slot) in lod.media_parts.iter().enumerate() {
                    if slot.glass {
                        mesh.suppress_part(part);
                    }
                }
            }
            if !key.meteor && !lod.particle_jets.is_empty() {
                renderer.set_mesh_particle_jets(device, &mut mesh, &lod.particle_jets, ramps)?;
            }
            let parts = (0..lod.mesh.parts.len()).map(|index| key.fullbright_part(lod, index));
            if parts
                .clone()
                .flatten()
                .any(|part| part.tint_scale.is_some())
            {
                let materials: Vec<_> = parts
                    .clone()
                    .map(|part| {
                        let part = part?;
                        Some(FullBrightPart {
                            tint_scale: part.tint_scale?,
                            bloom_factor: part.bloom_factor,
                            alpha_threshold: part.alpha_threshold,
                        })
                    })
                    .collect();
                renderer.set_mesh_fullbright(device, &mut mesh, &lod.vertex_colors, &materials)?;
            }
            if parts
                .clone()
                .flatten()
                .any(|part| part.tint_scale.is_none())
            {
                let factors: Vec<_> = parts
                    .map(|part| {
                        let part = part?;
                        part.tint_scale.is_none().then_some(part.bloom_factor)
                    })
                    .collect();
                renderer.set_mesh_bloom_factors(device, &mut mesh, &factors)?;
            }
            if key.meteor {
                mesh.mark_as_meteor_shadow();
            } else if !lod.mirror_parts.is_empty() {
                mesh.set_mirror_parts_with_mode(
                    &lod.mirror_parts,
                    self.reflection_probe
                        .as_ref()
                        .map(|(probe, _)| Arc::clone(probe)),
                    self.mirror_mode,
                )?;
            }
            let mut blends = lod.blends.clone();
            for &(name, part, state) in &lod.blend_states {
                if key.material == Some(name) {
                    blends.retain(|blend| blend.0 != part);
                    blends.extend(state.map(|state| (part, state)));
                }
            }
            blends.sort_by_key(|blend| blend.0);
            if !key.meteor && !blends.is_empty() {
                renderer.set_mesh_blends(device, &mut mesh, &blends)?;
            }
            let bytes = mesh_bytes(lod, &key);
            self.meshes.insert(key, (mesh, (bytes, self.draws), skin));
            main.stats.mesh_uploads += 1;
        }
        Ok((
            self.finish_draw(main, &self.transforms),
            shadow.map(|plan| self.finish_draw(plan, &self.shadow_transforms)),
        ))
    }

    fn finish_draw<'a>(
        &'a self,
        mut plan: DrawPlan,
        transforms: &'a [Instance],
    ) -> PreparedObjectDraw<'a> {
        let mut stats = std::mem::take(&mut plan.stats);
        let (batches, drawn) = plan.into_batches();
        let batches: Vec<_> = batches
            .into_iter()
            .map(|(key, instances, opacity)| InstanceBatch {
                mesh: &self.meshes[&key].0,
                instances,
                opacity,
            })
            .collect();
        stats.instances = transforms.len();
        stats.batches = drawn;
        stats.resident_bytes = self.resident_bytes();
        PreparedObjectDraw {
            buffer: &self.buffer,
            transforms,
            batches,
            drawn,
            plants: &self.plants,
            plant_draws: self.plants.draws(),
            stats,
        }
    }

    fn resident_bytes(&self) -> u64 {
        self.fixed_bytes()
            + self
                .meshes
                .values()
                .map(|(_, (bytes, _), _)| bytes)
                .sum::<u64>()
            + self
                .images
                .values()
                .map(|(_, (bytes, _))| bytes)
                .sum::<u64>()
    }

    fn fixed_bytes(&self) -> u64 {
        self.buffer.bytes()
            + self.scene_probe_bytes
            + self.indicator_bytes
            + self.plants.bytes()
            + self
                .reflection_probe
                .as_ref()
                .map_or(0, |(_, bytes)| *bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use oh_assets::AssetServer;
    use oh_dbpf::Tgi;
    use oh_formats::types;
    use oh_vfs::Vfs;

    use super::*;
    use crate::{
        lot_data::{
            demo,
            objects::{media::FrameModel, LotObjects, ObjectGroup, ObjectInstance, ObjectModel},
        },
        viewer_data::{PartFullBright, TextureOptions},
    };

    #[test]
    fn plans_a_gpu_resident_texture_without_a_cpu_payload() {
        let key = TextureFrame {
            key: Tgi {
                type_id: types::DDS,
                group: 0,
                instance: 1,
            },
            index: 0,
            linear: false,
        };
        let mut frame = ObjectFrame::default();
        frame.resident_images.insert(key, 16);
        let (bytes, upload) = frame.planned_image(key);
        assert_eq!(bytes, 16);
        assert!(upload.is_none());
    }

    #[test]
    fn a_full_cache_drops_no_more_than_the_draw_lacks() {
        let tgi = |instance| Tgi {
            type_id: types::DDS,
            group: 0,
            instance,
        };
        let image = |instance| TextureFrame {
            key: tgi(instance),
            index: 0,
            linear: false,
        };
        let mesh = |id, images: &[u64]| BatchKey {
            burned_glass: false,
            sculpture: None,
            video: None,
            clock: None,
            meteor: false,
            mesh: tgi(id),
            lod: 0,
            colors: images.iter().map(|&id| Some(image(id))).collect(),
            overlays: Vec::new(),
            shines: Vec::new(),
            geometry: None,
            material: None,
            fullbright_placement: None,
        };
        // Image 1 belongs to no mesh, image 3 to two of them.
        let left = |over, needed: u64, used: [u64; 3]| {
            let mut meshes = BTreeMap::from([
                (mesh(1, &[2, 3]), (10, used[0])),
                (mesh(2, &[3]), (10, used[1])),
                (mesh(3, &[4, 4]), (10, used[2])),
            ]);
            let mut images = BTreeMap::from([1, 2, 3, 4].map(|id| (image(id), (100, 0))));
            make_room(
                over,
                (&mut meshes, |size| *size),
                (&mut images, |size| *size),
                |key| key.mesh == tgi(needed),
                |key| {
                    mesh(needed, &[needed + 1])
                        .images()
                        .any(|used| used == *key)
                },
            );
            let meshes: Vec<_> = meshes.keys().map(|key| key.mesh.instance).collect();
            let images: Vec<_> = images.keys().map(|key| key.key.instance).collect();
            (meshes, images)
        };
        assert_eq!(left(0, 3, [0; 3]), (vec![1, 2, 3], vec![1, 2, 3, 4]));
        assert_eq!(left(100, 3, [0; 3]), (vec![1, 2, 3], vec![2, 3, 4]));
        assert_eq!(left(101, 3, [0; 3]), (vec![2, 3], vec![3, 4]));
        assert_eq!(left(220, 3, [0; 3]), (vec![3], vec![4]));
        assert_eq!(left(u64::MAX, 2, [0; 3]), (vec![2], vec![3]));
        // What the last draw used stays while something older can go.
        assert_eq!(left(101, 3, [2, 1, 2]), (vec![1, 3], vec![2, 3, 4]));
        assert_eq!(left(120, 1, [2, 2, 1]), (vec![1, 2], vec![2, 3]));
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn an_image_goes_to_the_gpu_with_the_levels_of_its_loading_thread() -> Result<()> {
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let image = oh_render::preview::PreparedTexture {
            size: [8, 8],
            row_pitch: 32,
            layout: oh_render::preview::PixelLayout::Rgba8,
            data: vec![255; 256],
        };
        // Made by the frame thread there would be four of them.
        let levels = vec![([4, 4], vec![255; 64])];
        let uploaded =
            |levels| super::upload_image((&device, &queue), &preview, (&image, levels), false);
        assert_eq!(uploaded(Some(&levels)).level_count(), 2);
        assert_eq!(uploaded(None).level_count(), 4);
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed game, Aurora save, and a wgpu adapter"]
    fn streams_the_aurora_family_lot_within_its_cpu_budget() -> Result<()> {
        use crate::lot_data::{
            structures::{BuildingView, RoofVisibility},
            viewer::{open_lot_with_install, LotFrameOptions},
        };
        use anyhow::Context;
        use oh_render::preview::{CascadeSettings, SceneLight, SceneRenderer};
        use std::path::Path;

        let package =
            std::env::var("OPENHOOD_SAVED_LOT_NHD").context("set OPENHOOD_SAVED_LOT_NHD")?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let spec = format!("world:{package}#D063545B:00000000:AE66005049690AF0");
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::PRIMARY;
        let gpu = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
                ..Default::default()
            }))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let target = RenderTarget::new(&device, [640, 360]);
        let budget = 256 << 20;
        let started = Instant::now();
        let mut lot = open_lot_with_install(
            &spec,
            &[],
            (Some(Path::new(&game)), None),
            0,
            budget,
            (&device, &queue),
            &preview,
        )?;
        let camera = lot.start.view(target.size)?;
        let options = LotFrameOptions {
            view: BuildingView::Exterior,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
        };
        let mut cpu_peak = 0;
        let mut gpu_peak = 0;
        let mut checkpoint = Instant::now();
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
            cpu_peak = cpu_peak.max(status.cpu_cache_bytes);
            gpu_peak = gpu_peak.max(status.object_gpu_bytes);
            assert!(cpu_peak <= budget);
            if checkpoint.elapsed() >= Duration::from_secs(45) {
                eprintln!(
                    "Aurora assets after {:.1}s: {} drawn, {} loading, {} pending, CPU {} resident, GPU {} resident, {} over GPU budget",
                    started.elapsed().as_secs_f64(), status.drawn, status.loading, status.pending_resources,
                    status.cpu_cache_bytes, status.object_gpu_bytes, status.over_budget,
                );
                checkpoint = Instant::now();
            }
            if status.loading == 0 && status.pending_resources == 0 {
                let budget_failures = status
                    .issues
                    .iter()
                    .filter(|issue| issue.contains("resident asset budget exceeded"))
                    .count();
                println!(
                    "Aurora asset stream {:.2}s, CPU resident peak={cpu_peak}, GPU peak={gpu_peak}, draws={}, placements={}, loads={}, issues={}, over GPU budget={}, resident budget failures={budget_failures}",
                    started.elapsed().as_secs_f64(),
                    status.drawn,
                    status.placed,
                    status.resource_loads,
                    status.issues.len(),
                    status.over_budget,
                );
                assert!(status.drawn > 0);
                assert_eq!(budget_failures, 0);
                let stable_loads = status.resource_loads;
                for _ in 0..3 {
                    let (steady, _) = lot.draw(
                        (&device, &queue),
                        &preview,
                        &renderer,
                        &target,
                        &camera,
                        &options,
                    )?;
                    device.poll(wgpu::PollType::wait_indefinitely())?;
                    assert_eq!(
                        steady.resource_loads, stable_loads,
                        "resident GPU textures must not decode again"
                    );
                }
                return Ok(());
            }
            ensure!(
                started.elapsed() < Duration::from_secs(550),
                "object assets did not settle ({} loading, {} pending, CPU peak={cpu_peak})",
                status.loading,
                status.pending_resources
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn fullbright_budget_and_batch_identity_follow_the_selected_diffuse() -> Result<()> {
        let mesh = demo::courtyard().objects[0].model.0;
        let mut model = ObjectModel {
            lods: demo::model(mesh)?.expect("demo model"),
            radius: 0.,
            fade: None,
        };
        let texture = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let authored = texture(types::ANIM, 1);
        let fallback = texture(types::DDS, 2);
        let mut group = ObjectGroup {
            clock: None,
            meteor: false,
            key: mesh,
            lod: 0,
            instances: Vec::new(),
            lod_index: 0,
            distance: 0.,
            surface: Default::default(),
            overlays: Vec::new(),
            shines: Vec::new(),
            colors: vec![Some(TextureFrame {
                key: authored,
                index: 1,
                linear: false,
            })],
        };
        let tint_scale = [0.25, 0.5, 0.75];
        model.lods[0].fullbright_parts = vec![Some(PartFullBright {
            texture: authored,
            tint_scale: Some(tint_scale),
            bloom_factor: 0.,
            alpha_threshold: Some(1.),
        })]
        .into();
        model.lods[0].placement_diffuse[0] = true;
        let animated = group.batch_key(&model);
        let geometry = model.lods[0].mesh.buffer_bytes() as u64;
        let vertex_bytes = model.lods[0].mesh.vertices.len() as u64 * 12;
        assert_eq!(
            animated
                .fullbright_part(&model.lods[0], 0)
                .map(|part| (part.tint_scale, part.alpha_threshold)),
            Some((Some(tint_scale), Some(1.)))
        );
        assert_eq!(
            mesh_bytes(&model.lods[0], &animated),
            geometry + 32 + vertex_bytes
        );
        let legacy_part = model.lods[0].fullbright_parts[0].as_mut().unwrap();
        legacy_part.tint_scale = None;
        legacy_part.bloom_factor = 0.5;
        assert_eq!(mesh_bytes(&model.lods[0], &animated), geometry + 32);

        group.colors[0] = Some(TextureFrame {
            key: fallback,
            index: 0,
            linear: false,
        });
        assert!(group
            .batch_key(&model)
            .fullbright_part(&model.lods[0], 0)
            .is_none());
        group.surface.diffuse = Some(fallback);
        assert!(group
            .batch_key(&model)
            .fullbright_part(&model.lods[0], 0)
            .is_none());

        model.lods[0].fullbright_parts[0].as_mut().unwrap().texture = texture(types::TXTC, 3);
        let replacement = group.batch_key(&model);
        group.surface.diffuse = None;
        let unrelated = group.batch_key(&model);
        assert!(replacement != unrelated);
        assert_eq!(
            replacement
                .fullbright_part(&model.lods[0], 0)
                .map(|part| part.bloom_factor),
            Some(0.5)
        );
        assert_eq!(mesh_bytes(&model.lods[0], &unrelated), geometry);

        model.lods[0].fullbright_parts[0] = None;
        assert!(replacement.fullbright_part(&model.lods[0], 0).is_none());
        Ok(())
    }

    #[test]
    fn a_fading_tree_has_its_own_batch_and_can_let_clicks_through() -> Result<()> {
        let mesh = demo::courtyard().objects[0].model.0;
        let model = ObjectModel {
            lods: demo::model(mesh)?.expect("demo model"),
            radius: 0.,
            fade: None,
        };
        let instance = |placement_index, opacity, clickable| ObjectInstance {
            id: 0,
            model: mesh,
            transform: Instance::new([placement_index as f32, 0., 0.], 1., 0.),
            placement_index,
            opacity,
            clickable,
            picture: 1.,
            pictureless: false,
            in_room: false,
            distance: 0.,
        };
        let frame = ObjectFrame {
            groups: vec![ObjectGroup {
                clock: None,
                meteor: false,
                key: mesh,
                lod: 0,
                instances: vec![
                    instance(5, 0., false),
                    instance(6, 1., true),
                    instance(7, 0.9, true),
                    instance(8, 0.4, false),
                    ObjectInstance {
                        picture: 0.,
                        ..instance(9, 1., true)
                    },
                    ObjectInstance {
                        picture: 0.5,
                        ..instance(10, 0.8, true)
                    },
                    ObjectInstance {
                        picture: 0.,
                        pictureless: true,
                        ..instance(11, 1., true)
                    },
                ],
                lod_index: 0,
                distance: 0.,
                surface: Default::default(),
                overlays: Vec::new(),
                shines: Vec::new(),
                colors: Vec::new(),
            }],
            models: BTreeMap::from([(mesh, FrameModel::Resident(Arc::new(model)))]),
            ..Default::default()
        };
        let mut cache = CachePlan {
            meshes: BTreeMap::new(),
            images: BTreeMap::new(),
            bytes: 0,
            shining: Vec::new(),
        };
        let (mut transforms, mut placements) = (Vec::new(), Vec::new());
        let mut plan = |dropped: &[usize]| {
            transforms.clear();
            placements.clear();
            let mut plan = cache.draw(
                &frame,
                (8, u64::MAX),
                &mut transforms,
                Some(&mut placements),
            );
            plan.place_pictures(&dropped.iter().copied().collect());
            let fading: Vec<_> = plan
                .fading
                .iter()
                .map(|tree| (tree.instance, tree.opacity))
                .collect();
            assert_eq!(plan.batches[0].1, 0..1);
            let (batches, drawn) = plan.into_batches();
            let clicks: Vec<_> = batches[drawn..]
                .iter()
                .map(|(_, range, opacity)| (range.clone(), *opacity))
                .collect();
            (fading, clicks)
        };
        // The picture behind a grown plant only takes clicks.
        let (fading, clicks) = plan(&[]);
        assert_eq!(fading, [(1, 0.), (2, 0.9), (3, 0.4), (5, 0.4)]);
        assert_eq!(clicks, [(4..5, 1.), (6..7, 1.)]);
        // Without room for the triangles the pictures are back in the same frame.
        // A plant that has none is not there at all.
        let (fading, clicks) = plan(&[9, 10, 11]);
        assert_eq!(fading, [(1, 0.), (2, 0.9), (3, 0.4), (4, 1.), (5, 0.8)]);
        assert!(clicks.is_empty());
        let skip = crate::lot_data::objects::UNCLICKABLE;
        assert_eq!(placements, [6, skip, 7, skip, 9, 10, 11]);
        Ok(())
    }

    #[test]
    fn camera_budget_reuses_shared_casters_and_skips_additional_meshes() -> Result<()> {
        let assets = demo::open_assets(
            Vfs::new(Vec::new())?,
            1,
            8 * 1024 * 1024,
            0,
            TextureOptions {
                bc: false,
                max_dimension: 64,
            },
        )?;
        let camera = CameraView::look_at([5., 3., 12.], [5., 3., 5.], 1., [0.1, 40.])?;
        let load_frame = |model| -> Result<ObjectFrame> {
            let mut lot = demo::courtyard();
            lot.objects
                .retain(|object| object.model.0.instance == model);
            lot.objects.truncate(1);
            lot.objects[0].position = [5., 0., 5.];
            wait_for_draw(&assets, &mut LotObjects::new(&lot, 32.)?, &camera)
        };
        let main_frame = load_frame(1)?;
        let extra_caster = load_frame(2)?;
        let mut cache = CachePlan {
            meshes: BTreeMap::new(),
            images: BTreeMap::new(),
            bytes: 0,
            shining: Vec::new(),
        };
        let mut camera_transforms = Vec::new();
        let mut placements = Vec::new();
        let main = cache.draw(
            &main_frame,
            (1, u64::MAX),
            &mut camera_transforms,
            Some(&mut placements),
        );
        assert_eq!(
            placements,
            [main_frame.groups[0].instances[0].placement_index]
        );
        let budget = cache.bytes;
        let mut caster_transforms = Vec::new();
        let shared = cache.draw(&main_frame, (1, budget), &mut caster_transforms, None);
        assert_eq!(shared.stats.omitted_by_budget, 0);
        assert_eq!(caster_transforms.len(), 1);
        caster_transforms.clear();
        let mut omitted = Vec::new();
        let shadow = cache.draw(
            &extra_caster,
            (1, budget),
            &mut caster_transforms,
            Some(&mut omitted),
        );
        assert!(omitted.is_empty());
        assert_eq!(shadow.stats.omitted_by_budget, 1);
        assert!(caster_transforms.is_empty());
        assert_eq!(camera_transforms.len(), 1);
        assert_eq!(main.stats.omitted_by_budget, 0);
        assert_eq!(cache.meshes.len(), 1);
        Ok(())
    }

    #[test]
    fn reflections_take_only_the_room_that_all_objects_leave() -> Result<()> {
        let image = |instance| TextureFrame {
            key: Tgi {
                type_id: types::DDS,
                group: 0,
                instance,
            },
            index: 0,
            linear: false,
        };
        let mut models = demo::courtyard().objects;
        models.dedup_by_key(|object| object.model.0);
        let mut frame = ObjectFrame::default();
        // The third one is the first again, where nothing is reflected.
        for (index, object) in [0, 1, 0].into_iter().enumerate() {
            let key = models[object].model.0;
            let lods = demo::model(key)?.expect("demo model");
            let parts = lods[0].mesh.parts.len();
            let model = ObjectModel {
                lods,
                radius: 0.,
                fade: None,
            };
            let model = FrameModel::Resident(Arc::new(model));
            frame.models.insert(key, model);
            let shines = match index {
                2 => Vec::new(),
                _ => vec![Some(image(10 + object as u64)); parts],
            };
            frame.groups.push(ObjectGroup {
                clock: None,
                meteor: false,
                key,
                lod: 0,
                instances: vec![ObjectInstance {
                    id: index as u32,
                    model: key,
                    transform: Instance::new([0.; 3], 1., 0.),
                    placement_index: index,
                    opacity: 1.,
                    clickable: true,
                    picture: 1.,
                    pictureless: false,
                    in_room: index == 2,
                    distance: index as f32,
                }],
                lod_index: 0,
                distance: index as f32,
                surface: Default::default(),
                overlays: Vec::new(),
                shines,
                colors: vec![Some(image(object as u64)); parts],
            });
        }
        for (id, bytes) in [(0, 100), (1, 100), (10, 1000), (11, 50)] {
            frame.resident_images.insert(image(id), bytes);
        }
        let plan = |budget| {
            let mut cache = CachePlan {
                meshes: BTreeMap::new(),
                images: BTreeMap::new(),
                bytes: 0,
                shining: Vec::new(),
            };
            let mut plan = cache.draw(&frame, (3, budget), &mut Vec::new(), None);
            let plain = cache.bytes;
            let wishes = std::mem::take(&mut cache.shining);
            let lacked = cache.add_shines(&frame, wishes, budget, &mut [&mut plan]);
            assert!(cache.bytes <= budget);
            assert!(plan
                .batches
                .iter()
                .all(|(k, _)| cache.meshes.contains_key(k)));
            let shines: Vec<_> = (plan.batches.iter())
                .map(|(key, _)| !key.shines.is_empty())
                .collect();
            (plan.stats.omitted_by_budget, shines, lacked, plain)
        };
        let (omitted, shines, lacked, plain) = plan(u64::MAX);
        assert_eq!((omitted, lacked), (0, None));
        assert_eq!(shines, [true, true, false]);
        // No map takes the place of an object, however near its own one is.
        let (omitted, shines, lacked, _) = plan(plain);
        assert_eq!((omitted, lacked), (0, Some(50)));
        assert_eq!(shines, [false; 3]);
        // The first mesh would be there twice, with its map and without.
        let (omitted, shines, lacked, _) = plan(plain + 1000);
        assert_eq!((omitted, shines), (0, vec![false, true, false]));
        assert!(lacked > Some(1000));
        Ok(())
    }

    #[test]
    #[ignore = "requires installed P01 packages, the saved Aurora Skies world and a GPU"]
    fn saved_alarm_clock_updates_only_its_own_gpu_vertices() -> Result<()> {
        use crate::lot_data::{
            installed,
            objects::{open_assets, ClockPose},
        };
        use anyhow::Context;
        use glam::{Quat, Vec3};
        use oh_vfs::{GameInstall, Source};
        use std::path::PathBuf;

        let world = PathBuf::from(
            std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("missing saved world")?,
        );
        let game =
            PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("missing installation")?);
        let mut sources = GameInstall::discover_with_user_content(&game, None)?
            .sources()
            .to_vec();
        sources.push(Source::new(&world, 0));
        let vfs = Vfs::new(sources)?;
        let mut lot = installed::read_lot(&world, "D063545B:00000000:AE660050496909A0".parse()?)?;
        let _ = lot.catalog.attachments.apply(&mut lot.spec, &vfs);
        let guid = 0xae66_0050_4bbb_9fe0;
        let other = guid ^ (1u64 << 48);
        let mut ids = lot.catalog.object_appearance.native_ids;
        let id = *ids
            .iter()
            .find(|(_, value)| **value == guid)
            .context("missing saved GUID")?
            .0;
        lot.spec.objects.retain(|object| object.id == id);
        let saved = lot
            .spec
            .objects
            .first()
            .context("missing rendered clock placement")?;
        assert_eq!(saved.model.0.instance, 0x518);
        let mut control = saved.clone();
        control.id = u32::MAX;
        ids.insert(control.id, other);
        lot.spec.objects.push(control);
        let mut objects = LotObjects::new(&lot.spec, 32.)?;
        objects.bind_native_ids(&ids, &Default::default());
        let center = objects.placements[0].position;
        let camera = CameraView::look_at(
            // The clock keeps its movable hands only in the LOD of the nearest 1.6 m.
            (center + Vec3::Z).to_array(),
            center.to_array(),
            1.,
            [0.01, 30.],
        )?;
        let assets = open_assets(
            vfs,
            2,
            128 << 20,
            0,
            TextureOptions {
                bc: false,
                max_dimension: 2048,
            },
        )?;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let renderer = PreviewRenderer::new(&device, &queue);
        let mut gpu = LotObjectGpu::new(&device, 2, 128 << 20)?;
        for (n, world_seconds) in [0.0_f32, 900.0, 44_148.8].into_iter().enumerate() {
            let angle = |period_minutes: f32| {
                -std::f32::consts::TAU * ((world_seconds / (period_minutes * 60.0)) % 1.0)
            };
            let rig = "8EAF13DE:00000000:47FE78D410D24705".parse()?;
            objects.set_clock_poses(&[ClockPose {
                translations: Vec::new(),
                guid,
                rig,
                rotations: vec![
                    (0x257e78e0, Quat::from_rotation_z(angle(60.)).to_array()),
                    (0x4ee4847a, Quat::from_rotation_z(angle(720.)).to_array()),
                ],
            }]);
            let deadline = Instant::now() + Duration::from_secs(30);
            let frame = loop {
                let frame = objects.update(&assets, &camera);
                if frame.groups.len() == 2 {
                    break frame;
                }
                ensure!(
                    Instant::now() < deadline,
                    "clock failed to load: {:?}",
                    frame.objects
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            let group = frame.groups.iter().find(|g| g.clock.is_some()).unwrap();
            let model = &frame.models[&group.key];
            let lod = &model.lods[group.lod_index];
            let key = group.batch_key(model);
            let clock = group.clock.as_ref().unwrap();
            let prepared = gpu.prepare((&device, &queue), &renderer, &frame)?;
            assert_eq!(prepared.stats.instances, 2);
            assert_eq!(prepared.stats.batches, 2);
            assert_eq!(prepared.stats.mesh_uploads, if n == 0 { 2 } else { 0 });
            let buffers = gpu.meshes[&key].2.as_ref().unwrap();
            assert_eq!(
                gpu.meshes
                    .values()
                    .filter(|(_, _, skin)| skin.is_some())
                    .count(),
                1
            );
            let size = size_of_val(lod.mesh.vertices.as_slice()) as u64;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("P01 clock readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(buffers.vertices(), 0, &readback, 0, size);
            queue.submit([encoder.finish()]);
            let slice = readback.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            device.poll(wgpu::PollType::wait_indefinitely())?;
            rx.recv()??;
            let bytes = slice.get_mapped_range()?;
            let actual: &[Vertex] = bytemuck::cast_slice(&bytes);
            let mut moved = 0;
            for ((vertex, bind), (bones, weights)) in actual
                .iter()
                .zip(&lod.mesh.vertices)
                .zip(clock.skin.influences())
            {
                let pos = Vec3::from_array(bind.position);
                let normal = Vec3::from_array(bind.normal);
                let mut expected = pos;
                let mut expected_normal = normal;
                if weights.iter().any(|&w| w > 0.) {
                    expected = Vec3::ZERO;
                    expected_normal = Vec3::ZERO;
                    for (&bone, &weight) in bones.iter().zip(weights) {
                        let matrix = clock.palette[bone as usize];
                        expected += matrix.transform_point3(pos) * weight;
                        expected_normal +=
                            matrix.inverse().transpose().transform_vector3(normal) * weight;
                    }
                    expected_normal = expected_normal.normalize_or_zero();
                }
                assert!(Vec3::from_array(vertex.position).abs_diff_eq(expected, 1e-5));
                assert!(Vec3::from_array(vertex.normal).abs_diff_eq(expected_normal, 1e-5));
                assert_eq!(vertex.uv, bind.uv);
                moved += usize::from(!Vec3::from_array(vertex.position).abs_diff_eq(pos, 1e-5));
            }
            eprintln!(
                "{} at {world_seconds}s: {moved}/{} vertices moved",
                adapter.get_info().name,
                actual.len()
            );
            if n == 0 {
                assert_eq!(moved, 0);
            } else {
                assert!((30..=38).contains(&moved), "{moved} moved clock vertices");
            }
        }
        assert!(pollster::block_on(scope.pop()).is_none());
        Ok(())
    }

    #[test]
    #[ignore = "requires a GPU adapter without a window"]
    fn created_models_share_a_gpu_batch_and_leave_after_detach() -> Result<()> {
        use super::super::CreatedPlacement;
        use glam::Vec3;

        let assets = demo::open_assets(
            Vfs::new(Vec::new())?,
            1,
            8 << 20,
            0,
            TextureOptions {
                bc: false,
                max_dimension: 64,
            },
        )?;
        let camera = CameraView::look_at([5., 3., 12.], [5., 3., 5.], 1., [0.1, 40.])?;
        let mut lot = demo::courtyard();
        let item = CreatedPlacement {
            guid: 1,
            handle: 1,
            key: lot.objects[0].model.0,
            catalog: None,
            parent: None,
            position: Vec3::new(5., 0., 5.),
            scale: 1.,
            yaw: 0.,
            tilt: None,
            level: lot.levels[0].id,
            in_room: false,
            allow_hiding: false,
            meteor: None,
        };
        let other = CreatedPlacement {
            guid: 2,
            handle: 2,
            position: item.position + Vec3::X,
            ..item
        };
        lot.objects.clear();
        let mut objects = LotObjects::new(&lot, 32.)?;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let renderer = PreviewRenderer::new(&device, &queue);
        let mut gpu = LotObjectGpu::new(&device, 1, 8 << 20)?;
        let count = objects.set_created_models(&[item, other])?;
        gpu.reserve_instances(&device, count)?;
        let frame = wait_for_draw(&assets, &mut objects, &camera)?;
        let draw = gpu.prepare((&device, &queue), &renderer, &frame)?;
        assert_eq!(draw.stats.instances, 2);
        assert_eq!(draw.stats.batches, 1);
        assert_eq!(draw.stats.omitted_by_budget, 0);
        assert_eq!(
            draw.transforms[1].transform_point([0.; 3]),
            other.position.to_array()
        );
        let color_parts = draw.scene_instances().draw_calls();
        assert!(color_parts > 0);
        assert_eq!(
            draw.scene_instances_with_individual_draws(true)
                .draw_calls(),
            2 * color_parts
        );
        let caster = CreatedPlacement {
            meteor: Some((1., glam::Mat3::IDENTITY)),
            ..other
        };
        objects.set_created_models(&[item, caster])?;
        let mixed = objects.update(&assets, &camera);
        let draw = gpu.prepare((&device, &queue), &renderer, &mixed)?;
        assert_eq!(draw.stats.batches, 2);
        assert_eq!(
            draw.scene_instances_with_individual_draws(true)
                .draw_calls(),
            color_parts
        );
        objects.set_created_models(&[item, other])?;
        let reset = objects.update(&assets, &camera);
        let draw = gpu.prepare((&device, &queue), &renderer, &reset)?;
        assert_eq!(draw.stats.batches, 1);
        assert_eq!(draw.stats.instances, 2);
        objects.set_created_models(&[])?;
        assert!(objects.models.is_empty());
        let empty = objects.update(&assets, &camera);
        let draw = gpu.prepare((&device, &queue), &renderer, &empty)?;
        assert_eq!(draw.stats.instances, 0);
        assert_eq!(draw.stats.batches, 0);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        assert!(pollster::block_on(scope.pop()).is_none());
        Ok(())
    }

    fn wait_for_draw(
        assets: &AssetServer,
        objects: &mut LotObjects,
        camera: &CameraView,
    ) -> Result<ObjectFrame> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let frame = objects.update(assets, camera);
            if !frame.groups.is_empty() {
                return Ok(frame);
            }
            ensure!(Instant::now() < deadline, "demo object did not load");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
