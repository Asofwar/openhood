//! The saved-scene worker owns a single GPU at a time. Keep composed maps across
//! lot changes and release them with that GPU.
use std::{
    cell::RefCell,
    collections::VecDeque,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
};

use oh_assets::{character_assembly, game_character, AssetServer};
use oh_render::character_material::{ComposedMaterial, MaterialSlot};
use oh_vfs::GameInstall;

use super::{
    materials::{Appearance, Colors, Material},
    *,
};
use crate::saved_scene::{
    finish_gpu_work, SavedSceneRenderer, SceneRequest, ASSET_BUDGET, REQUESTS,
};

static PENDING: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

pub(in crate::saved_scene) enum Request {
    Build(Tgi, Arc<[u8]>),
    Generate(mpsc::Sender<bool>),
}

impl Drop for Request {
    fn drop(&mut self) {
        // Also accounts for a dropped receiver, failed send or worker panic.
        PENDING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// # Safety
/// During a build, bytes must point to len readable bytes until this call returns.
pub(in crate::saved_scene) unsafe extern "system" fn produce(
    operation: u32,
    key: abi::SimKeyV1,
    bytes: *const u8,
    len: usize,
) -> i32 {
    catch_unwind(|| {
        if operation == abi::TCC_PENDING {
            return i32::from(PENDING.load(Ordering::Acquire) != 0);
        }
        let Some(sender) = REQUESTS
            .lock()
            .ok()
            .and_then(|active| active.as_ref().map(|requests| requests.sender.clone()))
        else {
            return -1;
        };
        let submit = |request| {
            PENDING.fetch_add(1, Ordering::AcqRel);
            sender.send(SceneRequest::CasTextures(request)).is_ok()
        };
        match operation {
            abi::TCC_BUILD => {
                let Some(key) = key
                    .key()
                    .filter(|key| key.type_id == oh_formats::types::SIMO)
                else {
                    return 0;
                };
                if bytes.is_null() || len == 0 || len > isize::MAX as usize {
                    return 0;
                }
                // SAFETY: The synchronous caller lends the immutable SIMO. Only
                // this owned copy can outlive the return to ScriptCore.
                let snapshot = Arc::from(unsafe { std::slice::from_raw_parts(bytes, len) });
                i32::from(submit(Request::Build(key, snapshot)))
            }
            abi::TCC_GENERATE => {
                let (reply, result) = mpsc::channel();
                if !submit(Request::Generate(reply)) {
                    return -1;
                }
                result.recv().map(i32::from).unwrap_or(-1)
            }
            _ => -1,
        }
    })
    .unwrap_or(-1)
}

impl Request {
    pub(in crate::saved_scene) fn execute(
        self,
        renderer: Result<&mut SavedSceneRenderer>,
        game: &Path,
        active: u64,
    ) {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let renderer = renderer?;
            let gpu = (&renderer.device, &renderer.queue);
            CACHE.with(|state| {
                let mut cache = state.borrow_mut();
                match &self {
                    Self::Build(key, bytes) => {
                        let lot = renderer
                            .lots
                            .get(&active)
                            .map(|(_, lot, _)| lot.character_assets());
                        cache.build(game, lot, *key, bytes, gpu)
                    }
                    Self::Generate(_) => cache.generate(gpu),
                }
            })
        }))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("CAS texture compositor panicked")));
        if let Err(error) = &result {
            eprintln!("CAS texture compositor: {error:#}");
        }
        match &self {
            Self::Build(_, _) if result.is_err() => {
                CACHE.with(|state| state.borrow_mut().failed = true);
            }
            Self::Generate(reply) => {
                let failed = CACHE.with(|state| std::mem::take(&mut state.borrow_mut().failed));
                let _ = reply.send(result.is_ok() && !failed);
            }
            _ => {}
        }
    }
}

type Levels = Vec<Arc<ComposedMaterial>>;

struct Entry {
    key: Tgi,
    bytes: Arc<[u8]>,
    materials: Vec<Material>,
    slots: Vec<MaterialSlot>,
    maps: Vec<Levels>,
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<Entry>,
    colors: Option<Compositor>,
    fallback: Option<AssetServer>,
    failed: bool,
}

fn checked<T>(device: &wgpu::Device, operation: impl FnOnce() -> Result<T>) -> Result<T> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = operation();
    finish_gpu_work(device, scope)?;
    result
}

