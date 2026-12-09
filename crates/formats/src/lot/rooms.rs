//! Saved lot room IDs in the standard room definition.

use oh_dbpf::Tgi;

use super::{Error, Reader};

/// Identifies the standard room grid of an ordinary lot.
pub fn resource_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0xB125_533A,
        group: 0x002E_7B0E,
        instance: lot_id,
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
        let index = ((layer as usize * width as usize + cell_x as usize) * depth as usize
            + cell_z as usize)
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

    proptest! {
        #[test]
        fn arbitrary_room_data_does_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
            let _ = parse(&bytes);
        }
    }
}
