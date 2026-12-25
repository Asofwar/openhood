//! The ground of a lot whose record has no material contours yet.
//!
//! The game draws the contours of a level when somebody asks about it, and a
//! record saved before that lacks them. They hold every quarter tile whose
//! material differs from the commonest one, which the record of the lot
//! names. So a part answers with its own material, or on the ground with the
//! commonest one where the lot has no part.

use anyhow::{Context, Result};
use oh_dbpf::Package;

use super::{finish, has_puddle, painted, resolve, Layers, Reader, PUDDLE};
use crate::{
    rain_puddles::{part_centre, Part},
    route_plan::Unsupported,
    route_search::world_lot::LotPoint,
    saved_native_reader::lot_queries::with_world,
};

/// Materials the count knows.
const MATERIALS: usize = 41;

/// What the contours of the part's level would say at its centre.
pub(in crate::saved_native_reader::rooms) fn material(
    reader: &mut Reader,
    package: &Package,
    id: u64,
    part: Part,
) -> Result<u32> {
    if let Some(material) = own(reader, package, id, part)? {
        return Ok(material);
    }
    if part.level != 0 {
        return Ok(0);
    }
    if let Some(&ground) = reader.terrain_surfaces.grounds.get(&id) {
        return Ok(ground);
    }
    let ground = commonest(reader, package, id)?;
    reader.terrain_surfaces.grounds.insert(id, ground);
    Ok(ground)
}

/// The material of a part, `None` where the level has no floor or ground.
/// Beside the lot only the ground level goes on, for one tile.
fn own(reader: &mut Reader, package: &Package, id: u64, part: Part) -> Result<Option<u32>> {
    let [x, z] = part_centre(part.tile, part.sector);
    let ground = part.level == 0;
    let (inner, wet, centre) = with_world(reader, Some(package), |world| {
        let lot = world.lot(id).ok_or(Unsupported)?;
        let [width, depth, _] = lot.grid_dimensions()?;
        let [column, row] = part.tile;
        let inner = (0..width as i32).contains(&column) && (0..depth as i32).contains(&row);
        let present = if inner {
            lot.floor_in_sectors(part.tile, part.level, part.sector)?
        } else {
            ground
        };
        let wet = inner && present && lot.wet_floor(LotPoint { x, y: 0., z }, part.level)?;
        Ok((inner, wet, present.then(|| lot.world_xz([x, z]))))
    })
    .ok()
    .context("invalid lot part")?;
    let Some(centre) = centre else {
        return Ok(None);
    };
    let [left, bottom, right, top] = reader
        .routing
        .as_ref()
        .and_then(|routing| routing.extents)
        .context("unknown world bounds")?;
    if !((left..right).contains(&centre[0]) && (bottom..top).contains(&centre[1])) {
        return Ok(None);
    }
    if wet {
        return Ok(Some(37));
    }
    if inner {
        if has_puddle(reader, package, id, part)? {
            return Ok(Some(PUDDLE));
        }
        for layer in [finish, painted] {
            let material = layer(reader, package, id, part)?;
            if material != 0 {
                return Ok(Some(material));
            }
        }
    }
    if ground {
        return resolve(reader, package, centre, 0, Layers::World).map(Some);
    }
    Ok(Some(0))
}

/// The material that most parts of the ground have, with the parts of one
/// tile counted for the first of them. The lowest material wins a tie.
fn commonest(reader: &mut Reader, package: &Package, id: u64) -> Result<u32> {
    let [width, depth, _] = with_world(reader, Some(package), |world| {
        world.lot(id).ok_or(Unsupported)?.grid_dimensions()
    })
    .ok()
    .context("invalid lot size")?;
    let mut counts = [0u32; MATERIALS];
    for x in -1..=width as i32 {
        for z in -1..=depth as i32 {
            let mut first = None;
            for sector in [1, 2, 4, 8] {
                let part = Part {
                    level: 0,
                    tile: [x, z],
                    sector,
                };
                if let Some(material) = own(reader, package, id, part)? {
                    let first = *first.get_or_insert(material);
                    *counts
                        .get_mut(first as usize)
                        .context("unknown ground material")? += 1;
                }
            }
        }
    }
    let mut best = 0;
    for (material, &count) in counts.iter().enumerate() {
        if count > counts[best] {
            best = material;
        }
    }
    Ok(best as u32)
}

/// Compares the saved contours of every lot with the ones its ground would
/// get now. Returns the lots, the parts alike, and the others by materials.
#[cfg(test)]
pub(crate) fn compare() -> Result<(usize, usize, std::collections::BTreeMap<String, usize>)> {
    let package = crate::save_resource_scope::active_package()?.context("no world")?;
    let mut readers = super::READERS.lock().unwrap();
    let reader = readers.active.as_mut().context("no reader")?;
    let ids: Vec<_> = reader.lot_ids.iter().copied().collect();
    let (mut lots, mut outlined, mut alike) = (Vec::new(), 0, 0);
    let mut others = std::collections::BTreeMap::new();
    for id in ids {
        let saved = with_world(reader, Some(&package), |world| {
            let lot = world.lot(id).ok_or(Unsupported)?;
            let [width, depth, _] = lot.grid_dimensions()?;
            let portals = world.lot_portals(id, None).ok_or(Unsupported)?;
            let geometry = portals.lot.geometry.as_ref().ok_or(Unsupported)?;
            let mut parts = Vec::new();
            let [lowest, highest] = lot.level_range();
            for level in lowest..=highest {
                if !geometry.placement.terrain_footprints_ready(level) || lot.houseboat {
                    continue;
                }
                for tile in (0..width as i32).flat_map(|x| (0..depth as i32).map(move |z| [x, z])) {
                    for sector in [1, 2, 4, 8] {
                        let part = Part {
                            level,
                            tile,
                            sector,
                        };
                        parts.push((part, super::surface::material(geometry, part)?));
                    }
                }
            }
            Ok((parts, geometry.placement.ground_material()))
        });
        let Ok((parts, ground)) = saved else { continue };
        if parts.is_empty() {
            continue;
        }
        lots.push(id);
        // Only the contours of the ground level name the commonest material.
        let named = parts.iter().any(|(part, _)| part.level == 0);
        let now = commonest(reader, &package, id)?;
        outlined += parts.iter().filter(|(_, saved)| *saved != ground).count();
        if named && now != ground {
            *others
                .entry(format!("ground of a lot: saved {ground}, now {now}"))
                .or_default() += 1;
        }
        for (part, saved) in parts {
            let now = own(reader, &package, id, part)?;
            let now = now.unwrap_or(if part.level == 0 { ground } else { 0 });
            if now == saved {
                alike += 1;
            } else {
                let level = if part.level == 0 { "ground" } else { "floor" };
                *others
                    .entry(format!("{level}: saved {saved}, now {now}"))
                    .or_default() += 1;
            }
        }
    }
    eprintln!("{} lots, {outlined} parts within contours", lots.len());
    Ok((lots.len(), alike, others))
}
