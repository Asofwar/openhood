//! Saved lot room IDs in the standard room definition.

use oh_dbpf::Tgi;

use super::{Error, Reader};

/// Identifies the standard room grid of an ordinary lot.
pub fn resource_key(lot_id: u64) -> Tgi {
    definition_key(lot_id, 0)
}

/// Identifies the grid for one of the four original eRoomDefinition values.
/// The native room-at-position query selects definition 2 for invalid values.
pub fn definition_key(lot_id: u64, definition: i32) -> Tgi {
    let group = match definition {
        0 => 0x002E_7B0E,
        1 => 0x002E_7CF1,
        PLATFORM => 0x002E_7CF3,
        _ => 0x002E_7CF0,
    };
    Tgi {
        type_id: 0xB125_533A,
        group,
        instance: lot_id,
    }
}

/// The definition of platform rooms, the newest of the four.
pub const PLATFORM: i32 = 3;

/// The first version of the room manager that has a grid of [`PLATFORM`] rooms.
const FIRST_WITH_PLATFORMS: u16 = 11;

/// The grid of [`PLATFORM`] rooms that the engine makes for a lot of an earlier
/// version, which has none: room 0 everywhere. `None` if the room manager,
/// whose lists have the version, is of a later one.
pub fn platforms_of_old_lot(classification: &[u8], dimensions: [u32; 3]) -> Option<Vec<u8>> {
    let version = u16::from_le_bytes(*classification.first_chunk()?);
    if version >= FIRST_WITH_PLATFORMS {
        return None;
    }
    let cells = dimensions
        .iter()
        .try_fold(8usize, |size, &n| size.checked_mul(n as usize))?;
    let mut grid = vec![0; cells.checked_add(16)?];
    let header = [1, dimensions[0], dimensions[1], dimensions[2]];
    for (field, value) in grid.chunks_exact_mut(4).zip(header) {
        field.copy_from_slice(&value.to_le_bytes());
    }
    Some(grid)
}

/// The definition that gives an object's Location its room. Scripts name
/// rooms by the same definition when they limit the goals of a route.
pub const LOCATION: i32 = 2;

/// Identifies the grid of the [`LOCATION`] definition.
pub fn location_key(lot_id: u64) -> Tgi {
    definition_key(lot_id, LOCATION)
}

/// Identifies the companion room grid used to decide whether to scan higher levels.
pub fn upper_scan_key(lot_id: u64) -> Tgi {
    definition_key(lot_id, 1)
}

/// Identifies the two room classification lists serialized by the lot room manager.
pub fn classification_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0x0551_2255,
        group: 0x0051_22C9,
        instance: lot_id,
    }
}

/// Serialized room IDs the fast outside check treats as exterior.
#[derive(Debug)]
pub struct ExteriorRooms {
    rooms: Vec<i16>,
}

impl ExteriorRooms {
    /// Reads both classification lists and retains the first one. A world of
    /// the base game has version 9, a saved game version 13. The lists are the
    /// same in both. Before version 8 the engine works the rooms out anew.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let mut reader = Reader::new(bytes, "room classification");
        let version = u16::from_le_bytes(reader.array()?);
        if !(8..=13).contains(&version) {
            return Err(Error::Version {
                kind: "room classification",
                version: u32::from(version),
            });
        }
        let count = reader.count()?;
        if count > reader.remaining().len() / 2 {
            return Err(Error::Invalid("exterior room count"));
        }
        let rooms = (0..count)
            .map(|_| reader.array().map(i16::from_le_bytes))
            .collect::<Result<Vec<_>, _>>()?;
        if rooms.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(Error::Invalid("exterior room order"));
        }
        let second_count = reader.count()?;
        if second_count.checked_mul(2) != Some(reader.remaining().len()) {
            return Err(Error::Invalid("second room classification count"));
        }
        Ok(Self { rooms })
    }

    /// Returns the original fast outside classification for this room ID.
    pub fn contains(&self, room: i16) -> bool {
        room == 0 || self.rooms.binary_search(&room).is_ok()
    }
}

/// Version-one room grid with four signed IDs per cell.
#[derive(Debug)]
pub struct RoomGrid<'a> {
    dimensions: [u32; 3],
    cells: &'a [u8],
}

impl RoomGrid<'_> {
    /// Dimensions in the order X, Z, level count.
    pub fn dimensions(&self) -> [u32; 3] {
        self.dimensions
    }

    /// Selects one sector of the cell at the given lot-local X/Z and zero-based layer.
    pub fn room(&self, [x, z]: [f32; 2], layer: u32) -> Option<i16> {
        let [width, depth, layers] = self.dimensions;
        if !(0.0..width as f32).contains(&x) || !(0.0..depth as f32).contains(&z) || layer >= layers
        {
            return None;
        }
        let [cell_x, cell_z] = [x.floor(), z.floor()];
        let [dx, dz] = [x - cell_x, z - cell_z];
        let sector = match (dx > dz, 1.0 - dx > dz) {
            (true, true) => 0,
            (true, false) => 1,
            (false, false) => 2,
            (false, true) => 3,
        };
        self.room_in_sector([cell_x as i32, cell_z as i32], layer, sector)
    }

    /// Area in tiles that `room` covers on a zero-based layer: each of the
    /// four triangular sectors of a tile counts a quarter.
    pub fn area(&self, room: i16, layer: u32) -> f32 {
        let [width, depth, layers] = self.dimensions;
        if layer >= layers {
            return 0.;
        }
        let tile = 8 * width as usize * depth as usize;
        let start = layer as usize * tile;
        let Some(cells) = self.cells.get(start..start + tile) else {
            return 0.;
        };
        let sectors = cells
            .chunks_exact(2)
            .filter(|pair| i16::from_le_bytes([pair[0], pair[1]]) == room)
            .count();
        sectors as f32 / 4.
    }

    /// Reads one directed sector of an integer tile on a zero-based layer.
    pub fn room_in_sector(&self, [x, z]: [i32; 2], layer: u32, sector: usize) -> Option<i16> {
        let [width, depth, layers] = self.dimensions;
        let [x, z] = [u32::try_from(x).ok()?, u32::try_from(z).ok()?];
        if x >= width || z >= depth || layer >= layers || sector >= 4 {
            return None;
        }
        let index = ((layer as usize * width as usize + x as usize) * depth as usize + z as usize)
            * 8
            + sector * 2;
        let value = self.cells.get(index..)?.first_chunk()?;
        Some(i16::from_le_bytes(*value))
    }
}

