//! Clips of the player's packages, decoded once. A Sim starts the same clips
//! again and again, and the packages stay as they are while the game runs. A
//! clip of the save is read each time, because a save can change.

use std::{
    borrow::Cow,
    collections::HashMap,
    ops::Deref,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use anyhow::Result;
use oh_dbpf::Tgi;

use super::{player_vfs, read_stream};

/// Decoded bytes to keep. A session plays a few hundred clips.
const LIMIT: usize = 64 << 20;

/// The bytes of a clip, and its length once somebody measured it.
#[derive(Debug)]
pub(crate) struct ClipFile {
    bytes: Cow<'static, [u8]>,
    duration: OnceLock<f32>,
}

impl ClipFile {
    fn new(bytes: Cow<'static, [u8]>) -> Self {
        Self {
            bytes,
            duration: OnceLock::new(),
        }
    }

    /// The answer of `measure` for these bytes. An error is not kept.
    pub(crate) fn duration(&self, measure: impl FnOnce(&[u8]) -> Result<f32>) -> Result<f32> {
        if let Some(&duration) = self.duration.get() {
            return Ok(duration);
        }
        let duration = measure(&self.bytes)?;
        Ok(*self.duration.get_or_init(|| duration))
    }
}

impl Deref for ClipFile {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Default)]
struct Kept {
    files: HashMap<Tgi, Arc<ClipFile>>,
    size: usize,
}

impl Kept {
    fn insert(&mut self, key: Tgi, file: &Arc<ClipFile>, limit: usize) {
        if self.size + file.len() > limit {
            *self = Self::default();
        }
        if file.len() <= limit && self.files.insert(key, Arc::clone(file)).is_none() {
            self.size += file.len();
        }
    }
}

/// The clip that a lookup of `key` opens, as [`super::saved_or_catalog`].
pub(crate) fn clip_file(key: Tgi) -> Result<Option<Arc<ClipFile>>> {
    for key in crate::manager_key::candidates(key) {
        let saved = crate::save_resource_scope::with_resource(&key, |bytes| Ok(bytes.to_vec()))?;
        if let Some(bytes) = saved {
            return Ok(Some(Arc::new(ClipFile::new(Cow::Owned(bytes)))));
        }
        let vfs = player_vfs()?;
        if let Some(entry) = vfs.get(&key) {
            return find(kept(), entry.tgi(), LIMIT, || read_stream(vfs, &entry));
        }
    }
    Ok(None)
}

/// The clip that a lookup of `key` opens in the player's packages, as
/// [`super::catalog_resource`].
pub(crate) fn catalog_clip(key: Tgi) -> Result<Option<Arc<ClipFile>>> {
    let vfs = player_vfs()?;
    let Some(entry) = vfs.find(&key) else {
        return Ok(None);
    };
    find(kept(), entry.tgi(), LIMIT, || read_stream(vfs, &entry))
}

fn kept() -> &'static Mutex<Kept> {
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    KEPT.get_or_init(Mutex::default)
}

fn find(
    kept: &Mutex<Kept>,
    key: Tgi,
    limit: usize,
    read: impl FnOnce() -> Result<Option<Cow<'static, [u8]>>>,
) -> Result<Option<Arc<ClipFile>>> {
    let lock = || kept.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(file) = lock().files.get(&key) {
        return Ok(Some(Arc::clone(file)));
    }
    let Some(bytes) = read()? else {
        return Ok(None);
    };
    let file = Arc::new(ClipFile::new(bytes));
    lock().insert(key, &file, limit);
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::{Package, PackageWriter};

    fn key(instance: u64) -> Tgi {
        Tgi {
            type_id: oh_formats::types::CLIP,
            group: 0,
            instance,
        }
    }

    #[test]
    fn a_clip_is_read_and_measured_once_and_the_store_stays_small() {
        let kept = Mutex::default();
        let ask = |instance, read: &dyn Fn() -> Result<Option<Cow<'static, [u8]>>>| {
            find(&kept, key(instance), 10, read)
        };
        let four = |byte| move || Ok(Some(Cow::Owned(vec![byte; 4])));
        let never = || -> Result<Option<Cow<'static, [u8]>>> { panic!("read again") };
        assert!(ask(1, &|| Ok(None)).unwrap().is_none());
        assert!(ask(1, &|| anyhow::bail!("unreadable")).is_err());
        let first = ask(1, &four(1)).unwrap().unwrap();
        assert!(first.duration(|_| anyhow::bail!("no clip")).is_err());
        assert_eq!(first.duration(|bytes| Ok(bytes.len() as f32)).unwrap(), 4.);
        let again = ask(1, &never).unwrap().unwrap();
        assert_eq!(again[..], [1; 4]);
        assert_eq!(again.duration(|_| panic!("measured again")).unwrap(), 4.);
        ask(2, &four(2)).unwrap();
        ask(1, &never).unwrap();
        // The third does not fit beside the others.
        ask(3, &four(3)).unwrap();
        ask(3, &never).unwrap();
        assert_eq!(kept.lock().unwrap().size, 4);
        assert_eq!(ask(1, &four(9)).unwrap().unwrap()[..], [9; 4]);
        // One that never fits is read each time.
        let long = || Ok(Some(Cow::Owned(vec![0; 11])));
        assert_eq!(ask(4, &long).unwrap().unwrap().len(), 11);
        assert_eq!(kept.lock().unwrap().size, 0);
    }

    #[test]
    fn a_clip_of_the_save_follows_the_save() -> Result<()> {
        let _guard = reader_lock();
        for byte in [5, 6] {
            let mut writer = PackageWriter::new();
            writer.add(key(0xfedc_ba98_7654_3210), &[byte; 40], true)?;
            let data = Arc::new(Package::from_bytes(writer.finish()?)?);
            let _overlay = crate::save_resource_scope::mount_saved_world(data, None, None)?;
            let file = clip_file(key(0xfedc_ba98_7654_3210))?.unwrap();
            assert_eq!(file[..], [byte; 40]);
        }
        Ok(())
    }

    fn reader_lock() -> std::sync::MutexGuard<'static, ()> {
        let lock = crate::saved_native_reader::TEST_WORLD.lock();
        lock.unwrap_or_else(PoisonError::into_inner)
    }
}
