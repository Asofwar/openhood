//! Ponds dug on an ordinary lot.
//!
//! A lot keeps its ponds apart from the world's: a vertex grid names the pond
//! at each lattice vertex, and a record list gives each pond's water level,
//! frame and representative point. Neither feeds the world pond queries.

use oh_dbpf::Tgi;
use thiserror::Error;

/// Resource type of the lot's compressed 16-bit grids.
pub const GRID_TYPE: u32 = 0x06DC_847E;
/// Group of the lot pond grid.
pub const POND_GRID_GROUP: u32 = 0x00C2_67B3;
/// Group read when the pond grid is missing from [`POND_GRID_GROUP`].
pub const POND_GRID_FALLBACK_GROUP: u32 = 0x0DC2_67B3;
/// Resource type of the lot pond records, at group zero.
pub const RECORDS_TYPE: u32 = 0x0DC1_E525;

/// Identifies the lot pond grid in its usual group.
pub fn pond_grid_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: GRID_TYPE,
        group: POND_GRID_GROUP,
        instance: lot_id,
    }
}

/// Identifies the lot pond records.
pub fn pond_records_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: RECORDS_TYPE,
        group: 0,
        instance: lot_id,
    }
}

/// Failure to decode lot pond data.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum PondError {
    #[error("truncated {0}")]
    Truncated(&'static str),
    #[error("unsupported {kind} version {version}")]
    Version { kind: &'static str, version: u32 },
    #[error("invalid {0}")]
    Invalid(&'static str),
}

fn word(bytes: &[u8], offset: usize, kind: &'static str) -> Result<[u8; 4], PondError> {
    bytes
        .get(offset..)
        .and_then(|rest| rest.get(..4))
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(PondError::Truncated(kind))
}

/// A 16-bit value per lattice vertex, stored in blocks of 4 by 4 vertices.
///
/// Layout after the version (u32, 1): width, height and table length as
/// u32, then one u16 descriptor per block, one u16 uniform value per block
/// and the u16 table. Blocks run along X first. A descriptor with bit 15
/// set marks a uniform block that takes its value from the second array;
/// otherwise it numbers a run of 16 table values, four per row along Z.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockGrid {
    width: u32,
    height: u32,
    descriptors: Vec<u16>,
    uniform: Vec<u16>,
    table: Vec<u16>,
}

const GRID: &str = "lot block grid";

impl BlockGrid {
    /// Reads a whole grid; the resource must end with the table.
    pub fn parse(bytes: &[u8]) -> Result<Self, PondError> {
        let version = u32::from_le_bytes(word(bytes, 0, GRID)?);
        if version != 1 {
            return Err(PondError::Version {
                kind: GRID,
                version,
            });
        }
        let [width, height, table] = [4, 8, 12].map(|offset| word(bytes, offset, GRID));
        let (width, height, table) = (
            u32::from_le_bytes(width?),
            u32::from_le_bytes(height?),
            u32::from_le_bytes(table?) as usize,
        );
        let blocks = (width.div_ceil(4) as usize)
            .checked_mul(height.div_ceil(4) as usize)
            .ok_or(PondError::Invalid(GRID))?;
        let values = blocks
            .checked_mul(2)
            .and_then(|count| count.checked_add(table))
            .ok_or(PondError::Invalid(GRID))?;
        let body = &bytes[16.min(bytes.len())..];
        if values.checked_mul(2) != Some(body.len()) {
            return Err(if values.saturating_mul(2) > body.len() {
                PondError::Truncated(GRID)
            } else {
                PondError::Invalid(GRID)
            });
        }
        let mut values = body
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
        let descriptors: Vec<u16> = values.by_ref().take(blocks).collect();
        let uniform: Vec<u16> = values.by_ref().take(blocks).collect();
        let table: Vec<u16> = values.collect();
        Ok(Self {
            width,
            height,
            descriptors,
            uniform,
            table,
        })
    }

    /// Vertices along X and Z.
    pub fn dimensions(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    /// The value at a vertex, or `None` outside the grid or where a block
    /// points past the table.
    pub fn value(&self, [x, z]: [u32; 2]) -> Option<u16> {
        if x >= self.width || z >= self.height {
            return None;
        }
        let block = (z >> 2) as usize * self.width.div_ceil(4) as usize + (x >> 2) as usize;
        let descriptor = *self.descriptors.get(block)?;
        if descriptor & 0x8000 != 0 {
            return self.uniform.get(block).copied();
        }
        let index = usize::from(descriptor) * 16 + (z & 3) as usize * 4 + (x & 3) as usize;
        self.table.get(index).copied()
    }
}

/// One pond of a lot, a 76-byte record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LotPond {
    /// Vertex the pond was dug from.
    pub seed: [i32; 2],
    /// The pond's id, as the vertex grid names it.
    pub id: u32,
    /// Vertex count of the pond plus one.
    pub count: u32,
    pub reserved: u32,
    /// World height of the water surface.
    pub water_level: f32,
    /// Vertex frame of the pond: minimum X, minimum Z, maximum X, maximum Z.
    pub frame: [i32; 4],
    /// An inner rectangle in the same order.
    pub inner: [i32; 4],
    /// The object that stands for the pond.
    pub object: u64,
    /// Representative world position.
    pub position: [f32; 3],
}

const RECORDS: &str = "lot pond records";
const RECORD_SIZE: usize = 76;

/// Reads the version (u32, 1), the record count and the records.
pub fn parse_records(bytes: &[u8]) -> Result<Vec<LotPond>, PondError> {
    let version = u32::from_le_bytes(word(bytes, 0, RECORDS)?);
    if version != 1 {
        return Err(PondError::Version {
            kind: RECORDS,
            version,
        });
    }
    let count = u32::from_le_bytes(word(bytes, 4, RECORDS)?) as usize;
    let body = &bytes[8..];
    if count.checked_mul(RECORD_SIZE) != Some(body.len()) {
        return Err(if count.saturating_mul(RECORD_SIZE) > body.len() {
            PondError::Truncated(RECORDS)
        } else {
            PondError::Invalid(RECORDS)
        });
    }
    Ok(body
        .chunks_exact(RECORD_SIZE)
        .map(|record| {
            let at = |index: usize| {
                let mut word = [0; 4];
                word.copy_from_slice(&record[index * 4..index * 4 + 4]);
                word
            };
            let int = |index| i32::from_le_bytes(at(index));
            let float = |index| f32::from_le_bytes(at(index));
            let mut object = [0; 8];
            object.copy_from_slice(&record[56..64]);
            LotPond {
                seed: [int(0), int(1)],
                id: u32::from_le_bytes(at(2)),
                count: u32::from_le_bytes(at(3)),
                reserved: u32::from_le_bytes(at(4)),
                water_level: float(5),
                frame: [int(6), int(7), int(8), int(9)],
                inner: [int(10), int(11), int(12), int(13)],
                object: u64::from_le_bytes(object),
                position: [float(16), float(17), float(18)],
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A 6 by 5 vertex grid: two blocks along X, two along Z. Block 0 uses
    /// table run 1, the others are uniform.
    fn grid() -> Vec<u8> {
        let mut bytes = Vec::new();
        for value in [1_u32, 6, 5, 32] {
            bytes.extend(value.to_le_bytes());
        }
        for value in [1_u16, 0x8000, 0x8000, 0x8000] {
            bytes.extend(value.to_le_bytes());
        }
        for value in [0_u16, 2, 3, 4] {
            bytes.extend(value.to_le_bytes());
        }
        for value in 0..32_u16 {
            bytes.extend((100 + value).to_le_bytes());
        }
        bytes
    }

    #[test]
    fn grid_values_come_from_the_table_or_the_uniform_block() {
        let grid = BlockGrid::parse(&grid()).unwrap();
        assert_eq!(grid.dimensions(), [6, 5]);
        assert_eq!(grid.value([0, 0]), Some(116));
        assert_eq!(grid.value([3, 2]), Some(116 + 2 * 4 + 3));
        assert_eq!(grid.value([5, 0]), Some(2));
        assert_eq!(grid.value([0, 4]), Some(3));
        assert_eq!(grid.value([5, 4]), Some(4));
        assert_eq!(grid.value([6, 0]), None);
        assert_eq!(grid.value([0, 5]), None);
    }

    #[test]
    fn grid_size_must_match_the_header() {
        let bytes = grid();
        assert_eq!(
            BlockGrid::parse(&bytes[..bytes.len() - 2]),
            Err(PondError::Truncated(GRID))
        );
        let mut longer = bytes.clone();
        longer.extend([0, 0]);
        assert_eq!(BlockGrid::parse(&longer), Err(PondError::Invalid(GRID)));
        let mut version = bytes;
        version[0] = 2;
        assert!(matches!(
            BlockGrid::parse(&version),
            Err(PondError::Version { version: 2, .. })
        ));
    }

    fn record() -> Vec<u8> {
        let mut bytes = Vec::new();
        for value in [3_i32, 4, 7, 12, 0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(31.5_f32.to_le_bytes());
        for value in [1_i32, 2, 9, 10, 3, 4, 8, 9] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(0x1234_5678_9ABC_DEF0_u64.to_le_bytes());
        for value in [5.5_f32, 31.5, 6.5] {
            bytes.extend(value.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn records_hold_level_frames_object_and_position() {
        let mut bytes = 1_u32.to_le_bytes().to_vec();
        bytes.extend(1_u32.to_le_bytes());
        bytes.extend(record());
        assert_eq!(
            parse_records(&bytes),
            Ok(vec![LotPond {
                seed: [3, 4],
                id: 7,
                count: 12,
                reserved: 0,
                water_level: 31.5,
                frame: [1, 2, 9, 10],
                inner: [3, 4, 8, 9],
                object: 0x1234_5678_9ABC_DEF0,
                position: [5.5, 31.5, 6.5],
            }])
        );
        assert_eq!(
            parse_records(&bytes[..bytes.len() - 1]),
            Err(PondError::Truncated(RECORDS))
        );
        bytes.push(0);
        assert_eq!(parse_records(&bytes), Err(PondError::Invalid(RECORDS)));
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
            if let Ok(grid) = BlockGrid::parse(&bytes) {
                let [width, height] = grid.dimensions();
                let _ = grid.value([width.saturating_sub(1), height.saturating_sub(1)]);
            }
            let _ = parse_records(&bytes);
        }

        #[test]
        fn mutated_grids_never_panic(index in 0_usize..120, value in any::<u8>(), x in 0_u32..8, z in 0_u32..8) {
            let mut bytes = grid();
            if let Some(byte) = bytes.get_mut(index) {
                *byte = value;
            }
            if let Ok(grid) = BlockGrid::parse(&bytes) {
                let _ = grid.value([x, z]);
            }
        }
    }
}
