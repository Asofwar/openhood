//! Indexed CASP records for part lookup and filtered selection.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use oh_dbpf::Tgi;
use oh_formats::types;
use oh_vfs::Vfs;

use crate::route_search::planner::job::JobRandom;
use crate::simulator_table::ObjectTable;
use oh_assets::{
    cas_catalog::load,
    cas_defaults::{Defaults, Kind},
};

use super::{cas_part_record, installed_product_flags, managed_key_bytes, player_vfs};

const AGE_GENDER: u32 = 0x307f;
const SPECIES: u32 = 0xcf00;
const HUMAN: u32 = 0x100;
const DOG: u32 = 0x400;
const LITTLE_DOG: u32 = 0x500;
const EVERYDAY: u32 = 2;
const OUTERWEAR: u32 = 0x40000;
const VALID_FOR_RANDOM: u32 = 0x200000;
const PELT_FLAGS: u32 = 0x1e00_0000;

struct Part {
    record: [u8; 72],
    ages: u32,
    body: u32,
    categories: u32,
}

impl Part {
    fn from_record(record: [u8; 72]) -> Self {
        let word = |start: usize| {
            u32::from_le_bytes(record[start..start + 4].try_into().expect("CASPart word"))
        };
        Self {
            ages: word(16),
            body: word(20),
            categories: word(24),
            record,
        }
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    indices: BTreeMap<Tgi, usize>,
    parts: Vec<Part>,
    regular: Vec<usize>,
    downloaded: Vec<usize>,
}

fn product_enabled(group: u32, products: u32) -> bool {
    let product = group >> 27;
    let mask = if product < 21 { 1 << product } else { 1 };
    products & mask != 0
}

impl Catalog {
    fn read(vfs: &Vfs, products: u32) -> Self {
        let rows = vfs.type_by_precedence(types::CASP);
        let mut refused = Vec::new();
        let catalog = Self::build(rows.into_iter().filter_map(|row| {
            let key = row.tgi();
            if !product_enabled(key.group, products) {
                return None;
            }
            let (_, source) = vfs.source(&row)?;
            let bytes = vfs.read(&row).ok()?;
            match load(vfs, key, &bytes) {
                Ok(part) => Some((key, source == "DCCache", cas_part_record(key, &part))),
                Err(error) => {
                    refused.push(error);
                    None
                }
            }
        }));
        if let Some(first) = refused.first() {
            eprintln!("CAS_PARTS_REFUSED count={} first={first:#}", refused.len());
        }
        catalog
    }

    fn build(rows: impl Iterator<Item = (Tgi, bool, [u8; 72])>) -> Self {
        let mut result = Self::default();
        let mut regular = ObjectTable::default();
        let mut downloaded = ObjectTable::default();
        for (key, from_download, record) in rows {
            let index = result.parts.len();
            // Use the table's high half as an index so even two distinct
            // keys sharing both the group and low instance are retained.
            let hash = key.instance as u32 ^ key.group;
            let token = ((index as u64) << 32) | u64::from(hash);
            let order = if from_download {
                &mut downloaded
            } else {
                &mut regular
            };
            if order.insert(token) != Some(true) {
                continue;
            }
            result.indices.insert(key, index);
            result.parts.push(Part::from_record(record));
        }
        let indices = |table: &ObjectTable| table.iter().map(|n| (n >> 32) as usize).collect();
        result.regular = indices(&regular);
        result.downloaded = indices(&downloaded);
        result
    }

    fn find(&self, key: Tgi) -> Option<&Part> {
        let key = Tgi {
            group: key.group & 0xff00_0000,
            ..key
        };
        self.indices.get(&key).map(|&index| &self.parts[index])
    }

    pub(super) fn lookup(&self, key: Tgi) -> Option<[u8; 72]> {
        let mut part = self.find(key)?.record;
        part[..16].copy_from_slice(&managed_key_bytes(Some(key)));
        Some(part)
    }
}

pub(super) fn installed() -> Option<&'static Catalog> {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    let vfs = player_vfs().ok()?;
    Some(CATALOG.get_or_init(|| {
        let products = match installed_product_flags() {
            0 => super::configured_path("OPENHOOD_GAME_DIR").map_or(1, |root| {
                super::product_flags(|name| root.join(name).join("GameData").is_dir())
            }),
            flags => flags,
        };
        Catalog::read(vfs, products)
    }))
}

#[derive(Clone, Copy)]
struct Request {
    naked: Option<[u8; 16]>,
    ages: u32,
    body: u32,
    categories: u32,
}

pub(super) fn species(ages: u32) -> u32 {
    match ages & SPECIES {
        0 => HUMAN,
        other => other,
    }
}

