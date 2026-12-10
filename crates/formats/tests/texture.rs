use oh_formats::texture::{self, Error, Format};
use proptest::prelude::*;

fn dds(width: u32, height: u32, mip_count: u32, words: [u32; 7], payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 128];
    bytes[..4].copy_from_slice(b"DDS ");
    for (offset, value) in [
        (4, 124),
        (8, 0x1007),
        (12, height),
        (16, width),
        (28, mip_count),
        (76, 32),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    for (index, field) in words.into_iter().enumerate() {
        let offset = 80 + index * 4;
        bytes[offset..offset + 4].copy_from_slice(&field.to_le_bytes());
    }
    bytes.extend_from_slice(payload);
    bytes
}

fn dxt(width: u32, height: u32, mip_count: u32, fourcc: [u8; 4], payload: &[u8]) -> Vec<u8> {
    dds(
        width,
        height,
        mip_count,
        [4, u32::from_le_bytes(fourcc), 0, 0, 0, 0, 0],
        payload,
    )
}

#[test]
fn reads_bc1_mips_without_copying_and_crops_partial_blocks() {
    let block = [0, 0xf8, 0xe0, 7, 0, 0, 0, 0];
    let payload = [block, [0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]].concat();
    let bytes = dxt(4, 4, 2, *b"DXT1", &payload);
    let tex = texture::parse(&bytes).unwrap();
    assert_eq!(tex.format(), Format::Bc1);
    assert_eq!(tex.mips().len(), 2);
    assert_eq!(tex.mips()[0].data().as_ptr(), bytes[128..].as_ptr());
    assert_eq!(tex.to_rgba8(0).unwrap(), [255, 0, 0, 255].repeat(16));
    assert_eq!(tex.mips()[1].dimensions(), (2, 2));
    assert_eq!(tex.to_rgba8(1).unwrap(), [0, 0, 0, 0].repeat(4));
    assert!(matches!(tex.to_rgba8(2), Err(Error::Mip(2))));
}

#[test]
fn decodes_bc3_four_color_and_alpha_palette() {
    let payload = [
        0x10, 0x20, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x1f, 0, 0, 0xf8, 0xff, 0xff, 0xff, 0xff,
    ];
    let bytes = dxt(2, 2, 1, *b"DXT5", &payload);
    let tex = texture::parse(&bytes).unwrap();
    assert_eq!(tex.format(), Format::Bc3);
    assert_eq!(tex.to_rgba8(0).unwrap(), [170, 0, 85, 255].repeat(4));
}

#[test]
fn reads_rgba_and_pitch_padded_bgra() {
    let rgba = dds(
        2,
        2,
        1,
        [65, 0, 32, 0xff, 0xff00, 0xff0000, 0xff000000],
        &[1, 2, 3, 4].repeat(4),
    );
    assert_eq!(
        texture::parse(&rgba).unwrap().to_rgba8(0).unwrap(),
        [1, 2, 3, 4].repeat(4)
    );

    let mut bgra = dds(
        2,
        2,
        1,
        [65, 0, 32, 0xff0000, 0xff00, 0xff, 0xff000000],
        &[3, 2, 1, 4, 7, 6, 5, 8, 99, 99, 99, 99].repeat(2),
    );
    bgra[8..12].copy_from_slice(&0x100fu32.to_le_bytes());
    bgra[20..24].copy_from_slice(&12u32.to_le_bytes());
    let tex = texture::parse(&bgra).unwrap();
    assert_eq!(tex.format(), Format::Bgra8);
    assert_eq!(tex.mips()[0].row_pitch(), 12);
    assert_eq!(tex.to_rgba8(0).unwrap(), [1, 2, 3, 4, 5, 6, 7, 8].repeat(2));
}

#[test]
fn rejects_truncated_and_impossible_layouts() {
    let bytes = dxt(4, 4, 1, *b"DXT1", &[0; 8]);
    for limit in 0..bytes.len() {
        assert!(texture::parse(&bytes[..limit]).is_err());
    }
    let mut invalid = bytes;
    invalid[28..32].copy_from_slice(&4u32.to_le_bytes());
    assert!(matches!(
        texture::parse(&invalid),
        Err(Error::MipCount { .. })
    ));
    assert!(matches!(texture::parse(&[0]), Err(Error::Placeholder)));
}

