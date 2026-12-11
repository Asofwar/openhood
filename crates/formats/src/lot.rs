use std::collections::BTreeMap;

use oh_dbpf::Tgi;

use crate::{
    rcol::{self, reader::Reader},
    types,
};

/// Elevation samples and level selection for ordinary lots.
pub mod floors;
pub mod managers;
mod placements;
/// Ponds dug on ordinary lots.
pub mod ponds;
pub mod rooms;
mod slots;
mod stairs;
pub use placements::{
    parse_placement_prefix, parse_placements, ParentSlot, Placement, PlacementFootprint,
    PlacementPrefix, PlacementScript, PlacementTransform, Placements, PlantGroup, PlantInstance,
    SACS_COMPONENT,
};
pub use stairs::{
    parse_modular_stairs, ModularStairPlacement, ModularStairPoint, MODULAR_STAIRS_TYPE,
};

pub use slots::{
    parse_containment_slot_names, parse_routing_slots, parse_slot_table, SlotTable, StaticSlot,
    RSLT_TYPE,
};

/// A malformed or unconfirmed lot payload.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported {kind} version {version}")]
    Version { kind: &'static str, version: u32 },
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("truncated {0}")]
    Truncated(&'static str),
    #[error("lot object #{record}, component {hash:08X} v{version}: {source}")]
    Component {
        record: u32,
        hash: u32,
        version: u16,
        source: Box<Error>,
    },
    #[error(transparent)]
    Input(rcol::Error),
}

impl From<rcol::Error> for Error {
    fn from(error: rcol::Error) -> Self {
        match error {
            rcol::Error::Truncated(field) => Self::Truncated(field),
            error => Self::Input(error),
        }
    }
}

/// The stable fields of an LDES version whose layout has been confirmed.
#[derive(Debug)]
pub struct Description<'a> {
    pub version: u16,
    pub origin: [f32; 3],
    pub heading: f32,
    pub dimensions: [u32; 2],
    /// Minimum and maximum levels, inclusive.
    pub level_range: [i32; 2],
    pub class: u32,
    pub subtype: Option<u32>,
    /// Localization keys of the lot name, description and street address, in that order.
    pub text_keys: [String; 3],
    /// Version-specific bytes after the common valuation fields.
    pub tail: &'a [u8],
}

/// Reads the common descriptor through the valuation fields without interpreting its tail.
pub fn parse_description(bytes: &[u8]) -> Result<Description<'_>, Error> {
    let mut reader = Reader::new(bytes, "LDES common fields");
    let version = u16::from_le_bytes(reader.array()?);
    if !matches!(
        version,
        31 | 32 | 35 | 38 | 39 | 43 | 44 | 45 | 56 | 57 | 65 | 67 | 69
    ) {
        return Err(Error::Version {
            kind: "LDES",
            version: u32::from(version),
        });
    }
    reader.skip(24)?; // Three localization identifiers.
    skip_utf16(&mut reader)?;
    if version >= 32 {
        reader.skip(8)?;
    }
    let [x, y, z, heading] = [
        float(&mut reader)?,
        float(&mut reader)?,
        float(&mut reader)?,
        float(&mut reader)?,
    ];
    let dimensions = [reader.word()?, reader.word()?];
    if dimensions.contains(&0) {
        return Err(Error::Invalid("LDES dimensions"));
    }
    let level_range = [
        i32::from_le_bytes(reader.array()?),
        i32::from_le_bytes(reader.array()?),
    ];
    reader.skip(16)?;
    let text_keys = [
        read_utf16(&mut reader)?,
        read_utf16(&mut reader)?,
        read_utf16(&mut reader)?,
    ];
    let class = reader.word()?;
    let subtype = if version >= 43 {
        Some(reader.word()?)
    } else {
        None
    };
    reader.skip(12)?;
    Ok(Description {
        version,
        origin: [x, y, z],
        heading,
        dimensions,
        level_range,
        class,
        subtype,
        text_keys,
        tail: reader.remaining(),
    })
}

fn skip_utf16(reader: &mut Reader<'_>) -> Result<(), Error> {
    let count = reader.count()?;
    reader.skip_items(count, 2)?;
    Ok(())
}

