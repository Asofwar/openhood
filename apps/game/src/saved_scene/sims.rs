//! Live saved characters on a detailed lot. The native side owns model
//! readiness and controller state. GPU resources live only as long as this lot.
use std::{
    borrow::Cow,
    collections::BTreeMap,
    ffi::c_void,
    io::{self, Write},
    panic::{catch_unwind, AssertUnwindSafe},
};

use anyhow::{ensure, Context, Result};
use glam::{Mat4, Vec3};
use oh_dbpf::Tgi;
use oh_render::{
    character_material::Compositor,
    preview::{wgpu, GhostFrame, GpuMesh, PreviewRenderer, Skinning, SkinningPipeline},
};
use oh_scriptcore::sim_frame::{
    self as abi, JointRotationV1, JointTranslationV1, SimActorV2, SimActorV3, SimActorV4,
    SimActorV5, SimActorV6, SimSampleV1, VisitSimFrameV2, VisitSimFrameV3, VisitSimFrameV4,
    VisitSimFrameV5, VisitSimFrameV6,
};
use oh_ui::lot_data::viewer::OpenLot;
use oh_vfs::Vfs;
use oh_world::{lot::CharacterFrame, native_objects::appearance::TRANSPARENT};

mod ghosts;
mod materials;
mod model;
mod mosaic;
pub(super) mod portrait;
mod pose;
pub(super) mod private;
pub(super) mod tcc;

#[cfg(test)]
mod installed;

#[cfg(test)]
mod parts_test;

#[cfg(test)]
mod photo_test;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(super) enum Source {
    V2(VisitSimFrameV2),
    V3(VisitSimFrameV3),
    V4(VisitSimFrameV4),
    V5(VisitSimFrameV5),
    V6(VisitSimFrameV6),
}

pub(super) fn load(library: &libloading::Library) -> Result<Source> {
    // SAFETY: Each symbol has its own versioned ABI shared with ScriptCore.
    // The binding keeps the DLL loaded until the renderer's worker exits.
    unsafe {
        if let Ok(visitor) = library.get::<VisitSimFrameV6>(abi::SYMBOL_V6) {
            return Ok(Source::V6(*visitor));
        }
        if let Ok(visitor) = library.get::<VisitSimFrameV5>(abi::SYMBOL_V5) {
            return Ok(Source::V5(*visitor));
        }
        if let Ok(visitor) = library.get::<VisitSimFrameV4>(abi::SYMBOL_V4) {
            return Ok(Source::V4(*visitor));
        }
        if let Ok(visitor) = library.get::<VisitSimFrameV3>(abi::SYMBOL_V3) {
            return Ok(Source::V3(*visitor));
        }
        Ok(Source::V2(
            *library
                .get::<VisitSimFrameV2>(abi::SYMBOL_V2)
                .context("find the live Sim frame visitor")?,
        ))
    }
}

/// A sample names the key the script asked for; the resource may lie under
/// its paired key, as it does for the original's loader.
fn read(vfs: &Vfs, key: Tgi) -> Result<Cow<'_, [u8]>> {
    let entry = vfs
        .find(&key)
        .with_context(|| format!("missing Sim resource {key}"))?;
    vfs.read(&entry)
        .with_context(|| format!("read Sim resource {key}"))
}

struct Input {
    guid: u64,
    pose: PoseSignature,
    model: Option<model::Model>,
    look: ghosts::Look,
}

/// Marks an error of a Sim's model, which the next frame would meet again.
#[derive(Clone, Copy, Debug)]
struct BadModel;

impl std::fmt::Display for BadModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unusable Sim model")
    }
}

struct Collector<'a> {
    vfs: &'a Vfs,
    has_root: &'a dyn Fn(i32) -> bool,
    active: &'a dyn Fn(u32, u64) -> bool,
    inputs: BTreeMap<u32, Input>,
    heads: Vec<(u32, abi::UiSimSceneV2)>,
    stats: Stats,
    error: Option<anyhow::Error>,
}

extern "system" fn need_model(context: *mut c_void, guid: u64, handle: u32) -> i32 {
    // SAFETY: read_frame lends the collector for this synchronous visit only.
    let state = unsafe { &*context.cast::<Collector<'_>>() };
    i32::from(!(state.active)(handle, guid))
}

extern "system" fn accept(context: *mut c_void, actor: *const SimActorV2) {
    receive(context, actor, None);
}

fn receive(context: *mut c_void, actor: *const SimActorV2, head: Option<*const abi::UiSimSceneV2>) {
    receive_frame(context, actor, head, None, None, ghosts::Look::living(1.));
}

extern "system" fn accept_live(context: *mut c_void, frame: *const SimActorV3) {
    // SAFETY: the V3 visitor lends its actor and both arrays for this callback.
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return accept(context, std::ptr::null());
    };
    receive_frame(
        context,
        &frame.base,
        None,
        Some(&frame.rotations),
        None,
        ghosts::Look::living(1.),
    );
}

