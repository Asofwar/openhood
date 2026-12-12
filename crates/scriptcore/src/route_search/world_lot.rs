//! Lot-local level queries of the search world over saved lot resources.
//!
//! Each [`LotView`] holds what the native lot object reads in these queries:
//! the frame (`Lot+0x190` origin, `+0x1A0` heading), the size (`+0x174`,
//! `+0x178`), the levels (`+0x17C`, `+0x180`), the kind (`+0x408`, `+0x40C`),
//! the submerged flag (`+0x4B0`) and the floor, water, floor mask, pattern
//! and room grids. A query that reaches data OpenHood does not model returns
//! [`Unsupported`] instead of a guess. The Russian specification is the
//! "Мир поиска" section of `docs/scriptcore/RouteSearch.md`.
//!
//! APPROXIMATE: the lot heading goes through `fsin`/`fcos` on x87; OpenHood
//! takes the `f64` sine and cosine rounded to `f32`, which agree except in
//! rare last-bit cases. x87 comparisons assume 53-bit precision control.

// Negated comparisons keep the native branch for unordered (NaN) operands.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};

use crate::route_plan::Unsupported;

/// `0x1182EE4`: tolerance added to heights before level comparisons.
const FLOOR_SNAP: f32 = 0.075;
/// `0xFC1478`: water boundary without a water grid or off the lot.
const NO_WATER_BOUNDARY: f32 = -10_000.0;
/// The curved-pool resource that alone fills `Lot/CurvedPoolManager`.
const CURVED_POOLS_TYPE: u32 = 0x0611_B0E7;

/// One saved lot as the level queries see it.
pub(crate) struct LotView {
    pub(crate) id: u64,
    origin: [f32; 3],
    sin: f32,
    cos: f32,
    width: u32,
    depth: u32,
    lowest: i32,
    highest: i32,
    /// `+0x408 == 1 && +0x40C == 0x50`.
    pub(crate) special: bool,
    /// `+0x4B0`, LDES version 58+ tail byte 9.
    submerged: bool,
    houseboat: bool,
    curved_pools: bool,
    heights: Option<Vec<u8>>,
    water: Option<Vec<u8>>,
    mask: Option<Vec<u8>>,
    patterns: Option<Vec<u8>>,
    rooms: Option<Vec<u8>>,
}

/// A lot-local point: X and Z in lot space, Y above the lot origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LotPoint {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
}

fn resource(package: &Package, key: Tgi) -> Option<Vec<u8>> {
    let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
    package.read(entry).ok().map(|bytes| bytes.into_owned())
}

