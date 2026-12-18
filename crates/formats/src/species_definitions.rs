//! Version 7 Species Definitions rigs and collision dimensions used by the CAS service.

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
const ROW_FIELDS_SIZE: usize = 108;
const CHILD: u32 = 0x4;

/// Rig instances the CAS service replaces before finding a rig's row: two
/// paddleboat, three speedboat and one water scooter variants.
const RIG_ALIASES: [(u64, u64); 6] = [
    (0xb203_a38d_f358_5286, 0x6e85_9730_0ace_a018),
    (0xea04_bf30_e14b_4b0c, 0x6e85_9730_0ace_a018),
    (0x2704_0617_0b43_54f8, 0xfdc8_e28d_c93b_4e83),
    (0x5b1e_434e_c562_1ffc, 0xfdc8_e28d_c93b_4e83),
    (0x16a8_a48d_4719_8f1c, 0xfdc8_e28d_c93b_4e83),
    (0x46dd_efef_c7d1_f817, 0x05a9_4e17_7b11_d430),
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unrecognized Species Definitions version {0}")]
    Version(u32),
    #[error("invalid Species Definitions resource: {0}")]
    Input(#[from] crate::rcol::Error),
    #[error("unexpected bytes after the Species Definitions rows")]
    Trailing,
    #[error("invalid species collision box")]
    Shape,
}

/// The collision box a Sim of a non-human species gets in the spatial index,
/// in the Sim's local space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeciesBox {
    /// Box centre relative to the Sim's position.
    pub centre: [f32; 3],
    /// Half extents.
    pub half: [f32; 3],
}

/// Whether `flags` (CAS age, gender and species bits) name a species that
/// gets the human capsule rather than a species box.
pub fn is_human(flags: u32) -> bool {
    matches!(flags & SPECIES_MASK, 0 | HUMAN)
}

/// Resolves the collision box of a non-human species.
///
/// Returns `None` for humans (species bits 0 or human). A species without a
/// matching row gets the defaults the CAS service falls back to: 0.25 on
/// each side and a height of 1.
pub fn species_box(bytes: &[u8], flags: u32) -> Result<Option<SpeciesBox>, Error> {
    if is_human(flags) {
        return Ok(None);
    }
    let priorities = lookup_keys(flags);
    let mut best = None;
    read_rows(bytes, |row_key, _, fields| {
        if let Some(rank) = priorities.iter().position(|&key| key == row_key) {
            if best.map_or(true, |(best_rank, _)| rank <= best_rank) {
                best = Some((rank, fields));
            }
        }
    })?;
    let dimensions = match best {
        Some((_, fields)) => dimensions(fields)?,
        None => Dimensions {
            sides: [DEFAULT_SIDE; 4],
            height: DEFAULT_HEIGHT,
        },
    };
    dimensions.shape().map(Some)
}

/// Sides used when no row matches.
const DEFAULT_SIDE: f32 = 0.25;
/// Height used when no row matches.
const DEFAULT_HEIGHT: f32 = 1.0;

/// Row floats 1..=4 (+x, +z, -x, -z extents) and float 14 (height).
struct Dimensions {
    sides: [f32; 4],
    height: f32,
}

impl Dimensions {
    fn shape(&self) -> Result<SpeciesBox, Error> {
        let [plus_x, plus_z, minus_x, minus_z] = self.sides;
        let max = [plus_x, self.height, plus_z];
        let min = [0.0 - minus_x, 0.0, 0.0 - minus_z];
        let centre: [f32; 3] = std::array::from_fn(|axis| (min[axis] + max[axis]) * 0.5);
        let half: [f32; 3] = std::array::from_fn(|axis| (max[axis] - min[axis]) * 0.5);
        if centre
            .into_iter()
            .chain(half)
            .any(|value| !value.is_finite())
        {
            return Err(Error::Shape);
        }
        Ok(SpeciesBox { centre, half })
    }
}

