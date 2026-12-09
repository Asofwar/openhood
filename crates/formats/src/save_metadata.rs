use thiserror::Error;

/// DBPF resource type for the Neighborhood Active Household metadata.
pub const RESOURCE_TYPE: u32 = 0x628A_788F;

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

/// Failure to read the supported active household metadata prefix.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum Error {
    /// This version has no verified layout.
    #[error("unsupported active household metadata version {0}")]
    Version(u32),
    /// A field extends past the available bytes.
    #[error("truncated active household metadata")]
    Truncated,
    /// A length-prefixed name contains invalid UTF-16.
    #[error("invalid UTF-16 in active household metadata")]
    Utf16,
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

    let world_name = read_name(&mut bytes)?;
    let household_name = read_name(&mut bytes)?;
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

fn read_name(bytes: &mut &[u8]) -> Result<String, Error> {
    let units = u32::from_le_bytes(take(bytes)?);
    let length = usize::try_from(units)
        .ok()
        .and_then(|units| units.checked_mul(2))
        .ok_or(Error::Truncated)?;
    let (name, tail) = bytes.split_at_checked(length).ok_or(Error::Truncated)?;
    let words = name
        .chunks_exact(2)
        .map(|word| u16::from_le_bytes([word[0], word[1]]));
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

    proptest! {
        #[test]
        fn arbitrary_bytes_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..1024)) {
            let _ = parse_active_household(&bytes);
        }
    }
}
