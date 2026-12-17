//! Resource provenance uses every contributing database. A mod can replace the
//! visible stream without changing the classification of an installed key.

use oh_dbpf::{Package, Tgi};
use oh_formats::types::SIME;
use std::{collections::BTreeMap, path::PathBuf, sync::LazyLock};

use super::launcher;
use crate::{resources, save_resource_scope};

pub(crate) fn enabled() -> i8 {
    static ENABLED: LazyLock<bool> = LazyLock::new(|| {
        launcher::option("CustomContent", "EnableCustomContent")
            .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
    });
    i8::from(*ENABLED)
}

pub(crate) fn overlay() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("OPENHOOD_BOOT_SCRATCH").filter(|s| !s.is_empty())?)
            .join("content"),
    )
}

pub(crate) fn directories(name: &str) -> impl Iterator<Item = PathBuf> + '_ {
    [overlay(), launcher::profile()]
        .into_iter()
        .flatten()
        .map(move |p| p.join(name))
}

pub(super) struct SimIndex {
    pub(super) local: Tgi,
    pub(super) package: [u64; 2],
    pub(super) category: u32,
    pub(super) original: Option<Tgi>,
    pub(super) name: Vec<u16>,
    pub(super) flags: u32,
}

pub(super) struct Reader<'a>(pub(super) &'a [u8]);
impl Reader<'_> {
    pub(super) fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let out = self.0.get(..N)?.try_into().ok()?;
        self.0 = &self.0[N..];
        Some(out)
    }
    pub(super) fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.bytes()?))
    }
    pub(super) fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes()?))
    }
    pub(super) fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.bytes()?))
    }
    pub(super) fn key(&mut self) -> Option<Tgi> {
        Some(resources::managed_key(self.bytes()?))
    }
    pub(super) fn id(&mut self) -> Option<[u64; 2]> {
        Some([self.u64()?, self.u64()?])
    }
    pub(super) fn text(&mut self) -> Option<Vec<u16>> {
        let len = (self.u32()? as usize).checked_mul(2)?;
        let data = self.0.get(..len)?;
        self.0 = &self.0[len..];
        Some(
            data.chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect(),
        )
    }
}

fn read_index(bytes: &[u8]) -> Option<Vec<SimIndex>> {
    let mut input = Reader(bytes);
    let version = input.u16()?;
    if !(1..=4).contains(&version) {
        return None;
    }
    let count = input.u32()? as usize;
    if count > input.0.len() / 36 {
        return None;
    }
    let mut records = Vec::new();
    for _ in 0..count {
        records.push(SimIndex {
            local: input.key()?,
            package: input.id()?,
            category: input.u32()?,
            original: if version >= 2 {
                Some(input.key()?)
            } else {
                None
            },
            name: if version >= 3 {
                input.text()?
            } else {
                Vec::new()
            },
            flags: if version >= 4 { input.u32()? } else { 0 },
        });
    }
    Some(records)
}

pub(super) const SIM_INDEX: Tgi = Tgi {
    type_id: 0x0704_6b39,
    group: 0,
    instance: 0,
};

pub(super) fn sim_index() -> Option<Vec<SimIndex>> {
    let path = directories("SavedSims")
        .map(|p| p.join("downloadedsims.index"))
        .find(|p| p.is_file())?;
    let pkg = Package::open(path).ok()?;
    let key = SIM_INDEX;
    let entry = pkg.entries().iter().find(|e| e.tgi == key)?;
    read_index(&pkg.read(entry).ok()?)
}

static SAVED: std::sync::Mutex<Option<BTreeMap<Tgi, PathBuf>>> = std::sync::Mutex::new(None);