extern "system" fn accept_complete(context: *mut c_void, frame: *const SimActorV4) {
    // SAFETY: V4 lends the V3 prefix and both pose streams until we return.
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return accept(context, std::ptr::null());
    };
    receive_complete(context, frame, ghosts::Look::living(1.));
}

extern "system" fn accept_faded(context: *mut c_void, frame: *const SimActorV5) {
    // SAFETY: V5 lends the V4 prefix and the opacity until we return.
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return accept(context, std::ptr::null());
    };
    receive_complete(context, &frame.base, ghosts::Look::living(frame.opacity));
}

extern "system" fn accept_ghostly(context: *mut c_void, frame: *const SimActorV6) {
    // SAFETY: V6 lends the V5 prefix and the ghost look until we return.
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return accept(context, std::ptr::null());
    };
    let look = ghosts::Look {
        opacity: frame.base.opacity,
        ghost: frame.ghost,
        shader_seconds: frame.shader_seconds,
    };
    receive_complete(context, &frame.base.base, look);
}

fn receive_complete(context: *mut c_void, frame: &SimActorV4, look: ghosts::Look) {
    receive_frame(
        context,
        &frame.base.base,
        None,
        Some(&frame.base.rotations),
        Some(&frame.translations),
        look,
    );
}

fn receive_frame(
    context: *mut c_void,
    actor: *const SimActorV2,
    head: Option<*const abi::UiSimSceneV2>,
    rotations: Option<&abi::SimArrayV1<JointRotationV1>>,
    translations: Option<&abi::SimArrayV1<JointTranslationV1>>,
    look: ghosts::Look,
) {
    // SAFETY: read_frame lends this context exclusively to one callback at a time.
    let state = unsafe { &mut *context.cast::<Collector<'_>>() };
    if state.error.is_some() {
        return;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: ScriptCore keeps this actor and all its arrays alive during the callback.
        let actor = unsafe { actor.as_ref() }.context("null saved Sim frame")?;
        if let Some(pointer) = head {
            // SAFETY: the private visitor lends the descriptor alongside the actor.
            let scene = unsafe { pointer.as_ref() }.context("null Sim scene descriptor")?;
            let head = &scene.head;
            if actor.status == abi::READY {
                ensure!(
                    head.window != 0
                        && !head.extent.contains(&0)
                        && head.size.iter().all(|n| n.is_finite() && *n > 0.),
                    "invalid private Sim viewport"
                );
                state.heads.push((actor.handle, *scene));
            }
        }
        unsafe { state.push(actor, rotations, translations, look) }
            .with_context(|| format!("Sim {:016X}", actor.guid))
    }));
    state.error = result
        .unwrap_or_else(|_| Err(anyhow::anyhow!("Sim frame callback panicked")))
        .err();
}

impl Collector<'_> {
    unsafe fn push(
        &mut self,
        actor: &SimActorV2,
        rotations: Option<&abi::SimArrayV1<JointRotationV1>>,
        translations: Option<&abi::SimArrayV1<JointTranslationV1>>,
        look: ghosts::Look,
    ) -> Result<()> {
        ensure!(actor.guid != 0 && actor.handle != 0, "invalid Sim identity");
        ensure!(look.opacity.is_finite(), "invalid Sim opacity");
        ensure!(look.shader_seconds.is_finite(), "invalid Sim clock");
        self.stats.placed += 1;
        // Nobody waits for the model of a Sim that is not drawn.
        self.stats.detail_pending |= look.opacity >= TRANSPARENT
            && abi::model_node(actor.status).blocks_lot()
            && (self.has_root)(actor.level);
        match actor.status {
            abi::BUILDING => self.stats.building += 1,
            abi::FAILED => self.stats.failed += 1,
            abi::UNPLACED => self.stats.unplaced += 1,
            abi::READY => {
                ensure!(
                    actor.world.iter().flatten().all(|x| x.is_finite()),
                    "invalid Sim transform"
                );
                // SAFETY: All slices and the optional model belong to this immutable actor.
                let mut samples = unsafe { model::slice(&actor.samples) }?.to_vec();
                samples.sort_by_key(|sample| sample.priority);
                let rotations = match rotations {
                    Some(values) => unsafe { model::slice(values) }?.to_vec(),
                    None => Vec::new(),
                };
                let translations = match translations {
                    Some(values) => unsafe { model::slice(values) }?.to_vec(),
                    None => Vec::new(),
                };
                let model = unsafe { actor.model.as_ref() }
                    .map(|data| unsafe { model::Model::copy(data, self.vfs) })
                    .transpose()
                    .context(BadModel)?;
                ensure!(
                    model.is_some() || (self.active)(actor.handle, actor.guid),
                    "missing Sim model on initial upload"
                );
                let prev = self.inputs.insert(
                    actor.handle,
                    Input {
                        guid: actor.guid,
                        pose: PoseSignature {
                            level: actor.level,
                            world: actor.world,
                            samples,
                            rotations,
                            translations,
                        },
                        model,
                        look,
                    },
                );
                ensure!(prev.is_none(), "duplicate Sim handle");
            }
            value => anyhow::bail!("unexpected Sim model status {value}"),
        }
        Ok(())
    }
}

