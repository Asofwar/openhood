//! Floor elevations stored at the lattice vertices of an ordinary lot.

use oh_dbpf::Tgi;

use super::{Error, Reader};

const HEIGHT_TOLERANCE: f32 = 0.075;

/// Identifies the floor elevation grid of an ordinary lot.
pub fn height_grid_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0xB125_533A,
        group: 0x0093_D6D4,
        instance: lot_id,
    }
}

/// Identifies the lot's water surface grid (`LotTerrain` field `+0xC8`), which
/// the level search samples as its level-0 boundary (`0xAEC0A0`).
pub fn terrain_grid_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0x05FF_6BA4,
        group: 0x00FF_2067,
        instance: lot_id,
    }
}

/// Identifies the floor pattern layer of an ordinary lot.
pub fn pattern_layer_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0xB125_533A,
        group: 0x0093_DEB7,
        instance: lot_id,
    }
}

/// Version-one floor pattern identifiers, four per tile and layer.
#[derive(Debug)]
pub struct PatternLayer<'a> {
    dimensions: [u32; 3],
    tiles: &'a [u8],
}

impl<'a> PatternLayer<'a> {
    /// Reads the three dimensions and borrows the complete array of tiles.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut header = Reader::new(bytes, "lot floor patterns");
        let version = header.word()?;
        if version != 1 {
            return Err(Error::Version {
                kind: "lot floor patterns",
                version,
            });
        }
        let dimensions = [header.word()?, header.word()?, header.word()?];
        let tiles = header.remaining();
        let length = dimensions
            .into_iter()
            .try_fold(8_usize, |len, dim| len.checked_mul(dim as usize));
        if length.filter(|&length| length != 0) != Some(tiles.len()) {
            return Err(Error::Invalid("lot floor pattern size"));
        }
        Ok(Self { dimensions, tiles })
    }

    /// Dimensions in the order X, Z, layer count.
    pub fn dimensions(&self) -> [u32; 3] {
        self.dimensions
    }

    /// The four pattern identifiers of an integer tile on a zero-based layer.
    pub fn tile(&self, [x, z]: [u32; 2], layer: u32) -> Option<[u16; 4]> {
        let [width, depth, layers] = self.dimensions;
        if x >= width || z >= depth || layer >= layers {
            return None;
        }
        let index =
            ((layer as usize * width as usize + x as usize) * depth as usize + z as usize) * 8;
        let bytes = self.tiles.get(index..index + 8)?;
        Some(std::array::from_fn(|i| {
            u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])
        }))
    }
}

/// Version-one lattice of floor elevation samples.
#[derive(Debug)]
pub struct HeightGrid<'a> {
    dimensions: [u32; 3],
    samples: &'a [u8],
}

