//! Exact resource lookup during a saved-world load.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{saved_outfits, types};

#[cfg(native_stubs)]
use crate::household_thumbnails::Asked;
use crate::{sky_time::SkyTimes, world_name::WorldIdentity};

#[cfg(native_stubs)]
pub(crate) mod pictures;

#[derive(Clone)]
enum Resource {
    Bytes(Arc<[u8]>),
    Entry(Arc<Package>, usize),
}

struct SavedWorld {
    package: Arc<Package>,
    entries: HashMap<Tgi, usize>,
    #[cfg(native_stubs)]
    household_thumbnails: crate::household_thumbnails::Index,
    /// Pictures of the installed world. The save lists those that still hold
    /// and stores none of them.
    #[cfg(native_stubs)]
    base_pictures: HashMap<Tgi, Resource>,
    /// The package is the installed world of a new game, not a save.
    #[cfg(native_stubs)]
    new_game: bool,
    photos: HashMap<Tgi, Resource>,
    imported: HashMap<Tgi, Resource>,
    #[cfg(native_stubs)]
    companions: Arc<std::sync::RwLock<crate::download_content::travel::Companions>>,
    identity: Option<WorldIdentity>,
    sky_times: Option<SkyTimes>,
    /// File name of the package the world was read from, as TS3W's resource
    /// manager names it (`Package::vt+0x28` without its directory).
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    file_name: Option<String>,
    #[cfg(native_stubs)]
    name_key: Option<Arc<[u16]>>,
    /// The Sim service starts with restored outfits and owns new CAS entries.
    outfits: Arc<OnceLock<Mutex<OutfitTable>>>,
}

impl SavedWorld {
    /// The installed world's picture, as long as the save lists it as valid.
    fn base_picture(&self, _key: &Tgi) -> Option<Resource> {
        #[cfg(native_stubs)]
        if self.household_thumbnails.is_valid(_key) {
            return self.base_pictures.get(_key).cloned();
        }
        None
    }
}

pub(crate) type SavedOutfits = HashMap<Tgi, Arc<[u8]>>;
type OutfitTable = HashMap<Tgi, CachedOutfit>;

struct CachedOutfit {
    bytes: Arc<[u8]>,
    #[cfg(native_stubs)]
    references: u32,
}

static SAVED_WORLD: Mutex<Option<SavedWorld>> = Mutex::new(None);

/// Counts the lot edits and imports that replaced or added resources of the
/// mounted world.
#[cfg(native_stubs)]
static EDITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// While this stays the same, a catalog or footprint key gives the same bytes.
#[cfg(native_stubs)]
pub(crate) fn revision() -> u64 {
    EDITS.load(std::sync::atomic::Ordering::Acquire)
}

#[cfg(native_stubs)]
fn edited() {
    EDITS.fetch_add(1, std::sync::atomic::Ordering::Release);
}

pub(crate) struct SavedWorldMount {
    _guard: (),
}

impl Drop for SavedWorldMount {
    fn drop(&mut self) {
        let mut mounted = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
        *mounted = None;
    }
}

#[cfg(native_stubs)]
impl SavedWorldMount {
    /// Retain travel resources by key. Decoding runs on first access.
    pub(crate) fn add_travel_photos(&self, package: Arc<Package>) -> Result<()> {
        let mut mounted = SAVED_WORLD
            .lock()
            .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
        let world = mounted
            .as_mut()
            .context("no active world for travel photos")?;
        for (index, entry) in package.entries().iter().enumerate() {
            if (crate::photo_resource::is_photo(&entry.tgi)
                || crate::recording::is_video(&entry.tgi)
                || crate::sculpture::is_sculpture(&entry.tgi))
                && entry.has_stream()
                && !world.entries.contains_key(&entry.tgi)
            {
                world
                    .photos
                    .entry(entry.tgi)
                    .or_insert_with(|| Resource::Entry(package.clone(), index));
            }
        }
        Ok(())
    }
}

#[cfg(native_stubs)]
impl SavedWorldMount {
    /// Indexes the pictures of the installed world. They are read on demand.
    pub(crate) fn set_base_pictures(&self, base: &Arc<Package>) {
        let pictures = base
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                crate::household_thumbnails::is_image(entry.tgi) && entry.has_stream()
            })
            .map(|(index, entry)| (entry.tgi, Resource::Entry(Arc::clone(base), index)))
            .collect();
        let mut mounted = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(world) = mounted.as_mut() {
            world.base_pictures = pictures;
        }
    }

    /// The mounted package is the installed world of a new game. Its pictures
    /// are those of a base from the start, as after a load.
    pub(crate) fn start_from_world(&self, world: &Arc<Package>) {
        self.set_base_pictures(world);
        let mut mounted = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(world) = mounted.as_mut() {
            world.new_game = true;
            world
                .entries
                .retain(|key, _| !world.base_pictures.contains_key(key));
            let pictures = world.base_pictures.keys().copied();
            world.household_thumbnails = crate::household_thumbnails::Index::of_world(pictures);
        }
    }
}

/// The pictures of this lot no longer show it.
#[cfg(native_stubs)]
pub(crate) fn mark_lot(id: u64) {
    let mut mounted = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(world) = mounted.as_mut() {
        world.household_thumbnails.mark_lot(id);
    }
}

/// Lots whose drawn exterior no longer shows them.
#[cfg(native_stubs)]
pub(crate) fn lots_to_redraw() -> std::collections::BTreeSet<u64> {
    SAVED_WORLD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|world| world.household_thumbnails.lots_to_redraw())
        .unwrap_or_default()
}

