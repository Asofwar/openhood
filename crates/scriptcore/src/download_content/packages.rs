//! Package lookup spans three independent registries. Cache records use
//! network byte order per scalar, including each half of the package id.
//! Resource keys store their instance as low and high words in that order.

use super::source::{directories, sim_index, Reader};
use crate::resources::{managed_key, managed_key_bytes, task_string};
use oh_dbpf::{Package, Tgi};
use quick_xml::{events::Event, Reader as XmlReader};
use std::{
    collections::BTreeMap,
    ffi::c_void,
    path::PathBuf,
    ptr::null_mut,
    sync::{LazyLock, PoisonError, RwLock},
};

pub(super) type Id = [u64; 2];
const INDEX: Tgi = Tgi {
    type_id: 0x7672_f0c5,
    group: 0,
    instance: 0,
};
pub(super) const MANIFEST: Tgi = Tgi {
    type_id: 0x73e9_3eeb,
    group: 0,
    instance: 0,
};

pub(super) fn package_id(raw: [u8; 16]) -> Id {
    let n = u128::from_le_bytes(raw);
    [n as u64, (n >> 64) as u64]
}

pub(super) fn parse_id(units: &[u16]) -> Option<Id> {
    let mut input = units;
    while matches!(input.first(), Some(9..=13 | 32)) {
        input = &input[1..]
    }
    let negative = input.first() == Some(&45);
    if negative || input.first() == Some(&43) {
        input = &input[1..]
    }
    if matches!(input, [48, 88 | 120, ..]) {
        input = &input[2..]
    }
    let mut value = 0u128;
    let mut found = false;
    for &unit in input {
        let digit = match unit {
            48..=57 => unit - 48,
            65..=70 => unit - 55,
            97..=102 => unit - 87,
            _ => break,
        };
        value = (value << 4) | u128::from(digit);
        found = true;
    }
    if negative {
        value = value.wrapping_neg()
    }
    found.then(|| package_id(value.to_le_bytes()))
}

pub(super) struct Cached {
    pub(super) name: Vec<u16>,
    pub(super) enabled: bool,
    pub(super) kind: u32,
    pub(super) dependencies: Vec<Id>,
    pub(super) keys: Vec<(Tgi, Tgi)>,
}
impl Reader<'_> {
    fn big(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.bytes()?))
    }
    fn flag(&mut self) -> Option<bool> {
        Some(self.bytes::<1>()?[0] != 0)
    }
    fn big_id(&mut self) -> Option<Id> {
        Some([
            u64::from_be_bytes(self.bytes()?),
            u64::from_be_bytes(self.bytes()?),
        ])
    }
    fn big_key(&mut self) -> Option<Tgi> {
        Some(Tgi {
            type_id: self.big()?,
            group: self.big()?,
            instance: u64::from(self.big()?) | (u64::from(self.big()?) << 32),
        })
    }
    fn big_text(&mut self) -> Option<Vec<u16>> {
        let len = (self.big()? as usize).checked_mul(2)?;
        let units = self
            .0
            .get(..len)?
            .chunks_exact(2)
            .map(|v| u16::from_be_bytes([v[0], v[1]]))
            .collect();
        self.0 = &self.0[len..];
        Some(units)
    }
    fn cache_item(&mut self) -> Option<(Id, Cached)> {
        let v = self.big()?;
        if v > 10 {
            return None;
        }
        let enabled = v <= 1 || self.flag()?;
        let count = self.big()? as usize;
        let pairs = self.big()? as usize;
        let id = self.big_id()?;
        if count > self.0.len() / 16 {
            return None;
        }
        let dependencies = (0..count).map(|_| self.big_id()).collect::<Option<_>>()?;
        let kind = if v >= 5 { self.big()? } else { 0 };
        if v >= 6 {
            self.big()?;
        }
        if v >= 10 {
            self.big()?;
        }
        if v >= 7 {
            self.bytes::<2>()?;
        }
        if pairs > self.0.len() / 32 {
            return None;
        }
        let keys = (0..pairs)
            .map(|_| Some((self.big_key()?, self.big_key()?)))
            .collect::<Option<_>>()?;
        let name = self.big_text()?;
        self.big_text()?;
        if (3..=7).contains(&v) {
            self.big_key()?;
        }
        if v >= 4 {
            self.big_key()?;
        }
        if v >= 8 && self.flag()? {
            // The installer's private payload is opaque to the name/key registry.
            let len = self.big()? as usize;
            self.0 = self.0.get(len..)?;
        }
        if v >= 9 {
            self.big()?;
        }
        Some((
            id,
            Cached {
                name,
                enabled,
                kind,
                dependencies,
                keys,
            },
        ))
    }
}

