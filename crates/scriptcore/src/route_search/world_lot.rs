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

#[cfg(native_stubs)]
mod area_surface;
mod pools;

#[cfg(native_stubs)]
pub(crate) use area_surface::AreaSector;

/// Height tolerance applied before comparing levels.
const FLOOR_SNAP: f32 = 0.075;
/// Water boundary outside the lot or without a water grid.
const NO_WATER_BOUNDARY: f32 = -10_000.0;

/// One saved lot as the level queries see it.
pub(crate) struct LotView {
    pub(crate) id: u64,
    pub(crate) origin: [f32; 3],
    /// The heading in the description of the lot.
    #[cfg(native_stubs)]
    pub(super) heading: f32,
    pub(super) sin: f32,
    pub(super) cos: f32,
    pub(super) width: u32,
    pub(super) depth: u32,
    lowest: i32,
    highest: i32,
    /// `+0x408 == 1 && +0x40C == 0x50`.
    pub(crate) special: bool,
    /// `+0x4B0`, LDES version 58+ tail byte 9.
    pub(crate) submerged: bool,
    pub(crate) houseboat: bool,
    curved_pools: Result<pools::Curves, Unsupported>,
    pub(super) heights: Option<Vec<u8>>,
    pub(super) water: Result<Option<Vec<u8>>, Unsupported>,
    mask: Option<Vec<u8>>,
    basement: Result<Option<Vec<u8>>, Unsupported>,
    patterns: Option<Vec<u8>>,
    pub(crate) deck: super::height::foundation::Deck,
}

/// The point of a lot nearest to `at`.
pub(crate) fn on_lot(at: [f32; 2], size: [u32; 2]) -> [f32; 2] {
    std::array::from_fn(|axis| at[axis].clamp(0., size[axis] as f32))
}

/// A lot-local point: X and Z in lot space, Y above the lot origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LotPoint {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
}

fn resource(package: &Package, key: Tgi) -> Option<Vec<u8>> {
    read_resource(package, key).ok().flatten()
}

