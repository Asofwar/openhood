use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
};

use anyhow::{bail, ensure, Context, Result};
use oh_assets::swarm::{load_particle_effect, LoadedParticleEffect};
use oh_world::{
    native_objects::NativeObjects,
    particles::{ParticlePose, ParticleRandom},
};
pub(super) mod attachment;
mod beam;
mod decal;
mod emitter;
pub(super) mod graph;
#[cfg(test)]
mod installed_slots;
mod meta;
mod model;
pub(crate) mod parameters;
mod ribbon;
mod sequence;
mod surface;
pub(crate) mod target;
pub(crate) mod textures;
mod trace;

use oh_world::native_objects::{
    appearance::Appearance,
    effect::{Effect, EffectCommand},
};

use super::{stage_catalog_object_in, CatalogModel, READERS};

static PARTICLE_RANDOM: LazyLock<Mutex<ParticleRandom>> = LazyLock::new(|| {
    Mutex::new(ParticleRandom::new(
        crate::random::configured_seed().unwrap_or(0),
    ))
});

pub(crate) fn create(name: Option<String>) -> u64 {
    let Some(name) = name else { return 0 };
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    readers
        .active
        .as_mut()
        .and_then(|reader| create_in(reader, name))
        .unwrap_or(0)
}

/// An effect object at the origin, not started.
pub(super) fn create_in(reader: &mut super::Reader, name: String) -> Option<u64> {
    let effect = Effect::new(name);
    let model = CatalogModel {
        visual: None,
        slots: None,
        footprint: None,
        has_transform: true,
        appearance: Appearance::from_catalog(false, true),
        steering: None,
        lighting: None,
    };
    let key = effect.object_key();
    let object = stage_catalog_object_in(reader, key, model, Default::default()).ok()?;
    if !reader.world.insert_effect(object.guid, effect) {
        return None;
    }
    reader.dynamic.get_mut(&object.guid)?.published = true;
    Some(object.guid)
}

pub(crate) fn has_started(guid: u64) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    mark_unrestored(reader, guid, "Swarm_HasEffectStarted");
    reader.world.effect(guid).is_some_and(Effect::started) as i8
}

fn mark_unrestored(reader: &mut super::Reader, guid: u64, entry: &'static str) {
    if reader.world.unresolved_saved_effect(guid)
        && super::INITIALIZING_READER.load(std::sync::atomic::Ordering::Acquire) == reader.handle
    {
        *reader.unimplemented.entry(entry).or_default() += 1;
    }
}

pub(crate) fn set_frame(guid: u64, position: [f32; 3], forward: [f32; 3], up: [f32; 3]) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader.world.handle_for_guid(guid).is_some()
        && !reader.world.set_effect_frame(guid, position, forward, up)
        && super::INITIALIZING_READER.load(std::sync::atomic::Ordering::Acquire) == reader.handle
    {
        *reader
            .unimplemented
            .entry("Swarm_SetPosAndOrient")
            .or_default() += 1;
    }
}

pub(crate) fn set_color_scale(guid: u64, scale: [f32; 3]) -> i8 {
    parameters::color_scale(guid, scale)
}

pub(crate) fn set_pick_overrider(guid: u64, target: u64) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if reader
        .world
        .set_effect_pick_overrider(guid, target)
        .is_some()
    {
        return 1;
    }
    mark_unrestored(reader, guid, "Swarm_SetPickOverriderId");
    0
}

/// Resolve a single hop against the current scene before locking the window.
pub(crate) fn pick_override(guid: u64) -> Option<(u64, bool)> {
    let readers = READERS.lock().ok()?;
    let world = &readers.active.as_ref()?.world;
    let target = world.effect(guid)?.pick_overrider;
    if target == 0 {
        return None;
    }
    let object = world.get(world.handle_for_guid(target)?)?;
    Some((target, object.spatial.sim))
}

pub(crate) fn set_auto_destroy(guid: u64, enabled: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(effect) = reader.world.set_effect_auto_destroy(guid, enabled) else {
        mark_unrestored(reader, guid, "Swarm_SetAutoDestroy");
        return;
    };
    if let Some(block) = reader.particle_scene.parameters.get_mut(&guid) {
        block.stop_on_hide = enabled;
    }
    if let Some(instance) = reader.particle_scene.instances.get_mut(&guid) {
        instance.sync_auto_destroy(effect, &mut reader.sounds);
    }
    reader
        .particle_scene
        .leave_out_ownerless(guid, effect, &mut reader.sounds);
}

pub(crate) fn set_never_hide(guid: u64, enabled: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(effect) = reader.world.set_effect_never_hide(guid, enabled) else {
        mark_unrestored(reader, guid, "Swarm_SetNeverHide");
        return;
    };
    if let Some(instance) = reader.particle_scene.instances.get_mut(&guid) {
        instance.apply_visibility(effect, &mut reader.sounds);
    }
}

pub(crate) fn transition(guid: u64, command: EffectCommand) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    transition_in(reader, guid, command)
}

pub(super) fn transition_in(
    reader: &mut super::Reader,
    guid: u64,
    mut command: EffectCommand,
) -> i8 {
    // A hidden visual has nothing to fade: any stop is a hard one.
    if let EffectCommand::Stop { transition } = &mut command {
        if reader.world.effect(guid).is_some_and(|e| e.hidden) {
            *transition = 1;
        }
    }
    match reader.world.effect_transition(guid, command) {
        None => {
            mark_unrestored(
                reader,
                guid,
                match command {
                    EffectCommand::Start { .. } => "Swarm_StartVisualEffect",
                    EffectCommand::Stop { .. } => "Swarm_StopVisualEffect",
                },
            );
            0
        }
        Some(false) => 1,
        Some(true) => {
            let entry = match command {
                EffectCommand::Start { .. } => "Swarm_StartVisualEffect",
                EffectCommand::Stop { .. } => "Swarm_StopVisualEffect",
            };
            let pending = match command {
                EffectCommand::Start { .. } => attachment::starting(reader, guid),
                EffectCommand::Stop { .. } => None,
            };
            let Some(effect) = reader.world.effect(guid) else {
                return 0;
            };
            let name = &effect.name;
            let pose = reader
                .world
                .world_pose(guid)
                .map(|p| p.transform_affine(graph::IDENTITY));
            let result = reader
                .particle_scene
                .apply(guid, name, command, &mut reader.sounds, pose);
            if result.is_ok() && matches!(command, EffectCommand::Start { .. }) {
                if let Some(instance) = reader.particle_scene.instances.get_mut(&guid) {
                    if pending.is_some() {
                        instance.attachment = pending;
                    }
                    let stop_on_hide = effect.auto_destroy
                        || reader
                            .particle_scene
                            .parameters
                            .get(&guid)
                            .is_some_and(|p| p.stop_on_hide);
                    instance.sync_hide_latch(effect, stop_on_hide, &mut reader.sounds);
                }
                reader
                    .particle_scene
                    .leave_out_ownerless(guid, effect, &mut reader.sounds);
            }
            if let Err(error) = result {
                let scene = &mut reader.particle_scene;
                if matches!(command, EffectCommand::Start { .. }) {
                    scene.failed_starts.insert(guid, format!("{error:#}"));
                }
                // Managed code sees only the started bit, which the Effect
                // component keeps. A finished callback, however, would never
                // arrive, so a waiting task must stop the session.
                let waits = matches!(command, EffectCommand::Start { notify: true, .. });
                if waits
                    && super::INITIALIZING_READER.load(std::sync::atomic::Ordering::Acquire)
                        == reader.handle
                {
                    eprintln!("{entry}({guid:#018X}, {name}): {error:#}");
                    *reader.unimplemented.entry(entry).or_default() += 1;
                } else {
                    scene.report_failure(entry, guid, name, format!("{error:#}"));
                }
            }
            1
        }
    }
}

/// How long an awaited visual may stand still for want of a pose or a
/// resource. The installed effects that scripts wait for last up to 6 s.
const STALL_SECONDS: f32 = 10.;

/// A script waits for the end of these visuals, and it cannot come. Refuse
/// their start, as for a visual that could not be built.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(super) fn refuse_stalled(reader: &mut super::Reader) {
    const ENTRY: &str = "Swarm_StartVisualEffect";
    let stalled = std::mem::take(&mut reader.particle_scene.stalled);
    if super::INITIALIZING_READER.load(std::sync::atomic::Ordering::Acquire) != reader.handle {
        return;
    }
    for (guid, reason) in stalled {
        let name = reader.world.effect(guid).map_or("", |e| &e.name);
        eprintln!("{ENTRY}({guid:#018X}, {name}): a script waits for its end, but {reason}");
        *reader.unimplemented.entry(ENTRY).or_default() += 1;
    }
}

struct Instance {
    runtime: graph::Graph,
    attachment: Option<Box<attachment::Binding>>,
    frame_error: Option<String>,
    stop_on_hide: Option<u32>,
    detached: Option<ParticlePose>,
    /// Whether the last start asked to be told of the end.
    notify: bool,
    /// How long an awaited visual has failed to advance without a break.
    stalled: f32,
}

impl Instance {
    fn sync_auto_destroy(&mut self, effect: &Effect, mixer: &mut oh_audio::ObjectSounds) {
        self.sync_hide_latch(effect, effect.auto_destroy, mixer);
    }

    fn sync_hide_latch(
        &mut self,
        effect: &Effect,
        latch: bool,
        mixer: &mut oh_audio::ObjectSounds,
    ) {
        self.apply_visibility(effect, mixer);
        if latch && self.runtime.accepts_parameters() {
            // Parameter 5 latches on the visual even if the component is later reset.
            self.stop_on_hide = Some(effect.hide_events());
            if effect.hidden {
                self.runtime.stop(true, mixer);
            }
        }
    }

    fn pending_hide(&self, effect: &Effect) -> bool {
        self.stop_on_hide
            .is_some_and(|last| last != effect.hide_events())
    }

    fn apply_visibility(&mut self, effect: &Effect, mixer: &mut oh_audio::ObjectSounds) {
        if self.pending_hide(effect) {
            self.stop_on_hide = Some(effect.hide_events());
            self.runtime.stop(true, mixer);
        }
    }