impl<'a> HeightGrid<'a> {
    /// Reads the three dimensions and borrows the complete array of elevations.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut header = Reader::new(bytes, "lot floor elevations");
        let version = header.word()?;
        if version != 1 {
            return Err(Error::Version {
                kind: "lot floor elevations",
                version,
            });
        }
        let dimensions = [header.word()?, header.word()?, header.word()?];
        Self::from_samples(dimensions, header.remaining())
    }

    fn from_samples(dimensions: [u32; 3], samples: &'a [u8]) -> Result<Self, Error> {
        let [width, depth, layers] = dimensions;
        if width < 2 || depth < 2 || layers == 0 {
            return Err(Error::Invalid("lot floor elevation dimensions"));
        }
        let bytes = dimensions
            .into_iter()
            .try_fold(4_usize, |len, dim| len.checked_mul(dim as usize));
        if bytes != Some(samples.len()) {
            return Err(Error::Invalid("lot floor elevation size"));
        }
        Ok(Self {
            dimensions,
            samples,
        })
    }

    /// Vertex counts in X and Z followed by the layer count.
    pub fn dimensions(&self) -> [u32; 3] {
        self.dimensions
    }

    fn tile(&self, [x, z]: [f32; 2], layer: u32) -> Option<(usize, [f32; 2])> {
        let [width, depth, layers] = self.dimensions;
        if !(0.0..=(width - 1) as f32).contains(&x)
            || !(0.0..=(depth - 1) as f32).contains(&z)
            || layer >= layers
        {
            return None;
        }

        let x0 = (x as usize).min(width as usize - 2);
        let z0 = (z as usize).min(depth as usize - 2);
        let stride = depth as usize;
        let start = (layer as usize * width as usize + x0) * stride + z0;
        Some((start, [x - x0 as f32, z - z0 as f32]))
    }

    /// Reads the stored elevation of one vertex on a zero-based layer.
    pub fn vertex(&self, [x, z]: [u32; 2], layer: u32) -> Option<f32> {
        let [width, depth, layers] = self.dimensions;
        if x >= width || z >= depth || layer >= layers {
            return None;
        }
        self.sample((layer as usize * width as usize + x as usize) * depth as usize + z as usize)
    }

    fn sample(&self, index: usize) -> Option<f32> {
        let bytes = self.samples.get(index * 4..)?.first_chunk::<4>()?;
        let height = f32::from_le_bytes(*bytes);
        height.is_finite().then_some(height)
    }

    fn corners(&self, start: usize) -> Option<[f32; 4]> {
        let stride = self.dimensions[1] as usize;
        Some([
            self.sample(start)?,
            self.sample(start + 1)?,
            self.sample(start + stride)?,
            self.sample(start + stride + 1)?,
        ])
    }

    /// Samples one of the two triangles of a tile at the given local X/Z.
    pub fn height(&self, position: [f32; 2], layer: u32) -> Option<f64> {
        let (start, [dx, dz]) = self.tile(position, layer)?;
        if dx < 0.001 && dz < 0.001 {
            return self.sample(start).map(f64::from);
        }
        let values = self.corners(start)?;
        let [a, b, c, d] = values.map(f64::from);
        let (u, v) = (f64::from(dx), f64::from(dz));

        // Floor vertex interpolation uses the higher-sum diagonal of each tile.
        let height = if values[0] + values[3] > values[1] + values[2] {
            if dx > dz {
                a + (c - a) * u + (d - c) * v
            } else {
                a + (b - a) * v + (d - b) * u
            }
        } else if dx + dz < 1.0 {
            a + (c - a) * u + (b - a) * v
        } else {
            d + (b - d) * (1.0 - u) + (c - d) * (1.0 - v)
        };
        Some(height)
    }

    /// Selects a geometric level, descending from the highest floor.
    /// The optional boundary height comes from the lot's water surface grid.
    pub fn level_at(&self, [x, y, z]: [f32; 3], lowest: i32, terrain: Option<f64>) -> Option<i32> {
        if !y.is_finite() || terrain.is_some_and(|height| !height.is_finite()) {
            return None;
        }
        let limit = f64::from(y) + f64::from(HEIGHT_TOLERANCE);
        let terrain_limit = terrain.map(|height| (height + f64::from(HEIGHT_TOLERANCE)) as f32);
        for layer in (0..self.dimensions[2]).rev() {
            let level = lowest.checked_add(i32::try_from(layer).ok()?)?;
            let floor = self.height([x, z], layer)?;
            if limit > floor && (level <= 0 || terrain_limit.map_or(true, |height| y > height)) {
                return Some(level);
            }
        }
        Some(lowest)
    }

    /// Selects the ordinary lot's closest geometric level for room queries.
    pub fn nearest_level(
        &self,
        [x, y, z]: [f32; 3],
        lowest: i32,
        terrain: Option<f64>,
    ) -> Option<i32> {
        if !y.is_finite() || terrain.is_some_and(|height| !height.is_finite()) {
            return None;
        }
        let terrain_limit = terrain.map_or(-10_000.0, |height| {
            (height + f64::from(HEIGHT_TOLERANCE)) as f32
        });
        let mut upper = f32::MAX;
        for layer in (0..self.dimensions[2]).rev() {
            let level = lowest.checked_add(i32::try_from(layer).ok()?)?;
            let floor = self.height([x, z], layer)?;
            if f64::from(y) >= floor && (level <= 0 || y > terrain_limit) {
                let floor = if level == 0 {
                    (floor as f32).max(terrain_limit)
                } else {
                    floor as f32
                };
                let midpoint = (floor + upper) * 0.5;
                return level.checked_add(i32::from(y > midpoint));
            }
            upper = floor as f32;
        }
        Some(lowest)
    }
}

