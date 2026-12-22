//! Grown plants near the camera: which ones a frame shows and what the GPU keeps.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anyhow::{Context, Result};
use oh_assets::{AssetRef, AssetServer, AssetState, Handle, LoadedAsset};
use oh_dbpf::Tgi;
use oh_render::preview::{
    prepare_texture_levels, wgpu, GpuImage, Instance, InstanceBuffer, MipLevels, PlantDraw,
    PlantInstances, PlantMesh, PlantPart, PreparedTexture, PreviewRenderer,
};
use oh_vfs::Vfs;

use crate::{
    lot_data::installed::vegetation::{Grown, Portion},
    viewer_data::TextureOptions,
};

/// Kinds uploaded in one frame, so that a turn of the camera stays smooth.
const UPLOADS_PER_FRAME: usize = 2;

/// Most parts that one plant shows at once: branches, fronds and two leaf levels.
const PORTIONS: usize = 4;

/// Range of the indices of a part and whether it wears the bark.
type PartKey = (u32, u32, bool);

/// Bark or atlas with the smaller levels that its file brings.
pub(super) struct PlantImage {
    base: PreparedTexture,
    levels: MipLevels,
}

impl PlantImage {
    fn read(vfs: &Vfs, key: Tgi, options: TextureOptions) -> Result<Self> {
        let entry = vfs
            .find(&key)
            .with_context(|| format!("missing plant texture {key}"))?;
        let (base, levels) = prepare_texture_levels(&vfs.read(&entry)?, options.bc)?;
        anyhow::ensure!(
            base.size.iter().all(|&side| side <= options.max_dimension),
            "texture exceeds the GPU limit"
        );
        Ok(Self { base, levels })
    }

    fn bytes(&self) -> usize {
        self.base.data.len()
            + self
                .levels
                .iter()
                .map(|(_, data)| data.len())
                .sum::<usize>()
    }
}

/// Registers the loader for the textures of grown plants.
pub(super) fn register(server: &mut AssetServer, options: TextureOptions) -> Result<()> {
    server.register(move |vfs, key| {
        let image = PlantImage::read(vfs, key, options)?;
        let bytes = image.bytes();
        Ok(LoadedAsset::new(image, bytes))
    })
}

/// What the GPU can do for a kind of plant in this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlantState {
    Ready,
    Waiting,
    /// It does not fit into the budget or lacks a texture.
    Refused,
}

/// One grown plant of a frame.
pub(super) struct PlantInstance {
    pub kind: Tgi,
    pub placement_index: usize,
    pub transform: Instance,
    pub portions: Vec<Portion>,
    /// Below one near the camera. At zero the plant only casts a shadow.
    pub opacity: f32,
}

/// A kind of plant that is near enough but not on the GPU yet.
struct Wanted {
    grown: Arc<Grown>,
    distance: f32,
    images: Option<BTreeMap<Tgi, AssetRef<PlantImage>>>,
}

/// The grown plants of a frame.
#[derive(Default)]
pub(super) struct PlantFrame {
    pub instances: Vec<PlantInstance>,
    wanted: BTreeMap<Tgi, Wanted>,
    /// Kinds whose texture cannot be read.
    failed: BTreeSet<Tgi>,
    pending: bool,
}

impl PlantFrame {
    /// Asks for a kind. A refused one is tried again whenever a frame is drawn, but
    /// it does not ask for more frames.
    pub(super) fn want(&mut self, kind: Tgi, grown: &Arc<Grown>, distance: f32, state: PlantState) {
        self.pending |= state == PlantState::Waiting;
        let wanted = self.wanted.entry(kind).or_insert_with(|| Wanted {
            grown: Arc::clone(grown),
            distance,
            images: None,
        });
        wanted.distance = wanted.distance.min(distance);
    }

    /// Whether a later frame will show more plants without any input.
    pub(super) fn pending(&self) -> bool {
        self.pending
    }

