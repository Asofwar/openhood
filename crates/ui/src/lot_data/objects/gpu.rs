use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

use anyhow::{ensure, Result};
use oh_render::preview::{
    wgpu, CameraView, FullBrightPart, GpuCube, GpuImage, GpuMesh, Instance, InstanceBatch,
    InstanceBuffer, MirrorMode, PreparedTexture, PreviewRenderer, RenderTarget, SceneInstances,
};

use super::{BatchKey, ObjectFrame, TextureFrame};
use crate::viewer_data::ColorLod;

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
    shadow_transforms: Vec<Instance>,
    meshes: BTreeMap<BatchKey, (GpuMesh, u64)>,
    images: BTreeMap<TextureFrame, (GpuImage, u64)>,
    reflection_probe: Option<(Arc<GpuCube>, u64)>,
    mirror_mode: MirrorMode,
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
        self.scene_instances_with_individual_draws(false)
    }

    pub fn scene_instances_with_individual_draws(
        &self,
        individual_draws: bool,
    ) -> SceneInstances<'_> {
        SceneInstances {
            buffer: self.buffer,
            transforms: self.transforms,
            batches: &self.batches,
            individual_draws,
        }
    }
}

#[derive(Default)]
struct DrawPlan {
    batches: BTreeMap<BatchKey, Range<u32>>,
    stats: ObjectDrawStats,
}

struct CachePlan<'a> {
    meshes: BTreeMap<BatchKey, &'a ColorLod>,
    images: BTreeMap<TextureFrame, (u64, Option<&'a PreparedTexture>)>,
    bytes: u64,
}

fn mesh_bytes(lod: &ColorLod, key: &BatchKey) -> u64 {
    let parts = (0..lod.fullbright_parts.len()).filter_map(|index| key.fullbright_part(lod, index));
    let vertex_bytes = if parts.clone().any(|part| part.tint_scale.is_some()) {
        lod.mesh.vertices.len() as u64 * std::mem::size_of::<[f32; 3]>() as u64
    } else {
        0
    };
    // Each selected material uses the shared two-vec4 uniform layout.
    lod.mesh.buffer_bytes() as u64
        + vertex_bytes
        + parts.count() as u64 * std::mem::size_of::<[f32; 8]>() as u64
}

impl<'a> CachePlan<'a> {
    fn draw(
        &mut self,
        frame: &'a ObjectFrame,
        (capacity, budget): (usize, u64),
        transforms: &mut Vec<Instance>,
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
            let image_keys: BTreeSet<_> = group.colors.iter().flatten().copied().collect();
            let mesh_bytes = if self.meshes.contains_key(&key) {
                0
            } else {
                mesh_bytes(lod, &key)
            };
            let images_bytes: u64 = image_keys
                .iter()
                .filter(|key| !self.images.contains_key(*key))
                .map(|&key| frame.planned_image(key).0)
                .sum();
            let bytes = self
                .bytes
                .saturating_add(mesh_bytes)
                .saturating_add(images_bytes);
            if bytes > budget {
                plan.stats.omitted_by_budget += group.instances.len();
                continue;
            }
            self.bytes = bytes;
            self.meshes.entry(key.clone()).or_insert(lod);
            for image in image_keys {
                self.images
                    .entry(image)
                    .or_insert_with(|| frame.planned_image(image));
            }
            let start = transforms.len() as u32;
            transforms.extend(
                group
                    .instances
                    .iter()
                    .take(count)
                    .map(|instance| instance.transform),
            );
            plan.batches.insert(key, start..transforms.len() as u32);
            plan.stats.omitted_by_budget += group.instances.len() - count;
        }
        plan
    }
}

