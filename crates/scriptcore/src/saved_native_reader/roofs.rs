//! ScriptCore.World roof queries over the mounted lot. Visibility belongs to
//! the scene, while edits to the construction are visible to every reader
//! of the lot package, including room, route and shelter queries.

use super::{lot_queries, lot_state::modes, map_tag::lots::peaks, record_unimplemented, READERS};
use crate::{
    display_levels,
    roof_surface::RoofShape,
    roof_volumes::{self, saved_resource},
    route_plan::Unsupported,
    save_resource_scope,
};
use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};
use std::{collections::HashMap, sync::Arc};

pub(crate) mod edit;
pub(crate) mod points;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct State {
    hidden: bool,
    removed: bool,
    revision: u64,
}

/// The roof tool and undo/redo call this after publishing their complete
/// package replacement while the reader is still exclusively borrowed.
/// Display preferences survive edits; the available story range follows
/// the newly published construction, including a restored roof.
pub(crate) fn invalidate(reader: &mut super::Reader, id: u64, removed: bool) {
    reader.map_tag_lots.remove(&id);
    reader.query_revision = reader.query_revision.wrapping_add(1);
    let state = &mut reader.lot_state.entry(id).or_default().roofs;
    let package = save_resource_scope::active_package().ok().flatten();
    state.removed = package
        .as_ref()
        .and_then(|p| crate::save_handles::lot_has_roof_pieces(p, id).ok())
        .map_or(removed, |any| !any);
    state.revision = state.revision.wrapping_add(1);
    if state.revision == u64::MAX {
        state.revision = 1;
    }
    reader.routes.cache = Default::default();
    reader.terrain_surfaces = Default::default();
    super::lot_state::worth::invalidate(reader, id);
    if let Some(fresh) = package.and_then(|p| super::display_level::load(&p, id)) {
        display_levels::with_lot(
            id,
            || Some(fresh),
            |levels| {
                levels.min = fresh.min;
                levels.max = fresh.max;
                levels.roof_on_top = fresh.roof_on_top;
                levels.set(levels.current);
            },
        );
    }
}

fn key(id: u64, type_id: u32) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: id,
    }
}

fn mounted(id: u64) -> Option<Arc<Package>> {
    let package = save_resource_scope::active_package().ok()??;
    let readers = READERS.lock().ok()?;
    (id != 0 && readers.active.as_ref()?.lot_ids.contains(&id)).then_some(package)
}

fn read(package: &Package, id: u64) -> Result<Option<lot::Roof>> {
    saved_resource(package, key(id, types::LOT_ROOF))?
        .map(|bytes| lot::parse_roof(&bytes).map_err(Into::into))
        .transpose()
}

fn query<T>(
    id: u64,
    entry: &'static str,
    inspect: impl FnOnce(&Package, &lot::Roof) -> Result<T>,
) -> Option<T> {
    let package = mounted(id)?;
    let result = read(&package, id).and_then(|roof| {
        roof.as_ref()
            .map(|roof| inspect(&package, roof))
            .transpose()
    });
    result.unwrap_or_else(|_| {
        record_unimplemented(entry);
        None
    })
}

/// The saved product can request a truncated shape too small to build.
/// Use the resulting shape for tool availability as well as for geometry.
fn shapes(package: &Package, id: u64, roof: &lot::Roof) -> Result<Vec<RoofShape>> {
    if roof.pieces.is_empty() {
        return Ok(Vec::new());
    }
    let keys = saved_resource(package, key(id, types::LOT_KEYS))?.context("missing roof keys")?;
    let table = lot::parse_key_table(&keys)?;
    let mut kinds = HashMap::new();
    roof.pieces
        .iter()
        .map(|piece| {
            let kind = match kinds.entry(piece.shape_ref) {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    let style = table
                        .keys
                        .get(&piece.shape_ref)
                        .filter(|tgi| tgi.type_id == types::ROOF_STYLE)
                        .context("missing roof style key")?;
                    let (kind, _) =
                        roof_volumes::read_style(package, *style)?.context("missing roof style")?;
                    *slot.insert(kind)
                }
            };
            let mut shape = RoofShape {
                kind,
                start: piece.start,
                end: piece.end,
                rise: piece.height,
                square_ridge_x: roof.square_ridge_x,
            };
            shape.kind = peaks::constructed_kind(shape);
            Ok(shape)
        })
        .collect()
}