/// Mounts exact world resources until the exclusive owner is dropped.
pub(crate) fn mount_saved_world(
    package: Arc<Package>,
    identity: Option<WorldIdentity>,
    sky_times: Option<SkyTimes>,
) -> Result<SavedWorldMount> {
    let mut entries = HashMap::with_capacity(package.entries().len());
    for (index, entry) in package.entries().iter().enumerate() {
        ensure!(
            entries.insert(entry.tgi, index).is_none(),
            "saved world contains duplicate resource keys"
        );
    }
    #[cfg(native_stubs)]
    let household_thumbnails = entries
        .get(&crate::household_thumbnails::VALIDATION)
        .and_then(|&index| package.read(&package.entries()[index]).ok())
        .and_then(|bytes| crate::household_thumbnails::Index::parse(&bytes))
        .unwrap_or_default();
    {
        let mut mounted = SAVED_WORLD
            .lock()
            .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
        ensure!(mounted.is_none(), "a saved world is already mounted");
        *mounted = Some(SavedWorld {
            package,
            entries,
            #[cfg(native_stubs)]
            household_thumbnails,
            #[cfg(native_stubs)]
            base_pictures: HashMap::new(),
            #[cfg(native_stubs)]
            new_game: false,
            photos: HashMap::new(),
            imported: HashMap::new(),
            #[cfg(native_stubs)]
            companions: Arc::default(),
            identity,
            sky_times,
            file_name: None,
            #[cfg(native_stubs)]
            name_key: None,
            outfits: Arc::default(),
        });
    }
    Ok(SavedWorldMount { _guard: () })
}

/// Update only the in-memory index. Held images and the package stay intact.
#[cfg(native_stubs)]
pub(crate) fn invalidate_images(package: &Arc<Package>, keys: &[Tgi], expire: bool) {
    let mut mounted = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(world) = mounted
        .as_mut()
        .filter(|world| Arc::ptr_eq(package, &world.package))
    else {
        return;
    };
    for &key in keys {
        if expire {
            world.household_thumbnails.expire(key);
        } else if world.household_thumbnails.invalidate(key) {
            world.entries.remove(&key);
            world.imported.remove(&key);
        }
    }
}

#[cfg(native_stubs)]
pub(crate) fn thumbnail_revision(owner: &Arc<Package>, key: Tgi) -> Option<u64> {
    SAVED_WORLD
        .lock()
        .ok()?
        .as_ref()
        .filter(|world| Arc::ptr_eq(&world.package, owner))
        .map(|world| world.household_thumbnails.revision(key))
}

/// The place of one of several pictures that are asked for under one key.
#[cfg(native_stubs)]
pub(crate) fn ask_thumbnail(owner: &Arc<Package>, key: Tgi) -> Option<Asked> {
    let mut mount = SAVED_WORLD.lock().ok()?;
    let world = mount.as_mut().filter(|w| Arc::ptr_eq(owner, &w.package))?;
    Some(world.household_thumbnails.ask(key))
}

#[cfg(native_stubs)]
pub(crate) fn publish_thumbnail(
    owner: &Arc<Package>,
    key: Tgi,
    revision: u64,
    data: Vec<u8>,
) -> bool {
    store_thumbnail(owner, key, data, |index| index.publish(key, revision))
}

/// Of the pictures asked for under one key the last one stays.
#[cfg(native_stubs)]
pub(crate) fn publish_asked_thumbnail(
    owner: &Arc<Package>,
    key: Tgi,
    asked: Asked,
    data: Vec<u8>,
) -> bool {
    store_thumbnail(owner, key, data, |index| index.publish_asked(key, asked))
}

#[cfg(native_stubs)]
fn store_thumbnail(
    owner: &Arc<Package>,
    key: Tgi,
    data: Vec<u8>,
    accept: impl FnOnce(&mut crate::household_thumbnails::Index) -> bool,
) -> bool {
    let mut mount = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(world) = mount.as_mut().filter(|w| Arc::ptr_eq(owner, &w.package)) else {
        return false;
    };
    if data.is_empty() || !accept(&mut world.household_thumbnails) {
        return false;
    }
    world.entries.remove(&key);
    world.imported.insert(key, Resource::Bytes(data.into()));
    true
}

/// A lot picture was not drawn, so the next save does not try it again.
#[cfg(native_stubs)]
pub(crate) fn thumbnail_failed(owner: &Arc<Package>, key: Tgi, revision: u64) {
    let mut mount = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(world) = mount.as_mut().filter(|w| Arc::ptr_eq(owner, &w.package)) {
        world.household_thumbnails.failed(key, revision);
    }
}

#[cfg(native_stubs)]
pub(crate) fn undrawable_lots() -> std::collections::BTreeSet<u64> {
    SAVED_WORLD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|world| world.household_thumbnails.undrawable().clone())
        .unwrap_or_default()
}

#[cfg(native_stubs)]
pub(crate) fn household_image_evicted(key: Tgi) -> bool {
    SAVED_WORLD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|world| world.household_thumbnails.evicted(&key))
}

#[cfg(native_stubs)]
pub(crate) fn companions(
) -> Option<Arc<std::sync::RwLock<crate::download_content::travel::Companions>>> {
    let guard = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    guard.as_ref().map(|w| Arc::clone(&w.companions))
}

/// Records the file name of the mounted world package.
#[cfg(native_stubs)]
pub(crate) fn set_file_name(name: Option<String>) {
    let mut mounted = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(world) = mounted.as_mut() {
        world.file_name = name;
    }
}

#[cfg(native_stubs)]
pub(crate) fn set_world_name_key(key: Option<Arc<[u16]>>) {
    let mut mounted = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(world) = mounted.as_mut() {
        world.name_key = key;
    }
}

#[cfg(native_stubs)]
pub(crate) fn world_name_key() -> Option<Arc<[u16]>> {
    SAVED_WORLD.lock().ok()?.as_ref()?.name_key.clone()
}

/// The file name of the mounted world package, if known.
#[cfg(native_stubs)]
pub(crate) fn file_name() -> Option<String> {
    SAVED_WORLD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()?
        .file_name
        .clone()
}

/// Returns Undefined before activation or after unmount, or None for an unreadable active world.
pub(crate) fn world_identity() -> Option<WorldIdentity> {
    SAVED_WORLD
        .lock()
        .ok()?
        .as_ref()
        .map_or(Some(WorldIdentity::UNDEFINED), |world| world.identity)
}

