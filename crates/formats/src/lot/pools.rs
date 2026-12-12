//! Version-one table of curved pool edges, stored without record padding.

use oh_dbpf::Tgi;

use super::{Error, Reader};

const TABLE: &str = "curved pool edges";
const RECORD_SIZE: usize = 27;

/// Pool boundary resource attached to one lot.
pub fn resource_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: 0x0A38_8C4F,
        group: 0,
        instance: lot_id,
    }
}

/// A quarter ellipse in the local XZ axes of the lot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve {
    /// Corner from which width and depth are measured before rotation.
    pub anchor: [f32; 2],
    /// Level of the foundation, one below the water surface.
    pub base_level: i32,
    /// Width and depth in whole tiles.
    pub size: [u32; 2],
    /// Clockwise eighth turns, limited to the four cardinal axes.
    pub direction: u32,
    /// Index into the lot resource key table.
    pub key_index: u16,
    /// True for the inside of an ellipse centred on the anchor, false for
    /// the outside of one centred on the diagonally opposite corner.
    pub interior: bool,
}

/// Reads the whole table. Check the record count against the payload before
/// allocating, including on a 32-bit host.
pub fn parse(bytes: &[u8]) -> Result<Vec<Curve>, Error> {
    let mut reader = Reader::new(bytes, TABLE);
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: TABLE,
            version,
        });
    }
    let count = reader.count()?;
    if count.checked_mul(RECORD_SIZE) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("curved pool table length"));
    }
    let mut curves = Vec::with_capacity(count);
    for _ in 0..count {
        let anchor = [
            f32::from_bits(reader.word()?),
            f32::from_bits(reader.word()?),
        ];
        let base_level = reader.word()? as i32;
        let size = [reader.word()?, reader.word()?];
        let direction = reader.word()?;
        let key_index = u16::from_le_bytes(reader.array()?);
        let [interior] = reader.array()?;
        if !anchor.into_iter().all(f32::is_finite)
            || size.contains(&0)
            || !matches!(direction, 0 | 2 | 4 | 6)
        {
            return Err(Error::Invalid("curved pool geometry"));
        }
        curves.push(Curve {
            anchor,
            base_level,
            size,
            direction,
            key_index,
            interior: interior != 0,
        });
    }
    Ok(curves)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Vec<u8> {
        let mut bytes = [1_u32, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        for direction in [0_u32, 6] {
            bytes.extend(1.25f32.to_le_bytes());
            bytes.extend(3.5f32.to_le_bytes());
            bytes.extend((-2_i32).to_le_bytes());
            bytes.extend(2_u32.to_le_bytes());
            bytes.extend(5_u32.to_le_bytes());
            bytes.extend(direction.to_le_bytes());
            bytes.extend(0x3502_u16.to_le_bytes());
            bytes.push(u8::from(direction == 0));
        }
        bytes
    }

    #[test]
    fn lot_key_and_unaligned_records_preserve_the_orientation_and_side() {
        let key = resource_key(0x0100_0020_9876_3210);
        assert_eq!(key.type_id, 0x0a38_8c4f);
        assert_eq!(key.group, 0);
        assert_eq!(key.instance, 0x0100_0020_9876_3210);
        let curves = parse(&table()).unwrap();
        assert_eq!(curves.len(), 2);
        assert_eq!(curves[0].base_level, -2);
        assert_eq!(curves[0].size, [2, 5]);
        assert!(curves[0].interior);
        assert_eq!(curves[1].anchor, [1.25, 3.5]);
        assert_eq!(curves[1].direction, 6);
        assert_eq!(curves[1].key_index, 0x3502);
        assert!(!curves[1].interior);
        assert!(parse(&[1, 0, 0, 0, 0, 0, 0, 0]).unwrap().is_empty());
    }

    #[test]
    #[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the Aurora Skies P01 save"]
    fn saved_pool_edges_match_the_lot_tables_in_aurora_skies() {
        let package =
            oh_dbpf::Package::open(std::env::var_os("OPENHOOD_SAVED_LOT_NHD").unwrap()).unwrap();
        let mut sizes = Vec::new();
        let mut empty = 0;
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == resource_key(0).type_id)
        {
            assert_eq!(entry.tgi, resource_key(entry.tgi.instance));
            let records = parse(&package.read(entry).unwrap()).unwrap();
            if records.is_empty() {
                empty += 1;
            } else {
                assert!(records.iter().all(|r| r.base_level == -1));
                sizes.push(records.len());
            }
        }
        sizes.sort_unstable();
        assert_eq!(empty, 78);
        assert_eq!(sizes, [2, 4, 4, 8, 8, 31]);
    }

    #[test]
    fn invalid_version_count_record_size_or_direction_cannot_create_geometry() {
        let mut bytes = table();
        for n in 0..bytes.len() {
            assert!(parse(&bytes[..n]).is_err());
        }
        bytes.push(0);
        assert!(parse(&bytes).is_err());
        bytes.pop();
        bytes[0] = 2;
        assert!(matches!(
            parse(&bytes),
            Err(Error::Version { version: 2, .. })
        ));
        bytes[0] = 1;
        bytes[28] = 1;
        assert!(parse(&bytes).is_err());
        bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&bytes).is_err());
    }
}
