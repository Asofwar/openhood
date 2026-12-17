//! Native CAS slider handles. Lookups are by full resource key, with the
//! current save taking precedence over the installed catalog.

use crate::{resource_handle, resources, save_resource_scope};
use oh_dbpf::Tgi;
use oh_formats::{
    morphs::{parse_blend_unit, BlendUnit},
    types,
};
use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

static UNITS: Mutex<BTreeMap<u32, BlendUnit>> = Mutex::new(BTreeMap::new());

fn handles() -> MutexGuard<'static, BTreeMap<u32, BlendUnit>> {
    UNITS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read(key: Tgi) -> Option<BlendUnit> {
    if key.type_id != types::BLEND_UNIT {
        return None;
    }
    if let Some(unit) =
        save_resource_scope::with_resource(&key, |bytes| Ok(parse_blend_unit(bytes)?)).ok()?
    {
        return Some(unit);
    }
    let catalog = resources::player_vfs().ok()?;
    parse_blend_unit(&catalog.read(&catalog.get(&key)?).ok()?).ok()
}

pub(crate) fn load(key: [u8; 16]) -> u32 {
    let Some(unit) = read(resources::managed_key(key)) else {
        return 0;
    };
    let handle = resource_handle::allocate();
    if handle != 0 {
        handles().insert(handle, unit);
    }
    handle
}

/// The three blend imports share a single release operation.
pub(crate) fn free(handle: u32) {
    let unit = handles().remove(&handle).is_some();
    if unit || crate::facial_blend::remove(handle) || crate::compound_blend::remove(handle) {
        resource_handle::release(handle);
    }
}

pub(crate) fn get<T: Default>(handle: u32, read: impl FnOnce(&BlendUnit) -> T) -> T {
    handles().get(&handle).map_or_else(T::default, read)
}

pub(crate) fn key(handle: u32, index: u32) -> [u8; 16] {
    // The second slot is zero for a single-key slider. Out-of-range
    // indices select the first slot, even when only one was populated.
    let slot = usize::from(index == 1);
    resources::managed_key_bytes(get(handle, |unit| unit.keys.get(slot).copied()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_key_has_a_distinct_empty_second_slot_and_shared_release() -> anyhow::Result<()> {
        use oh_dbpf::{Package, PackageWriter};
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let slider = Tgi {
            type_id: types::BLEND_UNIT,
            group: 2,
            instance: 10,
        };
        let face = Tgi {
            type_id: types::FACE,
            group: 7,
            instance: 31,
        };
        let bytes = resources::managed_key_bytes(Some(face));
        let words = |list: &[u32]| {
            list.iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let mut data = words(&[3, 33, 20, 7, 2, 1, 0]);
        data.push(0);
        data.extend(words(&[11, 8, u32::MAX, 1]));
        data.extend(bytes);
        let mut writer = PackageWriter::new();
        writer.add(slider, &data, true)?;
        let package = std::sync::Arc::new(Package::from_bytes(writer.finish()?)?);
        let mount = save_resource_scope::mount_saved_world(package, None, None)?;
        let handle = load(resources::managed_key_bytes(Some(slider)));
        drop(mount);
        assert_eq!(handle >> 24, 0x35);
        assert_eq!(get(handle, |u| u.localization), 0x2_0000_0007);
        assert_eq!(get(handle, |u| u.sort_index), -1);
        assert_eq!(key(handle, 0), bytes);
        assert_eq!(key(handle, 1), [0; 16]);
        assert_eq!(key(handle, u32::MAX), bytes);
        crate::compound_blend::free(handle);
        assert_eq!(key(handle, 0), [0; 16]);
        free(handle);
        Ok(())
    }
}
