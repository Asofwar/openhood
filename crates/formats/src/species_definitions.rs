//! Version 7 Species Definitions rigs and collision dimensions used by the CAS service.

use std::collections::{BTreeMap, BTreeSet};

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

/// Rows the CAS service adds after loading, in this order, for each key its
/// row lookup still misses. They carry [`BUILT_IN_ROW`] and the named rig.
const BUILT_IN_RIGS: [(u32, &[u8]); 9] = [
    (0x101, b"bubody"),
    (0x102, b"purig"),
    (0x104, b"curig"),
    (0x108, b"aurig"),
    (0x110, b"aurig"),
    (0x120, b"aurig"),
    (0x140, b"aurig"),
    (0x220, b"ahrig"),
    (0x420, b"adrig"),
];

/// Foot rectangle, steering offsets with radius, and sides of a row the
/// service builds itself; the same numbers answer a lookup without a row.
const BUILT_IN_ROW: ([f32; 4], [f32; 3], [f32; 4]) = (
    [0.125, 0.30, 0.125, 1.20],
    [0., 0., 0.12],
    [DEFAULT_SIDE; 4],
);

/// Bucket counts the service's hash table grows through.
const BUCKET_PRIMES: [usize; 20] = [
    2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61, 67, 71,
];

/// More resources than this are not tried in every load order.
const MAX_ORDERED_RESOURCES: usize = 6;

/// Growth of the hash table that holds the rows: one bucket at first, at
/// most one row per bucket, and at least twice the buckets on each growth.
#[derive(Clone, Copy)]
struct Buckets {
    count: usize,
    /// Row count above which the next insertion grows the table.
    limit: usize,
}

impl Buckets {
    const EMPTY: Self = Self { count: 1, limit: 0 };

    /// Makes room before `added` rows join `held` rows. Joining a whole
    /// resource asks once for all its rows, including keys already held.
    fn admit(&mut self, held: usize, added: usize) -> Option<()> {
        let wanted = held + added;
        if wanted <= self.limit {
            return Some(());
        }
        let current = if self.count == 1 { 0 } else { self.count };
        if wanted > current {
            let target = wanted.max(current * 2);
            self.count = BUCKET_PRIMES.into_iter().find(|&prime| prime >= target)?;
            self.limit = self.count;
        } else {
            self.limit = current;
        }
        Some(())
    }
}

/// Every bucket count the table can end with. The first resource fills its
/// own table row by row, each later one joins it whole, and the built-in
/// rows follow one by one. The load order of the resources is not
/// established, so every order is tried; `None` when that is not feasible.
fn bucket_counts(resources: &[BTreeSet<u32>], built_in: usize) -> Option<BTreeSet<usize>> {
    fn visit(
        resources: &[BTreeSet<u32>],
        built_in: usize,
        loaded: u32,
        held: &BTreeSet<u32>,
        buckets: Buckets,
        found: &mut BTreeSet<usize>,
    ) -> Option<()> {
        let mut last = true;
        for (index, keys) in resources.iter().enumerate() {
            if loaded & (1 << index) != 0 {
                continue;
            }
            last = false;
            let mut buckets = buckets;
            if loaded == 0 {
                for row in 0..keys.len() {
                    buckets.admit(row, 1)?;
                }
            } else {
                buckets.admit(held.len(), keys.len())?;
            }
            let held = held | keys;
            visit(
                resources,
                built_in,
                loaded | 1 << index,
                &held,
                buckets,
                found,
            )?;
        }
        if last {
            let mut buckets = buckets;
            for row in 0..built_in {
                buckets.admit(held.len() + row, 1)?;
            }
            found.insert(buckets.count);
        }
        Some(())
    }
    if resources.len() > MAX_ORDERED_RESOURCES {
        return None;
    }
    let mut found = BTreeSet::new();
    visit(
        resources,
        built_in,
        0,
        &BTreeSet::new(),
        Buckets::EMPTY,
        &mut found,
    )?;
    Some(found)
}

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
/// Height of the hips used when no row matches.
const DEFAULT_LEGS: f32 = 1.36;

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
pub struct DynamicAvoidanceDefinitions {
    rows: BTreeMap<u32, SpeciesRow>,
    /// Keys and rigs of the built-in rows that complete the installed ones.
    built_in: Vec<(u32, Tgi)>,
    /// Every bucket count the original's table of these rows can have;
    /// `None` when they were not enumerated.
    bucket_counts: Option<BTreeSet<usize>>,
}

