use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, LazyLock, Mutex},
};

use anyhow::{bail, ensure, Context, Result};
use oh_assets::swarm::{load_particle_effect, LoadedParticleEffect};
use oh_world::{
    native_objects::NativeObjects,
    particles::{ParticleEffectRuntime, ParticleRandom},
};

use oh_world::native_objects::{
    appearance::Appearance,
    effect::{Effect, EffectCommand},
};

use super::{stage_object, READERS};

/// Steam stores one pair of static managed method names for callback kind zero.
static FINISHED: Mutex<Option<(String, String)>> = Mutex::new(None);
static PARTICLE_RANDOM: LazyLock<Mutex<ParticleRandom>> = LazyLock::new(|| {
    Mutex::new(ParticleRandom::new(
        crate::random::configured_seed().unwrap_or(0),
    ))
});

pub(crate) fn register(kind: u32, class: Option<String>, method: Option<String>) {
    if kind == 0 {
        if let Ok(mut finished) = FINISHED.lock() {
            *finished = class.zip(method);
        }
    }
}

pub(crate) fn create(name: Option<String>) -> u64 {
    let Some(name) = name else { return 0 };
    let effect = Effect::new(name);
    let Ok(object) = stage_object(
        effect.object_key(),
        None,
        None,
        true,
        Appearance::from_catalog(false, true),
    ) else {
        return 0;
    };
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers
        .active
        .as_mut()
        .filter(|r| r.handle == object.reader)
    else {
        return 0;
    };
    if !reader.world.insert_effect(object.guid, effect) {
        return 0;
    }
    let Some(dynamic) = reader.dynamic.get_mut(&object.guid) else {
        return 0;
    };
    dynamic.published = true;
    object.guid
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

pub(crate) fn transition(guid: u64, command: EffectCommand) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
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
            let Some(effect) = reader.world.effect(guid) else {
                return 0;
            };
            let name = &effect.name;
            let result = reader.particle_scene.apply(guid, name, command);
            if let Err(error) = result {
                if super::INITIALIZING_READER.load(std::sync::atomic::Ordering::Acquire)
                    == reader.handle
                {
                    eprintln!("{entry}({guid:#018X}, {name}): {error:#}");
                    *reader.unimplemented.entry(entry).or_default() += 1;
                }
            }
            1
        }
    }
}

struct Instance {
    source: Arc<LoadedParticleEffect>,
    runtime: ParticleEffectRuntime,
}

#[derive(Default)]
pub(super) struct Scene {
    instances: BTreeMap<u64, Instance>,
    sources: HashMap<String, Result<Arc<LoadedParticleEffect>, String>>,
}

impl Scene {
    fn apply(&mut self, guid: u64, name: &str, command: EffectCommand) -> Result<()> {
        if name.is_empty() {
            return Ok(());
        }
        match command {
            EffectCommand::Start {
                transition: 0,
                notify: false,
            } => {
                if let std::collections::btree_map::Entry::Vacant(slot) = self.instances.entry(guid)
                {
                    let source = self
                        .sources
                        .entry(name.to_ascii_lowercase())
                        .or_insert_with(|| {
                            crate::resources::player_vfs()
                                .and_then(|vfs| load_particle_effect(vfs, name))
                                .and_then(|source| source.context("missing Swarm effect"))
                                .map(Arc::new)
                                .map_err(|error| format!("{error:#}"))
                        })
                        .as_ref()
                        .map_err(|error| anyhow::anyhow!("{error}"))?
                        .clone();
                    let runtime = ParticleEffectRuntime::new(source.effect.clone())?;
                    slot.insert(Instance { source, runtime });
                }
                if let Some(instance) = self.instances.get_mut(&guid) {
                    instance.runtime.start();
                }
            }
            EffectCommand::Stop { transition } => {
                ensure!(
                    matches!(transition, 0 | 1),
                    "unhandled stop transition {transition}"
                );
                self.instances
                    .get_mut(&guid)
                    .context("unresolved particle instance")?
                    .runtime
                    .stop(transition == 1);
            }
            _ => bail!("unhandled particle transition {command:?}"),
        }
        Ok(())
    }

    pub(super) fn remove(&mut self, guid: u64) {
        self.instances.remove(&guid);
    }

    pub(super) fn advance(&mut self, seconds: f32, world: &NativeObjects) {
        const IDENTITY: [[f32; 4]; 3] = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
        let mut random = PARTICLE_RANDOM
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (&guid, instance) in &mut self.instances {
            if let Some(pose) = world.world_pose(guid) {
                if let Err(error) =
                    instance
                        .runtime
                        .advance(seconds, pose.transform_affine(IDENTITY), &mut random)
                {
                    eprintln!("Swarm frame for {guid:#018X}: {error:#}");
                }
            }
        }
    }
}

/// Visits a stable frame even if a callback reenters the DLL or drops the reader.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn openhood_visit_particle_frame_v1(
    visit: Option<crate::particle_frame::ParticleVisitorV1>,
    context: *mut std::ffi::c_void,
) -> isize {
    use crate::particle_frame::ParticlePacketV1;
    let Some(visit) = visit else { return -1 };
    let mut snapshot = Vec::new();
    let mut incomplete = false;
    {
        let Ok(readers) = READERS.lock() else {
            return -1;
        };
        let Some(reader) = readers.active.as_ref() else {
            return -1;
        };
        for (&guid, instance) in &reader.particle_scene.instances {
            if reader.world.effect(guid).is_some_and(Effect::started)
                && reader.world.world_pose(guid).is_none()
            {
                incomplete = true;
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
            for particle in instance.runtime.drawables() {
                let draw = particle.draw;
                let Some(texture) = instance.source.textures.get(&draw.primary) else {
                    return -1;
                };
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
                snapshot.push((packet, Arc::clone(&instance.source)));
            }
        }
    }
    for (packet, _keep_textures_alive) in &snapshot {
        visit(context, packet);
    }
    if incomplete {
        -2
    } else {
        snapshot.len() as isize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                reader.particle_scene.advance(1. / 60., &reader.world);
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
        ensure!(openhood_visit_particle_frame_v1(Some(visit), ctx) > 0 && ok);
        ensure!(transition(guid, EffectCommand::Stop { transition: 1 }) == 1);
        ensure!(openhood_visit_particle_frame_v1(Some(visit), ctx) == 0);
        ensure!(super::super::destroy_dynamic(guid) == Some(false));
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
