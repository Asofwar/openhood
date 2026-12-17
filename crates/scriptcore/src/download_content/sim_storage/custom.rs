//! A custom Sim is queued for script preparation. Write one complete DBPF
//! after all images have been returned. No edit lock crosses a delegate.
use super::*;
use crate::{
    thumbnail_frame::PortraitV1,
    thumbnail_manager::{portraits, preparation},
};
use std::{collections::BTreeMap, ffi::OsString};

const CACHE: &str = "SavedSims.cache";
const FOLDER: &str = "SavedSims";
type Streams = BTreeMap<Tgi, Vec<u8>>;

fn copy_cache(add: &Streams, remove: Option<Tgi>) -> Option<()> {
    let name = OsStr::new(CACHE);
    let mut db = PackageWriter::new();
    if let Some(path) = disk::file(FOLDER, name) {
        let package = oh_dbpf::Package::open(path).ok()?;
        let mut seen = BTreeSet::new();
        for row in package.entries() {
            if row.has_stream()
                && Some(row.tgi) != remove
                && !add.contains_key(&row.tgi)
                && seen.insert(row.tgi)
            {
                db.add(row.tgi, &package.read(row).ok()?, true).ok()?;
            }
        }
    } else if remove.is_some() {
        return None;
    }
    for (&key, bytes) in add {
        db.add(key, bytes, true).ok()?
    }
    disk::write(FOLDER, name, &db.finish().ok()?).ok()
}

pub(super) fn remove(name: &OsStr, key: Tgi) -> bool {
    let removed = if name.eq_ignore_ascii_case(CACHE) {
        copy_cache(&Streams::new(), Some(key)).is_some()
    } else {
        disk::remove(FOLDER, name)
    };
    if removed {
        source::invalidate_sims()
    }
    removed
}

fn filename(base: &OsStr) -> Option<OsString> {
    if base.is_empty() {
        loop {
            let upper = super::super::object_guid(|_| false)?;
            let lower = super::super::object_guid(|_| false)?;
            let name = OsString::from(format!("{upper:016x}{lower:016x}.sim"));
            if disk::file(FOLDER, &name).is_none() {
                return Some(name);
            }
        }
    }
    for suffix in 0..=i32::MAX {
        let mut name = base.to_owned();
        if suffix > 0 {
            name.push(suffix.to_string())
        }
        name.push(".sim");
        if disk::file(FOLDER, &name).is_none() {
            return Some(name);
        }
    }
    None
}

fn write(mut streams: Streams, name: &OsStr, description: Vec<u8>) -> Option<Tgi> {
    let _guard = EDIT.lock().unwrap_or_else(PoisonError::into_inner);
    let existing = source::saved_sims();
    let key = remap::fresh(
        Tgi {
            type_id: SIME,
            group: 0,
            instance: 0,
        },
        |k| existing.contains_key(k) || streams.contains_key(k),
    )?;
    streams.insert(key, description);
    if super::super::launcher::sim_mode() == 1 {
        let name = filename(name)?;
        let mut db = PackageWriter::new();
        for (id, bytes) in streams {
            db.add(id, &bytes, true).ok()?
        }
        disk::write(FOLDER, &name, &db.finish().ok()?).ok()?;
    } else {
        copy_cache(&streams, None)?;
    }
    source::invalidate_sims();
    Some(key)
}

pub(super) fn submit(
    mut transfer: Transfer,
    name: OsString,
    outfit: Tgi,
    trait_index: i32,
    age_gender: u32,
) -> Option<()> {
    let bytes = resource(&outfit)?;
    let mut entries = collect_resources(&mut transfer.keys, resources::managed_key([0; 16]));
    entries.insert(outfit, bytes.clone());
    let description = Description {
        transfer,
        flags: 0,
        bin: Vec::new(),
    }
    .encode()?;
    let indices = std::iter::once(-1).chain((trait_index > 0).then_some(trait_index));
    let requests = indices
        .map(|i| preparation::Request::outfit(outfit, i, 3))
        .collect::<Vec<_>>();
    let targets = requests
        .iter()
        .map(|r| {
            let (key, extent) = crate::windows::portrait_target(outfit, r.index, 3, 0, 0, 0)?;
            let request = PortraitV1 {
                outfit: outfit.into(),
                age_gender,
                index: r.index,
                camera: 0,
                extent,
                ..Default::default()
            };
            Some((key, request))
        })
        .collect::<Option<Vec<_>>>()?;
    preparation::submit(requests, move |scenes| {
        for ((key, request), scene) in targets.into_iter().zip(scenes) {
            if let Some(image) = portraits::render(request, &bytes, &scene) {
                entries.insert(key, image);
            }
        }
        if let Some(key) = write(entries, &name, description) {
            saved(key)
        } else {
            eprintln!("Could not persist a custom Sim")
        }
    });
    Some(())
}
