//! Detached SimBuilder assemblies. The live model survives while a newer
//! request resolves. Only the latest request may publish into a builder.
use std::{ffi::c_void, sync::Arc};

use anyhow::{Context, Result};
use oh_assets::{
    character_assembly::{self, CharacterRequest},
    game_character, AssetServer,
};
use oh_dbpf::Tgi;
use oh_formats::{
    casp::{self, Role},
    sim_presets, types,
};
use oh_vfs::Vfs;

use super::{
    cache::Snapshot,
    part_cache::{self, Request},
    with, Builder,
};
use crate::{
    resource_handle,
    sim_models::{swap, Model},
    tasks,
    windows::scene,
};

const GEOMETRY: u32 = 0x400;
const RIG: u32 = 0x2000;

#[derive(Default)]
pub(super) struct Pipeline {
    lod: u8,
    work: Option<Work>,
    active: Option<Arc<Model>>,
    owner: u32,
    send_to_scene: bool,
    handle: u32,
}

struct Work {
    token: Arc<()>,
    changes: u32,
    waiting: Option<Box<Waiting>>,
}

struct Waiting {
    server: Arc<AssetServer>,
    frame_handle: u32,
    character: game_character::GameCharacter,
    pose: Option<Arc<super::bones::Pose>>,
    outfit_bytes: Vec<u8>,
    dependencies: Vec<Request>,
    geometry: CharacterRequest,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.release_handle();
    }
}

impl Pipeline {
    pub(super) fn animation_target(&self) -> (u32, Option<u32>) {
        let flags = self
            .active
            .as_ref()
            .map(|model| model.character.outfit.appearance.age_gender_species());
        (self.owner, flags)
    }

    pub(super) fn pending(&self) -> bool {
        self.work.is_some()
    }

    fn release_handle(&mut self) {
        if self.handle != 0 {
            resource_handle::release(std::mem::take(&mut self.handle));
        }
    }

    fn publish(&mut self, model: Option<Arc<Model>>, changes: u32) {
        if changes & GEOMETRY != 0 || model.is_none() {
            self.release_handle();
        }
        self.active = model;
    }
}

pub(super) fn pose(b: &Builder) -> Option<Arc<super::bones::Pose>> {
    b.model
        .work
        .as_ref()
        .and_then(|job| job.waiting.as_ref())
        .and_then(|waiting| waiting.pose.clone())
        .or_else(|| b.model.active.as_ref()?.pose.clone())
}

/// The builder owns the handle. A scene assignment pins the result
/// independently, so it can outlive the builder or a geometry rebuild.
pub(crate) fn lookup(handle: u32) -> Option<Arc<Model>> {
    if handle == 0 {
        return None;
    }
    super::BUILDERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .values()
        .find(|b| b.model.handle == handle)
        .and_then(|b| b.model.active.clone())
}

pub(crate) fn get_handle(handle: u32) -> u32 {
    with(handle, |b| {
        if b.model.active.is_some() && b.model.handle == 0 {
            b.model.handle = resource_handle::allocate();
        }
        b.model.handle
    })
}

// The canonical CASP supplies the category and any unassigned texture
// channels. Explicit compositor bindings always win over packaged defaults.
fn resolve_parts(vfs: &Vfs, snapshot: &mut Snapshot) {
    snapshot.parts.retain_mut(|part| {
        part.key.group &= 0xff00_0000;
        let Some(resource) = vfs.get(&part.key) else {
            return false;
        };
        let Ok(bytes) = vfs.read(&resource) else {
            return false;
        };
        let Ok(casp) = casp::parse(&bytes) else {
            return false;
        };
        part.category = casp.category.0;
        for (channel, role) in [Role::Diffuse, Role::Specular].into_iter().enumerate() {
            let keys = casp.links.iter().filter(|link| link.role == role);
            for (atlas, link) in part.materials.iter_mut().zip(keys) {
                if let Some(key) = link.target.filter(|_| atlas[channel].type_id == 0) {
                    atlas[channel] = key;
                }
            }
        }
        true
    });
}

