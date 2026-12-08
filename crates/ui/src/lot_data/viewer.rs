use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use oh_assets::AssetServer;
use oh_render::{
    character_material::Compositor,
    preview::{
        wgpu, CameraView, GpuMesh, InstanceSubmission, PendingSceneTiming, PreviewRenderer,
        RenderTarget, SceneBatches, SceneLight, SceneRenderer, StaticBatch,
    },
};
use oh_vfs::{Source, Vfs};
use oh_world::lot::{CharacterFrame, LevelSpec, LotScene, LotSpec};

use super::{
    demo,
    objects::{self, LotObjectGpu, LotObjects, ObjectStatus},
    prepare_terrain,
    structures::{prepare_structures, BuildingView, RoofVisibility, Structures},
};
use crate::viewer_data::TextureOptions;

/// Free-movement camera shared by the interactive viewer and reproducible routes.
#[derive(Clone, Copy, Debug)]
pub struct LotCamera {
    pub eye: Vec3,
    yaw: f32,
    pitch: f32,
}

impl LotCamera {
    /// Sets an eye and a point to look toward.
    pub fn facing(eye: Vec3, target: Vec3) -> Self {
        let direction = (target - eye).normalize_or_zero();
        Self {
            eye,
            yaw: direction.x.atan2(direction.z),
            pitch: direction.y.asin().clamp(-1.5, 1.5),
        }
    }

    /// Applies relative pointer motion.
    pub fn look(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw - dx * 0.008).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch - dy * 0.008).clamp(-1.5, 1.5);
    }

    /// Walks in the horizontal camera basis and moves up or down in world space.
    pub fn walk(&mut self, right: f32, up: f32, forward: f32, meters: f32) {
        let heading = Vec3::new(self.yaw.sin(), 0., self.yaw.cos());
        let travel = heading * forward + heading.cross(Vec3::Y) * right + Vec3::Y * up;
        self.eye += travel.normalize_or_zero() * meters;
    }

    /// Moves along the current line of sight.
    pub fn dolly(&mut self, meters: f32) {
        self.eye += self.direction() * meters;
    }

    /// Builds the scene projection for the viewport.
    pub fn view(self, size: [u32; 2]) -> Result<CameraView> {
        CameraView::look_at(
            self.eye.to_array(),
            (self.eye + self.direction()).to_array(),
            size[0] as f32 / size[1] as f32,
            [0.08, 2_000.],
        )
    }

    /// World direction toward the right edge of the view.
    pub fn right(&self) -> Vec3 {
        self.direction().cross(Vec3::Y).normalize_or_zero()
    }

    fn direction(self) -> Vec3 {
        Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        )
    }
}

/// View options for one frame.
pub struct LotFrameOptions {
    pub view: BuildingView,
    pub roofs: RoofVisibility,
    pub light: SceneLight,
    pub submission: InstanceSubmission,
}

/// Draw and loading counters with the current resource diagnostics.
#[derive(Default)]
pub struct LotFrameStatus {
    pub placed: usize,
    pub loading: usize,
    pub hidden: usize,
    pub drawn: usize,
    pub batches: usize,
    pub over_budget: usize,
    pub pending_resources: usize,
    pub expected_omissions: usize,
    pub object_draw_calls: usize,
    pub asset_loads: u64,
    pub asset_cpu_bytes: usize,
    pub surfaces_gpu_bytes: u64,
    pub objects_gpu_bytes: u64,
    pub issues: Vec<String>,
}

/// One fully prepared lot, its worker caches and the GPU payloads used by the viewer.
pub struct OpenLot {
    pub title: String,
    pub levels: Vec<LevelSpec>,
    pub start: LotCamera,
    pub is_demo: bool,
    scene: LotScene,
    characters: std::collections::BTreeMap<u32, (GpuMesh, bool)>,
    terrain: GpuMesh,
    structures: Option<(Structures, GpuMesh)>,
    objects: LotObjects,
    assets: AssetServer,
    object_gpu: LotObjectGpu,
    structure_issues: Vec<String>,
    expected_missing: Option<u32>,
    visible_parts: Vec<usize>,
    visible_levels: Vec<u32>,
}

/// Loads an authored file or the built-in courtyard, then prepares its ECS snapshot.
pub fn open_lot(
    preset: &str,
    sources: &[PathBuf],
    locale: u8,
    budget: usize,
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
) -> Result<OpenLot> {
    let mut scene = LotScene::default();
    let is_demo = preset == demo::PRESET;
    let title = if is_demo {
        scene.replace(demo::courtyard())?;
        demo::NAME.to_owned()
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
    prepare_open_lot(
        scene,
        title,
        is_demo,
        (sources, locale, budget),
        gpu,
        preview,
    )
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
        (&[], 0, 128 * 1024 * 1024),
        gpu,
        preview,
    )
}

