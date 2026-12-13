//! Read the family section of an export-bin entry from its own resource.

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::property_stream::{Error, Properties};

const HOUSEHOLD: u32 = 0x0628_53a8;
const SEPARATOR: u16 = 0x1d;

// A directory tag combines a property ID with its stored type.
const STREAM: u32 = 0xfff7_5a95;
const TEXT: u32 = 0x1519_6597;
const INT: u32 = 0x0415_642b;
const LONG: u32 = 0x0715_68e6;
const UINT: u32 = 0xf128_8606;
const BOOL: u32 = 0x68fe_5f59;

const FAMILY: u32 = 0x846d_3a8c ^ STREAM;
const NAME: u32 = 0x50e3_d25c ^ TEXT;
const FUNDS: u32 = 0x33b9_6433 ^ INT;
const BIO: u32 = 0xd96b_03f8 ^ TEXT;
const EXPORTED: u32 = 0x6384_bbe4 ^ LONG;
const MEMBERS: u32 = 0x91fa_3ace ^ STREAM;
const COUNT: u32 = 0xe9b9_6005 ^ INT;
const FIRST: u32 = 0xeb51_73a0 ^ TEXT;
const LAST: u32 = 0x7047_cb14 ^ TEXT;
const AGE_GENDER: u32 = 0x68cd_f632 ^ UINT;
const PREGNANT: u32 = 0x1afe_5fd6 ^ BOOL;

/// Distinguish absent family data from a valid family with a suppressed ID.
pub(super) fn read(package: &Package) -> Result<Option<Vec<u16>>> {
    let Some(entry) = package
        .entries()
        .iter()
        .find(|entry| entry.tgi.type_id == HOUSEHOLD && entry.tgi.group == 0 && entry.has_stream())
    else {
        return Ok(None);
    };
    let data = package.read(entry)?;
    Ok(Some(section(&data, entry.tgi.instance)?))
}

fn section(data: &[u8], id: u64) -> Result<Vec<u16>> {
    let (version, data) = data.split_first_chunk().context("household version")?;
    let root = Properties::read(data)?;
    let family = Properties::read(root.value(FAMILY)?)?;
    let members = Properties::read(family.value(MEMBERS)?)?;
    let count = i32::from_le_bytes(number(&members, COUNT)?.unwrap_or_default());
    ensure!(
        count <= members.len() as i32,
        "invalid household member count"
    );

    let exported = if u32::from_le_bytes(*version) >= 2 {
        u64::from_le_bytes(number(&family, EXPORTED)?.unwrap_or_default())
    } else {
        0
    };
    let funds = i32::from_le_bytes(number(&family, FUNDS)?.unwrap_or_default());
    let mut output: Vec<_> = format!("0x{id:016x}\u{1d}0x{exported:016x}\u{1d}")
        .encode_utf16()
        .collect();

    // Only the family name uses a zero-terminated view. Other fields
    // preserve the counted UTF-16 units, including embedded zeroes.
    let name = text(&family, NAME)?.unwrap_or_default();
    if name.is_empty() {
        output.extend("No name".encode_utf16());
    } else {
        output.extend(units(name).take_while(|&unit| unit != 0));
    }
    output.extend(format!("\u{1d}{count}\u{1d}{funds}\u{1d}").encode_utf16());
    output.extend(units(text(&family, BIO)?.unwrap_or_default()));

    // A missing tag leaves its read destination unchanged across members.
    // Strings start empty. Numeric fields need an initial value.
    let (mut first, mut last) = (None, None);
    let (mut flags, mut pregnant) = (None, None);
    for index in 0..count {
        let member = Properties::read(members.value(STREAM ^ index as u32)?)?;
        first = text(&member, FIRST)?.or(first);
        last = text(&member, LAST)?.or(last);
        flags = number(&member, AGE_GENDER)?.or(flags);
        pregnant = number(&member, PREGNANT)?.or(pregnant);
        output.push(SEPARATOR);
        output.extend(units(first.unwrap_or_default()));
        output.push(SEPARATOR);
        output.extend(units(last.unwrap_or_default()));
        let flags = i32::from_le_bytes(flags.context("missing household age/gender flags")?);
        let [pregnant] = pregnant.context("missing household pregnancy flag")?;
        let pregnant = u8::from(pregnant != 0);
        output.extend(format!("\u{1d}{flags}\u{1d}{pregnant}").encode_utf16());
    }
    if id == 0 {
        output.clear();
    }
    Ok(output)
}

fn field<'a>(props: &Properties<'a>, key: u32) -> Result<Option<&'a [u8]>> {
    match props.value(key) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(Error::Missing(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn number<const N: usize>(props: &Properties<'_>, key: u32) -> Result<Option<[u8; N]>> {
    field(props, key)?
        .map(|bytes| {
            bytes
                .first_chunk()
                .copied()
                .context("short household field")
        })
        .transpose()
}

fn text<'a>(props: &Properties<'a>, key: u32) -> Result<Option<&'a [u8]>> {
    let Some(bytes) = field(props, key)? else {
        return Ok(None);
    };
    let (units, bytes) = bytes
        .split_first_chunk()
        .context("household string count")?;
    let length = (u32::from_le_bytes(*units) as usize)
        .checked_mul(2)
        .context("household string overflow")?;
    Ok(Some(bytes.get(..length).context("short household string")?))
}

fn units(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
}

