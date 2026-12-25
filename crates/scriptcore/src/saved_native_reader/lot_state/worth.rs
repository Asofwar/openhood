//! Lot valuation is split into a construction subtotal and time-sensitive
//! object prices. A script can query the world during depreciation.
use super::super::{lot_roster, Reader, READERS};
use super::{land, Lot};
use oh_dbpf::Tgi;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

pub(in crate::saved_native_reader) mod structure;

const DRAG: u32 = 1 << 16;
const SHELL: u32 = 1 << 26;
const STAYS: u32 = 1 << 1;
const FENCE: u32 = 1 << 6;
const FENCE_POST: u32 = 1 << 7;

#[derive(Default, Clone, Copy)]
struct Product {
    price: i32,
    flags: u32,
    movement: u32,
    build: u32,
}

#[derive(Default)]
pub(in crate::saved_native_reader) struct Products(RefCell<HashMap<Tgi, Product>>);

impl Products {
    fn resolve(&self, key: Tgi) -> Product {
        if let Some(&value) = self.0.borrow().get(&key) {
            return value;
        }
        let Some(def) = crate::catalog_products::object_entry(key) else {
            return Product::default();
        };
        let value = Product {
            price: def.price as i32,
            flags: def.object_flags,
            movement: def.movement_flags,
            build: def.build_categories,
        };
        self.0.borrow_mut().insert(key, value);
        value
    }
}

fn product(reader: &Reader, guid: u64) -> Option<Product> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    Some(reader.worth_products.resolve(object.catalog?))
}

pub(super) fn shell(reader: &Reader, guid: u64) -> bool {
    product(reader, guid).is_some_and(|entry| entry.flags & SHELL != 0)
}

pub(crate) fn stays_after_evict(reader: &Reader, guid: u64) -> bool {
    product(reader, guid).is_some_and(|entry| entry.movement & STAYS != 0)
}

pub(crate) fn stays(guid: u64) -> bool {
    READERS.lock().ok().is_some_and(|r| {
        r.active
            .as_ref()
            .is_some_and(|reader| stays_after_evict(reader, guid))
    })
}

pub(crate) fn live_drag(guid: u64) -> bool {
    READERS
        .lock()
        .ok()
        .and_then(|r| product(r.active.as_ref()?, guid))
        .is_some_and(|entry| entry.flags & DRAG != 0)
}

#[derive(Default, Clone, Copy)]
struct Objects {
    all: i32,
    fixtures: i32,
}

#[derive(Default, Clone, Copy)]
struct Totals {
    construction: i32,
    objects: Objects,
}

