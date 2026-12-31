//! The floor manager's per-tile state, shared by scripts and room statistics.
//! Retain the distinction between no grid and an allocated grid of empty cells.
use std::collections::{hash_map::Entry, HashMap};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};

use super::{query, resource, Lot, Reader, RoomGrid};
use crate::saved_native_reader::{puddles::TileRain, snow};

mod burns;
pub(crate) mod leaves;
#[cfg(test)]
mod tests;

pub(crate) use burns::frame;
const PUDDLE: u8 = 1;
const BURNT: u8 = 2;
const LEAVES: u8 = 8;
const RAIN: i32 = 4;
type Point = [i32; 3];

#[derive(Clone, Copy, Default)]
struct Cell {
    flags: u8,
    coverage: u16,
    leaves: u8,
}

pub(crate) struct Grid {
    size: [u32; 2],
    levels: [i32; 2],
    cells: Option<HashMap<Point, Cell>>,
    burns: burns::Burns,
}

impl Grid {
    pub(super) fn read(lot: &Lot<'_>) -> Result<Self> {
        let mut grid = Self {
            size: lot.dimensions,
            levels: lot.levels,
            cells: None,
            burns: burns::Burns::default(),
        };
        let key = |group| Tgi {
            type_id: types::LOT_GRID,
            group,
            instance: lot.id,
        };
        let Some(flags) = resource(lot.package, key(0x0033_3e35))? else {
            return Ok(grid);
        };
        let flags = lot::parse_floor_flags(&flags)?;
        let [bottom, top] = lot.levels;
        ensure!(
            flags.size == lot.dimensions
                && i64::from(flags.levels) == i64::from(top) - i64::from(bottom) + 1,
            "incompatible floor state grid"
        );
        // Older lots gave every puddle complete coverage at load time.
        let bytes = if lot.version >= 45 {
            Some(resource(lot.package, key(0x0033_3e36))?.context("missing floor coverage")?)
        } else {
            None
        };
        let masks = bytes.as_deref().map(lot::PuddleMask::parse).transpose()?;
        let [width, depth] = flags.size;
        let mut cells = HashMap::new();
        for layer in 0..flags.levels {
            let level = bottom + layer as i32;
            for x in 0..width {
                for z in 0..depth {
                    let flags = flags.sample(layer, x, z).context("missing floor state")?;
                    let coverage = match &masks {
                        Some(m) => m.sample(layer, x, z).context("missing floor coverage")?,
                        None => u16::MAX,
                    };
                    if flags != 0 {
                        let point = [x as i32, z as i32, level];
                        if flags & BURNT != 0 {
                            grid.burns.restore(point);
                        }
                        cells.insert(
                            point,
                            Cell {
                                flags,
                                coverage,
                                leaves: 0,
                            },
                        );
                    }
                }
            }
        }
        grid.cells = Some(cells);
        Ok(grid)
    }

    fn contains(&self, [x, z, level]: Point) -> bool {
        (x as u32) < self.size[0]
            && (z as u32) < self.size[1]
            && (self.levels[0]..=self.levels[1]).contains(&level)
    }

    pub(crate) fn advance_marks(&mut self, seconds: f32) {
        self.burns.advance(seconds);
    }

    fn set(&mut self, point: Point, flags: u8, enable: bool, mask: u16) {
        if !self.contains(point) {
            return;
        }
        if flags & BURNT != 0 && self.has(point, i32::from(BURNT), 0) != enable {
            self.burns.change(point, enable);
        }
        if enable {
            let cells = self.cells.get_or_insert_with(HashMap::new);
            if flags == 0 {
                return;
            }
            let cell = cells.entry(point).or_default();
            if flags & PUDDLE != 0 {
                cell.coverage = if cell.flags & PUDDLE != 0 {
                    cell.coverage | mask
                } else {
                    mask
                };
            }
            cell.flags |= flags;
        } else if let Some(cells) = &mut self.cells {
            let Some(cell) = cells.get_mut(&point) else {
                return;
            };
            if flags & PUDDLE != 0 {
                cell.coverage = u16::MAX;
            }
            if flags & LEAVES != 0 {
                cell.leaves = 0;
            }
            cell.flags &= !flags;
            if cell.flags == 0 {
                cells.remove(&point);
                if cells.is_empty() {
                    self.cells = None;
                }
            }
        }
    }

    pub(super) fn has(&self, point: Point, flags: i32, mask: u16) -> bool {
        let Some(cells) = &self.cells else {
            return false;
        };
        let cell = cells.get(&point).copied().unwrap_or_default();
        self.contains(point)
            && (i32::from(cell.flags) & flags) == flags
            && (flags & i32::from(PUDDLE) == 0 || cell.coverage & mask != 0)
    }