impl LotView {
    /// Reads the lot's description and grids; `None` without a readable LDES.
    pub(crate) fn read(package: &Package, id: u64) -> Option<Self> {
        let ldes = resource(
            package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: id,
            },
        )?;
        let desc = lot::parse_description(&ldes).ok()?;
        let heading = f64::from(desc.heading);
        let [lowest, highest] = desc.level_range;
        let submerged = desc.version >= 58 && desc.tail.get(9).is_some_and(|&flag| flag != 0);
        Some(Self {
            id,
            origin: desc.origin,
            sin: heading.sin() as f32,
            cos: heading.cos() as f32,
            width: desc.dimensions[0],
            depth: desc.dimensions[1],
            lowest,
            highest,
            special: (desc.class, desc.subtype) == (1, Some(0x50)),
            submerged,
            houseboat: desc.houseboat,
            curved_pools: package
                .entries()
                .iter()
                .any(|entry| entry.tgi.type_id == CURVED_POOLS_TYPE && entry.tgi.instance == id),
            heights: resource(package, lot::floors::height_grid_key(id)),
            water: resource(package, lot::floors::terrain_grid_key(id)),
            mask: resource(package, lot::floors::floor_mask_key(id)),
            patterns: resource(package, lot::floors::floor_pattern_key(id)),
            rooms: resource(package, lot::rooms::resource_key(id)),
        })
    }

    /// `0xAB8540`/`0xAB88A0`: world X/Z (and Y) in lot space,
    /// `x' = −sin·dz + cos·dx`, `z' = sin·dx + cos·dz`.
    pub(crate) fn local(&self, position: [f32; 3]) -> LotPoint {
        let dx = position[0] - self.origin[0];
        let dz = position[2] - self.origin[2];
        LotPoint {
            x: -self.sin * dz + self.cos * dx,
            y: position[1] - self.origin[1],
            z: self.sin * dx + self.cos * dz,
        }
    }

    /// The closed bounds `0 <= x <= width`, `0 <= z <= depth` that
    /// `0xC68990`, `0xB01390` and `0xB01060` test.
    pub(crate) fn contains(&self, point: LotPoint) -> bool {
        let width = self.width as i32 as f32;
        let depth = self.depth as i32 as f32;
        point.x >= 0.0 && width >= point.x && point.z >= 0.0 && depth >= point.z
    }

    fn layer(&self, level: i32) -> Option<u32> {
        if level > self.highest {
            return None;
        }
        u32::try_from(level.checked_sub(self.lowest)?).ok()
    }

    /// `0xA8DF80`: floor height of a level at the point, in x87 precision.
    fn floor(&self, point: LotPoint, level: i32) -> Result<f64, Unsupported> {
        let bytes = self.heights.as_deref().ok_or(Unsupported)?;
        let grid = lot::floors::HeightGrid::parse(bytes).map_err(|_| Unsupported)?;
        let levels = self.layer(self.highest).ok_or(Unsupported)? + 1;
        if grid.dimensions() != [self.width + 1, self.depth + 1, levels] {
            return Err(Unsupported);
        }
        grid.height([point.x, point.z], self.layer(level).ok_or(Unsupported)?)
            .ok_or(Unsupported)
    }

    /// Water boundary of the level searches: the water grid (`0xAEC0A0`)
    /// plus 0.075 inside the lot, else −10000.
    fn water_boundary(&self, point: LotPoint) -> Result<f32, Unsupported> {
        let Some(bytes) = self.water.as_deref() else {
            return Ok(NO_WATER_BOUNDARY);
        };
        if !self.contains(point) {
            return Ok(NO_WATER_BOUNDARY);
        }
        let grid = lot::floors::TerrainGrid::parse(bytes).map_err(|_| Unsupported)?;
        if grid.dimensions() != [self.width + 1, self.depth + 1] {
            return Err(Unsupported);
        }
        let height = grid.height([point.x, point.z]).ok_or(Unsupported)?;
        Ok((height + f64::from(FLOOR_SNAP)) as f32)
    }

    /// `0xAB78B0` with its floor test off (`0xADD800`): from the highest
    /// level down, the first whose floor lies below `y + 0.075` and, above
    /// level 0, whose water boundary lies below `y`; else the lowest.
    pub(crate) fn floor_level(&self, point: LotPoint) -> Result<i32, Unsupported> {
        let boundary = if self.special {
            NO_WATER_BOUNDARY
        } else {
            self.water_boundary(point)?
        };
        let limit = f64::from(point.y) + f64::from(FLOOR_SNAP);
        for level in (self.lowest..=self.highest).rev() {
            let floor = self.floor(point, level)?;
            if !(limit > floor) || (level > 0 && !(point.y > boundary)) {
                continue;
            }
            return Ok(level);
        }
        Ok(self.lowest)
    }

    /// `0xAB74C0`: the level nearest the point. A level whose floor lies
    /// below `y` (and, above level 0, whose water boundary lies below `y`)
    /// answers itself when `y` is at most halfway to the floor above, else the
    /// level above. With `floor_test` (`0xADD7A0`) the answer needs a floor
    /// tile (`0xA8FBE0`), and the level above must not hold a curved pool
    /// (`0xAD0A50`); a refused answer continues the search downwards.
    pub(crate) fn nearest_level(
        &self,
        point: LotPoint,
        floor_test: bool,
    ) -> Result<i32, Unsupported> {
        // Diving lots and submerged lots take other branches.
        if self.special || self.submerged {
            return Err(Unsupported);
        }
        let boundary = self.water_boundary(point)?;
        let mut upper = f32::MAX;
        for level in (self.lowest..=self.highest).rev() {
            let precise = self.floor(point, level)?;
            let floor = precise as f32;
            if !(f64::from(point.y) >= precise) || (level > 0 && !(point.y > boundary)) {
                upper = floor;
                continue;
            }
            let base = if level == 0 && boundary > floor {
                boundary
            } else {
                floor
            };
            let middle = (base + upper) * 0.5;
            // `comiss middle, y; jb`: taken below or unordered.
            if !(middle >= point.y) {
                let above = level + 1;
                if !floor_test || (self.floor_present(point, above)? && !self.curved_pool()?) {
                    return Ok(above);
                }
            } else if !floor_test || self.floor_present(point, level)? {
                return Ok(level);
            }
            upper = floor;
        }
        Ok(self.lowest)
    }

    /// `0xAD0A50`: only the curved-pool resource fills the manager.
    fn curved_pool(&self) -> Result<bool, Unsupported> {
        if self.curved_pools {
            Err(Unsupported)
        } else {
            Ok(false)
        }
    }

    /// `0xA8FBE0(tile, 0xF, 1)`: on level 0 a set floor-mask sector or any
    /// tile off the grid; above it a sector with a pattern and a set mask.
    fn floor_present(&self, point: LotPoint, level: i32) -> Result<bool, Unsupported> {
        // `cvttss2si`, kept as the signed byte of the tile coordinate.
        let tile = [point.x as i32 as i8 as i32, point.z as i32 as i8 as i32];
        let on_grid =
            (0..self.width as i32).contains(&tile[0]) && (0..self.depth as i32).contains(&tile[1]);
        let mask_bytes = self.mask.as_deref().ok_or(Unsupported)?;
        let mask = lot::floors::FloorMask::parse(mask_bytes).map_err(|_| Unsupported)?;
        let layer = self.layer(level);
        let sectors = layer
            .and_then(|layer| mask.sectors(tile, layer))
            .unwrap_or(0);
        if level == 0 {
            if self.houseboat {
                return Err(Unsupported);
            }
            return Ok(!on_grid || sectors != 0);
        }
        if !on_grid {
            return Ok(false);
        }
        let pattern_bytes = self.patterns.as_deref().ok_or(Unsupported)?;
        let patterns = lot::floors::FloorPatterns::parse(pattern_bytes).map_err(|_| Unsupported)?;
        let patterned = layer.is_some_and(|layer| {
            (0..4).any(|sector| {
                patterns
                    .pattern(tile, layer, sector)
                    .is_some_and(|p| p != 0)
            })
        });
        Ok(patterned && sectors != 0)
    }

    /// `0xB01060(lot, (x, z, level), n)`: the point lies in a pool. Outside the
    /// bounds or the levels the answer is false; otherwise the tile's room on
    /// `level` must be a pool (`0xAD1B90` -> `0xAD06B0`, room types 3 or 6).
    /// Room types are not modeled, so only a tile whose four sectors all lie
    /// in the exterior room 0 answers (false).
    pub(crate) fn in_pool(&self, point: LotPoint, level: i32) -> Result<bool, Unsupported> {
        if !self.contains(point) || level < self.lowest || level > self.highest {
            return Ok(false);
        }
        // `0xAF9770` floors X and Z into bytes; `0xAD06B0` reads them signed.
        let tile = [
            point.x.floor() as i32 as i8 as i32,
            point.z.floor() as i32 as i8 as i32,
        ];
        if !(0..self.width as i32).contains(&tile[0]) || !(0..self.depth as i32).contains(&tile[1])
        {
            return Ok(false);
        }
        let bytes = self.rooms.as_deref().ok_or(Unsupported)?;
        let rooms = lot::rooms::parse(bytes).map_err(|_| Unsupported)?;
        let layer = self.layer(level).ok_or(Unsupported)?;
        let exterior = (0..4).all(|sector| {
            rooms
                .room_in_sector(tile, layer, sector)
                .is_some_and(|room| room == 0)
        });
        if exterior {
            Ok(false)
        } else {
            Err(Unsupported)
        }
    }

    /// `0xB015B0` for the levels the searches ask about: a level of 0 or
    /// above is never a basement tile (`0xAB8410`); below 0 the basement
    /// grid (`Lot+0x2A8`) is not modeled.
    pub(crate) fn basement_tile(&self, level: i32) -> Result<bool, Unsupported> {
        if level >= 0 {
            Ok(false)
        } else {
            Err(Unsupported)
        }
    }

    /// `0xB01390(lot, p, null, 1)`: inside the bounds, the floor level of
    /// `0xADD800` lies in a pool one level up (`0xB01060`).
    pub(crate) fn point_in_pool(&self, position: [f32; 3]) -> Result<bool, Unsupported> {
        let point = self.local(position);
        if !self.contains(point) {
            return Ok(false);
        }
        let level = self.floor_level(point)?;
        self.in_pool(point, level)
    }

    /// `0x74BE50` past the lot lookup: the floor level when the point lies
    /// in a pool (`0xB01390` -> `0xADD800`), else the nearest level without
    /// the floor test (`0xADD740`).
    pub(crate) fn point_level(&self, position: [f32; 3]) -> Result<i32, Unsupported> {
        let point = self.local(position);
        if self.contains(point) {
            let level = self.floor_level(point)?;
            if self.in_pool(point, level)? {
                return Ok(level);
            }
        }
        self.nearest_level(point, false)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 2×2 lot `0x77` at the origin with levels 0..1: level 0 at height
    /// `floor` (vertex 4 only), level 1 at 3.
    pub(crate) fn lot_package(floor: f32, rooms: [i16; 2]) -> Package {
        let lot_id = 0x77;
        let mut ldes = 69_u16.to_le_bytes().to_vec();
        ldes.extend([0; 24]);
        ldes.extend(0_u32.to_le_bytes());
        ldes.extend([0; 8]);
        for value in [0.0_f32, 5.0, 0.0, 0.0] {
            ldes.extend(value.to_le_bytes());
        }
        for value in [2_u32, 2, 0, 1] {
            ldes.extend(value.to_le_bytes());
        }
        ldes.extend([0; 16]);
        for _ in 0..3 {
            ldes.extend(0_u32.to_le_bytes());
        }
        ldes.extend([0; 35]);
        let grid = |header: &[u32], values: Vec<u8>| {
            let mut bytes: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
            bytes.extend(values);
            bytes
        };
        let floors: Vec<u8> = (0..18)
            .map(|index| match index {
                4 => floor,
                0..=8 => 0.0_f32,
                _ => 3.0,
            })
            .flat_map(f32::to_le_bytes)
            .collect();
        // Sector-major room ids per tile: tile (0, 0) of layer 0 and 1.
        let room_values: Vec<u8> = (0..32)
            .map(|index| match index {
                0 => rooms[0],
                16 => rooms[1],
                _ => 0,
            })
            .flat_map(i16::to_le_bytes)
            .collect();
        let mut mask = vec![1, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0];
        mask.extend((0..8).map(|index| if index == 4 { 0x03 } else { 0 }));
        let mut patterns = vec![1, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0];
        patterns.extend(
            (0..32)
                .map(|index| u16::from(index == 16))
                .flat_map(u16::to_le_bytes),
        );
        let mut writer = oh_dbpf::PackageWriter::new();
        let key = |type_id| Tgi {
            type_id,
            group: 0,
            instance: lot_id,
        };
        writer.add(key(types::LDES), &ldes, false).unwrap();
        writer
            .add(
                lot::floors::height_grid_key(lot_id),
                &grid(&[1, 3, 3, 2], floors),
                false,
            )
            .unwrap();
        writer
            .add(
                lot::rooms::resource_key(lot_id),
                &grid(&[1, 2, 2, 2], room_values),
                false,
            )
            .unwrap();
        writer
            .add(lot::floors::floor_mask_key(lot_id), &mask, false)
            .unwrap();
        writer
            .add(lot::floors::floor_pattern_key(lot_id), &patterns, false)
            .unwrap();
        Package::from_bytes(writer.finish().unwrap()).unwrap()
    }

    fn view(floor: f32, rooms: [i16; 2]) -> LotView {
        LotView::read(&lot_package(floor, rooms), 0x77).unwrap()
    }

    #[test]
    fn levels_follow_the_floors_and_the_halfway_rule() {
        let lot = view(0.0, [0, 0]);
        // Origin Y is 5: floors at 5 (level 0) and 8 (level 1).
        let at = |y: f32| lot.local([1.0, y, 1.0]);
        assert_eq!(lot.floor_level(at(5.0)), Ok(0));
        assert_eq!(lot.floor_level(at(7.95)), Ok(1));
        assert_eq!(lot.floor_level(at(7.9)), Ok(0));
        // Between floors 0 and 3 the halfway mark is 1.5 above the lot.
        assert_eq!(lot.nearest_level(at(6.4), false), Ok(0));
        assert_eq!(lot.nearest_level(at(6.6), false), Ok(1));
        // Above the top floor the halfway mark is unbounded.
        assert_eq!(lot.nearest_level(at(100.0), false), Ok(1));
        // Under every floor the lowest level answers.
        assert_eq!(lot.nearest_level(at(4.0), false), Ok(0));
    }

    #[test]
    fn the_floor_test_needs_a_floor_tile() {
        let lot = view(0.0, [0, 0]);
        // Tile (0, 0) of level 1 has a pattern and a mask; tile (1, 1) not.
        assert_eq!(lot.nearest_level(lot.local([0.5, 6.6, 0.5]), true), Ok(1));
        // Without a level-1 floor the search goes on: level 0 holds the
        // point only below its halfway mark, which the point is above.
        assert_eq!(lot.nearest_level(lot.local([1.5, 6.6, 1.5]), true), Ok(0));
    }

    #[test]
    fn pools_are_known_only_off_rooms() {
        let open = view(0.0, [0, 0]);
        assert_eq!(open.point_in_pool([0.5, 5.0, 0.5]), Ok(false));
        assert_eq!(open.point_level([0.5, 5.0, 0.5]), Ok(0));
        let room = view(0.0, [4, 0]);
        assert_eq!(room.point_in_pool([0.5, 5.0, 0.5]), Err(Unsupported));
        // Off the room the answer stays exact.
        assert_eq!(room.point_in_pool([1.5, 5.0, 1.5]), Ok(false));
        // Outside the bounds there is no pool and no floor level.
        assert_eq!(room.point_in_pool([3.0, 5.0, 1.0]), Ok(false));
    }

    #[test]
    fn local_coordinates_turn_with_the_heading() {
        let mut lot = view(0.0, [0, 0]);
        lot.sin = 1.0;
        lot.cos = 0.0;
        let point = lot.local([1.0, 6.0, 2.0]);
        assert_eq!((point.x, point.y, point.z), (-2.0, 1.0, 1.0));
        assert!(!lot.contains(point));
        assert!(lot.contains(lot.local([2.0, 5.0, -1.0])));
    }
}
