//! Exact resource lookup during a saved-world load.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{saved_outfits, types};

use crate::{sky_time::SkyTimes, world_name::WorldIdentity};

#[derive(Clone)]
enum Resource {
    Bytes(Arc<[u8]>),
    Entry(Arc<Package>, usize),
}

struct SavedWorld {
    #[cfg(native_stubs)]
    next_inventory: u64,
    package: Arc<Package>,
    entries: HashMap<Tgi, usize>,
    #[cfg(native_stubs)]
    household_thumbnails: crate::household_thumbnails::Index,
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
    /// The Sim service starts with restored outfits and owns new CAS entries.
    outfits: Arc<OnceLock<Mutex<OutfitTable>>>,
}

pub(crate) type SavedOutfits = HashMap<Tgi, Arc<[u8]>>;
type OutfitTable = HashMap<Tgi, CachedOutfit>;

struct CachedOutfit {
    bytes: Arc<[u8]>,
    #[cfg(native_stubs)]
    references: u32,
}

static SAVED_WORLD: Mutex<Option<SavedWorld>> = Mutex::new(None);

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
    /// Retain only indexed memory photographs. Decoding runs on first access.
    pub(crate) fn add_travel_photos(&self, package: Arc<Package>) -> Result<()> {
        let mut mounted = SAVED_WORLD
            .lock()
            .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
        let world = mounted
            .as_mut()
            .context("no active world for travel photos")?;
        for (index, entry) in package.entries().iter().enumerate() {
            if crate::photo_resource::is_photo(&entry.tgi)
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
            #[cfg(native_stubs)]
            next_inventory: 1,
            package,
            entries,
            #[cfg(native_stubs)]
            household_thumbnails,
            photos: HashMap::new(),
            imported: HashMap::new(),
            #[cfg(native_stubs)]
            companions: Arc::default(),
            identity,
            sky_times,
            file_name: None,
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

#[cfg(native_stubs)]
pub(crate) fn publish_thumbnail(
    owner: &Arc<Package>,
    key: Tgi,
    revision: u64,
    data: Vec<u8>,
) -> bool {
    let mut mount = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(world) = mount.as_mut().filter(|w| Arc::ptr_eq(owner, &w.package)) else {
        return false;
    };
    if data.is_empty() || !world.household_thumbnails.publish(key, revision) {
        return false;
    }
    world.entries.remove(&key);
    world.imported.insert(key, Resource::Bytes(data.into()));
    true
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
    for instance in saved_outfits::FIRST_OUTFIT_CHUNK.. {
        let key = Tgi {
            type_id: saved_outfits::STREAM_TYPE,
            group: 0,
            instance,
        };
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
    let replacements = edits
        .into_iter()
        .map(|(key, bytes)| {
            let index = *world.entries.get(&key).context("missing edited resource")?;
            Ok((index, bytes))
        })
        .collect::<Result<Vec<_>>>()?;
    world.package = Arc::new(previous.with_replacements(replacements)?);
    Ok(())
}

/// Select an unused inventory instance inside the same mount that supplied
/// the dependencies. Publishing the directory last keeps readers atomic.
#[cfg(native_stubs)]
pub(crate) fn store_inventory(
    owner: &Arc<Package>,
    ty: u32,
    bytes: Vec<u8>,
    dependencies: std::collections::BTreeMap<Tgi, Vec<u8>>,
) -> Option<u64> {
    let mut mounted = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let world = mounted
        .as_mut()
        .filter(|w| Arc::ptr_eq(&w.package, owner))?;
    let mut key = Tgi {
        type_id: ty,
        group: 0,
        instance: world.next_inventory,
    };
    while world.entries.contains_key(&key)
        || world.imported.contains_key(&key)
        || dependencies.contains_key(&key)
    {
        key.instance = key.instance.wrapping_add(1).max(1);
        if key.instance == world.next_inventory {
            return None;
        }
    }
    world.next_inventory = key.instance.wrapping_add(1).max(1);
    for (dependency, data) in dependencies {
        if !world.entries.contains_key(&dependency) {
            world
                .imported
                .entry(dependency)
                .or_insert_with(|| Resource::Bytes(data.into()));
        }
    }
    world.imported.insert(key, Resource::Bytes(bytes.into()));
    Some(key.instance)
}

/// Drop a stored entry and its local references together. Installation,
/// travel resources and retained Sim service handles are separate owners.
#[cfg(native_stubs)]
pub(crate) fn delete_content(owner: &Arc<Package>, resource: Tgi, local: &[Tgi]) -> bool {
    let mut mounted = SAVED_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(world) = mounted.as_mut().filter(|w| w.package.shares_backing(owner)) else {
        return false;
    };
    if !world.entries.contains_key(&resource) && !world.imported.contains_key(&resource) {
        return false;
    }
    for key in local.iter().chain(std::iter::once(&resource)) {
        world.entries.remove(key);
        world.imported.remove(key);
    }
    true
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
pub(crate) fn add_photo(package: &Arc<Package>, mut key: Tgi, bytes: Vec<u8>) -> Result<Tgi> {
    let data = Arc::from(bytes);
    let mut mounted = SAVED_WORLD
        .lock()
        .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
    let world = mounted
        .as_mut()
        .filter(|world| world.package.shares_backing(package))
        .context("photo capture world was unloaded")?;
    while world.entries.contains_key(&key)
        || world.photos.contains_key(&key)
        || crate::resources::installed_resource_exists(&key) == Some(true)
    {
        key.instance = key.instance.wrapping_add(1);
    }
    world.photos.insert(key, Resource::Bytes(data));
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