impl Waiting {
    fn new(handle: u32, server: Arc<AssetServer>, lod: u8, mut snapshot: Snapshot) -> Result<Self> {
        resolve_parts(server.vfs(), &mut snapshot);
        let outfit_bytes = snapshot.outfit().encode()?;
        let outfit = sim_presets::parse_simo(&outfit_bytes)?;
        let frame_handle = swap::next_frame_handle();
        // Local identity for the frame visitor. No transient outfit is
        // registered with the installed resources or the saved world.
        let key = Tgi {
            type_id: types::SIMO,
            group: 0,
            instance: (u64::from(handle) << 32) | u64::from(frame_handle),
        };
        let character = game_character::from_outfit(server.vfs(), key, outfit)?;
        let pose = super::bones::build(server.vfs(), &character).map(Arc::new);
        let dependencies = character
            .spec
            .parts
            .iter()
            .map(|part| Request::start(&server, part.key))
            .collect::<Result<Vec<_>>>()?;
        let geometry = character_assembly::request_builder(&server, &character.spec, lod)?;
        Ok(Self {
            server,
            frame_handle,
            character,
            pose,
            outfit_bytes,
            dependencies,
            geometry,
        })
    }

    fn loading(&mut self) -> bool {
        let mut loading = self.geometry.is_pending();
        for part in &mut self.dependencies {
            loading |= !part.complete(&self.server);
        }
        loading
    }

    fn finish(self, picking: &mut super::picking::State, geometry: bool) -> Option<Arc<Model>> {
        let scene = self.geometry.scene()?;
        scene.bounds?;
        let material = picking.prepare(
            self.character
                .outfit
                .parts
                .iter()
                .filter_map(|part| part.category),
            geometry,
        );
        Some(Arc::new(Model {
            frame_handle: self.frame_handle,
            outfit_bytes: self.outfit_bytes.into(),
            character: Arc::new(self.character),
            pose: self.pose,
            cas_material: Some(material),
            scene: Arc::new(scene),
        }))
    }
}

fn begin(handle: u32, lod: u8, server: Arc<AssetServer>) -> Result<()> {
    let token = Arc::new(());
    let Some(snapshot) = with(handle, |b| {
        b.ensure_cache(server.clone());
        b.model.lod = lod;
        if b.dirty == 0 {
            return None;
        }
        let mut changes = std::mem::take(&mut b.dirty);
        if let Some(previous) = b.model.work.take() {
            changes |= previous.changes;
        }
        b.dirty_atlases = [0; 2];
        b.model.work = Some(Work {
            token: token.clone(),
            changes,
            waiting: None,
        });
        Some(Snapshot::capture(b, u64::MAX))
    }) else {
        return Ok(());
    };
    let prepared = snapshot.and_then(|snapshot| Waiting::new(handle, server, lod, snapshot));
    // No builder lock while resolving CASP, opening an outfit or reading
    // its templates. A concurrent free or restart invalidates this token.
    with(handle, |b| {
        let Some(work) = b
            .model
            .work
            .as_mut()
            .filter(|w| Arc::ptr_eq(&w.token, &token))
        else {
            return None;
        };
        match prepared {
            Ok(job) => {
                work.waiting = Some(Box::new(job));
                None
            }
            Err(error) => {
                let changes = work.changes;
                b.model.work = None;
                if changes & GEOMETRY != 0 {
                    b.model.publish(None, changes);
                }
                Some(Err(error))
            }
        }
    })
    .unwrap_or(Ok(()))
}

pub(crate) fn attach(handle: u32, guid: u64) {
    if !super::is_live(handle) {
        return;
    }
    let Some(owner) = crate::saved_native_reader::cas_scene::attach(guid) else {
        return;
    };
    with(handle, |b| {
        if (b.model.owner, b.object_id) != (owner, guid) {
            b.animation.detach();
        }
        b.object_id = guid;
        b.model.owner = owner;
    });
    apply_deltas(handle);
}

pub(crate) fn apply_deltas(handle: u32) {
    let Some((owner, guid)) = with(handle, |b| {
        (b.object_id != 0).then_some((b.model.owner, b.object_id))
    }) else {
        return;
    };
    if let Some(pose) = super::bones::get(handle) {
        crate::saved_native_reader::cas_scene::present(owner, guid, None, Some(pose));
    }
}