#[test]
fn previews_extra_legacy_formats_observed_in_packages() {
    let mut bc2 = [0xaau8; 16];
    bc2[8..].copy_from_slice(&[0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    let data = dxt(4, 4, 1, *b"DXT3", &bc2);
    assert_eq!(
        texture::parse(&data).unwrap().to_rgba8(0).unwrap(),
        [170, 170, 170, 170].repeat(16)
    );

    for (fields, encoded, expected) in [
        ([0x20000, 0, 8, 0xff, 0, 0, 0], &[5][..], [5, 5, 5, 255]),
        ([0x20001, 0, 16, 0xff, 0, 0, 0xff00], &[5, 4], [5, 5, 5, 4]),
        (
            [0x80000, 0, 16, 0xff, 0xff00, 0, 0],
            &[128, 127],
            [0, 255, 128, 255],
        ),
        (
            [0x80000, 0, 32, 0xff, 0xff00, 0xff0000, 0xff000000],
            &[0, 128, 127, 0],
            [128, 0, 255, 128],
        ),
        (
            [4, 113, 0, 0, 0, 0, 0],
            &[0, 0x38, 0, 0xbc, 0, 0x40, 0, 0x3c],
            [128, 0, 255, 255],
        ),
    ] {
        let data = dds(1, 1, 1, fields, encoded);
        assert_eq!(
            texture::parse(&data).unwrap().to_rgba8(0).unwrap(),
            expected
        );
    }
}

#[test]
fn borrows_and_decodes_cubemap_faces_and_mips_in_storage_order() {
    let faces = [
        [(0xf800_u16, [255, 0, 0, 255]), (0x0800, [8, 0, 0, 255])],
        [(0x07e0, [0, 255, 0, 255]), (0x0020, [0, 4, 0, 255])],
        [(0x001f, [0, 0, 255, 255]), (0x0001, [0, 0, 8, 255])],
        [(0xffe0, [255, 255, 0, 255]), (0x0820, [8, 4, 0, 255])],
        [(0xf81f, [255, 0, 255, 255]), (0x0801, [8, 0, 8, 255])],
        [(0x07ff, [0, 255, 255, 255]), (0x0021, [0, 4, 8, 255])],
    ];
    let payload: Vec<_> = faces
        .iter()
        .flatten()
        .flat_map(|(color, _)| {
            let [lo, hi] = color.to_le_bytes();
            [lo, hi, 0, 0, 0, 0, 0, 0]
        })
        .collect();
    let mut bytes = dxt(4, 4, 2, *b"DXT1", &payload);
    bytes[112..116].copy_from_slice(&0xfe00u32.to_le_bytes());
    let tex = texture::parse(&bytes).unwrap();
    assert_eq!(tex.face_count(), 6);
    for (face, pair) in faces.into_iter().enumerate() {
        let levels = tex.face_mips(face).unwrap();
        for (mip, (_, color)) in pair.into_iter().enumerate() {
            let start = 128 + (face * 2 + mip) * 8;
            assert_eq!(levels[mip].data().as_ptr(), bytes[start..].as_ptr());
            let size = 4 >> mip;
            assert_eq!(
                tex.to_rgba8_face(face, mip).unwrap(),
                color.repeat(size * size)
            );
        }
    }
    assert!(tex.face_mips(6).is_none());
    assert!(matches!(tex.to_rgba8_face(6, 0), Err(Error::Face(6))));
    assert!(matches!(tex.to_rgba8_face(5, 2), Err(Error::Mip(2))));
    assert_eq!(tex.to_rgba8(1).unwrap(), [8, 0, 0, 255].repeat(4));
}

proptest! {
    #[test]
    fn malformed_dds_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        let _ = texture::parse(&bytes);
        let mut framed = dxt(4, 4, 1, *b"DXT1", &[]);
        for (offset, byte) in bytes.into_iter().enumerate() {
            if offset + 4 < framed.len() {
                framed[offset + 4] ^= byte;
            } else {
                framed.push(byte);
            }
        }
        if let Ok(tex) = texture::parse(&framed) {
            let _ = tex.to_rgba8(0);
        }
    }
}