    /// Counts a frame of `real` seconds in which the visual could not advance.
    /// Returns true once, when a script has waited for its end for too long.
    fn stall(&mut self, real: f32) -> bool {
        if !self.notify || !self.runtime.is_running() {
            return false;
        }
        let before = self.stalled;
        // One long frame, such as a load, is no proof.
        self.stalled += real.min(1.);
        before < STALL_SECONDS && self.stalled >= STALL_SECONDS
    }
}

/// What passed since the last frame on the two clocks a visual can follow.
#[derive(Clone, Copy)]
pub(super) struct FrameSeconds {
    /// Follows the game speed and stands still on pause.
    pub(super) game: f32,
    pub(super) real: f32,
}

impl From<f32> for FrameSeconds {
    fn from(seconds: f32) -> Self {
        Self {
            game: seconds,
            real: seconds,
        }
    }
}

type Sources = HashMap<String, Result<Option<Arc<LoadedParticleEffect>>, String>>;

#[derive(Default)]
pub(super) struct Scene {
    traced: std::sync::OnceLock<()>,
    view: Option<graph::View>,
    instances: BTreeMap<u64, Instance>,
    textures: BTreeMap<u64, textures::Overrides>,
    parameters: BTreeMap<u64, parameters::Block>,
    /// The privacy material is a scene operation. It uses neither a particle
    /// image nor an emitter's lifetime, and stays active during asset loads.
    mosaics: BTreeSet<u64>,
    targets: BTreeMap<u64, target::Target>,
    failed_starts: HashMap<u64, String>,
    /// Effect names and scene errors that were already reported.
    reported_failures: HashSet<(String, String)>,
    sources: Sources,
    buildings: HashMap<u64, Option<Arc<surface::Building>>>,
    /// Names whose visual graphs were built once without error.
    checked: HashSet<String>,
    /// What the visuals built so far lack, by lowercase name.
    gaps: HashMap<String, graph::Gaps>,
    ends: graph::NamedEnds,
    /// Effects started with a request to be told of their end that ended
    /// since the last `take_finished`.
    finished: Vec<u64>,
    /// Awaited effects that cannot end, and why, for `refuse_stalled`.
    stalled: Vec<(u64, String)>,
}

/// Height at which a print lies at a world point: the lot floor of its storey,
/// a bridge or the terrain. The steps of stairs do not count, as in TS3W.
pub(super) fn snow_ground(reader: &super::Reader, position: [f32; 3]) -> Result<f32> {
    let package = crate::save_resource_scope::active_package()?;
    let [x, _, z] = position;
    let support = super::lot_queries::with_world(reader, package.as_deref(), |world| {
        let level = match world.lot_containing(x, z)? {
            Some(lot) => lot.point_level(position)?,
            None => 0,
        };
        world.ground_sample([x, z], level, true, true, false)
    })
    .map_err(|_| anyhow::anyhow!("unresolved Swarm ground"))?;
    let snow = super::snow::drawn_depth(reader, package, position)
        .context("unresolved Swarm snow depth")?;
    Ok(support + snow)
}

/// What a visual asks the height of.
#[derive(Clone, Copy)]
pub(super) enum Level {
    /// The floor, bridge or terrain with its snow.
    Snow,
    /// The sea, a pond or the bare terrain.
    Water,
    /// The floor of the ground storey or the terrain, without bridges.
    Terrain,
}

type Heights<'a> = dyn Fn(Level, [f32; 3]) -> Result<f32> + 'a;

pub(super) fn level_height(
    reader: &super::Reader,
    level: Level,
    position: [f32; 3],
) -> Result<f32> {
    match level {
        Level::Snow => snow_ground(reader, position),
        Level::Water => {
            let package = crate::save_resource_scope::active_package()?;
            let [x, _, z] = position;
            super::lot_queries::with_world(reader, package.as_deref(), |world| {
                world.open_water_height([x, z])
            })
            .map_err(|_| anyhow::anyhow!("unresolved Swarm water"))
        }
        Level::Terrain => {
            let package = crate::save_resource_scope::active_package()?;
            let [x, _, z] = position;
            super::lot_queries::with_world(reader, package.as_deref(), |world| {
                world.ground_sample([x, z], 0, true, false, false)
            })
            .map_err(|_| anyhow::anyhow!("unresolved Swarm terrain"))
        }
    }
}

/// Loads named visuals for graphs and answers where a point lies.
struct SceneHost<'a> {
    sources: &'a mut Sources,
    buildings: &'a mut HashMap<u64, Option<Arc<surface::Building>>>,
    checked: &'a mut HashSet<String>,
    gaps: &'a mut HashMap<String, graph::Gaps>,
    ends: &'a mut graph::NamedEnds,
    lot_at: Option<&'a dyn Fn([f32; 3]) -> Option<u64>>,
    ground: Option<&'a Heights<'a>>,
}

impl graph::Host for SceneHost<'_> {
    fn effect(&mut self, name: &str) -> Result<Option<Arc<LoadedParticleEffect>>> {
        self.sources
            .entry(name.to_ascii_lowercase())
            .or_insert_with(|| {
                crate::resources::player_vfs()
                    .and_then(|vfs| load_particle_effect(vfs, name))
                    .map(|source| source.map(Arc::new))
                    .map_err(|error| format!("{error:#}"))
            })
            .clone()
            .map_err(|error| anyhow::anyhow!("{error}"))
    }

    fn begin_check(&mut self, name: &str) -> bool {
        self.checked.insert(name.to_ascii_lowercase())
    }

    fn fail_check(&mut self, name: &str) {
        self.checked.remove(&name.to_ascii_lowercase());
    }

    fn gaps(&self, name: &str) -> Option<&graph::Gaps> {
        self.gaps.get(&name.to_ascii_lowercase())
    }

    fn note_gaps(&mut self, name: &str, gaps: &graph::Gaps) {
        let std::collections::hash_map::Entry::Vacant(slot) =
            self.gaps.entry(name.to_ascii_lowercase())
        else {
            return;
        };
        if !gaps.parts.is_empty() {
            let end = match &gaps.end {
                Some(_) => "unknown",
                None => "known",
            };
            eprintln!(
                "SWARM_INCOMPLETE name={name} end={end}: left out {}",
                gaps.parts.join("; ")
            );
        }
        slot.insert(gaps.clone());
    }

    fn ends(&mut self) -> &mut graph::NamedEnds {
        self.ends
    }

    fn lot_at(&self, position: [f32; 3]) -> Result<u64> {
        self.lot_at
            .and_then(|lot_at| lot_at(position))
            .context("Swarm point without a resolved lot")
    }

    fn building(&mut self, lot: u64) -> Result<Option<Arc<surface::Building>>> {
        if let Some(found) = self.buildings.get(&lot) {
            return Ok(found.clone());
        }
        let package = crate::save_resource_scope::active_package()?.context("missing Swarm lot")?;
        let found = surface::Building::read(package, lot)?.map(Arc::new);
        self.buildings.insert(lot, found.clone());
        Ok(found)
    }

    fn snow_ground(&self, position: [f32; 3]) -> Result<f32> {
        self.ground.context("Swarm point without a ground")?(Level::Snow, position)
    }

    fn water_height(&self, position: [f32; 3]) -> Result<f32> {
        self.ground.context("Swarm point without a ground")?(Level::Water, position)
    }

    fn terrain_height(&self, position: [f32; 3]) -> Result<f32> {
        self.ground.context("Swarm point without a ground")?(Level::Terrain, position)
    }
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_set_swarm_view_v1(
    x: f32,
    y: f32,
    z: f32,
    fx: f32,
    fy: f32,
    fz: f32,
) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    i32::from(reader.particle_scene.set_view([x, y, z], [fx, fy, fz]))
}

impl Scene {
    pub(super) fn set_view(&mut self, eye: [f32; 3], forward: [f32; 3]) -> bool {
        let length = forward.iter().map(|v| v * v).sum::<f32>().sqrt();
        if !eye.iter().all(|n| n.is_finite()) || !length.is_finite() || length == 0. {
            return false;
        }
        self.view = Some(graph::View {
            eye,
            forward: forward.map(|v| v / length),
        });
        true
    }

    fn apply(
        &mut self,
        guid: u64,
        name: &str,
        command: EffectCommand,
        mixer: &mut oh_audio::ObjectSounds,
        pose: Option<oh_world::particles::ParticlePose>,
    ) -> Result<()> {
        if name.is_empty() {
            return Ok(());
        }
        if name.eq_ignore_ascii_case("simcensorfx") {
            match command {
                EffectCommand::Start { .. } => {
                    self.mosaics.insert(guid);
                }
                EffectCommand::Stop { .. } => {
                    self.mosaics.remove(&guid);
                }
            }
            return Ok(());
        }
        match command {
            EffectCommand::Start { transition, notify } => {
                let mut host = SceneHost {
                    sources: &mut self.sources,
                    buildings: &mut self.buildings,
                    checked: &mut self.checked,
                    gaps: &mut self.gaps,
                    ends: &mut self.ends,
                    lot_at: None,
                    ground: None,
                };
                if let std::collections::btree_map::Entry::Vacant(slot) = self.instances.entry(guid)
                {
                    use graph::Host;
                    let source = host.effect(name)?.context("missing Swarm effect")?;
                    let mut runtime = graph::Graph::new(source, &mut host)?;
                    host.note_gaps(name, &runtime.gaps);
                    if let Some(block) = self.parameters.get(&guid) {
                        block.apply(&mut runtime);
                    }
                    if let Some(frame) = self.targets.get(&guid).and_then(|target| target.frame) {
                        runtime.set_target(frame);
                    }
                    slot.insert(Instance {
                        runtime,
                        attachment: None,
                        frame_error: None,
                        stop_on_hide: None,
                        detached: None,
                        notify,
                        stalled: 0.,
                    });
                }
                if let Some(instance) = self.instances.get_mut(&guid) {
                    // A script waits for the end of the complete visual.
                    if let Some(part) = instance.runtime.gaps.end.as_ref().filter(|_| notify) {
                        bail!("its end depends on a part that was left out: {part}");
                    }
                    let mut random = PARTICLE_RANDOM
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    instance
                        .runtime
                        .start_with(transition != 0, mixer, pose, &mut random)?;
                    instance.notify = notify;
                    instance.stalled = 0.;
                }
                if let Some(params) = self.textures.get_mut(&guid) {
                    params.start();
                }
                self.failed_starts.remove(&guid);
            }
            EffectCommand::Stop { transition } => {
                // The scene never built this effect, so there is nothing to stop.
                if self.failed_starts.remove(&guid).is_some() {
                    return Ok(());
                }
                ensure!(
                    matches!(transition, 0 | 1),
                    "unhandled stop transition {transition}"
                );
                self.instances
                    .get_mut(&guid)
                    .context("unresolved particle instance")?
                    .runtime
                    .stop(transition == 1, mixer);
            }
        }
        Ok(())
    }