fn read_utf16(reader: &mut Reader<'_>) -> Result<String, Error> {
    let count = reader.count()?;
    let bytes = reader.take(
        count
            .checked_mul(2)
            .ok_or(Error::Invalid("LDES text length"))?,
    )?;
    let units = bytes
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|_| Error::Invalid("LDES text"))
}

fn float(reader: &mut Reader<'_>) -> Result<f32, Error> {
    finite_float(reader, "LDES coordinate or heading")
}

fn finite_float(reader: &mut Reader<'_>, field: &'static str) -> Result<f32, Error> {
    let value = f32::from_bits(reader.word()?);
    if !value.is_finite() {
        return Err(Error::Invalid(field));
    }
    Ok(value)
}

/// A roof definition and its unresolved material ordinals.
#[derive(Debug)]
pub struct Roof {
    pub material_refs: [u16; 2],
    /// Default roof height parameter, as stored.
    pub default_height: f32,
    pub pieces: Vec<RoofPiece>,
}

/// One directed roof footprint in lot coordinates, with floors as stored.
#[derive(Debug)]
pub struct RoofPiece {
    pub id: u32,
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub floors: [i32; 2],
    pub shape_ref: u16,
    /// Per-piece roof height parameter, as stored.
    pub height: f32,
}

/// Reads version-four and version-six roof definitions with 34-byte pieces.
pub fn parse_roof(bytes: &[u8]) -> Result<Roof, Error> {
    const PIECE_SIZE: usize = 34;
    let mut reader = Reader::new(bytes, "roof definition");
    let version = reader.word()?;
    let header_tail = match version {
        4 => 5,
        6 => 10,
        _ => {
            return Err(Error::Version {
                kind: "roof",
                version,
            });
        }
    };
    let material_refs = [
        u16::from_le_bytes(reader.array()?),
        u16::from_le_bytes(reader.array()?),
    ];
    let default_height = roof_float(&mut reader)?;
    reader.skip(header_tail)?;
    let count = reader.count()?;
    if count.checked_mul(PIECE_SIZE) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("roof piece table length"));
    }
    let mut pieces = Vec::with_capacity(count);
    for _ in 0..count {
        let id = reader.word()?;
        let start = [roof_float(&mut reader)?, roof_float(&mut reader)?];
        let start_floor = i32::from_le_bytes(reader.array()?);
        let end = [roof_float(&mut reader)?, roof_float(&mut reader)?];
        let end_floor = i32::from_le_bytes(reader.array()?);
        let shape_ref = u16::from_le_bytes(reader.array()?);
        let height = roof_float(&mut reader)?;
        pieces.push(RoofPiece {
            id,
            start,
            end,
            floors: [start_floor, end_floor],
            shape_ref,
            height,
        });
    }
    Ok(Roof {
        material_refs,
        default_height,
        pieces,
    })
}

fn roof_float(reader: &mut Reader<'_>) -> Result<f32, Error> {
    finite_float(reader, "roof coordinate or height")
}

fn table<'a>(
    reader: &mut Reader<'a>,
    width: usize,
    field: &'static str,
) -> Result<Reader<'a>, Error> {
    let length = reader
        .count()?
        .checked_mul(width)
        .ok_or(Error::Invalid(field))?;
    Ok(Reader::new(reader.take(length)?, field))
}

/// Key ordinals shared by the construction or object resources of one lot.
#[derive(Debug)]
pub struct KeyTable<'a> {
    pub keys: BTreeMap<u16, Tgi>,
    pub tail: &'a [u8],
}

/// Reads a version-three lot key table without interpreting its trailing index lists.
pub fn parse_key_table(bytes: &[u8]) -> Result<KeyTable<'_>, Error> {
    let mut reader = Reader::new(bytes, "lot key table");
    let version = u16::from_le_bytes(reader.array()?);
    if version != 3 {
        return Err(Error::Version {
            kind: "lot key table",
            version: u32::from(version),
        });
    }
    reader.skip(1)?;
    let mut rows = table(&mut reader, 18, "lot key records")?;
    let mut keys = BTreeMap::new();
    while !rows.remaining().is_empty() {
        let key = Tgi {
            type_id: rows.word()?,
            group: rows.word()?,
            instance: u64::from_le_bytes(rows.array()?),
        };
        let ordinal = u16::from_le_bytes(rows.array()?);
        if keys.insert(ordinal, key).is_some() {
            return Err(Error::Invalid("duplicate lot key ordinal"));
        }
    }
    Ok(KeyTable {
        keys,
        tail: reader.remaining(),
    })
}