/// Returns the active world's sky snapshot or the original no-world value.
pub(crate) fn sky_times() -> Option<SkyTimes> {
    SAVED_WORLD
        .lock()
        .ok()?
        .as_ref()
        .map_or(Some(SkyTimes::UNLOADED), |world| world.sky_times)
}

/// Checks whether a precise key exists in the mounted save world.
pub(crate) fn contains(key: &Tgi) -> bool {
    SAVED_WORLD.lock().is_ok_and(|mounted| {
        mounted.as_ref().is_some_and(|world| {
            world.entries.contains_key(key)
                || world.imported.contains_key(key)
                || world.photos.contains_key(key)
                || world.base_picture(key).is_some()
        })
    }) || saved_outfit(key).is_some()
}

/// Restored and newly built outfits share the world's Sim service.
/// Their SIMO keys resolve even without standalone entries in the package.
fn saved_outfit(key: &Tgi) -> Option<Arc<[u8]>> {
    if key.type_id != types::SIMO {
        return None;
    }
    with_outfits(|outfits, _| outfits.get(key).map(|outfit| Arc::clone(&outfit.bytes)))?
}

fn with_outfits<R>(read: impl FnOnce(&mut OutfitTable, &Arc<Package>) -> R) -> Option<R> {
    let mounted = SAVED_WORLD.lock().ok()?;
    let world = mounted.as_ref()?;
    let package = Arc::clone(&world.package);
    let outfits = Arc::clone(&world.outfits);
    drop(mounted);
    let cache = outfits.get_or_init(|| {
        let entries = saved_outfits_or_none(&package)
            .into_iter()
            .map(|(key, bytes)| {
                (
                    key,
                    CachedOutfit {
                        bytes,
                        #[cfg(native_stubs)]
                        references: 0,
                    },
                )
            })
            .collect();
        Mutex::new(entries)
    });
    let mut entries = cache.lock().unwrap_or_else(PoisonError::into_inner);
    Some(read(&mut entries, &package))
}

/// Publish one remapped set into the world that owns the initiating script.
/// Never expose half an import to a concurrent resource lookup.
#[cfg(native_stubs)]
pub(crate) fn import_resources(
    owner: &Arc<Package>,
    records: std::collections::BTreeMap<Tgi, Vec<u8>>,
) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    with_outfits(|outfits, package| {
        let mut mount = SAVED_WORLD
            .lock()
            .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
        let world = mount.as_mut().context("import world was unloaded")?;
        ensure!(
            Arc::ptr_eq(owner, &world.package) && Arc::ptr_eq(owner, package),
            "stale content import"
        );
        for key in records.keys() {
            ensure!(
                !world.entries.contains_key(key)
                    && !world.imported.contains_key(key)
                    && !world.photos.contains_key(key)
                    && !outfits.contains_key(key),
                "content key collision"
            );
        }
        for (key, data) in records {
            let bytes: Arc<[u8]> = Arc::from(data);
            if key.type_id == types::SIMO {
                outfits.insert(
                    key,
                    CachedOutfit {
                        bytes,
                        references: 0,
                    },
                );
            } else {
                world.imported.insert(key, Resource::Bytes(bytes));
            }
        }
        edited();
        Ok(())
    })
    .context("no active world for imported resources")?
}

/// Keep dynamic keys disjoint from the package, restored outfits and other builders.
#[cfg(native_stubs)]
pub(crate) fn add_outfit(package: &Arc<Package>, key: Tgi, bytes: Vec<u8>) -> Result<()> {
    let bytes = Arc::from(bytes);
    with_outfits(|outfits, owner| {
        ensure!(owner.shares_backing(package), "outfit world was unloaded");
        let std::collections::hash_map::Entry::Vacant(slot) = outfits.entry(key) else {
            anyhow::bail!("outfit key {key} is already registered");
        };
        slot.insert(CachedOutfit {
            bytes,
            references: 0,
        });
        Ok(())
    })
    .context("no active world for the outfit")?
}

#[cfg(native_stubs)]
pub(crate) fn retain_outfit(key: &Tgi) {
    if key.type_id == types::SIMO {
        with_outfits(|outfits, _| {
            if let Some(outfit) = outfits.get_mut(key) {
                outfit.references = outfit.references.wrapping_add(1);
            }
        });
    }
}

/// Explicit removal is independent of the Sim service's save reference count.
#[cfg(native_stubs)]
pub(crate) fn uncache_outfit(key: &Tgi) -> bool {
    key.type_id == types::SIMO
        && with_outfits(|outfits, _| outfits.remove(key))
            .flatten()
            .is_some()
}

/// The saved outfits of a world package, or none with a log line when its
/// Sim service stream is unreadable.
pub(crate) fn saved_outfits_or_none(package: &Package) -> SavedOutfits {
    read_saved_outfits(package).unwrap_or_else(|error| {
        eprintln!("Saved Sim outfits are unreadable: {error:#}");
        HashMap::new()
    })
}

/// Reads the world key table and the outfit chunks from the first one until
/// the next is absent, as the Sim service does on load.
fn read_saved_outfits(package: &Package) -> Result<SavedOutfits> {
    let entries: HashMap<Tgi, usize> = package
        .entries()
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.tgi, index))
        .collect();
    let read = |key: &Tgi| -> Result<Option<Vec<u8>>> {
        entries
            .get(key)
            .map(|&index| Ok(package.read(&package.entries()[index])?.into_owned()))
            .transpose()
    };
    let mut outfits = HashMap::new();
    let Some(table) = read(&saved_outfits::KEY_TABLE)? else {
        return Ok(outfits);
    };
    let ids = saved_outfits::parse_key_ids(&table).context("read the world key table")?;
    let part = |instance| Tgi {
        type_id: saved_outfits::STREAM_TYPE,
        group: 0,
        instance,
    };
    // Installed worlds of the first years keep one resource for all of it.
    let whole = part(saved_outfits::WHOLE_STREAM);
    if !entries.contains_key(&part(saved_outfits::PRESET_CHUNK)) {
        if let Some(stream) = read(&whole)? {
            let stream = saved_outfits::parse_whole_stream(&stream, &ids)
                .with_context(|| format!("read {whole}"))?;
            outfits.extend(
                stream
                    .into_iter()
                    .map(|(key, bytes)| (key, Arc::from(bytes))),
            );
            return Ok(outfits);
        }
    }
    for instance in saved_outfits::FIRST_OUTFIT_CHUNK.. {
        let key = part(instance);
        let Some(chunk) = read(&key)? else { break };
        for (outfit, bytes) in saved_outfits::parse_outfit_chunk(&chunk, &ids)
            .with_context(|| format!("read {key}"))?
        {
            outfits.insert(outfit, Arc::from(bytes));
        }
    }
    Ok(outfits)
}

