//! Material index at a world position. Only the immutable inputs live in
//! the reader cache. Water, puddles and terrain contours remain live queries.

use std::collections::{hash_map::Entry, HashMap};

use anyhow::{anyhow, Context, Result};
use oh_dbpf::Package;

use super::{features, finishes::Palette, surface, Lot, Reader, READERS};
use crate::{
    rain_puddles::Part,
    route_search::{height::terrain::surface::brush_surface, radial::RadialWorld},
    saved_native_reader::{lot_queries::with_world, record_unimplemented},
};

mod paint;
#[cfg(test)]
mod tests;

pub(super) const PUDDLE: u32 = 38;

#[derive(Default)]
pub(in crate::saved_native_reader) struct Cache {
    palettes: HashMap<u64, Palette>,
    paint: HashMap<u64, paint::Paint>,
}

#[derive(PartialEq)]
pub(super) enum Layers {
    Ground,
    All,
}

pub(crate) fn index(x: f32, z: f32, level: i32) -> i32 {
    let read = || -> Result<u32> {
        let package = crate::save_resource_scope::active_package()?;
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("saved reader lock poisoned"))?;
        let Some(reader) = readers.active.as_mut() else {
            return Ok(0);
        };
        let package = package.as_deref().context("missing mounted world")?;
        resolve(reader, package, [x, z], level, Layers::All)
    };
    read().unwrap_or_else(|_| {
        record_unimplemented("World_GetTerrainSurfaceTypeImpl");
        0
    }) as i32
}

enum Hit {
    Material(u32),
    Lot(u64, Part),
}

pub(super) fn resolve(
    reader: &mut Reader,
    package: &Package,
    [x, z]: [f32; 2],
    level: i32,
    layers: Layers,
) -> Result<u32> {
    let routing = reader.routing.as_ref().context("missing terrain")?;
    let hit = with_world(reader, Some(package), |world| {
        if let Some(lot) = world.lot_containing(x, z)? {
            let local = lot.local([x, 0., z]);
            if lot.wet_floor(local, level)? {
                return Ok(Hit::Material(37));
            }
            // The water test uses the full level. The tile API keeps one signed byte.
            let part = Part::at([local.x, local.z], i32::from(level as i8));
            return Ok(Hit::Lot(lot.id, part));
        }
        if let Some(roads) = &routing.roads {
            if roads.on_road([x, z]) {
                return Ok(Hit::Material(31));
            }
            if roads.on_sidewalk([x, z], false) {
                return Ok(Hit::Material(32));
            }
            if roads.on_sidewalk([x, z], true) {
                return Ok(Hit::Material(10));
            }
        }
        // Compare the vertical collision hit, without lots or bridge decks.
        let ground = world.ground_sample([x, z], 0, false, false, false)?;
        Ok(Hit::Material(if world.water_height() >= ground {
            35
        } else {
            0
        }))
    })
    .ok()
    .context("invalid surface geometry")?;
    let index = match hit {
        Hit::Material(index) => index,
        Hit::Lot(id, part) => lot_surface(reader, package, id, part, layers)?,
    };
    if index == 0 && level == 0 {
        return reader
            .routing
            .as_ref()
            .context("missing terrain")?
            .terrain
            .surface_at([x, z])
            .ok()
            .context("invalid world material grid");
    }
    Ok(index)
}

fn lot_surface(
    reader: &mut Reader,
    package: &Package,
    id: u64,
    part: Part,
    layers: Layers,
) -> Result<u32> {
    let [x, z] = part.tile;
    if features::mounted(reader, package, id)?.has([x, z, part.level], 1, u16::MAX) {
        return Ok(PUDDLE);
    }
    if layers == Layers::All {
        let finish = with_world(reader, Some(package), |world| {
            let lot = world.lot(id).ok_or(crate::route_plan::Unsupported)?;
            if lot.layer(part.level).is_none() {
                return Ok(0);
            }
            lot.floor_finish(part.tile, part.level, part.sector.trailing_zeros() as usize)
        })
        .ok()
        .context("invalid floor finish grid")?;
        let cache = &mut reader.terrain_surfaces;
        if finish != 0 {
            let material = cache
                .palettes
                .entry(id)
                .or_default()
                .mounted_surface(package, id, finish)?;
            if material != 0 {
                return Ok(material);
            }
        }
        let paint = match cache.paint.entry(id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(paint::Paint::read(&Lot::read(package, id)?)?),
        };
        if let Some(texture) = paint.texture(part)? {
            let material = brush_surface(texture)?;
            if material != 0 {
                return Ok(material);
            }
        }
    }
    surface::contour(reader, package, id, part)
}
