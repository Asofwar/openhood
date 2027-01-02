use std::sync::{Mutex, MutexGuard, TryLockError};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use wgpu::*;

use super::samples::{SampledDevice, SampledTarget};
use super::sea::WaterKind;
use super::{
    fullbright_vertex_layouts, lightmap_vertex_layouts, vertex_entry, vertex_layouts, CameraView,
    GpuCube, GpuMesh, Instance, InstanceBatch, InstanceBuffer, InstanceDraw, PreviewRenderer,
    RenderTarget, SimParts, SpecialPipelines, SurfacePipelines, COLOR, DEPTH,
};
use crate::preview::shadows::{camera_cascades, CascadeSettings, CASCADES};
use crate::preview::TerrainFog;

mod bloom;
mod burnt;
pub use burnt::{BurntFloor, BurntMaterial, BurntVertex};
mod diffuse_probe;
mod gamma;
mod ghosts;
pub(super) use ghosts::Ghost;
pub use ghosts::{GhostFrame, GhostMaterial, GhostSurface};
mod indicator;
pub use indicator::IndicatorDraw;
mod mirror;
pub use mirror::{mirror_view, GlassSight, MirrorGlass, SceneMirror};
mod occults;
pub use occults::OccultSurface;
pub(super) use occults::{garment_layout, Occult};
mod particles;
pub use particles::{
    ParticleAlign, ParticleBlend, ParticleFluid, ParticleModel, ParticleModelDraw, ParticlePass,
    ParticleSprite, ParticleVelocityBasis, ReflectedParticles,
};
mod plants;
pub(super) use plants::PlantPass;
pub use plants::{PlantDraw, PlantInstances, PlantMesh, PlantPart, PlantVertex};
mod pools;
pub(super) use pools::layout as pool_layout;
pub use pools::{PoolMaterial, PoolMaterialSource};
mod probe;
mod probe_mips;
mod resources;
pub use resources::{ObjectLamp, MAX_OBJECT_LAMPS};
mod sky;
mod snapshot;
mod timing;
pub use probe::{CaptureLight, SceneProbe};
pub(super) use resources::ShadowView;
use resources::{
    set_opacity, FadedModel, FadedSim, LightParameters, MaterialPipelines, Resources, SimPipelines,
    TerrainBloomPipelines, TerrainShadowView,
};
pub use sky::SkyMaterialSource;
use timing::{FrameQueries, TimestampReadback};
pub use timing::{PendingSceneTiming, SceneTimes};

pub(super) const SHADOW_FORMAT: TextureFormat = TextureFormat::Depth32Float;

/// A mesh placed at its authored world coordinates, with optional visible parts.
pub struct StaticBatch<'a> {
    pub mesh: &'a GpuMesh,
    pub parts: Option<&'a [usize]>,
}

/// Shared instance stream and its mesh ranges.
pub struct SceneInstances<'a> {
    pub buffer: &'a InstanceBuffer,
    pub transforms: &'a [Instance],
    pub batches: &'a [InstanceBatch<'a>],
    /// Submit one indexed draw per instance for profiling.
    pub individual_draws: bool,
}

impl SceneInstances<'_> {
    /// Whether a batch is mixed with the scene behind it. Without atlas frames
    /// for the billboards a fading tree stays solid.
    fn blends(&self, batch: &InstanceBatch<'_>) -> bool {
        batch.opacity > 0.
            && batch.opacity < 1.
            && !batch.mesh.meteor_shadow
            && (self.buffer.supports_billboards() || !self.is_billboard(batch))
    }

    fn is_billboard(&self, batch: &InstanceBatch<'_>) -> bool {
        self.transforms[batch.instances.start as usize].uses_billboard_frames()
    }

    /// Whether a pass draws a batch solid. Shadow maps keep even a hidden one.
    fn solid(opacity: f32, blends: bool, depth_only: bool) -> bool {
        depth_only || (opacity > 0. && !blends)
    }

    /// Counts regular indexed object draws in the main color pass.
    pub fn draw_calls(&self) -> usize {
        self.batches
            .iter()
            .filter(|batch| batch.opacity > 0. && batch.mesh.sea_surface.is_none())
            .map(|batch| {
                let parts = (0..batch.mesh.draws.len())
                    .filter(|&part| batch.mesh.has_solid_part(part))
                    .count()
                    + batch.mesh.visible_overlays().count();
                let submissions = if self.individual_draws {
                    batch.instances.len()
                } else {
                    1
                };
                let jets = batch
                    .mesh
                    .particle_jets
                    .iter()
                    .filter(|part| part.binding.is_some())
                    .count();
                (parts + jets) * submissions
            })
            .sum()
    }
}

/// Static and instanced geometry used in both color and depth passes.
#[derive(Default)]
pub struct SceneBatches<'a> {
    pub surfaces: &'a [StaticBatch<'a>],
    pub objects: Option<SceneInstances<'a>>,
}

/// Directional light, shadow toggle, and optional timestamp capture.
#[derive(Clone, Copy)]
pub struct SceneLight {
    /// World direction toward the light source.
    pub toward_light: [f32; 3],
    pub shadows: bool,
    pub timestamps: bool,
}

impl Default for SceneLight {
    fn default() -> Self {
        Self {
            toward_light: [0.45, 0.82, 0.55],
            shadows: true,
            timestamps: false,
        }
    }
}

/// Dedicated world-terrain depth projection for the current camera.
#[derive(Clone, Copy)]
pub struct TerrainShadowFrame {
    pub projection: [[f32; 4]; 4],
    pub resolution: u32,
}

/// A terrain depth map submitted for a subsequent color pass on the same renderer.
///
/// A renderer permits one outstanding map. Drawing with the token or dropping it
/// releases that reservation.
pub struct PreparedTerrainShadow<'r> {
    renderer: &'r SceneRenderer,
    frame: TerrainShadowFrame,
    view: &'r TerrainShadowView,
    timing: Option<TimestampReadback>,
    _guard: MutexGuard<'r, ()>,
}

enum TerrainShadow<'r> {
    Inline(TerrainShadowFrame),
    Prepared(PreparedTerrainShadow<'r>),
}

/// Live effects rendered after the opaque scene and before output correction.
#[derive(Default)]
pub struct SceneEffects<'a> {
    pub burnt: &'a [&'a BurntFloor],
    pub particles: Option<&'a ParticlePass>,
    /// The particles of the view of a mirror, instead of `particles`.
    pub reflected_particles: Option<&'a ReflectedParticles<'a>>,
    pub indicators: &'a [IndicatorDraw<'a>],
    pub precipitation: Option<super::PrecipitationDraw<'a>>,
    pub fallback: Option<&'a GpuCube>,
    /// How long the ripples of the pools have run.
    pub water_seconds: f32,
    /// Grown plants, also drawn into the shadow cascades.
    pub plants: Option<PlantInstances<'a>>,
    /// The mirrors whose pictures are ready for this view.
    pub mirrors: &'a [SceneMirror<'a>],
    /// Asks which glass this view shows.
    pub sight: Option<&'a GlassSight>,
}

/// Draws authored surfaces and object instances with a common directional light.
pub struct SceneRenderer {
    samples: u32,
    no_render: bool,
    no_fill: bool,
    settings: CascadeSettings,
    resources: Resources,
    terrain_shadow: Mutex<()>,
    refraction: Mutex<Option<Refraction>>,
    mirror: std::sync::OnceLock<mirror::MirrorPass>,
    smooth: Mutex<Option<Box<Smooth>>>,
}

/// The programs of the scene pass for several samples per pixel, made on their
/// first use. The frame keeps all its other state in the renderer that holds them.
struct Smooth {
    samples: u32,
    /// Only its programs and the passes over a snapshot are in use.
    scene: SceneRenderer,
    surfaces: SurfacePipelines,
    sprites: particles::Pipelines,
    /// Given back by [`SceneRenderer::free_samples`].
    target: Option<SampledTarget>,
}

