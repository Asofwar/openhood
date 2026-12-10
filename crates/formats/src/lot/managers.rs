//! Native world manager lists (0x90620000) and layer descriptors (0x03D86EA4).

use super::{skip_utf16, Error, Reader};

/// Native object manager referenced by a world or layer, in serialized order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Manager {
    Lot(u64),
    Layer(u64),
}

/// Reads the world version and count, followed by manager IDs and 32-bit kinds.
/// Before version 2 an extra u32 precedes the count and IDs occupy four bytes.
pub fn roots(bytes: &[u8]) -> Result<Vec<Manager>, Error> {
    let mut reader = Reader::new(bytes, "world manager list");
    let version = reader.word()?;
    if version > 2 {
        return Err(Error::Version {
            kind: "world manager list",
            version,
        });
    }
    if version < 2 {
        reader.skip(4)?;
    }
    entries(&mut reader, version >= 2)
}

/// Reads a layer's u16 version, length-prefixed UTF-16 name, then its manager list.
/// IDs are 64-bit from version 2 onward.
pub fn children(bytes: &[u8]) -> Result<Vec<Manager>, Error> {
    let mut reader = Reader::new(bytes, "layer descriptor");
    let version = u16::from_le_bytes(reader.array()?);
    if version > 4 {
        return Err(Error::Version {
            kind: "layer descriptor",
            version: version.into(),
        });
    }
    skip_utf16(&mut reader)?;
    entries(&mut reader, version >= 2)
}

fn entries(reader: &mut Reader<'_>, wide: bool) -> Result<Vec<Manager>, Error> {
    let count = reader.count()?;
    if count.checked_mul(if wide { 12 } else { 8 }) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("manager list length"));
    }
    (0..count)
        .map(|_| {
            let id = if wide {
                u64::from_le_bytes(reader.array()?)
            } else {
                u64::from(reader.word()?)
            };
            match (reader.word()?, id) {
                (1, 1..) => Ok(Manager::Lot(id)),
                (2, 1..) => Ok(Manager::Layer(id)),
                _ => Err(Error::Invalid("manager kind or ID")),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_narrow_ids_and_rejects_incomplete_lists() {
        let mut root = [1u32, 0, 1, u32::MAX, 2].map(u32::to_le_bytes).concat();
        assert_eq!(roots(&root).unwrap(), [Manager::Layer(u32::MAX.into())]);
        root.pop();
        assert!(roots(&root).is_err());

        let mut layer = 1u16.to_le_bytes().to_vec();
        layer.extend([0u32, 1, 42, 1].map(u32::to_le_bytes).concat());
        assert_eq!(children(&layer).unwrap(), [Manager::Lot(42)]);
        layer.push(0);
        assert!(children(&layer).is_err());
    }
    proptest::proptest! {
        #[test]
        fn arbitrary_manager_tables_are_bounded(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = roots(&bytes);
            let _ = children(&bytes);
        }
    }
}
