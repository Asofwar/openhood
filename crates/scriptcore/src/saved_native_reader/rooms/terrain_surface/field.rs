//! The ground of a lot whose record has no material contours yet.
//!
//! The game draws the contours of a level when somebody asks about it, and a
//! record saved before that lacks them. They hold every quarter tile whose
//! material differs from the commonest one, which the record of the lot
//! names. So a part answers with its own material, or on the ground with the
//! commonest one where the lot has no part.

use anyhow::{Context, Result};
use oh_dbpf::Package;

use super::{finish, has_puddle, outline::Field, painted, resolve, Layers, Reader, PUDDLE};
use crate::{
    rain_puddles::{part_centre, Part},
    route_plan::Unsupported,
    route_search::world_lot::LotPoint,
    saved_native_reader::{lot_queries::with_world, rooms::surface::terrain_costs},
    saved_world_routing::{GroundPatch, LotGround},
};

/// Materials the count knows.
const MATERIALS: u8 = 41;

/// What the contours of the part's level would say at its centre.
pub(in crate::saved_native_reader::rooms) fn material(
    reader: &Reader,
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
    let known = reader.terrain_surfaces.borrow().grounds.get(&id).copied();
    if let Some(ground) = known {
        return Ok(ground);
    }
    let ground = commonest(reader, package, id)?;
    let mut surfaces = reader.terrain_surfaces.borrow_mut();
    surfaces.grounds.insert(id, ground);
    Ok(ground)
}

/// The material of a part, `None` where the level has no floor or ground.
/// Beside the lot only the ground level goes on, for one tile.
fn own(reader: &Reader, package: &Package, id: u64, part: Part) -> Result<Option<u32>> {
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

/// The quarters of the ground, with the row around the lot.
fn field(reader: &Reader, package: &Package, id: u64) -> Result<Field> {
    let [width, depth, _] = with_world(reader, Some(package), |world| {
        world.lot(id).ok_or(Unsupported)?.grid_dimensions()
    })
    .ok()
    .context("invalid lot size")?;
    Field::read([width as i32, depth as i32], |tile, sector| {
        let part = Part {
            level: 0,
            tile,
            sector,
        };
        let material = own(reader, package, id, part)?;
        material
            .map(|material| {
                let known = u8::try_from(material).ok().filter(|&m| m < MATERIALS);
                known.context("unknown ground material")
            })
            .transpose()
    })
}

fn commonest(reader: &Reader, package: &Package, id: u64) -> Result<u32> {
    Ok(field(reader, package, id)?.commonest().into())
}

/// The ground of a lot by material, as a record saved without it lacks it.
pub(in crate::saved_native_reader) fn draw(
    reader: &Reader,
    package: &Package,
    id: u64,
) -> Result<LotGround> {
    let costs = terrain_costs(package)?;
    let cost = |material: u8| costs.get(usize::from(material)).copied().unwrap_or(1.);
    let field = field(reader, package, id)?;
    let ground = field.commonest();
    let patches = field.outlines(ground).into_iter();
    Ok(LotGround {
        cost: cost(ground),
        patches: patches
            .map(|(material, contour)| GroundPatch {
                material,
                cost: cost(material),
                contour,
            })
            .collect(),
    })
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

/// Compares the saved outlines with the ones the ground gives. Returns the
/// lots, those alike, and a word on every other.
#[cfg(test)]
pub(crate) fn compare_outlines() -> Result<(usize, usize, Vec<String>)> {
    let package = crate::save_resource_scope::active_package()?.context("no world")?;
    let mut readers = super::READERS.lock().unwrap();
    let reader = readers.active.as_mut().context("no reader")?;
    let ids: Vec<_> = reader.lot_ids.iter().copied().collect();
    let (mut lots, mut alike, mut others) = (0, 0, Vec::new());
    for id in ids {
        let saved = with_world(reader, Some(&package), |world| {
            let lot = world.lot(id).ok_or(Unsupported)?;
            let portals = world.lot_portals(id, None).ok_or(Unsupported)?;
            let geometry = portals.lot.geometry.as_ref().ok_or(Unsupported)?;
            if !geometry.placement.terrain_footprints_ready(0) || lot.houseboat {
                return Err(Unsupported);
            }
            let level = geometry.levels().find(|level| level.floor == 0);
            let level = level.ok_or(Unsupported)?;
            let mut outlines = Vec::new();
            for entry in &level.entries {
                let record = geometry.register.record(entry.geometry_id);
                let shape = geometry.register.shape(entry.geometry_id);
                if let Some(shape) = shape.filter(|shape| shape.selector() == 22) {
                    outlines.push((shape.clone(), *record.ok_or(Unsupported)?, entry.metadata));
                } else if shape.is_some_and(|shape| shape.owner == id) {
                    eprintln!(
                        "GROUND lot={id:016X} material={} {:?} {:X} {:?}",
                        geometry.placement.ground_material(),
                        record,
                        entry.metadata,
                        shape
                    );
                }
            }
            Ok(outlines)
        });
        let Ok(mut saved) = saved else { continue };
        lots += 1;
        saved.sort_by_key(|(shape, ..)| shape.owner >> 16 & 0xffff_ffff);
        let field = field(reader, &package, id)?;
        let ground = field.commonest();
        let now = field.outlines(ground);
        if let Some((shape, record, metadata)) = saved.first() {
            eprintln!("FIRST lot={id:016X} {record:?} {metadata:X} {shape:X?}");
        }
        let near = |a: &[[f32; 2]], b: &[[f32; 2]]| {
            a.len() == b.len()
                && a.iter()
                    .flatten()
                    .zip(b.iter().flatten())
                    .all(|(a, b)| (a - b).abs() < 0.001)
        };
        let same = saved
            .iter()
            .zip(&now)
            .take_while(|((shape, ..), (material, contour))| {
                shape.options == *material && near(&shape.groups[0].contours[0], contour)
            })
            .count();
        if same == saved.len() && same == now.len() {
            alike += 1;
        } else {
            let saved = saved
                .get(same)
                .map(|(s, ..)| (s.owner, s.options, &s.groups));
            others.push(format!(
                "{id:016X}: {same} alike, then {saved:?} and {:?}",
                now.get(same)
            ));
        }
    }
    Ok((lots, alike, others))
}