#[cfg(test)]
pub(super) fn fixture() -> Vec<u8> {
    tests::family(2, "Family", "Notes", &[(42, 1)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(fields: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut data = vec![2, 0, 0, 0, 0, 0];
        let mut directory = (fields.len() as u16).to_le_bytes().to_vec();
        for (tag, value) in fields {
            directory.extend(tag.to_le_bytes());
            directory.extend((data.len() as u32).to_le_bytes());
            data.extend(value);
        }
        let end = data.len() as u32;
        data[2..6].copy_from_slice(&end.to_le_bytes());
        data.extend(directory);
        data
    }

    fn string(value: &str) -> Vec<u8> {
        let mut bytes = (value.encode_utf16().count() as u32).to_le_bytes().to_vec();
        bytes.extend(value.encode_utf16().flat_map(u16::to_le_bytes));
        bytes
    }

    pub(super) fn family(version: u32, name: &str, bio: &str, people: &[(u32, u8)]) -> Vec<u8> {
        let mut members = vec![(COUNT, (people.len() as u32).to_le_bytes().to_vec())];
        for (index, &(flags, pregnant)) in people.iter().enumerate() {
            let person = stream(&[
                (FIRST, string("First")),
                (LAST, string("Last")),
                (AGE_GENDER, flags.to_le_bytes().to_vec()),
                (PREGNANT, vec![pregnant]),
            ]);
            members.push((STREAM ^ index as u32, person));
        }
        let family = stream(&[
            (NAME, string(name)),
            (FUNDS, (-50i32).to_le_bytes().to_vec()),
            (BIO, string(bio)),
            (EXPORTED, 0xabu64.to_le_bytes().to_vec()),
            (MEMBERS, stream(&members)),
        ]);
        let mut data = version.to_le_bytes().to_vec();
        data.extend(stream(&[(FAMILY, family)]));
        data
    }

    fn package(entries: &[(u64, Vec<u8>)]) -> Package {
        let mut writer = oh_dbpf::PackageWriter::new();
        for (instance, bytes) in entries {
            writer
                .add(
                    oh_dbpf::Tgi {
                        type_id: HOUSEHOLD,
                        group: 0,
                        instance: *instance,
                    },
                    bytes,
                    true,
                )
                .unwrap();
        }
        Package::from_bytes(writer.finish().unwrap()).unwrap()
    }

    #[test]
    fn selects_the_first_household_and_distinguishes_zero_id_from_absence() {
        assert_eq!(read(&package(&[])).unwrap(), None);
        assert_eq!(read(&package(&[(0, fixture())])).unwrap(), Some(Vec::new()));
        let package = package(&[(0x12, fixture()), (0x13, vec![0; 2])]);
        let fields = read(&package).unwrap().unwrap();
        let expected = [
            "0x0000000000000012",
            "0x00000000000000ab",
            "Family",
            "1",
            "-50",
            "Notes",
            "First",
            "Last",
            "42",
            "1",
        ]
        .join("\u{1d}");
        assert_eq!(String::from_utf16(&fields).unwrap(), expected);
    }

    #[test]
    fn version_one_ignores_export_date_and_formats_flags_as_signed_words() {
        let bytes = family(1, "A\0B", "Z\0X", &[(u32::MAX, 0), (1, 55)]);
        let expected = [
            "0xffffffffffffffff",
            "0x0000000000000000",
            "A",
            "2",
            "-50",
            "Z\0X",
            "First",
            "Last",
            "-1",
            "0",
            "First",
            "Last",
            "1",
            "1",
        ]
        .join("\u{1d}");
        assert_eq!(
            String::from_utf16(&section(&bytes, u64::MAX).unwrap()).unwrap(),
            expected
        );
    }

    #[test]
    fn missing_person_properties_leave_the_previous_values_in_place() {
        let first = stream(&[
            (FIRST, string("X")),
            (LAST, string("Y")),
            (AGE_GENDER, 64u32.to_le_bytes().to_vec()),
            (PREGNANT, vec![1]),
        ]);
        let members = stream(&[
            (COUNT, 2u32.to_le_bytes().to_vec()),
            (STREAM, first),
            (STREAM ^ 1, stream(&[(FIRST, string("Z"))])),
        ]);
        let mut bytes = 2u32.to_le_bytes().to_vec();
        bytes.extend(stream(&[(FAMILY, stream(&[(MEMBERS, members)]))]));
        let expected = [
            "0x0000000000000001",
            "0x0000000000000000",
            "No name",
            "2",
            "0",
            "",
            "X",
            "Y",
            "64",
            "1",
            "Z",
            "Y",
            "64",
            "1",
        ]
        .join("\u{1d}");
        assert_eq!(
            String::from_utf16(&section(&bytes, 1).unwrap()).unwrap(),
            expected
        );
    }

    #[test]
    fn rejects_truncated_fields_and_impossible_member_counts() {
        let bytes = fixture();
        for end in 0..bytes.len() {
            assert!(section(&bytes[..end], 1).is_err());
        }
        for (tag, value) in [
            (FUNDS, vec![0]),
            (NAME, u32::MAX.to_le_bytes().to_vec()),
            (MEMBERS, stream(&[(COUNT, i32::MAX.to_le_bytes().to_vec())])),
        ] {
            let family = if tag == MEMBERS {
                stream(&[(tag, value)])
            } else {
                stream(&[(tag, value), (MEMBERS, stream(&[]))])
            };
            let mut bytes = 2u32.to_le_bytes().to_vec();
            bytes.extend(stream(&[(FAMILY, family)]));
            assert!(section(&bytes, 1).is_err());
        }
    }

    proptest::proptest! {
        #[test]
        fn malformed_households_do_not_panic(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..512)) {
            let _ = section(&bytes,1);
            let mut wrapped = 2u32.to_le_bytes().to_vec();
            wrapped.extend(stream(&[(FAMILY,bytes)]));
            let _ = section(&wrapped,1);
        }
    }
}
