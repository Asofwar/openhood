//! Grown plants near the camera: which ones a frame shows and what the GPU keeps.
use std::{
    cmp::Ordering,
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
    pub distance: f32,
    pub transform: Instance,
    pub portions: Vec<Portion>,
    /// Below one near the camera. At zero the plant only casts a shadow.
    pub opacity: f32,
    /// It only keeps the rain out.
    pub out_of_view: bool,
}

/// A kind of plant that is near enough but not on the GPU yet.
struct Wanted {
    grown: Arc<Grown>,
    distance: f32,
    /// The camera sees a plant of it. Otherwise it only keeps the rain out.
    in_view: bool,
    images: Option<BTreeMap<Tgi, AssetRef<PlantImage>>>,
}

/// Orders kinds by whether they are in view and how far away they are: first those
/// in view, then the nearest.
fn needed_first(a: (bool, f32), b: (bool, f32)) -> Ordering {
    b.0.cmp(&a.0).then(a.1.total_cmp(&b.1))
}

/// The grown plants of a frame.
#[derive(Default)]
pub(super) struct PlantFrame {
    pub instances: Vec<PlantInstance>,
    wanted: BTreeMap<Tgi, Wanted>,
    /// Kinds whose texture cannot be read.
    failed: BTreeSet<Tgi>,
    /// Kinds in view whose texture found no room in the memory.
    pub waiting_for_memory: usize,
    pending: bool,
}

impl PlantFrame {
    /// Asks for a kind. A refused one is tried again whenever a frame is drawn, but
    /// it does not ask for more frames.
    pub(super) fn want(
        &mut self,
        kind: Tgi,
        grown: &Arc<Grown>,
        (distance, in_view): (f32, bool),
        state: PlantState,
    ) {
        self.pending |= state == PlantState::Waiting;
        let wanted = self.wanted.entry(kind).or_insert_with(|| Wanted {
            grown: Arc::clone(grown),
            distance,
            in_view,
            images: None,
        });
        wanted.distance = wanted.distance.min(distance);
        wanted.in_view |= in_view;
    }

    /// The kinds in view with the distances of their nearest plants.
    fn shown(&self) -> BTreeMap<Tgi, f32> {
        let mut shown = BTreeMap::new();
        for plant in self.instances.iter().filter(|plant| !plant.out_of_view) {
            let distance = shown.entry(plant.kind).or_insert(plant.distance);
            *distance = plant.distance.min(*distance);
        }
        shown
    }

    /// The wanted kinds in the order of their upload.
    fn upload_order(&self) -> Vec<(Tgi, &Wanted)> {
        let mut order: Vec<_> = self.wanted.iter().map(|(&kind, w)| (kind, w)).collect();
        order.sort_by(|(_, a), (_, b)| {
            needed_first((a.in_view, a.distance), (b.in_view, b.distance))
        });
        order
    }

    /// Whether the last plant of the frame is this placement.
    pub(super) fn shows(&self, placement_index: usize) -> bool {
        (self.instances.last()).is_some_and(|plant| plant.placement_index == placement_index)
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
            let textures = wanted.grown.textures;
            used.extend(textures.into_iter().flatten());
            let request = request_images(server, requests, textures, wanted.distance);
            if !request.missing.is_empty() {
                self.failed.insert(kind);
            }
            missing.extend(request.missing);
            wanted.images = request.images;
            self.waiting_for_memory += usize::from(request.refused && wanted.in_view);
        }
        requests.retain(|key, _| used.contains(key));
        self.wanted.retain(|kind, _| !self.failed.contains(kind));
        missing
    }
}

/// What a frame knows of the textures of one kind.
struct ImageRequests {
    /// Every texture that was read, once none is being loaded.
    images: Option<BTreeMap<Tgi, AssetRef<PlantImage>>>,
    missing: BTreeMap<Tgi, Arc<str>>,
    /// A texture found no room in the memory. The frame that asks for it again
    /// counts too, because its plants are already chosen without the kind.
    refused: bool,
}

