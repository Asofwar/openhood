use super::*;
use std::io::Cursor;

const TABLE: usize = 64 + 24 + 224;
const DATA: usize = 1024;
const FLAGS: usize = TABLE + 40 + 36;

fn fixture() -> Vec<u8> {
    let mut bytes = vec![0; DATA + 512];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..72].copy_from_slice(b"PE\0\0\x4c\x01\x02\x00");
    bytes[84..86].copy_from_slice(&224u16.to_le_bytes());
    bytes[88..90].copy_from_slice(&0x10bu16.to_le_bytes());
    bytes[148..152].copy_from_slice(&512u32.to_le_bytes());
    for (i, (name, flags)) in [
        (b".text\0\0\0", 0x6000_0020u32),
        (b".rdata\0\0", 0x4000_0040),
    ]
    .into_iter()
    .enumerate()
    {
        let s = &mut bytes[TABLE + i * 40..];
        s[..8].copy_from_slice(name);
        s[8..12].copy_from_slice(&512u32.to_le_bytes());
        s[16..20].copy_from_slice(&512u32.to_le_bytes());
        s[20..24].copy_from_slice(&(512 * (1 + i as u32)).to_le_bytes());
        s[36..40].copy_from_slice(&flags.to_le_bytes());
    }
    let colors = [0.5f32, 1., 0., 1., 0.25, 0., 1., 0.];
    let mut record = BEFORE.to_vec();
    record.extend(colors.into_iter().flat_map(f32::to_le_bytes));
    record.extend(AFTER);
    bytes[DATA..DATA + record.len()].copy_from_slice(&record);
    bytes[512..512 + BEFORE.len()].copy_from_slice(BEFORE);
    bytes
}

fn read(bytes: Vec<u8>) -> Result<[u32; 3]> {
    palette(&section(&mut Cursor::new(bytes), Section::ReadOnly)?.bytes)
}

#[test]
fn installed_sections_keep_the_preferred_base_and_bound_initialized_data() -> Result<()> {
    let mut image = fixture();
    image[116..120].copy_from_slice(&0x1200_0000_u32.to_le_bytes());
    let data = &mut image[TABLE + 40..];
    data[..8].copy_from_slice(b".data\0\0\0");
    data[8..12].copy_from_slice(&4096_u32.to_le_bytes());
    data[12..16].copy_from_slice(&0x3000_u32.to_le_bytes());
    data[36..40].copy_from_slice(&0xc000_0040_u32.to_le_bytes());
    let result = section(&mut Cursor::new(&image), Section::Data)?;
    assert_eq!(result.address, 0x1200_3000);
    assert_eq!(result.bytes, image[DATA..]);
    assert!(section(&mut Cursor::new(&image), Section::ReadOnly).is_err());
    image[116..120].copy_from_slice(&0xffff_cff0_u32.to_le_bytes());
    assert!(section(&mut Cursor::new(&image), Section::Data).is_err());
    image[116..120].copy_from_slice(&0xffff_fff0_u32.to_le_bytes());
    assert!(section(&mut Cursor::new(&image), Section::Data).is_err());
    Ok(())
}

#[test]
fn legacy_palette_requires_unique_aligned_colors_matching_the_builder() -> Result<()> {
    let mut image = fixture();
    let builder = read(image.clone())?;
    let colors = [0xfffe_0100u32, 0xff01_fe40, 0xff00_81ff];
    let mut row = Vec::new();
    for (offset, color) in [4, 8, 12].into_iter().zip(colors) {
        row.extend([b'x', b'y', offset]);
        row.extend(color.to_le_bytes());
    }
    let lookup = |bytes: &[u8]| {
        legacy_palette(
            &section(&mut Cursor::new(bytes), Section::Text)?.bytes,
            builder,
        )
    };
    image[DATA + 300..DATA + 321].copy_from_slice(&row);
    assert!(lookup(&image).is_err());
    image[600..621].copy_from_slice(&row);
    assert_eq!(lookup(&image)?, colors);
    for offset in [600, 602, 604, 606, 609, 616, 620, TABLE + 36] {
        let mut damaged = image.clone();
        damaged[offset] ^= 32;
        assert!(lookup(&damaged).is_err());
    }
    image[700..721].copy_from_slice(&row);
    assert!(lookup(&image).is_err());
    Ok(())
}

#[test]
fn exactly_one_read_only_palette_supplies_three_ordered_colors() -> Result<()> {
    assert_eq!(read(fixture())?, [0xffff_0000, 0xff00_ff40, 0xff00_80ff]);
    assert_eq!(pack([0.5 / 255., 1.5 / 255., 2.5 / 255.]), 0xff00_0202);
    assert_eq!(resolve([Some(1), Some(2), Some(3)])?, [1, 2, 3]);
    Ok(())
}

#[test]
fn rejects_executable_or_overlapping_sections_and_unknown_data() {
    let bytes = fixture();
    for len in [0, 60, 80, TABLE, TABLE + 40, DATA, bytes.len() - 1] {
        assert!(read(bytes[..len].to_vec()).is_err());
    }
    for (offset, value) in [
        (60, u32::MAX),
        (FLAGS, 0x6000_0040),
        (FLAGS - 16, 900),
        (DATA + BEFORE.len(), f32::NAN.to_bits()),
        (DATA + BEFORE.len(), 1.5f32.to_bits()),
    ] {
        let mut bad = bytes.clone();
        bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(read(bad).is_err());
    }
    let mut duplicate = bytes.clone();
    duplicate[DATA + 128..DATA + 128 + AFTER.len()].copy_from_slice(AFTER);
    assert!(read(duplicate).is_err());
    let mut gap = bytes;
    gap[DATA + BEFORE.len() + 32] = 0;
    assert!(read(gap).is_err());
}