    /// Reports each reason once per effect name.
    fn report_failure(&mut self, entry: &str, guid: u64, name: &str, reason: String) {
        let line = format!("SWARM_FAIL entry={entry} effect={guid:#018X} name={name}: {reason}");
        if self
            .reported_failures
            .insert((name.to_ascii_lowercase(), reason))
        {
            eprintln!("{line}");
        }
    }

    /// An effect that destroys itself after its end has no owner to stop it.
    /// One that lost its end is left out whole. Scripts ask for this right
    /// after the start, before the first frame.
    fn leave_out_ownerless(
        &mut self,
        guid: u64,
        effect: &Effect,
        mixer: &mut oh_audio::ObjectSounds,
    ) {
        let Some(instance) = self.instances.get_mut(&guid) else {
            return;
        };
        let missing_end = instance.runtime.gaps.missing_end();
        let Some(reason) =
            missing_end.filter(|_| effect.auto_destroy && instance.runtime.is_started())
        else {
            return;
        };
        instance.runtime.stop(true, mixer);
        self.instances.remove(&guid);
        self.failed_starts.insert(guid, reason.clone());
        self.report_failure("Swarm_SetAutoDestroy", guid, &effect.name, reason);
    }

    /// The effects that ended by themselves and whose last start asked for it.
    /// Report them without the reader lock: the handler may start the next one.
    pub(super) fn take_finished(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.finished)
    }

    pub(super) fn forget_attachment(&mut self, guid: u64) {
        if let Some(instance) = self.instances.get_mut(&guid) {
            instance.attachment = None;
        }
    }

    pub(super) fn release_pose(&self, world: &NativeObjects, guid: u64) -> Option<ParticlePose> {
        let effect = world.effect(guid)?;
        let instance = self.instances.get(&guid)?;
        // The removal ends a started effect at once. One that was stopped
        // before keeps its last particles.
        let ends = effect.started() && !effect.auto_destroy;
        // Without its object nothing keeps a hidden effect out of the frame,
        // and one that cannot run would never end.
        let stuck = effect.hidden || instance.frame_error.is_some();
        if ends || stuck || instance.pending_hide(effect) {
            return None;
        }
        Some(world.world_pose(guid)?.transform_affine(graph::IDENTITY))
    }

    pub(super) fn release(
        &mut self,
        guid: u64,
        pose: Option<ParticlePose>,
        mixer: &mut oh_audio::ObjectSounds,
    ) {
        if let (Some(instance), Some(pose)) = (self.instances.get_mut(&guid), pose) {
            // No reparent event is sent while the object is being destroyed.
            // The first view tick can still select and start the burst.
            instance.attachment = None;
            instance.detached = Some(pose);
        } else {
            self.remove(guid, mixer);
        }
    }

    pub(super) fn remove(&mut self, guid: u64, mixer: &mut oh_audio::ObjectSounds) {
        if let Some(mut instance) = self.instances.remove(&guid) {
            instance.runtime.stop(true, mixer);
        }
        self.failed_starts.remove(&guid);
        self.textures.remove(&guid);
        self.parameters.remove(&guid);
        self.mosaics.remove(&guid);
        self.targets.remove(&guid);
    }

    #[cfg(test)]
    pub(super) fn eye(&self) -> Option<[f32; 3]> {
        self.view.map(|view| view.eye)
    }

    #[cfg(test)]
    pub(super) fn advance(
        &mut self,
        seconds: impl Into<FrameSeconds>,
        world: &NativeObjects,
        mixer: &mut oh_audio::ObjectSounds,
        lot_at: &dyn Fn([f32; 3]) -> Option<u64>,
    ) {
        let ground = |_, _| anyhow::bail!("no ground in this test");
        self.advance_over(seconds, world, mixer, lot_at, &ground);
    }

    /// Advances every effect. `ground` is [`level_height`] of the reader.
    pub(super) fn advance_over(
        &mut self,
        seconds: impl Into<FrameSeconds>,
        world: &NativeObjects,
        mixer: &mut oh_audio::ObjectSounds,
        lot_at: &dyn Fn([f32; 3]) -> Option<u64>,
        ground: &Heights<'_>,
    ) {
        let Some(eye) = self.view else { return };
        let seconds = seconds.into();
        let mut host = SceneHost {
            sources: &mut self.sources,
            buildings: &mut self.buildings,
            checked: &mut self.checked,
            gaps: &mut self.gaps,
            ends: &mut self.ends,
            lot_at: Some(lot_at),
            ground: Some(ground),
        };
        let mut random = PARTICLE_RANDOM
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.instances.retain(|&guid, instance| {
            if let Some(effect) = world.effect(guid) {
                instance.apply_visibility(effect, mixer);
            }
            let pose = instance.detached.or_else(|| {
                world
                    .world_pose(guid)
                    .map(|p| p.transform_affine(graph::IDENTITY))
            });
            let step = if instance.runtime.follows_real_time() {
                seconds.real
            } else {
                seconds.game
            };
            if let Some(pose) = pose {
                let error = instance
                    .runtime
                    .advance(step, pose, eye, &mut random, mixer, &mut host)
                    .err()
                    .map(|error| format!("{error:#}"));
                if error != instance.frame_error {
                    if let Some(message) = &error {
                        eprintln!("Swarm frame for {guid:#018X}: {message}");
                    }
                    instance.frame_error = error;
                }
            }
            if pose.is_some() && instance.frame_error.is_none() {
                instance.stalled = 0.;
            } else if step > 0. && instance.stall(seconds.real) {
                let error = instance.frame_error.as_deref();
                let reason = pose.and(error).unwrap_or("it has no pose");
                self.stalled.push((guid, reason.to_owned()));
            }
            if instance.runtime.take_finished() && instance.notify {
                self.finished.push(guid);
            }
            let failed = instance.frame_error.is_some();
            let keep = instance.detached.is_none() || (instance.runtime.is_live() && !failed);
            if !keep {
                instance.runtime.stop(true, mixer);
                self.textures.remove(&guid);
                self.parameters.remove(&guid);
                self.mosaics.remove(&guid);
                self.targets.remove(&guid);
            }
            keep
        });
    }
}