pub(super) fn invalidate_sims() {
    *SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

pub(crate) fn saved_resource(key: Tgi) -> Option<Vec<u8>> {
    if let Some(bytes) = super::install::resource(key) {
        return Some(bytes);
    }
    if let Some(bytes) = resources::user_presets::color(key) {
        return Some(bytes);
    }
    let path = SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(sim_files)
        .get(&key)?
        .clone();
    super::packages::from_package(&path, key, |bytes| Some(bytes.to_vec()))
}

pub(super) fn saved_sims() -> BTreeMap<Tgi, PathBuf> {
    sim_files()
        .into_iter()
        .filter(|(k, _)| k.type_id == SIME)
        .collect()
}

fn sim_files() -> BTreeMap<Tgi, PathBuf> {
    let mut files = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for root in directories("SavedSims") {
        let Ok(dir) = std::fs::read_dir(root) else {
            continue;
        };
        for item in dir.flatten() {
            let path = item.path();
            if super::disk::removed("SavedSims", &item.file_name()) {
                continue;
            }
            if (!item.file_name().eq_ignore_ascii_case("SavedSims.cache")
                && !path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("sim")))
                || !item.file_type().is_ok_and(|t| t.is_file())
            {
                continue;
            }
            if !seen.insert(item.file_name().to_ascii_lowercase()) {
                continue;
            }
            let Ok(package) = Package::open(&path) else {
                continue;
            };
            for row in package.entries().iter().filter(|r| r.has_stream()) {
                files.entry(row.tgi).or_insert_with(|| path.clone());
            }
        }
    }
    files
}

fn installed(label: &str) -> bool {
    label == "Base game" || label.starts_with("EP") || label.starts_with("SP")
}

pub(crate) fn source(bytes: [u8; 16]) -> u32 {
    let key = resources::managed_key(bytes);
    let base = resources::installed_resource_exists(&key);
    if base == Some(true) {
        return 1;
    }
    if super::install::contains(&key) {
        return 2;
    }
    let mut local = save_resource_scope::contains(&key)
        || crate::sim_builder::user_outfits::contains(&key)
        || resources::user_presets::has_color(key);
    if let Ok(vfs) = resources::player_vfs() {
        if let Some(winner) = vfs.get(&key) {
            if let Some((_, label)) = vfs.source(&winner) {
                if installed(label)
                    || (base.is_none() && vfs.has_source(&key, installed).unwrap_or(false))
                {
                    return 1;
                }
                if label == "DCCache" || vfs.has_source(&key, |s| s == "DCCache").unwrap_or(false) {
                    return 2;
                }
                local |= !resources::user_presets::removed_color(key);
            }
        }
    }
    if key.type_id == SIME {
        local |= saved_sims().contains_key(&key);
        if local
            && sim_index()
                .into_iter()
                .flatten()
                .any(|v| v.local == key && matches!(v.category, 1..=3))
        {
            return 2;
        }
    }
    if local {
        3
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_versions_are_bounded_and_keep_both_key_spaces() {
        for version in 1u16..=4 {
            let mut data = version.to_le_bytes().to_vec();
            data.extend(1u32.to_le_bytes());
            data.extend([4u8; 16]);
            data.extend(5u64.to_le_bytes());
            data.extend(6u64.to_le_bytes());
            data.extend(2u32.to_le_bytes());
            if version >= 2 {
                data.extend([8u8; 16]);
            }
            if version >= 3 {
                data.extend(1u32.to_le_bytes());
                data.extend(0xd800u16.to_le_bytes());
            }
            if version >= 4 {
                data.extend(7u32.to_le_bytes());
            }
            let rows = read_index(&data).unwrap();
            let item = &rows[0];
            assert_eq!(item.local, resources::managed_key([4; 16]));
            assert_eq!(
                item.original,
                (version >= 2).then(|| resources::managed_key([8; 16]))
            );
            assert_eq!(item.package, [5, 6]);
            assert_eq!(item.category, 2);
            assert_eq!(item.name.len(), usize::from(version >= 3));
            assert_eq!(item.flags, if version >= 4 { 7 } else { 0 });
            for end in 0..data.len() {
                assert!(read_index(&data[..end]).is_none())
            }
        }
    }
}