fn read_frame(
    source: Source,
    lot: u64,
    vfs: &Vfs,
    active: &dyn Fn(u32, u64) -> bool,
    has_root: &dyn Fn(i32) -> bool,
) -> Result<(BTreeMap<u32, Input>, Stats)> {
    let mut collector = Collector {
        vfs,
        has_root,
        active,
        inputs: BTreeMap::new(),
        heads: Vec::new(),
        stats: Stats::default(),
        error: None,
    };
    let context = std::ptr::from_mut(&mut collector).cast();
    let count = match source {
        Source::V2(visit) => visit(lot, Some(need_model), Some(accept), context),
        Source::V3(visit) => visit(lot, Some(need_model), Some(accept_live), context),
        Source::V4(visit) => visit(lot, Some(need_model), Some(accept_complete), context),
        Source::V5(visit) => visit(lot, Some(need_model), Some(accept_faded), context),
        Source::V6(visit) => visit(lot, Some(need_model), Some(accept_ghostly), context),
    };
    if let Some(error) = collector.error {
        return Err(error);
    }
    ensure!(
        usize::try_from(count).ok() == Some(collector.stats.placed),
        "incomplete saved Sim frame"
    );
    Ok((collector.inputs, collector.stats))
}

#[derive(Default, Clone, Copy, Eq, PartialEq)]
struct Stats {
    placed: usize,
    building: usize,
    detail_pending: bool,
    failed: usize,
    unplaced: usize,
    posed: usize,
    drawn: usize,
}

pub(super) type ParticleAnchors = BTreeMap<u64, (u32, [f32; 3])>;

#[derive(Default)]
pub(super) struct Scene {
    actors: BTreeMap<u32, Actor>,
    pub(super) pool_surface: Option<oh_scriptcore::sim_frame::GetPoolSurfaceV1>,
    private: private::Cache,
    pub(super) particle_anchors: ParticleAnchors,
    pipelines: Option<Pipelines>,
    ghosts: ghosts::Palettes,
    current: Stats,
    reported: Option<Stats>,
    tick: u64,
}

struct Pipelines {
    skinning: SkinningPipeline,
    colors: Compositor,
}

impl Pipelines {
    fn get<'a>(slot: &'a mut Option<Self>, device: &wgpu::Device) -> Result<&'a Self> {
        if slot.is_none() {
            *slot = Some(Self {
                skinning: SkinningPipeline::new(device)?,
                colors: Compositor::new(device, super::ASSET_BUDGET),
            });
        }
        slot.as_ref().context("missing Sim pipelines")
    }

    fn upload(
        &self,
        guid: u64,
        model: model::Model,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<(Actor, GpuMesh)> {
        self.upload_for_extent(guid, model, vfs, gpu, preview, [u32::MAX; 2])
    }

    fn upload_for_extent(
        &self,
        guid: u64,
        model: model::Model,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        extent: [u32; 2],
    ) -> Result<(Actor, GpuMesh)> {
        let (materials, images) = match tcc::lookup(&model.appearance, extent) {
            Some(colors) => colors.bind(gpu, preview),
            None => model.appearance.upload(vfs, gpu, preview, &self.colors),
        }
        .with_context(|| format!("materials of Sim {guid:016X}"))?;
        let (mut mesh, skin) = self.skinning.upload(
            gpu.0,
            preview,
            &model.mesh,
            (&materials, &images),
            &model.influences,
            model.rig.skeleton.joints().len() + 1,
        )?;
        mesh.set_sim(&model.appearance.hair_parts(), &model.two_sided_parts());
        let actor = Actor {
            guid,
            coverage: mosaic::Coverage::new(&model.mesh.vertices, &model.influences),
            outfit: model.appearance.character.outfit_key,
            center: Vec3::from_array(model.mesh.center),
            rig: model.rig,
            shaders: model.shaders,
            ghost: [0; 2],
            skin,
            last: None,
            shown: false,
        };
        Ok((actor, mesh))
    }
}

