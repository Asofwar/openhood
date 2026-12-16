//! CAS part search over script-provided keyword associations.
//! Bucket iteration and per-request progress are observable through separate
//! part and keyword result lists. See docs/scriptcore/CASUtils.md.

use crate::{resource_handle, resources, simulator_table::ObjectTable};
use oh_dbpf::Tgi;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::c_void,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Instant,
};

static INDEXES: Mutex<BTreeMap<u32, Index>> = Mutex::new(BTreeMap::new());

fn indexes() -> MutexGuard<'static, BTreeMap<u32, Index>> {
    INDEXES.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Index {
    initials: ObjectTable,
    groups: HashMap<u16, Initial>,
    keywords: Vec<Keyword>,
    parts: Vec<Tgi>,
    ordinals: HashMap<Tgi, usize>,
    searches: HashMap<u32, Search>,
}

#[derive(Default)]
struct Initial {
    prefixes: ObjectTable,
    by_prefix: HashMap<u32, Vec<usize>>,
}

struct Keyword {
    units: Vec<u16>,
    parts: Vec<usize>,
}

struct Search {
    prefix_only: bool,
    text: Vec<u16>,
    order: Vec<(u16, u32)>,
    cursor: usize,
    matches: Vec<usize>,
    parts: Vec<usize>,
}

fn fold(mut input: Vec<u16>) -> Vec<u16> {
    // The narrow lowercase pass operates on single units below 256,
    // with C-locale casing. Surrogate pairs remain two unchanged units.
    for c in &mut input {
        if let Ok(byte) = u8::try_from(*c) {
            *c = u16::from(byte.to_ascii_lowercase());
        }
    }
    input
}

fn hash_prefix(units: &[u16]) -> u32 {
    units.iter().take(4).fold(0x811c_9dc5_u32, |hash, &unit| {
        hash.wrapping_mul(0x0100_0193) ^ u32::from(unit)
    })
}

impl Index {
    fn add(&mut self, units: Vec<u16>, key: Tgi) {
        if units.is_empty() || !self.searches.is_empty() {
            return;
        }
        let units = fold(units);
        let first = units[0];
        let prefix = hash_prefix(&units);
        if self.initials.insert(u64::from(first)).is_none() {
            return;
        }
        let initial = self.groups.entry(first).or_default();
        if initial.prefixes.insert(u64::from(prefix)).is_none() {
            return;
        }
        let bucket = initial.by_prefix.entry(prefix).or_default();
        let index = match bucket
            .iter()
            .copied()
            .find(|&i| self.keywords[i].units == units)
        {
            Some(i) => i,
            None => {
                let i = self.keywords.len();
                self.keywords.push(Keyword {
                    units,
                    parts: Vec::new(),
                });
                bucket.push(i);
                i
            }
        };
        let ordinal = *self.ordinals.entry(key).or_insert_with(|| {
            let i = self.parts.len();
            self.parts.push(key);
            i
        });
        let parts = &mut self.keywords[index].parts;
        if !parts.contains(&ordinal) {
            parts.push(ordinal);
        }
    }

    fn start(&mut self, prefix_only: bool, text: Vec<u16>) -> u32 {
        let text = fold(text);
        let first = text.first().copied().unwrap_or(0);
        let mut order = Vec::new();
        for id in self.initials.iter() {
            let initial = id as u16;
            if !prefix_only || initial == first {
                order.extend(
                    self.groups[&initial]
                        .prefixes
                        .iter()
                        .map(|key| (initial, key as u32)),
                );
            }
        }
        let handle = resource_handle::allocate();
        if handle != 0 {
            self.searches.insert(
                handle,
                Search {
                    prefix_only,
                    text,
                    order,
                    cursor: 0,
                    matches: Vec::new(),
                    parts: Vec::new(),
                },
            );
        }
        handle
    }