fn read_resource(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>, Unsupported> {
    let bytes = package.stream(key).map_err(|_| Unsupported)?;
    Ok(bytes.map(|bytes| bytes.into_owned()))
}

impl LotView {
    /// Lot dimensions along its local X and Z axes.
    pub(crate) fn dimensions(&self) -> [f32; 2] {
        [self.width as i32 as f32, self.depth as i32 as f32]
    }

    /// Inclusive range of signed building levels.
    #[cfg(native_stubs)]
    pub(crate) fn level_range(&self) -> [i32; 2] {
        [self.lowest, self.highest]
    }

    /// Convert a local building point, including its elevation, to world space.
    #[cfg(native_stubs)]
    pub(crate) fn world_point(&self, point: LotPoint) -> [f32; 3] {
        let [x, z] = self.world_xz([point.x, point.z]);
        [x, point.y + self.origin[1], z]
    }

    /// Row-vector matrix of a pose turned by `angle` at `local` on the floor
    /// of `level`, followed by the lot's own transform.
    #[cfg(native_stubs)]
    pub(crate) fn pose_matrix(
        &self,
        [x, z]: [f32; 2],
        angle: f32,
        level: i32,
    ) -> Result<[[f32; 4]; 4], Unsupported> {
        let (s, c) = angle.sin_cos();
        let [wx, wz] = self.world_xz([x, z]);
        let y = self.floor_at(LotPoint { x, y: 0., z }, level, false)?;
        Ok([
            [
                c * self.cos - s * self.sin,
                0.,
                -(c * self.sin + s * self.cos),
                0.,
            ],
            [0., 1., 0., 0.],
            [
                s * self.cos + c * self.sin,
                0.,
                c * self.cos - s * self.sin,
                0.,
            ],
            [wx, y, wz, 1.],
        ])
    }

    /// Convert a local position to world X/Z, including points outside the lot.
    pub(crate) fn world_xz(&self, [x, z]: [f32; 2]) -> [f32; 2] {
        [
            self.origin[0] + (self.sin * z + self.cos * x),
            self.origin[2] + (-self.sin * x + self.cos * z),
        ]
    }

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
            #[cfg(native_stubs)]
            heading: desc.heading,
            sin: heading.sin() as f32,
            cos: heading.cos() as f32,
            width: desc.dimensions[0],
            depth: desc.dimensions[1],
            lowest,
            highest,
            special: (desc.class, desc.subtype) == (1, Some(0x50)),
            submerged,
            houseboat: desc.houseboat,
            curved_pools: pools::Curves::read(package, id, desc.version),
            heights: resource(package, lot::floors::height_grid_key(id)),
            water: read_resource(package, lot::floors::terrain_grid_key(id)),
            mask: resource(package, lot::floors::floor_mask_key(id)),
            basement: read_resource(package, lot::floors::basement_mask_key(id)),
            patterns: resource(package, lot::floors::floor_pattern_key(id)),
            deck: super::height::foundation::Deck::read(
                package,
                id,
                desc.dimensions,
                desc.level_range,
                desc.version,
            ),
        })
    }

    /// Transform world X, Y and Z to lot space with `x' = −sin·dz + cos·dx` and
    /// `z' = sin·dx + cos·dz`.
    pub(crate) fn local(&self, position: [f32; 3]) -> LotPoint {
        let dx = position[0] - self.origin[0];
        let dz = position[2] - self.origin[2];
        LotPoint {
            x: -self.sin * dz + self.cos * dx,
            y: position[1] - self.origin[1],
            z: self.sin * dx + self.cos * dz,
        }
    }

    /// Moves a world point inside the lot's rotated bounds by the given margin.
    pub(crate) fn inset_world_xz(&self, [x, z]: [f32; 2], margin: f32) -> [f32; 2] {
        let local = self.local([x, 0.0, z]);
        let inset = |mut value: f32, size: u32| {
            if value < margin {
                value = margin;
            }
            let end = size as i32 as f32 - margin;
            if value > end {
                end
            } else {
                value
            }
        };
        let x = inset(local.x, self.width);
        let z = inset(local.z, self.depth);
        [
            self.origin[0] + (self.sin * z + self.cos * x),
            self.origin[2] + (-self.sin * x + self.cos * z),
        ]
    }

    /// World XZ of the four unpadded lot corners in boundary traversal order.
    pub(crate) fn corners(&self) -> [[f32; 2]; 4] {
        let w = self.width as i32 as f32;
        let d = self.depth as i32 as f32;
        [[0., 0.], [0., d], [w, d], [w, 0.]].map(|[x, z]| {
            [
                self.origin[0] + (self.sin * z + self.cos * x),
                self.origin[2] + (-self.sin * x + self.cos * z),
            ]
        })
    }

    /// Transform the centre of a signed lot tile at the requested storey.
    pub(crate) fn world_tile_center(
        &self,
        [tile_x, tile_z]: [i32; 2],
        level: i8,
        terrain: impl FnOnce([f32; 2]) -> f32,
    ) -> Result<[f32; 3], Unsupported> {
        let x = tile_x as f32 + 0.5;
        let z = tile_z as f32 + 0.5;
        let point = LotPoint { x, y: 0., z };
        let y = if self.contains(point) {
            self.floor(point, i32::from(level))? as f32
        } else {
            let height = terrain(self.world_xz([x, z]));
            (height - self.origin[1]) + 3.0 * f32::from(level)
        };
        // The vector transform adds the origin before the sine terms. The
        // terrain lookup above uses the other rounding order of world_xz.
        Ok([
            (self.cos * x + self.origin[0]) + self.sin * z,
            y + self.origin[1],
            (self.cos * z + self.origin[2]) - self.sin * x,
        ])
    }

    /// Test the closed bounds `0 <= x <= width` and `0 <= z <= depth`.
    pub(crate) fn contains(&self, point: LotPoint) -> bool {
        let width = self.width as i32 as f32;
        let depth = self.depth as i32 as f32;
        point.x >= 0.0 && width >= point.x && point.z >= 0.0 && depth >= point.z
    }

    pub(crate) fn grid_dimensions(&self) -> Result<[u32; 3], Unsupported> {
        let levels = self
            .layer(self.highest)
            .and_then(|n| n.checked_add(1))
            .ok_or(Unsupported)?;
        Ok([self.width, self.depth, levels])
    }

    /// The finish grid may include a final vertex row and column. Older
    /// grids with tile strides have no product on the far boundary.
    #[cfg(native_stubs)]
    pub(crate) fn floor_finish(
        &self,
        tile: [i32; 2],
        level: i32,
        sector: usize,
    ) -> Result<u16, Unsupported> {
        let grid = lot::floors::FloorPatterns::parse(self.patterns.as_deref().ok_or(Unsupported)?)
            .map_err(|_| Unsupported)?;
        let [w, d, n] = self.grid_dimensions()?;
        if grid.dimensions() != [w, d, n]
            && grid.dimensions()
                != [
                    w.checked_add(1).ok_or(Unsupported)?,
                    d.checked_add(1).ok_or(Unsupported)?,
                    n,
                ]
        {
            return Err(Unsupported);
        }
        let layer = self.layer(level).ok_or(Unsupported)?;
        Ok(grid.pattern(tile, layer, sector).unwrap_or(0))
    }

    /// The water surface is compared with the floor rounded to a single.
    #[cfg(native_stubs)]
    pub(crate) fn wet_floor(&self, point: LotPoint, level: i32) -> Result<bool, Unsupported> {
        if self.in_pool(point, level)? {
            return Ok(true);
        }
        let Some(water) = self.water_at(point)? else {
            return Ok(false);
        };
        Ok(water > f64::from(self.floor(point, level)? as f32))
    }

    pub(crate) fn layer(&self, level: i32) -> Option<u32> {
        if level > self.highest {
            return None;
        }
        u32::try_from(level.checked_sub(self.lowest)?).ok()
    }

    pub(crate) fn floor_grid(&self) -> Result<lot::floors::HeightGrid<'_>, Unsupported> {
        let bytes = self.heights.as_deref().ok_or(Unsupported)?;
        let grid = lot::floors::HeightGrid::parse(bytes).map_err(|_| Unsupported)?;
        let [width, depth, levels] = self.grid_dimensions()?;
        if grid.dimensions()
            != [
                width.checked_add(1).ok_or(Unsupported)?,
                depth.checked_add(1).ok_or(Unsupported)?,
                levels,
            ]
        {
            return Err(Unsupported);
        }
        Ok(grid)
    }

    /// Interpolate the floor height at this point and level in x87 precision.
    pub(crate) fn floor(&self, point: LotPoint, level: i32) -> Result<f64, Unsupported> {
        let grid = self.floor_grid()?;
        let available = level.clamp(self.lowest, self.highest);
        let base = grid
            .height(
                [point.x, point.z],
                self.layer(available).ok_or(Unsupported)?,
            )
            .ok_or(Unsupported)?;
        Ok(base + 3.0 * (f64::from(level) - f64::from(available)))
    }

    /// World height with one rounding after adding the lot's origin.
    fn sample_floor(
        &self,
        mut point: LotPoint,
        level: i32,
        exact: bool,
    ) -> Result<Option<f32>, Unsupported> {
        if !exact {
            let inward = |v: f32, extent: u32| {
                if v < 0. {
                    v + 0.01
                } else if v > extent as f32 {
                    v - 0.01
                } else {
                    v
                }
            };
            point.x = inward(point.x, self.width);
            point.z = inward(point.z, self.depth);
        }
        if !self.contains(point) {
            return Ok(None);
        }
        Ok(Some(
            (self.floor(point, level)? + f64::from(self.origin[1])) as f32,
        ))
    }

    pub(crate) fn floor_at(
        &self,
        point: LotPoint,
        level: i32,
        exact: bool,
    ) -> Result<f32, Unsupported> {
        Ok(self
            .sample_floor(point, level, exact)?
            .unwrap_or(super::height::NO_HEIGHT))
    }

    /// Ground query for a lot, including the lift over fountain sectors.
    pub(crate) fn routing_floor(
        &self,
        point: LotPoint,
        level: i32,
        exact: bool,
    ) -> Result<f32, Unsupported> {
        let Some(floor) = self.sample_floor(point, level, exact)? else {
            return Ok(super::height::NO_HEIGHT);
        };
        if self.fountain(point, level)? {
            Ok(floor + 0.1875)
        } else {
            Ok(floor)
        }
    }

    /// Floor height for a slot or the object of a stair. Such a point can lie
    /// past the lot's edge and then takes the height of the edge. The original
    /// takes the world terrain there plus 3 m per level; the two differ by the
    /// slope over at most 0.626 m.
    pub(crate) fn stair_floor(&self, at: [f32; 2], level: i32) -> Result<f32, Unsupported> {
        let [x, z] = on_lot(at, [self.width, self.depth]);
        self.routing_floor(LotPoint { x, y: 0., z }, level, true)
    }

    /// Floor height at the side of a platform or a pool, without the lift.
    pub(crate) fn edge_floor(&self, at: [f32; 2], level: i32) -> Result<f32, Unsupported> {
        let [x, z] = on_lot(at, [self.width, self.depth]);
        self.floor_at(LotPoint { x, y: 0., z }, level, true)
    }

    pub(crate) fn water_at(&self, point: LotPoint) -> Result<Option<f64>, Unsupported> {
        if !self.contains(point) {
            return Ok(None);
        }
        let Some(bytes) = self.water.as_ref().map_err(|_| Unsupported)?.as_deref() else {
            return Ok(None);
        };
        let grid = lot::floors::TerrainGrid::parse(bytes).map_err(|_| Unsupported)?;
        if grid.dimensions()
            != [
                self.width.checked_add(1).ok_or(Unsupported)?,
                self.depth.checked_add(1).ok_or(Unsupported)?,
            ]
        {
            return Err(Unsupported);
        }
        grid.height([point.x, point.z]).map(Some).ok_or(Unsupported)
    }

    /// Water boundary of the level searches, in the lot's local frame.
    fn water_boundary(&self, point: LotPoint) -> Result<f32, Unsupported> {
        Ok(self.water_at(point)?.map_or(NO_WATER_BOUNDARY, |height| {
            (height + f64::from(FLOOR_SNAP)) as f32
        }))
    }

    /// World height of lot water, with no level snap tolerance.
    pub(super) fn water_height(&self, point: LotPoint) -> Result<f64, Unsupported> {
        Ok(self
            .water_at(point)?
            .map_or(f64::from(super::height::NO_HEIGHT), |height| {
                height + f64::from(self.origin[1])
            }))
    }

    /// Scan from the highest level down without the extra floor test. Select
    /// the first floor below `y + 0.075`. Above level 0 the water boundary must
    /// also lie below `y`. Fall back to the lowest level.
    pub(crate) fn floor_level(&self, point: LotPoint) -> Result<i32, Unsupported> {
        self.floor_level_checked(point, false)
    }

    /// Footprint probes can require a solid floor without a curved pool
    /// above it. Diving lots bypass that requirement up to level one.
    pub(crate) fn floor_level_checked(
        &self,
        point: LotPoint,
        floor_test: bool,
    ) -> Result<i32, Unsupported> {
        self.floor_level_by(point, floor_test, |level| self.floor(point, level))
    }

    /// [`Self::floor_level`] of a point outside the lot, where the floors lie
    /// as in [`Self::nearest_level_over_terrain`].
    #[cfg(native_stubs)]
    pub(crate) fn floor_level_over_terrain(
        &self,
        point: LotPoint,
        terrain: f32,
    ) -> Result<i32, Unsupported> {
        self.floor_level_by(point, false, self.floors_over(terrain))
    }

    /// The floor of each level where the world terrain is `terrain`.
    #[cfg(native_stubs)]
    fn floors_over(&self, terrain: f32) -> impl Fn(i32) -> Result<f64, Unsupported> {
        let base = terrain - self.origin[1];
        move |level| Ok(f64::from(base + 3. * level as f32))
    }

    fn floor_level_by(
        &self,
        point: LotPoint,
        floor_test: bool,
        height: impl Fn(i32) -> Result<f64, Unsupported>,
    ) -> Result<i32, Unsupported> {
        let boundary = if self.special {
            NO_WATER_BOUNDARY
        } else {
            self.water_boundary(point)?
        };
        let limit = f64::from(point.y) + f64::from(FLOOR_SNAP);
        for level in (self.lowest..=self.highest).rev() {
            let floor = height(level)?;
            if !(limit > floor) || (level > 0 && !(point.y > boundary)) {
                continue;
            }
            if floor_test
                && !(self.special && level <= 1)
                && (!self.floor_present(point, level)?
                    || self.curved_pool(point, level.wrapping_add(1))?)
            {
                continue;
            }
            return Ok(level);
        }
        Ok(self.lowest)
    }

    /// Find the nearest level. Scan down to a floor at or below `y`. Above
    /// level 0, require the water boundary to lie below `y`. At level 0, use
    /// the higher of the floor and the water boundary as the base. Choose this
    /// level up to the midpoint to the next floor, then the level above. With
    /// `floor_test`, require a floor tile and reject an upper choice containing
    /// a curved pool. Keep scanning downward on rejection. At open water the
    /// first level can serve as a surface even when there is no patterned tile.
    pub(crate) fn nearest_level(
        &self,
        point: LotPoint,
        floor_test: bool,
    ) -> Result<i32, Unsupported> {
        self.nearest_level_by(point, floor_test, |level| self.floor(point, level))
    }

    /// Outside the height grid the floor for each level is relative to
    /// world terrain. Round both the local base and the offset sum to f32.
    #[cfg(native_stubs)]
    pub(crate) fn nearest_level_over_terrain(
        &self,
        point: LotPoint,
        terrain: f32,
    ) -> Result<i32, Unsupported> {
        self.nearest_level_by(point, false, self.floors_over(terrain))
    }

    fn nearest_level_by(
        &self,
        point: LotPoint,
        floor_test: bool,
        height: impl Fn(i32) -> Result<f64, Unsupported>,
    ) -> Result<i32, Unsupported> {
        let open_water = self.special || (self.submerged && !self.in_pool(point, 0)?);
        let boundary = if open_water {
            None
        } else {
            Some(self.water_boundary(point)?)
        };
        let mut upper = f32::MAX;
        for level in (self.lowest..=self.highest).rev() {
            let precise = height(level)?;
            let floor = precise as f32;
            if !(f64::from(point.y) >= precise)
                || (level > 0 && boundary.is_some_and(|water| !(point.y > water)))
            {
                upper = floor;
                continue;
            }
            let base = boundary
                .filter(|&water| level == 0 && water > floor)
                .unwrap_or(floor);
            let mut middle = (base + upper) * 0.5;
            if open_water && level == 0 {
                let clearance = if self.submerged { 0.375 } else { 1.5 };
                middle = middle.max(upper - clearance);
            }
            // `comiss middle, y; jb`: taken below or unordered.
            if !(middle >= point.y) {
                let above = level + 1;
                if !floor_test
                    || (open_water && level == 0)
                    || (self.floor_present(point, above)? && !self.curved_pool(point, above)?)
                {
                    return Ok(above);
                }
            } else if !floor_test
                || (self.special && level == 1)
                || self.floor_present(point, level)?
            {
                return Ok(level);
            }
            upper = floor;
        }
        Ok(self.lowest)
    }

    /// Ordinary level 0 accepts any set mask sector or an off-grid tile.
    /// On a houseboat, level 0 excludes the outer ring and uses the same
    /// pattern and mask test as the other levels.
    pub(crate) fn floor_present(&self, point: LotPoint, level: i32) -> Result<bool, Unsupported> {
        // `cvttss2si`, kept as the signed byte of the tile coordinate.
        let tile = [point.x as i32 as i8 as i32, point.z as i32 as i8 as i32];
        self.floor_in_sectors(tile, level, 15)
    }

    /// Elevated bank placement checks occupancy before looking at surface patterns.
    pub(super) fn shore_floor(&self, tile: [i32; 2], level: i32) -> Result<bool, Unsupported> {
        let Some(layer) = self.layer(level) else {
            return Ok(false);
        };
        let mask = lot::floors::FloorMask::parse(self.mask.as_deref().ok_or(Unsupported)?)
            .map_err(|_| Unsupported)?;
        Ok(mask.sectors(tile, layer).unwrap_or(0) & 15 != 0)
    }

    /// Whether the floor mask keeps this sector: bare ground counts, a hole
    /// in the floor does not.
    #[cfg(native_stubs)]
    pub(crate) fn uncut(
        &self,
        tile: [i32; 2],
        level: i32,
        sector: usize,
    ) -> Result<bool, Unsupported> {
        let layer = self.layer(level).ok_or(Unsupported)?;
        let mask = lot::floors::FloorMask::parse(self.mask.as_deref().ok_or(Unsupported)?)
            .map_err(|_| Unsupported)?;
        Ok(mask.sectors(tile, layer).ok_or(Unsupported)? & (1 << sector) != 0)
    }

    /// At level zero the outer ring of a floating lot is outside its deck,
    /// even when the pattern grid carries filled padding at the far edges.
    fn floor_tile_layer(&self, tile: [i32; 2], level: i32) -> Option<u32> {
        let border = i32::from(level == 0 && self.houseboat);
        self.layer(level).filter(|_| {
            (border..self.width as i32 - border).contains(&tile[0])
                && (border..self.depth as i32 - border).contains(&tile[1])
        })
    }

    /// The floor query accepts a mask of sectors. Vertical shelter checks
    /// ask for one, whereas the level search asks for the whole cell.
    pub(crate) fn floor_in_sectors(
        &self,
        tile: [i32; 2],
        level: i32,
        sectors: u8,
    ) -> Result<bool, Unsupported> {
        let ground = level == 0 && !self.houseboat;
        let Some(layer) = self.floor_tile_layer(tile, level) else {
            return Ok(ground);
        };
        let mask_bytes = self.mask.as_deref().ok_or(Unsupported)?;
        let mask = lot::floors::FloorMask::parse(mask_bytes).map_err(|_| Unsupported)?;
        let covered = mask.sectors(tile, layer).unwrap_or(0) & sectors != 0;
        if ground || !covered {
            return Ok(covered);
        }
        let pattern_bytes = self.patterns.as_deref().ok_or(Unsupported)?;
        let patterns = lot::floors::FloorPatterns::parse(pattern_bytes).map_err(|_| Unsupported)?;
        Ok((0..4).any(|sector| {
            sectors & (1 << sector) != 0
                && patterns
                    .pattern(tile, layer, sector)
                    .is_some_and(|p| p != 0)
        }))
    }

    /// Test a point in the closed lot bounds on the specified foundation level.
    pub(crate) fn is_deck(&self, [x, z]: [f32; 2], level: i32) -> Result<bool, Unsupported> {
        if !self.contains(LotPoint { x, y: 0., z }) || self.layer(level).is_none() {
            return Ok(false);
        }
        self.deck.is_deck([x, z], level)
    }

    /// Inside the closed lot bounds an approach point must land on an actual
    /// tile sector. The far edges are in the lot but have no tile of their own.
    #[cfg(any(native_stubs, test))]
    pub(super) fn supports_slot(&self, point: LotPoint, level: i32) -> Result<bool, Unsupported> {
        if !self.contains(point) || self.layer(level).is_none() {
            return Ok(true);
        }
        if point.x >= self.width as f32 || point.z >= self.depth as f32 {
            return Ok(false);
        }
        let tile = [point.x.floor() as i32, point.z.floor() as i32];
        let sector = super::height::foundation::sector_mask([point.x.fract(), point.z.fract()]);
        Ok(self.placement_floor(tile, level, sector)? && !self.curved_pool(point, level)?)
    }

    /// The build query checks the finish before cutouts, and omits a
    /// pool's surface even when the layer above it has been painted.
    #[cfg(native_stubs)]
    pub(crate) fn solid_tile(&self, tile: [i32; 2], level: i32) -> Result<bool, Unsupported> {
        let border = i32::from(level == 0 && self.houseboat);
        if !(border..self.width as i32 - border).contains(&tile[0])
            || !(border..self.depth as i32 - border).contains(&tile[1])
            || self.layer(level).is_none()
        {
            return Ok(false);
        }
        if level != 0 || self.houseboat {
            let grid =
                lot::floors::FloorPatterns::parse(self.patterns.as_deref().ok_or(Unsupported)?)
                    .map_err(|_| Unsupported)?;
            let layer = self.layer(level).ok_or(Unsupported)?;
            if !(0..4).any(|s| grid.pattern(tile, layer, s).is_some_and(|p| p != 0)) {
                return Ok(false);
            }
        }
        let below = i32::from((level as i8).wrapping_sub(1));
        Ok(!matches!(self.foundation_kind(tile, below)?, Some(3 | 6)))
    }

    /// All sectors touched by the placement polygon need a supporting floor.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn placement_floor(
        &self,
        tile: [i32; 2],
        level: i32,
        required: u8,
    ) -> Result<bool, Unsupported> {
        let Some(layer) = self.floor_tile_layer(tile, level) else {
            return Ok(false);
        };
        let mask = lot::floors::FloorMask::parse(self.mask.as_deref().ok_or(Unsupported)?)
            .map_err(|_| Unsupported)?;
        if mask.sectors(tile, layer).ok_or(Unsupported)? & required != required {
            return Ok(false);
        }
        if level == 0 && !self.houseboat {
            return Ok(true);
        }
        let patterns =
            lot::floors::FloorPatterns::parse(self.patterns.as_deref().ok_or(Unsupported)?)
                .map_err(|_| Unsupported)?;
        for sector in 0..4 {
            if required & (1 << sector) != 0
                && patterns.pattern(tile, layer, sector).ok_or(Unsupported)? == 0
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The catalog product kind shared by every sector at the foundation level.
    pub(crate) fn foundation_kind(
        &self,
        tile: [i32; 2],
        level: i32,
    ) -> Result<Option<u32>, Unsupported> {
        self.deck.material(tile, level)
    }

    pub(crate) fn fountain(&self, point: LotPoint, level: i32) -> Result<bool, Unsupported> {
        self.deck.fountain([point.x, point.z], level)
    }

    pub(crate) fn raised_water(&self, point: LotPoint, level: i32) -> Result<bool, Unsupported> {
        if !self.contains(point) {
            return Ok(false);
        }
        self.deck
            .raised_water([point.x, point.z], level, |tile, mask| {
                self.pool_shape_at(tile, level, mask)
            })
    }

    /// A full pool foundation one level below the pool surface.
    pub(crate) fn in_pool(&self, point: LotPoint, level: i32) -> Result<bool, Unsupported> {
        if !self.contains(point) || level < self.lowest || level > self.highest {
            return Ok(false);
        }
        let tile = [point.x.floor() as i32, point.z.floor() as i32];
        let mask = super::height::foundation::sector_mask([point.x.fract(), point.z.fract()]);
        Ok(matches!(self.foundation_kind(tile, level)?, Some(3 | 6))
            && self.pool_shape_at(tile, level, mask)?)
    }

    /// Basement layers run downwards from -1. The query accepts any sector
    /// of the tile, regardless of the point's position inside it.
    pub(crate) fn basement_tile(&self, point: LotPoint, level: i32) -> Result<bool, Unsupported> {
        let level = i32::from(level as i8);
        if level >= 0 || level < self.lowest || level > self.highest {
            return Ok(false);
        }
        let tile = [point.x, point.z].map(|coord| {
            // Tile coordinates keep the signed low byte of the rounded-down
            // integer. An x87 integer overflow leaves zero before the sign correction.
            if (i32::MIN as f32..i32::MAX as f32).contains(&coord) {
                i32::from(coord.floor() as i32 as i8)
            } else {
                -i32::from(coord.is_sign_negative())
            }
        });
        if !(0..self.width as i32).contains(&tile[0]) || !(0..self.depth as i32).contains(&tile[1])
        {
            return Ok(false);
        }
        // A missing resource creates an empty basement in the lot loader.
        let Some(bytes) = self.basement.as_ref().map_err(|_| Unsupported)? else {
            return Ok(false);
        };
        let mask = lot::floors::FloorMask::parse_basement(bytes).map_err(|_| Unsupported)?;
        let [width, depth, layers] = mask.dimensions();
        let layer = (-1 - level) as u32;
        if layer >= layers {
            return Ok(false);
        }
        if [width, depth] != [self.width, self.depth] {
            return Err(Unsupported);
        }
        mask.sectors(tile, layer)
            .map(|bits| bits != 0)
            .ok_or(Unsupported)
    }

    /// Inside the lot, test the floor cell for a pool with no output tile and
    /// flag 1.
    pub(crate) fn point_in_pool(&self, position: [f32; 3]) -> Result<bool, Unsupported> {
        let point = self.local(position);
        if !self.contains(point) {
            return Ok(false);
        }
        let level = self.floor_level(point)?;
        self.in_pool(point, level)
    }

    /// Use the floor level in a pool. Elsewhere choose the nearest level
    /// without the floor test.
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
mod basement_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A building without a layer that the old one had takes that layer away.
    #[test]
    fn a_layer_that_a_new_building_took_away_counts_as_none() {
        let id = 0x77;
        let mut edits = Vec::new();
        for key in [
            lot::pools::resource_key(id),
            lot::floors::terrain_grid_key(id),
            lot::floors::deck_foundation_key(id),
        ] {
            edits.push((key, None));
        }
        let package = lot_package(0., [0, 0]);
        let whole = LotView::read(&package, id).unwrap();
        let package = package.with_overlay(edits).unwrap();
        let view = LotView::read(&package, id).unwrap();
        let point = LotPoint {
            x: 0.5,
            y: 0.,
            z: 0.5,
        };
        assert_eq!(whole.floor_level_checked(point, true).unwrap(), 0);
        assert_eq!(view.floor_level_checked(point, true).unwrap(), 0);
        assert!(!view.curved_pool(point, 0).unwrap());
        assert!(!view.in_pool(point, 0).unwrap());
    }

    /// A 2×2 lot `0x77` at the origin with levels 0..1: level 0 at height
    /// `floor` (vertex 4 only), level 1 at 3.
    pub(crate) fn lot_package(floor: f32, rooms: [i16; 2]) -> Package {
        lot_package_at(0x77, [0.0, 5.0, 0.0], floor, rooms, &[0])
    }

    /// A 2 by 2 lot at a world origin, whose tile (0, 0) has a floor 3 m up on
    /// level 1. The room grid is stored under each of `definitions`.
    pub(crate) fn lot_package_at(
        lot_id: u64,
        [x, y, z]: [f32; 3],
        floor: f32,
        rooms: [i16; 2],
        definitions: &[i32],
    ) -> Package {
        let mut ldes = 69_u16.to_le_bytes().to_vec();
        ldes.extend([0; 24]);
        ldes.extend(0_u32.to_le_bytes());
        ldes.extend([0; 8]);
        for value in [x, y, z, 0.0] {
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
        for &definition in definitions {
            writer
                .add(
                    lot::rooms::definition_key(lot_id, definition),
                    &grid(&[1, 2, 2, 2], room_values.clone()),
                    false,
                )
                .unwrap();
        }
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
    fn inset_uses_the_rotated_lot_axes_and_its_own_origin() {
        let mut lot = view(0.0, [0, 0]);
        lot.origin = [10.0, 5.0, 20.0];
        lot.sin = 1.0;
        lot.cos = 0.0;
        lot.depth = 4;
        assert_eq!(lot.inset_world_xz([9.0, 16.0], 0.05), [10.05, 18.05]);
        assert_eq!(lot.inset_world_xz([15.0, 21.0], 0.05), [13.95, 19.95]);
        assert_eq!(lot.inset_world_xz([12.0, 19.0], 0.05), [12.0, 19.0]);
    }

    #[test]
    fn lot_corners_walk_the_depth_edge_first_before_turning_across_width() {
        let mut lot = view(0., [0; 2]);
        lot.width = 3;
        lot.depth = 6;
        lot.origin = [4., 5., 20.];
        assert_eq!(lot.corners(), [[4., 20.], [4., 26.], [7., 26.], [7., 20.]]);
        lot.sin = 1.;
        lot.cos = 0.;
        assert_eq!(
            lot.corners(),
            [[4., 20.], [10., 20.], [10., 17.], [4., 17.]]
        );
    }

    #[test]
    fn world_tile_center_interpolates_local_floors_before_rotation() {
        let mut lot = view(2., [0; 2]);
        lot.origin = [10., 5., 20.];
        lot.sin = 1.;
        lot.cos = 0.;
        let point = |level| lot.world_tile_center([0, 1], level, |_| unreachable!());
        assert_eq!(point(0), Ok([11.5, 6., 19.5]));
        assert_eq!(point(-2), Ok([11.5, 0., 19.5]));
        assert_eq!(point(3), Ok([11.5, 14., 19.5]));
    }

    #[test]
    fn world_tile_center_outside_uses_terrain_and_signed_level_without_clamping() {
        let mut lot = view(0., [0; 2]);
        lot.heights = None;
        assert_eq!(
            lot.world_tile_center([-1, 2], -1, |coords| {
                assert_eq!(coords, [-0.5, 2.5]);
                17.5
            }),
            Ok([-0.5, 14.5, 2.5])
        );
        assert_eq!(
            lot.world_tile_center([0, 0], 0, |_| unreachable!()),
            Err(Unsupported)
        );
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
    fn checked_floor_skips_an_empty_tile_except_on_a_diving_lot() {
        let mut lot = view(0.0, [0, 0]);
        let empty = lot.local([1.5, 8.0, 1.5]);
        let covered = lot.local([0.5, 8.0, 0.5]);
        assert_eq!(lot.floor_level(empty), Ok(1));
        assert_eq!(lot.floor_level_checked(covered, true), Ok(1));
        assert_eq!(lot.floor_level_checked(empty, true), Ok(0));
        lot.special = true;
        assert_eq!(lot.floor_level_checked(empty, true), Ok(1));
    }

    #[test]
    fn plan_from_point_over_deep_water_can_start_on_an_unpatterned_first_floor() {
        let mut lot = view(0., [0; 2]);
        let at = |lot: &LotView, y| lot.nearest_level(lot.local([1.5, y, 1.5]), true);
        lot.special = true;
        assert_eq!(at(&lot, 6.5), Ok(0));
        assert_eq!(at(&lot, 6.501), Ok(1));
        assert_eq!(at(&lot, 8.), Ok(1));
        lot.special = false;
        lot.submerged = true;
        assert_eq!(at(&lot, 7.625), Ok(0));
        assert_eq!(at(&lot, 7.626), Ok(1));
        assert_eq!(lot.point_level([1.5, 7.625, 1.5]), Ok(0));
        assert_eq!(lot.point_level([1.5, 7.626, 1.5]), Ok(1));
    }

    #[test]
    fn plan_from_point_keeps_basements_and_pools_below_grade() {
        use super::super::{height::foundation::Deck, world::SavedSearchWorld};
        use oh_world::native_objects::NativeObjects;

        // Reuse the two floors at world heights 5 and 8 as levels -1 and 0.
        // Only the first tile has a pool. Only the second has a basement.
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0., [0; 2]);
        let mut world =
            SavedSearchWorld::new(&objects, &package, [0x77], Some(6.), &|_, _| None).unwrap();
        world.candidate.sources.ponds = Some(&[]);
        let lot = &mut std::sync::Arc::get_mut(&mut world.lots).unwrap()[0];
        lot.lowest = -1;
        lot.highest = 0;
        let mut mask: Vec<_> = [1_u32, 2, 2, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        mask.extend([0, 0, 8, 0]);
        lot.basement = Ok(Some(mask));

        let mut writer = oh_dbpf::PackageWriter::new();
        let mut deck = [1_i32, 2, 2, 2]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect::<Vec<_>>();
        deck.extend([9_i32; 4].into_iter().flat_map(i32::to_le_bytes));
        deck.extend([-1_i32; 28].into_iter().flat_map(i32::to_le_bytes));
        writer
            .add(lot::floors::deck_foundation_key(lot.id), &deck, false)
            .unwrap();
        let foundations = Package::from_bytes(writer.finish().unwrap()).unwrap();
        lot.deck = Deck::read(&foundations, lot.id, [2, 2], [-1, 0], 40);
        lot.deck.cache_kind(9, Some(3));
        assert_eq!(
            world.plan_from_point_start([0.5, 5., 0.5]),
            Ok([0.5, 7.75, 0.5])
        );
        assert_eq!(
            world.plan_from_point_start([1.5, 5., 0.5]),
            Ok([1.5, 5., 0.5])
        );
        assert_eq!(
            world.plan_from_point_start([1.5, 5., 1.5]),
            Ok([1.5, 8., 1.5])
        );
    }

    #[test]
    fn plan_from_point_requires_an_interior_patterned_tile_on_a_houseboat() {
        let mut lot = view(0., [0; 2]);
        lot.houseboat = true;
        lot.width = 3;
        lot.depth = 3;
        let header: Vec<_> = [1_u32, 3, 3, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut mask = header.clone();
        mask.extend([1; 18]);
        lot.mask = Some(mask);
        let mut patterns = header;
        patterns.extend([1; 18 * 4 * 2]);
        lot.patterns = Some(patterns);
        for (x, z) in [(0.5, 1.5), (1.5, 0.5), (2.5, 1.5), (1.5, 2.5)] {
            assert_eq!(lot.floor_present(lot.local([x, 5., z]), 0), Ok(false));
        }
        let center = lot.local([1.5, 5., 1.5]);
        assert_eq!(lot.floor_present(center, 0), Ok(true));
        lot.patterns.as_mut().unwrap()[16..].fill(0);
        assert_eq!(lot.floor_present(center, 0), Ok(false));
    }

    #[test]
    fn placement_requires_every_touched_sector_of_the_deck() {
        let mut lot = view(0., [0; 2]);
        lot.houseboat = true;
        lot.width = 4;
        lot.depth = 4;
        let grid = |side: u32| {
            [1_u32, side, side, 2]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let mut mask = grid(4);
        mask.extend([0xff; 32]);
        mask[16 + 4 + 1] = 0xfd;
        lot.mask = Some(mask);
        lot.patterns = None;
        // The outer ring is rejected before an unavailable pattern is read.
        for cell in [[0, 1], [1, 0], [3, 2], [2, 3]] {
            assert_eq!(lot.placement_floor(cell, 0, 1), Ok(false));
        }
        assert_eq!(lot.placement_floor([1, 1], 0, 2), Ok(false));
        assert_eq!(lot.placement_floor([1, 1], 0, 1), Err(Unsupported));
        let mut patterns = grid(5);
        patterns.extend(2_u16.to_le_bytes().repeat(50 * 4));
        let gap = 16 + (5 + 1) * 8 + 4;
        patterns[gap..gap + 2].fill(0);
        lot.patterns = Some(patterns);
        assert_eq!(lot.placement_floor([1, 1], 0, 1 | 8), Ok(true));
        assert_eq!(lot.placement_floor([1, 1], 0, 1 | 4), Ok(false));
        assert_eq!(lot.placement_floor([2, 2], 0, 15), Ok(true));
        assert_eq!(lot.placement_floor([0, 1], 1, 15), Ok(true));
        lot.houseboat = false;
        assert_eq!(lot.placement_floor([1, 1], 0, 4), Ok(true));
        assert_eq!(lot.placement_floor([0, 1], 0, 15), Ok(true));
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
    fn a_room_number_does_not_make_a_pool_without_a_foundation() {
        let open = view(0.0, [0, 0]);
        assert_eq!(open.point_in_pool([0.5, 5.0, 0.5]), Ok(false));
        assert_eq!(open.point_level([0.5, 5.0, 0.5]), Ok(0));
        let room = view(0.0, [4, 0]);
        assert_eq!(room.point_in_pool([0.5, 5.0, 0.5]), Ok(false));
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