/// Verifies the grid header, dimensions and complete cell array.
pub fn parse(bytes: &[u8]) -> Result<RoomGrid<'_>, Error> {
    let mut reader = Reader::new(bytes, "lot room grid");
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: "lot room grid",
            version,
        });
    }
    let dimensions = [reader.word()?, reader.word()?, reader.word()?];
    let length = dimensions
        .into_iter()
        .try_fold(8usize, |length, count| length.checked_mul(count as usize))
        .filter(|&length| length != 0)
        .ok_or(Error::Invalid("lot room grid dimensions"))?;
    let cells = reader.remaining();
    if cells.len() != length {
        return Err(Error::Invalid("lot room grid length"));
    }
    Ok(RoomGrid { dimensions, cells })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fixture() -> Vec<u8> {
        let mut bytes = Vec::new();
        for field in [1_u32, 2, 3, 2] {
            bytes.extend(field.to_le_bytes());
        }
        for room in -1_i16..47 {
            bytes.extend(room.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn area_counts_quarter_tiles_of_one_room_on_one_level() {
        let mut bytes = Vec::new();
        for field in [1_u32, 2, 2, 2] {
            bytes.extend(field.to_le_bytes());
        }
        // Level 0: three full tiles of room 5 and half a tile of it.
        let level0 = [5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 0, 0];
        let level1 = [5; 16];
        for room in level0.into_iter().chain(level1) {
            bytes.extend(i16::to_le_bytes(room));
        }
        let grid = parse(&bytes).unwrap();
        assert_eq!(grid.area(5, 0), 3.5);
        assert_eq!(grid.area(5, 1), 4.);
        assert_eq!(grid.area(7, 0), 0.);
        assert_eq!(grid.area(5, 2), 0.);
    }

    #[test]
    fn selects_level_x_z_and_sector_in_saved_order() {
        let bytes = fixture();
        let grid = parse(&bytes).unwrap();
        assert_eq!(grid.dimensions(), [2, 3, 2]);
        assert_eq!(grid.room([0.5, 0.25], 0), Some(-1));
        assert_eq!(grid.room([1.75, 2.5], 1), Some(44));
        assert_eq!(grid.room([1.5, 2.75], 1), Some(45));
        assert_eq!(grid.room([1.1, 2.25], 1), Some(46));
        assert_eq!(grid.room([2.0, 0.0], 0), None);
        assert_eq!(grid.room([-0.1, 0.0], 0), None);
        assert_eq!(grid.room([0.0, 0.0], 2), None);
    }

    #[test]
    fn a_lot_of_an_earlier_version_has_room_zero_in_the_platform_grid() {
        for version in [9_u16, 10] {
            let bytes = platforms_of_old_lot(&version.to_le_bytes(), [2, 3, 4]).unwrap();
            let grid = parse(&bytes).unwrap();
            assert_eq!(grid.dimensions(), [2, 3, 4]);
            assert_eq!(grid.room_in_sector([1, 2], 3, 3), Some(0));
            assert_eq!(grid.room_in_sector([2, 2], 3, 3), None);
        }
        for version in [11_u16, 13] {
            assert!(platforms_of_old_lot(&version.to_le_bytes(), [2, 3, 4]).is_none());
        }
        assert!(platforms_of_old_lot(&[9], [2, 3, 4]).is_none());
    }

    #[test]
    fn rejects_invalid_header_and_body_sizes() {
        let mut bytes = fixture();
        assert!(parse(&bytes[..bytes.len() - 1]).is_err());
        bytes.push(0);
        assert!(parse(&bytes).is_err());
        bytes[0] = 2;
        assert!(parse(&bytes[..16]).is_err());
        bytes[0] = 1;
        bytes[4..16].fill(0xff);
        assert!(parse(&bytes[..16]).is_err());
    }

    #[test]
    fn uses_the_first_sorted_classification_list() {
        let mut bytes = 13_u16.to_le_bytes().to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(1_i16.to_le_bytes());
        bytes.extend(17_i16.to_le_bytes());
        bytes.extend(1_u32.to_le_bytes());
        bytes.extend(20_i16.to_le_bytes());
        let outside = ExteriorRooms::parse(&bytes).unwrap();
        assert!(outside.contains(0));
        assert!(outside.contains(17));
        assert!(!outside.contains(20));
        assert!(ExteriorRooms::parse(&bytes[..bytes.len() - 1]).is_err());

        // The worlds of the base game were written by an earlier version.
        bytes[0] = 9;
        let outside = ExteriorRooms::parse(&bytes).unwrap();
        assert!(outside.contains(17) && !outside.contains(20));
        for other in [7, 14] {
            bytes[0] = other;
            assert!(ExteriorRooms::parse(&bytes).is_err());
        }
    }

    proptest! {
        #[test]
        fn arbitrary_room_data_does_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
            let _ = parse(&bytes);
            let _ = ExteriorRooms::parse(&bytes);
        }
    }
}