    /// Requests the textures of the wanted kinds and drops all other requests.
    /// Returns the textures that cannot be read.
    pub(super) fn load_images(
        &mut self,
        server: &AssetServer,
        requests: &mut BTreeMap<Tgi, Handle<PlantImage>>,
    ) -> BTreeMap<Tgi, Arc<str>> {
        let mut missing = BTreeMap::new();
        let mut used = BTreeSet::new();
        for (&kind, wanted) in &mut self.wanted {
            let mut images = BTreeMap::new();
            let mut waiting = false;
            for key in wanted.grown.textures.into_iter().flatten() {
                used.insert(key);
                let request = requests
                    .entry(key)
                    .or_insert_with(|| server.load_at_distance(key, wanted.distance));
                match request.state() {
                    AssetState::Loading => waiting = true,
                    AssetState::Ready(image) => {
                        images.insert(key, image);
                    }
                    AssetState::Failed(error) => {
                        missing.insert(key, error);
                        self.failed.insert(kind);
                    }
                }
            }
            wanted.images = (!waiting).then_some(images);
        }
        requests.retain(|key, _| used.contains(key));
        self.wanted.retain(|kind, _| !self.failed.contains(kind));
        missing
    }
}

/// Triangles, textures and transforms of the plants on the GPU.
#[derive(Default)]
pub(super) struct PlantCache {
    kinds: BTreeMap<Tgi, (PlantMesh, [Option<Tgi>; 2])>,
    images: BTreeMap<Tgi, (GpuImage, u64)>,
    refused: BTreeSet<Tgi>,
    buffer: Option<(InstanceBuffer, usize)>,
    transforms: Vec<Instance>,
    draws: Vec<(Tgi, Vec<PlantPart>, f32)>,
}

impl PlantCache {
    pub(super) fn state(&self, kind: Tgi) -> PlantState {
        if self.kinds.contains_key(&kind) {
            PlantState::Ready
        } else if self.refused.contains(&kind) {
            PlantState::Refused
        } else {
            PlantState::Waiting
        }
    }

    pub(super) fn bytes(&self) -> u64 {
        self.kinds
            .values()
            .map(|(mesh, _)| mesh.bytes())
            .sum::<u64>()
            + self.images.values().map(|(_, bytes)| bytes).sum::<u64>()
            + self.buffer.as_ref().map_or(0, |(buffer, _)| buffer.bytes())
    }

    fn keep(&mut self, keep: impl Fn(&Tgi) -> bool) {
        self.kinds.retain(|kind, _| keep(kind));
        let used: BTreeSet<_> = self
            .kinds
            .values()
            .flat_map(|(_, textures)| textures.iter().flatten().copied())
            .collect();
        self.images.retain(|key, _| used.contains(key));
    }

    /// Makes room for the pictures and all other objects, which come first: drops
    /// the kinds out of view and then, if it must be, every plant.
    pub(super) fn shrink_to(&mut self, limit: u64, frame: &PlantFrame) {
        if self.bytes() > limit {
            let shown: BTreeSet<_> = frame.instances.iter().map(|plant| plant.kind).collect();
            self.keep(|kind| shown.contains(kind));
        }
        if self.bytes() > limit {
            *self = Self {
                refused: std::mem::take(&mut self.refused),
                ..Self::default()
            };
        }
    }

    /// Uploads the nearest wanted kinds and sorts the instances of the frame into
    /// draws. There are at most `capacity` plants, and all of them together may take
    /// `limit` bytes. Returns how many kinds do not fit.
    pub(super) fn prepare(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        renderer: &PreviewRenderer,
        frame: &PlantFrame,
        (capacity, limit): (usize, u64),
    ) -> Result<usize> {
        self.refused.clone_from(&frame.failed);
        if frame.instances.is_empty() && frame.wanted.is_empty() {
            self.plan(frame);
            return Ok(0);
        }
        if !self.reserve(device, capacity * PORTIONS, limit)? {
            let shown = frame.instances.iter().map(|plant| plant.kind);
            let kinds: BTreeSet<_> = shown.chain(frame.wanted.keys().copied()).collect();
            let count = kinds.len();
            self.refused.extend(kinds);
            self.keep(|_| false);
            self.plan(frame);
            return Ok(count);
        }
        self.plan(frame);
        let mut omitted = 0;
        let mut wanted: Vec<_> = frame.wanted.iter().collect();
        wanted.sort_by(|a, b| a.1.distance.total_cmp(&b.1.distance));
        let mut uploads = 0;
        for (&kind, wanted) in wanted {
            let Some(images) = &wanted.images else {
                continue;
            };
            if uploads == UPLOADS_PER_FRAME {
                break;
            }
            let new_images = images
                .iter()
                .filter(|(key, _)| !self.images.contains_key(*key));
            let new_bytes = new_images
                .clone()
                .map(|(_, image)| image.bytes() as u64)
                .sum::<u64>()
                + wanted.grown.bytes() as u64;
            if self.bytes().saturating_add(new_bytes) > limit {
                self.refused.insert(kind);
                omitted += 1;
                continue;
            }
            for (&key, image) in new_images.collect::<Vec<_>>() {
                let gpu = renderer.upload_image_levels(device, queue, &image.base, &image.levels);
                self.images.insert(key, (gpu, image.bytes() as u64));
            }
            let textures = wanted.grown.textures;
            let mesh = PlantMesh::new(
                device,
                &wanted.grown.vertices,
                &wanted.grown.indices,
                textures.map(|key| self.images.get(&key?).map(|(image, _)| image.clone())),
            )?;
            self.kinds.insert(kind, (mesh, textures));
            uploads += 1;
        }
        Ok(omitted)
    }

