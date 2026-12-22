//! Route-local portal footprints. The cached tree stores geometry only.
//! Every cell lookup still applies the current route's flags and filter.

use super::{
    edit, open_class, Cell, Level, LotGeometry, NodePoint, PortalCheckCache, ShapeInfo, Unsupported,
};
use crate::route_search::planner::tunnels::{TunnelFootprint, EDGE, LOCK, TUNNEL};
use oh_formats::lot_routing::{LevelGeometryRef, ObjectShape};
use std::sync::Arc;

#[derive(Debug)]
pub(super) struct Prepared {
    footprints: Vec<TunnelFootprint>,
    removed: Vec<u64>,
    levels: Vec<Arc<Level>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Temporary {
    shape: ObjectShape,
    cost: f32,
}

impl Temporary {
    fn new(footprint: &TunnelFootprint) -> Self {
        Self {
            shape: ObjectShape {
                index: 0,
                lot: footprint.lot_id,
                owner: footprint.id,
                clearance: 0.0,
                flags: u32::from(footprint.kind) << 8 | u32::from(footprint.class as u8),
                level_offset: 0,
                options: 0,
                groups: vec![edit::group(vec![footprint.polygon.to_vec()])],
            },
            cost: footprint.cost,
        }
    }

    fn info(&self) -> ShapeInfo<'_> {
        ShapeInfo {
            selector: self.shape.selector(),
            owner: self.shape.owner,
            class: self.shape.flags as i8,
            cost: self.cost,
            padding: 0.0,
            shape: &self.shape,
        }
    }
}

impl LotGeometry {
    fn prepare(&self, cache: &PortalCheckCache) -> Result<Prepared, Unsupported> {
        let mut levels = self.levels.clone();
        let lot = self.placement.id();
        for saved in &mut levels {
            let floor = saved.floor;
            let on_floor = cache
                .footprints
                .iter()
                .filter(|f| f.lot_id == lot && f.level == floor);
            if cache.removed_footprints.is_empty() && on_floor.clone().next().is_none() {
                continue;
            }
            let mut removed = vec![false; saved.entries.len()];
            let mut existing = Vec::new();
            for (i, entry) in saved.entries.iter().enumerate() {
                if let Some(shape) = self.register.shape(entry.geometry_id) {
                    if !matches!(shape.selector(), 18 | 19 | 24) {
                        continue;
                    }
                    if cache.removed_footprints.contains(&shape.owner) {
                        removed[i] = true;
                    } else {
                        existing.push(shape.owner);
                    }
                }
            }
            if removed.contains(&true) {
                Arc::make_mut(saved).remove_groups(&removed);
            }
            for footprint in on_floor {
                if !matches!(footprint.kind, EDGE | TUNNEL | LOCK)
                    || !footprint.polygon.iter().flatten().all(|x| x.is_finite())
                {
                    return Err(Unsupported);
                }
                if !existing.contains(&footprint.id) {
                    let level = Arc::make_mut(saved);
                    let index = u32::try_from(level.entries.len() + level.temporary.len())
                        .map_err(|_| Unsupported)?;
                    let item = Temporary::new(footprint);
                    level.add_group(self.root_square(), index, &item.shape.groups[0], 0.0);
                    level.temporary.push(item);
                    existing.push(footprint.id);
                }
            }
        }
        Ok(Prepared {
            footprints: cache.footprints.clone(),
            removed: cache.removed_footprints.clone(),
            levels,
        })
    }

    pub(in crate::route_search) fn active_level(
        &self,
        floor: i32,
        cache: &PortalCheckCache,
    ) -> Result<Option<Arc<Level>>, Unsupported> {
        let Some(index) = self.levels.iter().position(|level| level.floor == floor) else {
            return Ok(None);
        };
        if cache.footprints.is_empty() && cache.removed_footprints.is_empty() {
            return Ok(Some(Arc::clone(&self.levels[index])));
        }
        let mut slot = self.prepared.lock().map_err(|_| Unsupported)?;
        if !slot.as_ref().is_some_and(|p| {
            p.footprints == cache.footprints && p.removed == cache.removed_footprints
        }) {
            *slot = Some(self.prepare(cache)?);
        }
        Ok(Some(Arc::clone(
            &slot.as_ref().ok_or(Unsupported)?.levels[index],
        )))
    }

    /// Temporary indices extend the saved level table without changing a
    /// register ID or exposing an ephemeral record through the saved data.
    pub(in crate::route_search) fn group_info<'a>(
        &'a self,
        level: &'a Level,
        index: u32,
        cache: &PortalCheckCache,
        raw: bool,
    ) -> Result<Option<(LevelGeometryRef, ShapeInfo<'a>)>, Unsupported> {
        if let Some(&(owner, ..)) = self.unknown(index) {
            return cache
                .excepts(owner)
                .then_some(None)
                .ok_or_else(|| crate::route_search::unreadable::refuse(owner));
        }
        let Some(&entry) = level.entries.get(index as usize) else {
            let item = level
                .temporary
                .get(index as usize - level.entries.len())
                .ok_or(Unsupported)?;
            return Ok(Some((
                LevelGeometryRef {
                    geometry_id: 0,
                    metadata: 0xa00,
                },
                item.info(),
            )));
        };
        let mut info = if raw {
            self.raw_info(entry, &PortalCheckCache::default())?
        } else if let Some(info) = self.shape_info(entry, cache)? {
            info
        } else {
            return Ok(None);
        };
        if matches!(info.selector, 18 | 19 | 24) {
            if let Some(footprint) = cache.footprints.iter().find(|f| {
                f.lot_id == self.placement.id() && f.level == level.floor && f.id == info.owner
            }) {
                info.class = footprint.class;
            }
        }
        Ok(Some((entry, info)))
    }

    /// Obstacles on a traversed cell use unfiltered group classes and the
    /// selected mask bit, including bit zero on an unsplit leaf.
    pub(crate) fn obstacles(
        &self,
        cell: Cell,
        cache: &PortalCheckCache,
    ) -> Result<Vec<(u32, u64, u64)>, Unsupported> {
        let level = self.active_level(cell.level, cache)?.ok_or(Unsupported)?;
        let point = NodePoint {
            x: cell.x,
            z: cell.z,
            level: cell.level,
        };
        let sample = self.sample(&level, point, false).ok_or(Unsupported)?;
        let mut obstacles = Vec::new();
        for mask in sample.masks {
            if mask.mask & sample.bit.unwrap_or(1) == 0 {
                continue;
            }
            // Only the place of an excepted unknown owner has no group.
            let Some((entry, info)) = self.group_info(&level, mask.level_index, cache, true)?
            else {
                continue;
            };
            if !open_class(info.class) {
                let owner = if entry.geometry_id == 0 {
                    info.owner
                } else {
                    self.register.owner(entry.geometry_id).ok_or(Unsupported)?
                };
                obstacles.push((info.selector as u32, owner, info.shape.lot));
            }
        }
        Ok(obstacles)
    }
}
