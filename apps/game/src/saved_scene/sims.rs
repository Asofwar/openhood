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
    preview::{wgpu, GpuMesh, PreviewRenderer, Skinning, SkinningPipeline},
};
use oh_scriptcore::sim_frame::{
    self as abi, JointRotationV1, SimActorV2, SimActorV3, SimSampleV1, VisitSimFrameV2,
    VisitSimFrameV3,
};
use oh_ui::lot_data::viewer::OpenLot;
use oh_vfs::Vfs;
use oh_world::lot::CharacterFrame;

mod materials;
mod model;
pub(super) mod portrait;
mod pose;
pub(super) mod private;

#[cfg(test)]
mod installed;

#[cfg(test)]
mod photo_test;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(super) enum Source {
    V2(VisitSimFrameV2),
    V3(VisitSimFrameV3),
}

pub(super) fn load(library: &libloading::Library) -> Result<Source> {
    // SAFETY: Both symbols have versioned ABIs shared with ScriptCore.
    // The binding keeps the DLL loaded until the renderer's worker exits.
    unsafe {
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

fn read(vfs: &Vfs, key: Tgi) -> Result<Cow<'_, [u8]>> {
    let entry = vfs
        .get(&key)
        .with_context(|| format!("missing Sim resource {key}"))?;
    vfs.read(&entry)
        .with_context(|| format!("read Sim resource {key}"))
}

struct Input {
    guid: u64,
    level: i32,
    world: [[f32; 3]; 4],
    samples: Vec<SimSampleV1>,
    rotations: Vec<JointRotationV1>,
    model: Option<model::Model>,
}

struct Collector<'a> {
    vfs: &'a Vfs,
    has_root: &'a dyn Fn(i32) -> bool,
    active: &'a dyn Fn(u32, u64) -> bool,
    inputs: BTreeMap<u32, Input>,
    heads: Vec<(u32, abi::UiSimHeadV1)>,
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

fn receive(context: *mut c_void, actor: *const SimActorV2, head: Option<*const abi::UiSimHeadV1>) {
    receive_frame(context, actor, head, None);
}

extern "system" fn accept_live(context: *mut c_void, frame: *const SimActorV3) {
    // SAFETY: the V3 visitor lends its actor and both arrays for this callback.
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return accept(context, std::ptr::null());
    };
    receive_frame(context, &frame.base, None, Some(&frame.rotations));
}

fn receive_frame(
    context: *mut c_void,
    actor: *const SimActorV2,
    head: Option<*const abi::UiSimHeadV1>,
    rotations: Option<&abi::SimArrayV1<JointRotationV1>>,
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
            let head = unsafe { pointer.as_ref() }.context("null Sim head descriptor")?;
            if actor.status == abi::READY {
                ensure!(
                    head.window != 0
                        && !head.extent.contains(&0)
                        && head.size.iter().all(|n| n.is_finite() && *n > 0.),
                    "invalid private Sim viewport"
                );
                state.heads.push((actor.handle, *head));
            }
        }
        unsafe { state.push(actor, rotations) }.with_context(|| format!("Sim {:016X}", actor.guid))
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
    ) -> Result<()> {
        ensure!(actor.guid != 0 && actor.handle != 0, "invalid Sim identity");
        self.stats.placed += 1;
        self.stats.detail_pending |=
            abi::model_node(actor.status).blocks_lot() && (self.has_root)(actor.level);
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
                let model = unsafe { actor.model.as_ref() }
                    .map(|data| unsafe { model::Model::copy(data, self.vfs) })
                    .transpose()?;
                ensure!(
                    model.is_some() || (self.active)(actor.handle, actor.guid),
                    "missing Sim model on initial upload"
                );
                let prev = self.inputs.insert(
                    actor.handle,
                    Input {
                        guid: actor.guid,
                        level: actor.level,
                        world: actor.world,
                        samples,
                        rotations,
                        model,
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
    private: private::Cache,
    pub(super) particle_anchors: ParticleAnchors,
    pipelines: Option<Pipelines>,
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
        let (materials, images) = model
            .appearance
            .upload(vfs, gpu, preview, &self.colors)
            .with_context(|| format!("materials of Sim {guid:016X}"))?;
        let (mesh, skin) = self.skinning.upload(
            gpu.0,
            preview,
            &model.mesh,
            (&materials, &images),
            &model.influences,
            model.rig.skeleton.joints().len() + 1,
        )?;
        let actor = Actor {
            guid,
            outfit: model.appearance.character.outfit_key,
            center: Vec3::from_array(model.mesh.center),
            rig: model.rig,
            skin,
            last: None,
        };
        Ok((actor, mesh))
    }
}

struct Actor {
    guid: u64,
    outfit: Tgi,
    center: Vec3,
    rig: pose::Rig,
    skin: Skinning,
    last: Option<PoseSignature>,
}

#[derive(Debug, PartialEq)]
struct PoseSignature {
    level: i32,
    world: [[f32; 3]; 4],
    samples: Vec<SimSampleV1>,
    rotations: Vec<JointRotationV1>,
}

impl Input {
    fn into_signature(self) -> PoseSignature {
        PoseSignature {
            level: self.level,
            world: self.world,
            samples: self.samples,
            rotations: self.rotations,
        }
    }
}

type Gpu<'a> = (&'a wgpu::Device, &'a wgpu::Queue);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Focus {
    pub(super) center: Vec3,
    pub(super) level: u32,
}

impl Scene {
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
        self.particle_anchors.clear();
        let Some(source) = source else {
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
        self.tick = self
            .tick
            .checked_add(1)
            .context("Sim frame counter overflow")?;
        self.actors.retain(|id, actor| {
            let keep = inputs.get(id).is_some_and(|input| input.guid == actor.guid);
            if !keep {
                lot.remove_actor(*id);
            }
            keep
        });
        for (id, mut input) in inputs {
            let Some(level) = lot.level_id(input.level) else {
                lot.set_actor_visible(id, false);
                stats.unplaced += 1;
                continue;
            };
            let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
            if let Some(model) = input.model.take() {
                let (actor, mesh) =
                    pipelines.upload(input.guid, model, lot.asset_vfs(), gpu, preview)?;
                lot.set_actor_mesh(id, mesh);
                self.actors.insert(id, actor);
            }
            let actor = self
                .actors
                .get_mut(&id)
                .context("saved Sim model was not supplied")?;
            let position = lot
                .particle_position(input.world[3], false)
                .context("invalid Sim position")?;
            if !input.samples.is_empty() || !input.rotations.is_empty() {
                stats.posed += 1;
            }
            let (guid, world_level) = (input.guid, input.level);
            let signature = input.into_signature();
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
            if actor.last.as_ref() != Some(&signature) {
                let palette = actor
                    .rig
                    .palette(
                        lot.asset_vfs(),
                        &signature.samples,
                        &signature.rotations,
                        placement,
                    )
                    .with_context(|| format!("pose of Sim {guid:016X}"))?;
                pipelines
                    .skinning
                    .dispatch(gpu.0, gpu.1, &actor.skin, &palette)?;
                lot.publish_character(CharacterFrame {
                    id,
                    level,
                    position,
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
            lot.actor_mesh_mut(id)
                .context("missing Sim GPU geometry")?
                .set_room_light(gpu.0, gpu.1, light)?;
            lot.set_actor_pick_owner(id, guid, world_level);
            lot.set_actor_visible(id, true);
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
