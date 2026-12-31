//! Native world manager lists, layer descriptors and lot pool and platform owners.

use super::{skip_utf16, Error, Reader};

/// Resource keyed by a lot instance, group zero.
pub const PLATFORMS_TYPE: u32 = 0x0a29_d05f;

/// Pool manager keyed by a lot instance, group zero.
pub const POOLS_TYPE: u32 = 0x065b_8b38;

/// Chimney stacks keyed by lot instance, group zero.
pub const CHIMNEYS_TYPE: u32 = 0x04f6_6bcc;

/// Rugs keyed by lot instance, group zero.
pub const RUGS_TYPE: u32 = 0x0639_3f5d;

/// A rug on a lot. The list of the lot holds its rugs in the order in which
/// they were laid, the oldest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rug {
    pub id: u64,
    /// The first X and Z tile under it, then the ends past the last ones.
    pub tiles: [u8; 4],
    /// How many rugs lie under it, one upon the other.
    pub order: u16,
    pub level: i8,
    /// Zero in every list seen. What it means is unknown.
    pub flag: u8,
}

const RUG_ROW: usize = 16;

/// Version 1 stores a u32 count at offset 4 and rows of 16 bytes: the object
/// GUID, four bytes of tiles, the u16 order, the level and a byte of unknown
/// meaning.
pub fn rugs(bytes: &[u8]) -> Result<Vec<Rug>, Error> {
    let mut reader = Reader::new(bytes, "rug list");
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: "rug list",
            version,
        });
    }
    let count = reader.count()?;
    if count.checked_mul(RUG_ROW) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("rug list length"));
    }
    (0..count)
        .map(|_| {
            let id = u64::from_le_bytes(reader.array()?);
            let tiles = reader.array()?;
            let order = u16::from_le_bytes(reader.array()?);
            let [level, flag] = reader.array()?;
            Ok(Rug {
                id,
                tiles,
                order,
                level: level as i8,
                flag,
            })
        })
        .collect()
}

/// The reverse of [`rugs`].
pub fn write_rugs(rugs: &[Rug]) -> Vec<u8> {
    let mut out = [1, rugs.len() as u32].map(u32::to_le_bytes).concat();
    for rug in rugs {
        out.extend(rug.id.to_le_bytes());
        out.extend(rug.tiles);
        out.extend(rug.order.to_le_bytes());
        out.extend([rug.level as u8, rug.flag]);
    }
    out
}

/// The rugs of a library lot name an object by its place in the ID list of
/// that lot. This gives the list of a world, where `ids` are the new objects
/// and `tiles` turns a rectangle with the lot. A rug outside the list is left
/// out.
pub fn place_rugs(
    bytes: &[u8],
    ids: &[u64],
    tiles: impl Fn([u8; 4]) -> [u8; 4],
) -> Result<Vec<u8>, Error> {
    let placed = |rug: Rug| {
        let id = *ids.get(usize::try_from(rug.id).ok()?)?;
        let tiles = tiles(rug.tiles);
        (id != 0).then_some(Rug { id, tiles, ..rug })
    };
    let rugs: Vec<_> = rugs(bytes)?.into_iter().filter_map(placed).collect();
    Ok(write_rugs(&rugs))
}

/// The reverse of [`place_rugs`]: an object that `ids` lacks becomes -1.
pub fn library_rugs(rugs: &[Rug], ids: &[u64]) -> Vec<u8> {
    let place = |id| ids.iter().position(|&known| known == id);
    let rows = rugs.iter().map(|rug| Rug {
        id: place(rug.id).map_or(u64::MAX, |place| place as u64),
        ..*rug
    });
    write_rugs(&rows.collect::<Vec<_>>())
}

/// The opaque key of a stack and its members from the hearth to the cap.
type ChimneyRow<T> = ([u8; 4], Vec<T>);

/// Version 1 stores a u32 count at offset 4. Each row has an opaque u32
/// stack key, a u8 member count and that many little-endian object GUIDs.
pub fn chimney_stacks(bytes: &[u8]) -> Result<Vec<Vec<u64>>, Error> {
    let rows = chimney_rows(bytes, u64::from_le_bytes)?;
    Ok(rows.into_iter().map(|(_, stack)| stack).collect())
}

/// The chimneys of a library lot name an object by its place in the ID list of
/// that lot. This gives the list of a world, where `ids` are the new objects.
/// A member outside the list is left out, and its stack stays.
pub fn place_chimneys(bytes: &[u8], ids: &[u64]) -> Result<Vec<u8>, Error> {
    let id = |place: i32| ids.get(usize::try_from(place).ok()?).copied();
    let rows = chimney_rows(bytes, i32::from_le_bytes)?
        .into_iter()
        .map(|(key, stack)| (key, stack.into_iter().filter_map(id).collect()));
    Ok(write_chimneys(rows.collect(), u64::to_le_bytes))
}