    // One pair of little-endian words per LotLocation. The room belongs
    // to sector one even when the other quarters are in different rooms.
    fn tile_words(
        &self,
        rooms: &RoomGrid<'_>,
        flags: i32,
        mask: u16,
        mut rain: impl FnMut([i32; 2]) -> Result<bool>,
    ) -> Result<Vec<u32>> {
        let mut words = Vec::new();
        let [width, depth] = self.size;
        for layer in 0..rooms.levels {
            let level = self.levels[0] + layer as i32;
            for x in 0..width {
                for z in 0..depth {
                    let stored = self.has([x as i32, z as i32, level], flags, mask);
                    if !stored && flags & RAIN == 0 {
                        continue;
                    }
                    let room = rooms.cell(layer, x, z).context("missing room cell")?[0];
                    if stored || (room == 0 && rain([x as i32, z as i32])?) {
                        words.push(x | (z << 16));
                        words.push(u32::from(level as u16) | (u32::from(room) << 16));
                    }
                }
            }
        }
        Ok(words)
    }

    fn mask(&self, point: Point) -> u16 {
        self.cells
            .as_ref()
            .and_then(|cells| cells.get(&point))
            .filter(|cell| cell.flags & PUDDLE != 0)
            .map_or(u16::MAX, |cell| cell.coverage)
    }
}

pub(super) fn mounted<'a>(
    reader: &'a mut Reader,
    package: &Package,
    id: u64,
) -> Result<&'a mut Grid> {
    loaded(reader.floor_features.get_mut(), package, id)
}

fn loaded<'a>(
    grids: &'a mut HashMap<u64, Grid>,
    package: &Package,
    id: u64,
) -> Result<&'a mut Grid> {
    Ok(match grids.entry(id) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => entry.insert(Grid::read(&Lot::read(package, id)?)?),
    })
}

/// Follows a lot that got `by` levels below its lowest one or lost them again.
/// A cell names its level, so it stays, and one on a lost level waits for a
/// redo out of reach.
pub(in crate::saved_native_reader) fn lower(reader: &mut Reader, lot: u64, by: i32) {
    if let Some(grid) = reader.floor_features.get_mut().get_mut(&lot) {
        grid.levels[0] -= by;
    }
}

/// `mounted` and `Grid::has` for a reader that a search is still using.
pub(super) fn holds(
    reader: &Reader,
    package: &Package,
    id: u64,
    point: Point,
    flags: i32,
    mask: u16,
) -> Result<bool> {
    let mut grids = reader.floor_features.borrow_mut();
    Ok(loaded(&mut grids, package, id)?.has(point, flags, mask))
}

// Each coordinate crosses the lot API as one signed byte, including X and Z.
fn point(location: [u8; 12]) -> Point {
    [0, 4, 8].map(|offset| i32::from(location[offset] as i8))
}

pub(crate) fn set(id: u64, location: [u8; 12], flags: i32, enable: bool, mask: u16) {
    query("World_SetFloorFeaturesImpl", id, |reader, package| {
        mounted(reader, package, id)?.set(point(location), flags as u8, enable, mask);
        Ok(())
    })
}

pub(crate) fn has(id: u64, location: [u8; 12], flags: i32, mask: u16) -> i8 {
    query("World_HasFloorFeaturesImpl", id, |reader, package| {
        Ok(i8::from(mounted(reader, package, id)?.has(
            point(location),
            flags,
            mask,
        )))
    })
}

pub(crate) fn tiles(id: u64, definition: i32, flags: i32, mask: u16) -> *mut std::ffi::c_void {
    tiles_to(id, definition, flags, mask, crate::slots::allocate_words)
}

pub(crate) fn tiles_to(
    id: u64,
    definition: i32,
    flags: i32,
    mask: u16,
    write: super::arrays::Writer,
) -> *mut std::ffi::c_void {
    query(
        "World_GetTilesWithFloorFeaturesImpl",
        id,
        |reader, package| {
            let sea = reader
                .routing
                .as_ref()
                .and_then(|routing| routing.sea_level);
            let greenhouse = snow::greenhouse_center(reader, id);
            let grid = mounted(reader, package, id)?;
            let weather = if flags & RAIN != 0 {
                TileRain::mounted(package, id, sea, greenhouse)?
            } else {
                None
            };
            if grid.cells.is_none() && weather.is_none() {
                return Ok(std::ptr::null_mut());
            }
            let bytes = Lot::read(package, id)?.grid(definition)?;
            let rooms = lot::room_grid::parse(&bytes)?;
            let words = grid.tile_words(&rooms, flags, mask, |xz| match &weather {
                Some(rain) => rain.at_corner(xz),
                None => Ok(false),
            })?;
            write(&words)
        },
    )
}

/// The words of [`tiles`] by the first definition of rooms.
#[cfg(test)]
pub(in crate::saved_native_reader) fn listed(id: u64, flags: i32) -> Vec<u32> {
    static WORDS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    WORDS.lock().unwrap().clear();
    tiles_to(id, 0, flags, u16::MAX, |words| {
        *WORDS.lock().unwrap() = words.to_vec();
        Ok(std::ptr::null_mut())
    });
    let words = WORDS.lock().unwrap();
    words.clone()
}

// The PC accessor reads puddle coverage regardless of the requested feature.
pub(crate) fn mask(id: u64, location: [u8; 12]) -> u16 {
    query("World_GetFloorFeatureMaskImpl", id, |reader, package| {
        Ok(mounted(reader, package, id)?.mask(point(location)))
    })
}
