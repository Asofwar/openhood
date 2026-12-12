//! Version 7 Species Definitions collision dimensions used by the CAS service.

use std::collections::BTreeMap;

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
const HUMAN: u32 = 0x100;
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
    let priorities = lookup_keys(flags);
    let mut best = None;
    read_rows(bytes, |row_key, fields| {
        if let Some(rank) = priorities.iter().position(|&key| key == row_key) {
            if best.map_or(true, |(best_rank, _)| rank <= best_rank) {
                best = Some((rank, fields));
            }
        }
    })?;
    best.map(|(_, fields)| box_center(fields)).transpose()
}

fn lookup_keys(flags: u32) -> [u32; 5] {
    let age = flags & AGE_MASK;
    let species = flags & SPECIES_MASK;
    let key = (if age == 0 { ADULT } else { age }) | (if species == 0 { HUMAN } else { species });
    [
        key,
        key | AGE_MASK,
        key | SPECIES_MASK,
        key | AGE_MASK | SPECIES_MASK,
        0,
    ]
}

fn read_rows<'a>(bytes: &'a [u8], mut visit: impl FnMut(u32, &'a [u8])) -> Result<(), Error> {
    let mut reader = Reader::new(bytes, "Species Definitions");
    let version = reader.word()?;
    if version != 7 {
        return Err(Error::Version(version));
    }
    let row_count = reader.count()?;
    for _ in 0..row_count {
        let row_key = reader.word()?;
        let [rig_length] = reader.array()?;
        reader.skip(usize::from(rig_length))?;
        let [pose_length] = reader.array()?;
        reader.skip(usize::from(pose_length))?;
        visit(row_key, reader.take(ROW_FIELDS_SIZE)?);
    }
    if !reader.remaining().is_empty() {
        return Err(Error::Trailing);
    }
    Ok(())
}

/// The CAS dimensions used to construct a routing dynamic avoidance rectangle.
pub struct DynamicAvoidanceDefinitions(BTreeMap<u32, Option<[f32; 4]>>);

impl DynamicAvoidanceDefinitions {
    /// Reads version 7 resources. Within each resource, the last row for a key wins.
    pub fn read<'a>(resources: impl IntoIterator<Item = &'a [u8]>) -> Result<Self, Error> {
        let mut definitions = BTreeMap::new();
        for bytes in resources {
            let mut rows = BTreeMap::new();
            read_rows(bytes, |key, fields| {
                let [forward, backward, width] = [40, 44, 48].map(|offset| {
                    f32::from_le_bytes(fields[offset..offset + 4].try_into().unwrap())
                });
                rows.insert(key, [width, forward, width, -backward]);
            })?;
            for (key, rect) in rows {
                definitions
                    .entry(key)
                    .and_modify(|previous: &mut Option<[f32; 4]>| {
                        if previous
                            .is_some_and(|value| value.map(f32::to_bits) != rect.map(f32::to_bits))
                        {
                            *previous = None;
                        }
                    })
                    .or_insert(Some(rect));
            }
        }
        Ok(Self(definitions))
    }

    /// Returns the two consecutive Vector2 values in the native Rect layout.
    /// Returns `None` when the selected row differs between resources and depends on mount order.
    pub fn rect(&self, flags: u32) -> Option<[f32; 4]> {
        lookup_keys(flags)
            .iter()
            .find_map(|key| self.0.get(key).copied())
            .unwrap_or(Some([0.125, 0.30, 0.125, 1.20]))
    }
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
    fn selects_and_packs_dynamic_avoidance_rect() {
        fn resource(rows: &[(u32, [f32; 3])]) -> Vec<u8> {
            let keys = rows
                .iter()
                .map(|&(key, _)| (key, [0.0; 5]))
                .collect::<Vec<_>>();
            let mut bytes = fixture(&keys);
            let row_size = 4 + b"\x03rig\x04pose".len() + ROW_FIELDS_SIZE;
            let fields = 8 + row_size - ROW_FIELDS_SIZE;
            for (index, (_, dimensions)) in rows.iter().enumerate() {
                let start = fields + index * row_size + 40;
                for (number, value) in bytes[start..start + 12].chunks_exact_mut(4).zip(dimensions)
                {
                    number.copy_from_slice(&value.to_le_bytes());
                }
            }
            bytes
        }

        let pets = resource(&[
            (0, [1.0, -2.0, 3.0]),
            (0x017f, [2.0, -3.0, 4.0]),
            (0xcf20, [3.0, -4.0, 5.0]),
            (0x0120, [4.0, -5.0, 6.0]),
        ]);
        let island = resource(&[(0x0e20, [7.0, -8.0, 9.0])]);
        let definitions = DynamicAvoidanceDefinitions::read([pets.as_slice(), &island]).unwrap();
        assert_eq!(definitions.rect(0x0001_0120), Some([6.0, 4.0, 6.0, 5.0]));
        assert_eq!(definitions.rect(0), Some([6.0, 4.0, 6.0, 5.0]));
        assert_eq!(definitions.rect(0x0110), Some([4.0, 2.0, 4.0, 3.0]));
        assert_eq!(definitions.rect(0x0420), Some([5.0, 3.0, 5.0, 4.0]));
        assert_eq!(definitions.rect(0x0410), Some([3.0, 1.0, 3.0, 2.0]));
        assert_eq!(definitions.rect(0x0e00), Some([9.0, 7.0, 9.0, 8.0]));

        let update = resource(&[
            (0x0120, [4.0, -5.0, 6.0]),
            (0x0120, [1.0, -2.0, 3.0]),
            (0x017f, [2.0, -3.0, 4.0]),
        ]);
        let definitions = DynamicAvoidanceDefinitions::read([update.as_slice()]).unwrap();
        assert_eq!(definitions.rect(0x0120), Some([3.0, 1.0, 3.0, 2.0]));
        let definitions = DynamicAvoidanceDefinitions::read([pets.as_slice(), &update]).unwrap();
        assert_eq!(definitions.rect(0x0120), None);
        assert_eq!(definitions.rect(0x0110), Some([4.0, 2.0, 4.0, 3.0]));
        assert!(DynamicAvoidanceDefinitions::read([&pets[..pets.len() - 1]]).is_err());
        assert_eq!(
            DynamicAvoidanceDefinitions::read([]).unwrap().rect(0),
            Some([0.125, 0.30, 0.125, 1.20])
        );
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