impl LotObjectGpu {
    pub(super) fn resident_static_image(&self, frame: TextureFrame) -> Option<u64> {
        (frame.key.type_id != oh_formats::types::ANIM)
            .then(|| self.images.get(&frame).map(|(_, bytes)| *bytes))
            .flatten()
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
            images: BTreeMap::new(),
            reflection_probe: None,
            mirror_mode: MirrorMode::Sharp,
            scene_probe_bytes: 0,
        })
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
        let (draw, _) = self.prepare_with_terrain_shadow(gpu, renderer, frame, None)?;
        Ok(draw)
    }

    pub(in crate::lot_data) fn prepare_with_terrain_shadow(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        renderer: &PreviewRenderer,
        frame: &ObjectFrame,
        shadow: Option<&ObjectFrame>,
    ) -> Result<(PreparedObjectDraw<'_>, Option<PreparedObjectDraw<'_>>)> {
        let (device, queue) = gpu;
        let transform_bytes = InstanceBuffer::allocation_bytes(self.capacity, false)?;
        let billboard_bytes =
            InstanceBuffer::allocation_bytes(self.capacity, true)? - transform_bytes;
        let mut shared = CachePlan {
            meshes: BTreeMap::new(),
            images: BTreeMap::new(),
            bytes: self.fixed_bytes() - self.buffer.bytes() + transform_bytes,
        };
        self.transforms.clear();
        self.shadow_transforms.clear();
        let limits = (self.capacity, self.budget);
        let mut main = shared.draw(frame, limits, &mut self.transforms);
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
        let shadow = shadow.map(|frame| shared.draw(frame, limits, &mut self.shadow_transforms));
        let need_billboards = main_billboards
            || (self
                .shadow_transforms
                .iter()
                .any(Instance::uses_billboard_frames)
                && fits_billboards(shared.bytes));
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
            .map(|(key, lod)| mesh_bytes(lod, key))
            .sum();
        let new_image_bytes: u64 = shared
            .images
            .iter()
            .filter(|(key, _)| !self.images.contains_key(*key))
            .map(|(_, (bytes, _))| *bytes)
            .sum();
        if self
            .resident_bytes()
            .saturating_add(new_mesh_bytes)
            .saturating_add(new_image_bytes)
            .saturating_add(new_buffer_bytes)
            > self.budget
        {
            self.meshes.retain(|key, _| shared.meshes.contains_key(key));
            self.images.retain(|key, _| shared.images.contains_key(key));
        }
        if new_buffer_bytes > 0 {
            self.buffer.enable_billboards(device)?;
        }
        for (key, (bytes, data)) in shared.images {
            if let std::collections::btree_map::Entry::Vacant(entry) = self.images.entry(key) {
                let data = data.ok_or_else(|| {
                    anyhow::anyhow!("evicted texture still needed by the GPU draw plan")
                })?;
                main.stats.texture_uploads += 1;
                entry.insert((renderer.upload_image(device, queue, data), bytes));
            }
        }
        for (key, lod) in shared.meshes {
            if self.meshes.contains_key(&key) {
                continue;
            }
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
            let parts =
                (0..lod.fullbright_parts.len()).map(|index| key.fullbright_part(lod, index));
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
            if !lod.mirror_parts.is_empty() {
                mesh.set_mirror_parts_with_mode(
                    &lod.mirror_parts,
                    self.reflection_probe
                        .as_ref()
                        .map(|(probe, _)| Arc::clone(probe)),
                    self.mirror_mode,
                )?;
            }
            let bytes = mesh_bytes(lod, &key);
            self.meshes.insert(key, (mesh, bytes));
            main.stats.mesh_uploads += 1;
        }
        Ok((
            self.finish_draw(main, &self.transforms),
            shadow.map(|plan| self.finish_draw(plan, &self.shadow_transforms)),
        ))
    }

    fn finish_draw<'a>(
        &'a self,
        plan: DrawPlan,
        transforms: &'a [Instance],
    ) -> PreparedObjectDraw<'a> {
        let DrawPlan { batches, mut stats } = plan;
        let batches: Vec<_> = batches
            .into_iter()
            .map(|(key, instances)| InstanceBatch {
                mesh: &self.meshes[&key].0,
                instances,
            })
            .collect();
        stats.instances = transforms.len();
        stats.batches = batches.len();
        stats.resident_bytes = self.resident_bytes();
        PreparedObjectDraw {
            buffer: &self.buffer,
            transforms,
            batches,
            stats,
        }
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
            objects::{LotObjects, ObjectGroup, ObjectModel},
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
        };
        let mut frame = ObjectFrame::default();
        frame.resident_images.insert(key, 16);
        let (bytes, upload) = frame.planned_image(key);
        assert_eq!(bytes, 16);
        assert!(upload.is_none());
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
        };
        let texture = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let authored = texture(types::ANIM, 1);
        let fallback = texture(types::DDS, 2);
        let mut group = ObjectGroup {
            key: mesh,
            lod: 0,
            instances: Vec::new(),
            lod_index: 0,
            distance: 0.,
            diffuse: None,
            colors: vec![Some(TextureFrame {
                key: authored,
                index: 1,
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
        });
        assert!(group
            .batch_key(&model)
            .fullbright_part(&model.lods[0], 0)
            .is_none());
        group.diffuse = Some(fallback);
        assert!(group
            .batch_key(&model)
            .fullbright_part(&model.lods[0], 0)
            .is_none());

        model.lods[0].fullbright_parts[0].as_mut().unwrap().texture = texture(types::TXTC, 3);
        let replacement = group.batch_key(&model);
        group.diffuse = None;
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
            wait_for_draw(&assets, LotObjects::new(&lot, 32.)?, &camera)
        };
        let main_frame = load_frame(1)?;
        let extra_caster = load_frame(2)?;
        let mut cache = CachePlan {
            meshes: BTreeMap::new(),
            images: BTreeMap::new(),
            bytes: 0,
        };
        let mut camera_transforms = Vec::new();
        let main = cache.draw(&main_frame, (1, u64::MAX), &mut camera_transforms);
        let budget = cache.bytes;
        let mut caster_transforms = Vec::new();
        let shared = cache.draw(&main_frame, (1, budget), &mut caster_transforms);
        assert_eq!(shared.stats.omitted_by_budget, 0);
        assert_eq!(caster_transforms.len(), 1);
        caster_transforms.clear();
        let shadow = cache.draw(&extra_caster, (1, budget), &mut caster_transforms);
        assert_eq!(shadow.stats.omitted_by_budget, 1);
        assert!(caster_transforms.is_empty());
        assert_eq!(camera_transforms.len(), 1);
        assert_eq!(main.stats.omitted_by_budget, 0);
        assert_eq!(cache.meshes.len(), 1);
        Ok(())
    }

    fn wait_for_draw(
        assets: &AssetServer,
        mut objects: LotObjects,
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
