//! Version 7 Species Definitions collision dimensions used by the CAS service.

use oh_dbpf::Tgi;

use crate::rcol::reader::Reader;

/// The Species Definitions resource from the Pets expansion.
pub const RESOURCE_KEY: Tgi = Tgi {
    type_id: 0x0955_76E0,
    group: 0x4800_0000,
    instance: 0x8357_D53E_3E79_F60F,
};

const AGE_MASK: u32 = 0x7F;
const SPECIES_MASK: u32 = 0xCF00;
const ADULT: u32 = 0x20;
const LITTLE_DOG: u32 = 0x500;
const ROW_FIELDS_SIZE: usize = 108;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unrecognized Species Definitions version {0}")]
    Version(u32),
    #[error("invalid Species Definitions resource: {0}")]
    Input(#[from] crate::rcol::Error),
    #[error("unexpected bytes after the Species Definitions rows")]
    Trailing,
    #[error("invalid LittleDog collision box")]
    Shape,
}

/// Resolves the LittleDog collision box center in the Sim's local XYZ space.
///
/// Returns `None` for a different species or a missing definition.
pub fn little_dog_box_center(bytes: &[u8], flags: u32) -> Result<Option<[f32; 3]>, Error> {
    if flags & SPECIES_MASK != LITTLE_DOG {
        return Ok(None);
    }
    let key = flags & (SPECIES_MASK | AGE_MASK);
    let key = if key & AGE_MASK == 0 {
        key | ADULT
    } else {
        key
    };
    let priorities = [
        key,
        key | AGE_MASK,
        key | SPECIES_MASK,
        key | AGE_MASK | SPECIES_MASK,
        0,
    ];
    let mut reader = Reader::new(bytes, "Species Definitions");
    let version = reader.word()?;
    if version != 7 {
        return Err(Error::Version(version));
    }
    let row_count = reader.count()?;
    let mut best = None;
    for _ in 0..row_count {
        let row_key = reader.word()?;
        let [rig_length] = reader.array()?;
        reader.skip(usize::from(rig_length))?;
        let [pose_length] = reader.array()?;
        reader.skip(usize::from(pose_length))?;
        let fields = reader.take(ROW_FIELDS_SIZE)?;
        if let Some(rank) = priorities.iter().position(|&key| key == row_key) {
            if best.map_or(true, |(best_rank, _)| rank <= best_rank) {
                best = Some((rank, fields));
            }
        }
    }
    if !reader.remaining().is_empty() {
        return Err(Error::Trailing);
    }
    best.map(|(_, fields)| box_center(fields)).transpose()
}

fn box_center(fields: &[u8]) -> Result<[f32; 3], Error> {
    let mut reader = Reader::new(fields, "Species Definitions collision dimensions");
    let max_x = f32::from_le_bytes(reader.array()?);
    let max_z = f32::from_le_bytes(reader.array()?);
    let negative_min_x = f32::from_le_bytes(reader.array()?);
    let negative_min_z = f32::from_le_bytes(reader.array()?);
    reader.skip(9 * std::mem::size_of::<f32>())?;
    let height = f32::from_le_bytes(reader.array()?);
    let center = [
        (max_x - negative_min_x) * 0.5,
        height * 0.5,
        (max_z - negative_min_z) * 0.5,
    ];
    let widths = [max_x + negative_min_x, height, max_z + negative_min_z];
    if center.into_iter().any(|value| !value.is_finite())
        || widths
            .into_iter()
            .any(|width| !width.is_finite() || width < 0.0)
        || widths.into_iter().all(|width| width <= f32::EPSILON)
    {
        return Err(Error::Shape);
    }
    Ok(center)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fixture(rows: &[(u32, [f32; 5])]) -> Vec<u8> {
        let mut bytes = 7_u32.to_le_bytes().to_vec();
        bytes.extend((rows.len() as u32).to_le_bytes());
        for &(key, [max_x, max_z, negative_min_x, negative_min_z, height]) in rows {
            bytes.extend(key.to_le_bytes());
            bytes.extend(b"\x03rig\x04pose");
            for number in [max_x, max_z, negative_min_x, negative_min_z] {
                bytes.extend(number.to_le_bytes());
            }
            bytes.extend([0; 9 * 4]);
            bytes.extend(height.to_le_bytes());
            bytes.extend([0; 13 * 4]);
        }
        bytes
    }

    #[test]
    fn selects_species_and_age_before_generic_fallback() {
        let bytes = fixture(&[
            (0, [2.0, 2.0, 2.0, 2.0, 2.0]),
            (0x520, [2.0, 4.0, 6.0, 8.0, 10.0]),
        ]);
        assert_eq!(
            little_dog_box_center(&bytes, 0x0001_0520).unwrap(),
            Some([-2.0, 5.0, -2.0])
        );
        assert_eq!(
            little_dog_box_center(&bytes, 0x500).unwrap(),
            Some([-2.0, 5.0, -2.0])
        );
        assert_eq!(
            little_dog_box_center(&bytes, 0x540).unwrap(),
            Some([0.0, 1.0, 0.0])
        );
        assert_eq!(little_dog_box_center(&bytes, 0x420).unwrap(), None);
    }

    #[test]
    fn rejects_truncated_rows_and_nonfinite_center() {
        let bytes = fixture(&[(0x520, [f32::NAN, 4.0, 6.0, 8.0, 10.0])]);
        assert!(little_dog_box_center(&bytes[..bytes.len() - 1], 0x520).is_err());
        assert!(little_dog_box_center(&bytes, 0x520).is_err());
    }

    proptest! {
        #[test]
        fn incomplete_or_unrecognized_resources_do_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
            let _ = little_dog_box_center(&bytes, 0x520);
        }
    }
}