struct Actor {
    guid: u64,
    coverage: mosaic::Coverage,
    outfit: Tgi,
    center: Vec3,
    rig: pose::Rig,
    /// One for each part of the mesh.
    shaders: Vec<u32>,
    /// The ghost look the mesh has now.
    ghost: [u32; 2],
    skin: Skinning,
    last: Option<PoseSignature>,
    /// Its opacity leaves something of the model to draw.
    shown: bool,
}

#[derive(Debug, PartialEq)]
struct PoseSignature {
    level: i32,
    world: [[f32; 3]; 4],
    samples: Vec<SimSampleV1>,
    rotations: Vec<JointRotationV1>,
    translations: Vec<JointTranslationV1>,
}

struct DrawPose {
    level: u32,
    placement: Mat4,
    palette: Option<Vec<Mat4>>,
}

type Gpu<'a> = (&'a wgpu::Device, &'a wgpu::Queue);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Focus {
    pub(super) center: Vec3,
    pub(super) level: u32,
}

impl Scene {
    fn draw_pose(&self, lot: &OpenLot, id: u32, input: &Input) -> Result<Option<DrawPose>> {
        let signature = &input.pose;
        let Some(level) = lot.level_id(signature.level) else {
            return Ok(None);
        };
        let position = lot
            .particle_position(signature.world[3], false)
            .context("invalid Sim position")?;
        let axis = |i: usize| {
            lot.world_vector_to_lot(Vec3::from_array(signature.world[i]))
                .extend(0.)
        };
        let placement = Mat4::from_cols(
            axis(0),
            axis(1),
            axis(2),
            Vec3::from_array(position).extend(1.),
        );
        let cached = self
            .actors
            .get(&id)
            .filter(|actor| actor.guid == input.guid);
        let rig = match &input.model {
            Some(model) => Some(&model.rig),
            None => {
                let actor = cached.context("saved Sim model was not supplied")?;
                (actor.last.as_ref() != Some(signature)).then_some(&actor.rig)
            }
        };
        let palette = rig
            .map(|rig| {
                rig.palette(
                    lot.asset_vfs(),
                    &signature.samples,
                    &signature.rotations,
                    &signature.translations,
                    placement,
                )
            })
            .transpose()
            .with_context(|| format!("pose of Sim {:016X}", input.guid))?;
        Ok(Some(DrawPose {
            level,
            placement,
            palette,
        }))
    }

    /// Whether the lot of this scene holds the model with this handle.
    pub(super) fn holds(&self, handle: u32, guid: u64) -> bool {
        self.actors.get(&handle).is_some_and(|a| a.guid == guid)
    }

    /// The current deformation, including actors outside the live frustum.
    pub(super) fn photo_actor(
        &self,
        guid: u64,
    ) -> Option<(u32, &wgpu::Buffer, &oh_anim::Skeleton)> {
        let (&id, actor) = self.actors.iter().find(|(_, actor)| actor.guid == guid)?;
        Some((id, actor.skin.vertices(), &actor.rig.skeleton))
    }

