//! Which of two overlapping rugs lies on the other.
//!
//! The original keeps the rugs of each lot in the order in which they were
//! laid. The order number of a rug is one more than the highest one of the
//! older rugs that it overlaps, or zero without such a rug, and the renderer
//! draws a rug nearer by that number. A rug that comes to the lot, moves or
//! turns is laid anew, so it goes on top. One that leaves lets the younger
//! rugs above it sink. The lot saves its list with the numbers and a load
//! takes them as they are.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Result;
use oh_dbpf::{Package, Tgi};
use oh_formats::lot::managers::{self, Rug, RUGS_TYPE};
use oh_world::native_objects::NativeTransform;

use super::{footsteps, lot_queries::with_world, Reader, READERS};
use crate::{route_plan::Unsupported, save_resource_scope::active_package};

/// Numbers every published state, also across worlds. Zero is no world.
static REVISION: AtomicU64 = AtomicU64::new(1);

fn next_revision() -> u64 {
    REVISION.fetch_add(1, Ordering::Relaxed)
}

/// The rugs among the objects, and those that something may have moved since
/// the last look, in the order of their last move.
#[derive(Default)]
pub(super) struct Touched {
    known: HashSet<u64>,
    /// How many of the rugs found among the objects are known. A step or the
    /// load may find a rug before the lists are settled.
    learned: usize,
    moved: Vec<u64>,
}

impl Touched {
    pub(super) fn touch(&mut self, guid: u64) {
        if self.known.contains(&guid) && self.moved.last() != Some(&guid) {
            self.moved.retain(|&other| other != guid);
            self.moved.push(guid);
        }
    }

    /// Takes the rugs that were found since the last call as moved.
    fn learn(&mut self, found: &[u64]) {
        for &guid in found.get(self.learned..).unwrap_or_default() {
            self.known.insert(guid);
            self.touch(guid);
        }
        self.learned = found.len();
    }
}

/// Where a rug lies: level and world pose.
type Stand = (i32, NativeTransform);

struct Row {
    rug: Rug,
    /// Unknown until the object of a saved row is seen on its lot.
    stand: Option<Stand>,
}

#[derive(Default)]
struct Rugs {
    /// The oldest first.
    rows: Vec<Row>,
    /// The save holds another list.
    changed: bool,
    /// The save holds a list that cannot be read, which stays as it is.
    unread: bool,
}

/// The rugs among the given ones that a rug overlaps.
type Meets<'a> = dyn Fn(u64, i8, &[u64]) -> Option<Vec<u64>> + 'a;

fn tiles_meet(a: [u8; 4], b: [u8; 4]) -> bool {
    (0..2).all(|axis| a[axis] < b[axis + 2] && b[axis] < a[axis + 2])
}

impl Rugs {
    /// The order number of the rug at `index`, or `None` if its outline is
    /// not known. The tiles of a saved row can be out of date, so they do not
    /// matter here.
    fn order(&self, index: usize, meets: &Meets<'_>) -> Option<u16> {
        let rug = self.rows[index].rug;
        let older = self.rows[..index].iter().map(|row| row.rug);
        let older: Vec<_> = older.filter(|other| other.level == rug.level).collect();
        if older.is_empty() {
            return Some(0);
        }
        let ids: Vec<_> = older.iter().map(|other| other.id).collect();
        let under = meets(rug.id, rug.level, &ids)?;
        let under = older.iter().filter(|other| under.contains(&other.id));
        Some(under.map(|r| r.order.saturating_add(1)).max().unwrap_or(0))
    }

    fn lay(&mut self, id: u64, tiles: [u8; 4], stand: Stand, meets: &Meets<'_>) {
        self.rows.push(Row {
            rug: Rug {
                id,
                tiles,
                order: 0,
                level: stand.0 as i8,
                flag: 0,
            },
            stand: Some(stand),
        });
        let index = self.rows.len() - 1;
        self.rows[index].rug.order = self.order(index, meets).unwrap_or(0);
        self.changed = true;
    }

    /// Takes a rug away. Only younger rugs of its level can sink, and only
    /// where it was or where another one sank.
    fn lift(&mut self, index: usize, meets: &Meets<'_>) {
        let gone = self.rows.remove(index).rug;
        self.changed = true;
        let mut sunk = vec![gone.tiles];
        for at in index..self.rows.len() {
            let rug = self.rows[at].rug;
            if rug.level != gone.level || !sunk.iter().any(|&t| tiles_meet(t, rug.tiles)) {
                continue;
            }
            if let Some(order) = self.order(at, meets).filter(|&order| order != rug.order) {
                self.rows[at].rug.order = order;
                sunk.push(rug.tiles);
            }
        }
    }
}

