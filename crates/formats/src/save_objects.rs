use std::str;

use thiserror::Error;

/// Saved household identity and member references.
pub mod household;

/// DBPF resource type for the persisted script objects in a saved world.
pub const RESOURCE_TYPE: u32 = 0x06B9_81ED;

const VERSION: u32 = 0x500;
const HEADER_SIZE: usize = 28;
const OFFSET_SIZE: usize = 4;
const RESOURCE_KEY_SIZE: usize = 16;
const MAX_TYPE_DEPTH: usize = 32;

/// An indexed view of the supported OBJS envelope.
#[derive(Debug)]
pub struct SavedObjects<'a> {
    bytes: &'a [u8],
    index_start: usize,
    index: &'a [u8],
    classes: &'a [u8],
    class_count: usize,
    keys: &'a [u8],
    resource_key_count: usize,
}

/// A serialized class and its declared fields.
#[derive(Debug)]
pub struct SavedClass<'a> {
    type_encoding: &'a [u8],
    plain_name: Option<&'a str>,
    fields: &'a [u8],
}

/// A field declaration retained in stream order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SavedField<'a> {
    /// Serialized field name.
    pub name: &'a str,
    /// Serialized value type tag.
    pub kind: u8,
}

/// Error reading a persisted object graph.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum SaveObjectsError {
    /// The fixed header is incomplete.
    #[error("truncated saved object header")]
    Truncated,
    /// The payload is not an OBJS stream.
    #[error("invalid saved object signature")]
    Signature,
    /// This stream version has no verified layout.
    #[error("unsupported saved object version {0:#x}")]
    Version(u32),
    /// One of the declared regions exceeds or overlaps another region.
    #[error("invalid saved object table bounds")]
    TableBounds,
    /// The index does not delimit records in ascending stream order.
    #[error("invalid saved object offset at record {0}")]
    RecordOffset(usize),
    /// The class declarations do not match the declared table.
    #[error("invalid saved object class table")]
    ClassTable,
    /// The count of resource keys disagrees with the final table size.
    #[error("invalid saved object resource-key table")]
    ResourceKeys,
}

/// Validates the OBJS header and table regions without decoding object field values.
pub fn parse(bytes: &[u8]) -> Result<SavedObjects<'_>, SaveObjectsError> {
    let header = bytes
        .get(..HEADER_SIZE)
        .ok_or(SaveObjectsError::Truncated)?;
    if &header[4..8] != b"OBJS" {
        return Err(SaveObjectsError::Signature);
    }
    let version = word(header, 0).ok_or(SaveObjectsError::Truncated)?;
    if version != VERSION {
        return Err(SaveObjectsError::Version(version));
    }

    let class_count = offset(header, 8).ok_or(SaveObjectsError::TableBounds)?;
    let record_count = offset(header, 12).ok_or(SaveObjectsError::TableBounds)?;
    let class_start = offset(header, 16).ok_or(SaveObjectsError::TableBounds)?;
    let index_start = offset(header, 20).ok_or(SaveObjectsError::TableBounds)?;
    let key_start = offset(header, 24).ok_or(SaveObjectsError::TableBounds)?;
    let index_end = record_count
        .checked_mul(OFFSET_SIZE)
        .and_then(|size| index_start.checked_add(size))
        .ok_or(SaveObjectsError::TableBounds)?;
    if index_start < HEADER_SIZE || index_end > class_start {
        return Err(SaveObjectsError::TableBounds);
    }
    let index = bytes
        .get(index_start..index_end)
        .ok_or(SaveObjectsError::TableBounds)?;
    let classes = bytes
        .get(class_start..key_start)
        .ok_or(SaveObjectsError::TableBounds)?;
    let keys = bytes
        .get(key_start..)
        .ok_or(SaveObjectsError::TableBounds)?;

    let mut min_offset = HEADER_SIZE;
    for (record_index, entry) in index.chunks_exact(OFFSET_SIZE).enumerate() {
        let record_offset = offset(entry, 0)
            .filter(|value| (min_offset..index_start).contains(value))
            .ok_or(SaveObjectsError::RecordOffset(record_index))?;
        min_offset = record_offset + 1;
    }

    let mut remaining_classes = classes;
    for _ in 0..class_count {
        take_class(&mut remaining_classes).ok_or(SaveObjectsError::ClassTable)?;
    }
    if !remaining_classes.is_empty() {
        return Err(SaveObjectsError::ClassTable);
    }

    let resource_key_count = offset(keys, 0).ok_or(SaveObjectsError::ResourceKeys)?;
    let key_bytes = resource_key_count
        .checked_mul(RESOURCE_KEY_SIZE)
        .and_then(|size| size.checked_add(OFFSET_SIZE))
        .ok_or(SaveObjectsError::ResourceKeys)?;
    if keys.len() != key_bytes {
        return Err(SaveObjectsError::ResourceKeys);
    }

    Ok(SavedObjects {
        bytes,
        index_start,
        index,
        classes,
        class_count,
        keys,
        resource_key_count,
    })
}

