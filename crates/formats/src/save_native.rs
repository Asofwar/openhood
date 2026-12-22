//! The native object table backing the save reader's ordinal lookup.

use oh_dbpf::Tgi;
use thiserror::Error;

pub mod route;
pub mod sacs;
/// Encoders for the native directory and its supported object bodies.
pub mod write;

/// Resource key of the saved world's native payload table.
pub const NATIVE_PAYLOAD_KEY: Tgi = Tgi {
    type_id: 0xCF84_EC98,
    group: 0,
    instance: 1,
};

const HEADER_SIZE: usize = 28;
const SLOT_SIZE: usize = 8;
const KEY_SIZE: usize = 16;

/// A serialized native object and the ID of its reader.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativePayload<'a> {
    /// Native type identifier used to select a reader.
    pub type_id: u32,
    /// Object body in the native serialization for this type.
    pub bytes: &'a [u8],
}

/// An indexed view of the native object bodies and resource keys.
#[derive(Debug)]
pub struct NativePayloads<'a> {
    groups: &'a [u8],
    slots: Vec<Option<NativePayload<'a>>>,
    keys: &'a [u8],
}

impl<'a> NativePayloads<'a> {
    /// Group stream preceding the NOBJ header, without the envelope.
    pub fn groups(&self) -> &'a [u8] {
        self.groups
    }

    /// Returns the number of ordinal slots, including absent bodies.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Returns whether the table has any ordinal slots.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Looks up a body by its zero-based saved ordinal.
    pub fn get(&self, ordinal: usize) -> Option<NativePayload<'a>> {
        self.slots.get(ordinal).copied().flatten()
    }

    /// Iterates over the present bodies in ordinal order.
    pub fn iter(&self) -> impl Iterator<Item = (usize, NativePayload<'a>)> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(ordinal, slot)| slot.map(|payload| (ordinal, payload)))
    }

    /// Iterates over resource keys in table order.
    pub fn resource_keys(&self) -> impl Iterator<Item = Tgi> + '_ {
        self.keys.chunks_exact(KEY_SIZE).map(|key| Tgi {
            type_id: u32::from_le_bytes([key[0], key[1], key[2], key[3]]),
            group: u32::from_le_bytes([key[4], key[5], key[6], key[7]]),
            instance: u64::from_le_bytes([
                key[8], key[9], key[10], key[11], key[12], key[13], key[14], key[15],
            ]),
        })
    }
}

/// Failure to read the supported native payload envelope.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum Error {
    /// A required region does not fit in the input.
    #[error("truncated native payload resource")]
    Truncated,
    /// The world object resource envelope has an unverified version.
    #[error("unsupported native payload resource version {0:#x}")]
    EnvelopeVersion(u32),
    /// The slot table has an unverified version.
    #[error("unsupported NOBJ version {0:#x}")]
    TableVersion(u32),
    /// The native table signature is missing.
    #[error("invalid NOBJ signature")]
    Magic,
    /// Table offsets overlap or a slot points outside the body region.
    #[error("invalid NOBJ region or slot offset")]
    Layout,
}

/// Parses the slot directory without interpreting the bodies of native objects.
pub fn parse(bytes: &[u8]) -> Result<NativePayloads<'_>, Error> {
    let version = word(bytes, 0)?;
    if version != 1 {
        return Err(Error::EnvelopeVersion(version));
    }
    let groups_len = word(bytes, 4)? as usize;
    let table_start = 8usize.checked_add(groups_len).ok_or(Error::Layout)?;
    let table = bytes.get(table_start..).ok_or(Error::Truncated)?;
    Ok(NativePayloads {
        groups: &bytes[8..table_start],
        ..parse_table(table)?
    })
}

/// Parses a slot directory that starts at its own `NOBJ` signature. A placement
/// container of an installed world ends with one, without envelope and groups.
pub fn parse_table(table: &[u8]) -> Result<NativePayloads<'_>, Error> {
    if table.get(..4).ok_or(Error::Truncated)? != b"NOBJ" {
        return Err(Error::Magic);
    }
    let version = word(table, 4)?;
    if version != 0x101 {
        return Err(Error::TableVersion(version));
    }
    let slot_count = word(table, 8)? as usize;
    let index_start = word(table, 12)? as usize;
    let key_count = word(table, 16)? as usize;
    let keys_start = word(table, 20)? as usize;
    let payload_start = word(table, 24)? as usize;
    let index_end = region_end(index_start, slot_count, SLOT_SIZE)?;
    let keys_end = region_end(keys_start, key_count, KEY_SIZE)?;
    if index_start < HEADER_SIZE || index_end > keys_start || keys_end > payload_start {
        return Err(Error::Layout);
    }
    let index = table.get(index_start..index_end).ok_or(Error::Truncated)?;
    let keys = table.get(keys_start..keys_end).ok_or(Error::Truncated)?;
    let bodies = table.get(payload_start..).ok_or(Error::Truncated)?;

    let mut slots = Vec::new();
    slots
        .try_reserve_exact(slot_count)
        .map_err(|_| Error::Layout)?;
    // The next present offset delimits this body, including across absent slots.
    let mut end = bodies.len();
    for slot in index.rchunks_exact(SLOT_SIZE) {
        let offset = word(slot, 4)?;
        if offset == u32::MAX {
            slots.push(None);
            continue;
        }
        if offset > i32::MAX as u32 {
            return Err(Error::Layout);
        }
        let start = offset as usize;
        let bytes = bodies.get(start..end).ok_or(Error::Layout)?;
        slots.push(Some(NativePayload {
            type_id: word(slot, 0)?,
            bytes,
        }));
        end = start;
    }
    slots.reverse();
    Ok(NativePayloads {
        groups: &[],
        slots,
        keys,
    })
}

fn word(bytes: &[u8], start: usize) -> Result<u32, Error> {
    let field = bytes
        .get(start..)
        .and_then(|tail| tail.first_chunk())
        .ok_or(Error::Truncated)?;
    Ok(u32::from_le_bytes(*field))
}

fn region_end(start: usize, count: usize, width: usize) -> Result<usize, Error> {
    count
        .checked_mul(width)
        .and_then(|size| start.checked_add(size))
        .ok_or(Error::Layout)
}