/// Keys of one type in the mounted save world.
#[cfg(native_stubs)]
pub(crate) fn keys_of_type(type_id: u32) -> Vec<Tgi> {
    let mut keys = SAVED_WORLD.lock().map_or_else(
        |_| Vec::new(),
        |mounted| {
            mounted.as_ref().map_or_else(Vec::new, |world| {
                world
                    .entries
                    .keys()
                    .chain(world.photos.keys())
                    .chain(world.imported.keys())
                    .filter(|key| key.type_id == type_id)
                    .copied()
                    .collect()
            })
        },
    );
    if type_id == types::SIMO {
        with_outfits(|outfits, _| keys.extend(outfits.keys().copied()));
    }
    keys
}

/// Clones the active package for a query that reads several related resources.
#[cfg(native_stubs)]
pub(crate) fn active_package() -> Result<Option<Arc<Package>>> {
    let mounted = SAVED_WORLD
        .lock()
        .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
    Ok(mounted.as_ref().map(|world| Arc::clone(&world.package)))
}

#[cfg(native_stubs)]
pub(crate) struct Changes {
    pub(crate) resources: std::collections::BTreeMap<Tgi, Vec<u8>>,
    pub(crate) omitted: std::collections::BTreeSet<Tgi>,
    pub(crate) photos: std::collections::BTreeMap<Tgi, Option<Arc<[u8]>>>,
}

/// Capture cached changes without holding the mount across a DBPF decode.
#[cfg(native_stubs)]
pub(crate) fn changes(owner: &Arc<Package>) -> Result<Changes> {
    let (mut state, imported, outfits, thumbnails, new_game) = {
        let mount = SAVED_WORLD
            .lock()
            .map_err(|_| anyhow!("saved world lock poisoned"))?;
        let world = mount
            .as_ref()
            .filter(|w| Arc::ptr_eq(owner, &w.package))
            .context("stale package snapshot")?;
        let state = Changes {
            resources: Default::default(),
            omitted: owner
                .entries()
                .iter()
                .filter_map(|entry| {
                    let key = entry.tgi;
                    let gone = !world.entries.contains_key(&key)
                        || world.household_thumbnails.is_stale(&key);
                    (gone && entry.has_stream()).then_some(key)
                })
                .collect(),
            photos: world
                .photos
                .iter()
                .map(|(&key, resource)| {
                    let data = match resource {
                        Resource::Bytes(bytes) => Some(Arc::clone(bytes)),
                        // A retained DBPF entry is copied directly by the companion writer.
                        Resource::Entry(_, _) => None,
                    };
                    (key, data)
                })
                .chain(
                    world
                        .entries
                        .keys()
                        .filter(|key| crate::photo_resource::is_photo(key))
                        .map(|&key| (key, None)),
                )
                .collect(),
        };
        (
            state,
            world
                .imported
                .iter()
                .filter(|(key, _)| !world.household_thumbnails.is_stale(key))
                .map(|(&key, record)| (key, record.clone()))
                .collect::<Vec<_>>(),
            Arc::clone(&world.outfits),
            world.household_thumbnails.clone(),
            world.new_game,
        )
    };
    let validation = crate::household_thumbnails::VALIDATION;
    if let Some(entry) = owner
        .entries()
        .iter()
        .find(|e| e.tgi == validation && e.has_stream())
    {
        if let Some(bytes) = thumbnails.updated_validation(&owner.read(entry)?) {
            state.resources.insert(validation, bytes);
        }
    } else if new_game {
        let bytes = thumbnails.new_validation();
        state.resources.insert(validation, bytes);
    }
    for (key, record) in imported {
        let bytes = match record {
            Resource::Bytes(bytes) => bytes.to_vec(),
            Resource::Entry(package, index) => {
                package.read(&package.entries()[index])?.into_owned()
            }
        };
        state.resources.insert(key, bytes);
    }
    if let Some(cache) = outfits.get() {
        let original = read_saved_outfits(owner)?;
        let cached: std::collections::BTreeMap<_, _> = cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(&key, item)| (key, Arc::clone(&item.bytes)))
            .collect();
        if original.len() != cached.len()
            || cached
                .iter()
                .any(|(key, bytes)| original.get(key) != Some(bytes))
        {
            rewrite_outfits(owner, cached, &mut state)?;
        }
    }
    crate::design::save_resources(owner, &mut state.resources)?;
    crate::saved_native_reader::rug_order::save_resources(&mut state.resources);
    Ok(state)
}

