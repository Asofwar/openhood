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
    preview::{wgpu, PreviewRenderer, Skinning, SkinningPipeline},
};
use oh_scriptcore::sim_frame::{self as abi, SimActorV2, SimSampleV1, VisitSimFrameV2};
use oh_ui::lot_data::viewer::OpenLot;
use oh_vfs::Vfs;
use oh_world::lot::CharacterFrame;

mod materials;
mod model;
pub(super) mod portrait;
mod pose;

#[cfg(test)]
mod installed;

#[cfg(test)]
mod photo_test;

#[cfg(test)]
mod tests;

pub(super) fn load(library: &libloading::Library) -> Result<VisitSimFrameV2> {
    // SAFETY: This symbol's ABI is shared with ScriptCore. The binding keeps
    // the DLL loaded until the renderer's worker exits.
    Ok(*unsafe { library.get::<VisitSimFrameV2>(abi::SYMBOL_V2) }
        .context("find the live Sim frame visitor")?)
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
    model: Option<model::Model>,
}

struct Collector<'a> {
    vfs: &'a Vfs,
    has_root: &'a dyn Fn(i32) -> bool,
    active: &'a BTreeMap<u32, Actor>,
    inputs: BTreeMap<u32, Input>,
    stats: Stats,
    error: Option<anyhow::Error>,
}

extern "system" fn need_model(context: *mut c_void, guid: u64, handle: u32) -> i32 {
    // SAFETY: read_frame lends the collector for this synchronous visit only.
    let state = unsafe { &*context.cast::<Collector<'_>>() };
    i32::from(
        state
            .active
            .get(&handle)
            .map_or(true, |actor| actor.guid != guid),
    )
}

extern "system" fn accept(context: *mut c_void, actor: *const SimActorV2) {
    // SAFETY: read_frame lends this context exclusively to one callback at a time.
    let state = unsafe { &mut *context.cast::<Collector<'_>>() };
    if state.error.is_some() {
        return;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: ScriptCore keeps this actor and all its arrays alive during the callback.
        let actor = unsafe { actor.as_ref() }.context("null saved Sim frame")?;
        unsafe { state.push(actor) }.with_context(|| format!("saved Sim {:016X}", actor.guid))
    }));
    state.error = result
        .unwrap_or_else(|_| Err(anyhow::anyhow!("Sim frame callback panicked")))
        .err();
}

impl Collector<'_> {
    unsafe fn push(&mut self, actor: &SimActorV2) -> Result<()> {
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
                // SAFETY: Both slices and the optional model belong to this immutable actor.
                let mut samples = unsafe { model::slice(&actor.samples) }?.to_vec();
                samples.sort_by_key(|sample| sample.priority);
                let model = unsafe { actor.model.as_ref() }
                    .map(|data| unsafe { model::Model::copy(data, self.vfs) })
                    .transpose()?;
                ensure!(
                    model.is_some()
                        || self
                            .active
                            .get(&actor.handle)
                            .is_some_and(|actor_in_cache| actor_in_cache.guid == actor.guid),
                    "missing Sim model on initial upload"
                );
                let prev = self.inputs.insert(
                    actor.handle,
                    Input {
                        guid: actor.guid,
                        level: actor.level,
                        world: actor.world,
                        samples,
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
    source: VisitSimFrameV2,
    lot: u64,
    vfs: &Vfs,
    active: &BTreeMap<u32, Actor>,
    has_root: &dyn Fn(i32) -> bool,
) -> Result<(BTreeMap<u32, Input>, Stats)> {
    let mut collector = Collector {
        vfs,
        has_root,
        active,
        inputs: BTreeMap::new(),
        stats: Stats::default(),
        error: None,
    };
    let count = source(
        lot,
        Some(need_model),
        Some(accept),
        std::ptr::from_mut(&mut collector).cast(),
    );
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

struct Actor {
    guid: u64,
    outfit: Tgi,
    center: Vec3,
    rig: pose::Rig,
    skin: Skinning,
    last: Option<(i32, [[f32; 3]; 4], Vec<SimSampleV1>)>,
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
        source: Option<VisitSimFrameV2>,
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
        let (inputs, mut stats) =
            read_frame(source, lot_id, lot.asset_vfs(), &self.actors, &|level| {
                lot.has_detail_root(level)
            })?;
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
        for (id, input) in inputs {
            let Some(level) = lot.level_id(input.level) else {
                lot.set_actor_visible(id, false);
                stats.unplaced += 1;
                continue;
            };
            if self.pipelines.is_none() {
                self.pipelines = Some(Pipelines {
                    skinning: SkinningPipeline::new(gpu.0)?,
                    colors: Compositor::new(gpu.0, super::ASSET_BUDGET),
                });
            }
            let pipelines = self.pipelines.as_ref().context("missing Sim pipelines")?;
            if let Some(model) = input.model {
                let (materials, images) = model
                    .appearance
                    .upload(lot.asset_vfs(), gpu, preview, &pipelines.colors)
                    .with_context(|| format!("materials of Sim {:016X}", input.guid))?;
                let (mesh, skin) = pipelines.skinning.upload(
                    gpu.0,
                    preview,
                    &model.mesh,
                    (&materials, &images),
                    &model.influences,
                    model.rig.skeleton.joints().len() + 1,
                )?;
                lot.set_actor_mesh(id, mesh);
                self.actors.insert(
                    id,
                    Actor {
                        guid: input.guid,
                        outfit: model.appearance.character.outfit_key,
                        center: Vec3::from_array(model.mesh.center),
                        rig: model.rig,
                        skin,
                        last: None,
                    },
                );
            }
            let actor = self
                .actors
                .get_mut(&id)
                .context("saved Sim model was not supplied")?;
            let position = lot
                .particle_position(input.world[3], false)
                .context("invalid Sim position")?;
            if !input.samples.is_empty() {
                stats.posed += 1;
            }
            let signature = (input.level, input.world, input.samples);
            let axis = |i: usize| {
                lot.world_vector_to_lot(Vec3::from_array(input.world[i]))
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
                    .palette(lot.asset_vfs(), &signature.2, placement)
                    .with_context(|| format!("pose of Sim {:016X}", input.guid))?;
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
            self.particle_anchors.insert(input.guid, (level, center));
            if selected == Some(input.guid) {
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
            lot.set_actor_pick_owner(id, input.guid, input.level);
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
