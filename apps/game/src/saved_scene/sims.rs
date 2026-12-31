//! Live saved characters on a detailed lot. The native side owns model
//! readiness and controller state. GPU resources live only as long as this lot.
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ffi::c_void,
    io::{self, Write},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use anyhow::{ensure, Context, Result};
use glam::{Mat4, Quat, Vec3};
use oh_dbpf::Tgi;
use oh_render::{
    character_material::Compositor,
    preview::{wgpu, GhostFrame, GpuMesh, PreviewRenderer, Skinning, SkinningPipeline},
};
use oh_scriptcore::sim_frame::{
    self as abi, JointRotationV1, JointTranslationV1, SimActorV2, SimActorV3, SimActorV4,
    SimActorV5, SimActorV6, SimActorV7, SimIkTargetV1, SimSampleV1, VisitSimFrameV2,
    VisitSimFrameV3, VisitSimFrameV4, VisitSimFrameV5, VisitSimFrameV6, VisitSimFrameV7,
};
use oh_ui::lot_data::viewer::OpenLot;
use oh_vfs::Vfs;
use oh_world::{lot::CharacterFrame, native_objects::appearance::TRANSPARENT};

mod crowd;
mod dresser;
mod ghosts;
mod materials;
mod model;
mod mosaic;
mod occults;
pub(super) mod portrait;
mod pose;
pub(super) mod private;
pub(super) mod tcc;

#[cfg(test)]
mod crowd_test;
#[cfg(test)]
mod ik_test;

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
    V7(VisitSimFrameV7),
}

pub(super) fn load(library: &libloading::Library) -> Result<Source> {
    // SAFETY: Each symbol has its own versioned ABI shared with ScriptCore.
    // The binding keeps the DLL loaded until the renderer's worker exits.
    unsafe {
        if let Ok(visitor) = library.get::<VisitSimFrameV7>(abi::SYMBOL_V7) {
            return Ok(Source::V7(*visitor));
        }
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

/// A resource that no package has. The packages stay the same while the game
/// runs, so another attempt cannot find it either.
#[derive(Debug)]
struct Absent(Tgi);

impl std::fmt::Display for Absent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "missing Sim resource {}", self.0)
    }
}

impl std::error::Error for Absent {}

fn is_absent(error: &anyhow::Error) -> bool {
    error.is::<Absent>()
}

/// A sample names the key the script asked for; the resource may lie under
/// its paired key, as it does for the original's loader.
fn read(vfs: &Vfs, key: Tgi) -> Result<Cow<'_, [u8]>> {
    let entry = vfs.find(&key).ok_or(Absent(key))?;
    vfs.read(&entry)
        .with_context(|| format!("read Sim resource {key}"))
}

struct Input {
    guid: u64,
    pose: PoseSignature,
    /// The model, if the frame asked for it, or why it is unusable.
    model: Option<Result<portrait::Packed>>,
    look: ghosts::Look,
}

impl Input {
    /// Whether the numbers of this Sim can be drawn.
    fn check(&self) -> Result<()> {
        ensure!(self.look.opacity.is_finite(), "invalid Sim opacity");
        ensure!(self.look.shader_seconds.is_finite(), "invalid Sim clock");
        ensure!(
            self.pose.world.iter().flatten().all(|x| x.is_finite()),
            "invalid Sim transform"
        );
        Ok(())
    }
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
    waits: &'a dyn Fn(i32, [f32; 3]) -> bool,
    active: &'a dyn Fn(u32, u64) -> bool,
    inputs: BTreeMap<u32, Input>,
    heads: Vec<(u32, abi::UiSimSceneV2)>,
    stats: Stats,
    error: Option<anyhow::Error>,
}

pub(super) extern "system" fn need_model(context: *mut c_void, guid: u64, handle: u32) -> i32 {
    // SAFETY: read_frame lends the collector for this synchronous visit only.
    let state = unsafe { &*context.cast::<Collector<'_>>() };
    i32::from(!(state.active)(handle, guid))
}

pub(super) extern "system" fn accept(context: *mut c_void, actor: *const SimActorV2) {
    receive(context, actor, None);
}

fn receive(context: *mut c_void, actor: *const SimActorV2, head: Option<*const abi::UiSimSceneV2>) {
    receive_frame(
        context,
        actor,
        head,
        None,
        None,
        None,
        ghosts::Look::living(1.),
    );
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
        None,
        ghosts::Look::living(1.),
    );
}

