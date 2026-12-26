//! Queries on a mounted lot's portal tables and room grids.

pub(crate) mod arrays;
pub(crate) mod build;
pub(crate) mod changes;
pub(crate) mod demolition;
#[cfg(native_stubs)]
pub(crate) mod design;
#[cfg(native_stubs)]
mod door_sight;
pub(crate) mod entrance;
pub(crate) mod features;
mod finishes;
mod information;
#[cfg(test)]
pub(crate) mod lanes;
pub(crate) mod owners;
#[cfg(test)]
pub(crate) mod slot_speed;
pub(crate) mod surface;
pub(crate) mod terrain_surface;
#[cfg(test)]
mod tests;

use std::{borrow::Cow, collections::BTreeMap, ffi::c_void};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, floors, room_grid::RoomGrid},
    types,
};

use super::{ground_height, record_unimplemented, Reader, READERS};
use crate::{
    route_search::{
        height::foundation::sector_mask,
        world::{RouteFilter, SavedSearchWorld},
        world_candidate::WorldSources,
        world_lot::LotView,
        world_portal_sync::CurrentLot,
        world_portals::LotPortalWorld,
        SearchWorld,
    },
    save_handles::room_grid,
    simulator_table::ObjectTable,
};

/// Missing lots have no rooms. A malformed resource on an existing lot
/// must still be reported to the activation barrier.
fn query<T: Default>(
    name: &'static str,
    lot: u64,
    f: impl FnOnce(&mut Reader, &std::sync::Arc<Package>) -> Result<T>,
) -> T {
    let run = || -> Result<T> {
        let package = crate::save_resource_scope::active_package()?;
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("saved reader lock poisoned"))?;
        let Some(reader) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&lot)) else {
            return Ok(T::default());
        };
        f(reader, package.as_ref().context("missing lot resources")?)
    };
    run().unwrap_or_else(|error| {
        if super::sacs::query_trace() {
            eprintln!("LOT_FAIL entry={name} lot={lot:016X} error=\"{error:#}\"");
        }
        record_unimplemented(name);
        T::default()
    })
}

/// Unlike the position-only query, this uses the named lot even when
/// another lot contains the position. Missing cells return -1.
pub(crate) fn at_position(id: u64, position: [f32; 3], definition: i32) -> i16 {
    if id == 0 {
        return -1;
    }
    query("World_GetRoomIdAtPosOnLotImpl", id, |reader, package| {
        let lot = LotView::read(package, id).context("missing room lot")?;
        let dimensions = lot.grid_dimensions().ok().context("invalid lot size")?;
        let Ok(bytes) = room_grid(package, id, definition, dimensions) else {
            // Only a lot without the grid has no rooms.
            resource(package, lot::rooms::definition_key(id, definition))?;
            return Ok(None);
        };
        let grid = lot::rooms::parse(&bytes)?;
        let [width, depth, _] = grid.dimensions();
        ensure!(dimensions == grid.dimensions(), "incompatible room grid");

        let point = lot.local(position);
        let xz = [point.x, point.z];
        let tile = xz.map(|v| i32::from(v.floor() as i32 as i8));
        if tile[0] as u32 >= width || tile[1] as u32 >= depth {
            return Ok(None);
        }
        // Tile coordinates wrap to signed bytes, but the height lookup
        // still uses the original point outside the lot.
        let level = super::lot_queries::nearest_level(reader, package, &lot, position)
            .ok()
            .context("cannot determine room level")?;
        let mask = sector_mask(xz.map(|v| v - v.floor()));
        Ok(lot
            .layer(i32::from(level as i8))
            .and_then(|layer| grid.room_in_sector(tile, layer, mask.trailing_zeros() as usize)))
    })
    .unwrap_or(-1)
}