impl Smooth {
    fn prepare<'a>(
        held: &'a mut Option<Box<Self>>,
        device: &SampledDevice<'_>,
        preview: &PreviewRenderer,
        settings: CascadeSettings,
        size: [u32; 2],
    ) -> &'a Self {
        let samples = device.samples();
        if held
            .as_ref()
            .is_some_and(|smooth| smooth.samples != samples)
        {
            *held = None;
        }
        let smooth = held.get_or_insert_with(|| {
            // No depth map is drawn here.
            let settings = CascadeSettings {
                resolution: 1,
                ..settings
            };
            Box::new(Self {
                samples,
                scene: SceneRenderer::with_samples(device, preview, settings),
                surfaces: preview.surface_pipelines(device),
                sprites: particles::Pipelines::new(device, &ParticlePass::atlas_layout(device)),
                target: None,
            })
        });
        if (smooth.target.as_ref()).is_none_or(|target| target.size != size) {
            // The old one goes first: both together may not fit.
            smooth.target = None;
            smooth.target = Some(SampledTarget::new(device, size, samples));
        }
        smooth
    }
}

/// The passes over a snapshot of the scene. Each is made on its first use.
struct Refraction {
    snapshot: snapshot::Snapshot,
    pools: Option<pools::PoolPass>,
    ghosts: Option<ghosts::GhostPass>,
    indicators: Option<indicator::IndicatorPass>,
    fluids: Option<particles::fluid::FluidPass>,
}

impl SceneRenderer {
    /// Allocates depth maps and pipelines that share the preview mesh and material bindings.
    pub fn new(
        device: &Device,
        preview: &PreviewRenderer,
        settings: CascadeSettings,
    ) -> Result<Self> {
        settings.validate()?;
        ensure!(
            settings.resolution <= device.limits().max_texture_dimension_2d,
            "shadow maps exceed device limits"
        );
        let device = &SampledDevice::single(device);
        Ok(Self::with_samples(device, preview, settings))
    }

    fn with_samples(
        device: &SampledDevice<'_>,
        preview: &PreviewRenderer,
        settings: CascadeSettings,
    ) -> Self {
        Self {
            samples: 1,
            no_render: false,
            no_fill: false,
            settings,
            resources: Resources::new(device, preview, settings.resolution),
            terrain_shadow: Mutex::new(()),
            refraction: Mutex::new(None),
            mirror: Default::default(),
            smooth: Mutex::new(None),
        }
    }

    /// Replaces the list of lamps that the instances of the next frame point into:
    /// see [`Instance::with_lamps`](super::super::Instance::with_lamps).
    pub fn set_object_lamps(&self, queue: &Queue, lamps: &[ObjectLamp]) {
        self.resources.set_object_lamps(queue, lamps);
    }

    /// Samples per pixel of the scene, a step of [`super::supported_samples`].
    /// The views of mirrors and the captures of probes always have one.
    pub fn set_samples(&mut self, samples: u32) {
        self.samples = samples.max(1);
    }

    /// Gives back the textures of several samples. The programs stay: the next
    /// frame that needs them would wait for them again.
    pub fn free_samples(&mut self) {
        let held = (self.smooth.get_mut()).unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(smooth) = held {
            smooth.target = None;
        }
    }

    /// Disable the main scene submission or retain all its draws while
    /// excluding every fragment from the color passes.
    pub fn debug_draw_mode(&mut self, no_render: bool, no_fill: bool) {
        self.no_render = no_render;
        self.no_fill = no_fill;
    }