extern "system" fn accept_complete(context: *mut c_void, frame: *const SimActorV4) {
    // SAFETY: V4 lends the V3 prefix and both pose streams until we return.
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return accept(context, std::ptr::null());
    };
    receive_complete(context, frame, None, ghosts::Look::living(1.));
}

extern "system" fn accept_faded(context: *mut c_void, frame: *const SimActorV5) {
    // SAFETY: V5 lends the V4 prefix and the opacity until we return.
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return accept(context, std::ptr::null());
    };
    receive_complete(
        context,
        &frame.base,
        None,
        ghosts::Look::living(frame.opacity),
    );
}

extern "system" fn accept_ghostly(context: *mut c_void, frame: *const SimActorV6) {
    // SAFETY: V6 lends the V5 prefix and the ghost look until we return.
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return accept(context, std::ptr::null());
    };
    receive_looks(context, frame, None, 0);
}

extern "system" fn accept_reaching(context: *mut c_void, frame: *const SimActorV7) {
    // SAFETY: V7 lends the V6 prefix, the IK targets and the occult looks
    // until we return.
    let Some(frame) = (unsafe { frame.as_ref() }) else {
        return accept(context, std::ptr::null());
    };
    receive_looks(context, &frame.base, Some(&frame.ik_targets), frame.occult);
}

fn receive_looks(
    context: *mut c_void,
    frame: &SimActorV6,
    ik_targets: Option<&abi::SimArrayV1<SimIkTargetV1>>,
    occult: u32,
) {
    let look = ghosts::Look {
        opacity: frame.base.opacity,
        ghost: frame.ghost,
        shader_seconds: frame.shader_seconds,
        occult,
    };
    receive_complete(context, &frame.base.base, ik_targets, look);
}

fn receive_complete(
    context: *mut c_void,
    frame: &SimActorV4,
    ik_targets: Option<&abi::SimArrayV1<SimIkTargetV1>>,
    look: ghosts::Look,
) {
    receive_frame(
        context,
        &frame.base.base,
        None,
        Some(&frame.base.rotations),
        Some(&frame.translations),
        ik_targets,
        look,
    );
}