fn cache_index(raw: &[u8]) -> Option<Vec<(Id, Cached)>> {
    let mut reader = Reader(raw);
    let count = reader.big()? as usize;
    if count > reader.0.len() / 36 {
        return None;
    }
    (0..count).map(|_| reader.cache_item()).collect()
}

fn paths(folder: &str, ext: &str) -> Vec<PathBuf> {
    let mut found = BTreeMap::new();
    for dir in directories(folder) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for item in entries.flatten() {
            let path = item.path();
            if super::disk::removed(folder, &item.file_name()) {
                continue;
            }
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
                && item.file_type().is_ok_and(|t| t.is_file())
            {
                found.entry(item.file_name()).or_insert(path);
            }
        }
    }
    found.into_values().collect()
}

pub(super) fn manifest(raw: &[u8]) -> Option<(Id, Vec<u16>)> {
    let mut xml = XmlReader::from_reader(raw.strip_suffix(&[0]).unwrap_or(raw));
    let mut depth = 0usize;
    let mut field = None;
    let mut text = String::new();
    let mut id = None;
    let mut title = Vec::new();
    loop {
        match xml.read_event().ok()? {
            Event::Start(e) => {
                if depth == 0 && e.name().as_ref() != b"manifest" {
                    return None;
                }
                if depth == 1 {
                    field = match e.name().as_ref() {
                        b"packageid" => Some(true),
                        b"packagetitle" => Some(false),
                        _ => None,
                    };
                    text.clear()
                }
                depth += 1;
            }
            Event::Text(t) if field.is_some() => text.push_str(&t.decode().ok()?),
            Event::CData(t) if field.is_some() => text.push_str(&t.decode().ok()?),
            Event::GeneralRef(t) if field.is_some() => {
                if let Some(c) = t.resolve_char_ref().ok()? {
                    text.push(c)
                } else {
                    text.push_str(quick_xml::escape::resolve_xml_entity(&t.decode().ok()?)?)
                }
            }
            Event::End(_) => {
                depth = depth.checked_sub(1)?;
                if depth == 1 {
                    match field.take() {
                        Some(true) => id = parse_id(&text.encode_utf16().collect::<Vec<_>>()),
                        Some(false) => title = text.encode_utf16().collect(),
                        None => {}
                    }
                }
                if depth == 0 {
                    break;
                }
            }
            Event::Eof | Event::DocType(_) => return None,
            _ => {}
        }
    }
    Some((id?, title))
}

pub(super) fn from_package<T>(
    path: &std::path::Path,
    key: Tgi,
    read: impl FnOnce(&[u8]) -> Option<T>,
) -> Option<T> {
    let db = Package::open(path).ok()?;
    let row = db.entries().iter().find(|r| r.tgi == key)?;
    let data = db.read(row).ok()?;
    read(&data)
}

/// Whether the file is content that the game's launcher installed.
pub(crate) fn has_manifest(path: &std::path::Path) -> bool {
    Package::open(path).is_ok_and(|db| db.entries().iter().any(|r| r.tgi == MANIFEST))
}