    /// Draws the same visible surfaces into the shadow and color passes.
    ///
    /// Timestamp capture returns a readback only if the device enabled timestamp queries.
    pub fn draw(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<Option<PendingSceneTiming>> {
        self.draw_with_probe_yaw(gpu, preview, target, (camera, 0.0), scene, light)
    }

    /// Draws a scene whose local axes are rotated from the static probe's world axes.
    ///
    /// Supply the local-to-world Y rotation in radians. Positions and the camera stay
    /// in the same scene space; only the final reflection direction is rotated.
    pub fn draw_with_probe_yaw(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        target: &RenderTarget,
        (camera, probe_yaw): (&CameraView, f32),
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<Option<PendingSceneTiming>> {
        self.draw_with_probe(
            gpu,
            preview,
            target,
            (camera, probe_yaw, None),
            scene,
            light,
        )
    }

    /// Draws the scene with a captured exterior probe when available.
    ///
    /// A probe with no successful capture leaves each mesh's static fallback active.
    pub fn draw_with_probe(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        target: &RenderTarget,
        (camera, probe_yaw, probe): (&CameraView, f32, Option<&SceneProbe>),
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<Option<PendingSceneTiming>> {
        self.draw_with_terrain_shadow(
            gpu,
            preview,
            target,
            (camera, probe_yaw, probe, None),
            scene,
            light,
        )
    }

    /// Draws the scene using a separate depth map for distant world terrain.
    pub fn draw_with_terrain_shadow(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        target: &RenderTarget,
        (camera, probe_yaw, probe, terrain_shadow): (
            &CameraView,
            f32,
            Option<&SceneProbe>,
            Option<TerrainShadowFrame>,
        ),
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<Option<PendingSceneTiming>> {
        self.draw_scene(
            gpu,
            preview,
            target,
            (
                camera,
                probe_yaw,
                probe,
                terrain_shadow.map(TerrainShadow::Inline),
                SceneEffects::default(),
            ),
            scene,
            light,
        )
    }

    /// Submits the terrain shadow using its own set of casters and instance transforms.
    pub fn prepare_terrain_shadow(
        &self,
        (device, queue): (&Device, &Queue),
        preview: &PreviewRenderer,
        frame: TerrainShadowFrame,
        scene: &SceneBatches<'_>,
        timestamps: bool,
    ) -> Result<PreparedTerrainShadow<'_>> {
        let guard = self.lock_terrain_shadow()?;
        let view = self.terrain_shadow_view(device, frame)?;
        if self.no_render {
            // Nothing will be drawn with it.
            return Ok(PreparedTerrainShadow {
                renderer: self,
                frame,
                view,
                timing: None,
                _guard: guard,
            });
        }
        prepare_batches(queue, scene)?;
        let queries = (timestamps && device.features().contains(Features::TIMESTAMP_QUERY))
            .then(|| FrameQueries::new(device, 1));
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("World terrain shadow frame"),
        });
        self.encode_terrain_shadow(
            queue,
            preview,
            scene,
            &mut encoder,
            (frame, view),
            queries.as_ref().map(|queries| queries.writes(0)),
        );
        let timing = queries.map(|queries| queries.resolve(device, queue, &mut encoder));
        queue.submit([encoder.finish()]);
        Ok(PreparedTerrainShadow {
            renderer: self,
            frame,
            view,
            timing,
            _guard: guard,
        })
    }

    /// Uses an already submitted terrain depth map while drawing the camera frame.
    pub fn draw_with_prepared_terrain_shadow(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        target: &RenderTarget,
        (camera, probe_yaw, probe, terrain_shadow): (
            &CameraView,
            f32,
            Option<&SceneProbe>,
            Option<PreparedTerrainShadow<'_>>,
        ),
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<Option<PendingSceneTiming>> {
        self.draw_scene(
            gpu,
            preview,
            target,
            (
                camera,
                probe_yaw,
                probe,
                terrain_shadow.map(TerrainShadow::Prepared),
                SceneEffects::default(),
            ),
            scene,
            light,
        )
    }

    /// Submits live Swarm particles in the lot's color pass.
    pub fn draw_with_particles(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        target: &RenderTarget,
        (camera, yaw, probe, shadow): (
            &CameraView,
            f32,
            Option<&SceneProbe>,
            Option<PreparedTerrainShadow<'_>>,
        ),
        scene: &SceneBatches<'_>,
        (light, particles): (SceneLight, Option<&ParticlePass>),
    ) -> Result<Option<PendingSceneTiming>> {
        self.draw_with_effects(
            gpu,
            preview,
            target,
            (camera, yaw, probe, shadow),
            scene,
            (
                light,
                SceneEffects {
                    particles,
                    ..Default::default()
                },
            ),
        )
    }

    /// Draws active slot meshes and particle effects in their scene order.
    pub fn draw_with_effects(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        target: &RenderTarget,
        (camera, yaw, probe, shadow): (
            &CameraView,
            f32,
            Option<&SceneProbe>,
            Option<PreparedTerrainShadow<'_>>,
        ),
        scene: &SceneBatches<'_>,
        (light, effects): (SceneLight, SceneEffects<'_>),
    ) -> Result<Option<PendingSceneTiming>> {
        self.draw_scene(
            gpu,
            preview,
            target,
            (
                camera,
                yaw,
                probe,
                shadow.map(TerrainShadow::Prepared),
                effects,
            ),
            scene,
            light,
        )
    }

    fn draw_scene(
        &self,
        (device, queue): (&Device, &Queue),
        preview: &PreviewRenderer,
        target: &RenderTarget,
        (camera, probe_yaw, probe, terrain_shadow, effects): (
            &CameraView,
            f32,
            Option<&SceneProbe>,
            Option<TerrainShadow<'_>>,
            SceneEffects<'_>,
        ),
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<Option<PendingSceneTiming>> {
        #[cfg(feature = "tracy")]
        let _frame = crate::profiling::scene_frame();
        if self.no_render {
            return Ok(None);
        }
        ensure!(probe_yaw.is_finite(), "invalid reflection probe yaw");
        let mut held = (self.smooth.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
        let samples = if camera.for_mirror { 1 } else { self.samples };
        let sampled = &SampledDevice::new(device, samples);
        let smooth = (samples > 1)
            .then(|| Smooth::prepare(&mut held, sampled, preview, self.settings, target.size));
        let passes = smooth.map_or(self, |smooth| &smooth.scene);
        let surfaces = smooth.map_or(&preview.surfaces, |smooth| &smooth.surfaces);
        let sprites = smooth.map(|smooth| &smooth.sprites);
        let mut inline = None;
        let mut prepared = None;
        match terrain_shadow.filter(|_| light.shadows) {
            Some(TerrainShadow::Inline(frame)) => {
                let guard = self.lock_terrain_shadow()?;
                inline = Some((frame, self.terrain_shadow_view(device, frame)?, guard));
            }
            Some(TerrainShadow::Prepared(shadow)) => {
                ensure!(
                    std::ptr::eq(shadow.renderer, self),
                    "terrain shadow was prepared on a different scene renderer"
                );
                prepared = Some(shadow);
            }
            None => {}
        }
        let terrain = inline
            .as_ref()
            .map(|(frame, view, _)| (*frame, *view))
            .or_else(|| prepared.as_ref().map(|shadow| (shadow.frame, shadow.view)));
        let direction = Vec3::from_array(light.toward_light)
            .try_normalize()
            .context("invalid light direction")?;
        prepare_batches(queue, scene)?;
        let plants = effects.plants.as_ref();
        if let Some(plants) = plants {
            plants.write(queue)?;
        }
        let cascades = if light.shadows {
            camera_cascades(camera, light.toward_light, self.settings)?
        } else {
            None
        };
        let [terrain_fog_parameters, terrain_fog_color, terrain_water_parameters, terrain_water_color] =
            camera
                .terrain_fog()
                .map_or([[0.; 4]; 4], TerrainFog::uniforms);
        let diffuse = probe.and_then(SceneProbe::diffuse_cube);
        let curve = camera.gamma_curve();
        let bloom = camera.bloom_high_resolution();
        let mut gamma_cache = curve.map(|_| {
            self.resources
                .gamma_blit
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        });
        let gamma = gamma_cache.as_mut().zip(curve).map(|(cache, curve)| {
            let blit = cache.get_or_insert_with(|| gamma::GammaBlit::new(device, target.size));
            blit.resize(device, target.size);
            blit.write_curve(queue, curve.channels(), bloom.is_some());
            blit
        });
        let (world_sin, world_cos) = probe_yaw.sin_cos();
        let mut params = LightParameters {
            projections: Default::default(),
            camera_depth: camera
                .direction
                .extend(-camera.direction.dot(Vec3::from_array(camera.eye())))
                .to_array(),
            toward_light: direction
                .extend(u32::from(cascades.is_some()) as f32)
                .to_array(),
            splits: [0.; 4],
            blend_starts: [0.; 4],
            camera_eye: Vec3::from_array(camera.eye())
                .extend(u32::from(terrain.is_some()) as f32)
                .to_array(),
            terrain_projection: terrain.map_or([[0.; 4]; 4], |(frame, _)| frame.projection),
            terrain_fog_parameters,
            terrain_fog_color,
            terrain_water_parameters,
            terrain_water_color,
            diffuse_probe: [
                u32::from(diffuse.is_some()) as f32,
                world_sin,
                world_cos,
                camera.night_glow,
            ],
            raw_color: [
                u8::from(gamma.is_some()) as f32,
                u8::from(bloom.is_some()) as f32,
                camera.bloom_ramp[0],
                camera.bloom_ramp[1],
            ],
            sun_color: Vec3::from_array(camera.sun_color())
                .extend(camera.fallback_sun)
                .to_array(),
            probe_light: Vec3::from_array(camera.probe_light)
                .extend(u8::from(camera.area_fog) as f32)
                .to_array(),
            lot_tint: camera.lot_tint,
            black_light: camera.black_light,
        };
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("Lot frame"),
        });
        let cascade_passes = if cascades.is_some() { CASCADES } else { 0 };
        let shadow_passes = cascade_passes + usize::from(inline.is_some());
        let rain = (effects.precipitation.as_ref()).filter(|rain| !rain.places.is_empty());
        let queries = (light.timestamps && device.features().contains(Features::TIMESTAMP_QUERY))
            .then(|| FrameQueries::new(device, shadow_passes + 1 + usize::from(rain.is_some())));
        if let Some(cascades) = cascades {
            for (index, (cascade, shadow)) in cascades
                .iter()
                .zip(&self.resources.shadow_views)
                .enumerate()
            {
                params.projections[index] = cascade.projection;
                params.splits[index] = cascade.far;
                params.blend_starts[index] = cascade.blend_start;
                queue.write_buffer(&shadow.matrix, 0, bytemuck::bytes_of(&cascade.projection));
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("Lot shadow cascade"),
                    depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                        view: &shadow.layer,
                        depth_ops: Some(Operations {
                            load: LoadOp::Clear(1.),
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: queries.as_ref().map(|queries| queries.writes(index)),
                    ..Default::default()
                });
                pass.set_bind_group(0, &shadow.bind, &[]);
                draw_batches(
                    preview,
                    &mut pass,
                    scene,
                    BatchPass::Material(&self.resources.depth, None, None),
                );
                if let Some(plants) = plants {
                    plants.draw(&mut pass, &self.resources.plants.shadow, PlantPass::Shadow);
                }
            }
        }
        if let Some((frame, view, _)) = inline.as_ref() {
            self.encode_terrain_shadow(
                queue,
                preview,
                scene,
                &mut encoder,
                (*frame, view),
                queries
                    .as_ref()
                    .map(|queries| queries.writes(cascade_passes)),
            );
        }
        queue.write_buffer(
            &self.resources.lighting_buffer,
            0,
            bytemuck::bytes_of(&params),
        );
        preview.write_camera(queue, camera, probe_yaw);
        let mut falling = self
            .resources
            .precipitation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(rain) = rain {
            let falling = match falling.take().filter(|held| held.holds(rain)) {
                Some(held) => falling.insert(held),
                None => falling.insert(self.resources.precipitation(device, rain)),
            };
            falling.write(queue, camera, rain)?;
            let times = queries.as_ref();
            falling.encode_cover(
                &self.resources.rain_pipelines,
                &mut encoder,
                (
                    rain,
                    plants.map(|plants| (plants, &self.resources.plants.shadow)),
                ),
                times.map(|queries| queries.writes(shadow_passes + 1)),
            );
        } else if !camera.for_mirror {
            // The view that a mirror belongs to may still have rain.
            *falling = None;
        }
        let lighting =
            self.resources
                .lighting_for_scene(device, terrain.map(|(_, view)| view), probe);
        let shown_sky = camera.sky_gradient().filter(|_| !camera.black_backdrop);
        let sky = shown_sky.map(|gradient| {
            let sky = passes.resources.sky(sampled);
            let shown = sky.write(queue, camera, gradient);
            (sky, shown)
        });
        let color = gamma
            .as_deref()
            .filter(|_| !camera.for_mirror)
            .map_or(&target.color, gamma::GammaBlit::source);
        // The passes after the scene read the resolved colors.
        let (drawn, depth, resolved) = match smooth.and_then(|smooth| smooth.target.as_ref()) {
            Some(target) => (&target.color, &target.depth, Some(color)),
            None => (color, &target.depth, None),
        };
        let mirrors = effects.mirrors.iter().map(|mirror| {
            let pass = (passes.mirror).get_or_init(|| mirror::MirrorPass::new(sampled, preview));
            (pass, pass.bind(device, queue, mirror))
        });
        let mirrors: Vec<_> = mirrors.collect();
        let sight = effects.sight.map(|sight| {
            let pass = (passes.mirror).get_or_init(|| mirror::MirrorPass::new(sampled, preview));
            (sight, pass, pass.bind_sight(device, queue, sight))
        });
        let needed = if self.no_fill {
            Some([0; 4])
        } else {
            camera.needed_pixels(target.size)
        };
        let limit = |pass: &mut RenderPass<'_>| {
            if let Some([left, top, width, height]) = needed {
                pass.set_scissor_rect(left, top, width, height);
            }
        };
        if (scene.surfaces.iter()).any(|batch| batch.mesh.visible_occult().is_some()) {
            passes.resources.prepare_occults(sampled, preview);
        }
        let ghosts: Vec<_> = scene
            .surfaces
            .iter()
            .filter_map(|batch| Some((batch.mesh, batch.mesh.visible_ghost(camera)?)))
            .collect();
        let (pools, seas): (Vec<_>, Vec<_>) = scene
            .surfaces
            .iter()
            .filter_map(|batch| Some((batch, batch.mesh.sea_surface.as_ref()?)))
            .partition(|(_, water)| matches!(water.kind, WaterKind::Pool(_)));
        let pools: Vec<_> = (pools.into_iter())
            .map(|(batch, water)| (batch.mesh, water))
            .collect();
        for (_, water) in &seas {
            water.prepare(queue, camera, direction);
        }
        let fluids = effects.particles.is_some_and(ParticlePass::refracts);
        let refract =
            fluids || !(effects.indicators.is_empty() && ghosts.is_empty() && pools.is_empty());
        {
            let mut pass = scene_pass(
                &mut encoder,
                (drawn, resolved),
                depth,
                "Lot color",
                Some(Color {
                    a: f64::from(u8::from(bloom.is_none())),
                    ..if camera.black_backdrop {
                        Color::BLACK
                    } else {
                        Color {
                            r: 0.09,
                            g: 0.11,
                            b: 0.14,
                            a: 1.,
                        }
                    }
                }),
                if refract {
                    StoreOp::Store
                } else {
                    StoreOp::Discard
                },
                (
                    queries
                        .as_ref()
                        .map(|queries| queries.writes(shadow_passes)),
                    effects.sight.map(GlassSight::queries),
                ),
            );
            limit(&mut pass);
            if let Some((sky, shown)) = sky {
                sky.draw(&mut pass, self.resources.sky_material.get(), shown);
            }
            pass.set_bind_group(0, &preview.view, &[]);
            pass.set_bind_group(2, lighting.as_ref(), &[]);
            draw_batches(
                preview,
                &mut pass,
                scene,
                BatchPass::Material(
                    &passes.resources.color,
                    bloom.map(|_| &passes.resources.terrain_bloom),
                    Some([
                        &passes.resources.fullbright,
                        &passes.resources.interior,
                        &passes.resources.emission,
                    ]),
                ),
            );
            if let Some(plants) = plants {
                plants.draw(&mut pass, &passes.resources.plants.color, PlantPass::Color);
            }
            if let Some(particles) = effects.particles {
                particles.draw_models(&mut pass, &passes.resources.particle_models);
            }
            draw_batches(
                preview,
                &mut pass,
                scene,
                BatchPass::Mirror {
                    pipelines: surfaces,
                    probe: probe.and_then(SceneProbe::captured_cube),
                    preserve_alpha: bloom.is_some(),
                },
            );
            for (glass, picture) in &mirrors {
                let probe = probe.and_then(SceneProbe::captured_cube);
                let mirror = BatchPass::SceneMirror {
                    probe,
                    glass,
                    picture,
                };
                draw_batches(preview, &mut pass, scene, mirror);
            }
            // Only what is solid hides glass. The rest of the scene blends over it.
            if let Some((_, glass, pieces)) = &sight {
                for (index, piece) in (0..).zip(pieces) {
                    pass.begin_occlusion_query(index);
                    draw_batches(
                        preview,
                        &mut pass,
                        scene,
                        BatchPass::GlassSight { glass, piece },
                    );
                    pass.end_occlusion_query();
                }
            }
            if !effects.burnt.is_empty() {
                pass.set_pipeline(&passes.resources.burnt);
                pass.set_bind_group(0, &preview.view, &[]);
                pass.set_bind_group(2, lighting.as_ref(), &[]);
                for floor in effects.burnt {
                    floor.draw(&mut pass);
                }
            }
            draw_batches(preview, &mut pass, scene, BatchPass::DropShadow(surfaces));
            if !seas.is_empty() {
                pass.set_bind_group(0, &preview.view, &[]);
                pass.set_bind_group(2, lighting.as_ref(), &[]);
                for (batch, surface) in seas {
                    pass.set_pipeline(match surface.kind {
                        WaterKind::Sea => &passes.resources.sea,
                        _ => &passes.resources.lot_water,
                    });
                    surface.draw(&mut pass, batch.mesh, batch.parts);
                }
            }
            passes.draw_faded(
                preview,
                &mut pass,
                (scene, plants),
                camera.eye().into(),
                (lighting.as_ref(), bloom.is_some()),
            );
            if let Some(objects) = &scene.objects {
                preview.draw_particle_jets(
                    (device, queue),
                    &mut pass,
                    objects,
                    camera,
                    (&passes.resources.jets, lighting.as_ref()),
                )?;
            }
            if let Some((rain, falling)) = rain.zip(falling.as_ref()) {
                let gpu = (device, &passes.resources.rain_pipelines);
                falling.draw(gpu, &mut pass, preview, rain, lighting.as_ref())?;
            }
            if let Some(particles) = effects.particles.filter(|_| !refract) {
                particles.draw(&mut pass, sprites, None)?;
            }
            if let Some(particles) = effects.reflected_particles.filter(|_| !refract) {
                particles.draw(&mut pass, sprites)?;
            }
        }
        if refract {
            let yaw = [world_sin, world_cos];
            let mut cache = passes
                .refraction
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Refraction {
                snapshot,
                pools: pool_pass,
                ghosts: ghost_pass,
                indicators: indicator_pass,
                fluids: fluid_pass,
            } = cache.get_or_insert_with(|| Refraction {
                snapshot: snapshot::Snapshot::new(device),
                pools: None,
                ghosts: None,
                indicators: None,
                fluids: None,
            });
            let ghost_pass = (!ghosts.is_empty()).then(|| {
                let pass = ghost_pass.get_or_insert_with(|| {
                    ghosts::GhostPass::new(sampled, preview, &snapshot.layout)
                });
                let view = ghosts::View {
                    camera,
                    yaw,
                    linear: gamma.is_some(),
                    bloom: bloom.is_some(),
                };
                pass.prepare((sampled, queue), &ghosts, view);
                pass
            });
            let cube = probe
                .and_then(SceneProbe::captured_cube)
                .or(effects.fallback);
            let pool_pass = if pools.is_empty() {
                None
            } else {
                let cube = cube.context("missing pool reflection probe")?;
                let pass = pool_pass.get_or_insert_with(|| {
                    pools::PoolPass::new(sampled, preview, &snapshot.layout)
                });
                let view = pools::View {
                    camera,
                    toward_sun: direction,
                    yaw,
                    seconds: effects.water_seconds,
                    linear: gamma.is_some(),
                    bloom: bloom.is_some(),
                    raining: preview.rain_rings.is_falling(),
                };
                pass.prepare(queue, &pools, &view);
                Some((pass, cube))
            };
            let draws = effects.indicators;
            let indicator_pass = if draws.is_empty() {
                None
            } else {
                let cube = cube.context("missing indicator reflection probe")?;
                let pass = indicator_pass.get_or_insert_with(|| {
                    indicator::IndicatorPass::new(sampled, preview, &snapshot.layout, draws.len())
                });
                pass.prepare((device, queue), draws, (camera, direction, yaw))?;
                Some((pass, cube))
            };
            let fluid_pass = if fluids {
                if fluid_pass.is_none() {
                    let gpu = (sampled, queue);
                    *fluid_pass = Some(particles::fluid::FluidPass::new(
                        gpu,
                        preview,
                        &snapshot.layout,
                    )?);
                }
                fluid_pass
                    .as_ref()
                    .inspect(|pass| pass.prepare(queue, camera, yaw))
            } else {
                None
            };
            let background = snapshot.take(device, &mut encoder, color.texture());
            let mut pass = scene_pass(
                &mut encoder,
                (drawn, resolved),
                depth,
                "Actor slot effects",
                None,
                StoreOp::Discard,
                (None, None),
            );
            limit(&mut pass);
            if let Some((pool_pass, cube)) = pool_pass {
                pool_pass.draw(&mut pass, preview, (cube, background), &pools);
            }
            if let Some(ghost_pass) = ghost_pass {
                ghost_pass.draw(&mut pass, preview, background, &ghosts);
            }
            if let Some((indicators, cube)) = indicator_pass {
                indicators.draw(&mut pass, preview, (cube, background), draws);
            }
            if let Some(particles) = effects.particles {
                let fluid = fluid_pass.map(|pass| particles::fluid::View {
                    pass,
                    cube,
                    snapshot: background,
                });
                particles.draw(&mut pass, sprites, fluid.as_ref())?;
            }
            if let Some(particles) = effects.reflected_particles {
                particles.draw(&mut pass, sprites)?;
            }
        }
        if let Some(particles) = effects.particles {
            particles.draw_mosaics(device, &mut encoder, color, camera);
        }
        if let Some(gamma) = gamma.filter(|_| !camera.for_mirror) {
            gamma.draw(device, &mut encoder, &target.color, bloom);
        }
        if let Some((sight, ..)) = sight {
            sight.resolve(&mut encoder);
        }
        let earlier_timing = prepared.as_mut().and_then(|shadow| shadow.timing.take());
        let timing = queries.map(|queries| {
            let times = queries.resolve(device, queue, &mut encoder);
            PendingSceneTiming::new(times, earlier_timing, rain.is_some())
        });
        queue.submit([encoder.finish()]);
        Ok(timing)
    }

    /// Blends trees near the camera, fading characters, fading objects and the
    /// edges of hair over the solid scene, from far to near.
    fn draw_faded(
        &self,
        preview: &PreviewRenderer,
        pass: &mut RenderPass<'_>,
        (scene, plants): (&SceneBatches<'_>, Option<&PlantInstances<'_>>),
        eye: Vec3,
        (lighting, bloom): (&BindGroup, bool),
    ) {
        let characters = scene.surfaces.iter().filter_map(|batch| {
            let mesh = batch.mesh;
            let faded = match (mesh.fade, mesh.sim_parts()) {
                (Some(opacity), _) => Faded::Character(batch, opacity),
                (None, Some(sim)) if !sim.hair.is_empty() => Faded::HairEdges(mesh, &sim.hair),
                _ => return None,
            };
            Some((eye.distance(mesh.place), faded))
        });
        let objects = scene.objects.iter().flat_map(|objects| {
            objects
                .batches
                .iter()
                .filter(|batch| objects.blends(batch))
                .map(move |batch| {
                    let object = &objects.transforms[batch.instances.start as usize];
                    let faded = Faded::Object(objects, batch);
                    (eye.distance(object.position()), faded)
                })
        });
        // The stable sort leaves them after the solid parts of their object.
        let overlays = scene.objects.iter().flat_map(|objects| {
            objects
                .batches
                .iter()
                .filter(|batch| {
                    batch.opacity > 0. && batch.mesh.visible_overlays().next().is_some()
                })
                .map(move |batch| {
                    let object = &objects.transforms[batch.instances.start as usize];
                    let faded = Faded::Overlays(objects, batch);
                    (eye.distance(object.position()), faded)
                })
        });
        let plants = plants.into_iter().flat_map(|plants| {
            plants
                .fading()
                .map(move |(position, draw)| (eye.distance(position), Faded::Plant(plants, draw)))
        });
        let mut faded: Vec<_> = characters
            .chain(objects)
            .chain(overlays)
            .chain(plants)
            .collect();
        if faded.is_empty() {
            return;
        }
        faded.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        pass.set_bind_group(0, &preview.view, &[]);
        pass.set_bind_group(2, lighting, &[]);
        // Only the nearest surface of a mesh, found by the first draw.
        let nearest = |pass: &mut RenderPass<'_>,
                       mesh: &GpuMesh,
                       parts: Option<&[usize]>,
                       instances: &std::ops::Range<u32>| {
            let FadedModel { depth, front, back } = &self.resources.faded_model;
            for pipeline in [depth, front, back] {
                pass.set_pipeline(pipeline);
                let instances = InstanceDraw::Batched(instances.clone());
                preview.draw_solid(pass, mesh, parts, instances, bloom, None);
            }
        };
        for ((_, faded), mark) in faded.into_iter().zip((1..=0xff).cycle()) {
            match faded {
                Faded::Object(objects, batch) if objects.is_billboard(batch) => {
                    pass.set_vertex_buffer(1, objects.buffer.buffer.slice(..));
                    let [plain, lit] = &self.resources.faded_billboards;
                    let pipeline = objects.buffer.lit_billboards(pass, plain, Some(lit));
                    objects.buffer.bind_billboards(pass, pipeline);
                    set_opacity(pass, batch.opacity);
                    let instances = InstanceDraw::Batched(batch.instances.clone());
                    preview.draw_solid(pass, batch.mesh, None, instances, bloom, None);
                }
                Faded::Plant(plants, draw) => {
                    plants.draw_fading(pass, &self.resources.plants, draw);
                }
                Faded::Overlays(objects, batch) => {
                    pass.set_vertex_buffer(1, objects.buffer.buffer.slice(..));
                    let pipelines = &self.resources.overlays;
                    preview.draw_overlays(pass, batch.mesh, &batch.instances, pipelines);
                }
                Faded::Object(objects, batch) => {
                    pass.set_vertex_buffer(1, objects.buffer.buffer.slice(..));
                    pass.set_stencil_reference(mark);
                    set_opacity(pass, batch.opacity);
                    nearest(pass, batch.mesh, None, &batch.instances);
                }
                Faded::Character(batch, opacity) => {
                    pass.set_vertex_buffer(1, preview.surface_instance(batch.mesh).slice(..));
                    pass.set_stencil_reference(mark);
                    set_opacity(pass, opacity);
                    let Some(sim) = batch.mesh.sim_parts() else {
                        nearest(pass, batch.mesh, batch.parts, &(0..1));
                        continue;
                    };
                    let FadedSim { depth, color } = &self.resources.faded_sim;
                    for pipelines in [depth, color] {
                        draw_sim(preview, pass, batch.mesh, sim, pipelines, bloom);
                    }
                }
                Faded::HairEdges(mesh, hair) => {
                    pass.set_vertex_buffer(1, preview.surface_instance(mesh).slice(..));
                    pass.set_pipeline(&self.resources.hair_edges);
                    let instances = InstanceDraw::Batched(0..1);
                    preview.draw_solid(pass, mesh, Some(hair), instances, bloom, None);
                }
            }
        }
    }

    fn lock_terrain_shadow(&self) -> Result<MutexGuard<'_, ()>> {
        self.terrain_shadow.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => anyhow::anyhow!("the terrain shadow map is still reserved"),
            TryLockError::Poisoned(_) => {
                anyhow::anyhow!("the terrain shadow reservation is poisoned")
            }
        })
    }

    fn terrain_shadow_view(
        &self,
        device: &Device,
        frame: TerrainShadowFrame,
    ) -> Result<&TerrainShadowView> {
        ensure!(
            matches!(frame.resolution, 1024 | 2048)
                && frame.resolution <= device.limits().max_texture_dimension_2d
                && frame
                    .projection
                    .iter()
                    .flatten()
                    .all(|value| value.is_finite()),
            "invalid terrain shadow map"
        );
        Ok(self.resources.terrain_shadow(device, frame.resolution))
    }

    fn encode_terrain_shadow(
        &self,
        queue: &Queue,
        preview: &PreviewRenderer,
        scene: &SceneBatches<'_>,
        encoder: &mut CommandEncoder,
        (frame, view): (TerrainShadowFrame, &TerrainShadowView),
        timestamp_writes: Option<RenderPassTimestampWrites<'_>>,
    ) {
        let shadow = &view.shadow;
        queue.write_buffer(&shadow.matrix, 0, bytemuck::bytes_of(&frame.projection));
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("World terrain shadow"),
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &shadow.layer,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes,
            ..Default::default()
        });
        pass.set_scissor_rect(1, 1, frame.resolution - 2, frame.resolution - 2);
        pass.set_bind_group(0, &shadow.bind, &[]);
        draw_batches_with_casters(
            preview,
            &mut pass,
            scene,
            BatchPass::Material(&self.resources.terrain_depth, None, None),
            GpuMesh::casts_terrain_shadows,
        );
    }
}