    /// Solid plants of one kind share a draw, each fading one has its own.
    fn plan(&mut self, frame: &PlantFrame) {
        self.transforms.clear();
        self.draws.clear();
        let mut solid: BTreeMap<Tgi, BTreeMap<PartKey, Vec<Instance>>> = BTreeMap::new();
        for plant in &frame.instances {
            // Dropped since the frame was made. The next frame shows its picture.
            if !self.kinds.contains_key(&plant.kind) {
                continue;
            }
            let instances = plant.portions.iter().map(|portion| {
                let unit = [0., 0., 1., 1.];
                let transform =
                    plant
                        .transform
                        .with_billboard_frames(unit, unit, 0., portion.threshold);
                let Portion { indices, bark, .. } = portion;
                ((indices.start, indices.end, *bark), transform)
            });
            if plant.opacity >= 1. {
                let parts = solid.entry(plant.kind).or_default();
                for (part, transform) in instances {
                    parts.entry(part).or_default().push(transform);
                }
            } else {
                let parts = instances
                    .map(|(part, transform)| push(&mut self.transforms, part, [transform]))
                    .collect();
                self.draws.push((plant.kind, parts, plant.opacity));
            }
        }
        for (kind, parts) in solid {
            let parts = parts
                .into_iter()
                .map(|(part, instances)| push(&mut self.transforms, part, instances))
                .collect();
            self.draws.push((kind, parts, 1.));
        }
    }

    /// Allocates transforms for every plant at once, so that a plant whose triangles
    /// are uploaded can always be drawn. Returns whether they fit.
    fn reserve(&mut self, device: &wgpu::Device, count: usize, limit: u64) -> Result<bool> {
        if self.buffer.as_ref().is_some_and(|(_, size)| *size >= count) {
            return Ok(true);
        }
        self.buffer = None;
        let bytes = InstanceBuffer::allocation_bytes(count, true)?;
        if self.bytes().saturating_add(bytes) > limit || bytes > device.limits().max_buffer_size {
            return Ok(false);
        }
        let buffer = InstanceBuffer::new_with_billboards(device, count)?;
        self.buffer = Some((buffer, count));
        Ok(true)
    }

    pub(super) fn draws(&self) -> Vec<PlantDraw<'_>> {
        self.draws
            .iter()
            .map(|(kind, parts, opacity)| PlantDraw {
                mesh: &self.kinds[kind].0,
                parts,
                opacity: *opacity,
            })
            .collect()
    }

    pub(super) fn instances<'a>(
        &'a self,
        draws: &'a [PlantDraw<'a>],
    ) -> Option<PlantInstances<'a>> {
        let (buffer, _) = self.buffer.as_ref().filter(|_| !draws.is_empty())?;
        Some(PlantInstances {
            buffer,
            transforms: &self.transforms,
            draws,
        })
    }
}

fn push(
    transforms: &mut Vec<Instance>,
    (start, end, bark): PartKey,
    instances: impl IntoIterator<Item = Instance>,
) -> PlantPart {
    let first = transforms.len() as u32;
    transforms.extend(instances);
    PlantPart {
        indices: start..end,
        bark,
        instances: first..transforms.len() as u32,
    }
}
