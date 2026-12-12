//! Object footprint areas from FTPT resources.
//!
//! See `docs/formats/footprint.md` for the field layout.

use crate::rcol::{self, reader::Reader};

/// DBPF resource type of an object footprint.
pub const TYPE_ID: u32 = 0xd382_bf57;

/// Area flag bit that the game toggles to enable or disable an area.
pub const AREA_ENABLED: u32 = 0x4;

/// Failure to read a footprint resource.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The scenegraph container could not be read.
    #[error(transparent)]
    Rcol(#[from] rcol::Error),
    /// The FTPT block has an unsupported version.
    #[error("unsupported FTPT version {0}")]
    Version(u32),
    /// A field is inconsistent with the format.
    #[error("invalid {0}")]
    Invalid(&'static str),
}

/// One named polygon of a footprint.
#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    /// Name hash used by scripts to address the area.
    pub name: u32,
    /// Signed priority.
    pub priority: i8,
    /// Authored area flags; bit 2 (`AREA_ENABLED`) marks the area as active.
    pub flags: u32,
    /// Polygon vertices as object-local [X, Z] pairs.
    pub points: Vec<[f32; 2]>,
    /// Intersection permission mask.
    pub intersection: u32,
    /// Surface type mask.
    pub surface_type: u32,
    /// Additional mask stored from version 8.
    pub extra_mask: Option<u32>,
    /// Surface attribute mask.
    pub surface_attributes: u32,
    /// Level offset relative to the owning object.
    pub level_offset: i8,
    /// Height value stored from version 7.
    pub height: Option<f32>,
    /// Bounds in the order min X, min Z, max X, max Z.
    pub bounds: [f32; 4],
}

/// The footprint and slot areas of one FTPT block.
#[derive(Clone, Debug, PartialEq)]
pub struct Footprint {
    /// FTPT block version.
    pub version: u32,
    /// Placement and routing polygons in stored order.
    pub areas: Vec<Area>,
    /// Slot polygons in stored order.
    pub slots: Vec<Area>,
}

/// Reads the sole FTPT block of an RCOL footprint resource.
pub fn parse(input: &[u8]) -> Result<Footprint, Error> {
    let resource = rcol::parse(input)?;
    let mut blocks = resource
        .chunks
        .iter()
        .filter(|chunk| chunk.has_tag(b"FTPT"));
    let data = match (blocks.next(), blocks.next()) {
        (Some(block), None) => block.data,
        (Some(_), Some(_)) => return Err(Error::Invalid("duplicate FTPT block")),
        // Some resources leave the only directory range empty; the block follows the directory.
        (None, _) if resource.chunks.len() == 1 && resource.chunks[0].data.is_empty() => {
            let directory = 20 + 24 * resource.chunks.len() + 16 * resource.external.len();
            input.get(directory..).unwrap_or_default()
        }
        (None, _) => return Err(rcol::Error::Reference("FTPT block").into()),
    };
    let mut reader = Reader::tagged(data, b"FTPT", "FTPT block tag")?;
    let version = reader.word()?;
    if !(6..=9).contains(&version) {
        return Err(Error::Version(version));
    }
    let areas = read_areas(&mut reader, version)?;
    let slots = read_areas(&mut reader, version)?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("FTPT trailing data"));
    }
    Ok(Footprint {
        version,
        areas,
        slots,
    })
}

fn read_areas(reader: &mut Reader<'_>, version: u32) -> Result<Vec<Area>, Error> {
    let count = if version >= 9 {
        usize::from(u16::from_le_bytes(reader.array()?))
    } else {
        usize::from(reader.array::<1>()?[0])
    };
    // Each area needs at least 27 bytes, which bounds the allocation.
    if count > reader.remaining().len() / 27 {
        return Err(Error::Invalid("FTPT area count"));
    }
    let mut areas = Vec::with_capacity(count);
    for _ in 0..count {
        let name = reader.word()?;
        let [priority] = reader.array()?;
        let flags = reader.word()?;
        let [vertices] = reader.array()?;
        let mut points = Vec::with_capacity(usize::from(vertices));
        for _ in 0..vertices {
            points.push([float(reader)?, float(reader)?]);
        }
        let intersection = reader.word()?;
        let surface_type = reader.word()?;
        let extra_mask = (version >= 8).then(|| reader.word()).transpose()?;
        let surface_attributes = reader.word()?;
        let [level_offset] = reader.array()?;
        let height = (version >= 7).then(|| float(reader)).transpose()?;
        let bounds = [
            float(reader)?,
            float(reader)?,
            float(reader)?,
            float(reader)?,
        ];
        areas.push(Area {
            name,
            priority: priority as i8,
            flags,
            points,
            intersection,
            surface_type,
            extra_mask,
            surface_attributes,
            level_offset: level_offset as i8,
            height,
            bounds,
        });
    }
    Ok(areas)
}

