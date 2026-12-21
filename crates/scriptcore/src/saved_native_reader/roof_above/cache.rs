//! What the shelter queries keep between calls.
//!
//! The scripts ask about every Sim, candidate action and plant, many times
//! a frame while it rains. The roof and the greenhouse of a lot change only
//! with an edit or when an object changes lots.

use std::{
    collections::{hash_map::Entry, HashMap},
    sync::{Arc, Weak},
};

use anyhow::Result;
use oh_dbpf::{Package, Tgi};

use super::super::Reader;
use crate::roof_volumes::outline::Roofs;

/// Everything here belongs to one package. Each edit of a lot installs a
/// new one, so its identity covers roofs, their styles and catalog entries.
#[derive(Default)]
pub(in crate::saved_native_reader) struct Cache {
    package: Weak<Package>,
    roofs: HashMap<u64, Roofs>,
    /// Whether a catalog entry marks a greenhouse; only entries found.
    marks: HashMap<Tgi, bool>,
    /// Each lot's greenhouse object while [`Self::roster`] stays the same.
    greenhouses: HashMap<u64, Option<u64>>,
    /// Joins to object managers and changes of group so far.
    roster: (u64, u64),
}

impl Cache {
    fn mount(&mut self, package: Weak<Package>) {
        if !self.package.ptr_eq(&package) {
            *self = Self {
                package,
                ..Self::default()
            };
        }
    }

    pub(super) fn roofs(
        &mut self,
        package: &Arc<Package>,
        lot: u64,
        size: [u32; 2],
    ) -> Result<&mut Roofs> {
        self.mount(Arc::downgrade(package));
        Ok(match self.roofs.entry(lot) {
            Entry::Occupied(roofs) => roofs.into_mut(),
            Entry::Vacant(slot) => slot.insert(Roofs::read(package, lot, size)?),
        })
    }

    fn marks_greenhouse(&mut self, catalog: Tgi) -> bool {
        if let Some(&marked) = self.marks.get(&catalog) {
            return marked;
        }
        let Ok(Some(bytes)) = crate::object_factory::saved_or_catalog(catalog) else {
            return false;
        };
        let marked = oh_formats::objd::catalog_marks_greenhouse(&bytes).unwrap_or(false);
        self.marks.insert(catalog, marked);
        marked
    }
}

fn on_lot(reader: &Reader, guid: u64, lot: u64) -> bool {
    match reader.dynamic.get(&guid) {
        Some(dynamic) => dynamic.manager == Some(lot),
        None => reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
            .is_some_and(|object| object.group == lot),
    }
}

/// The lot's greenhouse centre in world space. A lot keeps one circle,
/// around the greenhouse added to it last: saved objects join in save
/// order when the world loads, objects created since then after them in
/// the order they joined their lot.
pub(in crate::saved_native_reader) fn greenhouse_center(
    reader: &Reader,
    lot: u64,
) -> Option<[f32; 3]> {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let mut cache = reader.shelter.borrow_mut();
    cache.mount(package.map_or_else(Weak::new, |package| Arc::downgrade(&package)));
    let roster = (reader.manager_adds, reader.world.regroupings());
    if cache.roster != roster {
        cache.greenhouses.clear();
        cache.roster = roster;
    }
    // An object leaves its lot without a new roster, but cannot join one.
    // So an absent greenhouse stays absent, and the last one stays the last
    // while it is on the lot.
    let known = cache
        .greenhouses
        .get(&lot)
        .copied()
        .filter(|last| last.map_or(true, |guid| on_lot(reader, guid, lot)));
    let last = known.unwrap_or_else(|| {
        let last = last_greenhouse(reader, lot, &mut cache);
        cache.greenhouses.insert(lot, last);
        last
    });
    reader.world.world_pose(last?).map(|pose| pose.position)
}

fn last_greenhouse(reader: &Reader, lot: u64, cache: &mut Cache) -> Option<u64> {
    let mut last: Option<((u8, u64), u64)> = None;
    for (index, object) in reader.world.iter().enumerate() {
        let dynamic = reader.dynamic.get(&object.guid);
        let on_lot = match dynamic {
            Some(dynamic) => dynamic.manager == Some(lot),
            None => object.group == lot,
        };
        let Some(catalog) = object
            .catalog
            .filter(|catalog| on_lot && catalog.type_id == oh_formats::types::OBJD)
        else {
            continue;
        };
        let order = dynamic.map_or((0, index as u64), |dynamic| (1, dynamic.manager_order));
        if cache.marks_greenhouse(catalog) && !last.is_some_and(|(best, _)| order <= best) {
            last = Some((order, object.guid));
        }
    }
    last.map(|(_, guid)| guid)
}
