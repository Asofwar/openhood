//! The player package is immutable. Rewrite its complete DBPF in the
//! profile overlay, publishing the new index only after a successful write.

use std::{borrow::Cow, collections::BTreeMap, ffi::OsStr, fs, io};

use anyhow::{ensure, Result};
use oh_dbpf::{Package, PackageWriter, Tgi};

use crate::download_content::{disk, source};

pub(super) const FILE: &str = "userPresets.package";

#[derive(Default)]
pub(super) struct Profile {
    package: Option<Package>,
    index: BTreeMap<Tgi, usize>,
    pub(super) overlay: bool,
}

pub(super) fn save(bytes: &[u8]) -> io::Result<()> {
    disk::write("", OsStr::new(FILE), bytes)
}

impl Profile {
    pub(super) fn open() -> Result<Self> {
        let Some(path) = disk::file("", OsStr::new(FILE)) else {
            return Ok(Self::default());
        };
        // Do not hold a Windows mapping across atomic replacement of the overlay.
        let overlay = source::overlay().is_some_and(|root| path.starts_with(root));
        Ok(Self::from_package(
            Package::from_bytes(fs::read(path)?)?,
            overlay,
        ))
    }

    pub(super) fn from_package(package: Package, overlay: bool) -> Self {
        let index = package
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| e.has_stream())
            .map(|(i, e)| (e.tgi, i))
            .collect();
        Self {
            package: Some(package),
            index,
            overlay,
        }
    }

    pub(super) fn keys(&self, ty: u32) -> impl Iterator<Item = Tgi> + '_ {
        self.index.keys().copied().filter(move |k| k.type_id == ty)
    }

    pub(super) fn contains(&self, key: Tgi) -> bool {
        self.index.contains_key(&key)
    }

    pub(super) fn read(&self, key: Tgi) -> Option<Cow<'_, [u8]>> {
        let package = self.package.as_ref()?;
        package
            .read(package.entries().get(*self.index.get(&key)?)?)
            .ok()
    }

    pub(super) fn change(
        &mut self,
        key: Tgi,
        data: Option<&[u8]>,
        save: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> Result<()> {
        ensure!(data.is_some() || self.contains(key), "no user preset {key}");
        let mut out = PackageWriter::new();
        if let Some(package) = &self.package {
            for e in package.entries() {
                if e.tgi != key {
                    // In particular, do not drop unreadable neighbours on a failed edit.
                    out.add(e.tgi, &package.read(e)?, e.compressed)?;
                }
            }
        }
        if let Some(data) = data {
            out.add(key, data, true)?;
        }
        let bytes = out.finish()?;
        let updated = Self::from_package(Package::from_slice(&bytes)?, true);
        save(&bytes)?;
        *self = updated;
        Ok(())
    }
}
