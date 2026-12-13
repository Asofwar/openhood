//! A finished sector supplies its product's material. Unfinished sectors
//! use the water, puddle and terrain layers at the given world position.

use std::ffi::c_void;

use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::types;
use quick_xml::{events::Event, Reader as XmlReader};

use super::{features, finishes, query, resource, Lot, Reader};
use crate::{
    rain_puddles::{part_centre, Part},
    route_plan::Unsupported,
    route_search::{geometry::LotGeometry, world_candidate::Probe, world_lot::LotView},
    saved_native_reader::lot_queries::with_world,
};

const WATER: u32 = 37;
const PUDDLE: u32 = 38;

pub(crate) fn name(id: u64, position: [f32; 3]) -> *mut c_void {
    query("World_GetFloorSurfaceTypeImpl", id, |reader, package| {
        let Some(material) = resolve(reader, package, id, position)? else {
            return Ok(std::ptr::null_mut());
        };
        let units = material.encode_utf16().collect::<Vec<_>>();
        Ok(crate::resources::task_string(&units, 0u16)?.cast())
    })
}

fn resolve(
    reader: &mut Reader,
    package: &Package,
    id: u64,
    position: [f32; 3],
) -> Result<Option<String>> {
    let view = LotView::read(package, id).context("missing floor lot")?;
    let local = view.local(position);
    if !view.contains(local) {
        return Ok(None);
    }
    let level = view
        .nearest_level(local, false)
        .ok()
        .context("missing floor height")?;
    let part = Part::at([local.x, local.z], level);
    let finish = view
        .floor_finish(part.tile, level, part.sector.trailing_zeros() as usize)
        .ok()
        .context("invalid floor pattern grid")?;
    if finish != 0 {
        let lot = Lot::read(package, id)?;
        if let Some(product) = finishes::Palette::default().floor_product(&lot, finish)? {
            return Ok(finishes::catalog(&lot, product)?.map(|entry| entry.material));
        }
    }
    let index = surface_index(reader, package, position, level)?;
    let key = terrain_types_key();
    let table = match resource(package, key)? {
        Some(bytes) => bytes,
        None => finishes::catalog_resource(key)?.context("missing terrain types")?,
    };
    Ok(Some(terrain_name(&table, index)?))
}

fn surface_index(
    reader: &mut Reader,
    package: &Package,
    position: [f32; 3],
    level: i32,
) -> Result<u32> {
    // The secondary query uses the containing lot, even when the caller
    // specified a different lot in an overlap.
    let [x, _, z] = position;
    let (id, part, wet) = with_world(reader, Some(package), |world| {
        let lot = world.lot_containing(x, z)?.ok_or(Unsupported)?;
        let local = lot.local(position);
        Ok((
            lot.id,
            Part::at([local.x, local.z], level),
            lot.wet_floor(local, level)?,
        ))
    })
    .ok()
    .context("missing floor water data")?;
    if wet {
        return Ok(WATER);
    }
    let [tx, tz] = part.tile;
    if features::mounted(reader, package, id)?.has([tx, tz, level], 1, u16::MAX) {
        return Ok(PUDDLE);
    }
    let index = with_world(reader, Some(package), |world| {
        let lot = world.lot(id).ok_or(Unsupported)?;
        let portals = world.lot_portals(id, None).ok_or(Unsupported)?;
        let geometry = portals.lot.geometry.as_ref().ok_or(Unsupported)?;
        if !lot.special && !lot.houseboat && !geometry.placement.terrain_footprints_ready(level) {
            return Err(Unsupported);
        }
        material(geometry, part)
    })
    .ok()
    .context("unavailable terrain contours")?;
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

fn material(geometry: &LotGeometry, part: Part) -> Result<u32, Unsupported> {
    let centre = part_centre(part.tile, part.sector);
    let probe = Probe::circle(centre, 0.01);
    for id in geometry.footprints_in(part.level, probe, false, &Default::default())? {
        if let Some(shape) = geometry.register.shape(id).filter(|s| s.selector() == 22) {
            if geometry.register.record(id).ok_or(Unsupported)?.kind != 9 {
                return Err(Unsupported);
            }
            return Ok(u32::from(shape.options));
        }
    }
    Ok(if part.level == 0 {
        geometry.placement.ground_material()
    } else {
        0
    })
}

fn terrain_types_key() -> Tgi {
    Tgi {
        type_id: types::XML,
        group: 0,
        instance: crate::clip_ids::name_hash(b"TerrainTypes"),
    }
}

fn terrain_name(bytes: &[u8], index: u32) -> Result<String> {
    let xml = crate::resources::decode_xml_text(bytes)?;
    let mut reader = XmlReader::from_str(&xml);
    let mut current = 0u32;
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"TerrainType" => {
                if current == index {
                    let attr = e
                        .try_get_attribute("name")?
                        .context("missing terrain name")?;
                    return Ok(attr
                        .decoded_and_normalized_value(
                            quick_xml::XmlVersion::Implicit1_0,
                            reader.decoder(),
                        )?
                        .into_owned());
                }
                current += 1;
            }
            Event::Eof if current == 0 => anyhow::bail!("empty terrain type table"),
            Event::Eof => return Ok("Unknown".into()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
