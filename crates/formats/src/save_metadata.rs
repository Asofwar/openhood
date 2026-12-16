use thiserror::Error;

/// DBPF resource type for the Neighborhood Active Household metadata.
pub const RESOURCE_TYPE: u32 = 0x628A_788F;

/// Save header that names the installed world underlying the active neighborhood.
pub const WORLD_FILE_KEY: oh_dbpf::Tgi = oh_dbpf::Tgi {
    type_id: 0x03E8_0CDC,
    group: 1,
    instance: 1,
};

/// Identifiers recorded for the active household and its lot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActiveHousehold {
    /// Saved active household identifier.
    pub household_id: u64,
    /// Saved active lot identifier.
    pub lot_id: u64,
}

/// Menu metadata available in the verified version 3 prefix.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HouseholdMetadata {
    /// Name of the saved world.
    pub world_name: String,
    /// Name of the saved household.
    pub household_name: String,
    /// Identifiers of the saved household and its lot.
    pub active_household: ActiveHousehold,
}

/// Failure to read a save metadata prefix.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum Error {
    /// This version has no verified layout.
    #[error("unsupported active household metadata version {0}")]
    Version(u32),
    /// A field extends past the available bytes.
    #[error("truncated save metadata")]
    Truncated,
    /// A length-prefixed name contains invalid UTF-16.
    #[error("invalid UTF-16 in save metadata")]
    Utf16,
    /// Missing header marker, unknown byte order or missing world file name.
    #[error("invalid saved world file header")]
    WorldHeader,
    /// The word preceding the identifiers has an unknown layout.
    #[error("unsupported field before active household identifiers")]
    UnsupportedField,
}

/// Reads the version 3 identity prefix. The suffix is opaque.
///
/// [Format reference](https://modthesims.info/wiki.php?title=Sims_3%3A0x628A788F)
pub fn parse_active_household(bytes: &[u8]) -> Result<ActiveHousehold, Error> {
    Ok(parse_household_metadata(bytes)?.active_household)
}

/// Reads the world name, household name, and identifiers from the version 3 prefix.
pub fn parse_household_metadata(mut bytes: &[u8]) -> Result<HouseholdMetadata, Error> {
    let version = u32::from_le_bytes(take(&mut bytes)?);
    if version != 3 {
        return Err(Error::Version(version));
    }

    let world_name = read_name(&mut bytes, true)?;
    let household_name = read_name(&mut bytes, true)?;
    if u32::from_le_bytes(take(&mut bytes)?) != 0 {
        return Err(Error::UnsupportedField);
    }

    let active_household = ActiveHousehold {
        household_id: u64::from_le_bytes(take(&mut bytes)?),
        lot_id: u64::from_le_bytes(take(&mut bytes)?),
    };
    Ok(HouseholdMetadata {
        world_name,
        household_name,
        active_household,
    })
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], Error> {
    let (field, tail) = bytes.split_first_chunk::<N>().ok_or(Error::Truncated)?;
    *bytes = tail;
    Ok(*field)
}

/// Reads the case-preserving base file name, including its extension, from
/// the saved world's load header. The suffix is unrelated to file selection.
pub fn parse_world_file_name(bytes: &[u8]) -> Result<String, Error> {
    Ok(world_header_fields(bytes)?.0)
}

/// The game identity follows the optional one-byte flag added in v3.
/// Saves prior to v4 have no embedded identity.
pub fn parse_game_guid(bytes: &[u8]) -> Result<Option<u64>, Error> {
    let (_, version, little, mut rest) = world_header_fields(bytes)?;
    if version < 4 {
        return Ok(None);
    }
    take::<1>(&mut rest)?;
    let id = take::<8>(&mut rest)?;
    Ok(Some(if little {
        u64::from_le_bytes(id)
    } else {
        u64::from_be_bytes(id)
    }))
}

fn world_header_fields(mut bytes: &[u8]) -> Result<(String, u32, bool, &[u8]), Error> {
    let [order @ (0 | 1), b'S', b'3', 0] = take(&mut bytes)? else {
        return Err(Error::WorldHeader);
    };
    let little = order == 1;
    let version = word(&mut bytes, little)?;
    if version > 1 {
        take::<1>(&mut bytes)?;
        for _ in 0..2 {
            let length = word(&mut bytes, little)? as usize;
            bytes = bytes.get(length..).ok_or(Error::Truncated)?;
        }
    }
    let path = read_name(&mut bytes, little)?;
    let name = path.rsplit(['/', '\\', ':']).next().unwrap_or_default();
    if name.is_empty() || path.contains('\0') {
        return Err(Error::WorldHeader);
    }
    Ok((name.to_owned(), version, little, bytes))
}

fn word(bytes: &mut &[u8], little: bool) -> Result<u32, Error> {
    let bytes = take(bytes)?;
    Ok(if little {
        u32::from_le_bytes(bytes)
    } else {
        u32::from_be_bytes(bytes)
    })
}

