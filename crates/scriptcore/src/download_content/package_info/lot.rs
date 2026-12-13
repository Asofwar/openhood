//! ExportBin reads only a version-dependent prefix of the lot descriptor.
//! Unlike a loaded lot, this view keeps pre-houseboat subtypes unchanged.

use anyhow::{Context, Result};
use oh_dbpf::Package;
use oh_formats::types;
use std::io::Read;

pub(super) fn read(package: &Package) -> Result<Option<Vec<u16>>> {
    let Some(first) = package
        .entries()
        .iter()
        .find(|e| e.tgi.type_id == types::LDES)
    else {
        return Ok(None);
    };
    // Enumeration selects the instance. Opening it always uses group zero.
    let id = first.tgi.instance;
    let entry = package
        .entries()
        .iter()
        .find(|e| e.tgi.type_id == types::LDES && e.tgi.instance == id && e.tgi.group == 0)
        .context("missing group-zero Library lot descriptor")?;
    let bytes = package.read(entry)?;
    decode(id, &bytes)
        .map(Some)
        .context("reading Library lot descriptor")
}

fn field<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N]> {
    let mut data = [0; N];
    bytes.read_exact(&mut data)?;
    Ok(data)
}

fn word(bytes: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(field(bytes)?))
}

fn text<'a>(bytes: &mut &'a [u8]) -> Result<&'a [u8]> {
    let count = word(bytes)? as usize;
    let n = count.checked_mul(2).context("lot text length overflow")?;
    let (value, tail) = bytes.split_at_checked(n).context("truncated lot text")?;
    *bytes = tail;
    Ok(value)
}

// The signed conversion returns the most negative value on overflow or NaN.
fn integer(value: f32) -> i32 {
    if (-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        value as i32
    } else {
        i32::MIN
    }
}

