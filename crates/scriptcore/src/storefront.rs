//! Featured product metadata, independent of the mounted object catalog.
//! Data and limits belong to the current service snapshot.
use std::{
    cmp::Reverse,
    collections::{BTreeMap, VecDeque},
};

use oh_dbpf::Tgi;
use oh_formats::{objd::build, types};
use serde::Deserialize;

mod views;
pub(crate) use views::Views;

#[derive(Deserialize)]
struct Feed {
    balance: Option<u32>,
    views_per_cycle: u32,
    cas_set_limit: u32,
    tns_skip: u32,
    tns_single_limit: u32,
    tns_first: u32,
    items: Vec<Item>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Categories {
    pub buy: u32,
    pub build: u32,
    pub functions: [u64; 2],
    pub room_types: u64,
    pub rooms: u32,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Cas {
    body_part: u32,
    outfits: u32,
    age_gender: u32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct World {
    lots: u32,
    residential: u32,
    occupied: u32,
    commercial: u32,
    sims: u32,
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct Preset(Tgi);

impl TryFrom<String> for Preset {
    type Error = oh_dbpf::TgiParseError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse().map(Self)
    }
}

#[derive(Deserialize)]
struct Item {
    id: u64,
    kind: u32,
    ofb_id: String,
    price: u32,
    score: i32,
    #[serde(default)]
    owned: bool,
    #[serde(default)]
    product_type: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    sales_info: String,
    #[serde(default)]
    on_sale: bool,
    #[serde(default)]
    presets: Vec<Preset>,
    #[serde(default)]
    icon: [u32; 2],
    #[serde(default)]
    effects: Vec<[u32; 2]>,
    #[serde(default)]
    members: Vec<u64>,
    #[serde(default)]
    world_file: String,
    #[serde(default)]
    world: World,
    #[serde(default)]
    set_url: String,
    #[serde(default)]
    tns_text: String,
    #[serde(default)]
    tns_single: i32,
    #[serde(default)]
    tns_list: i32,
    #[serde(default)]
    categories: Categories,
    #[serde(default)]
    cas: Cas,
}

#[derive(Deserialize)]
#[serde(try_from = "Feed")]
pub(crate) struct Catalog {
    feed: Feed,
    pub(crate) views: Views,
    skipped: u32,
}

impl TryFrom<Feed> for Catalog {
    type Error = &'static str;

    fn try_from(mut feed: Feed) -> Result<Self, Self::Error> {
        feed.items.sort_unstable_by_key(|item| item.id);
        let mut previous = 0;
        for item in &feed.items {
            if item.id == previous
                || item.kind > 6
                || item.ofb_id.is_empty()
                || item.ofb_id.contains('\0')
            {
                return Err("invalid featured item");
            }
            previous = item.id;
        }
        hide_owned_sets(&mut feed.items);
        Ok(Self {
            feed,
            views: Views::default(),
            skipped: 0,
        })
    }
}

// Resolve the visibility of bundles in both directions without recursion.
// An absent member is not an assertion of ownership.
fn hide_owned_sets(items: &mut [Item]) {
    let mut parents: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    let mut remaining = vec![0usize; items.len()];
    let mut pending = VecDeque::new();
    for (index, item) in items.iter().enumerate() {
        if item.owned {
            pending.push_back(index);
        }
        if item.is_set() {
            for &child in &item.members {
                if child != 0 {
                    parents.entry(child).or_default().push(index);
                    remaining[index] += 1;
                }
            }
        }
    }
    while let Some(index) = pending.pop_front() {
        if let Some(sets) = parents.remove(&items[index].id) {
            for parent in sets {
                remaining[parent] -= 1;
                if remaining[parent] == 0 && !items[parent].owned {
                    items[parent].owned = true;
                    pending.push_back(parent);
                }
            }
        }
        if items[index].is_set() {
            for offset in 0..items[index].members.len() {
                let id = items[index].members[offset];
                if let Ok(child) = items.binary_search_by_key(&id, |row| row.id) {
                    if !items[child].owned {
                        items[child].owned = true;
                        pending.push_back(child);
                    }
                }
            }
        }
    }
}

/// Each variant maps only to the corresponding managed output references.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Property<'a> {
    Text(&'a str),
    Word(u32),
    Pair([u32; 2]),
    Member(u64),
    Key(Tgi),
    World(u32, Tgi),
}

pub(crate) enum List {
    Product(u32),
    Filtered {
        include: Categories,
        excluded_rooms: u32,
        excluded_types: u64,
    },
    Cas {
        part: u32,
        outfits: u32,
        age_gender: u32,
        limit: u32,
        hat: bool,
    },
    MainMenu,
    Single,
    Multiple,
}

impl Item {
    fn is_set(&self) -> bool {
        matches!(self.kind, 3 | 4)
    }

    fn is_cas(&self) -> bool {
        matches!(self.kind, 2 | 4)
    }

    fn accepts(&self, request: &List) -> bool {
        match *request {
            List::MainMenu => matches!(self.kind, 5 | 6),
            List::Single => self.tns_single > 0,
            List::Multiple => self.tns_list > 0,
            List::Product(category @ (4 | 20)) => {
                let mask = self.categories.build;
                !self.is_cas() && mask != 0 && (mask & 16 != 0) == (category == 20)
            }
            List::Product(category) => {
                self.product_type
                    == match category {
                        8 => build::FENCE,
                        16 => types::STAIR_STYLE,
                        19 => build::FIREPLACE,
                        _ => 0,
                    }
            }
            List::Filtered {
                ref include,
                excluded_rooms,
                excluded_types,
            } => {
                let c = &self.categories;
                let rooms = (include.rooms == u32::MAX && excluded_rooms == 0)
                    || (include.rooms & c.rooms != 0 && excluded_rooms & c.rooms == 0);
                let types = (include.room_types == u64::MAX && excluded_types == 0)
                    || (include.room_types & c.room_types != 0
                        && excluded_types & c.room_types == 0);
                !self.is_cas()
                    && rooms
                    && types
                    && (include.buy == u32::MAX || include.buy & c.buy != 0)
                    && (include.build == u32::MAX || include.build & c.build != 0)
                    && include
                        .functions
                        .into_iter()
                        .zip(c.functions)
                        .all(|(mask, bits)| mask == u64::MAX || mask & bits != 0)
            }
            List::Cas {
                part,
                outfits,
                age_gender,
                hat,
                ..
            } => {
                let shared = age_gender & self.cas.age_gender;
                let species = |flags: u32| match flags & 0xcf00 {
                    0 => 0x100,
                    bits => bits,
                };
                self.cas.body_part == part
                    && self.cas.outfits & outfits != 0
                    && shared & 0x7f != 0 && shared & 0x3000 != 0
                    && species(age_gender) == species(self.cas.age_gender)
                    // The hair slot distinguishes hats by the price marker.
                    && (part != 1 || (self.price == 100) == hat)
            }
        }
    }
}

impl Catalog {
    pub(crate) fn inherit(&mut self, previous: &mut Self) {
        self.views = std::mem::take(&mut previous.views);
        self.skipped = previous.skipped;
    }

    pub(crate) fn balance(&self, logged_in: bool) -> u32 {
        if logged_in {
            self.feed.balance.unwrap_or_default()
        } else {
            0
        }
    }

    pub(crate) fn should_show(&mut self) -> bool {
        if self.skipped >= self.feed.tns_skip {
            self.skipped = 0;
            true
        } else {
            self.skipped += 1;
            false
        }
    }

    pub(crate) fn single_first(&self) -> bool {
        self.feed.tns_first == 1
    }

    fn item(&self, id: u64) -> Option<&Item> {
        let items = &self.feed.items;
        let index = items.binary_search_by_key(&id, |item| item.id).ok()?;
        Some(&items[index])
    }

    pub(crate) fn viewed(&mut self, id: u64) {
        if self.item(id).is_some() {
            self.views.increment(id, self.feed.views_per_cycle);
        }
    }

    pub(crate) fn has_preset(&self, key: Tgi) -> bool {
        self.item(key.instance)
            .is_some_and(|item| item.presets.iter().any(|preset| preset.0 == key))
    }

    pub(crate) fn service_item(&self, id: u64) -> Option<(&str, u32)> {
        let item = self.item(id)?;
        Some((&item.ofb_id, item.price))
    }

    pub(crate) fn list(&self, request: List) -> Vec<u64> {
        let mut rows: Vec<_> = self
            .feed
            .items
            .iter()
            .filter(|row| !row.owned && row.accepts(&request))
            .collect();
        let cycles = |item: &Item| self.views.cycles(item.id);
        match request {
            List::MainMenu => rows.sort_unstable_by_key(|row| Reverse((row.score as u32, row.id))),
            List::Single => {
                rows.sort_by_key(|row| (cycles(row), row.tns_single));
                rows.truncate(self.feed.tns_single_limit as usize);
            }
            List::Multiple => {
                rows.sort_by_key(|row| (cycles(row), row.tns_list));
                rows.truncate(5);
            }
            _ => {
                rows.sort_by_key(|row| (cycles(row), Reverse(row.score)));
                match request {
                    List::Product(4 | 20) | List::Filtered { .. } => {}
                    List::Cas { part, limit, .. } => {
                        let sets = rows
                            .iter()
                            .filter(|row| row.is_set())
                            .take(self.feed.cas_set_limit as usize);
                        let singles = rows.iter().filter(|row| !row.is_set()).take(limit as usize);
                        return sets
                            .chain(singles)
                            .take(if part == 1 { 3 } else { usize::MAX })
                            .map(|row| row.id)
                            .collect();
                    }
                    _ => rows.truncate(5),
                }
            }
        }
        rows.into_iter().map(|row| row.id).collect()
    }

    pub(crate) fn property(&self, id: u64, op: u32, index: u32) -> Option<Property<'_>> {
        use Property::*;
        let item = self.item(id)?;
        let index = index as usize;
        Some(match op {
            0 => Text(&item.name),
            1 => Text(&item.description),
            2 => Word(item.price),
            3 => Word(item.score as u32),
            4 => Word(item.presets.len() as u32),
            5 => Key(item
                .presets
                .get(index)
                .map(|preset| preset.0)
                .unwrap_or(Tgi {
                    type_id: 0,
                    group: 0,
                    instance: 0,
                })),
            6 => Text(&item.sales_info),
            7 => Pair(item.icon),
            8 => Pair(*item.effects.get(index)?),
            9 => Word(item.effects.len() as u32),
            10 => Word(u32::from(item.on_sale)),
            11 => Word(u32::from(item.is_set())),
            12 => Word(u32::from(item.is_cas())),
            13 => Word(item.members.len() as u32),
            14 => Member(
                item.members
                    .get(index)
                    .and_then(|&id| self.item(id))
                    .map_or(0, |entry| entry.id),
            ),
            15 => Text(&item.ofb_id),
            16 => Text(&item.world_file),
            17 => World(
                item.world.lots,
                Tgi {
                    type_id: item.world.residential,
                    group: item.world.sims,
                    instance: (u64::from(item.world.occupied) << 32)
                        | u64::from(item.world.commercial),
                },
            ),
            18 => Word(u32::from(item.kind == 5)),
            19 => Text(&item.set_url),
            20 => Word(u32::from(item.kind == 6)),
            21 => Text(&item.tns_text),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests;