fn prepare_batches(queue: &Queue, scene: &SceneBatches<'_>) -> Result<()> {
    for batch in scene.surfaces {
        ensure!(
            batch
                .parts
                .is_none_or(|parts| parts.iter().all(|&part| part < batch.mesh.draws.len())),
            "unknown lot surface part"
        );
    }
    if let Some(objects) = &scene.objects {
        objects
            .buffer
            .write(queue, objects.transforms, objects.batches)?;
    }
    Ok(())
}

pub(super) fn color_pass<'a>(
    encoder: &'a mut CommandEncoder,
    color: &TextureView,
    depth: &TextureView,
    label: &str,
    clear: Color,
    timestamp_writes: Option<RenderPassTimestampWrites<'_>>,
) -> RenderPass<'a> {
    scene_pass(
        encoder,
        (color, None),
        depth,
        label,
        Some(clear),
        StoreOp::Discard,
        (timestamp_writes, None),
    )
}

/// `resolved` takes the mean of the samples of `color`, which then last as long
/// as the depth.
fn scene_pass<'a>(
    encoder: &'a mut CommandEncoder,
    (color, resolved): (&TextureView, Option<&TextureView>),
    depth: &TextureView,
    label: &str,
    clear: Option<Color>,
    keep_depth: StoreOp,
    (timestamp_writes, occlusion_query_set): (
        Option<RenderPassTimestampWrites<'_>>,
        Option<&QuerySet>,
    ),
) -> RenderPass<'a> {
    encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: color,
            depth_slice: None,
            resolve_target: resolved,
            ops: Operations {
                load: clear.map_or(LoadOp::Load, LoadOp::Clear),
                store: if resolved.is_some() {
                    keep_depth
                } else {
                    StoreOp::Store
                },
            },
        })],
        depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(Operations {
                load: clear.map_or(LoadOp::Load, |_| LoadOp::Clear(1.0)),
                store: keep_depth,
            }),
            stencil_ops: Some(Operations {
                load: LoadOp::Clear(0),
                store: StoreOp::Discard,
            }),
        }),
        timestamp_writes,
        occlusion_query_set,
        ..Default::default()
    })
}