fn decode(id: u64, mut bytes: &[u8]) -> Result<Vec<u16>> {
    let version = u16::from_le_bytes(field(&mut bytes)?);
    if version >= 31 {
        field::<16>(&mut bytes)?; // Name and description localization IDs.
    }
    if version >= 30 {
        field::<8>(&mut bytes)?; // Address localization ID.
    }
    text(&mut bytes)?; // Internal label.
    let reference = if version >= 32 {
        u64::from_le_bytes(field(&mut bytes)?)
    } else {
        0
    };
    field::<16>(&mut bytes)?; // Origin and heading.
    let width = word(&mut bytes)? as i32;
    let depth = word(&mut bytes)? as i32;
    field::<4>(&mut bytes)?;
    let top = word(&mut bytes)? as i32;
    field::<16>(&mut bytes)?;
    let mut labels: [&[u8]; 3] = [&[]; 3];
    if version >= 31 {
        labels[0] = text(&mut bytes)?;
        labels[1] = text(&mut bytes)?;
    }
    labels[2] = text(&mut bytes)?;
    let class = word(&mut bytes)? as i32;
    let mut subtypes = [0; 2];
    if version >= 35 && matches!(class, 0 | 1) {
        subtypes[class as usize] = word(&mut bytes)?;
    }
    if version >= 29 {
        field::<4>(&mut bytes)?;
    }
    let adjustment = if version >= 26 {
        f32::from_le_bytes(field(&mut bytes)?)
    } else {
        0.
    };
    let mut price = if version >= 27 {
        word(&mut bytes)? as i32
    } else {
        0
    };
    let owner = if version >= 43 {
        field::<1>(&mut bytes)?;
        u64::from_le_bytes(field(&mut bytes)?)
    } else {
        0
    };
    if version < 44 && owner == 0 {
        let rate = if version < 28 { 1. } else { 2. };
        let land = width.wrapping_mul(depth) as f32 * rate;
        price = price
            .wrapping_sub(integer(adjustment))
            .wrapping_sub(integer(land));
    }
    if version >= 58 {
        field::<1>(&mut bytes)?;
    }
    if version >= 60 {
        field::<4>(&mut bytes)?;
    }
    let houseboat = u8::from(version >= 62 && field::<1>(&mut bytes)?[0] != 0);
    if version >= 63 {
        field::<4>(&mut bytes)?;
    }

    // Successful reads keep the package in the bin even when the section
    // is suppressed because its instance is zero.
    if id == 0 {
        return Ok(Vec::new());
    }
    let mut section: Vec<_> = format!("0x{id:016x}\u{1d}").encode_utf16().collect();
    for label in labels {
        // The string formatter stops at the first zero, but the reader has
        // consumed the full length. Preserve all other UTF-16 units verbatim.
        section.extend(
            label
                .chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
                .take_while(|&unit| unit != 0),
        );
        section.push(0x1d);
    }
    let [residential, commercial] = subtypes;
    section.extend(format!(
        "0x{reference:016x}\u{1d}{class}\u{1d}{width}\u{1d}{depth}\u{1d}{price}\u{1d}{top}\u{1d}{residential}\u{1d}{commercial}\u{1d}{houseboat}\u{1d}"
    ).encode_utf16());
    Ok(section)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::{PackageWriter, Tgi};

    const KEY: Tgi = Tgi {
        type_id: types::LDES,
        group: 0,
        instance: 5,
    };

    #[test]
    fn uses_the_first_lot_key_and_terminates_the_last_field() -> Result<()> {
        let mut payload = [0u8; 106];
        payload[0] = 31;
        payload[46] = 2;
        payload[50] = 3;
        payload[58] = 4;
        payload[102] = 100;
        let mut writer = PackageWriter::new();
        writer.add(KEY, &payload, true)?;
        writer.add(Tgi { instance: 1, ..KEY }, &[], false)?;
        let package = Package::from_bytes(writer.finish()?)?;
        let expected = [
            "0x0000000000000005",
            "",
            "",
            "",
            "0x0000000000000000",
            "0",
            "2",
            "3",
            "88",
            "4",
            "0",
            "0",
            "0",
            "",
        ]
        .join("\u{1d}");
        assert_eq!(
            read(&package)?,
            Some(expected.encode_utf16().collect::<Vec<_>>())
        );
        Ok(())
    }

    #[test]
    fn preserves_utf16_signed_fields_and_the_commercial_subtype() -> Result<()> {
        let mut bytes = vec![0; 30];
        bytes[0] = 63;
        bytes.extend(0xabcdef0123456789u64.to_le_bytes());
        bytes.extend([0; 16]);
        for field in [5i32, 9, -4, -1, 0, 0, 0, 0] {
            bytes.extend(field.to_le_bytes());
        }
        for label in ["A\0omitted", "🟢", "Ж"] {
            bytes.extend((label.encode_utf16().count() as u32).to_le_bytes());
            bytes.extend(label.encode_utf16().flat_map(u16::to_le_bytes));
        }
        for field in [1i32, -1, 0, 0, -123] {
            bytes.extend(field.to_le_bytes());
        }
        bytes.extend([0; 14]);
        bytes.push(7);
        bytes.extend([0; 4]);
        let expected = [
            "0x00000000000000be",
            "A",
            "🟢",
            "Ж",
            "0xabcdef0123456789",
            "1",
            "5",
            "9",
            "-123",
            "-1",
            "0",
            "4294967295",
            "1",
            "",
        ]
        .join("\u{1d}");
        assert_eq!(
            decode(0xbe, &bytes)?,
            expected.encode_utf16().collect::<Vec<_>>()
        );
        for len in 0..bytes.len() {
            assert!(decode(0xbe, &bytes[..len]).is_err(), "length {len}");
        }
        Ok(())
    }

    #[test]
    fn applies_the_old_land_rate_only_until_the_version_boundary() -> Result<()> {
        for (version, expected) in [(27, "43"), (28, "37")] {
            let mut bytes = [0; 70];
            bytes[0] = version;
            bytes[22] = 2;
            bytes[26] = 3;
            bytes[62..66].copy_from_slice(&1.875f32.to_le_bytes());
            bytes[66] = 50;
            let section = String::from_utf16(&decode(5, &bytes)?)?;
            assert_eq!(section.split('\u{1d}').nth(8), Some(expected));
        }
        Ok(())
    }

    #[test]
    fn a_recorded_owner_suppresses_the_last_legacy_price_adjustment() -> Result<()> {
        for (version, owner, expected) in [(43, 0, "34"), (43, 9, "50"), (44, 0, "50")] {
            let mut bytes = [0; 127];
            bytes[0] = version;
            bytes[54] = 2;
            bytes[58] = 4;
            bytes[102] = 7;
            bytes[114] = 50;
            bytes[119] = owner;
            let section = String::from_utf16(&decode(5, &bytes)?)?;
            let fields: Vec<_> = section.split('\u{1d}').collect();
            assert_eq!(fields[8], expected);
            assert_eq!(fields[10..13], ["7", "0", "0"]);
        }
        Ok(())
    }

    #[test]
    fn distinguishes_absence_from_a_zero_instance_and_an_unreadable_descriptor() -> Result<()> {
        let empty = Package::from_bytes(PackageWriter::new().finish()?)?;
        assert_eq!(read(&empty)?, None);
        let mut writer = PackageWriter::new();
        writer.add(Tgi { instance: 0, ..KEY }, &[0; 62], false)?;
        let package = Package::from_bytes(writer.finish()?)?;
        assert_eq!(read(&package)?, Some(Vec::new()));

        let mut writer = PackageWriter::new();
        writer.add(Tgi { group: 1, ..KEY }, &[0; 62], false)?;
        assert!(read(&Package::from_bytes(writer.finish()?)?).is_err());
        let mut writer = PackageWriter::new();
        writer.add(KEY, &[0, 0, 255, 255, 255, 255], false)?;
        assert!(read(&Package::from_bytes(writer.finish()?)?).is_err());
        Ok(())
    }
}