fn request_images(
    server: &AssetServer,
    requests: &mut BTreeMap<Tgi, Handle<PlantImage>>,
    textures: [Option<Tgi>; 2],
    distance: f32,
) -> ImageRequests {
    let mut images = BTreeMap::new();
    let mut missing = BTreeMap::new();
    let (mut waiting, mut refused) = (false, false);
    for key in textures.into_iter().flatten() {
        let request = requests
            .entry(key)
            .or_insert_with(|| server.load_at_distance(key, distance));
        refused |= request.is_refused();
        server.renew(request);
        match request.state() {
            AssetState::Loading => waiting = true,
            AssetState::Ready(image) => {
                images.insert(key, image);
            }
            AssetState::Failed(error) => {
                refused |= request.is_refused();
                missing.insert(key, error);
            }
        }
    }
    ImageRequests {
        images: (!waiting).then_some(images),
        missing,
        refused,
    }
}

/// A kind of plant that is ready to draw.
struct Kind<M> {
    mesh: M,
    bytes: u64,
    textures: [Option<Tgi>; 2],
    /// Distance of its nearest plant when it was last shown.
    distance: f32,
}

/// The kinds on the GPU with their textures. The handles are parameters, so the
/// budget can be tested without a GPU.
struct Held<M, I> {
    kinds: BTreeMap<Tgi, Kind<M>>,
    images: BTreeMap<Tgi, (I, u64)>,
}

impl<M, I> Default for Held<M, I> {
    fn default() -> Self {
        Self {
            kinds: BTreeMap::new(),
            images: BTreeMap::new(),
        }
    }
}

impl<M, I> Held<M, I> {
    fn bytes(&self) -> u64 {
        self.kinds.values().map(|kind| kind.bytes).sum::<u64>()
            + self.images.values().map(|(_, bytes)| bytes).sum::<u64>()
    }

    /// Textures to upload for a new kind, or `None` when it does not fit.
    fn admit(
        &self,
        triangles: u64,
        images: impl IntoIterator<Item = (Tgi, u64)>,
        limit: u64,
    ) -> Option<Vec<Tgi>> {
        let new: BTreeMap<_, _> = images
            .into_iter()
            .filter(|(key, _)| !self.images.contains_key(key))
            .collect();
        let bytes = self.bytes() + triangles + new.values().sum::<u64>();
        (bytes <= limit).then(|| new.into_keys().collect())
    }

    /// Drops kinds until the rest fits: first those out of view, then the
    /// farthest. `shown` holds the distances of the kinds in view.
    fn drop_to(&mut self, limit: u64, shown: &BTreeMap<Tgi, f32>) {
        for (kind, held) in &mut self.kinds {
            if let Some(&distance) = shown.get(kind) {
                held.distance = distance;
            }
        }
        let mut order: Vec<_> = self
            .kinds
            .iter()
            .map(|(&kind, held)| (shown.contains_key(&kind), held.distance, kind))
            .collect();
        order.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
        for (_, _, kind) in order {
            if self.bytes() <= limit {
                return;
            }
            self.kinds.remove(&kind);
            let kinds = &self.kinds;
            self.images.retain(|key, _| {
                kinds
                    .values()
                    .any(|kind| kind.textures.contains(&Some(*key)))
            });
        }
    }
}

/// Triangles, textures and transforms of the plants on the GPU.
#[derive(Default)]
pub(super) struct PlantCache {
    held: Held<PlantMesh, GpuImage>,
    refused: BTreeSet<Tgi>,
    buffer: Option<(InstanceBuffer, usize)>,
    transforms: Vec<Instance>,
    draws: Vec<(Tgi, Vec<PlantPart>, f32, bool)>,
}

impl PlantCache {
    pub(super) fn state(&self, kind: Tgi) -> PlantState {
        if self.held.kinds.contains_key(&kind) {
            PlantState::Ready
        } else if self.refused.contains(&kind) {
            PlantState::Refused
        } else {
            PlantState::Waiting
        }
    }

    pub(super) fn bytes(&self) -> u64 {
        self.held.bytes() + self.buffer_bytes()
    }

    fn buffer_bytes(&self) -> u64 {
        self.buffer.as_ref().map_or(0, |(buffer, _)| buffer.bytes())
    }

    /// Makes room for the pictures and all other objects, which come first.
    pub(super) fn shrink_to(&mut self, limit: u64, frame: &PlantFrame) {
        let rest = limit.saturating_sub(self.buffer_bytes());
        self.held.drop_to(rest, &frame.shown());
        if self.bytes() > limit {
            self.buffer = None;
        }
    }

