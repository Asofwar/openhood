//! Scope for the original managed reader's ordinal-to-native-object bridge.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use anyhow::{anyhow, ensure, Context, Result};
use oh_world::native_objects::{NativeObjects, INVALID_NATIVE_OBJECT};

const READER_TAG: u32 = 0x4100_0000;
const READER_SLOT_MASK: u32 = 0x00ff_ffff;

static READERS: Mutex<Readers> = Mutex::new(Readers {
    last_slot: 0,
    active: None,
});

struct Readers {
    last_slot: u32,
    active: Option<Reader>,
}

struct Reader {
    handle: u32,
    world: NativeObjects,
    by_ordinal: BTreeMap<u32, u32>,
    counts: ReadCounts,
}

/// Owns one staged world and its reader handle until the load attempt ends.
pub(crate) struct SavedNativeReader {
    handle: u32,
    bindings: Vec<[u64; 2]>,
    object_count: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ReadCounts {
    pub(crate) resolved: usize,
    pub(crate) missing: usize,
}

impl SavedNativeReader {
    pub(crate) fn mount(
        world: NativeObjects,
        ordinals: impl IntoIterator<Item = (u32, u64)>,
    ) -> Result<Self> {
        let mut by_ordinal = BTreeMap::new();
        let mut bindings = Vec::new();
        for (ordinal, guid) in ordinals {
            let handle = world
                .handle_for_guid(guid)
                .context("native object was not materialized")?;
            ensure!(
                by_ordinal.insert(ordinal, handle).is_none(),
                "duplicate saved native object ordinal"
            );
            let index = world
                .get(handle)
                .and_then(|object| object.managed_record)
                .context("native object lacks its managed script link")?;
            bindings.push([guid, u64::from(index)]);
        }

        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        ensure!(
            readers.active.is_none(),
            "saved native reader already mounted"
        );
        let slot = readers
            .last_slot
            .checked_add(1)
            .filter(|slot| *slot <= READER_SLOT_MASK)
            .context("saved native reader handles exhausted")?;
        readers.last_slot = slot;
        let handle = READER_TAG | slot;
        let object_count = world.len();
        readers.active = Some(Reader {
            handle,
            world,
            by_ordinal,
            counts: ReadCounts::default(),
        });
        Ok(Self {
            handle,
            bindings,
            object_count,
        })
    }

    pub(crate) fn handle(&self) -> u32 {
        self.handle
    }

    pub(crate) fn bindings(&self) -> &[[u64; 2]] {
        &self.bindings
    }

    pub(crate) fn object_count(&self) -> usize {
        self.object_count
    }

    pub(crate) fn counts(&self) -> Result<ReadCounts> {
        READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?
            .active
            .as_ref()
            .filter(|reader| reader.handle == self.handle)
            .map(|reader| reader.counts)
            .context("saved native reader was unmounted")
    }
}

impl Drop for SavedNativeReader {
    fn drop(&mut self) {
        let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
        if readers
            .active
            .as_ref()
            .is_some_and(|reader| reader.handle == self.handle)
        {
            readers.active = None;
        }
    }
}

pub(crate) fn load_object(handle: u32, ordinal: i32) -> u32 {
    let Ok(ordinal) = u32::try_from(ordinal) else {
        return INVALID_NATIVE_OBJECT;
    };
    let Ok(mut readers) = READERS.lock() else {
        return INVALID_NATIVE_OBJECT;
    };
    let Some(reader) = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == handle)
    else {
        return INVALID_NATIVE_OBJECT;
    };
    let object = reader.by_ordinal.get(&ordinal).copied();
    if let Some(object) = object.filter(|object| reader.world.get(*object).is_some()) {
        reader.counts.resolved = reader.counts.resolved.saturating_add(1);
        object
    } else {
        reader.counts.missing = reader.counts.missing.saturating_add(1);
        INVALID_NATIVE_OBJECT
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_world::native_objects::NativeObjectState;

    #[test]
    fn resolves_only_materialized_objects_for_the_owning_reader() -> Result<()> {
        let guid = 0x1234_5678_8765_4321;
        let fixture = || {
            NativeObjects::from_saved([NativeObjectState {
                guid,
                group: 99,
                group_origin: [0.; 3],
                group_heading: 0.,
                catalog: None,
                preset: None,
                visual: None,
                managed_record: Some(11),
                transform: None,
            }])
        };
        let world = fixture()?;
        let object = world.handle_for_guid(guid).unwrap();
        let reader = SavedNativeReader::mount(world, [(17, guid)])?;
        let handle = reader.handle();
        assert_eq!(reader.bindings(), [[guid, 11]]);
        assert_eq!(reader.object_count(), 1);
        assert_eq!(handle >> 24, 0x41);
        assert_eq!(load_object(handle, 17), object);
        assert_eq!(load_object(handle, 18), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, -1), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(0, 17), INVALID_NATIVE_OBJECT);
        assert_eq!(reader.counts()?.resolved, 1);
        assert_eq!(reader.counts()?.missing, 1);
        drop(reader);
        assert_eq!(load_object(handle, 17), INVALID_NATIVE_OBJECT);
        let replacement = SavedNativeReader::mount(fixture()?, [(17, guid)])?;
        assert_ne!(replacement.handle(), handle);
        assert_eq!(load_object(handle, 17), INVALID_NATIVE_OBJECT);
        assert_ne!(load_object(replacement.handle(), 17), object);
        Ok(())
    }
}