impl<'a> SavedObjects<'a> {
    /// Full persisted payload, including the fixed header and all tables.
    pub fn as_bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// Number of indexed records.
    pub fn record_count(&self) -> usize {
        self.index.len() / OFFSET_SIZE
    }

    /// Returns the raw span of the zero-based record index.
    pub fn record(&self, index: usize) -> Option<&'a [u8]> {
        let index_byte = index.checked_mul(OFFSET_SIZE)?;
        let start = offset(self.index, index_byte)?;
        let end = offset(self.index, index_byte + OFFSET_SIZE).unwrap_or(self.index_start);
        self.bytes.get(start..end)
    }

    /// Returns the zero-based class index and opaque body of a typed record.
    ///
    /// Standalone values and malformed typed records have no typed view.
    pub fn typed_record(&self, index: usize) -> Option<(usize, &'a [u8])> {
        let (tag, record) = self.record(index)?.split_first()?;
        if *tag != 0x10 {
            return None;
        }
        let class = offset(record, 0).filter(|class| *class < self.class_count)?;
        Some((class, record.get(OFFSET_SIZE..)?))
    }

    /// Number of declared classes, including constructed types.
    pub fn class_count(&self) -> usize {
        self.class_count
    }

    /// Raw class declarations.
    pub fn class_table(&self) -> &'a [u8] {
        self.classes
    }

    /// Iterates declarations in zero-based class-index order.
    pub fn classes(&self) -> impl Iterator<Item = SavedClass<'a>> {
        let mut remaining = self.classes;
        std::iter::from_fn(move || take_class(&mut remaining))
    }

    /// Raw resource-key table, including its count.
    pub fn resource_keys(&self) -> &'a [u8] {
        self.keys
    }

    /// Number of resource keys declared in the final table.
    pub fn resource_key_count(&self) -> usize {
        self.resource_key_count
    }
}

impl<'a> SavedClass<'a> {
    /// Serialized type description, including its tag and constructed arguments.
    pub fn type_encoding(&self) -> &'a [u8] {
        self.type_encoding
    }

    /// Name of a non-constructed class.
    pub fn plain_name(&self) -> Option<&'a str> {
        self.plain_name
    }

    /// Iterates field declarations in serialized value order.
    pub fn fields(&self) -> impl Iterator<Item = SavedField<'a>> {
        let mut remaining = self.fields;
        std::iter::from_fn(move || take_field(&mut remaining))
    }
}

fn word(bytes: &[u8], start: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(start..)?.first_chunk()?))
}

fn offset(bytes: &[u8], start: usize) -> Option<usize> {
    word(bytes, start)?.try_into().ok()
}

fn take_class<'a>(bytes: &mut &'a [u8]) -> Option<SavedClass<'a>> {
    let start = *bytes;
    let plain_name = take_type(bytes, 0)?;
    let type_encoding = start.get(..start.len() - bytes.len())?;
    let encoded_count = take_number(bytes)?;
    let field_count = if encoded_count == 0x7F {
        0
    } else {
        encoded_count
    };
    let fields_start = *bytes;
    for _ in 0..field_count {
        take_field(bytes)?;
    }
    Some(SavedClass {
        type_encoding,
        plain_name,
        fields: fields_start.get(..fields_start.len() - bytes.len())?,
    })
}

fn take_type<'a>(bytes: &mut &'a [u8], depth: usize) -> Option<Option<&'a str>> {
    if depth >= MAX_TYPE_DEPTH {
        return None;
    }
    match take_byte(bytes)? {
        0 | 4 => Some(Some(take_name(bytes)?)),
        1..=3 => {
            take_type(bytes, depth + 1)?;
            Some(None)
        }
        tag @ 0x20..=0x3F => {
            let arguments = usize::from(tag & 0x1F) + 1;
            for _ in 0..=arguments {
                take_type(bytes, depth + 1)?;
            }
            Some(None)
        }
        _ => None,
    }
}

fn take_field<'a>(bytes: &mut &'a [u8]) -> Option<SavedField<'a>> {
    Some(SavedField {
        name: take_name(bytes)?,
        kind: take_byte(bytes)?,
    })
}