fn portals<T: Default>(
    reader: &Reader,
    package: &Package,
    lot: u64,
    f: impl FnOnce(&LotPortalWorld<'_>) -> Result<T>,
) -> Result<T> {
    let Some(routing) = reader.routing.as_ref() else {
        return Ok(T::default());
    };
    if !routing.lots.iter().any(|p| p.id() == lot) {
        return Ok(T::default());
    }
    let ground = |x, z| ground_height(reader, package, x, z);
    let world = SavedSearchWorld::from_routing(
        reader,
        package,
        &reader.routes.cache,
        &ground,
        WorldSources::default(),
        RouteFilter::default(),
        None,
    )
    .context("missing lot routing")?;
    ensure!(world.world_failure().is_ok(), "invalid portal updates");
    let map = world
        .lot_portals(lot, None)
        .context("missing portal table")?;
    f(&map)
}

/// Like [`portals`], but leaves the tables of the other lots alone.
fn lot_slots<T: Default>(
    reader: &Reader,
    package: &Package,
    lot: u64,
    f: impl FnOnce(&SavedSearchWorld<'_>, &CurrentLot<'_>) -> Result<T>,
) -> Result<T> {
    let Some(routing) = reader.routing.as_ref() else {
        return Ok(T::default());
    };
    if !routing.lots.iter().any(|p| p.id() == lot) {
        return Ok(T::default());
    }
    let ground = |x, z| ground_height(reader, package, x, z);
    let cache = &reader.routes.cache;
    let world = SavedSearchWorld::for_slot_queries(reader, package, cache, &ground, lot)
        .context("missing lot routing")?;
    let current = world.current_lot(lot);
    let current = current.map_err(|_| anyhow!("invalid portal updates"))?;
    ensure!(world.world_failure().is_ok(), "invalid portal updates");
    f(&world, &current)
}

/// Resolve a slot against the current portal table of its owner's lot.
/// An unplaced owner, like a world without lot routing, keeps the world point.
pub(crate) fn portal_slot(
    object: u64,
    point: [f32; 4],
    age_gender_species: u32,
    is_exit: bool,
) -> Result<[f32; 4]> {
    if age_gender_species == 0 {
        return Ok(point);
    }
    let package = crate::save_resource_scope::active_package()?;
    let readers = READERS
        .lock()
        .map_err(|_| anyhow!("saved reader lock poisoned"))?;
    let Some(reader) = readers.active.as_ref() else {
        return Ok(point);
    };
    let Some(location) = reader.locations.get(&object) else {
        return Ok(point);
    };
    if reader.routing.is_none() || !reader.lot_ids.contains(&location.lot) {
        return Ok(point);
    }
    let package = package.as_deref().context("missing slot lot resources")?;
    let snapped = lot_slots(reader, package, location.lot, |world, current| {
        world
            .current_portal_slot(current, point, object, age_gender_species, is_exit)
            .map(Some)
            .map_err(|_| anyhow!("cannot resolve portal slot"))
    })?;
    Ok(snapped.unwrap_or(point))
}

/// The routing slots of an object which has no slot resource: a modular
/// stair, a platform or a pool. Empty for any other object.
pub(crate) fn built_slots(object: u64) -> Result<Vec<oh_formats::lot::StaticSlot>> {
    let package = crate::save_resource_scope::active_package()?;
    let readers = READERS
        .lock()
        .map_err(|_| anyhow!("saved reader lock poisoned"))?;
    let Some((reader, lot)) = readers.active.as_ref().and_then(|reader| {
        let lot = reader.locations.get(&object)?.lot;
        let routing = reader.routing.as_ref()?;
        (routing.modular_stair(lot, object).is_some()
            || routing.portals_for_owner(lot, object).next().is_some())
        .then_some((reader, lot))
    }) else {
        return Ok(Vec::new());
    };
    let package = package.as_deref().context("missing slot lot resources")?;
    lot_slots(reader, package, lot, |world, _| {
        world
            .built_slots(object)
            .map_err(|_| anyhow!("cannot place the built slots"))
    })
}

/// The placement areas around the slots of a platform or a pool; `None` for
/// any other object.
#[cfg(native_stubs)]
pub(super) fn lane_areas(
    reader: &Reader,
    object: u64,
) -> Result<Option<Vec<oh_formats::footprint::Area>>> {
    let package = crate::save_resource_scope::active_package()?;
    let package = package.as_deref().context("missing slot lot resources")?;
    let lot = reader.locations.get(&object).context("no lot")?.lot;
    portals(reader, package, lot, |map| {
        map.world
            .lane_areas(object)
            .map_err(|_| anyhow!("cannot place the lane areas"))
    })
}

pub(crate) fn front_door(lot: u64, mode: u32) -> u64 {
    query("World_GetLotFrontDoorImpl", lot, |reader, package| {
        portals(reader, package, lot, |map| Ok(map.lot.front_door(mode)))
    })
}

fn routing_area(room: i32, level: i32) -> u16 {
    match room as i16 {
        1.. => room as u16 + 16,
        0 => (level as u16).wrapping_add(4),
        _ => u16::MAX,
    }
}

pub(crate) fn connected(lot: u64, room: i32, level: i32) -> *mut c_void {
    connected_to(lot, room, level, crate::slots::allocate_words)
}

pub(crate) fn connected_to(lot: u64, room: i32, level: i32, write: arrays::Writer) -> *mut c_void {
    query("World_GetConnectedRoomsImpl", lot, |reader, package| {
        let area = routing_area(room, level);
        portals(reader, package, lot, |map| {
            if usize::from(area) >= map.lot.connectivity.areas.len() {
                return Ok(std::ptr::null_mut());
            }
            let table = map
                .prepared(area)
                .map_err(|_| anyhow!("cannot refresh room links"))?;
            let rooms = table.adjacent_rooms(area).context("lost room area")?;
            write(&rooms)
        })
    })
}

struct Lot<'a> {
    package: &'a Package,
    id: u64,
    version: u16,
    dimensions: [u32; 2],
    levels: [i32; 2],
}