fn prepare(server: &AssetServer, key: Tgi, bytes: &Arc<[u8]>) -> Result<Appearance> {
    let vfs = server.vfs();
    let outfit = oh_formats::sim_presets::parse_simo(bytes)?;
    let character = game_character::from_outfit(vfs, key, outfit)?;
    let selected = character_assembly::request_installed(server, &character.spec)?;
    while selected.is_pending() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let scene = selected
        .scene()
        .context("CAS texture assembly did not finish")?;
    let materials = abi::with_model(&character, bytes, &scene, None, vfs, |data| {
        // SAFETY: with_model lends these streams for this callback. Retain only
        // the selected material keys, without extending a mesh or rig lifetime.
        let streams = unsafe { model::slice(&data.meshes)? };
        streams
            .iter()
            .map(Material::from_stream)
            .collect::<Result<Vec<_>>>()
    })??;
    Ok(Appearance {
        character,
        bytes: bytes.clone(),
        materials,
    })
}

impl Cache {
    fn build(
        &mut self,
        game: &Path,
        lot: Option<&AssetServer>,
        key: Tgi,
        bytes: &Arc<[u8]>,
        gpu: Gpu<'_>,
    ) -> Result<()> {
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.key == key && entry.bytes == *bytes)
        {
            if let Some(hit) = self.entries.remove(index) {
                self.entries.push_back(hit);
            }
            return Ok(());
        }
        // A SimService call can precede the first lot frame. Use the same
        // mounted installation until the renderer has an active lot.
        let server = if let Some(server) = lot {
            self.fallback = None;
            server
        } else {
            if self.fallback.is_none() {
                let install = GameInstall::discover_with_user_content(game, None)?;
                let vfs = Vfs::new(install.sources().to_vec())?;
                let mut server = AssetServer::new(vfs, 2, ASSET_BUDGET)?;
                character_assembly::register(&mut server)?;
                self.fallback = Some(server);
            }
            self.fallback.as_ref().context("missing CAS assets")?
        };
        let appearance = prepare(server, key, bytes)?;
        let colors = self
            .colors
            .get_or_insert_with(|| Compositor::new(gpu.0, ASSET_BUDGET));
        // Leave room for source layers, the intermediate target and reduced
        // levels. Maps retained by a bound actor still count against the budget.
        while colors.resident_bytes() > ASSET_BUDGET / 2 && !self.entries.is_empty() {
            self.entries.pop_front();
        }
        let composed = checked(gpu.0, || appearance.compose(server.vfs(), gpu, colors))?;
        if !composed.maps.is_empty() {
            self.entries.push_back(Entry {
                key,
                bytes: bytes.clone(),
                materials: appearance.materials,
                slots: composed.slots,
                maps: composed
                    .maps
                    .into_iter()
                    .map(|texture| vec![texture])
                    .collect(),
            });
        }
        Ok(())
    }

    fn generate(&mut self, gpu: Gpu<'_>) -> Result<()> {
        let Some(colors) = &self.colors else {
            return Ok(());
        };
        for entry in &mut self.entries {
            // Publish a complete set only after validating every submission.
            let mut maps = entry.maps.clone();
            checked(gpu.0, || {
                for levels in &mut maps {
                    while let Some(last) = levels.last() {
                        if edge(last) <= 128 {
                            break;
                        }
                        let next = colors.downsample(gpu.0, gpu.1, last)?;
                        levels.push(Arc::new(next));
                    }
                }
                Ok(())
            })?;
            entry.maps = maps;
        }
        Ok(())
    }
}

fn edge(material: &ComposedMaterial) -> u32 {
    let texture = material.texture();
    texture.width().max(texture.height())
}

fn select<T>(levels: &[T], extent: [u32; 2], edge: impl Fn(&T) -> u32) -> Option<&T> {
    let size = extent[0].max(extent[1]);
    levels
        .iter()
        .rev()
        .find(|map| edge(map) >= size)
        .or_else(|| levels.first())
}

/// Drops the textures of a lost device. The Sims compose their own meanwhile.
pub(in crate::saved_scene) fn forget() {
    CACHE.with(|state| *state.borrow_mut() = Cache::default());
}

pub(super) fn lookup(appearance: &Appearance, extent: [u32; 2]) -> Option<Colors> {
    CACHE.with(|state| {
        let cache = state.borrow();
        let entry = cache.entries.iter().find(|entry| {
            entry.key == appearance.character.outfit_key
                && entry.bytes == appearance.bytes
                && entry.materials == appearance.materials
        })?;
        let maps = entry
            .maps
            .iter()
            .map(|levels| select(levels, extent, |map| edge(map)).cloned())
            .collect::<Option<_>>()?;
        Some(Colors {
            maps,
            slots: entry.slots.clone(),
        })
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn choose_smallest_complete_level_and_keep_original_for_world() {
        let select = |extent| super::select(&[1024, 512, 256, 128], extent, |&n| n).copied();
        assert_eq!(select([64, 128]), Some(128));
        assert_eq!(select([32, 190]), Some(256));
        assert_eq!(select([513, 32]), Some(1024));
        assert_eq!(select([u32::MAX; 2]), Some(1024));
    }
}