/// Version-one water surface vertices of the lot, distinct from its floor
/// elevations. Without water they lie one unit below the level-0 floor.
#[derive(Debug)]
pub struct TerrainGrid<'a>(HeightGrid<'a>);

impl<'a> TerrainGrid<'a> {
    /// Reads the two dimensions and borrows the complete array of heights.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut header = Reader::new(bytes, "lot terrain elevations");
        let version = header.word()?;
        if version != 1 {
            return Err(Error::Version {
                kind: "lot terrain elevations",
                version,
            });
        }
        let dimensions = [header.word()?, header.word()?, 1];
        Ok(Self(HeightGrid::from_samples(
            dimensions,
            header.remaining(),
        )?))
    }

    /// Vertex counts in X and Z.
    pub fn dimensions(&self) -> [u32; 2] {
        let [width, depth, _] = self.0.dimensions();
        [width, depth]
    }

    /// Reads the stored height of one vertex.
    pub fn vertex(&self, position: [u32; 2]) -> Option<f32> {
        self.0.vertex(position, 0)
    }

    /// Samples the surface using the fixed diagonal from the tile origin.
    pub fn height(&self, position: [f32; 2]) -> Option<f64> {
        let (start, [dx, dz]) = self.0.tile(position, 0)?;
        let [a, b, c, d] = self.0.corners(start)?.map(f64::from);
        let (u, v) = (f64::from(dx), f64::from(dz));
        let height = if dz >= dx {
            a + (b - a) * v + (d - b) * u
        } else {
            a + (c - a) * u + (d - c) * v
        };
        Some(height)
    }
}

/// Identifies the per-tile floor sector mask of an ordinary lot.
pub fn floor_mask_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0xB125_533A,
        group: 0x0093_D6A5,
        instance: lot_id,
    }
}

/// Identifies the lot's basement sector mask, ordered from level -1 down.
pub fn basement_mask_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0xB125_533A,
        group: 0x002E_2C5C,
        instance: lot_id,
    }
}

/// Identifies the per-sector floor patterns of an ordinary lot.
pub fn floor_pattern_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0xB125_533A,
        group: 0x0093_DEB7,
        instance: lot_id,
    }
}

/// Identifies the deck foundation layer of an ordinary lot
/// (`Lot/DeckFoundationLayer`, `Lot+0x2A4`).
pub fn deck_foundation_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0xB125_533A,
        group: 0x0093_D6D6,
        instance: lot_id,
    }
}

/// Version-one deck foundation products: four little-endian i32 per tile
/// and layer, entry `k` for sector `1 << k`, `-1` where no foundation lies.
/// Each value is the low 32 bits of a catalog foundation instance. Header:
/// version, tiles in X, tiles in Z, layers; cells layer-major, then X, then Z.
#[derive(Debug)]
pub struct DeckFoundationLayer<'a> {
    dimensions: [u32; 3],
    cells: &'a [u8],
}

impl<'a> DeckFoundationLayer<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let (dimensions, cells) = grid_header(bytes, "lot deck foundation layer")?;
        if grid_length(dimensions, 16) != Some(cells.len()) {
            return Err(Error::Invalid("lot deck foundation layer size"));
        }
        Ok(Self { dimensions, cells })
    }

    /// Tiles in X and Z followed by the layer count.
    pub fn dimensions(&self) -> [u32; 3] {
        self.dimensions
    }

    /// The four sector products of a tile on a zero-based layer.
    pub fn products(&self, [x, z]: [i32; 2], layer: u32) -> Option<[i32; 4]> {
        let [width, depth, layers] = self.dimensions;
        let [x, z] = [u32::try_from(x).ok()?, u32::try_from(z).ok()?];
        if x >= width || z >= depth || layer >= layers {
            return None;
        }
        let index =
            ((layer as usize * width as usize + x as usize) * depth as usize + z as usize) * 16;
        let cell = self.cells.get(index..index + 16)?;
        Some(std::array::from_fn(|sector| {
            i32::from_le_bytes(cell[sector * 4..sector * 4 + 4].try_into().unwrap())
        }))
    }
}