/// The rugs of all lots.
#[derive(Default)]
pub(super) struct RugOrder {
    lots: HashMap<u64, Rugs>,
    /// The lot whose list names a rug.
    homes: HashMap<u64, u64>,
    loaded: bool,
    /// Lots whose list something else has replaced in the package.
    stale: Vec<u64>,
    revision: u64,
}

impl RugOrder {
    pub(super) fn forget_lot(&mut self, lot: u64) {
        self.lots.remove(&lot);
        self.homes.retain(|_, home| *home != lot);
        self.revision = next_revision();
    }

    /// The package holds an empty list for this lot now, so one that could
    /// not be read no longer has to stay.
    pub(super) fn emptied(&mut self, lot: u64) {
        if let Some(rugs) = self.lots.get_mut(&lot) {
            rugs.unread = false;
        }
    }

    /// Reads the list of a lot. The rows wait for their objects.
    fn read(&mut self, package: &Package, lot: u64) -> Result<()> {
        self.forget_lot(lot);
        let key = key(lot);
        let mut entries = package.entries().iter();
        let entry = entries.find(|entry| entry.tgi == key && entry.has_stream());
        if let Some(entry) = entry {
            let rugs = self.lots.entry(lot).or_default();
            rugs.unread = true;
            let rows = managers::rugs(&package.read(entry)?)?;
            rugs.unread = false;
            self.homes.extend(rows.iter().map(|rug| (rug.id, lot)));
            let rows = rows.into_iter().map(|rug| Row { rug, stand: None });
            rugs.rows = rows.collect();
        }
        Ok(())
    }
}

fn key(lot: u64) -> Tgi {
    Tgi {
        type_id: RUGS_TYPE,
        group: 0,
        instance: lot,
    }
}

/// The lot, level and pose of a rug that lies on a lot.
fn standing(reader: &Reader, guid: u64) -> Option<(u64, Stand)> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    if reader.unmanaged.contains_key(&guid) {
        return None;
    }
    let pose = object.world_transform()?;
    let placed = reader.own_location_fields(object, object.location?)?;
    (placed.lot != 0 && placed.level != i32::MAX).then_some((placed.lot, (placed.level, pose)))
}

/// A rug that ends on the edge of a tile does not reach the next one, though
/// its turned corners are rounded.
const EDGE: f32 = 1. / 256.;

/// The tiles under a rug.
fn tiles(reader: &Reader, package: &Package, guid: u64, level: i32) -> Option<[u8; 4]> {
    let outlines = with_world(reader, Some(package), |world| {
        world.pair_outlines(guid, level)
    });
    let points: Vec<_> = outlines.ok()?.into_iter().flat_map(|o| o.0).collect();
    let edge = |axis: usize, pick: fn(f32, f32) -> f32| {
        points.iter().map(|point| point[axis]).reduce(pick)
    };
    let [x, z] = [edge(0, f32::min)?, edge(1, f32::min)?].map(|v| (v + EDGE).floor() as u8);
    let [end_x, end_z] = [edge(0, f32::max)?, edge(1, f32::max)?].map(|v| (v - EDGE).ceil() as u8);
    Some([x, z, end_x, end_z])
}

fn report(guid: u64, check: &str) {
    eprintln!("RUG_ORDER_UNRESOLVED rug={guid:016X} check={check}");
}

/// Whether [`settle`] has nothing to do.
fn is_settled(reader: &Reader) -> bool {
    let rugs = &reader.locations.rugs;
    reader.rug_order.loaded
        && reader.rug_order.stale.is_empty()
        && rugs.moved.is_empty()
        && rugs.learned == reader.rugs.guids().len()
        && reader.rugs.saw_all(&reader.world)
}

/// Brings the lists up to the rugs that came, moved or went since the last
/// call. Without such a rug it costs nothing.
pub(super) fn settle(reader: &mut Reader, package: &Package) {
    footsteps::update_rugs(reader);
    reader.locations.rugs.learn(reader.rugs.guids());
    let mut order = std::mem::take(&mut reader.rug_order);
    if !order.loaded {
        order.loaded = true;
        order.revision = next_revision();
        order.stale.extend(
            (package.entries().iter())
                .filter(|entry| entry.tgi == key(entry.tgi.instance) && entry.has_stream())
                .map(|entry| entry.tgi.instance),
        );
    }
    for lot in std::mem::take(&mut order.stale) {
        if let Err(error) = order.read(package, lot) {
            eprintln!("RUG_ORDER_UNREAD lot={lot:016X}: {error:#}");
        }
        for row in order.lots.get(&lot).iter().flat_map(|rugs| &rugs.rows) {
            reader.locations.rugs.touch(row.rug.id);
        }
    }
    let moved = std::mem::take(&mut reader.locations.rugs.moved);
    for guid in moved {
        follow(reader, package, &mut order, guid);
    }
    reader.rug_order = order;
}