fn dimensions(fields: &[u8]) -> Result<Dimensions, Error> {
    let float = |index: usize| -> Result<f32, Error> {
        let start = index * std::mem::size_of::<f32>();
        fields
            .get(start..start + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .map(f32::from_le_bytes)
            .ok_or(Error::Shape)
    };
    Ok(Dimensions {
        sides: [float(1)?, float(2)?, float(3)?, float(4)?],
        height: float(14)?,
    })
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

fn read_rows<'a>(
    bytes: &'a [u8],
    mut visit: impl FnMut(u32, &'a [u8], &'a [u8]),
) -> Result<(), Error> {
    let mut reader = Reader::new(bytes, "Species Definitions");
    let version = reader.word()?;
    if version != 7 {
        return Err(Error::Version(version));
    }
    let row_count = reader.count()?;
    for _ in 0..row_count {
        let row_key = reader.word()?;
        let [rig_length] = reader.array()?;
        let rig = reader.take(usize::from(rig_length))?;
        let [pose_length] = reader.array()?;
        reader.skip(usize::from(pose_length))?;
        visit(row_key, rig, reader.take(ROW_FIELDS_SIZE)?);
    }
    if !reader.remaining().is_empty() {
        return Err(Error::Trailing);
    }
    Ok(())
}

/// CAS rigs and dimensions. A conflict in one field leaves the others usable.
pub struct DynamicAvoidanceDefinitions(BTreeMap<u32, SpeciesRow>);

struct SpeciesRow {
    rig: Option<Tgi>,
    /// Resources disagree on the rig, so the row may name either.
    rig_conflict: bool,
    rect: Option<[f32; 4]>,
    steering: Option<[f32; 3]>,
    sides: Option<[f32; 4]>,
}

/// A named resource can end in an explicit hexadecimal hash after the last underscore.
fn explicit_hash(name: &str, wide: bool) -> Option<u64> {
    let suffix = name.rsplit('_').next()?;
    let hex = match suffix
        .strip_prefix("0x")
        .or_else(|| suffix.strip_prefix("0X"))
    {
        Some(hex) => hex,
        None if suffix.as_bytes().first()?.is_ascii_digit() => suffix,
        None => return None,
    };
    if hex.len() != 8 && !(wide && hex.len() == 16) {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

/// The table uses ASCII resource names, optionally qualified as group!instance.ext.
fn rig_key(bytes: &[u8]) -> Option<Tgi> {
    if bytes.is_empty() || !bytes.is_ascii() {
        return None;
    }
    let name = std::str::from_utf8(bytes).ok()?.split('.').next()?;
    let (group, name) = match name.split_once('!') {
        Some((group, name)) => {
            let group = if group.is_empty() {
                u32::MAX
            } else if let Some(value) = explicit_hash(group, false) {
                value as u32
            } else {
                let hash = group.bytes().fold(0x811c_9dc5u32, |hash, byte| {
                    hash.wrapping_mul(0x0100_0193) ^ u32::from(byte.to_ascii_lowercase())
                });
                (hash & 0x00ff_ffff) ^ (hash >> 24)
            };
            (group, name)
        }
        None => (0, name),
    };
    let instance = if name.is_empty() {
        u64::MAX
    } else {
        explicit_hash(name, true).unwrap_or_else(|| {
            name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
                hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
            })
        })
    };
    Some(Tgi {
        type_id: crate::types::RIG,
        group,
        instance,
    })
}

fn merge<const N: usize>(current: &mut Option<[f32; N]>, incoming: [f32; N]) {
    if current.is_some_and(|value| value.map(f32::to_bits) != incoming.map(f32::to_bits)) {
        *current = None;
    }
}

impl DynamicAvoidanceDefinitions {
    /// Reads version 7 resources. Within each resource, the last row for a key wins.
    pub fn read<'a>(resources: impl IntoIterator<Item = &'a [u8]>) -> Result<Self, Error> {
        let mut definitions = BTreeMap::new();
        for bytes in resources {
            let mut rows = BTreeMap::new();
            read_rows(bytes, |key, name, fields| {
                let number = |offset: usize| {
                    f32::from_le_bytes(fields[offset..offset + 4].try_into().unwrap())
                };
                let [forward, backward, width] = [40, 44, 48].map(number);
                let steering = [24, 0, 20].map(number);
                let sides = [4, 8, 12, 16].map(number);
                rows.insert(
                    key,
                    (
                        rig_key(name),
                        [width, forward, width, -backward],
                        steering,
                        sides,
                    ),
                );
            })?;
            for (key, (rig, rect, steering, sides)) in rows {
                definitions
                    .entry(key)
                    .and_modify(|previous: &mut SpeciesRow| {
                        if previous.rig != rig {
                            previous.rig = None;
                            previous.rig_conflict = true;
                        }
                        merge(&mut previous.rect, rect);
                        merge(&mut previous.steering, steering);
                        merge(&mut previous.sides, sides);
                    })
                    .or_insert(SpeciesRow {
                        rig,
                        rig_conflict: false,
                        rect: Some(rect),
                        steering: Some(steering),
                        sides: Some(sides),
                    });
            }
        }
        Ok(Self(definitions))
    }

    fn selected(&self, flags: u32) -> Option<&SpeciesRow> {
        lookup_keys(flags).iter().find_map(|key| self.0.get(key))
    }

    /// Resolves a rig from the selected row, without guessing an age or species family.
    pub fn rig(&self, flags: u32) -> Option<Tgi> {
        self.selected(flags)?.rig
    }

    /// Reading a SIMO sets the rig on the age read and again on the species read.
    /// A miss on the latter leaves the previously selected rig in the outfit.
    pub fn outfit_rig(&self, flags: u32) -> Option<Tgi> {
        self.selected(flags)
            .or_else(|| self.selected(flags & AGE_MASK))?
            .rig
    }

    /// The age and species flags a Steering component of a Sim takes from its
    /// rig: the key of the row naming that rig, or 0 when no row does.
    ///
    /// The original returns the first such row in its hash table. Rows sharing
    /// a rig are interchangeable when they agree on species, on being a child
    /// and on every dimension steering reads; otherwise, or when a row's rig
    /// depends on mount order, the result is `None`.
    pub fn rig_flags(&self, rig: Tgi) -> Option<u32> {
        let rig = Tgi {
            instance: RIG_ALIASES
                .iter()
                .find(|(from, _)| *from == rig.instance)
                .map_or(rig.instance, |&(_, to)| to),
            ..rig
        };
        let traits = |key: u32, row: &SpeciesRow| {
            (
                key & SPECIES_MASK,
                key & AGE_MASK == CHILD,
                row.rect.map(|v| v.map(f32::to_bits)),
                row.steering.map(|v| v.map(f32::to_bits)),
                row.sides.map(|v| v.map(f32::to_bits)),
            )
        };
        let mut found: Option<(u32, _)> = None;
        for (&key, row) in &self.0 {
            if row.rig_conflict {
                return None;
            }
            if row.rig != Some(rig) {
                continue;
            }
            match &found {
                None => found = Some((key, traits(key, row))),
                Some((_, first)) if *first == traits(key, row) => {}
                Some(_) => return None,
            }
        }
        Some(found.map_or(0, |(key, _)| key))
    }

    /// Returns the two consecutive foot boundary Vector2 values in the native Rect layout.
    /// Returns `None` when the selected row differs between resources and depends on mount order.
    pub fn rect(&self, flags: u32) -> Option<[f32; 4]> {
        self.selected(flags)
            .map_or(Some([0.125, 0.30, 0.125, 1.20]), |row| row.rect)
    }

    /// Returns front offset, rear offset and radius before route direction is applied.
    /// Returns `None` when these three fields depend on mount order.
    pub fn steering(&self, flags: u32) -> Option<[f32; 3]> {
        self.selected(flags)
            .map_or(Some([0., 0., 0.12]), |row| row.steering)
    }

    /// Body extents along local +X, +Z, -X and -Z before any expansion.
    /// Returns `None` when mounted definitions disagree on these extents.
    pub fn sides(&self, flags: u32) -> Option<[f32; 4]> {
        self.selected(flags)
            .map_or(Some([DEFAULT_SIDE; 4]), |row| row.sides)
    }

    /// Every value [`Self::sides`] can return: the default body, then each
    /// row in key order. `None` stands for a row without sides.
    pub fn every_sides(&self) -> impl Iterator<Item = Option<[f32; 4]>> + '_ {
        std::iter::once(Some([DEFAULT_SIDE; 4])).chain(self.0.values().map(|row| row.sides))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Rows with floats 1..=4 set to the four sides and float 14 to the
    /// height; float 0 is filled with a marker that must not be read.
    fn fixture(rows: &[(u32, [f32; 5])]) -> Vec<u8> {
        let mut bytes = 7_u32.to_le_bytes().to_vec();
        bytes.extend((rows.len() as u32).to_le_bytes());
        for &(key, [plus_x, plus_z, minus_x, minus_z, height]) in rows {
            bytes.extend(key.to_le_bytes());
            bytes.extend(b"\x03rig\x04pose");
            bytes.extend(99.0_f32.to_le_bytes());
            for number in [plus_x, plus_z, minus_x, minus_z] {
                bytes.extend(number.to_le_bytes());
            }
            bytes.extend([0; 9 * 4]);
            bytes.extend(height.to_le_bytes());
            bytes.extend([0; 12 * 4]);
        }
        bytes
    }

    #[test]
    fn resolves_rigs_from_the_same_age_and_species_rows_as_the_body() {
        let mut table = fixture(&[(0x120, [0.; 5]), (0x17f, [1.; 5]), (0x110, [2.; 5])]);
        let stride = 4 + b"\x03rig\x04pose".len() + ROW_FIELDS_SIZE;
        let second = 13 + stride;
        table[second..second + 3].copy_from_slice(b"AGE");
        let third = second + stride;
        table[third..third + 3].copy_from_slice(b"RiG");
        let all = DynamicAvoidanceDefinitions::read([table.as_slice()]).unwrap();
        let rig = Tgi {
            type_id: crate::types::RIG,
            group: 0,
            instance: 0xd8a2_cd18_6b7e_3a1d,
        };
        assert_eq!(all.rig(0x2110), Some(rig));
        assert_eq!(all.rig(0), Some(rig));
        assert_eq!(all.rig(0x1004), rig_key(b"AGE"));
        assert_ne!(all.rig(0x1004), Some(rig));
        assert_eq!(all.rig(0x420), None);
        assert_eq!(all.outfit_rig(0x420), Some(rig));
        let mut conflict = table.clone();
        conflict[third..third + 3].copy_from_slice(b"BAD");
        let both = DynamicAvoidanceDefinitions::read([table.as_slice(), &conflict]).unwrap();
        assert_eq!(both.rig(0x2110), None);
        assert_eq!(both.outfit_rig(0x2110), None);
        assert_eq!(both.rig(0), Some(rig));
        assert_eq!(both.rect(0x2110), all.rect(0x2110));
    }

    /// Like [`fixture`], with a rig name per row.
    fn named(rows: &[(u32, &str, [f32; 5])]) -> Vec<u8> {
        let plain = fixture(
            &rows
                .iter()
                .map(|&(key, _, row)| (key, row))
                .collect::<Vec<_>>(),
        );
        let stride = 4 + b"\x03rig\x04pose".len() + ROW_FIELDS_SIZE;
        let mut bytes = plain[..8].to_vec();
        for (row, &(_, name, _)) in plain[8..].chunks(stride).zip(rows) {
            bytes.extend(&row[..4]);
            bytes.push(name.len() as u8);
            bytes.extend(name.as_bytes());
            bytes.extend(&row[8..]);
        }
        bytes
    }

    #[test]
    fn a_rig_names_the_row_its_steering_reads() {
        let human = [0.25, 0.25, 0.25, 0.25];
        let table = named(&[
            (0x120, "aurig", [0.25, 0.25, 0.25, 0.25, 1.8]),
            (0x108, "aurig", [0.25, 0.25, 0.25, 0.25, 1.4]),
            (0x104, "curig", [0.25, 0.25, 0.25, 0.25, 1.1]),
            (0x420, "adrig", [0.175, 0.5, 0.175, 0.65, 0.8]),
            (0x440, "adrig", [0.175, 0.5, 0.175, 0.6, 0.5]),
            (0x320, "acrig", [0.1, 0.225, 0.1, 0.325, 0.5]),
            (0x720, "acrig", [0.1, 0.225, 0.1, 0.325, 0.4]),
            (0xc20, "paddleboat_rig", [1.1, 1.9, 1.1, 1.8, 1.]),
        ]);
        let all = DynamicAvoidanceDefinitions::read([table.as_slice()]).unwrap();
        let rig = |name: &str| rig_key(name.as_bytes()).unwrap();
        // Ages sharing a rig differ only in height, which steering never reads.
        assert_eq!(all.sides(0x108), Some(human));
        assert_eq!(all.rig_flags(rig("aurig")), Some(0x108));
        assert_eq!(all.rig_flags(rig("curig")), Some(0x104));
        // Which of two different rows the original finds first is not established.
        assert_eq!(all.rig_flags(rig("adrig")), None);
        assert_eq!(all.rig_flags(rig("acrig")), None);
        // A rig without a row gives no flags at all.
        assert_eq!(all.rig_flags(rig("unknown")), Some(0));
        let alias = Tgi {
            instance: 0xb203_a38d_f358_5286,
            ..rig("paddleboat_rig")
        };
        assert_eq!(all.rig_flags(alias), Some(0xc20));
        let other_type = Tgi {
            type_id: 0,
            ..rig("aurig")
        };
        assert_eq!(all.rig_flags(other_type), Some(0));
        // A row whose rig depends on mount order might name any rig.
        let renamed = named(&[(0x120, "other", [0.25, 0.25, 0.25, 0.25, 1.8])]);
        let both = DynamicAvoidanceDefinitions::read([table.as_slice(), &renamed]).unwrap();
        assert_eq!(both.rig_flags(rig("curig")), None);
    }

    #[test]
    fn rig_names_can_specify_group_instance_and_extension() {
        let key = rig_key(b"0x89abcdef!rig_0x0123456789ABCDEF.rig").unwrap();
        assert_eq!(key.group, 0x89ab_cdef);
        assert_eq!(key.instance, 0x0123_4567_89ab_cdef);
        assert_eq!(rig_key(b"01234567").unwrap().instance, 0x0123_4567);
        assert_eq!(rig_key(b"RIG.rig"), rig_key(b"rig"));
        assert_eq!(rig_key(b""), None);
    }

    #[test]
    fn selects_species_and_age_before_generic_fallback() {
        let bytes = fixture(&[
            (0, [2.0, 2.0, 2.0, 2.0, 2.0]),
            (0x520, [2.0, 4.0, 6.0, 8.0, 10.0]),
        ]);
        let centre = |flags| species_box(&bytes, flags).unwrap().map(|b| b.centre);
        assert_eq!(centre(0x0001_0520), Some([-2.0, 5.0, -2.0]));
        assert_eq!(centre(0x500), Some([-2.0, 5.0, -2.0]));
        assert_eq!(centre(0x540), Some([0.0, 1.0, 0.0]));
        assert_eq!(centre(0x420), Some([0.0, 1.0, 0.0]));
        assert_eq!(centre(0x120), None);
        assert_eq!(centre(0x20), None);
    }

    #[test]
    fn little_dog_rows_give_the_game_box() {
        let bytes = fixture(&[(0x520, [0.1, 0.225, 0.1, 0.3, 0.5])]);
        let shape = species_box(&bytes, 0x520).unwrap().unwrap();
        assert_eq!(shape.centre, [0.0, 0.25, (-0.3_f32 + 0.225) * 0.5]);
        assert_eq!(
            shape.half,
            [(0.1_f32 + 0.1) * 0.5, 0.25, (0.225_f32 + 0.3) * 0.5]
        );
        assert!((shape.centre[2] + 0.0375).abs() < 1e-6);
        assert!((shape.half[2] - 0.2625).abs() < 1e-6);
    }

    #[test]
    fn species_without_a_row_take_the_defaults() {
        let bytes = fixture(&[(0x110, [0.25, 0.25, 0.25, 0.25, 1.8])]);
        let shape = species_box(&bytes, 0x520).unwrap().unwrap();
        assert_eq!(shape.centre, [0.0, 0.5, 0.0]);
        assert_eq!(shape.half, [0.25, 0.5, 0.25]);
    }

    #[test]
    fn obstacle_sides_use_the_original_offsets_and_conflict_independently() {
        let a = fixture(&[(0x520, [0.111, 0.222, 1.5, 0.002, 2.])]);
        let b = fixture(&[(0x520, [0.110, 0.222, 1.5, 0.002, 2.])]);
        let table = DynamicAvoidanceDefinitions::read([a.as_slice()]).unwrap();
        assert_eq!(table.sides(0x520), Some([0.111, 0.222, 1.5, 0.002]));
        assert_eq!(table.rect(0x520), Some([0.; 4]));
        assert_eq!(table.sides(0x420), Some([0.25; 4]));
        let mixed = DynamicAvoidanceDefinitions::read([a.as_slice(), &b]).unwrap();
        assert_eq!(mixed.sides(0x520), None);
        assert!(mixed.steering(0x520).is_some());
        assert!(mixed.rect(0x520).is_some());
    }

    #[test]
    fn every_sides_lists_the_default_body_then_each_row() {
        let a = fixture(&[(0x520, [0.111, 0.222, 1.5, 0.002, 2.])]);
        let b = fixture(&[(0x520, [0.110, 0.222, 1.5, 0.002, 2.])]);
        let table = DynamicAvoidanceDefinitions::read([a.as_slice()]).unwrap();
        assert_eq!(
            table.every_sides().collect::<Vec<_>>(),
            [Some([0.25; 4]), Some([0.111, 0.222, 1.5, 0.002])]
        );
        let mixed = DynamicAvoidanceDefinitions::read([a.as_slice(), &b]).unwrap();
        assert_eq!(
            mixed.every_sides().collect::<Vec<_>>(),
            [Some([0.25; 4]), None]
        );
    }

    #[test]
    fn steering_uses_both_offsets_and_radius_independently_of_avoidance() {
        fn dimensions(rows: &[(u32, [f32; 3])]) -> Vec<u8> {
            let keys = rows
                .iter()
                .map(|(key, _)| (*key, [1.; 5]))
                .collect::<Vec<_>>();
            let mut bytes = fixture(&keys);
            let stride = 4 + b"\x03rig\x04pose".len() + ROW_FIELDS_SIZE;
            for (row, (_, values)) in rows.iter().enumerate() {
                let start = 8 + (row + 1) * stride - ROW_FIELDS_SIZE;
                for (field, value) in [6, 0, 5].into_iter().zip(values) {
                    let offset = start + field * 4;
                    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
                }
            }
            bytes
        }
        let first = dimensions(&[
            (0x0120, [99.; 3]),
            (0x0120, [3., -2., 1.]),
            (0x017f, [4., -3., 2.]),
            (0xcf20, [5., -4., 3.]),
            (0xcf7f, [6., -5., 4.]),
            (0, [7., -6., 5.]),
        ]);
        let data = DynamicAvoidanceDefinitions::read([first.as_slice()]).unwrap();
        assert_eq!(data.steering(0), Some([3., -2., 1.]));
        assert_eq!(data.steering(0x114), Some([4., -3., 2.]));
        assert_eq!(data.steering(0x520), Some([5., -4., 3.]));
        assert_eq!(data.steering(0x510), Some([6., -5., 4.]));
        let second = dimensions(&[(0x0120, [3., -2., 4.]), (0, [7., -6., 5.])]);
        let data = DynamicAvoidanceDefinitions::read([first.as_slice(), &second]).unwrap();
        assert_eq!(data.steering(0), None);
        assert!(data.rect(0).is_some());
        let data = DynamicAvoidanceDefinitions::read([second.as_slice()]).unwrap();
        assert_eq!(data.steering(0x510), Some([7., -6., 5.]));
        assert_eq!(
            DynamicAvoidanceDefinitions::read([]).unwrap().steering(0),
            Some([0., 0., 0.12])
        );
    }

    #[test]
    fn selects_and_packs_foot_boundary_rect() {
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
        assert!(definitions.steering(0x0120).is_some());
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
        assert!(species_box(&bytes[..bytes.len() - 1], 0x520).is_err());
        assert!(species_box(&bytes, 0x520).is_err());
    }

    proptest! {
        #[test]
        fn incomplete_or_unrecognized_resources_do_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
            let _ = species_box(&bytes, 0x520);
        }
    }
}
