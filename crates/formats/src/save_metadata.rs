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
    /// Free-form description displayed by the load menu.
    pub household_bio: String,
    /// Identifiers of the saved household and its lot.
    pub active_household: ActiveHousehold,
}

/// Information recorded by a version 3 save for the load menu.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MenuMetadata {
    /// World, household and the instances of the two menu images.
    pub household: HouseholdMetadata,
    /// Build strings in code, content, expansion content and game order.
    pub versions: [String; 4],
    /// Home world when the current world is a travel destination.
    pub home_world: String,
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
    /// A string would exceed the length field in a metadata resource.
    #[error("save metadata field too long")]
    FieldSize,
}

/// Reads the version 3 identity prefix without requiring the version strings.
///
/// [Format reference](https://modthesims.info/wiki.php?title=Sims_3%3A0x628A788F)
pub fn parse_active_household(bytes: &[u8]) -> Result<ActiveHousehold, Error> {
    Ok(parse_household_metadata(bytes)?.active_household)
}

/// Reads the world name, household name, and identifiers from the version 3 prefix.
pub fn parse_household_metadata(mut bytes: &[u8]) -> Result<HouseholdMetadata, Error> {
    read_prefix(&mut bytes)
}

/// Reads the menu fields. A prefix-only record has no build or home-world text.
/// Reject partial fields and leave any extension after the home world untouched.
pub fn parse_menu_metadata(mut bytes: &[u8]) -> Result<MenuMetadata, Error> {
    let household = read_prefix(&mut bytes)?;
    let mut versions = <[String; 4]>::default();
    if !bytes.is_empty() {
        for version in &mut versions {
            *version = read_name(&mut bytes, true)?;
        }
    }
    let home_world = if bytes.is_empty() {
        String::new()
    } else {
        read_name(&mut bytes, true)?
    };
    Ok(MenuMetadata {
        household,
        versions,
        home_world,
    })
}

fn read_prefix(bytes: &mut &[u8]) -> Result<HouseholdMetadata, Error> {
    let version = u32::from_le_bytes(take(bytes)?);
    if version != 3 {
        return Err(Error::Version(version));
    }

    let world_name = read_name(bytes, true)?;
    let household_name = read_name(bytes, true)?;
    let household_bio = read_name(bytes, true)?;

    let active_household = ActiveHousehold {
        household_id: u64::from_le_bytes(take(bytes)?),
        lot_id: u64::from_le_bytes(take(bytes)?),
    };
    Ok(HouseholdMetadata {
        world_name,
        household_name,
        household_bio,
        active_household,
    })
}

fn write_name(output: &mut Vec<u8>, text: &str) -> Result<(), Error> {
    let units = text.encode_utf16();
    let len = u32::try_from(units.clone().count()).map_err(|_| Error::FieldSize)?;
    output.extend(len.to_le_bytes());
    output.extend(units.flat_map(u16::to_le_bytes));
    Ok(())
}

/// Update the v3 identity, preserving the four build strings and any
/// extension following the optional home-world name. For a new record the
/// caller supplies the build information available in the installation.
pub fn update_household_metadata(
    original: Option<&[u8]>,
    metadata: &HouseholdMetadata,
    home_world: &str,
    new_versions: impl FnOnce() -> [String; 4],
) -> Result<Vec<u8>, Error> {
    let mut output = 3_u32.to_le_bytes().to_vec();
    write_name(&mut output, &metadata.world_name)?;
    write_name(&mut output, &metadata.household_name)?;
    write_name(&mut output, &metadata.household_bio)?;
    output.extend(metadata.active_household.household_id.to_le_bytes());
    output.extend(metadata.active_household.lot_id.to_le_bytes());
    let mut suffix = original.unwrap_or_default();
    if original.is_some() {
        read_prefix(&mut suffix)?;
    }
    if suffix.is_empty() {
        for version in new_versions() {
            write_name(&mut output, &version)?;
        }
    } else {
        let versions = suffix;
        for _ in 0..4 {
            read_name(&mut suffix, true)?;
        }
        output.extend_from_slice(&versions[..versions.len() - suffix.len()]);
        if !suffix.is_empty() {
            read_name(&mut suffix, true)?;
        }
    }
    write_name(&mut output, home_world)?;
    output.extend_from_slice(suffix);
    Ok(output)
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], Error> {
    let (field, tail) = bytes.split_first_chunk::<N>().ok_or(Error::Truncated)?;
    *bytes = tail;
    Ok(*field)
}