    fn scan(&mut self, handle: u32, mut expired: impl FnMut() -> bool) -> bool {
        let Some(query) = self.searches.get_mut(&handle) else {
            return true;
        };
        while let Some(&(initial, prefix)) = query.order.get(query.cursor) {
            // Work is interruptible between hash groups, never inside a
            // collision chain, even for a very small positive budget.
            if expired() {
                return false;
            }
            for &index in &self.groups[&initial].by_prefix[&prefix] {
                let keyword = &self.keywords[index];
                let needle = query.text.as_slice();
                let found = if query.prefix_only {
                    keyword.units.starts_with(needle)
                } else {
                    needle.is_empty()
                        || keyword
                            .units
                            .windows(needle.len())
                            .any(|part| part == needle)
                };
                if found {
                    query.matches.push(index);
                    for &ordinal in &keyword.parts {
                        if let Err(at) = query.parts.binary_search(&ordinal) {
                            query.parts.insert(at, ordinal);
                        }
                    }
                }
            }
            query.cursor += 1;
        }
        true
    }

    fn end(&mut self, handle: u32) {
        if self.searches.remove(&handle).is_some() {
            resource_handle::release(handle);
        }
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        for &handle in self.searches.keys() {
            resource_handle::release(handle);
        }
    }
}

pub(crate) fn create() -> u32 {
    let id = resource_handle::allocate();
    if id != 0 {
        indexes().insert(id, Index::default());
    }
    id
}

pub(crate) fn free(handle: u32) {
    if indexes().remove(&handle).is_some() {
        resource_handle::release(handle);
    }
}

pub(crate) fn add(handle: u32, keyword: Option<Vec<u16>>, key: [u8; 16]) {
    if let (Some(index), Some(text)) = (indexes().get_mut(&handle), keyword) {
        index.add(text, resources::managed_key(key));
    }
}

pub(crate) fn start(handle: u32, prefix: bool, text: Option<Vec<u16>>) -> u32 {
    indexes()
        .get_mut(&handle)
        .map_or(0, |index| index.start(prefix, text.unwrap_or_default()))
}

pub(crate) fn search(handle: u32, id: u32, milliseconds: f32) -> i8 {
    let mut indexes = indexes();
    let Some(index) = indexes.get_mut(&handle) else {
        return 1;
    };
    let start = Instant::now();
    i8::from(index.scan(id, || {
        milliseconds > 0. && start.elapsed().as_secs_f64() * 1000. >= f64::from(milliseconds)
    }))
}

pub(crate) fn end(handle: u32, id: u32) {
    if let Some(index) = indexes().get_mut(&handle) {
        index.end(id);
    }
}

fn lookup<T>(handle: u32, id: u32, get: impl FnOnce(&Index, &Search) -> Option<T>) -> Option<T> {
    let indexes = indexes();
    let index = indexes.get(&handle)?;
    get(index, index.searches.get(&id)?)
}

pub(crate) fn count(handle: u32, id: u32, keywords: bool) -> u32 {
    lookup(handle, id, |_, query| {
        Some(if keywords {
            query.matches.len()
        } else {
            query.parts.len()
        } as u32)
    })
    .unwrap_or_default()
}

pub(crate) fn keyword(handle: u32, id: u32, n: u32) -> *mut c_void {
    let units = lookup(handle, id, |index, query| {
        let i = *query.matches.get(n as usize)?;
        Some(index.keywords[i].units.clone())
    });
    units
        .and_then(|text| resources::task_string(&text, 0).ok())
        .map_or(std::ptr::null_mut(), |text| text.cast())
}

pub(crate) fn part(handle: u32, id: u32, n: u32) -> [u8; 72] {
    // Resolve the full part on demand, outside the search lock.
    lookup(handle, id, |index, query| {
        let ordinal = *query.parts.get(n as usize)?;
        Some(index.parts[ordinal])
    })
    .map_or([0; 72], resources::cas_part)
}

#[cfg(test)]
mod tests;