/// The reverse of [`place_chimneys`]: an object that `ids` lacks becomes -1.
pub fn library_chimneys(bytes: &[u8], ids: &[u64]) -> Result<Vec<u8>, Error> {
    let place = |id| {
        let place = ids.iter().position(|&known| known == id);
        place.and_then(|at| i32::try_from(at).ok()).unwrap_or(-1)
    };
    let rows = chimney_rows(bytes, u64::from_le_bytes)?
        .into_iter()
        .map(|(key, stack)| (key, stack.into_iter().map(place).collect()));
    Ok(write_chimneys(rows.collect(), i32::to_le_bytes))
}

fn write_chimneys<T: Copy, const N: usize>(
    rows: Vec<ChimneyRow<T>>,
    bytes: fn(T) -> [u8; N],
) -> Vec<u8> {
    let mut out = [1, rows.len() as u32].map(u32::to_le_bytes).concat();
    for (key, stack) in rows {
        out.extend(key);
        // The rows come from a list that counts its members in a byte.
        out.push(stack.len() as u8);
        out.extend(stack.into_iter().flat_map(bytes));
    }
    out
}

fn chimney_rows<T, const N: usize>(
    bytes: &[u8],
    member: fn([u8; N]) -> T,
) -> Result<Vec<ChimneyRow<T>>, Error> {
    let mut reader = Reader::new(bytes, "chimney manager");
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: "chimney manager",
            version,
        });
    }
    let count = reader.count()?;
    if count > reader.remaining().len() / 5 {
        return Err(Error::Invalid("chimney stack count"));
    }
    let mut stacks = Vec::new();
    for _ in 0..count {
        let key = reader.array()?;
        let members = usize::from(reader.array::<1>()?[0]);
        if members > reader.remaining().len() / N {
            return Err(Error::Invalid("chimney member count"));
        }
        let stack = (0..members)
            .map(|_| reader.array().map(member))
            .collect::<Result<Vec<_>, _>>()?;
        stacks.push((key, stack));
    }
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("trailing chimney data"));
    }
    Ok(stacks)
}

/// Whether a platform or pool list has nothing but its version. A lot of the
/// library has such lists: the original makes the owners when it places the lot.
pub fn version_only(bytes: &[u8]) -> bool {
    bytes.len() == 4
}

/// Owners in signed pool ID order. A later row for the same ID replaces its owner.
pub fn pool_owners(bytes: &[u8]) -> Result<Vec<u64>, Error> {
    Ok(pool_rooms(bytes)?.into_values().collect())
}

/// Signed room IDs and their current owners, including duplicate replacement.
pub fn pool_rooms(bytes: &[u8]) -> Result<std::collections::BTreeMap<i16, u64>, Error> {
    let mut reader = Reader::new(bytes, "pool manager");
    let version = reader.word()?;
    if version_only(bytes) {
        return Ok(std::collections::BTreeMap::new());
    }
    let count = reader.count()?;
    let tail = usize::from(version == 6);
    if count.checked_mul(14).and_then(|n| n.checked_add(tail)) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("pool manager length"));
    }
    let mut owners = std::collections::BTreeMap::new();
    for _ in 0..count {
        let pool = i16::from_le_bytes(reader.array()?);
        reader.skip(4)?;
        owners.insert(pool, u64::from_le_bytes(reader.array()?));
    }
    reader.skip(tail)?;
    Ok(owners)
}