/// Retain existing chunk boundaries where possible. A new outfit can refer
/// to an old world key, even when that key belongs to another service.
#[cfg(native_stubs)]
fn rewrite_outfits(
    package: &Package,
    mut cached: std::collections::BTreeMap<Tgi, Arc<[u8]>>,
    changes: &mut Changes,
) -> Result<()> {
    let entries = package
        .entries()
        .iter()
        .map(|entry| (entry.tgi, entry))
        .collect::<HashMap<_, _>>();
    let table = entries
        .get(&saved_outfits::KEY_TABLE)
        .map(|entry| package.read(entry))
        .transpose()?;
    let mut writer = saved_outfits::OutfitWriter::new(table.as_deref())?;
    let mut next = saved_outfits::FIRST_OUTFIT_CHUNK;
    let chunk_key = |instance| Tgi {
        type_id: saved_outfits::STREAM_TYPE,
        group: 0,
        instance,
    };
    let whole = chunk_key(saved_outfits::WHOLE_STREAM);
    if let Some(entry) = entries
        .get(&whole)
        .filter(|_| !entries.contains_key(&chunk_key(saved_outfits::PRESET_CHUNK)))
    {
        // An installed world of the first years. The reader takes only this one.
        let stream = writer.whole_stream(
            &package.read(entry)?,
            cached.iter().map(|(key, value)| (*key, value.as_ref())),
        )?;
        changes.resources.insert(whole, stream);
        cached.clear();
    } else if let Some(table) = table {
        let ids = saved_outfits::parse_key_ids(&table)?;
        while let Some(entry) = entries.get(&chunk_key(next)) {
            let data = package.read(entry)?;
            let old = saved_outfits::parse_outfit_chunk(&data, &ids)?;
            let mut dirty = false;
            let mut kept = Vec::with_capacity(old.len());
            for (key, previous) in old {
                match cached.remove(&key) {
                    Some(bytes) => {
                        dirty |= bytes.as_ref() != previous.as_slice();
                        kept.push((key, bytes));
                    }
                    None => dirty = true,
                }
            }
            if dirty {
                let bytes = writer.chunk(kept.iter().map(|(key, value)| (*key, value.as_ref())))?;
                changes.resources.insert(chunk_key(next), bytes);
            }
            next = next.checked_add(1).context("outfit stream exhausted")?;
        }
    }
    if !cached.is_empty() {
        let data = writer.chunk(cached.iter().map(|(key, value)| (*key, value.as_ref())))?;
        changes.resources.insert(chunk_key(next), data);
    }
    changes
        .resources
        .insert(saved_outfits::KEY_TABLE, writer.finish());
    Ok(())
}

/// Install a precomputed resource snapshot after the caller has reserved
/// all output buffers. Update only the keys touched by this edit, retaining
/// thumbnail deletions and cached local resources.
#[cfg(native_stubs)]
pub(crate) fn install_lot(
    previous: &Arc<Package>,
    next: Package,
    changed: &std::collections::BTreeSet<Tgi>,
    allocate: impl FnOnce() -> Option<()>,
) -> Option<()> {
    let mut mounted = SAVED_WORLD.lock().ok()?;
    let world = mounted.as_mut()?;
    if !Arc::ptr_eq(previous, &world.package) || !previous.shares_backing(&next) {
        return None;
    }
    let next = Arc::new(next);
    allocate()?;
    for (i, entry) in next
        .entries()
        .iter()
        .enumerate()
        .filter(|(_, e)| changed.contains(&e.tgi))
    {
        if entry.has_stream() {
            world.entries.insert(entry.tgi, i);
        } else {
            world.entries.remove(&entry.tgi);
        }
    }
    world.package = next;
    edited();
    let lots: std::collections::BTreeSet<_> = changed.iter().map(|key| key.instance).collect();
    for id in lots {
        world.household_thumbnails.mark_lot(id);
    }
    Some(())
}

/// Publish related grid edits in a single snapshot. Concurrent readers may
/// finish on their previous snapshot without locking or remapping the file.
#[cfg(native_stubs)]
pub(crate) fn replace_grids(
    previous: &Arc<Package>,
    edits: impl IntoIterator<Item = (Tgi, Vec<u8>)>,
) -> Result<()> {
    let mut mounted = SAVED_WORLD
        .lock()
        .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
    let world = mounted.as_mut().context("no mounted world")?;
    ensure!(Arc::ptr_eq(previous, &world.package), "stale grid edit");
    let mut lots = Vec::new();
    let replacements = edits
        .into_iter()
        .map(|(key, bytes)| {
            let index = *world.entries.get(&key).context("missing edited resource")?;
            lots.push(key.instance);
            Ok((index, bytes))
        })
        .collect::<Result<Vec<_>>>()?;
    world.package = Arc::new(previous.with_replacements(replacements)?);
    edited();
    for id in lots {
        world.household_thumbnails.mark_lot(id);
    }
    Ok(())
}

/// Remove only a key from the live travel database. In-flight reads own their data.
#[cfg(native_stubs)]
pub(crate) fn delete_photo(key: &Tgi) -> bool {
    SAVED_WORLD.lock().is_ok_and(|mut mounted| {
        mounted
            .as_mut()
            .is_some_and(|world| world.photos.remove(key).is_some())
    })
}

/// Publish the complete image atomically in the world that requested it.
#[cfg(native_stubs)]
pub(crate) fn add_photo(package: &Arc<Package>, mut key: Tgi, mut bytes: Vec<u8>) -> Result<Tgi> {
    let mut mounted = SAVED_WORLD
        .lock()
        .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
    let world = mounted
        .as_mut()
        .filter(|world| world.package.shares_backing(package))
        .context("photo capture world was unloaded")?;
    while world.entries.contains_key(&key)
        || world.photos.contains_key(&key)
        || world.imported.contains_key(&key)
        || crate::resources::installed_resource_exists(&key) == Some(true)
    {
        key.instance = key.instance.wrapping_add(1);
    }
    if crate::sculpture::is_sculpture(&key) {
        ensure!(
            crate::sculpture::identify(&mut bytes, key),
            "invalid sculpture resource"
        );
    }
    world.photos.insert(key, Resource::Bytes(Arc::from(bytes)));
    Ok(key)
}

/// Reads an exact saved resource without holding the mount lock during decoding or inspection.
pub(crate) fn with_resource<R>(
    key: &Tgi,
    read: impl FnOnce(&[u8]) -> Result<R>,
) -> Result<Option<R>> {
    read_resource(key, |bytes, _| read(bytes))
}

/// Distinguish a re-cached SIMO with the same key from a resource still
/// referenced by old handles, without keeping the whole package mounted.
#[cfg(native_stubs)]
pub(crate) enum OutfitOrigin {
    Installed,
    Entry(std::sync::Weak<Package>),
    Cached(std::sync::Weak<[u8]>),
}