fn take_name<'a>(bytes: &mut &'a [u8]) -> Option<&'a str> {
    let len = take_number(bytes)?;
    let name = str::from_utf8(bytes.get(..len)?).ok()?;
    *bytes = bytes.get(len..)?;
    Some(name)
}

fn take_number(bytes: &mut &[u8]) -> Option<usize> {
    let mut value = 0u32;
    for _ in 0..5 {
        let byte = take_byte(bytes)?;
        value = value
            .checked_mul(128)?
            .checked_add(u32::from(byte & 0x7F))?;
        if byte < 0x80 {
            return value.try_into().ok();
        }
    }
    None
}

fn take_byte(bytes: &mut &[u8]) -> Option<u8> {
    let (&byte, rest) = bytes.split_first()?;
    *bytes = rest;
    Some(byte)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fixture() -> Vec<u8> {
        let mut data = vec![0; HEADER_SIZE];
        data[..8].copy_from_slice(b"\x00\x05\0\0OBJS");
        data[8..12].copy_from_slice(&2u32.to_le_bytes());
        data[12..16].copy_from_slice(&2u32.to_le_bytes());

        let first_record = data.len() as u32;
        data.extend([0x10, 0, 0, 0, 0, 12, 0, 0, 0]);
        let second_record = data.len() as u32;
        data.extend([3, 42]);

        let index_start = data.len() as u32;
        data.extend(first_record.to_le_bytes());
        data.extend(second_record.to_le_bytes());

        let class_start = data.len() as u32;
        data.extend(b"\0\x04Town\x01\x07Counter\x0e");
        data.extend(b"\x20\0\x04Pair\x01\0\x04Town\x7f");

        let key_start = data.len() as u32;
        data.extend(1u32.to_le_bytes());
        data.extend([0xAA; RESOURCE_KEY_SIZE]);

        data[16..20].copy_from_slice(&class_start.to_le_bytes());
        data[20..24].copy_from_slice(&index_start.to_le_bytes());
        data[24..28].copy_from_slice(&key_start.to_le_bytes());
        data
    }

    #[test]
    fn indexes_borrowed_records_classes_and_keys() {
        let bytes = fixture();
        let saved = parse(&bytes).unwrap();
        assert_eq!(saved.as_bytes().as_ptr(), bytes.as_ptr());
        assert_eq!(saved.record_count(), 2);
        assert_eq!(saved.record(1), Some([3, 42].as_slice()));
        assert_eq!(saved.record(usize::MAX), None);
        assert_eq!(saved.record(2), None);
        assert_eq!(saved.typed_record(0), Some((0, [12, 0, 0, 0].as_slice())));
        assert_eq!(saved.typed_record(1), None);
        assert_eq!(saved.class_count(), 2);
        let classes: Vec<_> = saved.classes().collect();
        assert_eq!(classes[0].plain_name(), Some("Town"));
        assert_eq!(classes[0].type_encoding(), b"\0\x04Town");
        assert_eq!(
            classes[0].fields().collect::<Vec<_>>(),
            [SavedField {
                name: "Counter",
                kind: 14,
            }]
        );
        assert_eq!(classes[1].plain_name(), None);
        assert_eq!(classes[1].fields().count(), 0);
        assert_eq!(saved.resource_key_count(), 1);
        assert_eq!(&saved.resource_keys()[4..], &[0xAA; RESOURCE_KEY_SIZE]);
    }

    #[test]
    fn rejects_unbounded_or_overlapping_tables() {
        let mut bytes = fixture();
        bytes[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&bytes).unwrap_err(), SaveObjectsError::TableBounds);
        let mut bytes = fixture();
        let index_start = offset(&bytes, 20).unwrap();
        let first_record = word(&bytes, index_start).unwrap();
        bytes[index_start + 4..index_start + 8].copy_from_slice(&first_record.to_le_bytes());
        assert_eq!(
            parse(&bytes).unwrap_err(),
            SaveObjectsError::RecordOffset(1)
        );
    }

    #[test]
    fn rejects_inconsistent_class_or_key_counts() {
        let mut bytes = fixture();
        bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(parse(&bytes).unwrap_err(), SaveObjectsError::ClassTable);
        let mut bytes = fixture();
        bytes.pop();
        assert_eq!(parse(&bytes).unwrap_err(), SaveObjectsError::ResourceKeys);
    }

    proptest! {
        #[test]
        fn arbitrary_data_does_not_panic(suffix in prop::collection::vec(any::<u8>(), 0..1024)) {
            let mut bytes = b"\x00\x05\0\0OBJS".to_vec();
            bytes.extend(suffix);
            let _ = parse(&bytes);
        }
    }
}