    pub(super) fn prepare(
        &mut self,
        source: Option<Source>,
        lot_id: u64,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        selected: Option<u64>,
    ) -> Result<Option<Focus>> {
        let Some(source) = source else {
            self.particle_anchors.clear();
            for &id in self.actors.keys() {
                lot.set_actor_visible(id, false);
            }
            return Ok(None);
        };
        let mut focus = None;
        let (inputs, mut stats) = read_frame(
            source,
            lot_id,
            lot.asset_vfs(),
            &|id, guid| self.actors.get(&id).is_some_and(|actor| actor.guid == guid),
            &|level| lot.has_detail_root(level),
        )?;
        // Resolve every changed pose before replacing any cached actor, ECS
        // palette or GPU buffer. A malformed later actor rejects the frame.
        let poses = inputs
            .iter()
            .map(|(&id, input)| self.draw_pose(lot, id, input))
            .collect::<Result<Vec<_>>>()?;
        self.tick = self
            .tick
            .checked_add(1)
            .context("Sim frame counter overflow")?;
        self.particle_anchors.clear();
        self.actors.retain(|id, actor| {
            let keep = inputs.get(id).is_some_and(|input| input.guid == actor.guid);
            if !keep {
                lot.remove_actor(*id);
            }
            keep
        });
        for ((id, input), pose) in inputs.into_iter().zip(poses) {
            let Some(DrawPose {
                level,
                placement,
                palette,
            }) = pose
            else {
                lot.set_actor_visible(id, false);
                stats.unplaced += 1;
                continue;
            };
            let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
            if let Some(model) = input.model {
                let (actor, mesh) =
                    pipelines.upload(input.guid, model, lot.asset_vfs(), gpu, preview)?;
                lot.set_actor_mesh(id, mesh);
                self.actors.insert(id, actor);
            }
            let actor = self
                .actors
                .get_mut(&id)
                .context("saved Sim model was not supplied")?;
            let ghosts::Look {
                opacity,
                ghost,
                shader_seconds,
            } = input.look;
            actor.shown = opacity >= TRANSPARENT;
            let shown = actor.shown;
            let signature = input.pose;
            if !signature.samples.is_empty()
                || !signature.rotations.is_empty()
                || !signature.translations.is_empty()
            {
                stats.posed += 1;
            }
            let (guid, world_level) = (input.guid, signature.level);
            let world_y = signature.world[3][1];
            if let Some(palette) = palette {
                actor.coverage.update(&palette);
                pipelines
                    .skinning
                    .dispatch(gpu.0, gpu.1, &actor.skin, &palette)?;
                lot.publish_character(CharacterFrame {
                    id,
                    level,
                    position: placement.w_axis.truncate().to_array(),
                    tick: self.tick,
                    palette: palette.iter().map(Mat4::to_cols_array).collect(),
                })?;
                actor.last = Some(signature);
            }
            let center = placement.transform_point3(actor.center).to_array();
            self.particle_anchors.insert(guid, (level, center));
            if selected == Some(guid) {
                focus = Some(Focus {
                    center: Vec3::from_array(center),
                    level,
                });
            }
            let light = lot
                .interior_object_light_at(level, center, None)
                .map(|light| [light.ambient, light.direct, light.direction])
                .or_else(|| {
                    lot.interior_light_at(level, center)
                        .map(|ambient| [ambient, [0.; 3], [0.; 3]])
                });
            let waterline = self
                .pool_surface
                .map(|get| get(guid))
                .filter(|height| height.is_finite())
                .map(|height| height - world_y + placement.w_axis.y);
            if actor.ghost != ghost {
                actor.ghost = ghost;
                let palette = self.ghosts.get(ghost[0], lot.asset_vfs(), gpu, preview);
                let mesh = lot.actor_mesh_mut(id).context("missing Sim GPU geometry")?;
                actor.dress(gpu.0, mesh, palette);
            }
            let mesh = lot.actor_mesh_mut(id).context("missing Sim GPU geometry")?;
            mesh.set_character_light(gpu.0, gpu.1, light, waterline)?;
            mesh.set_opacity(opacity, placement.w_axis.truncate().to_array());
            mesh.set_ghost_frame(GhostFrame {
                across: (placement.x_axis + placement.z_axis).truncate().to_array(),
                up: placement.y_axis.truncate().to_array(),
                game_seconds: shader_seconds,
                real_seconds: ghosts::real_seconds(),
            });
            lot.set_actor_pick_owner(id, guid, world_level);
            lot.set_actor_visible(id, shown);
        }
        self.current = stats;
        Ok(focus)
    }

    pub(super) fn nodes_pending(&self) -> bool {
        self.current.detail_pending
    }

    pub(super) fn report_completed(&mut self, lot: u64, drawn: usize) {
        self.current.drawn = drawn;
        if self.reported != Some(self.current) {
            self.reported = Some(self.current);
            let Stats {
                placed,
                building,
                failed,
                unplaced,
                posed,
                drawn,
                ..
            } = self.current;
            let _ = writeln!(io::stdout().lock(),
                "BOOT_STAGE\tSaved Sim frame (lot {lot:016X}, {placed} placed, {building} building, {failed} failed, {unplaced} unplaced, {posed} posed, {drawn} drawn)"
            );
        }
    }
}