fn grid_header<'a>(bytes: &'a [u8], kind: &'static str) -> Result<([u32; 3], &'a [u8]), Error> {
    let mut header = Reader::new(bytes, kind);
    let version = header.word()?;
    if version != 1 {
        return Err(Error::Version { kind, version });
    }
    Ok((
        [header.word()?, header.word()?, header.word()?],
        header.remaining(),
    ))
}

fn grid_length(dimensions: [u32; 3], cell: usize) -> Option<usize> {
    dimensions
        .into_iter()
        .try_fold(cell, |len, dim| len.checked_mul(dim as usize))
        .filter(|&len| len != 0)
}

/// Version-one byte per tile and layer: bit `k` of the low nibble marks a
/// floor on sector `1 << k` (the diagonal quarters towards -z, +x, +z, -x).
/// Header: version, tiles in X, tiles in Z, layers; cells layer-major, then
/// X, then Z.
#[derive(Debug)]
pub struct FloorMask<'a> {
    dimensions: [u32; 3],
    cells: &'a [u8],
}

impl<'a> FloorMask<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let (dimensions, cells) = grid_header(bytes, "lot floor mask")?;
        if grid_length(dimensions, 1) != Some(cells.len()) {
            return Err(Error::Invalid("lot floor mask size"));
        }
        Ok(Self { dimensions, cells })
    }

    /// Basement masks use the same tile encoding, with zero layers permitted.
    pub fn parse_basement(bytes: &'a [u8]) -> Result<Self, Error> {
        let (dimensions, cells) = grid_header(bytes, "lot basement mask")?;
        let [width, depth, layers] = dimensions;
        let header_only = width != 0 && depth != 0 && layers == 0 && cells.is_empty();
        if !header_only && grid_length(dimensions, 1) != Some(cells.len()) {
            return Err(Error::Invalid("lot basement mask size"));
        }
        Ok(Self { dimensions, cells })
    }

    /// Tiles in X and Z followed by the layer count.
    pub fn dimensions(&self) -> [u32; 3] {
        self.dimensions
    }

    /// The low-nibble sector bits of a tile on a zero-based layer.
    pub fn sectors(&self, [x, z]: [i32; 2], layer: u32) -> Option<u8> {
        let [width, depth, layers] = self.dimensions;
        let [x, z] = [u32::try_from(x).ok()?, u32::try_from(z).ok()?];
        if x >= width || z >= depth || layer >= layers {
            return None;
        }
        let index = (layer as usize * width as usize + x as usize) * depth as usize + z as usize;
        self.cells.get(index).map(|cell| cell & 0x0F)
    }
}

/// Version-one floor pattern per sector: four little-endian u16 per cell,
/// entry `k` for sector `1 << k`, zero where no floor lies. The header
/// counts lattice vertices (tiles + 1) and layers; tiles index the cells
/// with those strides.
#[derive(Debug)]
pub struct FloorPatterns<'a> {
    dimensions: [u32; 3],
    cells: &'a [u8],
}

impl<'a> FloorPatterns<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let (dimensions, cells) = grid_header(bytes, "lot floor patterns")?;
        if grid_length(dimensions, 8) != Some(cells.len()) {
            return Err(Error::Invalid("lot floor pattern size"));
        }
        Ok(Self { dimensions, cells })
    }

    /// Vertex counts in X and Z followed by the layer count.
    pub fn dimensions(&self) -> [u32; 3] {
        self.dimensions
    }

    /// The pattern of one sector (`0..4`) of a tile on a zero-based layer.
    pub fn pattern(&self, [x, z]: [i32; 2], layer: u32, sector: usize) -> Option<u16> {
        let [width, depth, layers] = self.dimensions;
        let [x, z] = [u32::try_from(x).ok()?, u32::try_from(z).ok()?];
        if x >= width || z >= depth || layer >= layers || sector >= 4 {
            return None;
        }
        let index = ((layer as usize * width as usize + x as usize) * depth as usize + z as usize)
            * 8
            + sector * 2;
        let value = self.cells.get(index..)?.first_chunk()?;
        Some(u16::from_le_bytes(*value))
    }
}