struct SpeciesRow {
    rig: Option<Tgi>,
    /// Resources disagree on the rig, so the row may name either.
    rig_conflict: bool,
    rect: Option<[f32; 4]>,
    steering: Option<[f32; 3]>,
    sides: Option<[f32; 4]>,
    legs: Option<[f32; 1]>,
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

fn replaced(rig: Tgi) -> Tgi {
    Tgi {
        instance: RIG_ALIASES
            .iter()
            .find(|(from, _)| *from == rig.instance)
            .map_or(rig.instance, |&(_, to)| to),
        ..rig
    }
}

impl DynamicAvoidanceDefinitions {
    /// Reads version 7 resources. Within each resource, the last row for a key wins.
    pub fn read<'a>(resources: impl IntoIterator<Item = &'a [u8]>) -> Result<Self, Error> {
        let mut definitions = BTreeMap::new();
        let mut resource_keys = Vec::new();
        for bytes in resources {
            let mut rows = BTreeMap::new();
            read_rows(bytes, |key, name, fields| {
                let number = |offset: usize| {
                    f32::from_le_bytes(fields[offset..offset + 4].try_into().unwrap())
                };
                let [forward, backward, width] = [40, 44, 48].map(number);
                let steering = [24, 0, 20].map(number);
                let sides = [4, 8, 12, 16].map(number);
                let legs = [52].map(number);
                rows.insert(
                    key,
                    (
                        rig_key(name),
                        [width, forward, width, -backward],
                        steering,
                        sides,
                        legs,
                    ),
                );
            })?;
            resource_keys.push(rows.keys().copied().collect());
            for (key, (rig, rect, steering, sides, legs)) in rows {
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
                        merge(&mut previous.legs, legs);
                    })
                    .or_insert(SpeciesRow {
                        rig,
                        rig_conflict: false,
                        rect: Some(rect),
                        steering: Some(steering),
                        sides: Some(sides),
                        legs: Some(legs),
                    });
            }
        }
        let mut table = Self {
            rows: definitions,
            built_in: Vec::new(),
            bucket_counts: None,
        };
        table.built_in = BUILT_IN_RIGS
            .into_iter()
            .filter(|&(key, _)| table.selected(key).is_none())
            .filter_map(|(key, name)| Some((key, rig_key(name)?)))
            .collect();
        table.bucket_counts = bucket_counts(&resource_keys, table.built_in.len());
        Ok(table)
    }

    fn selected(&self, flags: u32) -> Option<&SpeciesRow> {
        lookup_keys(flags).iter().find_map(|key| self.rows.get(key))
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

    /// The age and species flags a Steering component takes from its rig: the
    /// key of the first row naming that rig, or 0 when no row does.
    ///
    /// The original walks its hash table of rows bucket by bucket, and a
    /// row's bucket is its key modulo the bucket count, so the row in the
    /// lowest bucket is found first. Rows the walk cannot tell apart (one
    /// bucket, or bucket counts that disagree) are interchangeable when they
    /// agree on species, on being a child and on every dimension steering
    /// reads. Otherwise, or when a row's rig depends on mount order, the
    /// result is `None`.
    pub fn rig_flags(&self, rig: Tgi) -> Option<u32> {
        let rig = replaced(rig);
        if self.rows.values().any(|row| row.rig_conflict) {
            return None;
        }
        let bits = |values: [f32; 4]| values.map(f32::to_bits);
        let (rect, steering, sides) = BUILT_IN_ROW;
        let built_in = (
            Some(bits(rect)),
            Some(steering.map(f32::to_bits)),
            Some(bits(sides)),
        );
        let installed = self.rows.iter().map(|(&key, row)| {
            let dimensions = (
                row.rect.map(bits),
                row.steering.map(|values| values.map(f32::to_bits)),
                row.sides.map(bits),
            );
            (key, row.rig, dimensions)
        });
        let added = self
            .built_in
            .iter()
            .map(|&(key, rig)| (key, Some(rig), built_in));
        let rows: Vec<_> = installed
            .chain(added)
            .filter(|&(_, named, _)| named == Some(rig))
            .map(|(key, _, dimensions)| {
                (
                    key,
                    (key & SPECIES_MASK, key & AGE_MASK == CHILD, dimensions),
                )
            })
            .collect();
        if rows.is_empty() {
            return Some(0);
        }
        // Each bucket count names the rows of its lowest bucket; without a
        // known count any row may come first.
        let mut leading = BTreeMap::new();
        match &self.bucket_counts {
            Some(counts) => {
                for &count in counts {
                    let bucket = |key: u32| key as usize % count;
                    let lowest = rows.iter().map(|&(key, _)| bucket(key)).min();
                    let lowest = rows.iter().filter(|&&(key, _)| Some(bucket(key)) == lowest);
                    leading.extend(lowest.copied());
                }
            }
            None => leading.extend(rows.iter().copied()),
        }
        let mut found = leading.into_iter();
        let (key, traits) = found.next()?;
        found.all(|(_, other)| other == traits).then_some(key)
    }

    /// Whether the rows of a rig name a species other than human. A rig without
    /// a row counts as human.
    pub fn is_animal_rig(&self, rig: Tgi) -> bool {
        let rig = Some(replaced(rig));
        let installed = self.rows.iter().map(|(&key, row)| (key, row.rig));
        let added = self.built_in.iter().map(|&(key, rig)| (key, Some(rig)));
        let mut keys = installed
            .chain(added)
            .filter_map(|(key, named)| (named == rig).then_some(key))
            .peekable();
        keys.peek().is_some() && keys.all(|key| !is_human(key))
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

    /// How high the hips stand over the ground. Returns `None` when mounted
    /// definitions disagree.
    pub fn legs(&self, flags: u32) -> Option<f32> {
        self.selected(flags)
            .map_or(Some(DEFAULT_LEGS), |row| row.legs.map(|[legs]| legs))
    }

    /// Every value [`Self::sides`] can return: the default body, then each
    /// row in key order. `None` stands for a row without sides.
    pub fn every_sides(&self) -> impl Iterator<Item = Option<[f32; 4]>> + '_ {
        std::iter::once(Some([DEFAULT_SIDE; 4])).chain(self.rows.values().map(|row| row.sides))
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
        // Six built-in rows complete the table, which then has 23 buckets;
        // the row in the lowest one is found first.
        assert_eq!(all.sides(0x108), Some(human));
        assert_eq!(all.rig_flags(rig("aurig")), Some(0x108));
        assert_eq!(all.rig_flags(rig("curig")), Some(0x104));
        assert_eq!(all.rig_flags(rig("adrig")), Some(0x440));
        assert_eq!(all.rig_flags(rig("acrig")), Some(0x720));
        // A rig without a row gives no flags at all.
        assert_eq!(all.rig_flags(rig("unknown")), Some(0));
        for (name, animal) in [
            ("aurig", false),
            ("adrig", true),
            ("acrig", true),
            ("unknown", false),
        ] {
            assert_eq!(all.is_animal_rig(rig(name)), animal, "{name}");
        }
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

    /// Rows with these keys, each key with its own dimensions.
    fn keyed(rows: &[(u32, &str)]) -> Vec<u8> {
        let rows: Vec<_> = rows
            .iter()
            .map(|&(key, name)| (key, name, [key as f32, 0.5, 0.5, 0.5, 1.]))
            .collect();
        named(&rows)
    }

    #[test]
    fn rows_sharing_a_rig_are_found_in_bucket_order() {
        let pets = keyed(&[
            (0x101, "bubody"),
            (0x102, "purig"),
            (0x104, "curig"),
            (0x108, "aurig"),
            (0x110, "aurig"),
            (0x120, "aurig"),
            (0x140, "aurig"),
            (0x220, "ahrig"),
            (0x420, "adrig"),
            (0x320, "acrig"),
            (0, "qurig"),
            (0x520, "alrig"),
            (0x404, "cdrig"),
            (0x504, "cdrig"),
            (0x304, "ccrig"),
            (0x440, "adrig"),
            (0x540, "alrig"),
            (0x340, "acrig"),
            (0x240, "ahrig"),
            (0x204, "chrig"),
            (0x620, "abrig"),
            (0x720, "acrig"),
            (0x1020, "one"),
            (0x1120, "two"),
        ]);
        let boats: Vec<_> = (0..14)
            .map(|boat| (0x4020 + boat * 0x100, "boat"))
            .collect();
        let boats = keyed(&boats);
        let rig = |name: &str| rig_key(name.as_bytes()).unwrap();
        // 24 rows read one by one or 14 rows joined by 24 both end with 47 buckets.
        for order in [[&pets, &boats], [&boats, &pets]] {
            let all = DynamicAvoidanceDefinitions::read(order.map(Vec::as_slice)).unwrap();
            assert_eq!(all.rig_flags(rig("aurig")), Some(0x120));
            assert_eq!(all.rig_flags(rig("adrig")), Some(0x440));
            assert_eq!(all.rig_flags(rig("acrig")), Some(0x320));
            assert_eq!(all.rig_flags(rig("alrig")), Some(0x540));
            assert_eq!(all.rig_flags(rig("cdrig")), Some(0x504));
            assert_eq!(all.rig_flags(rig("ahrig")), Some(0x240));
            assert_eq!(all.rig_flags(rig("boat")), Some(0x4420));
        }
    }

    #[test]
    fn an_unsettled_bucket_order_leaves_differing_rows_unresolved() {
        let rig = |name: &str| rig_key(name.as_bytes()).unwrap();
        // Three rows make five buckets, where both dog rows share bucket 1.
        let tied = keyed(&[(0, "qurig"), (0x420, "adrig"), (0x425, "adrig")]);
        let all = DynamicAvoidanceDefinitions::read([tied.as_slice()]).unwrap();
        assert_eq!(all.rig_flags(rig("adrig")), None);
        assert_eq!(all.rig_flags(rig("qurig")), Some(0));
        // Rows that agree need no order.
        let same = named(&[
            (0, "qurig", [0.5; 5]),
            (0x420, "adrig", [0.5; 5]),
            (0x425, "adrig", [0.5; 5]),
        ]);
        let all = DynamicAvoidanceDefinitions::read([same.as_slice()]).unwrap();
        assert_eq!(all.rig_flags(rig("adrig")), Some(0x420));

        // 3 rows joined by 24 make 29 buckets, 24 joined by 3 make 47, and
        // the two tables find different dog rows first.
        let small = keyed(&[(0, "qurig"), (0x420, "adrig"), (0x440, "adrig")]);
        let filler: Vec<_> = (0..24).map(|row| (0x4020 + row * 0x100, "boat")).collect();
        let filler = keyed(&filler);
        let both = DynamicAvoidanceDefinitions::read([small.as_slice(), &filler]).unwrap();
        assert_eq!(both.rig_flags(rig("adrig")), None);
        assert_eq!(both.rig_flags(rig("qurig")), Some(0));
    }

    #[test]
    fn built_in_rows_complete_a_table_without_a_fallback_row() {
        let rig = |name: &str| rig_key(name.as_bytes()).unwrap();
        // Nine built-in rows in eleven buckets.
        let empty = DynamicAvoidanceDefinitions::read([]).unwrap();
        assert_eq!(empty.rig_flags(rig("aurig")), Some(0x108));
        assert_eq!(empty.rig_flags(rig("bubody")), Some(0x101));
        assert_eq!(empty.rig_flags(rig("adrig")), Some(0x420));
        assert_eq!(empty.rig_flags(rig("qurig")), Some(0));
        // An installed adult row joins three built-in rows of the same rig,
        // and a built-in one with other dimensions is found first.
        let adult = keyed(&[(0x120, "aurig")]);
        let all = DynamicAvoidanceDefinitions::read([adult.as_slice()]).unwrap();
        assert_eq!(all.rig_flags(rig("aurig")), Some(0x108));
        assert_eq!(all.sides(0x108), Some([0.25; 4]));
        // A fallback row keeps the built-in rows out.
        let fallback = keyed(&[(0, "qurig"), (0x120, "aurig")]);
        let all = DynamicAvoidanceDefinitions::read([fallback.as_slice()]).unwrap();
        assert_eq!(all.rig_flags(rig("aurig")), Some(0x120));
        assert_eq!(all.rig_flags(rig("adrig")), Some(0));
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
    fn the_legs_come_from_the_row_of_the_body() {
        let table = |legs: f32| {
            let mut bytes = fixture(&[(0x220, [0.; 5])]);
            let start = bytes.len() - ROW_FIELDS_SIZE + 52;
            bytes[start..start + 4].copy_from_slice(&legs.to_le_bytes());
            bytes
        };
        let [first, second] = [1.5, 0.5].map(table);
        let read = |all: &[&[u8]]| DynamicAvoidanceDefinitions::read(all.iter().copied()).unwrap();
        assert_eq!(read(&[&first]).legs(0x220), Some(1.5));
        assert_eq!(read(&[&first]).legs(0x420), Some(1.36));
        assert_eq!(read(&[&first, &second]).legs(0x220), None);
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
