use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

use anyhow::{ensure, Result};
use oh_render::preview::{
    wgpu, CameraView, GpuCube, GpuImage, GpuMesh, Instance, InstanceBatch, InstanceBuffer,
    PreviewRenderer, RenderTarget, SceneInstances,
};

use super::{BatchKey, ObjectFrame, ObjectGroup, TextureFrame};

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

/// Shared geometry, images and transforms for instanced lot drawing.
pub struct LotObjectGpu {
    budget: u64,
    capacity: usize,
    buffer: InstanceBuffer,
    transforms: Vec<Instance>,
    meshes: BTreeMap<BatchKey, (GpuMesh, u64)>,
    images: BTreeMap<TextureFrame, (GpuImage, u64)>,
    reflection_probe: Option<(Arc<GpuCube>, u64)>,
    scene_probe_bytes: u64,
}

/// A prepared and budgeted instance stream for the common scene passes.
pub struct PreparedObjectDraw<'a> {
    buffer: &'a InstanceBuffer,
    transforms: &'a [Instance],
    batches: Vec<InstanceBatch<'a>>,
    pub stats: ObjectDrawStats,
}

impl PreparedObjectDraw<'_> {
    /// Borrows the instance stream for drawing alongside structures and terrain.
    pub fn scene_instances(&self) -> SceneInstances<'_> {
        SceneInstances {
            buffer: self.buffer,
            transforms: self.transforms,
            batches: &self.batches,
        }
    }
}

impl LotObjectGpu {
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
            meshes: BTreeMap::new(),
            images: BTreeMap::new(),
            reflection_probe: None,
            scene_probe_bytes: 0,
        })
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

    pub(in crate::lot_data) fn has_reflection_probe(&self) -> bool {
        self.reflection_probe.is_some()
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
        let (device, queue) = gpu;
        let transform_bytes = InstanceBuffer::allocation_bytes(self.capacity, false)?;
        let billboard_bytes =
            InstanceBuffer::allocation_bytes(self.capacity, true)? - transform_bytes;
        let mut stats = ObjectDrawStats::default();
        let mut plan = BTreeMap::<BatchKey, (Range<u32>, &ObjectGroup)>::new();
        let mut chosen_images = BTreeSet::new();
        let mut planned_bytes = self.fixed_bytes() - self.buffer.bytes() + transform_bytes;
        let mut new_bytes = 0;
        self.transforms.clear();
        for group in &frame.groups {
            let count = group
                .instances
                .len()
                .min(self.capacity - self.transforms.len());
            if count == 0 {
                stats.omitted_by_budget += group.instances.len();
                continue;
            }
            let model = &frame.models[&group.key];
            let key = group.batch_key(model);
            let image_keys: BTreeSet<_> = group.colors.iter().flatten().copied().collect();
            let mesh_bytes = model.lods[group.lod_index].mesh.buffer_bytes() as u64;
            let images_bytes = image_keys
                .difference(&chosen_images)
                .map(|&key| frame.image(key).data.len() as u64)
                .sum::<u64>();
            if planned_bytes + mesh_bytes + images_bytes > self.budget {
                stats.omitted_by_budget += group.instances.len();
                continue;
            }
            planned_bytes += mesh_bytes + images_bytes;
            if !self.meshes.contains_key(&key) {
                new_bytes += mesh_bytes;
            }
            new_bytes += image_keys
                .difference(&chosen_images)
                .filter(|key| !self.images.contains_key(key))
                .map(|&key| frame.image(key).data.len() as u64)
                .sum::<u64>();
            chosen_images.extend(image_keys);
            let start = self.transforms.len() as u32;
            self.transforms.extend(
                group
                    .instances
                    .iter()
                    .take(count)
                    .map(|instance| instance.transform),
            );
            plan.insert(key, (start..self.transforms.len() as u32, group));
            stats.omitted_by_budget += group.instances.len() - count;
        }
        // An optional atlas stream cannot displace a drawable mesh or texture.
        let has_billboards = self.buffer.supports_billboards();
        let need_billboards = (has_billboards
            || self.transforms.iter().any(Instance::uses_billboard_frames))
            && billboard_bytes <= device.limits().max_buffer_size
            && planned_bytes.saturating_add(billboard_bytes) <= self.budget;
        if !need_billboards {
            self.buffer.disable_billboards();
        }
        let new_buffer_bytes = if need_billboards && !has_billboards {
            billboard_bytes
        } else {
            0
        };
        if self
            .resident_bytes()
            .saturating_add(new_bytes)
            .saturating_add(new_buffer_bytes)
            > self.budget
        {
            self.meshes.retain(|key, _| plan.contains_key(key));
            self.images.retain(|key, _| chosen_images.contains(key));
        }
        if new_buffer_bytes > 0 {
            self.buffer.enable_billboards(device)?;
        }
        for key in chosen_images {
            self.images.entry(key).or_insert_with(|| {
                let data = frame.image(key);
                stats.texture_uploads += 1;
                (
                    renderer.upload_image(device, queue, data),
                    data.data.len() as u64,
                )
            });
        }
        for (key, (_, group)) in &plan {
            if self.meshes.contains_key(key) {
                continue;
            }
            let lod = &frame.models[&group.key].lods[group.lod_index];
            let mut slots = Vec::new();
            let mut indices = BTreeMap::new();
            let assignments: Vec<_> = key
                .colors
                .iter()
                .map(|image| {
                    image.map(|key| {
                        *indices.entry(key).or_insert_with(|| {
                            slots.push(&self.images[&key].0);
                            slots.len() - 1
                        })
                    })
                })
                .collect();
            let materials = renderer.bind_images(slots);
            let mut mesh = renderer.upload(device, &lod.mesh, &materials, &assignments)?;
            if !lod.mirror_parts.is_empty() {
                mesh.set_mirror_parts(
                    &lod.mirror_parts,
                    self.reflection_probe
                        .as_ref()
                        .map(|(probe, _)| Arc::clone(probe)),
                )?;
            }
            self.meshes
                .insert(key.clone(), (mesh, lod.mesh.buffer_bytes() as u64));
            stats.mesh_uploads += 1;
        }
        let batches: Vec<_> = plan
            .into_iter()
            .map(|(key, (instances, _))| InstanceBatch {
                mesh: &self.meshes[&key].0,
                instances,
            })
            .collect();
        stats.instances = self.transforms.len();
        stats.batches = batches.len();
        stats.resident_bytes = self.resident_bytes();
        Ok(PreparedObjectDraw {
            buffer: &self.buffer,
            transforms: &self.transforms,
            batches,
            stats,
        })
    }

    fn resident_bytes(&self) -> u64 {
        self.fixed_bytes()
            + self.meshes.values().map(|(_, bytes)| bytes).sum::<u64>()
            + self.images.values().map(|(_, bytes)| bytes).sum::<u64>()
    }

    fn fixed_bytes(&self) -> u64 {
        self.buffer.bytes()
            + self.scene_probe_bytes
            + self
                .reflection_probe
                .as_ref()
                .map_or(0, |(_, bytes)| *bytes)
    }
}
