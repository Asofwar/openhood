//! Pet permissions and variants for the portals of a loaded world that were
//! saved without any. See docs/scriptcore/RoutePortals.md.

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, OnceLock},
};

use oh_dbpf::Tgi;
use oh_formats::{
    lot_routing::{PortalCost, PortalEndpoint as End},
    objd, types,
};

use super::slot_portals::{in_water, Generated, Kind};
use crate::{
    route_plan::Unsupported,
    route_search::{
        planner::{
            portal_cost::{PortalObject, PortalVariant},
            portal_search::NodePoint,
        },
        world_lot::LotView,
        world_portals::LotPortals,
    },
    saved_world_objects::SavedWorldObject,
};

/// `PortalObject::flags` of a passage over a platform's edge.
const PLATFORM: u8 = 4;

/// The passages completed when the world finished loading.
///
/// The lot tables are read again after every structural edit, while TS3W
/// completes them once. So the owners come from the save, not from the live
/// objects, and the first result serves all later reads.
#[derive(Default)]
pub(crate) struct PortalFills {
    owners: HashMap<u64, Owner>,
    made: OnceLock<HashMap<(u64, u64), Fill>>,
}

/// Catalog key and slot table of a saved object.
#[derive(Clone, Copy, Debug)]
struct Owner {
    catalog: Tgi,
    slots: Option<Tgi>,
}

/// A completed passage and the saved one it belongs to.
#[derive(Debug, PartialEq)]
struct Fill {
    owner: u64,
    ends: [NodePoint; 2],
    permissions: u64,
    variants: Vec<PortalVariant>,
}

#[derive(Debug, PartialEq)]
enum Refusal {
    Catalog,
    Water,
    HorseEntries,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Catalog => "unreadable catalog record",
            Self::Water => "unknown pool or fountain area",
            Self::HorseEntries => "horse entries of a door",
        })
    }
}

impl PortalFills {
    /// Without Pets nothing is completed, so nothing is remembered.
    pub(crate) fn new(objects: &[SavedWorldObject], pets: bool) -> Self {
        let owners = objects
            .iter()
            .filter(|_| pets)
            .filter_map(|object| {
                let owner = Owner {
                    catalog: object.catalog?,
                    slots: object.slots,
                };
                Some((object.guid, owner))
            })
            .collect();
        Self {
            owners,
            made: OnceLock::new(),
        }
    }

    /// Complete the tables just read from the save. `lots` are their views.
    pub(crate) fn apply(&self, tables: &mut [(u64, LotPortals)], lots: &[LotView]) {
        if self.owners.is_empty() {
            return;
        }
        let made = self.made.get_or_init(|| {
            let catalog = |key: Tgi| {
                crate::object_factory::catalog_resource(key)
                    .map_err(|_| Refusal::Catalog)?
                    .map(|bytes| record(&bytes))
                    .transpose()
            };
            self.make(tables, lots, catalog)
        });
        for (id, table) in tables {
            replace(*id, table, made);
        }
    }

    fn make(
        &self,
        tables: &[(u64, LotPortals)],
        lots: &[LotView],
        catalog: impl Fn(Tgi) -> Result<Option<objd::Routing>, Refusal>,
    ) -> HashMap<(u64, u64), Fill> {
        let mut made = HashMap::new();
        for (id, table) in tables {
            let Some(view) = lots.iter().find(|lot| lot.id == *id) else {
                continue;
            };
            for portal in &table.connectivity.portal_list {
                if !portal.variants.is_empty() {
                    continue;
                }
                let Some(owner) = self.owners.get(&portal.owner) else {
                    continue;
                };
                let key = owner.catalog;
                let kind = Kind::of_helper(Some(key));
                let record = || {
                    let object = key.type_id == types::OBJD;
                    object
                        .then(|| catalog(key))
                        .transpose()
                        .map(Option::flatten)
                };
                let entries = |door| has_horse_entries(owner.slots, door);
                let water = |kind, p| in_water(view, kind, p);
                match complete(portal, kind, record, entries, water) {
                    Ok(Some(fill)) => {
                        made.insert((*id, portal.id), fill);
                    }
                    Ok(None) => {}
                    Err(refusal) => eprintln!(
                        "Saved portal {} of {:016X} on lot {id:016X} keeps its permissions: {refusal}",
                        portal.id, portal.owner
                    ),
                }
            }
        }
        made
    }
}