fn float(reader: &mut Reader<'_>) -> Result<f32, Error> {
    let value = f32::from_le_bytes(reader.array()?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid("FTPT coordinate"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn area(bytes: &mut Vec<u8>, version: u32, name: u32, flags: u32) {
        bytes.extend_from_slice(&name.to_le_bytes());
        bytes.push(0xfe);
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.push(2);
        for value in [-0.5f32, 0.25, 1.0, 0.75] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for word in [0x11u32, 0x22] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        if version >= 8 {
            bytes.extend_from_slice(&0x33u32.to_le_bytes());
        }
        bytes.extend_from_slice(&0x44u32.to_le_bytes());
        bytes.push(0xff);
        if version >= 7 {
            bytes.extend_from_slice(&1.5f32.to_le_bytes());
        }
        for value in [-0.5f32, 0.25, 1.0, 0.75] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }

    fn block(version: u32, areas: &[(u32, u32)], slots: &[(u32, u32)]) -> Vec<u8> {
        let mut bytes = b"FTPT".to_vec();
        bytes.extend_from_slice(&version.to_le_bytes());
        for list in [areas, slots] {
            if version >= 9 {
                bytes.extend_from_slice(&(list.len() as u16).to_le_bytes());
            } else {
                bytes.push(list.len() as u8);
            }
            for &(name, flags) in list {
                area(&mut bytes, version, name, flags);
            }
        }
        bytes
    }

    fn rcol(chunk: &[u8], empty_range: bool) -> Vec<u8> {
        let (offset, length) = if empty_range {
            (0, 0)
        } else {
            (44, chunk.len() as u32)
        };
        let mut bytes = Vec::new();
        for word in [3, 1, 0, 0, 1, 1, 0, TYPE_ID, 0, offset, length] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(chunk);
        bytes
    }

    #[test]
    fn reads_every_supported_version_in_stored_order() -> Result<(), Error> {
        for version in 6..=9 {
            let input = rcol(&block(version, &[(7, 0x6), (8, 0x2)], &[(9, 0x4)]), false);
            let footprint = parse(&input)?;
            assert_eq!(footprint.version, version);
            let names: Vec<_> = footprint
                .areas
                .iter()
                .map(|area| (area.name, area.flags))
                .collect();
            assert_eq!(names, [(7, 0x6), (8, 0x2)]);
            assert_eq!(footprint.slots[0].name, 9);
            let first = &footprint.areas[0];
            assert_eq!(first.priority, -2);
            assert_eq!(first.level_offset, -1);
            assert_eq!(first.points, [[-0.5, 0.25], [1.0, 0.75]]);
            assert_eq!(first.bounds, [-0.5, 0.25, 1.0, 0.75]);
            assert_eq!((first.intersection, first.surface_type), (0x11, 0x22));
            assert_eq!(first.surface_attributes, 0x44);
            assert_eq!(first.extra_mask, (version >= 8).then_some(0x33));
            assert_eq!(first.height, (version >= 7).then_some(1.5));
        }
        Ok(())
    }

    #[test]
    fn reads_a_block_that_follows_an_empty_directory_range() -> Result<(), Error> {
        let footprint = parse(&rcol(&block(9, &[(5, 0x4)], &[]), true))?;
        assert_eq!(footprint.areas.len(), 1);
        assert!(footprint.slots.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_unknown_versions_trailing_bytes_and_inflated_counts() {
        assert!(matches!(
            parse(&rcol(&block(10, &[], &[]), false)),
            Err(Error::Version(10))
        ));
        let mut trailing = block(8, &[], &[]);
        trailing.push(0);
        assert!(parse(&rcol(&trailing, false)).is_err());
        let mut inflated = block(9, &[], &[]);
        inflated[8..10].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(matches!(
            parse(&rcol(&inflated, false)),
            Err(Error::Invalid("FTPT area count"))
        ));
    }

    proptest! {
        #[test]
        fn arbitrary_blocks_never_panic(chunk in proptest::collection::vec(any::<u8>(), 0..256)) {
            let mut tagged = b"FTPT".to_vec();
            tagged.extend_from_slice(&chunk);
            let _ = parse(&rcol(&tagged, false));
            let _ = parse(&rcol(&chunk, true));
        }
    }
}