enum Faded<'a> {
    HairEdges(&'a GpuMesh, &'a [usize]),
    Object(&'a SceneInstances<'a>, &'a InstanceBatch<'a>),
    /// The parts of a solid model that mix with the scene.
    Overlays(&'a SceneInstances<'a>, &'a InstanceBatch<'a>),
    Plant(&'a PlantInstances<'a>, &'a PlantDraw<'a>),
    Character(&'a StaticBatch<'a>, f32),
}

#[derive(Clone, Copy)]
enum BatchPass<'a> {
    DropShadow(&'a SurfacePipelines),
    Material(
        &'a MaterialPipelines,
        Option<&'a TerrainBloomPipelines>,
        // FullBright, room light-map and emission pipelines of the main color pass.
        Option<[&'a RenderPipeline; 3]>,
    ),
    Mirror {
        pipelines: &'a SurfacePipelines,
        probe: Option<&'a GpuCube>,
        preserve_alpha: bool,
    },
    SceneMirror {
        probe: Option<&'a GpuCube>,
        glass: &'a mirror::MirrorPass,
        picture: &'a BindGroup,
    },
    GlassSight {
        glass: &'a mirror::MirrorPass,
        piece: &'a BindGroup,
    },
}

fn draw_sim(
    preview: &PreviewRenderer,
    pass: &mut RenderPass<'_>,
    mesh: &GpuMesh,
    sim: &SimParts,
    pipelines: &SimPipelines,
    bloom: bool,
) {
    for (pipeline, parts) in [
        (&pipelines.body, &sim.body),
        (&pipelines.two_sided, &sim.two_sided),
        (&pipelines.hair, &sim.hair),
    ] {
        if parts.is_empty() {
            continue;
        }
        pass.set_pipeline(pipeline);
        let instances = InstanceDraw::Batched(0..1);
        preview.draw_solid(pass, mesh, Some(parts), instances, bloom, None);
    }
    if let Some(occult) = mesh.visible_occult() {
        occult.draw(preview, pass, mesh, pipelines, bloom);
    }
}

fn draw_batches(
    preview: &PreviewRenderer,
    pass: &mut RenderPass<'_>,
    scene: &SceneBatches<'_>,
    batch_pass: BatchPass<'_>,
) {
    draw_batches_with_casters(
        preview,
        pass,
        scene,
        batch_pass,
        GpuMesh::casts_scene_shadows,
    );
}

fn draw_batches_with_casters(
    preview: &PreviewRenderer,
    pass: &mut RenderPass<'_>,
    scene: &SceneBatches<'_>,
    batch_pass: BatchPass<'_>,
    casts_shadow: impl Fn(&GpuMesh) -> bool,
) {
    let draw =
        |pass: &mut RenderPass<'_>, mesh: &GpuMesh, parts, instances, regular| match batch_pass {
            BatchPass::Material(pipelines, bloom, special) => {
                if pipelines.depth_only && !casts_shadow(mesh) {
                    return;
                }
                preview.draw_solid(
                    pass,
                    mesh,
                    parts,
                    instances,
                    bloom.is_some(),
                    special.zip(regular).map(
                        |([fullbright, interior, emission], (regular, rug))| SpecialPipelines {
                            fullbright,
                            interior,
                            emission,
                            regular,
                            rug,
                        },
                    ),
                );
            }
            BatchPass::DropShadow(pipelines) => {
                preview.draw_drop_shadows(pass, pipelines, (mesh, parts, instances));
            }
            BatchPass::Mirror {
                pipelines,
                probe,
                preserve_alpha,
            } => {
                let draw = (mesh, parts, instances);
                preview.draw_mirrors(pass, pipelines, draw, probe, preserve_alpha);
            }
            BatchPass::SceneMirror {
                probe,
                glass,
                picture,
            } => glass.draw(preview, pass, (mesh, parts, instances), (probe, picture)),
            BatchPass::GlassSight { glass, piece } => {
                glass.draw_sight(preview, pass, (mesh, parts, instances), piece);
            }
        };
    // Shadow maps keep what the main pass draws in a pass of its own.
    let depth_only =
        matches!(batch_pass, BatchPass::Material(pipelines, _, _) if pipelines.depth_only);
    if let BatchPass::Material(pipelines, _, _) = batch_pass {
        pass.set_pipeline(&pipelines.regular);
    }
    if !scene.surfaces.is_empty() {
        for batch in scene.surfaces {
            if !depth_only && batch.mesh.fade.is_some() {
                continue;
            }
            pass.set_vertex_buffer(1, preview.surface_instance(batch.mesh).slice(..));
            if let BatchPass::Material(pipelines, bloom, _) = batch_pass {
                if let Some((sims, sim)) = pipelines.sims.as_ref().zip(batch.mesh.sim_parts()) {
                    draw_sim(preview, pass, batch.mesh, sim, sims, bloom.is_some());
                    pass.set_pipeline(&pipelines.regular);
                    continue;
                }
            }
            let mut regular = None;
            let restore = if let BatchPass::Material(pipelines, terrain_bloom, _) = batch_pass {
                regular = Some(&pipelines.regular);
                let painted =
                    terrain_bloom.map_or(pipelines.terrain.as_ref(), |bloom| Some(&bloom.painted));
                let baked = terrain_bloom.map_or(pipelines.baked_terrain_fog.as_ref(), |bloom| {
                    Some(&bloom.baked)
                });
                if let Some(pipeline) = pipelines
                    .baked_lot
                    .as_ref()
                    .filter(|_| batch.mesh.is_baked_lot)
                {
                    pass.set_pipeline(pipeline);
                    Some(&pipelines.regular)
                } else if let Some((paint, pipeline)) =
                    batch.mesh.terrain_paint.as_ref().zip(painted)
                {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(3, &paint.binding, &[]);
                    Some(&pipelines.regular)
                } else if let Some(pipeline) =
                    baked.filter(|_| batch.mesh.is_terrain && batch.mesh.terrain_paint.is_none())
                {
                    pass.set_pipeline(pipeline);
                    Some(&pipelines.regular)
                } else if let Some((light, pipeline)) = batch
                    .mesh
                    .street_light
                    .as_ref()
                    .zip(pipelines.street.as_ref())
                {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(3, &light.binding, &[]);
                    Some(&pipelines.regular)
                } else {
                    None
                }
            } else {
                None
            };
            draw(
                pass,
                batch.mesh,
                batch.parts,
                InstanceDraw::Batched(0..1),
                regular
                    .filter(|_| restore.is_none())
                    .map(|regular| (regular, None)),
            );
            if let Some(regular) = restore {
                pass.set_pipeline(regular);
            }
        }
    }
    if let Some(objects) = &scene.objects {
        pass.set_vertex_buffer(1, objects.buffer.buffer.slice(..));
        let regular = if let BatchPass::Material(pipelines, _, _) = batch_pass {
            let lit = pipelines.lit_billboards.as_ref();
            let pipeline = (objects.buffer).lit_billboards(pass, &pipelines.billboards, lit);
            objects.buffer.bind_billboards(pass, pipeline);
            let [regular, billboards] = &pipelines.rugs;
            Some(if objects.buffer.billboards.is_some() {
                (pipeline, billboards.as_ref())
            } else {
                (&pipelines.regular, regular.as_ref())
            })
        } else {
            None
        };
        for batch in objects.batches {
            if !SceneInstances::solid(batch.opacity, objects.blends(batch), depth_only) {
                continue;
            }
            let instances = if objects.individual_draws {
                InstanceDraw::Individual(batch.instances.clone())
            } else {
                InstanceDraw::Batched(batch.instances.clone())
            };
            if batch.mesh.meteor_shadow {
                if let (BatchPass::Material(pipelines, _, _), Some((restore, _))) =
                    (batch_pass, regular)
                {
                    if let Some(pipeline) = &pipelines.meteor_shadow {
                        pass.set_pipeline(pipeline);
                        pass.set_vertex_buffer(0, batch.mesh.vertex.slice(..));
                        pass.set_index_buffer(batch.mesh.triangles.slice(..), IndexFormat::Uint32);
                        for range in &batch.mesh.draws {
                            instances.encode(pass, range);
                        }
                        pass.set_pipeline(restore);
                    }
                }
                continue;
            }
            if depth_only && !batch.mesh.overlays.is_empty() && casts_shadow(batch.mesh) {
                preview.draw_overlay_shadows(pass, batch.mesh, &instances);
            }
            draw(pass, batch.mesh, None, instances, regular);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::rcol::Blend;

    use crate::preview::{
        BakedLightPart, GammaCurve, InteriorLightmapPart, LightmapUse, PixelLayout, PreparedMesh,
        PreparedTexture, Vertex,
    };

    /// The scene in a mirror has no rain, and the view of the same frame that
    /// shows the mirror keeps the maps of its own.
    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_mirror_leaves_the_maps_of_the_rain() -> Result<()> {
        let gpu = wgpu::Instance::new(InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let mesh = PreparedMesh {
            takes_lamps: true,
            vertices: [[0., 0.], [1., 0.], [0., 1.]]
                .map(|[x, y]| Vertex {
                    position: [x, y, 0.],
                    normal: [0., 0., 1.],
                    uv: [0.; 2],
                })
                .to_vec(),
            triangles: vec![0, 1, 2],
            lines: vec![0, 1],
            parts: std::iter::once(0..3).collect(),
            drop_shadows: Vec::new(),
            rugs: Vec::new(),
            plain_colors: Vec::new(),
            indicators: Vec::new(),
            center: [0.; 3],
            radius: 2.,
        };
        let images = preview.upload_images(&device, &queue, &[]);
        let mesh = preview.upload(&device, &mesh, &images, &[None])?;
        let target = RenderTarget::new(&device, [8; 2]);
        let camera = CameraView::look_at([0., 0., 4.], [0.; 3], 1., [0.1, 50.])?;
        let glass = MirrorGlass {
            center: Vec3::ZERO,
            normal: Vec3::Z,
            radius: 1.,
        };
        let mirrored = mirror_view(&camera, &[glass], 15.).context("the glass is seen")?;
        let held_after = |camera: &CameraView, falls: bool| -> Result<bool> {
            let rain = falls.then_some(crate::preview::PrecipitationDraw {
                model: &mesh,
                places: &[[0.; 3]],
                layers: 1,
                seconds: 0.,
                thinning: 1.,
                cover: &[],
                sheets: &[],
            });
            renderer.draw_with_effects(
                (&device, &queue),
                &preview,
                &target,
                (camera, 0., None, None),
                &SceneBatches {
                    surfaces: &[],
                    objects: None,
                },
                (
                    SceneLight::default(),
                    SceneEffects {
                        precipitation: rain,
                        ..Default::default()
                    },
                ),
            )?;
            let held = renderer.resources.precipitation.lock();
            Ok(held.is_ok_and(|held| held.is_some()))
        };
        assert!(held_after(&camera, true)?);
        assert!(held_after(&mirrored, false)?, "the mirror dropped the maps");
        assert!(!held_after(&camera, false)?, "the rain has ended");
        Ok(())
    }

    /// A wall behind a pane, both over the whole picture. Returns its middle.
    fn picture(
        light: [u8; 4],
        strength: f32,
        pane: Option<[f32; 4]>,
        curve: Option<GammaCurve>,
    ) -> Result<[u8; 4]> {
        drawn(pane, curve, |(device, queue), preview, mesh| {
            let map = preview.upload_lightmap(device, queue, [1, 1], &[light])?;
            let wall = Some(BakedLightPart {
                lightmap: 0,
                strength: [strength; 3],
            });
            preview.set_mesh_baked_light(device, mesh, &[[0.; 2]; 8], &[&map], &[wall, None])
        })
    }

    /// The same wall with the light that `lit` gives it.
    fn drawn(
        pane: Option<[f32; 4]>,
        curve: Option<GammaCurve>,
        lit: impl FnOnce((&Device, &Queue), &PreviewRenderer, &mut GpuMesh) -> Result<()>,
    ) -> Result<[u8; 4]> {
        let gpu = wgpu::Instance::new(InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let corners = [[-9., -9.], [9., -9.], [9., 9.], [-9., 9.]];
        let plane = |z: f32| {
            corners.map(|[x, y]| Vertex {
                position: [x, y, z],
                normal: [0., 0., 1.],
                uv: [0.; 2],
            })
        };
        let mesh = PreparedMesh {
            takes_lamps: true,
            vertices: [plane(0.), plane(1.)].concat(),
            triangles: vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
            lines: vec![0, 1],
            parts: vec![0..6, 6..12],
            drop_shadows: Vec::new(),
            rugs: Vec::new(),
            plain_colors: Vec::new(),
            indicators: Vec::new(),
            center: [0.; 3],
            radius: 13.,
        };
        let white = PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![255; 4],
        };
        let materials = preview.bind_images([&preview.upload_image(&device, &queue, &white)]);
        let mut mesh = preview.upload(&device, &mesh, &materials, &[Some(0), None])?;
        lit((&device, &queue), &preview, &mut mesh)?;
        let diffuse = pane.unwrap_or([0.; 4]);
        preview.set_mesh_blends(&device, &mut mesh, &[(1, Blend::Glass { diffuse })])?;

        let transforms = [Instance::new([0.; 3], 1., 0.)];
        let buffer = InstanceBuffer::new(&device, 1)?;
        let batches = [InstanceBatch {
            mesh: &mesh,
            instances: 0..1,
            opacity: 1.,
        }];
        let scene = SceneBatches {
            surfaces: &[],
            objects: Some(SceneInstances {
                buffer: &buffer,
                transforms: &transforms,
                batches: &batches,
                individual_draws: false,
            }),
        };
        let mut camera = CameraView::look_at([0., 0., 5.], [0.; 3], 1., [0.1, 50.])?;
        if let Some(curve) = curve {
            camera = camera.with_gamma_curve(curve);
        }
        let target = RenderTarget::new(&device, [64; 2]);
        let light = SceneLight {
            toward_light: [0., 1., 0.],
            shadows: false,
            timestamps: false,
        };
        renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
        let pixels = device.create_buffer(&BufferDescriptor {
            label: None,
            size: 64 * 256,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &pixels,
                layout: TexelCopyBufferLayout {
                    bytes_per_row: Some(256),
                    ..Default::default()
                },
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixels, MapMode::Read, .., |result| result.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(PollType::wait_indefinitely())?;
        let bytes = pixels.slice(..).get_mapped_range()?;
        let middle = 32 * 256 + 32 * 4;
        Ok(bytes[middle..middle + 4].try_into()?)
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_baked_room_takes_its_light_from_the_map_and_shows_through_glass() -> Result<()> {
        let near = |pixel: [u8; 4], value: f32| {
            let expected = value * 255.;
            let close = pixel[..3]
                .iter()
                .all(|&channel| (f32::from(channel) - expected).abs() <= 2.);
            assert!(close, "{pixel:?} instead of {expected}");
        };
        // So large a coefficient leaves the values as they are.
        let raw = Some(GammaCurve::new([1e6; 3])?);
        near(picture([0, 0, 0, 255], 3., None, raw)?, 0.25);
        near(picture([51, 51, 51, 0], 3., None, raw)?, 0.25 + 0.2 * 3.);
        // A black pane of a quarter opacity leaves three quarters of the wall.
        let shaded = picture([51, 51, 51, 0], 3., Some([0., 0., 0., 0.25]), raw)?;
        near(shaded, 0.85 * 0.75);
        // The game has no curve in ordinary light, and the map lights the wall there too.
        let encoded = |value: f32| value.powf(1. / 2.2);
        near(picture([0, 0, 0, 255], 3., None, None)?, encoded(0.25));
        near(picture([51, 51, 51, 0], 3., None, None)?, encoded(0.85));
        Ok(())
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn surfaces_outdoors_take_their_share_of_the_daylight() -> Result<()> {
        // Values as they are, without the curve of the picture.
        let raw = Some(GammaCurve::new([1e6; 3])?);
        let shaded = |shows| {
            drawn(None, raw, |(device, queue), preview, mesh| {
                let map = preview.upload_lightmap(device, queue, [1, 1], &[[0, 0, 0, 51]])?;
                let part = Some(InteriorLightmapPart {
                    lightmap: 0,
                    room: None,
                    ambient: [0.; 3],
                    uv_scale: 1.,
                    shows,
                });
                let uvs = [[0.; 2]; 8];
                preview.set_mesh_interior_lightmaps(device, mesh, &uvs, &[&map], &[part, None])
            })
        };
        let open = drawn(None, raw, |_, _, _| Ok(()))?;
        assert!(open[0] > 40 && open[0] < 255, "{open:?} shows no share");
        // A map of 51 of 255 leaves a fifth.
        for (shows, share) in [
            (LightmapUse::Roof, 0.2),
            (LightmapUse::OuterWall, 0.5 + 0.5 * 0.2),
            (LightmapUse::OuterFloor, 0.75),
        ] {
            let pixel = shaded(shows)?;
            for (channel, open) in pixel.into_iter().zip(open).take(3) {
                let expected = f32::from(open) * share;
                let close = (f32::from(channel) - expected).abs() <= 1.5;
                assert!(close, "{share}: {channel} instead of {expected}");
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_roof_has_the_color_of_its_noise_map_with_and_without_a_light_map() -> Result<()> {
        let raw = Some(GammaCurve::new([1e6; 3])?);
        let roof = |rgb: Option<[u8; 3]>, mapped: bool| {
            drawn(None, raw, |(device, queue), preview, mesh| {
                if let Some([r, g, b]) = rgb {
                    let image = |data| PreparedTexture {
                        size: [1, 1],
                        row_pitch: 4,
                        layout: PixelLayout::Rgba8,
                        data,
                    };
                    let atlas = preview.upload_image(device, queue, &image(vec![255; 4]));
                    let noise = preview.upload_image(device, queue, &image(vec![r, g, b, 255]));
                    let roof = preview.color_by_noise(device, &atlas, &noise, 5.);
                    mesh.materials = preview.bind_images([&roof]);
                }
                if !mapped {
                    return Ok(());
                }
                let map = preview.upload_lightmap(device, queue, [1, 1], &[[0, 0, 0, 255]])?;
                let part = Some(InteriorLightmapPart {
                    lightmap: 0,
                    room: None,
                    ambient: [0.; 3],
                    uv_scale: 1.,
                    shows: LightmapUse::Roof,
                });
                let uvs = [[0.; 2]; 8];
                preview.set_mesh_interior_lightmaps(device, mesh, &uvs, &[&map], &[part, None])
            })
        };
        for mapped in [false, true] {
            let [open, ..] = roof(None, mapped)?;
            assert!(open > 40);
            let [r, g, b, _] = roof(Some([255, 188, 0]), mapped)?;
            // The sRGB value 188 is half of the light.
            let half = f32::from(open) / 2.;
            assert!(r.abs_diff(open) <= 1 && b == 0, "{r} {g} {b} of {open}");
            assert!((f32::from(g) - half).abs() <= 2., "{g} instead of {half}");
        }
        Ok(())
    }

    #[test]
    fn a_hidden_batch_keeps_only_its_shadow() {
        for (opacity, blends, color) in [
            (0., false, false),
            (0.5, true, false),
            (0.5, false, true),
            (1., false, true),
        ] {
            assert_eq!(SceneInstances::solid(opacity, blends, false), color);
            assert!(SceneInstances::solid(opacity, blends, true));
        }
    }
}