/// The header of a new save: the builds of the code and of the content, the
/// installed world it starts from and the identity of the game.
pub fn new_world_header(versions: [&str; 2], file: &str, guid: u64) -> Result<Vec<u8>, Error> {
    let mut output = b"\x01S3\0".to_vec();
    output.extend(4_u32.to_le_bytes());
    output.push(4);
    for version in versions {
        let length = u32::try_from(version.len()).map_err(|_| Error::FieldSize)?;
        output.extend(length.to_le_bytes());
        output.extend(version.as_bytes());
    }
    write_name(&mut output, file)?;
    output.push(0);
    output.extend(guid.to_le_bytes());
    Ok(output)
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

/// Replace a save's game identifier after ResetSaveLocation. Older headers
/// do not carry this field. Leave both their version and their body intact.
pub fn set_game_guid(bytes: &mut [u8], guid: u64) -> Result<(), Error> {
    let (_, version, little, rest) = world_header_fields(bytes)?;
    if version >= 4 {
        let start = bytes.len() - rest.len() + 1;
        let id = if little {
            guid.to_le_bytes()
        } else {
            guid.to_be_bytes()
        };
        bytes
            .get_mut(start..start + 8)
            .ok_or(Error::Truncated)?
            .copy_from_slice(&id);
    }
    Ok(())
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
            household_bio: String::new(),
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
        let length = bytes.len() - 20;
        bytes[length] = 1;
        assert_eq!(parse_active_household(&bytes), Err(Error::Truncated));

        let mut bytes = fixture();
        bytes[8..10].copy_from_slice(&0xDC00_u16.to_le_bytes());
        assert_eq!(parse_active_household(&bytes), Err(Error::Utf16));
    }

    #[test]
    fn metadata_rewrite_keeps_build_fields_and_uses_utf16_lengths() {
        let mut bytes = fixture();
        let mut info = parse_household_metadata(&bytes).unwrap();
        for value in [1u8, 2, 3, 4, 5] {
            bytes.extend([1, 0, 0, 0, value, 0]);
        }
        bytes.extend([9, 10]);
        info.household_bio = "🏡 family".into();
        let result =
            update_household_metadata(Some(&bytes), &info, "Home", || unreachable!()).unwrap();
        let mut tail = result.as_slice();
        assert_eq!(read_prefix(&mut tail).unwrap(), info);
        for value in [1u8, 2, 3, 4] {
            assert_eq!(
                read_name(&mut tail, true).unwrap(),
                char::from(value).to_string()
            );
        }
        assert_eq!(read_name(&mut tail, true).unwrap(), "Home");
        assert_eq!(tail, [9, 10]);
        assert!(update_household_metadata(
            Some(&bytes[..bytes.len() - 3]),
            &info,
            "",
            Default::default
        )
        .is_err());
    }

    #[test]
    fn menu_extension_preserves_build_order_and_optional_text() {
        let prefix = fixture();
        let initial = parse_menu_metadata(&prefix).unwrap();
        assert!(initial.versions.iter().all(String::is_empty));
        assert!(initial.home_world.is_empty());
        let versions = ["Code", "Assets", "Pack", "1.2.3.010011"].map(String::from);
        let bytes =
            update_household_metadata(None, &initial.household, "Дом", || versions.clone())
                .unwrap();
        let menu = parse_menu_metadata(&bytes).unwrap();
        assert_eq!(menu.household, initial.household);
        assert_eq!(menu.versions, versions);
        assert_eq!(menu.home_world, "Дом");
        assert_eq!(
            parse_menu_metadata(&bytes[..bytes.len() - 1]),
            Err(Error::Truncated)
        );
        assert_eq!(
            parse_menu_metadata(&bytes[..prefix.len() + 5]),
            Err(Error::Truncated)
        );
    }

    /// The header of an original save has these 95 bytes for these fields.
    #[test]
    fn a_new_header_has_the_layout_of_an_original_one() {
        let guid = 0x0102_0304_0a0b_0c0d;
        let versions = ["0.Steam-0.0.32", "1.Content.rl.41"];
        let bytes = new_world_header(versions, "Aurora Skies.world", guid).unwrap();
        assert_eq!(bytes.len(), 95);
        assert_eq!(bytes[..13], *b"\x01S3\0\x04\0\0\0\x04\x0e\0\0\0");
        assert_eq!(bytes[13..27], *b"0.Steam-0.0.32");
        assert_eq!(bytes[86], 0);
        assert_eq!(parse_world_file_name(&bytes).unwrap(), "Aurora Skies.world");
        assert_eq!(parse_game_guid(&bytes), Ok(Some(guid)));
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
            set_game_guid(&mut bytes, !id).unwrap();
            assert_eq!(parse_game_guid(&bytes), Ok(Some(!id)));
            assert!(bytes.ends_with(&[9; 3]));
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