impl Totals {
    fn amount(self, furnished: bool, extra: i32) -> i32 {
        let items = if furnished {
            self.objects.all
        } else {
            self.objects.fixtures
        };
        self.construction
            .wrapping_add(items)
            .wrapping_add(extra)
            .max(0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    reader: u32,
    revision: u64,
    queries: u64,
    frame: Instant,
}

impl Stamp {
    fn read(reader: &Reader) -> Self {
        Self {
            reader: reader.handle,
            revision: reader.world.revision(),
            queries: reader.query_revision,
            frame: reader.scene_clock,
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    stamp: Option<Stamp>,
    computing: bool,
    apartment: bool,
    totals: Totals,
}

pub(super) fn dirty(lot: &mut Lot) {
    lot.worth_dirty.fill(true);
    lot.build_revision = lot.build_revision.wrapping_add(1);
}

pub(crate) fn invalidate(reader: &mut Reader, id: u64) {
    if reader.lot_ids.contains(&id) {
        dirty(reader.lot_state.entry(id).or_default());
    }
}

struct Item {
    guid: u64,
    product: Product,
    key: Option<Tgi>,
    room: Option<i16>,
    local: Option<([f32; 2], i32)>,
    private: Option<bool>,
    scripted: bool,
    count: u32,
}

impl Item {
    fn read(reader: &Reader, guid: u64) -> Option<Self> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let components = reader.components.get(&guid);
        let scripted = (components.is_some_and(|c| c.script_class.is_some())
            || reader
                .dynamic
                .get(&guid)
                .is_some_and(|d| d.script.is_some()))
            && !reader.disabled_scripts.contains(&guid);
        let count = components
            .and_then(|c| c.tree.as_ref())
            .map_or(1, |t| t.count());
        let room = object
            .location
            .and_then(|location| reader.location_fields(object, location))
            .and_then(|p| p.room)
            .or_else(|| reader.locations.get(&guid)?.room);
        let local = super::super::location_root(reader, object)
            .and_then(|root| root.location)
            .filter(|&location| !super::super::unplaced_location(location))
            .map(|location| ([location.x, location.z], location.level));
        Some(Self {
            guid,
            product: product(reader, guid).unwrap_or_default(),
            key: object.catalog,
            room,
            local,
            private: None,
            scripted,
            count,
        })
    }
}

struct Rooms {
    shared: BTreeSet<i16>,
    private_only: bool,
}

impl Rooms {
    fn includes_item(&self, item: &Item) -> bool {
        !self.private_only
            || item
                .private
                .unwrap_or_else(|| item.room.is_none() || self.includes(item.room))
    }

    fn includes(&self, room: Option<i16>) -> bool {
        !self.private_only || room.is_some_and(|id| id > 0 && !self.shared.contains(&id))
    }
}

fn prices(
    items: &[Item],
    rooms: &Rooms,
    apartment: bool,
    mut depreciation: impl FnMut(u64) -> Option<i32>,
) -> Objects {
    let mut sums = Objects::default();
    for item in items {
        if item.product.build & (FENCE | FENCE_POST) != 0 || !rooms.includes_item(item) {
            continue;
        }
        let unit = if item.scripted {
            depreciation(item.guid).unwrap_or(0)
        } else {
            item.product.price
        };
        let price = unit.wrapping_mul(item.count as i32);
        sums.all = sums.all.wrapping_add(price);
        // Apartment resale uses a distinct fixture field. It does not
        // receive the ordinary lot's stays-after-eviction subtotal.
        if !apartment && item.product.movement & STAYS != 0 {
            sums.fixtures = sums.fixtures.wrapping_add(price);
        }
    }
    sums
}

pub(crate) fn get(id: u64, furnished: bool) -> i32 {
    let entry = if furnished {
        "World_GetLotWorth"
    } else {
        "World_GetUnfurnishedLotWorth"
    };
    let Some((dimensions, residential, extra)) = super::kind(id, entry, |k| {
        (
            k.dimensions,
            k.class == 0,
            k.additional_property_value as i32,
        )
    })
    .flatten() else {
        return 0;
    };

    let (stamp, revision, mut items, apartment, rooms, previous) = {
        let Ok(mut readers) = READERS.lock() else {
            return 0;
        };
        let Some(reader) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&id)) else {
            return 0;
        };
        let stamp = Stamp::read(reader);
        let lot = reader.lot_state.entry(id).or_default();
        let cache = &lot.worth;
        let (structure_index, objects_index) = if cache.apartment { (3, 2) } else { (0, 1) };
        if cache.computing
            || (cache.stamp == Some(stamp)
                && !lot.worth_dirty[objects_index]
                && !lot.worth_dirty[structure_index])
        {
            return cache.totals.amount(furnished, extra);
        }
        let previous = cache
            .stamp
            .filter(|s| s.queries == stamp.queries && !lot.worth_dirty[structure_index])
            .map(|_| (cache.apartment, cache.totals.construction));
        let revision = lot.build_revision;
        lot.worth.computing = true;
        let items: Vec<_> = lot_roster::contents(reader, id)
            .into_iter()
            .filter_map(|guid| Item::read(reader, guid))
            .collect();
        let shared = reader
            .room_markers
            .rooms(3, id)
            .cloned()
            .unwrap_or_default();
        let apartment =
            !shared.is_empty() || items.iter().any(|item| item.product.flags & SHELL != 0);
        let rooms = Rooms {
            shared,
            private_only: apartment && residential,
        };
        (stamp, revision, items, apartment, rooms, previous)
    };

    let cached =
        previous.and_then(|(was_apartment, total)| (was_apartment == apartment).then_some(total));
    let construction = if rooms.private_only {
        // Even on a cache hit the objects may have changed rooms.
        structure::amount(id, &rooms, apartment, &mut items, cached)
    } else {
        cached.unwrap_or_else(|| {
            let land_cost = if apartment {
                0
            } else {
                land::value(dimensions, land::installed_rate())
            };
            land_cost.wrapping_add(structure::amount(id, &rooms, apartment, &mut items, None))
        })
    };
    let totals = Totals {
        construction,
        objects: prices(
            &items,
            &rooms,
            apartment,
            crate::script_events::depreciated_value,
        ),
    };
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut().filter(|r| r.handle == stamp.reader) else {
        return 0;
    };
    let current = Stamp::read(reader);
    let Some(lot) = reader.lot_state.get_mut(&id) else {
        return 0;
    };
    lot.worth.computing = false;
    // A script changing the lot during depreciation must not have its
    // invalidation swallowed by this older snapshot.
    if stamp == current && lot.build_revision == revision {
        lot.worth = Cache {
            stamp: Some(stamp),
            apartment,
            computing: false,
            totals,
        };
        let indices = if apartment { 2..4 } else { 0..2 };
        lot.worth_dirty[indices].fill(false);
    }
    totals.amount(furnished, extra)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(guid: u64, price: i32, movement: u32, room: i16) -> Item {
        Item {
            guid,
            product: Product {
                price,
                movement,
                ..Default::default()
            },
            key: None,
            room: Some(room),
            local: None,
            private: None,
            scripted: false,
            count: 1,
        }
    }

    #[test]
    fn resale_splits_depreciation_trees_and_fences() {
        let mut items = [
            item(1, 20, STAYS, 1),
            item(2, 99, 0, 2),
            item(3, 55, STAYS, 3),
        ];
        items[0].count = 4;
        items[1].scripted = true;
        items[2].product.build = FENCE;
        let rooms = Rooms {
            shared: BTreeSet::new(),
            private_only: false,
        };
        let objects = prices(&items, &rooms, false, |guid| {
            assert_eq!(guid, 2);
            Some(13)
        });
        let totals = Totals {
            construction: 33,
            objects,
        };
        assert_eq!(totals.amount(true, -5), 121);
        assert_eq!(totals.amount(false, -5), 108);
        assert_eq!(totals.amount(false, -500), 0);
    }

    #[test]
    fn only_private_rooms_contribute_to_a_residential_apartment() {
        let items = [
            item(1, 20, STAYS, 1),
            item(2, 99, 0, 2),
            item(3, 55, STAYS, 0),
        ];
        let rooms = Rooms {
            shared: BTreeSet::from([2]),
            private_only: true,
        };
        let objects = prices(&items, &rooms, true, |_| unreachable!());
        assert_eq!((objects.all, objects.fixtures), (20, 0));
    }
}