    /// Placements that the frame meant to draw grown and that have no triangles
    /// here any more.
    pub(super) fn dropped(&self, frame: &PlantFrame) -> BTreeSet<usize> {
        frame
            .instances
            .iter()
            .filter(|plant| !self.held.kinds.contains_key(&plant.kind))
            .map(|plant| plant.placement_index)
            .collect()
    }

    /// Uploads the first wanted kinds and sorts the instances of the frame into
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
            self.held = Held::default();
            self.plan(frame);
            return Ok(count);
        }
        self.plan(frame);
        let mut omitted = 0;
        let mut uploads = 0;
        for (kind, wanted) in frame.upload_order() {
            let Some(images) = &wanted.images else {
                continue;
            };
            if uploads == UPLOADS_PER_FRAME {
                break;
            }
            let sizes = images
                .iter()
                .map(|(&key, image)| (key, image.bytes() as u64));
            let triangles = wanted.grown.bytes() as u64;
            let rest = limit.saturating_sub(self.buffer_bytes());
            let Some(new) = self.held.admit(triangles, sizes, rest) else {
                self.refused.insert(kind);
                omitted += 1;
                continue;
            };
            for key in new {
                let image = &images[&key];
                let gpu = renderer.upload_image_levels(device, queue, &image.base, &image.levels);
                self.held.images.insert(key, (gpu, image.bytes() as u64));
            }
            let textures = wanted.grown.textures;
            let uploaded = |key: Option<Tgi>| Some(self.held.images.get(&key?)?.0.clone());
            let mesh = PlantMesh::new(
                device,
                &wanted.grown.vertices,
                &wanted.grown.indices,
                textures.map(uploaded),
            )?;
            let held = Kind {
                bytes: mesh.bytes(),
                mesh,
                textures,
                distance: wanted.distance,
            };
            self.held.kinds.insert(kind, held);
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
            // Dropped since the frame was made, its picture is drawn instead.
            if !self.held.kinds.contains_key(&plant.kind) {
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
            if plant.opacity >= 1. && !plant.out_of_view {
                let parts = solid.entry(plant.kind).or_default();
                for (part, transform) in instances {
                    parts.entry(part).or_default().push(transform);
                }
            } else {
                let parts = instances
                    .map(|(part, transform)| push(&mut self.transforms, part, [transform]))
                    .collect();
                (self.draws).push((plant.kind, parts, plant.opacity, plant.out_of_view));
            }
        }
        for (kind, parts) in solid {
            let parts = parts
                .into_iter()
                .map(|(part, instances)| push(&mut self.transforms, part, instances))
                .collect();
            self.draws.push((kind, parts, 1., false));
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
            .map(|(kind, parts, opacity, out_of_view)| PlantDraw {
                mesh: &self.held.kinds[kind].mesh,
                parts,
                opacity: *opacity,
                out_of_view: *out_of_view,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn key(instance: u64) -> Tgi {
        Tgi {
            type_id: 0,
            group: 0,
            instance,
        }
    }

    /// Three kinds of ten bytes at 5, 50 and 20 metres. The first two share a
    /// texture of 100 bytes, the last has one of 40.
    fn held() -> Held<(), ()> {
        let kind = |distance, texture| Kind {
            mesh: (),
            bytes: 10,
            textures: [None, Some(key(texture))],
            distance,
        };
        Held {
            kinds: BTreeMap::from([
                (key(1), kind(5., 11)),
                (key(2), kind(50., 11)),
                (key(3), kind(20., 13)),
            ]),
            images: BTreeMap::from([(key(11), ((), 100)), (key(13), ((), 40))]),
        }
    }

    #[test]
    fn a_kind_that_does_not_fit_is_refused_and_a_held_texture_costs_nothing() {
        let held = held();
        assert_eq!(held.bytes(), 170);
        let textures = [(key(11), 100), (key(14), 30)];
        assert_eq!(held.admit(10, textures, 210), Some(vec![key(14)]));
        assert_eq!(held.admit(10, textures, 209), None);
    }

    #[test]
    fn a_tight_budget_drops_the_kinds_out_of_view_and_then_the_farthest() {
        let left = |limit, shown: &[(u64, f32)]| {
            let mut held = held();
            let shown = shown.iter().map(|&(kind, at)| (key(kind), at)).collect();
            held.drop_to(limit, &shown);
            let kinds: Vec<_> = held.kinds.keys().map(|key| key.instance).collect();
            (kinds, held.bytes())
        };
        let near = [(1, 5.), (2, 50.), (3, 20.)];
        assert_eq!(left(170, &near), (vec![1, 2, 3], 170));
        // The texture stays as long as another kind wears it.
        assert_eq!(left(169, &near), (vec![1, 3], 160));
        assert_eq!(left(159, &near), (vec![1], 110));
        assert_eq!(left(109, &near), (vec![], 0));
        // The camera has moved since the kinds were uploaded.
        assert_eq!(left(169, &[(1, 60.), (2, 4.), (3, 20.)]).0, [2, 3]);
        // The nearest kind is behind the camera.
        assert_eq!(left(169, &near[1..]).0, [2, 3]);
        // A reflection shows no plant and drops only what it must.
        assert_eq!(left(169, &[]).0, [1, 3]);
    }

    /// Takes nearly the whole memory.
    struct Filler;

    #[test]
    fn a_picture_waits_for_a_plant_texture_without_memory_but_not_for_a_missing_one() -> Result<()>
    {
        use oh_render::preview::PixelLayout;

        const LIMIT: usize = 1024;
        let mut server = AssetServer::with_resident_limit(Vfs::new(Vec::new())?, 1, LIMIT)?;
        server.register(|_, _| Ok(LoadedAsset::new(Filler, LIMIT - 8)))?;
        server.register(|_, tgi| {
            anyhow::ensure!(tgi == key(1), "missing");
            let base = PreparedTexture {
                size: [4; 2],
                row_pitch: 16,
                layout: PixelLayout::Rgba8,
                data: vec![0; 64],
            };
            let levels = Vec::new();
            Ok(LoadedAsset::new(PlantImage { base, levels }, 64))
        })?;
        let filler = server.load::<Filler>(key(0));
        while matches!(filler.state(), AssetState::Loading) {
            std::thread::yield_now();
        }
        let mut requests = BTreeMap::new();
        let mut frame = |texture| {
            let textures = [None, Some(key(texture))];
            request_images(&server, &mut requests, textures, 1.)
        };
        let mut settle = |texture| loop {
            let request = frame(texture);
            if request.images.is_some() {
                break request;
            }
            std::thread::yield_now();
        };
        for _ in 0..2 {
            let refused = settle(1);
            assert!(refused.refused && refused.missing.len() == 1);
        }
        let absent = settle(2);
        assert!(!absent.refused && absent.missing.len() == 1);

        // The frame that asks again still shows the plant as refused.
        drop(filler);
        assert!(frame(1).refused);
        let ready = loop {
            let request = frame(1);
            if request.images.is_some() {
                break request;
            }
            std::thread::yield_now();
        };
        assert!(!ready.refused && ready.missing.is_empty());
        Ok(())
    }

    fn plant(kind: u64, placement_index: usize) -> PlantInstance {
        PlantInstance {
            kind: key(kind),
            placement_index,
            distance: 1.,
            transform: Instance::new([0.; 3], 1., 0.),
            portions: Vec::new(),
            opacity: 1.,
            out_of_view: false,
        }
    }

    #[test]
    fn a_tree_that_only_keeps_the_rain_out_gives_way_to_those_in_view() {
        let at = |kind, distance, out_of_view| PlantInstance {
            distance,
            out_of_view,
            ..plant(kind, 0)
        };
        let frame = PlantFrame {
            instances: vec![
                at(1, 5., true),
                at(2, 50., false),
                at(3, 20., false),
                at(3, 2., true),
            ],
            ..Default::default()
        };
        assert_eq!(
            frame.shown(),
            BTreeMap::from([(key(2), 50.), (key(3), 20.)])
        );
        let mut held = held();
        held.drop_to(169, &frame.shown());
        assert!(held.kinds.keys().eq([&key(2), &key(3)]));
        let mut wanted = [(false, 5.), (true, 50.), (true, 20.)];
        wanted.sort_by(|&a, &b| needed_first(a, b));
        assert_eq!(wanted, [(true, 20.), (true, 50.), (false, 5.)]);
    }

    #[test]
    fn a_plant_without_triangles_is_reported_for_its_picture() {
        let frame = PlantFrame {
            instances: vec![plant(1, 7), plant(2, 8)],
            ..Default::default()
        };
        assert_eq!(
            PlantCache::default().dropped(&frame),
            BTreeSet::from([7, 8])
        );
    }
}