fn publish_attached(handle: u32) {
    let ready = with(handle, |b| {
        if !std::mem::take(&mut b.model.send_to_scene) || b.object_id == 0 {
            return None;
        }
        let model = b.model.active.clone()?;
        Some((b.model.owner, b.object_id, model))
    });
    if let Some((owner, guid, model)) = ready {
        let pose = model.pose.clone();
        crate::saved_native_reader::cas_scene::present(owner, guid, Some(model), pose);
    }
}

fn step(b: &mut Builder) -> bool {
    let Some(work) = b.model.work.as_mut() else {
        return false;
    };
    let Some(waiting) = work.waiting.as_mut() else {
        return true;
    };
    if waiting.loading() {
        return true;
    }
    let changes = work.changes;
    let model = work
        .waiting
        .take()
        .expect("ready")
        .finish(&mut b.picking, changes & GEOMETRY != 0);
    b.model.work = None;
    if model.is_some() && changes & RIG != 0 {
        b.animation = super::animation::Phase::Pending;
    }
    b.model.send_to_scene = b.object_id != 0 && model.is_some();
    b.model.publish(model, changes);
    b.dirty != 0
}

static TIME_SLICING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub(crate) fn time_slicing(value: bool) {
    TIME_SLICING.store(value, std::sync::atomic::Ordering::Relaxed);
}

/// Poll submitted work only. A dirty builder without a request must not
/// trigger a build, and a completed job must not wait for script acceptance.
pub(crate) fn service_pending(textures_only: bool) -> bool {
    let mut builders = super::BUILDERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut pending = false;
    for builder in builders.values_mut() {
        if let Some(cache) = builder.part_cache.as_mut() {
            pending |= cache.pending(textures_only);
        }
        if let Some(work) = builder.model.work.as_mut() {
            if let Some(job) = work.waiting.as_mut() {
                if textures_only {
                    for request in &mut job.dependencies {
                        pending |= !request.textures_ready(&job.server);
                    }
                } else {
                    pending |= job.loading();
                }
            } else {
                pending = true;
            }
        }
    }
    pending
}

fn advance(handle: u32, lod: Option<u8>) -> Result<bool> {
    let Some((server, previous, pending, dirty)) = with(handle, |b| {
        Some((
            b.part_cache.as_ref().map(|c| c.server()),
            b.model.lod,
            b.model.pending(),
            b.dirty != 0,
        ))
    }) else {
        return Ok(false);
    };
    if lod.is_some() || (!pending && (dirty || server.is_none())) {
        let server = match server {
            Some(server) => server,
            None => part_cache::shared_server().context("open CAS builder assets")?,
        };
        begin(handle, lod.unwrap_or(previous), server)?;
    }
    // The service's default slice is five milliseconds. Process advances
    // one stage. With slicing off Build can wait for all submitted inputs.
    let started = std::time::Instant::now();
    loop {
        if !with(handle, step) {
            publish_attached(handle);
            return Ok(false);
        }
        if lod.is_none()
            || (TIME_SLICING.load(std::sync::atomic::Ordering::Relaxed)
                && started.elapsed() >= std::time::Duration::from_millis(5))
        {
            return Ok(true);
        }
        std::thread::yield_now();
    }
}

fn invoke(handle: u32, lod: Option<u8>, callback: *mut c_void, entry: &'static str) {
    let task = tasks::oh_task_current();
    let run = || advance(handle, lod);
    let result = if task == 0 {
        Some(run())
    } else {
        tasks::external(run)
    };
    let Some(result) = result else {
        return;
    };
    let more = result.unwrap_or_else(|error| {
        eprintln!("{entry}({handle:08X}): {error:#}");
        false
    });
    scene::deliver_result(callback, task, lod.is_none() && more, entry);
}

pub(crate) fn build(handle: u32, lod: i32, callback: *mut c_void) {
    invoke(
        handle,
        Some((lod as u32).min(3) as u8),
        callback,
        "CASUtils_SimBuilderBuildModelImpl",
    );
}

pub(crate) fn process(handle: u32, callback: *mut c_void) {
    invoke(
        handle,
        None,
        callback,
        "CASUtils_SimBuilderProcessModelImpl",
    );
}

#[cfg(test)]
mod tests;