fn read_name(bytes: &mut &[u8], little: bool) -> Result<String, Error> {
    let units = word(bytes, little)?;
    let length = usize::try_from(units)
        .ok()
        .and_then(|units| units.checked_mul(2))
        .ok_or(Error::Truncated)?;
    let (name, tail) = bytes.split_at_checked(length).ok_or(Error::Truncated)?;
    let words = name.chunks_exact(2).map(|word| {
        if little {
            u16::from_le_bytes([word[0], word[1]])
        } else {
            u16::from_be_bytes([word[0], word[1]])
        }
    });
    *bytes = tail;
    char::decode_utf16(words)
        .map(|character| character.map_err(|_| Error::Utf16))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const FIXTURE_IDS: ActiveHousehold = ActiveHousehold {
        household_id: 0x0102_0304_0506_0708,
        lot_id: 0x1011_1213_1415_1617,
    };

    fn fixture() -> Vec<u8> {
        let mut bytes = 3_u32.to_le_bytes().to_vec();
        for name in ["Test Town", "House 🏠"] {
            let words = name.encode_utf16();
            bytes.extend((words.clone().count() as u32).to_le_bytes());
            bytes.extend(words.flat_map(u16::to_le_bytes));
        }
        bytes.extend(0_u32.to_le_bytes());
        bytes.extend(FIXTURE_IDS.household_id.to_le_bytes());
        bytes.extend(FIXTURE_IDS.lot_id.to_le_bytes());
        bytes
    }

    #[test]
    fn reads_prefix_without_assuming_a_suffix_layout() {
        let mut bytes = fixture();
        let expected = HouseholdMetadata {
            world_name: "Test Town".to_owned(),
            household_name: "House 🏠".to_owned(),
            active_household: FIXTURE_IDS,
        };
        assert_eq!(parse_household_metadata(&bytes), Ok(expected.clone()));
        bytes.extend([0xFF, 0, 1]);
        assert_eq!(parse_household_metadata(&bytes), Ok(expected));
        assert_eq!(parse_active_household(&bytes), Ok(FIXTURE_IDS));
    }

    #[test]
    fn rejects_truncated_fields_and_unbounded_name_lengths() {
        let mut bytes = fixture();
        for end in 0..bytes.len() {
            assert_eq!(parse_active_household(&bytes[..end]), Err(Error::Truncated));
        }
        bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse_active_household(&bytes), Err(Error::Truncated));
    }

    #[test]
    fn rejects_unverified_layout_and_invalid_utf16() {
        let mut bytes = fixture();
        bytes[..4].copy_from_slice(&4_u32.to_le_bytes());
        assert_eq!(parse_active_household(&bytes), Err(Error::Version(4)));

        let mut bytes = fixture();
        let reserved = bytes.len() - 20;
        bytes[reserved] = 1;
        assert_eq!(parse_active_household(&bytes), Err(Error::UnsupportedField));

        let mut bytes = fixture();
        bytes[8..10].copy_from_slice(&0xDC00_u16.to_le_bytes());
        assert_eq!(parse_active_household(&bytes), Err(Error::Utf16));
    }

    fn world_header(version: u32, little: bool, name: &str) -> Vec<u8> {
        let number = |n: u32| {
            if little {
                n.to_le_bytes()
            } else {
                n.to_be_bytes()
            }
        };
        let mut bytes = vec![u8::from(little), b'S', b'3', 0];
        bytes.extend(number(version));
        if version > 1 {
            bytes.push(7);
            for field in [&[1, 2, 3][..], &[0xff]] {
                bytes.extend(number(field.len() as u32));
                bytes.extend(field);
            }
        }
        bytes.extend(number(name.encode_utf16().count() as u32));
        bytes.extend(name.encode_utf16().flat_map(|u| {
            if little {
                u.to_le_bytes()
            } else {
                u.to_be_bytes()
            }
        }));
        bytes
    }

    #[test]
    fn guid_follows_the_flag_and_obeys_the_header_byte_order() {
        let id = 0x0102_0304_0a0b_0c0du64;
        for little in [true, false] {
            let mut bytes = world_header(4, little, "x.world");
            bytes.push(0);
            assert_eq!(parse_game_guid(&bytes), Err(Error::Truncated));
            bytes.extend(if little {
                id.to_le_bytes()
            } else {
                id.to_be_bytes()
            });
            bytes.extend([9; 3]);
            assert_eq!(parse_game_guid(&bytes), Ok(Some(id)));
            assert_eq!(
                parse_game_guid(&world_header(3, little, "x.world")),
                Ok(None)
            );
        }
    }

    #[test]
    fn world_file_names_preserve_extension_case_and_utf16() {
        for version in 1..=4 {
            for little in [false, true] {
                let mut bytes = world_header(version, little, r"Data\Folder/Å.🌳.World");
                for end in 0..bytes.len() {
                    assert_eq!(parse_world_file_name(&bytes[..end]), Err(Error::Truncated));
                }
                bytes.extend([0xff; 9]);
                assert_eq!(parse_world_file_name(&bytes).unwrap(), "Å.🌳.World");
            }
        }
    }

    #[test]
    fn rejects_invalid_world_headers_lengths_and_names() {
        let mut bytes = world_header(4, true, "world.world");
        bytes[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse_world_file_name(&bytes), Err(Error::Truncated));
        bytes[0] = 3;
        assert_eq!(parse_world_file_name(&bytes), Err(Error::WorldHeader));
        for name in ["", "dir/", "name\0.world"] {
            assert_eq!(
                parse_world_file_name(&world_header(1, true, name)),
                Err(Error::WorldHeader)
            );
        }
        let mut bytes = world_header(1, false, "x");
        bytes[12..14].copy_from_slice(&0xd800u16.to_be_bytes());
        assert_eq!(parse_world_file_name(&bytes), Err(Error::Utf16));
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..1024)) {
            let _ = parse_active_household(&bytes);
            let _ = parse_world_file_name(&bytes);
        }
    }
}