impl<'a> Lot<'a> {
    fn read(package: &'a Package, id: u64) -> Result<Self> {
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: id,
        };
        let bytes = resource(package, key)?.context("missing lot description")?;
        let desc = lot::parse_description(&bytes)?;
        Ok(Self {
            package,
            id,
            version: desc.version,
            dimensions: desc.dimensions,
            levels: desc.level_range,
        })
    }

    fn grid(&self, definition: i32) -> Result<Cow<'a, [u8]>> {
        ensure!((0..4).contains(&definition), "invalid room definition");
        let [width, depth] = self.dimensions;
        let levels = i64::from(self.levels[1]) - i64::from(self.levels[0]) + 1;
        let dimensions = [width, depth, u32::try_from(levels)?];
        let bytes = room_grid(self.package, self.id, definition, dimensions)?;
        let grid = lot::room_grid::parse(&bytes)?;
        ensure!(
            grid.size == self.dimensions
                && i64::from(grid.levels)
                    == i64::from(self.levels[1]) - i64::from(self.levels[0]) + 1,
            "incompatible room grid"
        );
        Ok(bytes)
    }
}

fn resource(package: &Package, key: Tgi) -> Result<Option<Cow<'_, [u8]>>> {
    package
        .entries()
        .iter()
        .find(|e| e.tgi == key)
        .map(|e| package.read(e))
        .transpose()
        .map_err(Into::into)
}

#[derive(Clone, Copy, Debug)]
struct Tile {
    xz: [i32; 2],
    layer: u32,
    mask: u8,
}

fn sectors(labels: [u16; 4], room: i16) -> u8 {
    labels.iter().enumerate().fold(0, |mask, (i, &id)| {
        mask | (u8::from(id as i16 == room) << i)
    })
}

/// Build the room index in storage order. Its hash uses the signed room's
/// low word extended to 32 bits. Iteration within a room runs by level, Z, X.
fn inside_ids(
    grid: &RoomGrid<'_>,
    lowest: i32,
    level: i32,
    basement: Option<&floors::FloorMask<'_>>,
) -> Result<Vec<u32>> {
    let mut order = ObjectTable::default();
    let mut first = BTreeMap::new();
    let [width, depth] = grid.size;
    for layer in 0..grid.levels {
        for x in 0..width {
            for z in 0..depth {
                let labels = grid.cell(layer, x, z).context("incomplete room grid")?;
                let mut ids = labels.map(|n| n as i16);
                ids.sort_unstable();
                for (i, &id) in ids.iter().enumerate() {
                    if i != 0 && ids[i - 1] == id {
                        continue;
                    }
                    let key = id as u32;
                    if order
                        .insert(u64::from(key))
                        .context("room index too large")?
                        || first.get(&key).is_some_and(|t: &Tile| {
                            (layer, z, x) < (t.layer, t.xz[1] as u32, t.xz[0] as u32)
                        })
                    {
                        first.insert(
                            key,
                            Tile {
                                xz: [x as i32, z as i32],
                                layer,
                                mask: sectors(labels, id),
                            },
                        );
                    }
                }
            }
        }
    }
    let mut rooms = Vec::new();
    for key in order
        .iter()
        .map(|v| v as u32)
        .filter(|&id| id != 0 && id != u32::MAX)
    {
        let tile = first[&key];
        if i64::from(tile.layer) + i64::from(lowest) != i64::from(level) {
            continue;
        }
        if level < 0 {
            let Some(mask) = basement else { continue };
            let layer = (-1 - level) as u32;
            if layer >= mask.dimensions()[2] {
                continue;
            }
            if mask
                .sectors(tile.xz, layer)
                .context("incompatible basement dimensions")?
                & tile.mask
                == 0
            {
                continue;
            }
        }
        rooms.push(key);
    }
    Ok(rooms)
}

pub(crate) fn inside(id: u64, level: i32, definition: i32) -> *mut c_void {
    inside_to(id, level, definition, crate::slots::allocate_words)
}

pub(crate) fn inside_to(
    id: u64,
    level: i32,
    definition: i32,
    write: arrays::Writer,
) -> *mut c_void {
    query("World_GetInsideRoomsAtLevelImpl", id, |_, package| {
        let lot = Lot::read(package, id)?;
        let bytes = lot.grid(definition)?;
        let basement = if level < 0 {
            resource(package, floors::basement_mask_key(id))?
        } else {
            None
        };
        let mask = basement
            .as_deref()
            .map(floors::FloorMask::parse_basement)
            .transpose()?;
        let ids = inside_ids(
            &lot::room_grid::parse(&bytes)?,
            lot.levels[0],
            level,
            mask.as_ref(),
        )?;
        write(&ids)
    })
}

pub(crate) fn information(id: u64, room: i32, definition: i32) -> [u8; 24] {
    query(
        "World_GetInformationAboutRoomImpl",
        id,
        |reader, package| {
            let lot = Lot::read(package, id)?;
            let grid = features::mounted(reader, package, id)?;
            information::read(&lot, grid, room as i16, definition)
        },
    )
}
