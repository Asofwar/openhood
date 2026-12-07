use oh_dbpf::Tgi;

use crate::{
    rcol::{self, reader::Reader},
    types,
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
    pub class: u32,
    pub subtype: Option<u32>,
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
    reader.skip(24)?;
    for _ in 0..3 {
        skip_utf16(&mut reader)?;
    }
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
        class,
        subtype,
        tail: reader.remaining(),
    })
}

fn skip_utf16(reader: &mut Reader<'_>) -> Result<(), Error> {
    let count = reader.count()?;
    reader.skip_items(count, 2)?;
    Ok(())
}

fn float(reader: &mut Reader<'_>) -> Result<f32, Error> {
    let value = f32::from_bits(reader.word()?);
    if !value.is_finite() {
        return Err(Error::Invalid("LDES coordinate or heading"));
    }
    Ok(value)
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