/// Visits a stable frame even if a callback reenters the DLL or drops the reader.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_frame_v1(
    visit: Option<crate::particle_frame::ParticleVisitorV1>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(visit) = visit else { return -1 };
    visit_particle_frame(false, |packet| visit(context, &packet.base.base.base))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_frame_v2(
    visit: Option<crate::particle_frame::ParticleVisitorV2>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(visit) = visit else { return -1 };
    visit_particle_frame(false, |packet| visit(context, &packet.base.base))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_frame_v3(
    visit: Option<crate::particle_frame::ParticleVisitorV3>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(visit) = visit else { return -1 };
    visit_particle_frame(false, |packet| visit(context, &packet.base))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_frame_v4(
    visit: Option<crate::particle_frame::ParticleVisitorV4>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(visit) = visit else { return -1 };
    visit_particle_frame(true, |packet| visit(context, packet))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_frame_v5(
    sprite: Option<crate::particle_frame::ParticleVisitorV4>,
    model: Option<crate::particle_frame::TimedModelVisitorV1>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(sprite) = sprite else { return -1 };
    visit_combined(
        |packet, _, _, _| sprite(context, packet),
        model,
        None,
        context,
    )
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_frame_v6(
    sprite: Option<crate::particle_frame::ParticleVisitorV5>,
    model: Option<crate::particle_frame::TimedModelVisitorV1>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(sprite) = sprite else { return -1 };
    visit_combined(
        |packet, image, _, _| sprite(context, packet, image),
        model,
        None,
        context,
    )
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_frame_v7(
    sprite: Option<crate::particle_frame::ParticleVisitorV6>,
    model: Option<crate::particle_frame::TimedModelVisitorV1>,
    mosaic: Option<crate::particle_frame::MosaicVisitorV1>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(sprite) = sprite else { return -1 };
    let Some(mosaic) = mosaic else { return -1 };
    visit_combined(
        |packet, image, batch, _| sprite(context, packet, image, batch),
        model,
        Some(mosaic),
        context,
    )
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_frame_v8(
    sprite: Option<crate::particle_frame::ParticleVisitorV7>,
    model: Option<crate::particle_frame::TimedModelVisitorV1>,
    mosaic: Option<crate::particle_frame::MosaicVisitorV1>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(sprite) = sprite else { return -1 };
    let Some(mosaic) = mosaic else { return -1 };
    visit_combined(
        |packet, image, batch, fluid| sprite(context, packet, image, batch, fluid),
        model,
        Some(mosaic),
        context,
    )
}

/// The refractive material of a sprite. Its pixels live as long as `source`.
fn fluid_packet(
    source: &oh_assets::swarm::LoadedParticleEffect,
    primary: u64,
) -> Option<crate::particle_frame::ParticleFluidV1> {
    let fluid = source.textures.get(&primary)?.fluid.as_deref()?;
    let (normal, numbers) = (&fluid.normal, &fluid.numbers);
    Some(crate::particle_frame::ParticleFluidV1 {
        normal_instance: normal.key.instance,
        normal_width: normal.dimensions[0],
        normal_height: normal.dimensions[1],
        normal_pixels: normal.rgba8.as_ptr(),
        normal_pixel_bytes: normal.rgba8.len(),
        alpha_cutoff: numbers.alpha_cutoff,
        clip_alpha_opacity: numbers.clip_alpha_opacity,
        specular_scale: numbers.specular_scale,
        refraction_distortion_scale: numbers.refraction_distortion_scale,
        edge_darkening: numbers.edge_darkening,
        multiply_value: numbers.multiply_value,
        additive_value: numbers.additive_value,
    })
}

fn visit_combined(
    sprite: impl Fn(
        &crate::particle_frame::ParticlePacketV4,
        *const crate::particle_frame::ParticleImageV1,
        i32,
        *const crate::particle_frame::ParticleFluidV1,
    ),
    model: Option<crate::particle_frame::TimedModelVisitorV1>,
    mosaic: Option<crate::particle_frame::MosaicVisitorV1>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(model) = model else { return -1 };
    let seconds = crate::game_time::shader_seconds();
    let Some(PublishedFrame {
        sprites,
        models,
        mosaics,
        incomplete,
    }) = snapshot_frame()
    else {
        return -1;
    };
    let mut count = sprites.len() + models.len();
    if let Some(visit) = mosaic {
        for actor in mosaics {
            visit(context, actor);
            count += 1;
        }
    }
    for packet in &models {
        model(context, packet, seconds);
    }
    for (packet, source, _, image, batch) in &sprites {
        let descriptor = image.as_deref().map(textures::Image::packet);
        let image = descriptor
            .as_ref()
            .map_or(std::ptr::null(), std::ptr::from_ref);
        let fluid = fluid_packet(source, packet.base.base.base.primary);
        let fluid = fluid.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        sprite(packet, image, *batch, fluid);
    }
    if incomplete {
        -2
    } else {
        count as isize
    }
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_models_v1(
    visit: Option<crate::particle_frame::ParticleModelVisitorV1>,
    context: *mut std::ffi::c_void,
) -> isize {
    let Some(visit) = visit else { return -1 };
    let Some((_, models, incomplete)) = particle_frame() else {
        return -1;
    };
    for packet in &models {
        visit(context, packet);
    }
    if incomplete {
        -2
    } else {
        models.len() as isize
    }
}

fn visit_particle_frame(
    include_ribbons: bool,
    visit: impl Fn(&crate::particle_frame::ParticlePacketV4),
) -> isize {
    let Some((sprites, _, incomplete)) = particle_frame() else {
        return -1;
    };
    let mut count = 0;
    for (packet, ..) in &sprites {
        if include_ribbons || packet.ribbon == 0 {
            visit(packet);
            count += 1;
        }
    }
    if incomplete {
        -2
    } else {
        count
    }
}

type DrawOrder = (u8, std::cmp::Reverse<u32>);

/// Unblended sprites (`depthDecal`) come first. Layers one and two each have
/// their own queue before ordinary alpha, layer four has the last one. The
/// refractive sprites of a material share the queue of layer two. Within
/// a queue the high nibble is the layer and distant draws go first; an
/// authored offset moves a group farther away.
fn draw_order(mode: u8, layer: i16, offset: f32, center: [f32; 3], eye: [f32; 3]) -> DrawOrder {
    let pass = match layer {
        1 => 1,
        2 => 2,
        4 => 4,
        _ if mode & 0x3f == 3 => 0,
        _ if mode & 0x3f == oh_assets::swarm::MATERIAL_MODE => 2,
        _ => 3,
    };
    let [x, y, z] = std::array::from_fn(|i| center[i] - eye[i]);
    // The game squares "distance plus offset" but starts from the square, so
    // the product with the offset holds the squared distance twice.
    let (square, offset) = (f64::from(x * x + z * z + y * y), f64::from(offset));
    let distance = ((square + offset * (2. * square + offset)) * 100.) as i64;
    let key = ((layer as u32) << 28).wrapping_add(distance as u32);
    (pass, std::cmp::Reverse(key))
}

type SpritePackets = Vec<(
    crate::particle_frame::ParticlePacketV4,
    Arc<oh_assets::swarm::LoadedParticleEffect>,
    DrawOrder,
    Option<Arc<textures::Image>>,
    i32,
)>;

/// A stable copy of the current frame's sprites and model particles, and
/// whether a started effect could not contribute; `None` when unavailable.
fn particle_frame() -> Option<(
    SpritePackets,
    Vec<crate::particle_frame::ParticleModelPacketV1>,
    bool,
)> {
    let snapshot = snapshot_frame()?;
    Some((snapshot.sprites, snapshot.models, snapshot.incomplete))
}

struct PublishedFrame {
    sprites: SpritePackets,
    models: Vec<crate::particle_frame::ParticleModelPacketV1>,
    mosaics: Vec<u64>,
    incomplete: bool,
}

fn snapshot_frame() -> Option<PublishedFrame> {
    use crate::particle_frame::{
        ParticleModelPacketV1, ParticlePacketV1, ParticlePacketV2, ParticlePacketV3,
        ParticlePacketV4,
    };
    let mut snapshot = Vec::new();
    let mut models = Vec::new();
    let mut mosaics = Vec::new();
    let mut incomplete = false;
    let mut groups = None;
    {
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        let mut decals = Vec::new();
        for guid in &reader.particle_scene.mosaics {
            let actor = reader
                .particle_scene
                .parameters
                .get(guid)
                .and_then(parameters::Block::mosaic_actor)
                .filter(|id| {
                    reader
                        .world
                        .handle_for_guid(*id)
                        .and_then(|handle| reader.world.get(handle))
                        .is_some_and(|actor| actor.spatial.sim)
                })
                .or_else(|| {
                    let handle = reader.world.handle_for_guid(*guid)?;
                    let parent = reader.world.get(handle)?.transform?.parent?.guid;
                    let target = reader.world.get(reader.world.handle_for_guid(parent)?)?;
                    target.spatial.sim.then_some(parent)
                });
            mosaics.push(actor.unwrap_or_default());
        }
        incomplete |= reader
            .particle_scene
            .failed_starts
            .keys()
            .any(|&guid| reader.world.effect(guid).is_some_and(Effect::started));
        for (&guid, instance) in &reader.particle_scene.instances {
            let effect = reader.world.effect(guid);
            if (instance.detached.is_some() || effect.is_some_and(Effect::started))
                && ((instance.detached.is_none() && reader.world.world_pose(guid).is_none())
                    || reader.particle_scene.view.is_none()
                    || instance.frame_error.is_some())
            {
                incomplete = true;
                continue;
            }
            incomplete |= instance.runtime.gaps.picture && instance.runtime.is_running();
            if effect.is_some_and(|e| e.hidden || instance.pending_hide(e)) {
                continue;
            }
            let object = reader
                .world
                .handle_for_guid(guid)
                .and_then(|h| reader.world.get(h));
            let parent = object.and_then(|o| o.transform?.parent);
            let lot_id = parent
                .and_then(|p| reader.locations.get(&p.guid).map(|location| location.lot))
                .or_else(|| {
                    object
                        .map(|object| object.group)
                        .filter(|g| reader.lot_ids.contains(g))
                })
                .unwrap_or_default();
            let overrides = reader
                .particle_scene
                .textures
                .get(&guid)
                .filter(|_| instance.runtime.accepts_parameters());
            let mut drawables = Vec::new();
            instance.runtime.visit([1.; 4], &mut |source, particle| {
                drawables.push((source, particle))
            });
            for (source, particle) in drawables {
                let draw = particle.draw;
                if particle.decal {
                    decals.push((guid, source, particle));
                    continue;
                }
                if let Some(transform) = particle.model {
                    models.push(ParticleModelPacketV1 {
                        owner: guid,
                        lot_id,
                        model_type: particle.texture.type_id,
                        model_group: particle.texture.group,
                        model_instance: particle.texture.instance,
                        transform,
                        color: particle.rgba,
                        sort_offset: draw.sort_offset,
                        mode_word: draw.mode_word.unwrap_or_default(),
                        flags: draw.flags,
                        layer: draw.layer,
                        format: draw.format,
                        mode: draw.mode,
                        mode_byte: draw.mode_byte.unwrap_or_default(),
                        buffer: draw.buffer,
                    });
                    continue;
                }
                let texture = source.textures.get(&draw.primary)?;
                let [[u0, v0], [u1, v1]] = particle.uv;
                let packet = ParticlePacketV1 {
                    owner: guid,
                    lot_id,
                    primary: draw.primary,
                    secondary: draw.secondary,
                    texture_type: texture.key.type_id,
                    texture_group: texture.key.group,
                    position: particle.position,
                    color: particle.rgba,
                    size: particle.size,
                    rotation: particle.rotation,
                    uv: [u0, v0, u1, v1],
                    sort_offset: draw.sort_offset,
                    mode_word: draw.mode_word.unwrap_or_default(),
                    flags: draw.flags,
                    layer: draw.layer,
                    format: draw.format,
                    mode: draw.mode,
                    mode_byte: draw.mode_byte.unwrap_or_default(),
                    buffer: draw.buffer,
                    width: texture.dimensions[0],
                    height: texture.dimensions[1],
                    pixels: texture.rgba8.as_ptr(),
                    pixel_bytes: texture.rgba8.len(),
                };
                let base = ParticlePacketV2 {
                    base: packet,
                    velocity: particle.velocity,
                    velocity_stretch: particle.velocity_stretch,
                    align_mode: particle.align_mode,
                    emitter_axes: particle.emitter_axes,
                };
                snapshot.push((
                    ParticlePacketV4 {
                        base: ParticlePacketV3 {
                            base,
                            attached_to: parent.map_or(0, |p| p.guid),
                        },
                        ribbon: u8::from(particle.ribbon.is_some()),
                        quad: particle.ribbon.unwrap_or_default(),
                    },
                    Arc::clone(source),
                    draw_order(
                        draw.mode,
                        draw.layer,
                        draw.sort_offset,
                        particle.sort_center,
                        reader.particle_scene.view?.eye,
                    ),
                    overrides.and_then(|state| {
                        let set = particle.override_set?;
                        // Of the strip components, only beams have a selector.
                        if particle.ribbon.is_some() {
                            state.lookup_beam(set)
                        } else {
                            state.lookup(set)
                        }
                    }),
                    particle.batch_id,
                ));
            }
        }
        if !decals.is_empty() {
            incomplete |= decal::lay(reader, &decals, &mut snapshot).is_none();
        }
        if !snapshot.is_empty() {
            reader.particle_scene.traced.get_or_init(|| {
                if std::env::var_os("OPENHOOD_PARTICLE_TRACE").is_some_and(|v| v == "1") {
                    groups = Some(trace::collect(reader, &snapshot));
                }
            });
        }
    }
    if let Some(groups) = groups {
        trace::report(groups);
    }
    snapshot.sort_by_key(|(_, _, order, ..)| *order);
    Some(PublishedFrame {
        sprites: snapshot,
        models,
        mosaics,
        incomplete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_pass_precedes_distance_and_groups_retain_their_internal_order() {
        let points = [[0., 0., 1.], [0., 0., 9.], [0., 0., 1.]];
        let center = graph::bounds_center(points.into_iter()).unwrap();
        assert_eq!(center, [0., 0., 5.]);
        let mut sprites = [
            (0, center, 1),
            (0, center, 2),
            (3, [0.; 3], 3),
            (0, [0., 0., 6.], 4),
            (1, [0.; 3], 5),
            (2, [0., 0., 1.], 6),
            (2, [0., 0., 7.], 7),
            (2, [0., 0., 7.], 8),
        ];
        sprites.sort_by_key(|(layer, center, _)| draw_order(0xc0, *layer, 0., *center, [0.; 3]));
        assert_eq!(sprites.map(|s| s.2), [5, 7, 8, 6, 3, 4, 1, 2]);
    }

    /// The parts of a fire at one place: smoke has offset 10, the two flame
    /// groups of layer four 100 and 200. Flames come last, the inner after the outer.
    #[test]
    fn an_authored_offset_moves_a_group_back_and_layer_four_is_drawn_last() {
        let at = |layer, offset| draw_order(0xc4, layer, offset, [0., 0., 2.], [0.; 3]);
        // 4 + 10 * (2 * 4 + 10) = 184, one hundred per unit.
        assert_eq!(at(0, 10.), (3, std::cmp::Reverse(18_400)));
        assert_eq!(at(0, -1.), (3, std::cmp::Reverse((-300_i32) as u32)));
        let mut fire = [(4, 100.), (0, 0.), (4, 200.), (3, 0.), (0, 10.)];
        fire.sort_by_key(|&(layer, offset)| at(layer, offset));
        assert_eq!(fire, [(3, 0.), (0, 10.), (0, 0.), (4, 200.), (4, 100.)]);
    }

    /// The bubble of a thought balloon has mode 0xC3, its picture layer four.
    #[test]
    fn unblended_sprites_are_drawn_before_every_queue_of_blended_ones() {
        let at = |mode, layer| draw_order(mode, layer, 5., [0., 0., 2.], [0.; 3]);
        let mut parts = [(0xc0, 4), (0xc0, 0), (0xc4, 1), (0xc3, 0)];
        parts.sort_by_key(|&(mode, layer)| at(mode, layer));
        assert_eq!(parts, [(0xc3, 0), (0xc4, 1), (0xc0, 0), (0xc0, 4)]);
        // The layer still selects the queue where it has one of its own.
        assert_eq!(at(0xc3, 4), at(0xc0, 4));
        // Refractive sprites share the queue of layer two.
        let mut parts = [(0xc0, 0), (0xd0, 0), (0xc4, 1), (0xd0, 4)];
        parts.sort_by_key(|&(mode, layer)| at(mode, layer));
        assert_eq!(parts, [(0xc4, 1), (0xd0, 0), (0xc0, 0), (0xd0, 4)]);
        assert_eq!(at(0xd0, 0).0, at(0xc0, 2).0);
    }

    #[test]
    fn a_refractive_sprite_hands_out_its_normal_map_and_numbers() {
        use oh_assets::swarm::{
            FluidMaterial, FluidNumbers, LoadedParticleEffect, ParticleTexture,
        };
        let image = |instance, fluid| ParticleTexture {
            key: oh_dbpf::Tgi {
                type_id: oh_formats::types::DDS,
                group: 0,
                instance,
            },
            dimensions: [1, 2],
            rgba8: vec![instance as u8; 8],
            fluid,
        };
        let numbers = FluidNumbers {
            alpha_cutoff: 0.1,
            clip_alpha_opacity: 0.2,
            specular_scale: 0.3,
            refraction_distortion_scale: 0.4,
            edge_darkening: 0.5,
            multiply_value: 0.6,
            additive_value: 0.7,
        };
        let fluid = Box::new(FluidMaterial {
            normal: image(9, None),
            numbers,
        });
        let source = LoadedParticleEffect {
            effect: meta::tests::empty_visual().effect.clone(),
            textures: [(1, image(1, Some(fluid))), (2, image(2, None))].into(),
        };
        assert!(fluid_packet(&source, 2).is_none());
        let packet = fluid_packet(&source, 1).unwrap();
        assert_eq!((packet.normal_instance, packet.normal_pixel_bytes), (9, 8));
        assert_eq!([packet.normal_width, packet.normal_height], [1, 2]);
        assert_eq!(packet.normal_pixels, {
            let texture = &source.textures[&1];
            texture.fluid.as_ref().unwrap().normal.rgba8.as_ptr()
        });
        let sent = FluidNumbers {
            alpha_cutoff: packet.alpha_cutoff,
            clip_alpha_opacity: packet.clip_alpha_opacity,
            specular_scale: packet.specular_scale,
            refraction_distortion_scale: packet.refraction_distortion_scale,
            edge_darkening: packet.edge_darkening,
            multiply_value: packet.multiply_value,
            additive_value: packet.additive_value,
        };
        assert_eq!(sent, numbers);
    }

    #[test]
    fn scene_build_failures_stay_diagnostics_and_the_natives_return_one() -> Result<()> {
        let _fixture = super::super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let reader = super::super::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            7,
            vec![],
            HashMap::new(),
            None,
        )?;
        ensure!(super::super::begin_initialization(reader.handle()));
        let guid = create(Some("openhoodNoSuchEffect".into()));
        ensure!(guid != 0);
        let start = EffectCommand::Start {
            transition: 0,
            notify: false,
        };
        let failed = || {
            READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .particle_scene
                .failed_starts
                .contains_key(&guid)
        };
        ensure!(transition(guid, start) == 1);
        ensure!(failed());
        // Stopping forgets the failed start, so later stops stay quiet.
        ensure!(transition(guid, EffectCommand::Stop { transition: 0 }) == 1);
        ensure!(!failed());
        ensure!(transition(guid, start) == 1);
        ensure!(transition(guid, EffectCommand::Stop { transition: 1 }) == 1);
        ensure!(reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    const NOTIFY: EffectCommand = EffectCommand::Start {
        transition: 0,
        notify: true,
    };
    const SOFT: EffectCommand = EffectCommand::Stop { transition: 0 };
    const HARD: EffectCommand = EffectCommand::Stop { transition: 1 };

    /// A saved object in the world of every `Burst`.
    const HOLDER: u64 = 17;

    /// An effect of two one-second cycles whose particles live half a second.
    struct Burst {
        guid: u64,
        reader: super::super::SavedNativeReader,
        /// The lot under the effect, or `None` where it cannot be resolved.
        lot: Option<u64>,
        _fixture: std::sync::MutexGuard<'static, ()>,
    }

    impl Burst {
        fn new(flags: u32) -> Result<Self> {
            Self::from_row(flags, meta::tests::row(0, "child"))
        }

        /// A burst whose particles also collide with the floor of their lot.
        fn on_floor() -> Result<Self> {
            let mut row = meta::tests::row(meta::SURFACES, "child");
            row.environment.surfaces.push(oh_formats::swarm::Surface {
                flags: 0,
                id: surface::LEVEL_FLOOR_SURFACE,
                bounce: 0.,
                slide: 0.,
                collision_radius: 0.,
                death_probability: 0.,
                pin_offset: 0.,
                hit_effect: String::new(),
                death_effect: String::new(),
                points: Vec::new(),
            });
            Self::from_row(0, row)
        }

        fn from_row(flags: u32, mut row: oh_formats::swarm::Metaparticle) -> Result<Self> {
            use oh_formats::swarm::{CommandTarget, VisualCommand};
            row.rate_cycles = 2;
            let mut effect = meta::tests::effect_with(vec![row], Vec::new());
            effect.flags = flags;
            let mut placement = meta::tests::placement();
            placement.lod = [1, 2];
            placement.options = [1, 3];
            effect.commands = vec![VisualCommand {
                placement,
                target: CommandTarget::Metaparticle(0),
            }];
            let burst = LoadedParticleEffect {
                effect: Arc::new(effect),
                textures: Default::default(),
            };
            let this = Self::named("burst", |sources| {
                sources.insert("burst".into(), Ok(Some(Arc::new(burst))));
                sources.insert("child".into(), Ok(Some(meta::tests::empty_visual())));
            })?;
            Ok(this)
        }

        fn named(name: &str, fill: impl FnOnce(&mut Sources)) -> Result<Self> {
            let fixture = super::super::TEST_WORLD
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let reader = super::super::SavedNativeReader::mount(
                NativeObjects::from_saved([super::super::slot_links::tests::object(HOLDER, None)])?,
                [],
                vec![],
                7,
                vec![],
                HashMap::new(),
                None,
            )?;
            ensure!(super::super::begin_initialization(reader.handle()));
            scene(|scene| fill(&mut scene.sources));
            ensure!(openhood_set_swarm_view_v1(0., 0., -4., 0., 0., 1.) == 1);
            let guid = create(Some(name.into()));
            set_frame(guid, [0.; 3], [0., 0., 1.], [0., 1., 0.]);
            Ok(Self {
                guid,
                reader,
                lot: Some(0),
                _fixture: fixture,
            })
        }

        /// Attaches the effect to a bone whose pose never becomes known.
        fn hang_on_missing_bone(&self) {
            use oh_world::native_objects::{attachment::NativeSlotFrame, NativeParent};
            let mut readers = READERS.lock().unwrap();
            let world = &mut readers.active.as_mut().unwrap().world;
            let handle = world.handle_for_guid(self.guid).unwrap();
            let mut transform = world.get(handle).unwrap().transform.unwrap();
            transform.parent = Some(NativeParent {
                guid: HOLDER,
                slot_hash: 8,
                flags: [1, 0],
            });
            let slot = NativeSlotFrame {
                matrix: graph::IDENTITY,
                record: graph::IDENTITY,
                bone_hash: 8,
                resting_bone_frame: None,
            };
            assert!(world.attach_effect_to_saved_slot(self.guid, transform, slot));
            assert!(world.world_pose(self.guid).is_none());
        }

        fn hide(&self) {
            let mut readers = READERS.lock().unwrap();
            let world = &mut readers.active.as_mut().unwrap().world;
            world.set_object_visible(self.guid, false);
            world.advance_material_blends(0.);
            assert!(world.effect(self.guid).unwrap().hidden);
        }

        fn send(&self, command: EffectCommand) {
            assert_eq!(transition(self.guid, command), 1);
        }

        /// Runs the scene in steps of a tenth and returns the reported ends.
        fn run(&self, steps: usize) -> Vec<u64> {
            self.run_at(steps, 0.1.into())
        }

        fn run_at(&self, steps: usize, seconds: FrameSeconds) -> Vec<u64> {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let lot = self.lot;
            for _ in 0..steps {
                reader
                    .particle_scene
                    .advance(seconds, &reader.world, &mut reader.sounds, &|_| lot);
                reader.sounds.render(&mut [[0.; 2]; 4800]);
            }
            reader.particle_scene.take_finished()
        }
    }

    fn scene<T>(query: impl FnOnce(&mut Scene) -> T) -> T {
        let mut readers = READERS.lock().unwrap();
        query(&mut readers.active.as_mut().unwrap().particle_scene)
    }

    #[test]
    fn an_effect_reports_its_end_once_and_only_on_request() -> Result<()> {
        let burst = Burst::new(0)?;
        burst.send(NOTIFY);
        ensure!(burst.run(5).is_empty(), "it still plays");
        assert_eq!(burst.run(40), [burst.guid]);
        ensure!(burst.run(40).is_empty(), "the end comes once");
        ensure!(has_started(burst.guid) == 1, "the owner has not stopped it");
        // Every start replaces the request of the one before.
        burst.send(SOFT);
        burst.send(EffectCommand::Start {
            transition: 0,
            notify: false,
        });
        ensure!(burst.run(45).is_empty());
        burst.send(SOFT);
        burst.send(NOTIFY);
        assert_eq!(burst.run(45), [burst.guid]);
        ensure!(burst.reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn a_soft_stop_reports_the_end_after_the_last_particle_and_a_hard_one_never() -> Result<()> {
        let burst = Burst::new(0)?;
        burst.send(NOTIFY);
        burst.run(5);
        burst.send(SOFT);
        ensure!(burst.run(1).is_empty(), "its particles still fade");
        assert_eq!(burst.run(10), [burst.guid]);
        burst.send(NOTIFY);
        burst.run(5);
        burst.send(HARD);
        ensure!(burst.run(45).is_empty());
        // Stopped before the first frame.
        burst.send(NOTIFY);
        burst.send(SOFT);
        assert_eq!(burst.run(45), [burst.guid]);
        Ok(())
    }

    #[test]
    fn visual_flags_decide_what_ends_an_effect() -> Result<()> {
        // Bit 5: the visual outlives its components.
        let persistent = Burst::new(1 << 5)?;
        persistent.send(NOTIFY);
        ensure!(persistent.run(60).is_empty());
        persistent.send(SOFT);
        assert_eq!(persistent.run(1), [persistent.guid]);
        drop(persistent);
        // Bit 6 turns a soft stop into a hard one.
        let abrupt = Burst::new(1 << 6)?;
        abrupt.send(NOTIFY);
        abrupt.run(5);
        abrupt.send(SOFT);
        ensure!(abrupt.run(45).is_empty());
        Ok(())
    }

    #[test]
    fn a_released_effect_reports_its_end_and_a_destroyed_one_does_not() -> Result<()> {
        for (released, expected) in [(true, 1), (false, 0)] {
            let burst = Burst::new(0)?;
            burst.send(NOTIFY);
            set_auto_destroy(burst.guid, released);
            burst.run(5);
            ensure!(super::super::destroy_dynamic(burst.guid) == Some(false));
            assert_eq!(burst.run(45), vec![burst.guid; expected]);
        }
        Ok(())
    }

    /// The stop has cleared the started bit, so the removal of the object
    /// finds nothing to end and the last particles fade.
    #[cfg(native_stubs)]
    #[test]
    fn a_softly_stopped_effect_fades_after_its_object_is_gone() -> Result<()> {
        for by_gait in [false, true] {
            let burst = Burst::new(0)?;
            burst.send(NOTIFY);
            burst.run(5);
            if by_gait {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                let effects = [(1, burst.guid)].into();
                reader.routes.gait_effects.insert(HOLDER, effects);
                super::super::sacs::retire_gait_effects(reader, HOLDER);
            } else {
                burst.send(SOFT);
                ensure!(super::super::destroy_dynamic(burst.guid) == Some(false));
            }
            assert_eq!(super::super::object_is_valid(burst.guid), 0);
            ensure!(burst.run(1).is_empty(), "its particles still fade");
            assert_eq!(burst.run(10), [burst.guid]);
            ensure!(scene(|scene| scene.instances.is_empty()));
        }
        Ok(())
    }

    /// Its particles never age, so it would stay in every later frame.
    #[cfg(native_stubs)]
    #[test]
    fn a_released_effect_that_cannot_run_is_dropped() -> Result<()> {
        for frames_before in [0, 1] {
            let mut burst = Burst::on_floor()?;
            burst.lot = None;
            set_auto_destroy(burst.guid, true);
            burst.send(NOTIFY);
            burst.run(frames_before);
            ensure!(super::super::destroy_dynamic(burst.guid) == Some(false));
            let kept = scene(|scene| scene.instances.contains_key(&burst.guid));
            assert_eq!(kept, frames_before == 0);
            burst.run(1);
            ensure!(scene(|scene| scene.instances.is_empty()));
        }
        Ok(())
    }

    /// Nothing says that it was hidden once its object is gone.
    #[cfg(native_stubs)]
    #[test]
    fn a_hidden_effect_does_not_fade_after_its_object() -> Result<()> {
        let burst = Burst::new(0)?;
        burst.send(NOTIFY);
        burst.run(5);
        burst.send(SOFT);
        burst.hide();
        ensure!(super::super::destroy_dynamic(burst.guid) == Some(false));
        ensure!(scene(|scene| scene.instances.is_empty()));
        Ok(())
    }

    #[test]
    fn a_paused_game_holds_every_effect_but_those_on_the_real_clock() -> Result<()> {
        const PAUSED: FrameSeconds = FrameSeconds {
            game: 0.,
            real: 0.1,
        };
        for (flags, ends) in [(0, false), (1 << 14, true), (3 << 13, false)] {
            let burst = Burst::new(flags)?;
            burst.send(NOTIFY);
            burst.run(5);
            assert_eq!(!burst.run_at(45, PAUSED).is_empty(), ends, "{flags:#X}");
            assert_eq!(burst.run(45).is_empty(), ends, "{flags:#X}");
        }
        Ok(())
    }

    #[test]
    fn an_awaited_effect_that_cannot_run_is_refused_once() -> Result<()> {
        type Break = fn(&mut Burst);
        let off_lot: Break = |burst| {
            burst.lot = None;
            burst.send(NOTIFY);
        };
        let unplaced: Break = |burst| {
            burst.hang_on_missing_bone();
            burst.send(NOTIFY);
        };
        let placed = Burst::on_floor()?;
        placed.send(NOTIFY);
        assert_eq!(placed.run(45), [placed.guid]);
        drop(placed);
        for (break_effect, waits) in [(off_lot, true), (unplaced, true), (unplaced, false)] {
            let mut burst = Burst::on_floor()?;
            break_effect(&mut burst);
            if !waits {
                burst.send(HARD);
                burst.send(EffectCommand::Start {
                    transition: 0,
                    notify: false,
                });
            }
            let refused = || {
                refuse_stalled(READERS.lock().unwrap().active.as_mut().unwrap());
                burst.reader.unsupported_calls()
            };
            // A pose or a resource may still arrive, and a pause is no wait.
            ensure!(burst.run(80).is_empty());
            let paused = FrameSeconds {
                game: 0.,
                real: 0.1,
            };
            ensure!(burst.run_at(80, paused).is_empty());
            ensure!(refused()?.is_empty());
            ensure!(burst.run(300).is_empty());
            let expected = waits.then_some(("Swarm_StartVisualEffect", 1));
            assert_eq!(refused()?, expected.into_iter().collect());
        }
        Ok(())
    }

    /// Nobody knows when the complete effect would end.
    #[test]
    fn only_an_awaited_effect_is_refused_for_a_part_that_was_left_out() -> Result<()> {
        use oh_formats::swarm::CommandTarget;
        let mut rows = [0., 1.].map(|gravity| {
            let mut row = meta::tests::row(0, "child");
            row.gravity = gravity;
            row
        });
        rows[0].rate_cycles = 2;
        rows[1].rate_cycles = 0;
        let mut effect = meta::tests::effect_with(rows.into(), Vec::new());
        let mut placement = meta::tests::placement();
        placement.lod = [1, 2];
        placement.options = [1, 3];
        effect.commands = [0, 1]
            .map(|row| oh_formats::swarm::VisualCommand {
                placement: placement.clone(),
                target: CommandTarget::Metaparticle(row),
            })
            .into();
        let source = Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        });
        let burst = Burst::named("burst", |sources| {
            sources.insert("burst".into(), Ok(Some(source)));
            sources.insert("child".into(), Ok(Some(meta::tests::empty_visual())));
        })?;
        burst.send(EffectCommand::Start {
            transition: 0,
            notify: false,
        });
        ensure!(burst.reader.unsupported_calls()?.is_empty());
        ensure!(burst.run(5).is_empty());
        ensure!(scene(|scene| scene.failed_starts.is_empty()));
        ensure!(scene(|scene| scene.instances[&burst.guid]
            .runtime
            .is_live()));
        ensure!(
            particle_frame().context("frame")?.2,
            "the picture lacks a part"
        );
        burst.run(45);
        burst.send(SOFT);
        burst.send(NOTIFY);
        let refused = burst.reader.unsupported_calls()?;
        assert_eq!(refused.get("Swarm_StartVisualEffect"), Some(&1));
        Ok(())
    }

    /// The rest is over after half a second, the complete effect after four.
    #[test]
    fn a_script_gets_the_end_that_the_data_of_a_left_out_part_tell() -> Result<()> {
        let burst = Burst::named("half", |sources| {
            sources.insert("half".into(), Ok(Some(graph::tests::half_known_visual())));
        })?;
        burst.send(NOTIFY);
        ensure!(burst.run(38).is_empty());
        assert_eq!(burst.run(4), [burst.guid]);
        ensure!(burst.run(20).is_empty());
        ensure!(burst.reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// A script that lets an effect destroy itself never stops it.
    #[test]
    fn a_one_shot_effect_that_lost_its_end_is_left_out_whole() -> Result<()> {
        for (name, plays) in [("limited", true), ("stuck", false)] {
            for released in [false, true] {
                let burst = Burst::named(name, |sources| {
                    sources.insert("child".into(), Ok(Some(meta::tests::empty_visual())));
                    for (name, visual) in graph::tests::endless_visuals() {
                        sources.insert(name.into(), Ok(Some(visual)));
                    }
                })?;
                burst.send(EffectCommand::Start {
                    transition: 0,
                    notify: false,
                });
                set_auto_destroy(burst.guid, released);
                let live = || {
                    scene(|scene| {
                        let instance = scene.instances.get(&burst.guid);
                        instance.is_some_and(|i| i.runtime.is_live())
                    })
                };
                burst.run(5);
                assert_eq!(live(), plays || !released, "{name} {released}");
                let failed = scene(|scene| scene.failed_starts.get(&burst.guid).cloned());
                assert_eq!(failed.is_some(), !plays && released);
                if let Some(reason) = failed {
                    ensure!(reason.contains("nobody could stop it"), "{reason}");
                }
                burst.run(30);
                assert_eq!(live(), !plays && !released, "{name} {released}");
                // A stop of an effect that was left out has nothing to do.
                burst.send(SOFT);
                burst.run(10);
                ensure!(!live());
                ensure!(burst.reader.unsupported_calls()?.is_empty());
            }
        }
        Ok(())
    }

    /// A script cannot tell the effect that was left out from one that ended.
    #[test]
    fn a_left_out_one_shot_effect_answers_like_one_that_ended() -> Result<()> {
        let answers = |name: &str| -> Result<_> {
            let burst = Burst::named(name, |sources| {
                sources.insert("child".into(), Ok(Some(meta::tests::empty_visual())));
                for (name, visual) in graph::tests::endless_visuals() {
                    sources.insert(name.into(), Ok(Some(visual)));
                }
            })?;
            let start = EffectCommand::Start {
                transition: 0,
                notify: false,
            };
            let pose = || {
                let readers = READERS.lock().unwrap();
                let world = &readers.active.as_ref().unwrap().world;
                world.world_pose(burst.guid).is_some()
            };
            let mut seen = Vec::new();
            for _ in 0..2 {
                burst.send(start);
                let (sprites, models, _) = particle_frame().context("frame")?;
                ensure!(sprites.is_empty() && models.is_empty(), "drawn too early");
                set_auto_destroy(burst.guid, true);
                burst.run(35);
                let (sprites, models, _) = particle_frame().context("frame")?;
                ensure!(sprites.is_empty() && models.is_empty());
                // A start of an effect that has not been stopped changes nothing.
                seen.push((
                    has_started(burst.guid),
                    transition(burst.guid, start),
                    pose(),
                ));
                seen.push((
                    transition(burst.guid, SOFT),
                    has_started(burst.guid),
                    pose(),
                ));
            }
            ensure!(burst.reader.unsupported_calls()?.is_empty());
            Ok((seen, super::super::destroy_dynamic(burst.guid)))
        };
        assert_eq!(answers("limited")?, answers("stuck")?);
        Ok(())
    }

    /// The live frame gives each visual its own clock and tells the scripts.
    #[cfg(native_stubs)]
    #[test]
    fn a_live_frame_reports_an_end_on_the_clock_of_the_visual() -> Result<()> {
        use crate::{game_time, script_events::take_effect_ends};
        struct Paused;
        impl Drop for Paused {
            fn drop(&mut self) {
                game_time::oh_saved_clock_stop();
                game_time::set_paused(false);
            }
        }
        let frames = |count| {
            for _ in 0..count {
                READERS.lock().unwrap().active.as_mut().unwrap().scene_clock =
                    std::time::Instant::now() - std::time::Duration::from_millis(500);
                super::super::process_sound_completions();
            }
            take_effect_ends()
        };
        for (flags, ends_on_pause) in [(0, false), (1 << 14, true)] {
            let burst = Burst::new(flags)?;
            let paused = Paused;
            game_time::set_paused(true);
            ensure!(game_time::oh_saved_clock_start(0) == 1);
            take_effect_ends();
            burst.send(NOTIFY);
            let expected = vec![burst.guid; usize::from(ends_on_pause)];
            assert_eq!(frames(12), expected, "{flags:#X}");
            // Without the live clock the scene follows the real one.
            drop(paused);
            let expected = vec![burst.guid; usize::from(!ends_on_pause)];
            assert_eq!(frames(12), expected, "{flags:#X}");
        }
        let burst = Burst::new(0)?;
        burst.hang_on_missing_bone();
        burst.send(NOTIFY);
        ensure!(frames(30).is_empty());
        let refused = burst.reader.unsupported_calls()?;
        assert_eq!(refused.get("Swarm_StartVisualEffect"), Some(&1));
        Ok(())
    }

    #[test]
    fn a_soft_stop_of_a_hidden_effect_is_hard() -> Result<()> {
        let burst = Burst::new(0)?;
        burst.send(NOTIFY);
        burst.run(5);
        burst.hide();
        burst.send(SOFT);
        ensure!(burst.run(45).is_empty());
        Ok(())
    }

    #[test]
    fn a_hard_start_is_accepted_and_ends_an_effect_of_limited_cycles() -> Result<()> {
        let hard = EffectCommand::Start {
            transition: 1,
            notify: true,
        };
        let burst = Burst::new(0)?;
        burst.send(hard);
        ensure!(has_started(burst.guid) == 1);
        assert_eq!(burst.run(2), [burst.guid], "its cycles are over");
        ensure!(burst.reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "uses the installed Swarm libraries and textures"]
    fn installed_robot_faces_are_drawn_after_a_hard_start() -> Result<()> {
        #[allow(unsafe_code)]
        extern "C" fn visit(
            _: *mut std::ffi::c_void,
            _: *const crate::particle_frame::ParticlePacketV1,
        ) {
        }
        for name in [
            "ep11RobotTimScreenNeutral_main",
            "ep11RobotTimScreenHappy_main",
            "ep11RobotPeteRomantic_main",
        ] {
            let face = Burst::named(name, |_| ())?;
            face.send(EffectCommand::Start {
                transition: 1,
                notify: false,
            });
            ensure!(face.reader.unsupported_calls()?.is_empty(), "{name}");
            for steps in [1, 50] {
                ensure!(face.run(steps).is_empty(), "{name}");
                let drawn = openhood_visit_particle_frame_v1(Some(visit), std::ptr::null_mut());
                ensure!(drawn > 0, "{name}: nothing drawn");
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "uses the installed Swarm libraries, textures and sound"]
    fn installed_effects_that_scripts_wait_for_report_one_end() -> Result<()> {
        for name in [
            "lifetimeHappinessFx",
            "ep1VisaChina1Fx",
            "ep1VisaEgypt2Fx",
            "ep1VisaParis3Fx",
            "ep9ScienceGroupRainingJems_main",
        ] {
            let effect = Burst::named(name, |_| ())?;
            effect.send(NOTIFY);
            ensure!(effect.reader.unsupported_calls()?.is_empty(), "{name}");
            let end = (1..=600).find(|_| !effect.run(1).is_empty());
            eprintln!("{name}: ends after {end:?} tenths");
            ensure!(end.is_some(), "{name}");
            ensure!(effect.run(100).is_empty(), "{name}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed base Swarm library and audio"]
    #[allow(unsafe_code)]
    fn installed_beetle_frame_visits_models_and_masks_after_unlocking() -> Result<()> {
        use crate::particle_frame::{ParticleModelPacketV1, ParticlePacketV4};
        use std::ffi::c_void;
        let _fixture = super::super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _reader = super::super::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            7,
            vec![],
            HashMap::new(),
            None,
        )?;
        ensure!(openhood_set_swarm_view_v1(0., 0., -4., 0., 0., 1.) == 1);
        let guid = create(Some("beetleLightFree".into()));
        set_frame(guid, [0.; 3], [0., 0., 1.], [0., 1., 0.]);
        ensure!(
            transition(
                guid,
                EffectCommand::Start {
                    transition: 0,
                    notify: false
                }
            ) == 1
        );
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().context("active reader")?;
            for _ in 0..360 {
                reader
                    .particle_scene
                    .advance(1. / 30., &reader.world, &mut reader.sounds, &|_| Some(0));
            }
        }
        extern "C" fn model(ctx: *mut c_void, packet: *const ParticleModelPacketV1, time: f32) {
            // SAFETY: the fixture lends the counts and the visit lends a live packet.
            let (counts, p) = unsafe { (&mut *ctx.cast::<[isize; 2]>(), &*packet) };
            if p.model_type == oh_formats::types::MODL
                && time.is_finite()
                && has_started(p.owner) == 1
            {
                counts[0] += 1;
            }
        }
        extern "C" fn sprite(ctx: *mut c_void, packet: *const ParticlePacketV4) {
            // SAFETY: both pointers live through this synchronous call.
            let (counts, p) =
                unsafe { (&mut *ctx.cast::<[isize; 2]>(), &(*packet).base.base.base) };
            if p.flags == 0x80 && !p.pixels.is_null() && has_started(p.owner) == 1 {
                counts[1] += 1;
            }
        }
        let mut counts = [0isize; 2];
        let context = std::ptr::from_mut(&mut counts).cast();
        let total = openhood_visit_particle_frame_v5(Some(sprite), Some(model), context);
        assert!(counts[0] > 0 && counts[1] > 0);
        assert_eq!(total, counts[0] + counts[1]);
        let masks = counts[1];
        assert_eq!(
            openhood_visit_particle_frame_v4(Some(sprite), context),
            masks
        );
        assert_eq!(counts[1], masks * 2);
        Ok(())
    }

    #[test]
    #[ignore = "uses the installed Swarm library, textures and sound"]
    fn installed_auto_destroy_keeps_a_burst_alive_until_its_last_frame() -> Result<()> {
        let _fixture = super::super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _reader = super::super::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            7,
            vec![],
            HashMap::new(),
            None,
        )?;
        ensure!(openhood_set_swarm_view_v1(0., 0., -4., 0., 0., 1.) == 1);
        let start = EffectCommand::Start {
            transition: 0,
            notify: false,
        };
        let guid = create(Some("ep4MemoriesUnhappyFx".into()));
        set_frame(guid, [0.; 3], [0., 0., 1.], [0., 1., 0.]);
        ensure!(transition(guid, start) == 1);
        set_auto_destroy(guid, true);
        ensure!(has_started(guid) == 1);
        ensure!(super::super::destroy_dynamic(guid) == Some(false));
        ensure!(has_started(guid) == 0);
        let mut layers = HashSet::new();
        for _ in 0..600 {
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                reader
                    .particle_scene
                    .advance(1. / 60., &reader.world, &mut reader.sounds, &|_| Some(0));
                reader.sounds.render(&mut [[0.; 2]; 800]);
                if !reader.particle_scene.instances.contains_key(&guid) {
                    ensure!(layers.is_superset(&HashSet::from([0, 1, 3])));
                    return Ok(());
                }
            }
            let (packets, _, incomplete) = particle_frame().context("frame")?;
            ensure!(!incomplete);
            ensure!(packets.windows(2).all(|pair| pair[0].2 <= pair[1].2));
            layers.extend(packets.iter().map(|(p, ..)| p.base.base.base.layer));
        }
        bail!("unowned burst did not expire")
    }

    #[test]
    #[ignore = "uses mounted original Swarm library and textures"]
    fn installed_effect_reaches_the_frame_visitor_and_disposes() -> Result<()> {
        use crate::particle_frame::ParticlePacketV1;
        let _reader = super::super::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            Vec::new(),
            7,
            Vec::new(),
            HashMap::new(),
            None,
        )?;
        let guid = create(Some("ep2JunkPileTwinkleSmall".to_owned()));
        ensure!(openhood_set_swarm_view_v1(32., 4., -19., 0., 0., 1.) == 1);
        ensure!(guid != 0 && has_started(guid) == 0);
        set_frame(guid, [32., 4., -19.], [0., 0., 1.], [0., 1., 0.]);
        ensure!(
            transition(
                guid,
                EffectCommand::Start {
                    transition: 0,
                    notify: false
                }
            ) == 1
        );
        {
            let mut readers = READERS
                .lock()
                .map_err(|_| anyhow::anyhow!("poisoned reader"))?;
            let reader = readers.active.as_mut().context("active reader")?;
            for _ in 0..120 {
                reader
                    .particle_scene
                    .advance(1. / 60., &reader.world, &mut reader.sounds, &|_| Some(0));
            }
        }
        #[allow(unsafe_code)]
        extern "C" fn visit(context: *mut std::ffi::c_void, packet: *const ParticlePacketV1) {
            // The test owns the bool and the exporter keeps the borrowed packet/pixels live.
            let (ok, p) = unsafe { (&mut *context.cast::<bool>(), &*packet) };
            *ok &= p.primary == 0x794456948D5D8EF7
                && p.texture_type == oh_formats::types::DDS
                && p.pixel_bytes == p.width as usize * p.height as usize * 4
                && p.pixel_bytes > 0
                && !p.pixels.is_null()
                && (p.position[0] - 32.).abs() < 5.
                && has_started(p.owner) == 1;
        }
        let mut ok = true;
        let ctx = std::ptr::from_mut(&mut ok).cast();
        let count = openhood_visit_particle_frame_v1(Some(visit), ctx);
        ensure!(count > 0 && ok);
        #[allow(unsafe_code)]
        extern "C" fn visit_v2(
            context: *mut std::ffi::c_void,
            packet: *const crate::particle_frame::ParticlePacketV2,
        ) {
            // Both visitors borrow the same texture while the snapshot is alive.
            let packet = unsafe { &*packet };
            visit(context, &packet.base);
            let ok = unsafe { &mut *context.cast::<bool>() };
            *ok &= packet.align_mode == 0
                && packet.velocity == [0.; 3]
                && packet.velocity_stretch == 0.;
        }
        ensure!(openhood_visit_particle_frame_v2(Some(visit_v2), ctx) == count && ok);
        #[allow(unsafe_code)]
        extern "C" fn visit_v3(
            context: *mut std::ffi::c_void,
            packet: *const crate::particle_frame::ParticlePacketV3,
        ) {
            // SAFETY: as for V2 above, the packet and context live through the visit.
            let (packet, ok) = unsafe { (&*packet, &mut *context.cast::<bool>()) };
            *ok &= packet.attached_to == 0;
            visit_v2(context, &packet.base);
        }
        ensure!(openhood_visit_particle_frame_v3(Some(visit_v3), ctx) == count && ok);
        #[allow(unsafe_code)]
        extern "C" fn visit_v4(
            context: *mut std::ffi::c_void,
            packet: *const crate::particle_frame::ParticlePacketV4,
        ) {
            // SAFETY: The packet and the context are borrowed for this call.
            let (packet, ok) = unsafe { (&*packet, &mut *context.cast::<bool>()) };
            *ok &= packet.ribbon == 0;
            visit_v3(context, &packet.base);
        }
        ensure!(openhood_visit_particle_frame_v4(Some(visit_v4), ctx) == count && ok);
        let set = {
            let (frame, _, _) = particle_frame().context("missing test frame")?;
            let (sprite, source, ..) = frame.first().context("missing test sprite")?;
            let primary = sprite.base.base.base.primary;
            source
                .effect
                .emitters
                .iter()
                .find(|e| e.draw.primary == primary)
                .context("missing test emitter")?
                .override_set
        };
        // Supply a synthetic reference. No install-specific texture hash or
        // package bytes are needed to test forwarding and ownership.
        ensure!(textures::set(guid, &[(718, i32::from(set), 39)]) == 1);
        #[allow(unsafe_code)]
        extern "C" fn sprite_v6(
            context: *mut std::ffi::c_void,
            packet: *const crate::particle_frame::ParticlePacketV4,
            image: *const crate::particle_frame::ParticleImageV1,
        ) {
            // SAFETY: the snapshot borrows both descriptors synchronously.
            let (packet, image, ok) =
                unsafe { (&*packet, image.as_ref(), &mut *context.cast::<bool>()) };
            *ok &= has_started(packet.base.base.base.owner) == 1
                && image.is_some_and(|i| {
                    i.image.key.instance == 718
                        && i.image.key.group == 39
                        && i.bytes.is_null()
                        && i.len == 0
                });
        }
        extern "C" fn no_models(
            _: *mut std::ffi::c_void,
            _: *const crate::particle_frame::ParticleModelPacketV1,
            _: f32,
        ) {
        }
        ensure!(
            openhood_visit_particle_frame_v6(Some(sprite_v6), Some(no_models), ctx) == count && ok
        );
        ensure!(parameters::integers(guid, 6, Some(Some(vec![-27]))) == 1);
        #[allow(unsafe_code)]
        extern "C" fn sprite_v7(
            context: *mut std::ffi::c_void,
            packet: *const crate::particle_frame::ParticlePacketV4,
            image: *const crate::particle_frame::ParticleImageV1,
            batch_id: i32,
        ) {
            sprite_v6(context, packet, image);
            // SAFETY: the synchronous visitor still owns the test flag.
            let ok = unsafe { &mut *context.cast::<bool>() };
            *ok &= batch_id == -27;
        }
        extern "C" fn no_mosaics(_: *mut std::ffi::c_void, _: u64) {}
        ensure!(
            openhood_visit_particle_frame_v7(
                Some(sprite_v7),
                Some(no_models),
                Some(no_mosaics),
                ctx
            ) == count
                && ok
        );
        ensure!(openhood_visit_particle_frame_v1(Some(visit), ctx) == count && ok);
        ensure!(transition(guid, EffectCommand::Stop { transition: 1 }) == 1);
        ensure!(openhood_visit_particle_frame_v1(Some(visit), ctx) == 0);
        ensure!(super::super::destroy_dynamic(guid) == Some(false));
        ensure!(textures::set(guid, &[(711, i32::from(set), 4)]) == 0);
        ensure!(!READERS
            .lock()
            .map_err(|_| anyhow::anyhow!("reader lock"))?
            .active
            .as_ref()
            .context("active reader")?
            .particle_scene
            .textures
            .contains_key(&guid));
        ensure!(
            transition(
                guid,
                EffectCommand::Start {
                    transition: 0,
                    notify: false
                }
            ) == 0
        );
        Ok(())
    }
}