fn prepare_open_lot(
    mut scene: LotScene,
    title: String,
    is_demo: bool,
    (sources, locale, budget): (&[PathBuf], u8, usize),
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
) -> Result<OpenLot> {
    #[cfg(feature = "profiling")]
    let _zone = tracy_client::Client::running()
        .map(|client| client.span(tracy_client::span_location!("Open lot"), 0));
    let (device, queue) = gpu;
    let lot = scene.snapshot().context("lot has no ECS snapshot")?;
    let limit = device.limits().max_texture_dimension_2d;
    let textures = TextureOptions {
        bc: device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        max_dimension: limit,
    };
    let vfs = Vfs::new(
        sources
            .iter()
            .enumerate()
            .map(|(index, path)| Source::new(path, index as i32))
            .collect(),
    )?;
    let assets = if is_demo {
        demo::open_assets(vfs, 2, budget, locale, textures)?
    } else {
        objects::open_assets(vfs, 2, budget, locale, textures)?
    };
    let load_texture = |key| objects::read_image(assets.vfs(), key, textures);
    let terrain = prepare_terrain(&lot, 16, load_texture)?;
    let mut structure_issues: Vec<_> = terrain
        .texture_errors
        .iter()
        .map(|(id, err)| format!("Terrain material {id}: {err}"))
        .collect();
    let dimensions = lot.size.map(|side| (side * 8).clamp(64, 1024).min(limit));
    let painted = terrain.paint(device, queue, &Compositor::new(device, budget), dimensions)?;
    let image = preview.bind_terrain_color(device, painted);
    let terrain = preview.upload(
        device,
        &terrain.mesh,
        &image,
        &vec![Some(0); terrain.mesh.parts.len()],
    )?;
    let structures = prepare_structures(&lot)?
        .map(|structures| -> Result<_> {
            let (mesh, issues) = structures.upload(device, queue, preview, load_texture)?;
            structure_issues.extend(
                issues
                    .into_iter()
                    .map(|(id, err)| format!("Surface material {id}: {err}")),
            );
            Ok((structures, mesh))
        })
        .transpose()?;
    let objects = LotObjects::new(&lot, 32.)?;
    let object_gpu = LotObjectGpu::new(device, u32::try_from(lot.objects.len())?, budget as u64)?;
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
    let start = LotCamera::facing(
        center + Vec3::new(extent * 0.69, extent * 0.63, extent * 0.9),
        center,
    );
    let mut levels = lot.levels;
    levels.sort_by(|a, b| a.elevation.total_cmp(&b.elevation).then(a.id.cmp(&b.id)));
    let expected_missing = if is_demo {
        lot.objects
            .iter()
            .find(|object| object.model.0 == demo::MISSING_MODEL)
            .map(|object| object.id)
    } else {
        None
    };
    Ok(OpenLot {
        title,
        levels,
        start,
        is_demo,
        scene,
        characters: std::collections::BTreeMap::new(),
        terrain,
        structures,
        objects,
        assets,
        object_gpu,
        structure_issues,
        expected_missing,
        visible_parts: Vec::new(),
        visible_levels: Vec::new(),
    })
}

impl OpenLot {
    /// Reads the same ECS lot used to prepare terrain and other render assets.
    pub fn simulation_lot(&mut self) -> Option<LotSpec> {
        self.scene.snapshot()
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

    /// Controls whether a registered actor participates in color and shadow passes.
    pub fn set_actor_visible(&mut self, id: u32, visible: bool) {
        if let Some((_, active)) = self.characters.get_mut(&id) {
            *active = visible;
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
        #[cfg(feature = "profiling")]
        let _zone = tracy_client::Client::running()
            .map(|client| client.span(tracy_client::span_location!("Prepare and submit lot"), 0));
        let terrain = StaticBatch {
            mesh: &self.terrain,
            parts: None,
        };
        let mut surfaces = Vec::with_capacity(2 + self.characters.len());
        surfaces.push(terrain);
        if let Some((structures, mesh)) = &self.structures {
            structures.visible_parts(
                camera.eye(),
                options.view,
                options.roofs,
                &mut self.visible_parts,
            )?;
            surfaces.push(StaticBatch {
                mesh,
                parts: Some(&self.visible_parts),
            });
        }
        let selected = match options.view {
            BuildingView::Exterior => None,
            BuildingView::Cutaway(level) => {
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
        for (&id, (mesh, visible)) in &self.characters {
            if *visible
                && selected
                    .zip(self.scene.character(id))
                    .is_none_or(|(levels, frame)| levels.contains(&frame.level))
            {
                surfaces.push(StaticBatch { mesh, parts: None });
            }
        }
        let frame = self.objects.update_levels(&self.assets, camera, selected);
        let prepared = self.object_gpu.prepare(gpu, preview, &frame)?;
        let mut instances = prepared.scene_instances();
        instances.submission = options.submission;
        let object_draw_calls = instances.draw_calls();
        let timing = renderer.draw(
            gpu,
            preview,
            target,
            camera,
            &SceneBatches {
                surfaces: &surfaces,
                objects: Some(instances),
            },
            options.light,
        )?;
        let assets = self.assets.metrics();
        let mut status = LotFrameStatus {
            placed: frame.objects.len(),
            drawn: prepared.stats.instances,
            batches: prepared.stats.batches,
            over_budget: prepared.stats.omitted_by_budget,
            pending_resources: assets.pending,
            asset_loads: assets.loads,
            asset_cpu_bytes: assets.resident_bytes,
            surfaces_gpu_bytes: surfaces
                .iter()
                .map(|batch| batch.mesh.payload_bytes())
                .sum(),
            objects_gpu_bytes: prepared.stats.resident_bytes,
            object_draw_calls,
            issues: self.structure_issues.clone(),
            ..Default::default()
        };
        for (id, state) in frame.objects {
            match state {
                ObjectStatus::Loading => status.loading += 1,
                ObjectStatus::Hidden => status.hidden += 1,
                ObjectStatus::Missing(error) => {
                    if Some(id) == self.expected_missing {
                        status.expected_omissions += 1;
                        status
                            .issues
                            .push(format!("Object {id} is an expected demo omission. {error}"));
                    } else {
                        status.issues.push(format!("Object {id}: {error}"));
                    }
                }
                ObjectStatus::Ready => {}
            }
        }
        status.issues.extend(
            frame
                .missing_textures
                .into_iter()
                .map(|(key, error)| format!("Image {key}: {error}")),
        );
        Ok((status, timing))
    }
}
