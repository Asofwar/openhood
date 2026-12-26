//! A finished sector supplies its product's material. Unfinished sectors
//! use the water, puddle and terrain layers at the given world position.

use std::{borrow::Cow, ffi::c_void};

use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::types;
use quick_xml::{events::Event, Reader as XmlReader};

use super::{finishes, query, resource, terrain_surface, Lot, Reader};
use crate::{
    rain_puddles::{part_centre, Part},
    route_plan::Unsupported,
    route_search::{geometry::LotGeometry, world_candidate::Probe, world_lot::LotView},
    saved_native_reader::lot_queries::with_world,
};

pub(crate) fn name(id: u64, position: [f32; 3]) -> *mut c_void {
    query("World_GetFloorSurfaceTypeImpl", id, |reader, package| {
        let Some(material) = resolve(reader, package, id, position)? else {
            return Ok(std::ptr::null_mut());
        };
        let units = material.encode_utf16().collect::<Vec<_>>();
        Ok(crate::resources::task_string(&units, 0u16)?.cast())
    })
}

pub(in crate::saved_native_reader) fn resolve(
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
    #[cfg(native_stubs)]
    if let Some(product) = view.layer(level).and_then(|layer| {
        crate::design::swap::floor_product(
            id,
            layer,
            part.tile,
            part.sector.trailing_zeros() as usize,
        )
    }) {
        let lot = Lot::read(package, id)?;
        return Ok(finishes::catalog(&lot, product)?.map(|entry| entry.material));
    }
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
    // The secondary query uses the containing lot, even if it overlaps
    // the named lot. It skips finish and paint after the product lookup.
    let [x, _, z] = position;
    let index = terrain_surface::resolve(
        reader,
        package,
        [x, z],
        level,
        terrain_surface::Layers::Ground,
    )?;
    Ok(Some(terrain_name(&terrain_types(package)?, index)?))
}

fn terrain_types(package: &Package) -> Result<Cow<'_, [u8]>> {
    let key = terrain_types_key();
    match resource(package, key)? {
        Some(bytes) => Ok(bytes),
        None => finishes::catalog_resource(key)?.context("missing terrain types"),
    }
}

/// Route costs of the ground materials, in the order of the table. It names
/// them in tenths, and one without a cost or beyond the table has 1.
pub(super) fn terrain_costs(package: &Package) -> Result<Vec<f32>> {
    costs(&terrain_types(package)?)
}

fn costs(bytes: &[u8]) -> Result<Vec<f32>> {
    let xml = crate::resources::decode_xml_text(bytes)?;
    let mut reader = XmlReader::from_str(&xml);
    let mut costs = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"TerrainType" => {
                let cost = match e.try_get_attribute("cost")? {
                    Some(cost) => std::str::from_utf8(&cost.value)?.trim().parse::<f32>()? * 0.1,
                    None => 1.,
                };
                costs.push(cost);
            }
            Event::Eof => return Ok(costs),
            _ => {}
        }
    }
}

/// The material that the contours of a level give to a part, or what they
/// would give when the record of the lot was saved without them.
pub(super) fn contour(reader: &mut Reader, package: &Package, id: u64, part: Part) -> Result<u32> {
    let drawn = with_world(reader, Some(package), |world| {
        let lot = world.lot(id).ok_or(Unsupported)?;
        let [width, depth, _] = lot.grid_dimensions()?;
        if lot.layer(part.level).is_none()
            || part.tile[0] as u32 >= width
            || part.tile[1] as u32 >= depth
        {
            return Ok(Some(0));
        }
        let portals = world.lot_portals(id, None).ok_or(Unsupported)?;
        let geometry = portals.lot.geometry.as_ref().ok_or(Unsupported)?;
        if !lot.special
            && !lot.houseboat
            && !geometry.placement.terrain_footprints_ready(part.level)
        {
            return Ok(None);
        }
        material(geometry, part).map(Some)
    })
    .ok()
    .context("unavailable terrain contours")?;
    match drawn {
        Some(material) => Ok(material),
        None => terrain_surface::field::material(reader, package, id, part),
    }
}

pub(super) fn material(geometry: &LotGeometry, part: Part) -> Result<u32, Unsupported> {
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
pub(super) mod tests;