fn receive_frame(
    context: *mut c_void,
    actor: *const SimActorV2,
    head: Option<*const abi::UiSimSceneV2>,
    rotations: Option<&abi::SimArrayV1<JointRotationV1>>,
    translations: Option<&abi::SimArrayV1<JointTranslationV1>>,
    ik_targets: Option<&abi::SimArrayV1<SimIkTargetV1>>,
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
        unsafe { state.push(actor, rotations, translations, ik_targets, look) }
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
        ik_targets: Option<&abi::SimArrayV1<SimIkTargetV1>>,
        look: ghosts::Look,
    ) -> Result<()> {
        ensure!(actor.guid != 0 && actor.handle != 0, "invalid Sim identity");
        self.stats.placed += 1;
        // Nobody waits for the model of a Sim that is not drawn.
        self.stats.detail_pending |= look.opacity >= TRANSPARENT
            && abi::model_node(actor.status).blocks_lot()
            && (self.waits)(actor.level, actor.world[3]);
        match actor.status {
            abi::BUILDING => self.stats.building += 1,
            abi::FAILED => self.stats.failed += 1,
            abi::UNPLACED => self.stats.unplaced += 1,
            abi::READY => {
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
                let ik_targets = match ik_targets {
                    Some(values) => unsafe { model::slice(values) }?.to_vec(),
                    None => Vec::new(),
                };
                let model = unsafe { actor.model.as_ref() }
                    .map(|data| unsafe { portrait::Packed::capture(data) });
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
                            ik_targets,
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

/// Whether the lot is not complete before a Sim at this place has its model.
/// It never waits for those on the street.
fn waits_for(lot: &OpenLot, level: i32, place: [f32; 3]) -> bool {
    lot.has_detail_root(level) && lot.particle_position(place, true).is_some()
}

fn read_frame(
    source: Source,
    lot: u64,
    active: &dyn Fn(u32, u64) -> bool,
    waits: &dyn Fn(i32, [f32; 3]) -> bool,
) -> Result<(BTreeMap<u32, Input>, Stats)> {
    collect(active, waits, |context| source.visit(lot, context))
}

impl Source {
    fn visit(self, lot: u64, context: *mut c_void) -> i32 {
        match self {
            Source::V2(visit) => visit(lot, Some(need_model), Some(accept), context),
            Source::V3(visit) => visit(lot, Some(need_model), Some(accept_live), context),
            Source::V4(visit) => visit(lot, Some(need_model), Some(accept_complete), context),
            Source::V5(visit) => visit(lot, Some(need_model), Some(accept_faded), context),
            Source::V6(visit) => visit(lot, Some(need_model), Some(accept_ghostly), context),
            Source::V7(visit) => visit(lot, Some(need_model), Some(accept_reaching), context),
        }
    }
}

/// Reads one model from a visitor. This deforms the model, which takes most of
/// a second, so it belongs on a worker. Nothing is returned if the visitor no
/// longer names this model or nobody needs it any more.
fn fetch(
    (handle, guid): (u32, u64),
    stop: &AtomicBool,
    visit: impl FnOnce(*mut c_void) -> i32,
) -> Result<Option<portrait::Packed>> {
    let asked = Cell::new(false);
    let held = |id, owner| {
        let wanted = (id, owner) == (handle, guid) && !stop.load(Ordering::Relaxed);
        asked.set(asked.get() || wanted);
        !wanted
    };
    let (mut inputs, _) = collect(&held, &|_, _| false, visit)?;
    if !asked.get() {
        return Ok(None);
    }
    let model = inputs.remove(&handle).and_then(|input| input.model);
    model.context("its model was not supplied")?.map(Some)
}

/// Runs a visitor whose callbacks are those of this module.
fn collect(
    active: &dyn Fn(u32, u64) -> bool,
    waits: &dyn Fn(i32, [f32; 3]) -> bool,
    visit: impl FnOnce(*mut c_void) -> i32,
) -> Result<(BTreeMap<u32, Input>, Stats)> {
    let mut collector = Collector {
        waits,
        active,
        inputs: BTreeMap::new(),
        heads: Vec::new(),
        stats: Stats::default(),
        error: None,
    };
    let count = visit(std::ptr::from_mut(&mut collector).cast());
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
    /// The Sims in the HUD. Their models come before those of all others.
    pub(super) urgent: Vec<u64>,
    /// The Sims that a photo waits for. Their models come before all others.
    pub(super) photographed: Vec<u64>,
    /// The Sims of the last frame whose first model is on its way.
    awaited: Vec<u64>,
    private: private::Cache,
    pub(super) particle_anchors: ParticleAnchors,
    pipelines: Option<Pipelines>,
    ghosts: ghosts::Palettes,
    crowd: crowd::Crowd,
    /// A test that looks at the frames before a new look is ready.
    #[cfg(test)]
    impatient: bool,
    current: Stats,
    reported: Option<Stats>,
    tick: u64,
}

struct Pipelines {
    skinning: SkinningPipeline,
    colors: Arc<Compositor>,
}

impl Pipelines {
    fn get<'a>(slot: &'a mut Option<Self>, device: &wgpu::Device) -> Result<&'a Self> {
        if slot.is_none() {
            *slot = Some(Self {
                skinning: SkinningPipeline::new(device)?,
                colors: Arc::new(Compositor::new(device, super::ASSET_BUDGET)),
            });
        }
        slot.as_ref().context("missing Sim pipelines")
    }

    fn sharing(device: &wgpu::Device, colors: &Arc<Compositor>) -> Result<Self> {
        Ok(Self {
            skinning: SkinningPipeline::new(device)?,
            colors: Arc::clone(colors),
        })
    }

    #[cfg(test)]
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
        let colors = match tcc::lookup(model.appearance.outfit(), extent) {
            Some(colors) => Ok(colors),
            None => model.appearance.compose(vfs, gpu, &self.colors),
        }
        .with_context(|| format!("materials of Sim {guid:016X}"))?;
        let (actor, mesh, _) = self.bind(guid, model, &colors, gpu, preview)?;
        Ok((actor, mesh))
    }

    /// Uploads a model in colors that are composed already and returns what
    /// they were composed from.
    fn bind(
        &self,
        guid: u64,
        model: model::Model,
        colors: &materials::Colors,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<(Actor, GpuMesh, materials::Appearance)> {
        let (materials, images) = colors.bind(gpu, preview)?;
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
            occult: 0,
            skin,
            last: None,
            shown: false,
        };
        Ok((actor, mesh, model.appearance))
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
    /// The occult looks the mesh has now.
    occult: u32,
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
    ik_targets: Vec<SimIkTargetV1>,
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
    /// The Sims of one lot, whose colors share the budget of the renderer.
    pub(super) fn sharing(device: &wgpu::Device, colors: &Arc<Compositor>) -> Result<Self> {
        Ok(Self {
            pipelines: Some(Pipelines::sharing(device, colors)?),
            ..Default::default()
        })
    }

    /// The palette is missing if the model has it already, or is `away`.
    fn draw_pose(
        lot: &OpenLot,
        actor: &mut Actor,
        input: &Input,
        away: bool,
    ) -> Result<Option<DrawPose>> {
        input.check()?;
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
        let palette = (!away && actor.last.as_ref() != Some(signature))
            .then(|| {
                actor.rig.palette(
                    lot.asset_vfs(),
                    &signature.samples,
                    &signature.rotations,
                    &signature.translations,
                    &signature.ik_targets,
                    placement,
                )
            })
            .transpose()
            .context("pose the Sim")?;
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

    /// Whether the lot of this scene is preparing the model with this handle.
    /// Only its own frames take the result.
    pub(super) fn prepares(&self, handle: u32, guid: u64) -> bool {
        self.crowd.works_on(handle, guid)
    }

    /// Whether the first model of one of these Sims is on its way.
    pub(super) fn awaits(&self, guids: &[u64]) -> bool {
        guids.iter().any(|guid| self.awaited.contains(guid))
    }

    /// The current deformation, including actors outside the live frustum.
    pub(super) fn photo_actor(
        &self,
        guid: u64,
    ) -> Option<(u32, &wgpu::Buffer, &oh_anim::Skeleton)> {
        let (&id, actor) = self.actors.iter().find(|(_, actor)| actor.guid == guid)?;
        Some((id, actor.skin.vertices(), &actor.rig.skeleton))
    }

    /// Notes which Sims the camera of this frame sees and how far they are.
    /// Those too far away on the street are not drawn.
    pub(super) fn see(&mut self, camera: &oh_render::preview::CameraView, lot: &mut OpenLot) {
        self.crowd.see(camera, lot);
    }

    /// Lets the Sims of a lot that is not shown give way when memory is short.
    pub(super) fn rest(&mut self, lot: &mut OpenLot, gpu: Gpu<'_>, preview: &PreviewRenderer) {
        if let Some(pipelines) = &self.pipelines {
            self.crowd
                .rest(&self.actors, lot, gpu, preview, &pipelines.colors);
        }
    }

    /// Reads the Sims of a frame and draws each as well as it can be. Only a
    /// broken protocol is an error: one unusable Sim costs that Sim alone.
    pub(super) fn prepare(
        &mut self,
        source: Option<Source>,
        lot_id: u64,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        selected: Option<u64>,
    ) -> Result<Option<Focus>> {
        let focus = self.prepare_ready(source, lot_id, lot, gpu, preview, selected)?;
        // A frame does not wait for new looks, but a test that draws one does.
        #[cfg(test)]
        let focus = {
            let mut focus = focus;
            let start = std::time::Instant::now();
            while self.crowd.waiting && !self.impatient {
                ensure!(start.elapsed().as_secs() < 120, "a Sim gets no look");
                std::thread::sleep(std::time::Duration::from_millis(1));
                gpu.0.poll(wgpu::PollType::Poll)?;
                focus = self.prepare_ready(source, lot_id, lot, gpu, preview, selected)?;
            }
            focus
        };
        Ok(focus)
    }

    fn prepare_ready(
        &mut self,
        source: Option<Source>,
        lot_id: u64,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        selected: Option<u64>,
    ) -> Result<Option<Focus>> {
        self.awaited.clear();
        let Some(source) = source else {
            self.particle_anchors.clear();
            for &id in self.actors.keys() {
                lot.set_actor_visible(id, false);
            }
            return Ok(None);
        };
        // The frame takes no model itself, as the native side would deform it
        // meanwhile. It notes which ones are absent, the nearest first.
        let absent = RefCell::new(Vec::new());
        let (mut inputs, mut stats) = read_frame(
            source,
            lot_id,
            &|id, guid| {
                let worn = self.actors.get(&id).is_some_and(|actor| actor.guid == guid);
                if !worn && self.crowd.lacks(id, guid) {
                    absent.borrow_mut().push((id, guid));
                }
                true
            },
            &|level, place| waits_for(lot, level, place),
        )?;
        self.tick = self
            .tick
            .checked_add(1)
            .context("Sim frame counter overflow")?;
        self.particle_anchors.clear();
        let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
        if self.crowd.has_room(&pipelines.colors) {
            let rank = |guid| match guid {
                _ if self.photographed.contains(&guid) => 0,
                _ if self.urgent.contains(&guid) || selected == Some(guid) => 1,
                _ => 2,
            };
            let next = absent.into_inner().into_iter();
            // The first of the most urgent ones.
            if let Some(id) = next.min_by_key(|&(_, guid)| rank(guid)) {
                let read = move |stop: &AtomicBool| {
                    fetch(id, stop, |context| source.visit(lot_id, context))
                };
                self.crowd
                    .fetch(id, Box::new(read), lot, gpu, &pipelines.colors);
            }
        }
        // Work for an old look goes on while the Sim wears it.
        let named = |id: u32, guid: u64| inputs.get(&id).is_some_and(|i| i.guid == guid);
        loop {
            let actors = &self.actors;
            let worn = |id, guid| actors.get(&id).is_some_and(|a| a.guid == guid);
            let Some((id, done)) = self
                .crowd
                .take(|id, guid| named(id, guid) || worn(id, guid))
            else {
                break;
            };
            let dressed = match done {
                Ok(dresser::Done::Fetched(packed)) => {
                    if let Some(packed) = packed {
                        self.crowd.start(id, packed, lot, gpu, &pipelines.colors);
                    }
                    continue;
                }
                Ok(dresser::Done::Dressed(dressed)) => Self::dress(
                    (&mut self.actors, &mut self.crowd),
                    id,
                    *dressed,
                    pipelines,
                    lot,
                    gpu,
                    preview,
                ),
                Err(error) => Err(error),
            };
            if let Err(error) = dressed {
                self.crowd.fail(id, &error);
            }
            // The upload of one look is enough for one frame.
            break;
        }
        // Until a new look is ready, the Sim keeps the one it had.
        let worn: BTreeMap<u32, u32> = inputs
            .iter()
            .filter_map(|(&id, input)| {
                let mut same = self.actors.iter().filter(|(_, a)| a.guid == input.guid);
                let own = self.actors.get(&id).filter(|a| a.guid == input.guid);
                let model = own.map(|_| id).or_else(|| same.next().map(|(&id, _)| id))?;
                Some((model, id))
            })
            .collect();
        self.actors.retain(|id, _| {
            let keep = worn.contains_key(id);
            if !keep {
                lot.remove_actor(*id);
            }
            keep
        });
        self.crowd.retain(|id| worn.contains_key(&id), named);
        self.crowd.waiting = false;
        let dressed: std::collections::BTreeSet<u32> = worn.values().copied().collect();
        for (&id, input) in &inputs {
            let failed = self.crowd.failed(id);
            if !dressed.contains(&id) && (!failed || self.crowd.works_on(id, input.guid)) {
                self.awaited.push(input.guid);
            }
            if !worn.contains_key(&id) && !failed {
                self.crowd.waiting = true;
                // Nobody waits for the model of a Sim that is not drawn, and
                // an old look will do for now.
                stats.detail_pending |= !dressed.contains(&id)
                    && input.look.opacity >= TRANSPARENT
                    && waits_for(lot, input.pose.level, input.pose.world[3]);
            }
        }
        let mut focus = None;
        for (id, input) in worn {
            let Some(input) = inputs.remove(&input) else {
                continue;
            };
            let guid = input.guid;
            match self.place(id, input, lot, gpu, preview, &mut stats) {
                Ok(Some(place)) if selected == Some(guid) => focus = Some(place),
                Ok(_) => {}
                Err(error) => {
                    self.crowd.misplace(id, guid, &error);
                    if self
                        .actors
                        .get(&id)
                        .map_or(true, |actor| actor.last.is_none())
                    {
                        lot.set_actor_visible(id, false);
                    }
                }
            }
        }
        if let Some(pipelines) = &self.pipelines {
            self.crowd
                .balance(&self.actors, selected, lot, gpu, preview, &pipelines.colors);
        }
        self.current = stats;
        Ok(focus)
    }

    /// Puts a finished look on its Sim, in place of the old one.
    fn dress(
        (actors, crowd): (&mut BTreeMap<u32, Actor>, &mut crowd::Crowd),
        (id, guid): (u32, u64),
        dressed: dresser::Dressed,
        pipelines: &Pipelines,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<()> {
        let dresser::Dressed {
            model,
            colors,
            shared,
            flaw,
        } = dressed;
        let appearance = match model {
            None => {
                crowd::repaint(lot, id, &colors, gpu, preview)?;
                crowd.appearance(id).context("missing Sim look")?
            }
            Some(model) => {
                let old = actors.iter().find(|(_, actor)| actor.guid == guid);
                let old = old.map(|(&id, _)| id);
                if let (Some(error), Some(_)) = (&flaw, old) {
                    // The whole old look is better than a new one with holes.
                    crowd.fail((id, guid), error);
                    return Ok(());
                }
                let (actor, mesh, appearance) =
                    pipelines.bind(guid, model, &colors, gpu, preview)?;
                if let Some(old) = old {
                    actors.remove(&old);
                    lot.remove_actor(old);
                }
                lot.set_actor_mesh(id, mesh);
                actors.insert(id, actor);
                Arc::new(appearance)
            }
        };
        crowd.wear((id, guid), appearance, colors, shared, flaw.as_ref());
        Ok(())
    }

    /// Poses, places and lights one Sim. `id` names the model it wears.
    fn place(
        &mut self,
        id: u32,
        input: Input,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
        stats: &mut Stats,
    ) -> Result<Option<Focus>> {
        let actor = self.actors.get_mut(&id).context("missing Sim model")?;
        let away = self.crowd.is_away(id);
        let Some(DrawPose {
            level,
            placement,
            palette,
        }) = Self::draw_pose(lot, actor, &input, away)?
        else {
            lot.set_actor_visible(id, false);
            stats.unplaced += 1;
            return Ok(None);
        };
        let ghosts::Look {
            opacity,
            ghost,
            shader_seconds,
            occult,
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
            self.pipelines
                .as_ref()
                .context("missing Sim pipelines")?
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
        let center = placement.transform_point3(actor.center);
        self.particle_anchors
            .insert(guid, (level, center.to_array()));
        self.crowd.place(id, center, shown);
        if away {
            // Its old pose is in an old place.
            lot.set_actor_visible(id, false);
            return Ok(Some(Focus { center, level }));
        }
        let light = lot
            .interior_object_light_at(level, center.to_array(), None)
            .map(|light| [light.ambient, light.direct, light.direction])
            .or_else(|| {
                lot.interior_light_at(level, center.to_array())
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
        if actor.occult != occult {
            actor.occult = occult;
            let parts = occults::parts(occult, &actor.shaders);
            let mesh = lot.actor_mesh_mut(id).context("missing Sim GPU geometry")?;
            mesh.set_occult(&parts, Some(&actor.skin));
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
        Ok(Some(Focus { center, level }))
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