fn fixed(kind: u32) -> bool {
    matches!(kind, 4 | 8 | 16 | 17 | 27..=30)
}

fn pagoda(kind: u32) -> bool {
    (18..=29).contains(&kind)
}

fn any_kind(id: u64, entry: &'static str, predicate: impl Fn(u32) -> bool) -> bool {
    query(id, entry, |package, roof| {
        Ok(shapes(package, id, roof)?
            .iter()
            .any(|shape| predicate(shape.kind)))
    })
    .unwrap_or(false)
}

pub(crate) fn adjustable(id: u64) -> bool {
    any_kind(id, "World_HasAnyRoofWithAdjustableSlopeImpl", |k| !fixed(k))
}

pub(crate) fn has_fixed() -> bool {
    display_levels::active()
        .is_some_and(|id| any_kind(id, "World_HasRoofsWhoseSlopesCantBeChangedImpl", fixed))
}

pub(crate) fn has_pagoda() -> bool {
    display_levels::active().is_some_and(|id| any_kind(id, "World_HasPagodaRoofsImpl", pagoda))
}

pub(crate) fn has_any(id: u64) -> bool {
    query(id, "World_HasAnyRoofImpl", |_, roof| {
        Ok(!roof.pieces.is_empty())
    })
    .unwrap_or(false)
}

pub(crate) fn at_position([x, _, z]: [f32; 3]) -> bool {
    let Some(package) = save_resource_scope::active_package().ok().flatten() else {
        return false;
    };
    let target = {
        let Ok(readers) = READERS.lock() else {
            return false;
        };
        let Some(reader) = readers.active.as_ref() else {
            return false;
        };
        lot_queries::with_world(reader, Some(&package), |world| {
            let Some(lot) = world.lot_containing(x, z)? else {
                return Ok(None);
            };
            let point = lot.local([x, 0., z]);
            Ok(Some((
                lot.id,
                lot.dimensions(),
                [point.x, point.z],
                lot.level_range(),
            )))
        })
    };
    let covered = || {
        let Some((id, size, point, [low, high])) = target? else {
            return Ok(false);
        };
        let Some(roof) = read(&package, id).map_err(|_| Unsupported)? else {
            return Ok(false);
        };
        let pieces = shapes(&package, id, &roof).map_err(|_| Unsupported)?;
        Ok::<_, Unsupported>(pieces.into_iter().zip(&roof.pieces).any(|(shape, piece)| {
            (low.max(0)..=high).contains(&piece.floors[0])
                && roof_volumes::outline::contains(shape, size, point, true)
        }))
    };
    covered().unwrap_or_else(|_| {
        record_unimplemented("World_HasAnyRoofAtPosImpl");
        false
    })
}

/// Auto-roof eligibility is independent of the selected style. Disabling
/// building restrictions only relaxes the manual editing query.
pub(crate) fn allowed(id: u64, manual: bool) -> bool {
    let unrestricted = manual && !modes::is_restricted();
    READERS.lock().is_ok_and(|readers| {
        readers.active.as_ref().is_some_and(|reader| {
            id != 0
                && reader.lot_ids.contains(&id)
                && (unrestricted || !modes::has_building(reader, id))
        })
    })
}

/// The retail import resolves the manager but does not start a placement
/// operation. Selecting a style and removing an existing roof are separate calls.
pub(crate) fn auto_roof(id: u64) {
    if let Some(package) = mounted(id) {
        if read(&package, id).is_err() {
            record_unimplemented("World_LotDoAutoRoofImpl");
        }
    }
}

pub(crate) fn show(id: u64, show: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers
        .active
        .as_mut()
        .filter(|r| id != 0 && r.lot_ids.contains(&id))
    {
        reader.lot_state.entry(id).or_default().roofs.hidden = !show;
    }
}

