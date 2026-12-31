//! Changes to registered object footprints made during managed post-load.

#[cfg(native_stubs)]
use std::collections::BTreeSet;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use super::{edit, Level, LotGeometry, PortalCheckCache, Square, Unsupported};
use crate::route_search::unreadable;
#[cfg(native_stubs)]
use crate::saved_world_routing::LotGround;
#[cfg(native_stubs)]
use oh_formats::lot_routing::{Geometry, GeometryData, LevelGeometryRef};
use oh_formats::lot_routing::{ObjectShape, ShapeGroup};

/// Centre in lot XZ and radius.
type Circle = ([f32; 2], f32);
/// The lowest and the highest floor.
type Floors = [i32; 2];
type Outlines = HashMap<u32, Vec<Vec<[f32; 2]>>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Updates {
    stale: HashSet<u64>,
    replacements: HashMap<u32, ObjectShape>,
    /// Owners that stand here without a readable outline, a contour around
    /// every shape each may have, and the floors it may be on. Mask entries
    /// refer to them by [`unknown_index`].
    unknown: Vec<(u64, ShapeGroup, Option<Floors>)>,
}

/// Whether an unknown owner may be on the floor.
fn may_be_on(floors: Option<Floors>, floor: i32) -> bool {
    floors.map_or(true, |[lowest, highest]| {
        (lowest..=highest).contains(&floor)
    })
}

/// Counts down from the end, where no saved or temporary entry reaches.
fn unknown_index(position: usize) -> u32 {
    u32::MAX - position as u32
}

/// An octagon around the circle.
fn around([x, z]: [f32; 2], radius: f32) -> ShapeGroup {
    let corner = radius * 1.09;
    let contour = (0..8).map(|i| {
        let (sin, cos) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
        [x + cos * corner, z + sin * corner]
    });
    edit::group(vec![contour.collect()])
}

/// A shape from elsewhere, shared with the routing: it may have thousands of
/// them, and most stay the same from one edit to the next.
#[cfg(native_stubs)]
struct Arrived(Arc<crate::saved_world_routing::Settled>);

