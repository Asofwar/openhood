use super::*;

#[test]
fn each_description_resolves_to_its_own_ui_images() {
    let variants = [
        (Picture::Prom, 5, 0x4638_d6d0),
        (Picture::Booth, 6, 0x56fe_4680),
        (Picture::Object, 7, 0x85aa_4520),
        (Picture::SelfPhoto, 8, 0x0e99_21f0),
        (Picture::Sculpture, 9, 0x7aed_2fc0),
        (Picture::Arena, 10, 0x7461_adb0),
    ];
    for (picture, tag, base) in variants {
        let source = picture.source(0xfa55_2211_3355_6677);
        let request = picture.request(12, 19, 0x8000_000c).unwrap();
        assert_eq!((request.template, request.target), (12, 19));
        assert_eq!((request.kind, request.size), (tag, 2));
        assert!(picture.request(12, 0, 16).is_none());
        for size in 0..4 {
            let key = windows::database_key(source, 0, size, 0, 0).unwrap();
            assert_eq!(
                key,
                Tgi {
                    type_id: base + size as u32,
                    ..source
                }
            );
            assert!(crate::household_thumbnails::is_image(key));
        }
        assert_eq!(
            photo_resource::is_photo(&source),
            picture != Picture::Sculpture
        );
    }
    let sheet = Tgi {
        type_id: types::DDS,
        group: 0x02bd_69a0,
        instance: 17,
    };
    let key = windows::database_key(sheet, 0, 2, 0, 0).unwrap();
    assert_eq!(
        key,
        Tgi {
            type_id: 0x56fe_4682,
            ..sheet
        }
    );
    assert!(windows::database_key(Tgi { group: 0, ..sheet }, 0, 0, 0, 0).is_none());
}

#[test]
fn rectangular_photos_keep_all_levels_after_one_axis_reaches_one() {
    let pixels = [255, 0, 0, 255].repeat(32);
    let data = photo_resource::encode_bc1(&pixels, [16, 2]).unwrap();
    let texture = oh_formats::texture::parse(&data).unwrap();
    assert_eq!(
        texture
            .mips()
            .iter()
            .map(|mip| mip.dimensions())
            .collect::<Vec<_>>(),
        [(16, 2), (8, 1), (4, 1), (2, 1), (1, 1)]
    );
    assert_eq!(texture.to_rgba8(4).unwrap(), [255, 0, 0, 255]);
    assert!(photo_resource::encode_bc1(&pixels, [0, 2]).is_err());
    assert!(photo_resource::encode_bc1(&pixels, [16, 3]).is_err());
}