pub(crate) fn visible(id: u64) -> bool {
    READERS.lock().is_ok_and(|readers| {
        readers.active.as_ref().is_some_and(|reader| {
            id != 0
                && reader.lot_ids.contains(&id)
                && !reader
                    .lot_state
                    .get(&id)
                    .is_some_and(|lot| lot.roofs.hidden)
        })
    })
}

/// A renderer may still hold the original lot mesh after roof removal.
/// Suppress that mesh independently of the user's visibility switch.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_lot_roof_draw_v1(id: u64) -> i8 {
    let draw = READERS.lock().ok().and_then(|readers| {
        let state = &readers.active.as_ref()?.lot_state.get(&id)?.roofs;
        Some(!state.hidden && !state.removed)
    });
    i8::from(draw.unwrap_or(true))
}

/// # Safety
/// The renderer supplies a populated descriptor and nonoverlapping slices
/// of its indicated lengths, including nonnull slice pointers for zero
/// lengths. All buffers remain valid for this call.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn oh_copy_roof_rises_v1(
    id: u64,
    previous: u64,
    buffers: *const crate::lot_focus::RoofBuffersV1,
) -> u64 {
    let read_rises = || -> Result<u64> {
        let (revision, removed, package) = {
            let readers = READERS.lock().map_err(|_| anyhow::anyhow!("reader lock"))?;
            let Some(state) = readers.active.as_ref().and_then(|r| r.lot_state.get(&id)) else {
                return Ok(0);
            };
            let revision = state.roofs.revision;
            if revision == 0 || revision == previous {
                return Ok(revision);
            }
            (
                revision,
                state.roofs.removed,
                save_resource_scope::active_package()?.context("missing lot")?,
            )
        };
        // SAFETY: this descriptor and all its buffers are borrowed for the call.
        let target = unsafe { buffers.as_ref() }.context("missing roof descriptor")?;
        anyhow::ensure!(
            !target.ids.is_null()
                && !target.rises.is_null()
                && !target.curve.is_null()
                && !target.floor_tiles.is_null()
                && !target.erased.is_null(),
            "missing roof buffers"
        );
        let roof = read(&package, id)?.context("missing roof")?;
        let edits: HashMap<_, _> = roof.pieces.iter().map(|p| (p.id, p.height)).collect();
        // SAFETY: the renderer provides matching, nonoverlapping slices.
        let ids = unsafe { std::slice::from_raw_parts(target.ids, target.count) };
        let rises = unsafe { std::slice::from_raw_parts_mut(target.rises, target.count) };
        let tiles = unsafe { std::slice::from_raw_parts(target.floor_tiles, target.floor_count) };
        let erased = unsafe { std::slice::from_raw_parts_mut(target.erased, target.floor_count) };
        erased.fill(0);
        if removed && !tiles.is_empty() {
            let patterns = saved_resource(&package, lot::floors::floor_pattern_key(id))?
                .context("missing flat roof grid")?;
            let grid = lot::floors::PatternLayer::parse(&patterns)?;
            for (&[layer, x, z], bits) in tiles.iter().zip(erased) {
                let row = grid.tile([x, z], layer).context("invalid flat roof cell")?;
                for (sector, pattern) in row.into_iter().enumerate() {
                    if pattern == 0 {
                        *bits |= 1 << sector;
                    }
                }
            }
        }
        // SAFETY: this pointer is a separate writable ordinal.
        unsafe { target.curve.write(roof.pagoda_curve) };
        for (piece, rise) in ids.iter().zip(rises) {
            *rise = edits.get(piece).copied().unwrap_or(-1.);
        }
        Ok(revision)
    };
    read_rises().unwrap_or(u64::MAX)
}

/// Highest surface in lot-local coordinates. An empty lot contributes no
/// roof peak to the building-height query.
pub(crate) fn highest_point(id: u64) -> Option<f32> {
    let package = save_resource_scope::active_package().ok()??;
    let description = saved_resource(&package, key(id, types::LDES)).ok()??;
    let desc = lot::parse_description(&description).ok()?;
    let heights = saved_resource(&package, lot::floors::height_grid_key(id)).ok()??;
    let grid = lot::floors::HeightGrid::parse(&heights).ok()?;
    super::map_tag::lots::roof_peak(&package, id, &desc, &grid).ok()?
}
