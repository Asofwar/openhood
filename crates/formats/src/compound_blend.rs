//! Little-endian compound blend presets, separate from FACE and FBLN.

use crate::rcol::{self, reader::Reader};
use oh_dbpf::Tgi;

/// A malformed resource or unsupported layout.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported compound blend version {0}")]
    Version(u32),
    #[error(transparent)]
    Input(#[from] rcol::Error),
}

/// One authored weight and its target, before runtime filtering.
#[derive(Debug)]
pub struct Entry {
    pub amount: f32,
    pub key: Tgi,
}

/// The order of entries is significant, including repeated targets.
#[derive(Debug)]
pub struct CompoundBlend {
    /// UTF-16 code units without a length or terminator.
    pub name: Vec<u16>,
    pub region: u32,
    pub age_gender: u32,
    pub entries: Vec<Entry>,
}

/// Reads either version of a compound blend without resolving its target resources.
pub fn parse(bytes: &[u8]) -> Result<CompoundBlend, Error> {
    let mut input = Reader::new(bytes, "compound blend");
    let (name, region) = match input.word()? {
        1 => (Vec::new(), 0),
        2 => {
            let size = input
                .count()?
                .checked_mul(2)
                .ok_or(rcol::Error::Truncated("compound blend name"))?;
            let name = input
                .take(size)?
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            (name, input.word()?)
        }
        version => return Err(Error::Version(version)),
    };
    let age_gender = input.word()?;
    let count = (input.word()? as i32).max(0) as usize;
    if count > input.remaining().len() / 20 {
        return Err(rcol::Error::Truncated("compound blend entries").into());
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(Entry {
            amount: f32::from_bits(input.word()?),
            key: Tgi {
                instance: u64::from_le_bytes(input.array()?),
                group: input.word()?,
                type_id: input.word()?,
            },
        });
    }
    Ok(CompoundBlend {
        name,
        region,
        age_gender,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn older_header_starts_at_age_gender_and_leaves_region_empty() {
        let data = words(&[1, 0x203, 1, 0.75_f32.to_bits(), 8, 7, 6, 5]);
        let value = parse(&data).unwrap();
        assert!(value.name.is_empty());
        assert_eq!((value.region, value.age_gender), (0, 0x203));
        assert_eq!(value.entries.len(), 1);
        assert_eq!(value.entries[0].amount, 0.75);
        assert_eq!(
            value.entries[0].key,
            Tgi {
                type_id: 5,
                group: 6,
                instance: 0x7_0000_0008
            }
        );
    }

    #[test]
    fn current_header_counts_utf16_units_and_preserves_order_and_signs() {
        let name: Vec<u16> = "Δ🌱".encode_utf16().collect();
        let mut data = words(&[2, name.len() as u32]);
        data.extend(name.iter().flat_map(|u| u.to_le_bytes()));
        data.extend(words(&[
            0x40,
            0x1234,
            2,
            (-0.125_f32).to_bits(),
            8,
            7,
            6,
            5,
            0,
            8,
            7,
            6,
            5,
        ]));
        let value = parse(&data).unwrap();
        assert_eq!(value.name, name);
        assert_eq!((value.region, value.age_gender), (0x40, 0x1234));
        assert_eq!(value.entries.len(), 2);
        assert_eq!(value.entries[0].amount, -0.125);
        assert_eq!(value.entries[1].amount, 0.0);
        assert_eq!(value.entries[0].key, value.entries[1].key);
        for end in 0..data.len() {
            assert!(parse(&data[..end]).is_err(), "truncated at {end}");
        }
    }

    #[test]
    fn validates_headers_and_bounds_before_allocating() {
        for v in [0, 3, u32::MAX] {
            assert!(parse(&words(&[v, 0, 0, 0, 0])).is_err());
        }
        assert!(parse(&words(&[2, u32::MAX])).is_err());
        assert!(parse(&words(&[1, 0, i32::MAX as u32])).is_err());
        for count in [0, u32::MAX] {
            assert!(parse(&words(&[1, 4, count])).unwrap().entries.is_empty());
        }
    }

    proptest! {
        #[test]
        fn arbitrary_input_is_bounded(data in prop::collection::vec(any::<u8>(), 0..512)) {
            let _ = parse(&data);
            for version in [1, 2] {
                let mut framed = words(&[version]);
                framed.extend(&data);
                let _ = parse(&framed);
            }
        }
    }
}