/// Platform manager version 1, retaining owner IDs in serialized order.
pub fn platform_owners(bytes: &[u8]) -> Result<Vec<u64>, Error> {
    let mut reader = Reader::new(bytes, "platform manager");
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: "platform manager",
            version,
        });
    }
    if version_only(bytes) {
        return Ok(Vec::new());
    }
    let count = reader.count()?;
    if count.checked_mul(14) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("platform manager length"));
    }
    (0..count)
        .map(|_| {
            reader.skip(6)?;
            Ok(u64::from_le_bytes(reader.array()?))
        })
        .collect()
}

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
    fn chimney_members_retain_order_and_length_boundaries() {
        let mut bytes = [1u32, 2, 4].map(u32::to_le_bytes).concat();
        bytes.push(2);
        bytes.extend(999u64.to_le_bytes());
        bytes.extend(u64::MAX.to_le_bytes());
        bytes.extend(8u32.to_le_bytes());
        bytes.push(1);
        bytes.extend(123u64.to_le_bytes());
        assert_eq!(
            chimney_stacks(&bytes).unwrap(),
            [vec![999, u64::MAX], vec![123]]
        );
        for end in 0..bytes.len() {
            assert!(chimney_stacks(&bytes[..end]).is_err());
        }
        bytes.push(0);
        assert!(chimney_stacks(&bytes).is_err());
    }

    #[test]
    fn the_chimneys_of_a_library_lot_name_the_places_of_its_objects() {
        let list = |stacks: &[&[i32]]| {
            let mut bytes = [1, stacks.len() as u32].map(u32::to_le_bytes).concat();
            for stack in stacks {
                bytes.extend([4, 3, 2, 1, stack.len() as u8]);
                bytes.extend(stack.iter().flat_map(|place| place.to_le_bytes()));
            }
            bytes
        };
        let library = list(&[&[2, 0, -1, 3], &[], &[1]]);
        assert!(chimney_stacks(&library).is_err());
        let placed = place_chimneys(&library, &[70, 80, 90]).unwrap();
        assert_eq!(
            chimney_stacks(&placed).unwrap(),
            [vec![90, 70], vec![], vec![80]]
        );
        assert_eq!(placed[8..12], [4, 3, 2, 1], "the key of a stack");
        let back = library_chimneys(&placed, &[80, 90]).unwrap();
        assert_eq!(back, list(&[&[1, -1], &[], &[0]]));
        assert!(place_chimneys(&placed, &[70]).is_err());
        assert!(place_chimneys(&library[..library.len() - 1], &[70]).is_err());
    }

    #[test]
    fn rugs_keep_their_rows_and_name_places_in_a_library_lot() {
        let rug = |id, order| Rug {
            id,
            tiles: [3, 4, 5, 7],
            order,
            level: -1,
            flag: 9,
        };
        let list = [rug(u64::MAX - 1, 0), rug(80, 0x0201)];
        let bytes = write_rugs(&list);
        assert_eq!(bytes[..8], [1, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(bytes[24 + 8..], [3, 4, 5, 7, 1, 2, 0xff, 9]);
        assert_eq!(rugs(&bytes).unwrap(), list);
        for end in 0..bytes.len() {
            assert!(rugs(&bytes[..end]).is_err());
        }
        assert!(rugs(&[&bytes[..], &[0]].concat()).is_err());
        assert!(rugs(&[&[2], &bytes[1..]].concat()).is_err());

        let library = library_rugs(&list, &[70, 80]);
        assert_eq!(rugs(&library).unwrap(), [rug(u64::MAX, 0), rug(1, 0x0201)]);
        let turned = |[a, b, c, d]: [u8; 4]| [b, a, d, c];
        let placed = place_rugs(&library, &[700, 800], turned).unwrap();
        let mut second = rug(800, 0x0201);
        second.tiles = [4, 3, 7, 5];
        assert_eq!(rugs(&placed).unwrap(), [second]);
    }

    #[test]
    fn pool_rows_replace_duplicate_ids_and_only_version_six_has_a_tail() {
        let wide = 0x1234_5678_90ab_cdefu64;
        let mut bytes = [7u32, 3].map(u32::to_le_bytes).concat();
        for (id, owner) in [(1i16, 900), (-2, wide), (1, 100)] {
            bytes.extend(id.to_le_bytes());
            bytes.extend([0xa5; 4]);
            bytes.extend(owner.to_le_bytes());
        }
        assert_eq!(pool_owners(&bytes).unwrap(), [wide, 100]);
        for end in (0..bytes.len()).filter(|&end| end != 4) {
            assert!(pool_owners(&bytes[..end]).is_err());
        }
        bytes[0] = 6;
        assert!(pool_owners(&bytes).is_err());
        bytes.push(1);
        assert_eq!(pool_owners(&bytes).unwrap(), [wide, 100]);
        bytes[0] = 7;
        assert!(pool_owners(&bytes).is_err());
    }

    #[test]
    fn platform_rows_keep_wide_guids_and_reject_incomplete_payloads() {
        let owners = [0x1234_5678_90ab_cdefu64, 1234];
        let mut bytes = [1u32, 2].map(u32::to_le_bytes).concat();
        for owner in owners {
            bytes.extend([0xa5; 6]);
            bytes.extend(owner.to_le_bytes());
        }
        assert_eq!(platform_owners(&bytes).unwrap(), owners);
        for end in (0..bytes.len()).filter(|&end| end != 4) {
            assert!(platform_owners(&bytes[..end]).is_err());
        }
        bytes[0] = 2;
        assert!(matches!(
            platform_owners(&bytes),
            Err(Error::Version { .. })
        ));
    }

    /// The lots of the library have the lists in this form.
    #[test]
    fn a_list_of_only_a_version_has_no_owners() {
        let word = |version: u32| version.to_le_bytes();
        assert_eq!(platform_owners(&word(1)).unwrap(), []);
        assert_eq!(pool_owners(&word(7)).unwrap(), []);
        assert!(pool_rooms(&word(7)).unwrap().is_empty());
        assert!(version_only(&word(1)));
        assert!(!version_only(&[1u32, 0].map(u32::to_le_bytes).concat()));
        assert!(matches!(
            platform_owners(&word(2)),
            Err(Error::Version { .. })
        ));
    }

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
            let _ = platform_owners(&bytes);
            let _ = pool_owners(&bytes);
            let _ = chimney_stacks(&bytes);
        }
    }
}
