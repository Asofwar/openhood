//! Changes to registered object footprints made during managed post-load.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use super::{edit, Level, LotGeometry, PortalCheckCache, Unsupported};
use oh_formats::lot_routing::ObjectShape;

type Outlines = HashMap<u32, Vec<Vec<[f32; 2]>>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Updates {
    stale: HashSet<u64>,
    replacements: HashMap<u32, ObjectShape>,
}

/// The search cache owns the unmodified lot. Mutate just the mounted
/// world's copy and only the floors touched by a footprint change.
#[cfg(native_stubs)]
pub(crate) fn apply_updates(
    portals: &mut Arc<[(u64, crate::route_search::world_portals::LotPortals)]>,
    routing: &crate::saved_world_routing::SavedWorldRouting,
) {
    let removed = routing.removed_owners();
    let stale = routing.stale_shapes();
    let outlines = routing.outlines();
    if removed.is_empty() && stale.is_empty() && outlines.is_empty() {
        return;
    }
    let mut by_lot = HashMap::<u64, Outlines>::new();
    for (&(lot, index), contours) in outlines {
        by_lot
            .entry(lot)
            .or_default()
            .insert(index, contours.clone());
    }
    for (id, lot) in Arc::make_mut(portals) {
        if let Some(geometry) = &mut lot.geometry {
            let shapes = by_lot.remove(id).unwrap_or_default();
            geometry.update(removed, stale, &shapes);
        }
    }
}

impl LotGeometry {
    pub(in crate::route_search) fn live_shape(&self, id: u32) -> Result<&ObjectShape, Unsupported> {
        let shape = self
            .updates
            .replacements
            .get(&id)
            .or_else(|| self.register.shape(id))
            .ok_or(Unsupported)?;
        if self.updates.stale.contains(&shape.owner) {
            return Err(Unsupported);
        }
        Ok(shape)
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
            self.group_info(&level, mask.level_index, cache, false)
                .is_err()
        })?;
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

    /// Applies the changes to this lot's copy. A shape that cannot be
    /// rebuilt only makes queries that reach its owner unsupported.
    pub(super) fn update(
        &mut self,
        removed: &HashSet<u64>,
        stale: &HashSet<u64>,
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
                } else if entry.metadata as u8 == 0 {
                    if let Some(shape) = changes.replacements.get(&info.shape.index) {
                        rebuild.push((index, &shape.groups[0], info.padding));
                    }
                }
            }
            if deleted.is_empty() && rebuild.is_empty() {
                continue;
            }
            touched = true;
            let level = Arc::make_mut(floor);
            let mut remove = vec![false; level.entries.len()];
            for &index in &deleted {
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
}

impl Level {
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