#[cfg(native_stubs)]
impl PartialEq for Arrived {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

/// Everything that decides how the tables of one lot are edited. Whatever
/// else [`LotGeometry::update`] or [`LotGeometry::settle`] comes to depend on
/// has to be added here, or the tables go stale without a word.
#[cfg(native_stubs)]
#[derive(Default, PartialEq)]
struct LotEdits {
    removed: BTreeSet<u64>,
    stale: BTreeSet<u64>,
    unplaced: BTreeSet<u64>,
    outlines: Outlines,
    arrived: Vec<Arrived>,
    ground: Option<Arc<LotGround>>,
}

/// The edits behind the tables that [`apply_updates`] made last.
#[cfg(native_stubs)]
#[derive(Default)]
pub(crate) struct AppliedEdits {
    lots: HashMap<u64, LotEdits>,
    /// Positions of the unmodified lots whose tables name an owner, so that
    /// a change looks only at its own lots.
    owners: Option<Arc<HashMap<u64, Vec<usize>>>>,
}

#[cfg(native_stubs)]
impl AppliedEdits {
    /// The unmodified tables of this lot are others now.
    pub(crate) fn forget(&mut self, lot: u64) {
        self.lots.remove(&lot);
        self.owners = None;
    }
}

/// A proxy is registered under the complement of its owner.
#[cfg(native_stubs)]
fn either(owner: u64) -> u64 {
    owner.min(!owner)
}

/// The search cache owns the unmodified lot. Mutate just the mounted
/// world's copy and only the floors touched by a footprint change. A lot
/// whose edits are those of the `last` tables is taken from them.
#[cfg(native_stubs)]
pub(crate) fn apply_updates(
    portals: &mut Arc<[(u64, crate::route_search::world_portals::LotPortals)]>,
    last: Option<(
        &[(u64, crate::route_search::world_portals::LotPortals)],
        &AppliedEdits,
    )>,
    routing: &crate::saved_world_routing::SavedWorldRouting,
) -> AppliedEdits {
    let mut applied = AppliedEdits {
        lots: HashMap::new(),
        owners: last.and_then(|(_, last)| last.owners.clone()),
    };
    let removed = routing.removed_owners();
    let stale = routing.stale_shapes();
    let outlines = routing.outlines();
    let settled = routing.settled();
    let grounds = routing.grounds();
    if removed.is_empty()
        && stale.is_empty()
        && outlines.is_empty()
        && settled.is_empty()
        && grounds.is_empty()
    {
        return applied;
    }
    // A shape that stands elsewhere is not on its saved lot and level.
    let removed: HashSet<_> = removed.iter().chain(settled.keys()).copied().collect();
    let mut arrived = HashMap::<u64, Vec<_>>::new();
    for (&owner, shape) in settled {
        if !routing.owner_removed(owner) {
            arrived.entry(shape.lot).or_default().push((owner, shape));
        }
    }
    let unplaced: HashSet<_> = routing.misplaced().map(|(owner, _)| owner).collect();
    let mut by_lot = HashMap::<u64, Outlines>::new();
    for (&(lot, index), contours) in outlines {
        by_lot
            .entry(lot)
            .or_default()
            .insert(index, contours.clone());
    }
    let owners = applied.owners.get_or_insert_with(|| {
        let mut lots = HashMap::<u64, Vec<usize>>::new();
        for (at, (_, lot)) in portals.iter().enumerate() {
            for owner in lot.geometry.iter().flat_map(LotGeometry::entry_owners) {
                let lots = lots.entry(either(owner)).or_default();
                if lots.last() != Some(&at) {
                    lots.push(at);
                }
            }
        }
        Arc::new(lots)
    });
    let mut here = HashMap::<usize, LotEdits>::new();
    let mut sort = |all: &HashSet<u64>, part: fn(&mut LotEdits) -> &mut BTreeSet<u64>| {
        for &owner in all {
            for &at in owners.get(&either(owner)).into_iter().flatten() {
                part(here.entry(at).or_default()).insert(owner);
            }
        }
    };
    sort(&removed, |edits| &mut edits.removed);
    sort(stale, |edits| &mut edits.stale);
    sort(&unplaced, |edits| &mut edits.unplaced);
    for (at, (id, lot)) in Arc::make_mut(portals).iter_mut().enumerate() {
        let Some(geometry) = &mut lot.geometry else {
            continue;
        };
        let mut arrived = arrived.remove(id).unwrap_or_default();
        arrived.sort_unstable_by_key(|&(owner, _)| owner);
        let edits = LotEdits {
            outlines: by_lot.remove(id).unwrap_or_default(),
            arrived: arrived
                .into_iter()
                .map(|(_, shape)| Arrived(Arc::clone(shape)))
                .collect(),
            ground: grounds.get(id).cloned(),
            ..here.remove(&at).unwrap_or_default()
        };
        if edits == LotEdits::default() {
            continue;
        }
        let same = last.and_then(|(tables, last)| {
            let (found, lot) = tables.get(at)?;
            (found == id && last.lots.get(id) == Some(&edits)).then_some(lot.geometry.as_ref()?)
        });
        if let Some(same) = same {
            geometry.clone_from(same);
        } else {
            geometry.update(&removed, stale, &unplaced, &edits.outlines);
            geometry.settle(edits.arrived.iter().map(|shape| &*shape.0));
            if let Some(ground) = &edits.ground {
                geometry.draw_ground(ground);
            }
        }
        applied.lots.insert(*id, edits);
    }
    applied
}

/// Lays the places where misplaced owners may be over the tables that
/// [`apply_updates`] made. They change with every step of such an owner.
#[cfg(native_stubs)]
pub(crate) fn apply_unknown(
    portals: &mut Arc<[(u64, crate::route_search::world_portals::LotPortals)]>,
    routing: &crate::saved_world_routing::SavedWorldRouting,
) {
    if routing.misplaced().next().is_none() {
        return;
    }
    for (_, lot) in Arc::make_mut(portals) {
        if let Some(geometry) = &mut lot.geometry {
            let unknown = routing.misplaced().map(|(owner, reach)| {
                let local = reach.map(|reach| {
                    let [x, z] = reach.center;
                    let [x, _, z] = geometry.placement.world_to_local([x, 0.0, z]);
                    ([x, z], reach.lot)
                });
                (owner, local, reach.and_then(|reach| reach.floors))
            });
            let unknown = unknown.collect::<Vec<_>>();
            geometry.mark_unknown(&unknown);
        }
    }
}

impl LotGeometry {
    /// Owners in the tables of the floors, with repeats.
    #[cfg(native_stubs)]
    fn entry_owners(&self) -> impl Iterator<Item = u64> + '_ {
        let entries = self.levels.iter().flat_map(|level| &level.entries);
        entries.filter_map(|entry| self.register.owner(entry.geometry_id))
    }