#[derive(Default)]
pub(super) struct Registry {
    pub(super) active: BTreeMap<Id, Cached>,
    pub(super) pending: BTreeMap<Id, Cached>,
    pub(super) imports: BTreeMap<Id, (PathBuf, Vec<u16>)>,
    pub(super) overlay: BTreeMap<Tgi, Vec<Id>>,
    pub(super) paths: BTreeMap<Id, (PathBuf, u32)>,
}
impl Registry {
    fn load() -> Self {
        let mut data = Self::default();
        for path in paths("DCCache", "dbc") {
            if let Some(rows) = from_package(&path, INDEX, cache_index) {
                data.active.extend(rows)
            }
        }
        if let Some(path) = directories("DCCache")
            .map(|p| p.join("missingdeps.idx"))
            .find(|p| p.is_file())
        {
            if let Some(rows) = from_package(&path, INDEX, cache_index) {
                data.pending.extend(rows)
            }
        }
        for path in paths("Library", "package") {
            if let Some((id, title)) = from_package(&path, MANIFEST, manifest) {
                data.imports.insert(id, (path, title));
            }
        }
        super::install::mount(&mut data);
        data
    }
    fn title(&self, id: Id) -> Option<Vec<u16>> {
        let cached = self.active.get(&id);
        if let Some((_, name)) = self.imports.get(&id) {
            return Some(
                cached
                    .filter(|row| row.kind == 0x436f_ee4c)
                    .map_or(name, |row| &row.name)
                    .clone(),
            );
        }
        if let Some(sim) = sim_index().into_iter().flatten().find(|r| r.package == id) {
            return Some(sim.name);
        }
        cached.map(|r| r.name.clone())
    }
}
pub(super) static REGISTRY: LazyLock<RwLock<Registry>> =
    LazyLock::new(|| RwLock::new(Registry::load()));

pub(crate) fn installed(units: Option<Vec<u16>>) -> i32 {
    let Some(id) = units.as_deref().and_then(parse_id) else {
        return 0;
    };
    let registry = REGISTRY.read().unwrap_or_else(PoisonError::into_inner);
    i32::from(
        registry.active.contains_key(&id)
            || registry.imports.contains_key(&id)
            || sim_index()
                .into_iter()
                .flatten()
                .any(|item| item.package == id),
    )
}

pub(crate) fn name(raw: [u8; 16]) -> *mut c_void {
    REGISTRY
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .title(package_id(raw))
        .and_then(|v| task_string(&v, 0u16).ok())
        .map_or(null_mut(), |p| p.cast())
}

pub(crate) fn set_enabled(raw: [u8; 16], state: i32) -> u32 {
    let mut registry = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    let Some(item) = registry.active.get_mut(&package_id(raw)) else {
        return 9;
    };
    item.enabled = state as u8 != 0;
    0x1000
}

/// # Safety
/// The managed out parameter must accept one complete ResourceKey on success.
pub(crate) unsafe fn local_key(raw: [u8; 16], bytes: [u8; 16], out: *mut c_void) -> i8 {
    if out.is_null() {
        return 0;
    }
    let id = package_id(raw);
    let source = managed_key(bytes);
    let registry = REGISTRY.read().unwrap_or_else(PoisonError::into_inner);
    let value = registry
        .active
        .get(&id)
        .or_else(|| registry.pending.get(&id))
        .and_then(|item| {
            item.keys
                .iter()
                .find_map(|(k, v)| (*k == source).then_some(*v))
        });
    let Some(value) = value else { return 0 };
    // SAFETY: only write the caller's output once a complete pair has been found.
    unsafe {
        out.cast::<[u8; 16]>()
            .write_unaligned(managed_key_bytes(Some(value)))
    };
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn package_ids_keep_low_half_first_and_accept_signed_hex_prefixes() {
        for (input, expected) in [
            ("  -0x1!", Some([u64::MAX; 2])),
            ("10000000000000002", Some([2, 1])),
            ("100000000000000000000000000000000", Some([0, 0])),
            ("none", None),
        ] {
            assert_eq!(
                parse_id(&input.encode_utf16().collect::<Vec<_>>()),
                expected
            );
        }
    }
    #[test]
    fn cache_pairs_separate_endian_order_from_key_word_order() {
        let mut data = Vec::new();
        for n in [1u32, 1, 0, 1, 0, 5, 0, 8, 1, 2, 3, 4, 5, 6, 7, 8, 1] {
            data.extend(n.to_be_bytes())
        }
        data.extend(65u16.to_be_bytes());
        data.extend(0u32.to_be_bytes());
        let (id, item) = cache_index(&data).unwrap().pop().unwrap();
        assert_eq!(id, [5, 8]);
        assert!(item.enabled);
        assert_eq!(item.keys[0].0.instance, 4 << 32 | 3);
        assert_eq!(item.keys[0].1.instance, 8 << 32 | 7);
        assert_eq!(item.name, [65]);
        for end in 0..data.len() {
            assert!(cache_index(&data[..end]).is_none())
        }
    }
}