/// What a passage saved without variants receives. `None` leaves it as saved.
fn complete(
    portal: &PortalObject,
    kind: Option<Kind>,
    catalog: impl Fn() -> Result<Option<objd::Routing>, Refusal>,
    horse_entries: impl Fn(u32) -> bool,
    in_water: impl Fn(Kind, End) -> Result<bool, Unsupported>,
) -> Result<Option<Fill>, Refusal> {
    let [start, end] = portal.ends.map(|p| End {
        x: p.x,
        z: p.z,
        level: p.level,
    });
    let pair = PortalCost {
        owner: portal.owner,
        start,
        end,
        cost: portal.cost,
    };
    let helper =
        |kind| Generated::new(kind, pair, true, |p| in_water(kind, p)).map_err(|_| Refusal::Water);
    let mut made = None;
    match kind {
        Some(kind) if kind != Kind::Platform => made = Some(helper(kind)?),
        _ => {
            let Some(record) = catalog()? else {
                return Ok(None);
            };
            if portal.flags & PLATFORM != 0 {
                // This set replaces that of a door.
                made = Some(helper(Kind::Platform)?);
            } else if is_door(&record) {
                if portal.door.is_some_and(horse_entries) {
                    return Err(Refusal::HorseEntries);
                }
                made = Some(Generated::door(pair, &record));
            }
        }
    }
    Ok(made.map(|made| Fill {
        owner: portal.owner,
        ends: portal.ends,
        permissions: made.permissions,
        variants: made
            .variants
            .into_iter()
            .map(|(points, mask)| PortalVariant {
                points: points.map(|p| NodePoint {
                    x: p.x,
                    z: p.z,
                    level: p.level,
                }),
                mask,
            })
            .collect(),
    }))
}

/// The catalog words as the original keeps them in memory.
fn record(bytes: &[u8]) -> Result<objd::Routing, Refusal> {
    let mut record = objd::routing(bytes).map_err(|_| Refusal::Catalog)?;
    if record.build_categories == 0 {
        record.build_categories = crate::catalog_products::build_categories(record.object_flags);
    }
    Ok(record)
}

/// Whether the owner has all four horse slots of this door. An unreadable
/// table counts as such, since they cannot be ruled out.
fn has_horse_entries(slots: Option<Tgi>, door: u32) -> bool {
    let Some(key) = slots else {
        return false;
    };
    let rows = crate::slots::find_slot_resource(key, |bytes| {
        Ok(oh_formats::lot::parse_routing_slots(bytes)?)
    });
    let Ok(rows) = rows else {
        return true;
    };
    rows.is_some_and(|rows| {
        ["FrontEntry", "FrontExit", "RearEntry", "RearExit"]
            .into_iter()
            .all(|end| {
                let name = format!("RoutingSlot_Door{door}_Horse_{end}");
                let hash = crate::object_factory::override_id(&name);
                rows.iter().any(|row| row.name_hash == hash)
            })
    })
}

/// Whether the catalog calls the object a door, or cannot be read.
pub(super) fn may_be_door(catalog: Option<Tgi>) -> bool {
    let read = |key| crate::object_factory::catalog_resource(key).ok().flatten();
    let bytes = catalog.and_then(read);
    let record = bytes.and_then(|bytes| record(&bytes).ok());
    record.map_or(true, |record| is_door(&record))
}

/// Doors, gates, arches and elevator doors, by the catalog.
fn is_door(record: &objd::Routing) -> bool {
    record.object_flags & (1 << 20) != 0 || record.build_categories & 0x4000_010a != 0
}

/// Lot list and area tables share a passage, so they share its replacement.
fn replace(id: u64, table: &mut LotPortals, made: &HashMap<(u64, u64), Fill>) {
    let mut replaced: HashMap<u64, Arc<PortalObject>> = HashMap::new();
    let mut update = |portal: &mut Arc<PortalObject>| {
        let Some(fill) = made.get(&(id, portal.id)) else {
            return;
        };
        // A rebuilt lot numbers its passages anew.
        if fill.owner != portal.owner || fill.ends != portal.ends || !portal.variants.is_empty() {
            return;
        }
        *portal = Arc::clone(replaced.entry(portal.id).or_insert_with(|| {
            Arc::new(PortalObject {
                permissions: fill.permissions,
                variants: fill.variants.clone(),
                ..(**portal).clone()
            })
        }));
    };
    let lot = table.connectivity_mut();
    lot.portal_list.iter_mut().for_each(&mut update);
    for area in &mut lot.areas {
        let portals = area.portals.iter_mut().flatten();
        portals.chain(&mut area.internal).for_each(&mut update);
    }
}

#[cfg(test)]
mod tests;
