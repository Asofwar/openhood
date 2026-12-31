//! A structural vacancy check and an explicit demolition use different object filters.

mod grids;
mod ground;
mod objects;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, floors},
    objd, types,
};

use super::{
    build::{graph, key},
    finishes::{catalog_resource, Palette},
    query, resource, Lot, Reader,
};
use crate::{
    save_handles::WALL_QUERY_GRAPH_GROUP,
    saved_native_reader::{lot_roster, lot_state, motion, record_unimplemented_in},
};

pub(crate) use objects::clear_objects;

fn pond(package: &Package, id: u64, level: i32) -> Result<bool> {
    let Some(data) = resource(package, floors::terrain_grid_key(id))? else {
        return Ok(false);
    };
    let water = floors::TerrainGrid::parse(&data)?;
    let heights = resource(package, floors::height_grid_key(id))?.context("pond heights")?;
    let floor = floors::HeightGrid::parse(&heights)?;
    let [width, depth, layers] = floor.dimensions();
    let ground = level.unsigned_abs();
    ensure!(
        level <= 0 && ground < layers && water.dimensions() == [width, depth],
        "pond level"
    );
    for x in 0..width {
        for z in 0..depth {
            if water.vertex([x, z]).context("water vertex")?
                > floor.vertex([x, z], ground).context("ground vertex")?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn covered(lot: &Lot<'_>, default_floor: Option<Tgi>) -> Result<bool> {
    let Some(data) = resource(lot.package, floors::floor_pattern_key(lot.id))? else {
        return Ok(false);
    };
    floors::FloorPatterns::parse(&data)?;
    let mut visited = BTreeSet::from([0]);
    let mut palette = Palette::default();
    for pair in data[16..].chunks_exact(2) {
        let id = u16::from_le_bytes([pair[0], pair[1]]);
        if visited.insert(id)
            && palette
                .floor_product(lot, id)?
                .is_some_and(|product| product.type_id != 0 && Some(product) != default_floor)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn structures(lot: &Lot<'_>, boat: bool) -> Result<bool> {
    let (package, id) = (lot.package, lot.id);
    if graph(package, id, WALL_QUERY_GRAPH_GROUP)?.is_some_and(|walls| !walls.edges.is_empty()) {
        return Ok(true);
    }
    if let Some(bytes) = resource(package, key(id, lot::MODULAR_STAIRS_TYPE, 0))? {
        if !lot::parse_modular_stairs(&bytes)?.is_empty() {
            return Ok(true);
        }
    }
    if let Some(bytes) = resource(package, key(id, types::LOT_ROOF, 0))? {
        if !lot::parse_roof(&bytes)?.pieces.is_empty() {
            return Ok(true);
        }
    }
    let deck = if boat {
        lot_state::deck::default_floor()
    } else {
        None
    };
    Ok(pond(package, id, lot.levels[0])? || covered(lot, deck)?)
}

fn visible(package: &Package, product: Tgi) -> Result<Option<bool>> {
    let bytes = match resource(package, product)? {
        Some(data) => Some(data),
        None => catalog_resource(product)?,
    };
    bytes
        .as_deref()
        .map(|bytes| Ok(objd::catalog_entry(bytes)?.show_in_catalog))
        .transpose()
}

fn model_limit(class: u32) -> Option<usize> {
    match class {
        0 => Some(2),
        1 => Some(0),
        _ => None,
    }
}

fn vacant(reader: &Reader, lot: &Lot<'_>, boat: bool, removal_class: Option<u32>) -> Result<bool> {
    if structures(lot, boat)? {
        return Ok(false);
    }
    let removing = removal_class.is_some();
    let mut remaining = match removal_class {
        Some(class) => match model_limit(class) {
            Some(limit) => limit,
            None => return Ok(true),
        },
        None => 0,
    };
    let mut products = BTreeMap::new();
    for guid in lot_roster::contents(reader, lot.id) {
        let Some(object) = reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
        else {
            continue;
        };
        let Some(key) = object.catalog.filter(|key| key.type_id == types::OBJD) else {
            continue;
        };
        if removing {
            if !object.spatial.model {
                continue;
            }
        } else if !reader.disabled_scripts.contains(&guid)
            && (object.managed_record.is_some()
                || reader
                    .dynamic
                    .get(&guid)
                    .is_some_and(|d| d.script.is_some()))
        {
            continue;
        }
        let show = match products.entry(key) {
            std::collections::btree_map::Entry::Occupied(e) => *e.get(),
            std::collections::btree_map::Entry::Vacant(e) => *e.insert(visible(lot.package, key)?),
        };
        if removing && show.is_some() {
            if remaining == 0 {
                return Ok(false);
            }
            remaining -= 1;
        } else if show == Some(true) {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn empty(id: u64) -> bool {
    query("World_LotIsEmptyImpl", id, |reader, package| {
        let desc = resource(package, key(id, types::LDES, 0))?.context("lot description")?;
        vacant(
            reader,
            &Lot::read(package, id)?,
            lot::parse_description(&desc)?.houseboat,
            None,
        )
    })
}

pub(crate) fn bulldoze(id: u64, allow_destruction: bool, finish: bool) {
    const ENTRY: &str = "World_BulldozeLotImpl";
    let Some((class, subtype, boat)) =
        lot_state::kind(id, ENTRY, |kind| (kind.class, kind.subtype, kind.houseboat)).flatten()
    else {
        return;
    };
    let prepare = |reader: &Reader, package: &Package| -> Result<_> {
        let bytes = resource(package, key(id, types::LDES, 0))?.context("lot description")?;
        let desc = lot::parse_description(&bytes)?;
        let diving = (class, subtype) == (1, 0x50);
        let reset = grids::Reset::prepare(reader, package, id, &bytes, &desc, diving)?;
        Ok((reset, objects::Removal::prepare(reader, id)?))
    };
    // The scripts hear of the objects before they go, and only when the
    // demolition can happen.
    let Some(planned) = query(ENTRY, id, |reader, package| {
        if allow_destruction && vacant(reader, &Lot::read(package, id)?, boat, Some(class))? {
            return Ok(Some(None));
        }
        Ok(Some(Some(prepare(reader, package)?.1)))
    }) else {
        return;
    };
    let destroy = planned.map_or(Some(true), |objects| {
        let announced = objects.announce();
        let mut proxies = Vec::new();
        let cleared = query(ENTRY, id, |reader, package| {
            let (reset, objects) = prepare(reader, package)?;
            crate::save_resource_scope::install_lot(package, reset.package, &reset.changed, || {
                Some(())
            })
            .context("concurrent lot edit")?;
            reader.terrain_edits.insert(id, reset.surface);
            reader.refreshed_lots.remove(&id);
            reader.rug_order.emptied(id);
            objects
                .announced(&announced)
                .apply(reader, id, reset.routing, &mut proxies)?;
            // What stays stands in no room of the old building any more.
            if let Err(error) = motion::refresh_rooms(reader, id) {
                eprintln!("Cannot place the objects of a bulldozed lot: {error:#}");
                record_unimplemented_in(reader, "OnObjectLotUpdate");
            }
            Ok(Some(false))
        });
        if cleared.is_some() {
            // Before the scripts run again: they may show another level.
            let ground = crate::display_levels::DisplayLevels::loaded(0, [0, 0], false);
            crate::display_levels::with_lot(id, || Some(ground), |state| *state = ground);
        }
        objects::notify(&proxies, &announced);
        cleared
    });
    match destroy {
        Some(true) => {
            if (!boat && clear_objects(id).is_err()) || !lot_state::lifecycle::remove(id, boat) {
                super::record_unimplemented(ENTRY);
            }
        }
        Some(false) if finish => {
            crate::script_events::lot_event(15, id, 0);
            lot_state::modes::refresh_entrance();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::world_lot::tests::lot_package;

    #[test]
    fn removal_tolerates_residential_service_models_only() {
        assert_eq!(model_limit(0), Some(2));
        assert_eq!(model_limit(1), Some(0));
        assert_eq!(model_limit(2), None);
    }

    #[test]
    fn resetting_a_lot_drops_upper_floors_and_ponds_but_retains_the_frame() -> Result<()> {
        let id = 0x77;
        let package = lot_package(12., [2, 4]);
        let bytes = resource(&package, key(id, types::LDES, 0))?.unwrap();
        let desc = lot::parse_description(&bytes)?;
        let heights = resource(&package, floors::height_grid_key(id))?.unwrap();
        let ground = ground::Ground::restore(&heights, desc.dimensions, desc.level_range, None)?;
        let mut data = grids::flat_layers(id, desc.dimensions);
        data.insert(key(id, types::LDES, 0), ground.description(&bytes, &desc)?);
        data.insert(floors::height_grid_key(id), ground.heights);
        data.insert(floors::terrain_grid_key(id), ground.water);
        let next = package.with_overlay(data.into_iter().map(|(k, v)| (k, Some(v))))?;
        let reset = Lot::read(&next, id)?;
        assert_eq!(reset.levels, [0, 0]);
        assert_eq!(reset.dimensions, desc.dimensions);
        assert_eq!(Lot::read(&package, id)?.levels, [0, 1]);
        assert!(!structures(&reset, false)?);
        let mut water = resource(&next, floors::terrain_grid_key(id))?
            .unwrap()
            .into_owned();
        water[12..16].copy_from_slice(&1f32.to_le_bytes());
        let pond = next.with_overlay([(floors::terrain_grid_key(id), Some(water))])?;
        assert!(structures(&Lot::read(&pond, id)?, false)?);
        Ok(())
    }
}
