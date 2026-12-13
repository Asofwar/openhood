use super::*;
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::types;

fn fixture(lot: Option<u64>, household: Option<u64>, markers: &[u32]) -> Result<Package> {
    let mut writer = PackageWriter::new();
    for (index, &group) in markers.iter().enumerate() {
        writer.add(
            Tgi {
                type_id: DOWNLOAD_MARKER,
                group,
                instance: index as u64 + 1,
            },
            &[],
            false,
        )?;
    }
    if let Some(instance) = lot {
        let mut bytes = [0; 106];
        bytes[0] = 31;
        bytes[46] = 2;
        bytes[50] = 3;
        bytes[58] = 4;
        bytes[102] = 100;
        writer.add(
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance,
            },
            &bytes,
            true,
        )?;
    }
    if let Some(instance) = household {
        writer.add(
            Tgi {
                type_id: 0x0628_53a8,
                group: 0,
                instance,
            },
            &household::fixture(),
            true,
        )?;
    }
    Ok(Package::from_bytes(writer.finish()?)?)
}

#[test]
fn first_marker_overrides_the_library_and_product() -> Result<()> {
    for (markers, profile, installed) in [
        (&[][..], 4, 160),
        (&[7, 0x0100_0000], 1, 160),
        (&[0x0200_0001, 0x0100_0000], 3, 3),
        (&[0x0300_0000], 2, 2),
    ] {
        let package = fixture(None, None, markers)?;
        assert_eq!(download_type(&package, None), profile);
        assert_eq!(download_type(&package, Some(23)), installed);
    }
    Ok(())
}

#[test]
fn installed_pack_codes_stay_unsigned_and_end_at_the_last_product() -> Result<()> {
    let package = fixture(None, None, &[])?;
    for (product, expected) in [(3, 0), (4, 8), (18, 120), (19, 128), (23, 160), (24, 0)] {
        assert_eq!(download_type(&package, Some(product)), expected);
    }
    Ok(())
}

#[test]
fn combines_independent_sections_and_appends_raw_utf16_to_the_catalog() -> Result<()> {
    let package = fixture(Some(5), Some(0x12), &[0x0200_0000])?;
    let name = vec![0x41, 0xd800, 0x42];
    let entry = read(&package, name.clone(), 0xface_f00d_002a_bcde, None)?;
    let mut output = vec![7, 8];
    entry.append_to(&mut output);

    let lot = [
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
    let family = [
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
    let mut expected = vec![7, 8];
    expected.extend(name);
    expected
        .extend(format!("\u{1d}3\u{1d}0xfacef00d002abcde\u{19}{lot}\u{19}{family}").encode_utf16());
    assert_eq!(output, expected);
    Ok(())
}

#[test]
fn reads_either_section_and_keeps_the_other_slot_empty() -> Result<()> {
    for (lot, household) in [(None, Some(2)), (Some(1), None), (Some(0), Some(0))] {
        let package = fixture(lot, household, &[])?;
        let entry = read(&package, vec![65], 1, Some(4))?;
        let mut output = Vec::new();
        entry.append_to(&mut output);
        let parts: Vec<_> = output.split(|&unit| unit == 0x19).collect();
        assert_eq!(parts.len(), 3);
        assert!(parts[0]
            .iter()
            .copied()
            .eq("A\u{1d}8\u{1d}0x0000000000000001".encode_utf16()));
        assert_eq!(parts[1].is_empty(), lot.unwrap_or_default() == 0);
        assert_eq!(parts[2].is_empty(), household.unwrap_or_default() == 0);
    }
    Ok(())
}

#[test]
fn metadata_alone_does_not_create_an_entry() -> Result<()> {
    let package = fixture(None, None, &[0x0100_0000])?;
    assert!(read(&package, Vec::new(), 0, None).is_err());
    Ok(())
}
