use super::{grid, grid_index, table, Error, Reader};

/// The room grid group associated with the lot wall graph used in the viewer.
pub const GROUP: u32 = 0x002E_7B0E;

/// The group of the companion Room Index resource.
pub const INDEX_GROUP: u32 = 0x0051_22C9;

/// Four room labels per lot cell, stored with Z varying fastest within a level.
#[derive(Debug)]
pub struct RoomGrid<'a> {
    pub size: [u32; 2],
    pub levels: u32,
    bytes: &'a [u8],
}

impl RoomGrid<'_> {
    /// Returns the labels in stored order. A cell may have multiple distinct labels.
    pub fn cell(&self, level: u32, x: u32, z: u32) -> Option<[u16; 4]> {
        let offset = grid_index(self.size, self.levels, level, x, z)?.checked_mul(8)?;
        let &[a, b, c, d, e, f, g, h] = self.bytes.get(offset..)?.first_chunk()?;
        Some([
            u16::from_le_bytes([a, b]),
            u16::from_le_bytes([c, d]),
            u16::from_le_bytes([e, f]),
            u16::from_le_bytes([g, h]),
        ])
    }
}

/// Reads the version-one room grid without copying the cell data.
pub fn parse(bytes: &[u8]) -> Result<RoomGrid<'_>, Error> {
    let (size, levels, bytes) = grid(bytes, 8, "lot room grid")?;
    Ok(RoomGrid {
        size,
        levels,
        bytes,
    })
}

/// The two room label lists stored in a lot's Room Index.
#[derive(Debug)]
pub struct RoomIndex {
    /// Exterior room labels, including the default exterior label zero.
    pub exterior: Vec<u16>,
    /// Nonzero labels present in more than three distinct lot cells, including exterior rooms of that size.
    pub large: Vec<u16>,
}

/// Reads both label lists from a Room Index in stored order.
///
/// TS3W reads the two lists from version 7 on (`0xB53751`); older indexes
/// hold none and the native loader rebuilds them.
pub fn parse_index(bytes: &[u8]) -> Result<RoomIndex, Error> {
    let mut reader = Reader::new(bytes, "lot room index");
    let version = u16::from_le_bytes(reader.array()?);
    if version < 7 {
        return Err(Error::Version {
            kind: "lot room index",
            version: u32::from(version),
        });
    }
    let exterior = table(&mut reader, 2, "lot room index exterior label count")?;
    let large = table(&mut reader, 2, "lot room index large room label count")?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("lot room index trailing bytes"));
    }
    Ok(RoomIndex {
        exterior: read_labels(exterior)?,
        large: read_labels(large)?,
    })
}

fn read_labels(mut labels: Reader<'_>) -> Result<Vec<u16>, Error> {
    let mut result = Vec::with_capacity(labels.remaining().len() / 2);
    while !labels.remaining().is_empty() {
        result.push(u16::from_le_bytes(labels.array()?));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_all_four_room_ids_in_z_fastest_order() {
        let mut bytes: Vec<_> = [1u32, 2, 3, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.extend((0..48u16).flat_map(u16::to_le_bytes));

        let grid = parse(&bytes).unwrap();
        assert_eq!(grid.size, [2, 3]);
        assert_eq!(grid.levels, 2);
        assert_eq!(grid.cell(0, 0, 1), Some([4, 5, 6, 7]));
        assert_eq!(grid.cell(1, 1, 0), Some([36, 37, 38, 39]));
        assert_eq!(grid.cell(1, 1, 2), Some([44, 45, 46, 47]));
        assert_eq!(grid.cell(0, 0, 3), None);
        assert_eq!(grid.cell(0, 2, 0), None);
        assert_eq!(grid.cell(2, 0, 0), None);
        assert!(parse(&bytes[..bytes.len() - 1]).is_err());
        bytes.push(0);
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn reads_the_room_index_in_stored_order() {
        let bytes = [9, 0, 1, 0, 0, 0, 0, 0, 3, 0, 0, 0, 5, 0, 1, 0, 7, 0];
        let index = parse_index(&bytes).unwrap();
        assert_eq!(index.exterior, [0]);
        assert_eq!(index.large, [5, 1, 7]);
        assert!(parse_index(&bytes[..bytes.len() - 1]).is_err());
        let mut wrong_count = bytes;
        wrong_count[8] = 2;
        assert!(parse_index(&wrong_count).is_err());
        let mut saved = bytes;
        saved[0] = 13;
        let saved = parse_index(&saved).unwrap();
        assert_eq!((saved.exterior, saved.large), (index.exterior, index.large));
        // TS3W reads both lists for every version from 7 on (`0xB53751`), so world (9)
        // and save (13) versions as well as 8, 10, 12 and 14 share the layout.
        for version in [7, 8, 10, 12, 14] {
            let mut later = bytes;
            later[0] = version;
            assert_eq!(parse_index(&later).unwrap().large, [5, 1, 7]);
        }
        let mut old = bytes;
        old[0] = 6;
        assert!(parse_index(&old).is_err());
    }

    #[test]
    fn reads_both_lists_with_multiple_entries() {
        let bytes = [9, 0, 2, 0, 0, 0, 9, 0, 0, 0, 2, 0, 0, 0, 9, 0, 3, 0];
        let index = parse_index(&bytes).unwrap();
        assert_eq!(index.exterior, [9, 0]);
        assert_eq!(index.large, [9, 3]);
        for end in 0..bytes.len() {
            assert!(parse_index(&bytes[..end]).is_err());
        }

        for offset in [2, 10] {
            let mut oversized = bytes;
            oversized[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            assert!(parse_index(&oversized).is_err());
        }
    }
}