    /// Makes every cell that such an owner may touch unsupported. Without a
    /// circle it may be anywhere, and without floors on any of them.
    pub(in crate::route_search) fn mark_unknown(
        &mut self,
        owners: &[(u64, Option<Circle>, Option<Floors>)],
    ) {
        let root = self.root_square();
        let mut unknown = Vec::new();
        for &(owner, reach, floors) in owners {
            let (center, radius) = reach.unwrap_or(([root.x, root.z], root.size));
            let group = around(center, radius);
            if root.overlaps_group(&group, 0.0) {
                unknown.push((owner, group, floors));
            }
        }
        if unknown.is_empty() {
            return;
        }
        for level in &mut self.levels {
            for (position, (_, group, floors)) in unknown.iter().enumerate() {
                if may_be_on(*floors, level.floor) {
                    let level = Arc::make_mut(level);
                    level.add_group(root, unknown_index(position), group, 0.0);
                }
            }
        }
        Arc::make_mut(&mut self.updates).unknown = unknown;
        self.prepared = Arc::default();
    }

    pub(super) fn unknown(&self, index: u32) -> Option<&(u64, ShapeGroup, Option<Floors>)> {
        self.updates.unknown.get((u32::MAX - index) as usize)
    }

    /// The owners that the query counts and whose shapes on the floor are not
    /// in its tables, with bounds of their places.
    pub(in crate::route_search) fn unknown_bounds<'a>(
        &'a self,
        floor: i32,
        cache: &'a PortalCheckCache,
    ) -> impl Iterator<Item = (u64, [f32; 4])> + 'a {
        let owners = self.updates.unknown.iter();
        owners
            .filter(move |(owner, _, floors)| may_be_on(*floors, floor) && !cache.excepts(*owner))
            .map(|(owner, group, _)| (*owner, group.bounds))
    }

    /// The mask entry is of an unknown owner that does not reach the square.
    pub(super) fn beyond_unknown(&self, index: u32, square: Square) -> bool {
        self.unknown(index)
            .is_some_and(|(_, group, _)| !square.overlaps_group(group, 0.0))
    }

    pub(in crate::route_search) fn live_shape(&self, id: u32) -> Result<&ObjectShape, Unsupported> {
        let shape = self
            .updates
            .replacements
            .get(&id)
            .or_else(|| self.register.shape(id))
            .ok_or(Unsupported)?;
        if self.updates.stale.contains(&shape.owner) {
            return Err(unreadable::refuse(shape.owner));
        }
        Ok(shape)
    }

    /// The entry is of an owner that the query passes, and whose own outline
    /// is out of date.
    pub(in crate::route_search) fn excepts_stale(
        &self,
        level: &Level,
        index: u32,
        cache: &PortalCheckCache,
    ) -> bool {
        if self.updates.stale.is_empty() {
            return false;
        }
        let entry = level.entries.get(index as usize);
        let owner = entry.and_then(|entry| self.register.owner(entry.geometry_id));
        // A proxy is registered under the complement of its owner.
        owner.is_some_and(|owner| {
            [owner, !owner]
                .iter()
                .any(|id| self.updates.stale.contains(id) && cache.excepts(*id))
        })
    }

    /// Diagnostics: the owner whose unreadable shape makes the cell at `point`
    /// unsupported.
    #[cfg(native_stubs)]
    pub(in crate::route_search) fn unreadable_owner(
        &self,
        point: super::NodePoint,
        cache: &PortalCheckCache,
    ) -> Option<u64> {
        let level = self.active_level(point.level, cache).ok()??;
        let sample = self.sample(&level, point, false)?;
        let mask = sample.masks.iter().find(|mask| {
            !self.beyond_unknown(mask.level_index, sample.square)
                && self
                    .group_info(&level, mask.level_index, cache, false)
                    .is_err()
        })?;
        if let Some(&(owner, ..)) = self.unknown(mask.level_index) {
            return Some(owner);
        }
        let entry = level.entries.get(mask.level_index as usize)?;
        let owner = self.register.owner(entry.geometry_id)?;
        // A proxy is registered under the complement of its owner.
        Some(if self.updates.stale.contains(&!owner) {
            !owner
        } else {
            owner
        })
    }

    #[cfg(all(test, native_stubs))]
    pub(in crate::route_search) fn mark_stale(&mut self, owner: u64) {
        Arc::make_mut(&mut self.updates).stale.insert(owner);
    }

    #[cfg(all(test, native_stubs))]
    pub(in crate::route_search) fn arrive(&mut self, shape: &crate::saved_world_routing::Settled) {
        self.settle([shape].into_iter());
    }

    /// Applies the changes to this lot's copy. A shape that cannot be
    /// rebuilt only makes queries that reach its owner unsupported.
    ///
    /// Of the `stale` owners, the `unplaced` ones have left the cells of their
    /// shapes; [`Self::mark_unknown`] covers the cells they may be in now.
    pub(in crate::route_search) fn update(
        &mut self,
        removed: &HashSet<u64>,
        stale: &HashSet<u64>,
        unplaced: &HashSet<u64>,
        outlines: &Outlines,
    ) {
        let mut changes = Updates::default();
        for (&index, contours) in outlines {
            // Outline keys come from this lot's own register.
            let Some(mut shape) = self.register.shape(index).cloned() else {
                debug_assert!(false, "outline for unknown shape {index}");
                continue;
            };
            match shape.groups.first_mut().filter(|g| g.cached) {
                Some(group) => {
                    *group = edit::group(contours.clone());
                    changes.replacements.insert(index, shape);
                }
                None => {
                    changes.stale.insert(shape.owner);
                }
            }
        }
        let mut touched = !changes.stale.is_empty();
        let mut levels = self.levels.clone();
        let filter = PortalCheckCache::default();
        for floor in &mut levels {
            let mut deleted = Vec::new();
            let mut left = Vec::new();
            let mut rebuild = Vec::new();
            for (index, &entry) in floor.entries.iter().enumerate() {
                let Some(owner) = self.register.owner(entry.geometry_id) else {
                    // Leave an unresolved link for the caller that actually visits it.
                    continue;
                };
                if outlines.is_empty()
                    && ![owner, !owner]
                        .iter()
                        .any(|id| removed.contains(id) || stale.contains(id))
                {
                    continue;
                }
                let info = match self.raw_info(entry, &filter) {
                    Ok(info) => info,
                    Err(Unsupported) => {
                        // A broken proxy chain only affects its own owner.
                        changes.stale.insert(owner);
                        touched = true;
                        continue;
                    }
                };
                if removed.contains(&info.shape.owner) {
                    deleted.push(index);
                } else if stale.contains(&info.shape.owner) {
                    changes.stale.insert(info.shape.owner);
                    touched = true;
                    if unplaced.contains(&info.shape.owner) {
                        left.push(index);
                    }
                } else if entry.metadata as u8 == 0 {
                    if let Some(shape) = changes.replacements.get(&info.shape.index) {
                        rebuild.push((index, &shape.groups[0], info.padding));
                    }
                }
            }
            if deleted.is_empty() && left.is_empty() && rebuild.is_empty() {
                continue;
            }
            touched = true;
            let level = Arc::make_mut(floor);
            let mut remove = vec![false; level.entries.len()];
            for &index in deleted.iter().chain(&left) {
                remove[index] = true;
            }
            for &(index, _, _) in &rebuild {
                remove[index] = true;
            }
            level.remove_groups(&remove);
            for (index, group, padding) in rebuild {
                level.add_group(self.root_square(), index as u32, group, padding);
            }
            if !deleted.is_empty() {
                level.discard(&deleted);
            }
        }
        if !touched && changes.replacements.is_empty() {
            // Keep prepared tunnels of a lot the changes don't reach.
            return;
        }
        self.levels = levels;
        self.updates = Arc::new(changes);
        self.prepared = Arc::default();
    }

    /// Adds the materials of the ground to a lot that was saved without them.
    #[cfg(native_stubs)]
    pub(super) fn draw_ground(&mut self, ground: &LotGround) {
        const MATERIAL: i8 = 22;
        const PATCH: u32 = 9;
        const LOT: u32 = 7;
        const FILLED: u32 = 0x200;

        let Some(at) = self.levels.iter().position(|level| level.floor == 0) else {
            return;
        };
        let lot = self.placement.id();
        let root = self.root_square();
        let register = Arc::make_mut(&mut self.register);
        let level = Arc::make_mut(&mut self.levels[at]);
        let whole = level.entries.iter().map(|entry| entry.geometry_id);
        let whole = whole.filter_map(|id| Some((id, register.record(id)?)));
        let whole = whole
            .filter(|(_, record)| record.kind == LOT && record.owner == Some(lot))
            .find(|(_, record)| matches!(record.data, GeometryData::Shape { .. }))
            .map(|(id, _)| id);
        if let Some(id) = whole {
            register.set_cost(id, ground.cost);
        }
        for (index, patch) in (0u64..).zip(&ground.patches) {
            let group = ShapeGroup::new(vec![patch.contour.clone()]);
            let selector = MATERIAL as u8;
            let shape = ObjectShape {
                index: 1,
                lot,
                owner: index << 16 | u64::from(selector) << 8 | 5,
                clearance: 0.,
                flags: u32::from_le_bytes([0, selector, 0, 4]),
                level_offset: 0,
                options: patch.material,
                groups: vec![group.clone()],
            };
            let fresh = Geometry::direct(PATCH, shape, patch.cost, &[]);
            let geometry_id = register.append(&fresh) + 1;
            let entry = level.entries.len() as u32;
            level.entries.push(LevelGeometryRef {
                geometry_id,
                metadata: FILLED,
            });
            level.add_group(root, entry, &group, 0.);
        }
        self.prepared = Arc::default();
    }

    /// Adds shapes that came from another lot or level, with the floors that
    /// the lot does not have yet.
    #[cfg(native_stubs)]
    pub(super) fn settle<'a>(
        &mut self,
        arrived: impl Iterator<Item = &'a crate::saved_world_routing::Settled>,
    ) {
        let mut entries = Vec::new();
        for settled in arrived {
            let by = Arc::make_mut(&mut self.register).append(&settled.geometry);
            entries.extend(settled.entries.iter().map(|&(floor, mut entry)| {
                entry.geometry_id += by;
                (floor, entry)
            }));
        }
        let filter = PortalCheckCache::default();
        for (floor, entry) in entries {
            let found = self.levels.iter().position(|level| level.floor == floor);
            let at = found.unwrap_or_else(|| {
                self.levels.push(Arc::new(Level::empty(floor)));
                self.levels.len() - 1
            });
            let part = usize::from(entry.metadata as u8);
            let group = self.raw_info(entry, &filter).ok().and_then(|info| {
                let group = info.shape.groups.get(part)?;
                Some((group.clone(), info.padding))
            });
            let root = self.root_square();
            let level = Arc::make_mut(&mut self.levels[at]);
            let index = level.entries.len() as u32;
            level.entries.push(entry);
            if let Some((group, padding)) = group {
                level.add_group(root, index, &group, padding);
            }
            self.prepared = Arc::default();
        }
    }
}

impl Level {
    /// The floor that the original makes when a shape registers where the lot
    /// has none: no cell of it can be crossed.
    #[cfg(native_stubs)]
    pub(super) fn empty(floor: i32) -> Self {
        Self {
            floor,
            entries: Vec::new(),
            nodes: Vec::new(),
            masks: Vec::new(),
            fallback: (12, f32::MAX),
            temporary: Vec::new(),
        }
    }

    /// Dropping an object also removes it from lookups by owner. Mask
    /// indices reference positions in this table, not register IDs.
    fn discard(&mut self, deleted: &[usize]) {
        let mut remap = vec![0; self.entries.len()];
        let mut kept = 0;
        let mut indices = deleted.iter().copied().peekable();
        for (index, to) in remap.iter_mut().enumerate() {
            if indices.peek() == Some(&index) {
                indices.next();
            } else {
                *to = kept as u32;
                self.entries[kept] = self.entries[index];
                kept += 1;
            }
        }
        self.entries.truncate(kept);
        for item in &mut self.masks {
            item.level_index = remap[item.level_index as usize];
        }
    }
}
