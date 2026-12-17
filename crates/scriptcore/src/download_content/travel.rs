//! The current save owns all its companion databases. Travelling Sim
//! descriptions live in TravelDB. Their dependencies stay in the exporting
//! world's ExportDB and are copied into the target world on import.

use oh_dbpf::{Package, Tgi};
use oh_formats::types::SIME;
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    sync::{Arc, PoisonError, RwLock},
};

pub(super) const TRAVEL: &str = "TravelDB.package";

#[derive(Default)]
pub(super) struct Layer {
    original: Option<Arc<Package>>,
    updates: BTreeMap<Tgi, Option<Vec<u8>>>,
}

impl Layer {
    pub(super) fn read(&self, key: &Tgi) -> Option<Vec<u8>> {
        if let Some(value) = self.updates.get(key) {
            return value.clone();
        }
        let package = self.original.as_ref()?;
        let entry = package
            .entries()
            .iter()
            .find(|r| r.tgi == *key && r.has_stream())?;
        Some(package.read(entry).ok()?.into_owned())
    }
    pub(super) fn contains(&self, key: &Tgi) -> bool {
        self.updates.get(key).map_or_else(
            || {
                self.original
                    .iter()
                    .any(|p| p.entries().iter().any(|r| r.tgi == *key && r.has_stream()))
            },
            Option::is_some,
        )
    }
    pub(super) fn keys(&self, ty: u32) -> Vec<Tgi> {
        let mut keys: std::collections::BTreeSet<Tgi> = self
            .original
            .iter()
            .flat_map(|p| p.entries())
            .filter(|r| r.tgi.type_id == ty && r.has_stream())
            .map(|r| r.tgi)
            .collect();
        for (key, bytes) in &self.updates {
            if key.type_id != ty {
                continue;
            }
            if bytes.is_some() {
                keys.insert(*key);
            } else {
                keys.remove(key);
            }
        }
        keys.into_iter().collect()
    }
    pub(super) fn put(&mut self, key: Tgi, data: Vec<u8>) {
        self.updates.insert(key, Some(data));
    }
}

#[derive(Default)]
pub(crate) struct Companions {
    files: BTreeMap<OsString, Layer>,
    pub(super) export: OsString,
}

impl Companions {
    /// Flush both export overlays and the in-memory photo index into the
    /// unpublished copy of a save. A retained photo uses its original stream.
    pub(crate) fn write_files(
        &self,
        dir: &std::path::Path,
        photos: &BTreeMap<Tgi, Option<Arc<[u8]>>>,
    ) -> anyhow::Result<()> {
        let missing = Layer::default();
        let travel = OsStr::new(TRAVEL);
        let extra = (self.get(travel).is_none() && photos.values().any(Option::is_some))
            .then_some((travel, &missing));
        for (name, layer) in self
            .files
            .iter()
            .map(|(name, data)| (name.as_os_str(), data))
            .chain(extra)
        {
            let db = name.eq_ignore_ascii_case(travel);
            if !db && layer.updates.is_empty() {
                continue;
            }
            anyhow::ensure!(super::disk::valid(name), "invalid companion file name");
            let mut writer = oh_dbpf::PackageWriter::new();
            if let Some(package) = &layer.original {
                for (i, entry) in package.entries().iter().enumerate() {
                    let key = &entry.tgi;
                    if layer.updates.contains_key(key)
                        || (db
                            && entry.has_stream()
                            && crate::photo_resource::is_photo(key)
                            && !matches!(photos.get(key), Some(None)))
                    {
                        continue;
                    }
                    writer.copy_entry(package, i)?;
                }
            }
            for (&key, change) in &layer.updates {
                if let Some(bytes) = change {
                    writer.add(key, bytes, true)?;
                }
            }
            if db {
                for (&key, image) in photos {
                    if let Some(bytes) = image {
                        if !layer.updates.contains_key(&key) {
                            writer.add(key, bytes, true)?;
                        }
                    }
                }
            }
            std::fs::write(dir.join(name), writer.finish()?)?;
        }
        Ok(())
    }

    pub(crate) fn mount(
        &mut self,
        world: &str,
        files: impl Iterator<Item = (OsString, Arc<Package>)>,
    ) {
        self.export = format!(
            "{}ExportDB.package",
            world.rsplit_once('.').map_or(world, |(name, _)| name)
        )
        .into();
        for (name, package) in files {
            self.files.entry(name).or_default().original = Some(package);
        }
    }
    pub(super) fn get(&self, name: &OsStr) -> Option<&Layer> {
        self.files.get(name).or_else(|| {
            self.files
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v)
        })
    }
    pub(super) fn update(&mut self, name: &OsStr) -> &mut Layer {
        let key = self
            .files
            .keys()
            .find(|k| k.eq_ignore_ascii_case(name))
            .map_or_else(|| name.to_owned(), Clone::clone);
        self.files.entry(key).or_default()
    }
}

pub(super) fn active() -> Option<Arc<RwLock<Companions>>> {
    crate::save_resource_scope::companions()
}

pub(super) fn sim_keys() -> Vec<Tgi> {
    active()
        .and_then(|files| {
            files
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .get(OsStr::new(TRAVEL))
                .map(|db| db.keys(SIME))
        })
        .unwrap_or_default()
}

/// The travelling description owns the copied portraits. Missing input
/// sizes are skipped. The target image is deliberately in group zero.
pub(crate) fn copy_portraits(cache: u64, images: Vec<(Tgi, Vec<u8>)>) {
    let Some(files) = active() else { return };
    let mut owner = files.write().unwrap_or_else(PoisonError::into_inner);
    if !active().is_some_and(|other| Arc::ptr_eq(&files, &other)) {
        return;
    }
    let path = OsStr::new(TRAVEL);
    let key = Tgi {
        type_id: SIME,
        group: 1,
        instance: cache,
    };
    if owner.get(path).is_some_and(|db| db.contains(&key)) {
        let db = owner.update(path);
        for (id, bytes) in images {
            db.put(id, bytes)
        }
    }
}

pub(crate) fn read_sim(key: &Tgi) -> Option<Vec<u8>> {
    let files = active()?;
    let files = files.read().unwrap_or_else(PoisonError::into_inner);
    files.get(OsStr::new(TRAVEL))?.read(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn companion_names_preserve_dots_and_fold_ascii_case() {
        let mut db = Companions::default();
        db.mount("Town.v2_0x12345678.nhd", std::iter::empty());
        assert_eq!(db.export, OsStr::new("Town.v2_0x12345678ExportDB.package"));
        let key = Tgi {
            type_id: SIME,
            group: 1,
            instance: 2,
        };
        db.update(OsStr::new(TRAVEL)).put(key, vec![1]);
        db.update(OsStr::new("TRAVELDB.package")).put(key, vec![2]);
        assert_eq!(db.files.len(), 1);
        assert_eq!(
            db.get(OsStr::new(TRAVEL)).unwrap().read(&key),
            Some(vec![2])
        );
    }
}