#[cfg(test)]
mod floor_tests {
    use super::*;

    fn grid(dimensions: [u32; 3], cells: &[u8]) -> Vec<u8> {
        let mut bytes = 1_u32.to_le_bytes().to_vec();
        for value in dimensions {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(cells);
        bytes
    }

    #[test]
    fn deck_foundations_hold_four_sector_products_by_layer_x_z() {
        let mut cells = Vec::new();
        for value in 0_i32..2 * 3 * 2 * 4 {
            cells.extend((value - 1).to_le_bytes());
        }
        let bytes = grid([2, 3, 2], &cells);
        let layer = DeckFoundationLayer::parse(&bytes).unwrap();
        assert_eq!(layer.dimensions(), [2, 3, 2]);
        assert_eq!(layer.products([0, 0], 0), Some([-1, 0, 1, 2]));
        // Z is the fast axis inside a layer.
        assert_eq!(layer.products([0, 1], 0), Some([3, 4, 5, 6]));
        assert_eq!(layer.products([1, 2], 1), Some([43, 44, 45, 46]));
        assert_eq!(layer.products([2, 0], 0), None);
        assert_eq!(layer.products([0, -1], 0), None);
        assert!(DeckFoundationLayer::parse(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn floor_masks_keep_the_low_nibble_by_layer_x_z() {
        let bytes = grid([2, 1, 2], &[0xFF, 0x0F, 0xF0, 0x05]);
        let mask = FloorMask::parse(&bytes).unwrap();
        assert_eq!(mask.sectors([0, 0], 0), Some(0x0F));
        assert_eq!(mask.sectors([1, 0], 1), Some(0x05));
        assert_eq!(mask.sectors([0, 0], 1), Some(0));
        assert_eq!(mask.sectors([2, 0], 0), None);
        assert!(FloorMask::parse(&grid([2, 1, 2], &[0; 3])).is_err());
    }

    #[test]
    fn basement_masks_allow_no_layers_but_still_check_grid_size() {
        let empty = grid([2, 3, 0], &[]);
        let mask = FloorMask::parse_basement(&empty).unwrap();
        assert_eq!(mask.dimensions(), [2, 3, 0]);
        assert_eq!(mask.sectors([0, 0], 0), None);
        assert!(FloorMask::parse(&empty).is_err());
        for bad in [
            grid([0, 3, 0], &[]),
            grid([2, 0, 0], &[]),
            grid([2, 3, 0], &[1]),
            grid([2, 3, 1], &[0; 5]),
            grid([u32::MAX; 3], &[]),
        ] {
            assert!(FloorMask::parse_basement(&bad).is_err());
        }

        let bytes = grid([2, 3, 1], &[0, 1, 0, 0xf2, 0, 0]);
        let mask = FloorMask::parse_basement(&bytes).unwrap();
        assert_eq!(mask.sectors([0, 1], 0), Some(1));
        assert_eq!(mask.sectors([1, 0], 0), Some(2));
    }

    #[test]
    fn floor_patterns_index_tiles_with_vertex_strides() {
        let mut cells = vec![0_u8; 2 * 2 * 8];
        // Vertex grid 2×2, tile (1, 0): cell (1 * 2 + 0) * 8, sector 2.
        cells[16 + 4..16 + 6].copy_from_slice(&79_u16.to_le_bytes());
        let bytes = grid([2, 2, 1], &cells);
        let patterns = FloorPatterns::parse(&bytes).unwrap();
        assert_eq!(patterns.pattern([1, 0], 0, 2), Some(79));
        assert_eq!(patterns.pattern([1, 0], 0, 1), Some(0));
        assert_eq!(patterns.pattern([0, 0], 1, 0), None);
    }

    proptest::proptest! {
        #[test]
        fn floor_grids_never_panic(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..96)) {
            let _ = FloorMask::parse(&bytes);
            let _ = FloorMask::parse_basement(&bytes);
            let _ = FloorPatterns::parse(&bytes);
        }
    }
}
