//! Import a closed set of Sim dependencies from the package containing the
//! description. No borrowed installation stream is ever rewritten in place.

use super::{packages, source::Reader};
use crate::{resources, save_resource_scope};
use oh_dbpf::Tgi;
use oh_formats::types::{SIMO, TXTC, TXTF};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{LazyLock, Mutex, PoisonError},
};

/// Both names of every resource of the installed packages. Someone who asks for
/// many fresh keys takes them once: a scan for each key was most of a lot's import.
pub(super) fn installed_keys() -> HashSet<Tgi> {
    let registry = packages::REGISTRY
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    names(registry.active.values())
}

fn names<'a>(packages: impl Iterator<Item = &'a packages::Cached>) -> HashSet<Tgi> {
    packages
        .flat_map(|p| &p.keys)
        .flat_map(|&(source, local)| [source, local])
        .collect()
}

pub(super) fn fresh(key: Tgi, used: impl Fn(&Tgi) -> bool) -> Option<Tgi> {
    let installed = |result: &Tgi| {
        packages::REGISTRY
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .active
            .values()
            .flat_map(|p| &p.keys)
            .any(|(source, local)| source == result || local == result)
    };
    draw(key, |result| used(result) || installed(result))
}

/// [`fresh`] for one key of many, with the [`installed_keys`] at hand.
pub(super) fn fresh_beside(
    key: Tgi,
    installed: &HashSet<Tgi>,
    used: impl Fn(&Tgi) -> bool,
) -> Option<Tgi> {
    draw(key, |result| used(result) || installed.contains(result))
}

fn draw(key: Tgi, used: impl Fn(&Tgi) -> bool) -> Option<Tgi> {
    static SEED: LazyLock<Mutex<u32>> = LazyLock::new(|| {
        Mutex::new(crate::random::configured_seed().unwrap_or_else(crate::random::clock_seed))
    });
    let mut seed = SEED.lock().unwrap_or_else(PoisonError::into_inner);
    let mut next = || {
        let value = u64::from(*seed) * 0x41c6_4e6d + 0x3039;
        *seed = value as u32;
        (value >> 16) as u32
    };
    for _ in 0..5000 {
        let instance = (u64::from(next()) << 32) | u64::from(next());
        // Localization tables keep their language byte across imports.
        let instance = if key.type_id == 0x2205_57da {
            (key.instance & 0xff00_0000_0000_0000) | (instance & 0x00ff_ffff_ffff_ffff)
        } else {
            instance
        };
        let result = Tgi { instance, ..key };
        if !used(&result)
            && !save_resource_scope::contains(&result)
            && !resources::player_vfs().is_ok_and(|v| v.get(&result).is_some())
        {
            return Some(result);
        }
    }
    None
}

pub(super) fn put_igt(bytes: &mut Vec<u8>, key: Tgi) {
    bytes.extend(key.instance.to_le_bytes());
    bytes.extend(key.group.to_le_bytes());
    bytes.extend(key.type_id.to_le_bytes());
}

pub(super) fn replace_table(ty: u32, bytes: &mut [u8], map: &BTreeMap<Tgi, Tgi>) -> Option<()> {
    if !matches!(ty, SIMO | TXTC | TXTF) || bytes == [0] {
        return Some(());
    }
    let mut header = Reader(bytes);
    let version = header.u32()?;
    if (ty == SIMO && version < 8) || (ty != SIMO && version < 6) {
        return Some(());
    }
    let offset = (header.u32()? as usize).checked_add(8)?;
    let mut header = Reader(bytes.get(offset..)?);
    let length = if ty == SIMO && version >= 21 {
        usize::from(header.u16()?)
    } else {
        usize::from(header.bytes::<1>()?[0])
    };
    if length.checked_mul(16)? != header.0.len() {
        return None;
    }
    let start = bytes.len() - header.0.len();
    for row in bytes.get_mut(start..)?.chunks_exact_mut(16) {
        let old = Reader(row).igt()?;
        if let Some(key) = map.get(&old) {
            row[..8].copy_from_slice(&key.instance.to_le_bytes());
            row[8..12].copy_from_slice(&key.group.to_le_bytes());
            row[12..].copy_from_slice(&key.type_id.to_le_bytes());
        }
    }
    Some(())
}

pub(super) fn sim(keys: &mut [Tgi], source: &super::travel::Layer) -> Option<()> {
    let owner = save_resource_scope::active_package().ok()??;
    let mut map = BTreeMap::new();
    let mut resources = BTreeMap::new();
    for &key in keys.iter() {
        if !matches!(key.type_id, SIMO | TXTC | TXTF) || map.contains_key(&key) {
            continue;
        }
        let Some(data) = source.read(&key) else {
            map.insert(key, crate::resources::managed_key([0; 16]));
            continue;
        };
        let local = fresh(key, |candidate| resources.contains_key(candidate))?;
        resources.insert(local, data);
        map.insert(key, local);
    }
    for (key, data) in &mut resources {
        replace_table(key.type_id, data, &map)?;
    }
    save_resource_scope::import_resources(&owner, resources).ok()?;
    for key in keys {
        if let Some(replacement) = map.get(key) {
            *key = *replacement
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A set with only one of the two names would hand out the other one.
    #[test]
    fn a_fresh_key_is_neither_name_of_an_installed_resource() {
        let key = |instance| Tgi {
            type_id: 11,
            group: 0,
            instance,
        };
        let package = packages::Cached {
            name: Vec::new(),
            enabled: false,
            kind: 0,
            dependencies: Vec::new(),
            keys: vec![(key(1), key(2)), (key(3), key(3))],
        };
        let installed = names([&package].into_iter());
        assert_eq!(installed, HashSet::from([key(1), key(2), key(3)]));
        let asked = std::cell::Cell::new(0);
        let fresh = fresh_beside(key(9), &installed, |_| {
            asked.set(asked.get() + 1);
            asked.get() == 1
        })
        .unwrap();
        assert_eq!((fresh.type_id, fresh.group, asked.get()), (11, 0, 2));
        assert!(!installed.contains(&fresh));
    }
}
