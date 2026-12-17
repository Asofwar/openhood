//! Loose user SIMO and coat resources. Live handles own the decoded snapshot,
//! so removing a directory entry only affects future lookups.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs, io,
    sync::{Arc, LazyLock, Mutex},
};

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::types;

use super::{
    cache::{catalog_category, Snapshot},
    next_random, with,
};
use crate::{
    download_content::{disk, publish::outfit, source},
    game_locale::string_key,
    resources,
};

const DIR: &str = "SavedOutfits";
pub(crate) const COAT: u32 = 0xdea2_951c;
const COAT_COMPONENTS: u64 = 0x0060_0000_0000_0000;

pub(crate) fn is_outfit(ty: u32) -> bool {
    matches!(ty, types::SIMO | COAT)
}

fn base_key(mask: u64, flags: u32, group: u32) -> Tgi {
    if mask == COAT_COMPONENTS {
        Tgi {
            type_id: COAT,
            group: group | (flags & 0xcf00),
            instance: 0,
        }
    } else {
        Tgi {
            type_id: types::SIMO,
            group,
            instance: 0,
        }
    }
}

fn filename(key: Tgi) -> OsString {
    let ext = if key.type_id == COAT {
        "coatSet"
    } else {
        "simOutfit"
    };
    format!("0x{:08x}!0x{:016x}.{ext}", key.group, key.instance).into()
}

fn number(text: &str, wide: bool) -> Option<u64> {
    let token = text.rsplit('_').next()?;
    let digits = match token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        Some(s) => s,
        None if token.as_bytes().first()?.is_ascii_digit() => token,
        _ => return None,
    };
    if digits.len() != 8 && !(wide && digits.len() == 16) {
        return None;
    }
    u64::from_str_radix(digits, 16).ok()
}

fn parse_name(name: &OsStr) -> Option<Tgi> {
    let (stem, ext) = name.to_str()?.split_once('.')?;
    let type_id = if ext.eq_ignore_ascii_case("simOutfit") {
        types::SIMO
    } else if ext.eq_ignore_ascii_case("coatSet") {
        COAT
    } else {
        u32::try_from(number(ext, false)?)
            .ok()
            .filter(|&t| is_outfit(t))?
    };
    let (group, id) = match stem.split_once('!') {
        Some((group, id)) => (
            number(group, false).map_or_else(
                || crate::native::group_name_hash(group.encode_utf16()),
                |n| n as u32,
            ),
            id,
        ),
        None => (0, stem),
    };
    let instance = if id.is_empty() {
        u64::MAX
    } else {
        number(id, true).unwrap_or_else(|| string_key(&id.encode_utf16().collect::<Vec<_>>()))
    };
    Some(Tgi {
        type_id,
        group,
        instance,
    })
}

struct Record {
    name: OsString,
    bytes: Option<Arc<[u8]>>,
}

#[derive(Default)]
struct Database(BTreeMap<Tgi, Record>);

static OUTFITS: LazyLock<Mutex<Database>> = LazyLock::new(|| Mutex::new(Database::open()));

impl Database {
    fn open() -> Self {
        let mut db = Self::default();
        for dir in source::directories(DIR) {
            let Ok(files) = fs::read_dir(dir) else {
                continue;
            };
            for file in files.flatten() {
                let name = file.file_name();
                let Some(key) = parse_name(&name) else {
                    continue;
                };
                if file.file_type().is_ok_and(|t| t.is_file()) && !disk::removed(DIR, &name) {
                    db.0.entry(key).or_insert(Record { name, bytes: None });
                }
            }
        }
        db
    }

    fn data(
        &mut self,
        key: Tgi,
        read: impl FnOnce(&OsStr) -> Option<Vec<u8>>,
    ) -> Option<Arc<[u8]>> {
        let row = self.0.get_mut(&key)?;
        if let Some(data) = &row.bytes {
            return Some(data.clone());
        }
        let data: Arc<[u8]> = read(&row.name)?.into();
        row.bytes = Some(data.clone());
        Some(data)
    }

    fn store(
        &mut self,
        mut key: Tgi,
        data: Vec<u8>,
        mut seed: u32,
        write: impl FnOnce(&OsStr, &[u8]) -> io::Result<()>,
    ) -> Result<Option<Tgi>> {
        for _ in 0..100 {
            let high = u64::from(next_random(&mut seed));
            key.instance = high << 32 | u64::from(next_random(&mut seed));
            if let std::collections::btree_map::Entry::Vacant(slot) = self.0.entry(key) {
                let name = filename(key);
                write(&name, &data)?;
                slot.insert(Record {
                    name,
                    bytes: Some(data.into()),
                });
                return Ok(Some(key));
            }
        }
        Ok(None)
    }