/// Asks which of the rugs on a lot a rug overlaps.
fn meets_on<'a>(
    reader: &'a Reader,
    package: &'a Package,
    lot: u64,
) -> impl Fn(u64, i8, &[u64]) -> Option<Vec<u64>> + 'a {
    move |id, level, others| {
        let level = level.into();
        let found = with_world(reader, Some(package), |world| {
            let mut found = Vec::new();
            for (outline, _) in world.pair_outlines(id, level)? {
                let [placed, unknown] = world.placed_among(lot, &outline, level, others)?;
                if !unknown.is_empty() {
                    return Err(Unsupported);
                }
                found.extend(placed);
            }
            Ok(found)
        });
        if found.is_err() {
            report(id, "outline");
        }
        found.ok()
    }
}

fn follow(reader: &Reader, package: &Package, order: &mut RugOrder, guid: u64) {
    let now = standing(reader, guid);
    let home = order.homes.get(&guid).copied();
    let rugs = home.and_then(|home| order.lots.get_mut(&home));
    if let Some(row) = rugs.and_then(|r| r.rows.iter_mut().find(|r| r.rug.id == guid)) {
        match now {
            // The object of a saved row can come later.
            None if row.stand.is_none() => return,
            // A saved rug keeps its place in the order.
            Some((lot, stand)) if Some(lot) == home && *row.stand.get_or_insert(stand) == stand => {
                return
            }
            _ => {}
        }
    }
    if let Some(home) = order.homes.remove(&guid) {
        if let Some(rugs) = order.lots.get_mut(&home) {
            if let Some(index) = rugs.rows.iter().position(|row| row.rug.id == guid) {
                rugs.lift(index, &meets_on(reader, package, home));
                order.revision = next_revision();
            }
        }
    }
    let Some((lot, stand)) = now else {
        return;
    };
    let Some(tiles) = tiles(reader, package, guid, stand.0) else {
        report(guid, "tiles");
        return;
    };
    let rugs = order.lots.entry(lot).or_default();
    rugs.lay(guid, tiles, stand, &meets_on(reader, package, lot));
    order.homes.insert(guid, lot);
    order.revision = next_revision();
}

/// Something wrote a new list for this lot into the package.
pub(crate) fn reload(lot: u64) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.rug_order.stale.push(lot);
        }
    }
}

/// Runs a query over the settled lists of the active world. The frame asks
/// each time, so only a look that has work to do counts as a write, which
/// would stop a route search.
fn settled<T>(query: impl FnOnce(&RugOrder) -> T) -> Option<T> {
    {
        let readers = READERS.read().ok()?;
        let reader = readers.active.as_ref()?;
        if is_settled(reader) {
            return Some(query(&reader.rug_order));
        }
    }
    let package = active_package().ok()??;
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    settle(reader, &package);
    Some(query(&reader.rug_order))
}

/// The rugs of a lot in the order in which they were laid.
pub(crate) fn of_lot(lot: u64) -> Vec<Rug> {
    let rows = |order: &RugOrder| {
        let rugs = order.lots.get(&lot)?;
        Some(rugs.rows.iter().map(|row| row.rug).collect())
    };
    settled(rows).flatten().unwrap_or_default()
}

/// Adds the lists that changed to the resources of a save.
pub(crate) fn save_resources(resources: &mut BTreeMap<Tgi, Vec<u8>>) {
    settled(|order| {
        for (&lot, rugs) in order.lots.iter().filter(|(_, r)| r.changed && !r.unread) {
            let rows: Vec<_> = rugs.rows.iter().map(|row| row.rug).collect();
            resources.insert(key(lot), managers::write_rugs(&rows));
        }
    });
}

/// The revision of the order and, if it is not `previous`, every rug that
/// lies on another one, with its order number.
pub(crate) fn snapshot(previous: u64) -> (u64, Vec<(u64, u16)>) {
    let changed = |order: &RugOrder| {
        if order.revision == previous {
            return (previous, Vec::new());
        }
        let rows = order.lots.values().flat_map(|rugs| &rugs.rows);
        let upper = rows.filter(|row| row.rug.order != 0);
        let rows = upper.map(|row| (row.rug.id, row.rug.order)).collect();
        (order.revision, rows)
    };
    settled(changed).unwrap_or_default()
}

#[cfg(test)]
mod tests;