impl Request {
    fn replacement(naked: [u8; 16], ages: u32, category: u32, body: u32) -> Self {
        Self {
            naked: (naked[..4] != [0; 4]).then_some(naked),
            ages,
            body,
            categories: category | VALID_FOR_RANDOM,
        }
    }

    fn matches(&mut self, part: &Part, random: bool) -> bool {
        if self.body != part.body {
            return false;
        }
        // Pelt layers compare the layer subtype instead of outfit categories.
        // Both sizes of dog share layers. Age and sex don't restrict them.
        if self.naked.is_none() && matches!(self.body, 53 | 54) {
            let pair = (self.ages & SPECIES, part.ages & SPECIES);
            let wanted = self.categories & PELT_FLAGS;
            return (pair.0 == pair.1
                || matches!(pair, (_, SPECIES) | (DOG, LITTLE_DOG) | (LITTLE_DOG, DOG)))
                && (wanted == PELT_FLAGS || wanted == part.categories & PELT_FLAGS);
        }
        if self.ages & AGE_GENDER & !part.ages != 0 || species(self.ages) != species(part.ages) {
            return false;
        }
        // A reference constrains both the part family and the exact outfit
        // categories, even for pelt layers and outerwear accessories.
        if let Some(key) = self.naked {
            return part.categories & self.categories == self.categories
                && (part.record[..16] == key || part.record[48..64] == key);
        }
        if part.categories & self.categories == self.categories {
            return true;
        }
        // The first failed outerwear category check switches the rest of
        // this bucket walk to everyday, except for clothing and shoes.
        if random && self.categories & OUTERWEAR != 0 && !(4..=7).contains(&self.body) {
            self.categories = (self.categories & !OUTERWEAR) | EVERYDAY;
            return part.categories & self.categories == self.categories;
        }
        false
    }
}

struct Draws {
    source: JobRandom,
    candidate: JobRandom,
}

impl Draws {
    fn new() -> Self {
        let stream = || {
            JobRandom(crate::random::configured_seed().unwrap_or_else(crate::random::clock_seed))
        };
        Self {
            source: stream(),
            candidate: stream(),
        }
    }
}

impl Catalog {
    fn choose(&self, request: Request, random: bool, draws: &mut Draws) -> Option<[u8; 72]> {
        let mut groups = [&self.regular, &self.downloaded];
        if random && draws.source.below(self.parts.len() as u32) as usize >= self.regular.len() {
            groups.swap(0, 1);
        }
        for group in groups {
            let mut filter = request;
            let mut matches = group
                .iter()
                .map(|&index| &self.parts[index])
                .filter(|part| filter.matches(part, random));
            if !random {
                if let Some(part) = matches.next() {
                    return Some(part.record);
                }
                continue;
            }
            let candidates: Vec<_> = matches.collect();
            if !candidates.is_empty() {
                let index = draws.candidate.below(candidates.len() as u32);
                return Some(candidates[index as usize].record);
            }
        }
        None
    }
}

fn defaults() -> Option<&'static Defaults> {
    static DEFAULTS: OnceLock<Defaults> = OnceLock::new();
    let vfs = player_vfs().ok()?;
    Some(DEFAULTS.get_or_init(|| Defaults::read(vfs, Kind::Thumbnails)))
}

pub(crate) fn thumbnail_cas_part(ages: u32, category: u32, body: u32) -> [u8; 16] {
    managed_key_bytes(defaults().and_then(|defaults| {
        defaults.thumbnail(ages, category, body, |key| {
            installed()?.find(key).map(|part| (part.ages, part.body))
        })
    }))
}

pub(crate) fn select_cas_part(ages: u32, category: u32, body: u32, random: bool) -> [u8; 72] {
    let Some(catalog) = installed() else {
        return [0; 72];
    };
    if !random {
        if let Some(defaults) = defaults() {
            let key = defaults.preferred(ages, category, body, |key| {
                catalog.find(key).map(|part| (part.ages, part.body))
            });
            if let Some(record) = key.and_then(|key| catalog.lookup(key)) {
                return record;
            }
        }
    }
    let request = Request {
        naked: None,
        ages,
        body,
        categories: category | VALID_FOR_RANDOM,
    };
    select(catalog, request, random)
}

pub(crate) fn replacement_cas_part(
    naked: [u8; 16],
    ages: u32,
    category: u32,
    body: u32,
) -> [u8; 72] {
    let Some(catalog) = installed() else {
        return [0; 72];
    };
    select(
        catalog,
        Request::replacement(naked, ages, category, body),
        true,
    )
}

fn select(catalog: &Catalog, request: Request, random: bool) -> [u8; 72] {
    static DRAWS: OnceLock<Mutex<Draws>> = OnceLock::new();
    let mut draws = DRAWS
        .get_or_init(|| Mutex::new(Draws::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    catalog
        .choose(request, random, &mut draws)
        .unwrap_or([0; 72])
}

#[cfg(test)]
mod tests;