/// An inline design preset referencing the surrounding object or construction key table.
#[derive(Debug)]
pub struct CompositorPreset<'a> {
    /// The preset's ordinal in the surrounding key table.
    pub external_ordinal: u16,
    /// Version of the inline preset envelope.
    pub version: u32,
    /// The stored preset flags.
    pub flags: u32,
    /// Original material body, without its length word.
    pub material: &'a [u8],
    /// Key ordinals in the order indexed by the material body.
    pub references: Vec<u16>,
}

fn read_inline_model_preset<'a>(
    reader: &mut Reader<'a>,
    external_ordinal: u16,
) -> Result<CompositorPreset<'a>, Error> {
    let version = reader.word()?;
    let flags = reader.word()?;
    let length = reader.count()?;
    let material = reader.take(length)?;
    let references = if (version, flags, length) == (2, 2, 0) {
        // This empty model preset ends at its material length.
        Vec::new()
    } else {
        let [count] = reader.array()?;
        (0..count)
            .map(|_| reader.array().map(u16::from_le_bytes))
            .collect::<Result<_, _>>()?
    };
    Ok(CompositorPreset {
        external_ordinal,
        version,
        flags,
        material,
        references,
    })
}

/// A compositor section-one entry and its referenced rule IDs.
#[derive(Debug)]
pub struct CompositorEntry {
    pub external_ordinal: u16,
    pub rules: Vec<u32>,
}

/// Stable compositor header and first reference section.
#[derive(Debug)]
pub struct Compositor {
    pub version: u32,
    pub marker: u32,
    pub entries: Vec<CompositorEntry>,
}

/// Reads indexed compositor entries. The later sections remain opaque.
pub fn parse_compositor(bytes: &[u8]) -> Result<Compositor, Error> {
    let mut header = Reader::new(bytes, "wall/floor compositor header");
    let version = header.word()?;
    if version != 5 {
        return Err(Error::Version {
            kind: "wall/floor compositor",
            version,
        });
    }
    let offset = header
        .count()?
        .checked_sub(8)
        .ok_or(Error::Invalid("compositor section offset"))?;
    let mut prefix = Reader::new(header.take(offset)?, "compositor entry directory");
    let marker = header.word()?;
    if !matches!(marker, 1 | 2) {
        return Err(Error::Invalid("compositor section marker"));
    }
    let size = header.count()?;
    if size != header.remaining().len() {
        return Err(Error::Invalid("compositor section size"));
    }
    let mut entries = Vec::new();
    for _ in 0..prefix.count()? {
        let external_ordinal = u16::from_le_bytes(prefix.array()?);
        if prefix.word()? != 8 {
            return Err(Error::Invalid("compositor entry kind"));
        }
        let size = prefix.count()?;
        let mut entry = Reader::new(prefix.take(size)?, "compositor reference entry");
        entry.skip(10)?;
        let count = entry.count()?;
        entry.skip(1)?;
        if count.checked_mul(4) != Some(entry.remaining().len()) {
            return Err(Error::Invalid("compositor rule count"));
        }
        let rules = (0..count)
            .map(|_| entry.word())
            .collect::<Result<Vec<_>, _>>()?;
        if prefix.array::<1>()? != [0] {
            return Err(Error::Invalid("compositor entry terminator"));
        }
        entries.push(CompositorEntry {
            external_ordinal,
            rules,
        });
    }
    prefix.skip(4)?; // The next section starts with an entry count.
    Ok(Compositor {
        version,
        marker,
        entries,
    })
}

/// Types recorded beside a description under the same group and instance.
pub const COMPANION_TYPES: [u32; 4] = [
    types::WALL_FLOOR_COMPOSITOR,
    types::LOT_ROOF,
    types::LOT_LOCATION,
    types::LOT_THUMBNAIL,
];

/// Returns the observed key form for a descriptor's indexed companion.
pub fn companion_key(description: Tgi, type_id: u32) -> Tgi {
    Tgi {
        type_id,
        ..description
    }
}