    fn free(&mut self, key: Tgi, delete: impl FnOnce(&OsStr) -> bool) -> bool {
        if !self.0.get(&key).is_some_and(|row| delete(&row.name)) {
            return false;
        }
        self.0.remove(&key);
        true
    }
}

pub(crate) fn data(key: Tgi) -> Option<Arc<[u8]>> {
    if !is_outfit(key.type_id) {
        return None;
    }
    OUTFITS
        .lock()
        .ok()?
        .data(key, |name| fs::read(disk::file(DIR, name)?).ok())
}

pub(crate) fn contains(key: &Tgi) -> bool {
    is_outfit(key.type_id) && OUTFITS.lock().is_ok_and(|db| db.0.contains_key(key))
}

pub(crate) fn keys(ty: u32) -> Vec<Tgi> {
    if !is_outfit(ty) {
        return Vec::new();
    }
    OUTFITS
        .lock()
        .map(|db| db.0.keys().copied().filter(|k| k.type_id == ty).collect())
        .unwrap_or_default()
}

pub(crate) fn free(bytes: [u8; 16]) -> bool {
    let key = resources::managed_key(bytes);
    is_outfit(key.type_id)
        && OUTFITS
            .lock()
            .is_ok_and(|mut db| db.free(key, |name| disk::remove(DIR, name)))
}

fn snapshot(handle: u32, mask: u64) -> Result<Option<Snapshot>> {
    let Some(result) = with(handle, |b| Some(Snapshot::capture(b, mask))) else {
        return Ok(None);
    };
    let mut snapshot = result?;
    snapshot.select_parts(catalog_category);
    Ok(Some(snapshot))
}

fn store(snapshot: &Snapshot) -> Result<Option<Tgi>> {
    let outfit = snapshot.outfit();
    let key = base_key(outfit.uniform_components, outfit.age_gender_species, 2);
    let bytes = outfit.encode()?;
    let Ok(mut db) = OUTFITS.lock() else {
        return Ok(None);
    };
    db.store(key, bytes, crate::random::clock_seed(), |name, data| {
        disk::write(DIR, name, data)
    })
}

pub(crate) fn save(handle: u32, mask: u64) -> [u8; 16] {
    let key = snapshot(handle, mask).and_then(|snapshot| match snapshot {
        Some(snapshot) => store(&snapshot),
        None => Ok(None),
    });
    resources::managed_key_bytes(key.unwrap_or_else(|error| {
        eprintln!("Cannot save user outfit: {error:#}");
        None
    }))
}

fn export(handle: u32, title: &[u16], description: &[u16], mask: u64) -> Result<Option<()>> {
    // The full portrait and subset must see exactly the same editor state.
    // Keep the compositor programs alive across subsequent edits and callbacks.
    let Some((full, recipes)) = with(handle, |b| {
        let recipes = b
            .parts
            .iter()
            .flat_map(|part| {
                part.channels
                    .iter()
                    .flatten()
                    .flatten()
                    .chain(part.bindings.values())
            })
            .filter_map(|m| Some((m.key, m.recipe.clone()?)))
            .collect::<BTreeMap<_, _>>();
        Some((Snapshot::capture(b, u64::MAX), recipes))
    }) else {
        return Ok(None);
    };
    let mut full = full?;
    full.select_parts(catalog_category);
    let Some(preview) = store(&full)? else {
        return Ok(None);
    };
    full.restrict(mask);
    let selected = full.outfit();
    let key = Tgi {
        instance: string_key(title),
        ..base_key(mask, selected.age_gender_species, 0)
    };
    Ok(outfit::submit(
        key,
        selected,
        recipes,
        preview,
        String::from_utf16_lossy(title),
        String::from_utf16_lossy(description),
    ))
}

pub(crate) fn share(
    handle: u32,
    title: Option<Vec<u16>>,
    description: Option<Vec<u16>>,
    mask: u64,
) -> bool {
    let Some(title) = title else { return false };
    match export(
        handle,
        &title,
        description.as_deref().unwrap_or_default(),
        mask,
    ) {
        Ok(accepted) => accepted.is_some(),
        Err(error) => {
            eprintln!("Cannot prepare outfit export: {error:#}");
            false
        }
    }
}

#[cfg(test)]
mod tests;