#[cfg(native_stubs)]
impl PartialEq for OutfitOrigin {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Installed, Self::Installed) => true,
            (Self::Entry(a), Self::Entry(b)) => a.ptr_eq(b),
            (Self::Cached(a), Self::Cached(b)) => a.ptr_eq(b),
            _ => false,
        }
    }
}

#[cfg(native_stubs)]
pub(crate) fn with_outfit_origin<R>(
    key: &Tgi,
    read: impl FnOnce(&[u8], OutfitOrigin) -> Result<R>,
) -> Result<Option<R>> {
    read_resource(key, |bytes, resource| {
        let origin = match resource {
            Resource::Entry(package, _) => OutfitOrigin::Entry(Arc::downgrade(package)),
            Resource::Bytes(data) => OutfitOrigin::Cached(Arc::downgrade(data)),
        };
        read(bytes, origin)
    })
}

fn read_resource<R>(
    key: &Tgi,
    read: impl FnOnce(&[u8], &Resource) -> Result<R>,
) -> Result<Option<R>> {
    let resource = {
        let mounted = SAVED_WORLD
            .lock()
            .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
        mounted.as_ref().and_then(|world| {
            world
                .entries
                .get(key)
                .map(|&index| Resource::Entry(Arc::clone(&world.package), index))
                .or_else(|| world.photos.get(key).cloned())
                .or_else(|| world.imported.get(key).cloned())
                .or_else(|| world.base_picture(key))
        })
    };
    let Some(resource) = resource.or_else(|| saved_outfit(key).map(Resource::Bytes)) else {
        return Ok(None);
    };
    match &resource {
        Resource::Entry(package, index) => {
            let bytes = package.read(&package.entries()[*index])?;
            read(&bytes, &resource).map(Some)
        }
        Resource::Bytes(bytes) => read(bytes, &resource).map(Some),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    use anyhow::bail;
    use oh_dbpf::PackageWriter;

    use super::*;

    const KEY: Tgi = Tgi {
        type_id: 7,
        group: 11,
        instance: 13,
    };

    fn with_saved_world<R>(
        package: Arc<Package>,
        identity: Option<WorldIdentity>,
        load: impl FnOnce() -> Result<R>,
    ) -> Result<R> {
        let _ownership = mount_saved_world(package, identity, None)?;
        load()
    }

    fn package_with(keys: &[Tgi]) -> Result<Arc<Package>> {
        let mut writer = PackageWriter::new();
        for &key in keys {
            writer.add(key, b"saved fixture", true)?;
        }
        Ok(Arc::new(Package::from_bytes(writer.finish()?)?))
    }

    #[test]
    fn mounts_exact_resources_exclusively_and_releases_on_all_outcomes() -> Result<()> {
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert!(!contains(&KEY));
        assert_eq!(with_resource(&KEY, |_| Ok(()))?, None);

        let package = package_with(&[KEY])?;
        let identity = WorldIdentity {
            name: 42,
            world_type: 2,
        };
        let times = SkyTimes {
            sunrise: 5.0,
            sunset: 19.0,
        };
        let ownership = mount_saved_world(Arc::clone(&package), Some(identity), Some(times))?;
        assert_eq!(world_identity(), Some(identity));
        assert_eq!(sky_times(), Some(times));
        #[cfg(native_stubs)]
        assert_eq!(crate::world_name::current_type(), 2);
        assert!(contains(&KEY));
        assert!(mount_saved_world(Arc::clone(&package), None, None).is_err());
        drop(ownership);
        assert_eq!(world_identity(), Some(WorldIdentity::UNDEFINED));
        assert_eq!(sky_times(), Some(SkyTimes::UNLOADED));
        #[cfg(native_stubs)]
        assert_eq!(crate::world_name::current_type(), -1);
        assert!(!contains(&KEY));
        with_saved_world(Arc::clone(&package), Some(identity), || {
            assert_eq!(world_identity(), Some(identity));
            assert!(contains(&KEY));
            let other_group = Tgi { group: 2, ..KEY };
            assert!(!contains(&other_group));
            assert_eq!(with_resource(&other_group, |_| Ok(()))?, None);
            assert!(with_saved_world(Arc::clone(&package), None, || Ok(())).is_err());
            let length = with_resource(&KEY, |bytes| {
                assert!(contains(&KEY));
                assert_eq!(bytes, b"saved fixture");
                Ok(bytes.len())
            })?;
            assert_eq!(length, Some(b"saved fixture".len()));
            Ok(())
        })?;
        assert!(!contains(&KEY));
        assert_eq!(world_identity(), Some(WorldIdentity::UNDEFINED));

        assert!(
            with_saved_world(Arc::clone(&package), None, || -> Result<()> {
                assert_eq!(world_identity(), None);
                bail!("test failure");
            })
            .is_err()
        );
        assert!(!contains(&KEY));

        let panic = catch_unwind(AssertUnwindSafe(|| {
            with_saved_world(package, Some(identity), || -> Result<()> {
                panic!("test unwind")
            })
        }));
        assert!(panic.is_err());
        assert_eq!(world_identity(), Some(WorldIdentity::UNDEFINED));
        assert!(!contains(&KEY));

        let duplicate = package_with(&[KEY, KEY])?;
        assert!(with_saved_world(duplicate, None, || Ok(())).is_err());
        assert!(!contains(&KEY));

        // A saved Sim's outfit resolves from the Sim service stream.
        let outfit = Tgi {
            type_id: types::SIMO,
            group: 0,
            instance: 0x579A_1760_AF38_8E0A,
        };
        assert!(!contains(&outfit));
        with_saved_world(sim_service_world()?, None, || {
            assert!(contains(&outfit));
            assert!(!contains(&Tgi {
                instance: 1,
                ..outfit
            }));
            let bytes = with_resource(&outfit, |bytes| Ok(bytes.to_vec()))?;
            let mut expected = 21u32.to_le_bytes().to_vec();
            expected.extend(0u32.to_le_bytes());
            expected.extend(1u16.to_le_bytes());
            expected.extend(KEY.instance.to_le_bytes());
            expected.extend(KEY.group.to_le_bytes());
            expected.extend(KEY.type_id.to_le_bytes());
            assert_eq!(bytes, Some(expected));
            Ok(())
        })?;
        assert!(!contains(&outfit));
        Ok(())
    }

    #[cfg(native_stubs)]
    fn lot_picture(instance: u64) -> Tgi {
        Tgi {
            type_id: crate::household_thumbnails::LARGE_LOT_IMAGE,
            group: 0,
            instance,
        }
    }

    /// The save of the original lists the lots whose picture in the
    /// installed world still holds and stores the pictures of the others.
    #[cfg(native_stubs)]
    #[test]
    fn a_picture_the_save_calls_valid_comes_from_the_installed_world() -> Result<()> {
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let [valid, own, stale, absent] = [1, 2, 3, 4].map(lot_picture);
        let mut index = [0x100u32, 2].map(u32::to_le_bytes).concat();
        for key in [valid, absent] {
            index.extend(key.type_id.to_le_bytes());
            index.extend(key.group.to_le_bytes());
            index.extend(key.instance.to_le_bytes());
        }
        let mut world = PackageWriter::new();
        world.add(crate::household_thumbnails::VALIDATION, &index, true)?;
        world.add(own, b"drawn", false)?;
        let world = Arc::new(Package::from_bytes(world.finish()?)?);
        let mut base = PackageWriter::new();
        for key in [valid, own, stale, KEY] {
            base.add(key, b"installed", false)?;
        }
        let base = Arc::new(Package::from_bytes(base.finish()?)?);
        let mount = mount_saved_world(Arc::clone(&world), None, None)?;
        mount.set_base_pictures(&base);
        let picture = |key: Tgi| with_resource(&key, |bytes| Ok(bytes.to_vec()));
        assert_eq!(picture(valid)?.as_deref(), Some(&b"installed"[..]));
        assert_eq!(picture(own)?.as_deref(), Some(&b"drawn"[..]));
        for key in [stale, absent, KEY] {
            assert_eq!(picture(key)?, None, "{key}");
        }
        for key in [valid, own, stale, absent, KEY] {
            assert_eq!(contains(&key), picture(key)?.is_some(), "{key}");
        }
        // Reading a picture leaves nothing to write.
        assert!(changes(&world)?.resources.is_empty());
        invalidate_images(&world, &[valid], false);
        assert_eq!(picture(valid)?, None);
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_new_game_lists_the_installed_pictures_that_still_hold() -> Result<()> {
        use crate::household_thumbnails::{Index, VALIDATION};
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (kept, edited) = (lot_picture(5), lot_picture(9));
        let world = package_with(&[KEY, kept, edited])?;
        let mount = mount_saved_world(Arc::clone(&world), None, None)?;
        mount.start_from_world(&world);
        for key in [KEY, kept, edited] {
            assert!(contains(&key), "{key}");
        }
        mark_lot(9);
        let changes = changes(&world)?;
        let index = Index::parse(&changes.resources[&VALIDATION]).context("the list")?;
        assert!(index.is_valid(&kept) && !index.is_valid(&edited));
        Ok(())
    }

    /// Installed worlds of the first years keep all outfits in one resource.
    #[cfg(native_stubs)]
    #[test]
    fn a_new_outfit_joins_the_whole_stream_of_an_old_world() -> Result<()> {
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let whole = Tgi {
            type_id: saved_outfits::STREAM_TYPE,
            group: 0,
            instance: saved_outfits::WHOLE_STREAM,
        };
        // Empty parts, empty presets of version 2 and no outfit.
        let stream = [7_u32, 0, 2, 0, 0].map(u32::to_le_bytes).concat();
        let mut world = PackageWriter::new();
        world.add(whole, &stream, false)?;
        let table = [3, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        world.add(saved_outfits::KEY_TABLE, &table, false)?;
        let world = Arc::new(Package::from_bytes(world.finish()?)?);
        let _mount = mount_saved_world(Arc::clone(&world), None, None)?;
        let outfit = Tgi {
            type_id: types::SIMO,
            group: 0,
            instance: 7,
        };
        // Version 20 with its own empty key table.
        let mut bytes = [20_u32, 4, 0x7777].map(u32::to_le_bytes).concat();
        bytes.push(0);
        add_outfit(&world, outfit, bytes.clone())?;
        let changes = changes(&world)?;
        let mut saved = PackageWriter::new();
        for key in [whole, saved_outfits::KEY_TABLE] {
            saved.add(key, &changes.resources[&key], false)?;
        }
        let saved = read_saved_outfits(&Package::from_bytes(saved.finish()?)?)?;
        assert_eq!(saved[&outfit].as_ref(), bytes);
        let first = Tgi {
            instance: saved_outfits::FIRST_OUTFIT_CHUNK,
            ..whole
        };
        assert!(!changes.resources.contains_key(&first), "nobody reads it");
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn an_edited_lot_is_drawn_again_and_shows_its_old_picture_until_then() -> Result<()> {
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let picture = lot_picture(9);
        let grid = Tgi {
            instance: picture.instance,
            ..KEY
        };
        let _mount = mount_saved_world(package_with(&[grid, picture])?, None, None)?;
        let current = || active_package().map(|world| world.expect("a mounted world"));
        assert!(lots_to_redraw().is_empty());
        replace_grids(&current()?, [(grid, b"dug up ground".to_vec())])?;
        assert_eq!(lots_to_redraw(), [9].into());
        assert!(contains(&picture));
        let world = current()?;
        let revision = thumbnail_revision(&world, picture).context("a revision")?;
        assert!(!publish_thumbnail(&world, picture, revision, Vec::new()));
        assert_eq!(lots_to_redraw(), [9].into(), "a failed drawing stays due");
        assert!(publish_thumbnail(
            &world,
            picture,
            revision,
            b"new".to_vec()
        ));
        assert!(lots_to_redraw().is_empty());
        let next = world.with_replacements([(0, b"built a house".to_vec())])?;
        install_lot(&world, next, &[grid].into(), || Some(())).context("the edit")?;
        assert_eq!(lots_to_redraw(), [9].into());
        Ok(())
    }

    /// Without a mark in the file, a later session and the original game
    /// would trust the old picture for good.
    #[cfg(native_stubs)]
    #[test]
    fn the_old_pictures_of_an_edited_lot_are_not_written() -> Result<()> {
        use crate::household_thumbnails::{Index, VALIDATION};
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let of = |instance, size: u32, group| Tgi {
            type_id: 0xd84e_7fc4 + size,
            group,
            instance,
        };
        // Small, large and one floor. The extra large one is not touched.
        let listed = [
            of(9, 0, 0),
            of(9, 2, 0),
            of(9, 1, 3),
            of(9, 3, 0),
            of(5, 2, 0),
        ];
        let stored = of(9, 2, 1);
        let mut table = [0x100u32, listed.len() as u32]
            .map(u32::to_le_bytes)
            .concat();
        for key in listed {
            table.extend([key.type_id, key.group].map(u32::to_le_bytes).concat());
            table.extend(key.instance.to_le_bytes());
        }
        let mut world = PackageWriter::new();
        world.add(VALIDATION, &table, true)?;
        world.add(stored, b"drawn", false)?;
        let world = Arc::new(Package::from_bytes(world.finish()?)?);
        let _mount = mount_saved_world(Arc::clone(&world), None, None)?;
        let written = || -> Result<_> {
            let changes = changes(&world)?;
            let table = changes.resources.get(&VALIDATION);
            let index = Index::parse(table.unwrap_or(&table_of(&world)?)).context("the list")?;
            let valid = listed.map(|key| index.is_valid(&key));
            Ok((valid, changes.omitted.contains(&stored), changes.resources))
        };
        assert_eq!(written()?.0, [true; 5]);
        let revision = thumbnail_revision(&world, listed[1]).context("a revision")?;
        mark_lot(9);
        assert_eq!(lots_to_redraw(), [9].into());
        // The picture that was being drawn may show the lot before the edit.
        assert!(!publish_thumbnail(
            &world,
            listed[1],
            revision,
            b"late".to_vec()
        ));
        let (valid, omitted, _) = written()?;
        assert_eq!(valid, [false, false, false, true, true]);
        assert!(omitted);
        assert!(contains(&stored), "shown until the new one is drawn");

        let revision = thumbnail_revision(&world, listed[1]).context("a revision")?;
        assert!(publish_thumbnail(
            &world,
            listed[1],
            revision,
            b"new".to_vec()
        ));
        assert!(lots_to_redraw().is_empty());
        let (valid, omitted, resources) = written()?;
        assert_eq!(valid, [false, false, false, true, true]);
        assert!(omitted);
        assert_eq!(
            resources.get(&listed[1]).map(Vec::as_slice),
            Some(&b"new"[..])
        );
        mark_lot(9);
        assert!(!written()?.2.contains_key(&listed[1]));
        Ok(())
    }

    #[cfg(native_stubs)]
    fn table_of(world: &Package) -> Result<Vec<u8>> {
        let key = crate::household_thumbnails::VALIDATION;
        let entry = world.entries().iter().find(|entry| entry.tgi == key);
        Ok(world.read(entry.context("no list")?)?.into_owned())
    }

    /// Every lot of the P01 save has a picture, eight of them in the save.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SAVE"]
    fn the_p01_save_leaves_no_lot_to_draw() -> Result<()> {
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let world = slot.active_world_package();
        let mount = mount_saved_world(Arc::clone(&world), None, None)?;
        let missing = || {
            let lots = world
                .entries()
                .iter()
                .filter(|e| e.tgi.type_id == types::LDES);
            lots.filter(|lot| !crate::windows::image_exists(lot_picture(lot.tgi.instance)))
                .count()
        };
        let before = missing();
        let start = std::time::Instant::now();
        mount.set_base_pictures(slot.installed_base_package()?);
        eprintln!(
            "indexed in {:.1?}; {before} lots without the installed world, {} with it",
            start.elapsed(),
            missing()
        );
        assert!(before > 70);
        assert_eq!(missing(), 0);
        Ok(())
    }

    /// A world with a wide key table (outfit id 5, part id 6) and one chunk.
    pub(crate) fn sim_service_world() -> Result<Arc<Package>> {
        let outfit = Tgi {
            type_id: types::SIMO,
            group: 0,
            instance: 0x579A_1760_AF38_8E0A,
        };
        let mut table = vec![3, 0, 1];
        table.extend(2u32.to_le_bytes());
        for (key, id) in [(outfit, 5u32), (KEY, 6)] {
            table.extend(key.type_id.to_le_bytes());
            table.extend(key.group.to_le_bytes());
            table.extend(key.instance.to_le_bytes());
            table.extend(id.to_le_bytes());
        }
        table.extend(0u32.to_le_bytes());
        let mut block = 21u32.to_le_bytes().to_vec();
        block.extend(0u32.to_le_bytes());
        block.extend(0u16.to_le_bytes());
        let mut chunk = 8u32.to_le_bytes().to_vec();
        chunk.extend(1u32.to_le_bytes());
        chunk.extend(5u32.to_le_bytes());
        chunk.extend(0x0D16_0D16u32.to_le_bytes());
        chunk.extend((block.len() as u32).to_le_bytes());
        chunk.extend(block);
        chunk.extend(1u16.to_le_bytes());
        chunk.extend(6u32.to_le_bytes());
        let mut writer = PackageWriter::new();
        writer.add(saved_outfits::KEY_TABLE, &table, true)?;
        let first = Tgi {
            type_id: saved_outfits::STREAM_TYPE,
            group: 0,
            instance: saved_outfits::FIRST_OUTFIT_CHUNK,
        };
        writer.add(first, &chunk, true)?;
        Ok(Arc::new(Package::from_bytes(writer.finish()?)?))
    }
}
