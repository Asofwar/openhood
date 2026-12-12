//! Exact resource lookup during a saved-world load.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{anyhow, ensure, Result};
use oh_dbpf::{Package, Tgi};

use crate::{sky_time::SkyTimes, world_name::WorldIdentity};

struct SavedWorld {
    package: Arc<Package>,
    entries: HashMap<Tgi, usize>,
    identity: Option<WorldIdentity>,
    sky_times: Option<SkyTimes>,
    /// File name of the package the world was read from, as TS3W's resource
    /// manager names it (`Package::vt+0x28` without its directory).
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    file_name: Option<String>,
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
    {
        let mut mounted = SAVED_WORLD
            .lock()
            .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
        ensure!(mounted.is_none(), "a saved world is already mounted");
        *mounted = Some(SavedWorld {
            package,
            entries,
            identity,
            sky_times,
            file_name: None,
        });
    }
    Ok(SavedWorldMount { _guard: () })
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
        mounted
            .as_ref()
            .is_some_and(|world| world.entries.contains_key(key))
    })
}

/// Keys of one type in the mounted save world.
#[cfg(native_stubs)]
pub(crate) fn keys_of_type(type_id: u32) -> Vec<Tgi> {
    SAVED_WORLD.lock().map_or_else(
        |_| Vec::new(),
        |mounted| {
            mounted.as_ref().map_or_else(Vec::new, |world| {
                world
                    .entries
                    .keys()
                    .filter(|key| key.type_id == type_id)
                    .copied()
                    .collect()
            })
        },
    )
}

/// Clones the active package for a query that reads several related resources.
#[cfg(native_stubs)]
pub(crate) fn active_package() -> Result<Option<Arc<Package>>> {
    let mounted = SAVED_WORLD
        .lock()
        .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
    Ok(mounted.as_ref().map(|world| Arc::clone(&world.package)))
}

/// Reads an exact saved resource without holding the mount lock during decoding or inspection.
pub(crate) fn with_resource<R>(
    key: &Tgi,
    read: impl FnOnce(&[u8]) -> Result<R>,
) -> Result<Option<R>> {
    let resource = {
        let mounted = SAVED_WORLD
            .lock()
            .map_err(|_| anyhow!("saved world mount lock is poisoned"))?;
        mounted.as_ref().and_then(|world| {
            world
                .entries
                .get(key)
                .map(|&index| (Arc::clone(&world.package), index))
        })
    };
    let Some((package, index)) = resource else {
        return Ok(None);
    };
    let bytes = package.read(&package.entries()[index])?;
    read(&bytes).map(Some)
}

#[cfg(test)]
mod tests {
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
        Ok(())
    }
}
