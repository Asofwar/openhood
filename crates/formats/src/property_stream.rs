//! Nested property directories shared by character definitions and library records.

use std::collections::BTreeMap;

/// Malformed property stream or missing field.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("truncated property stream header")]
    Header,
    #[error("unsupported property stream version")]
    Version,
    #[error("invalid property directory offset")]
    Offset,
    #[error("truncated property directory")]
    Directory,
    #[error("invalid or duplicate property entry")]
    Entry,
    #[error("missing property {0:#010x}")]
    Missing(u32),
}

/// Values keyed by the on-disk tag, which includes the field type.
pub struct Properties<'a>(BTreeMap<u32, &'a [u8]>);

impl<'a> Properties<'a> {
    /// The u16 version is followed by the directory offset at byte 2.
    /// That directory contains a u16 count and pairs of u32 tags and offsets.
    /// All offsets are local to the current stream, including nested streams.
    pub fn read(bytes: &'a [u8]) -> Result<Self, Error> {
        let version = bytes.first_chunk().ok_or(Error::Header)?;
        if !matches!(u16::from_le_bytes(*version), 1 | 2) {
            return Err(Error::Version);
        }
        let offset = bytes[2..].first_chunk().ok_or(Error::Header)?;
        let start = u32::from_le_bytes(*offset) as usize;
        let directory = bytes
            .get(start..)
            .filter(|_| start >= 6)
            .ok_or(Error::Offset)?;
        let (count, mut directory) = directory.split_first_chunk().ok_or(Error::Directory)?;
        let mut entries = Vec::new();
        for _ in 0..u16::from_le_bytes(*count) {
            let (tag, tail) = directory.split_first_chunk().ok_or(Error::Directory)?;
            let (offset, tail) = tail.split_first_chunk().ok_or(Error::Directory)?;
            directory = tail;
            let offset = u32::from_le_bytes(*offset) as usize;
            if !(6..=start).contains(&offset) {
                return Err(Error::Entry);
            }
            entries.push((offset, u32::from_le_bytes(*tag)));
        }

        // The next distinct offset bounds a value even in an unordered
        // directory. Different tags may share the same bytes.
        entries.sort_unstable();
        let mut fields = BTreeMap::new();
        let (mut previous, mut end) = (start, start);
        for (offset, tag) in entries.into_iter().rev() {
            if offset < previous {
                end = previous;
                previous = offset;
            }
            if fields.insert(tag, &bytes[offset..end]).is_some() {
                return Err(Error::Entry);
            }
        }
        Ok(Self(fields))
    }

    /// Return the raw bytes of one typed property, bounded by its neighbors.
    pub fn value(&self, tag: u32) -> Result<&'a [u8], Error> {
        self.0.get(&tag).copied().ok_or(Error::Missing(tag))
    }

    /// Number of tagged fields, including empty values.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the stream has no fields.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn stream(entries: &[(u32, u32)]) -> Vec<u8> {
        let mut data = vec![1, 0, 9, 0, 0, 0, 21, 22, 23];
        data.extend((entries.len() as u16).to_le_bytes());
        for &(tag, offset) in entries {
            data.extend(tag.to_le_bytes());
            data.extend(offset.to_le_bytes());
        }
        data
    }

    #[test]
    fn unordered_tags_share_values_and_allow_a_final_empty_field() {
        let data = stream(&[(4, 9), (1, 6), (3, 8), (2, 6)]);
        let fields = Properties::read(&data).unwrap();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields.value(1).unwrap(), [21, 22]);
        assert_eq!(fields.value(2).unwrap(), [21, 22]);
        assert_eq!(fields.value(3).unwrap(), [23]);
        assert!(fields.value(4).unwrap().is_empty());
        assert_eq!(fields.value(5), Err(Error::Missing(5)));
        assert!(Properties::read(&stream(&[])).unwrap().is_empty());
    }

    #[test]
    fn rejects_duplicate_tags_out_of_bounds_offsets_and_truncation() {
        for entries in [[(1, 6), (1, 8)], [(1, 5), (2, 6)], [(1, 6), (2, 10)]] {
            assert!(matches!(
                Properties::read(&stream(&entries)),
                Err(Error::Entry)
            ));
        }
        let data = stream(&[(1, 6)]);
        for n in 0..data.len() {
            assert!(Properties::read(&data[..n]).is_err());
        }
    }

    proptest! {
        #[test]
        fn malformed_directories_do_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
            let _ = Properties::read(&bytes);
            let mut directory = vec![2, 0, 6, 0, 0, 0];
            directory.extend(bytes);
            let _ = Properties::read(&directory);
        }
    }
}
