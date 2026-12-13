use super::*;
use crate::{resources, save_resource_scope, saved_native_reader::TEST_WORLD, windows};
use oh_dbpf::{Package, PackageWriter};
use oh_formats::texture::{self, Format};
use std::sync::Arc;

fn fixture() -> Vec<u8> {
    let mut rgba = vec![0; 512 * 512 * 4];
    for (i, pixel) in rgba.chunks_exact_mut(4).enumerate() {
        let channel = usize::from(i % 512 >= 256) + usize::from(i / 512 >= 256);
        pixel[channel] = 255;
        pixel[3] = i as u8;
    }
    rgba
}

#[test]
fn photo_roundtrip_preserves_orientation_and_every_level() -> Result<()> {
    let data = encode(&fixture())?;
    assert_eq!(data.len(), 174_904);
    let dds = texture::parse(&data)?;
    assert_eq!(dds.format(), Format::Bc1);
    assert_eq!(dds.mips().len(), 10);
    for (level, mip) in dds.mips().iter().enumerate() {
        let side = 512 >> level;
        assert_eq!(mip.dimensions(), (side, side));
        let pixels = dds.to_rgba8(level)?;
        assert!(pixels.chunks_exact(4).all(|p| p[3] == 255));
        if side >= 8 {
            assert_eq!(&pixels[..4], [255, 0, 0, 255]);
            assert_eq!(&pixels[pixels.len() - 4..], [0, 0, 255, 255]);
            let edge = 4 * side as usize;
            assert_eq!(&pixels[edge - 4..edge], [0, 255, 0, 255]);
        } else if side == 1 {
            assert_eq!(pixels, [66, 130, 66, 255]);
        } else {
            // All three primaries share one BC1 line in these small levels.
            let edge = 4 * side as usize;
            let green = pixels[edge - 3];
            assert!(green > pixels[1] && green > pixels[pixels.len() - 3]);
        }
    }
    Ok(())
}

#[test]
fn bc1_selects_the_opaque_palette_and_preserves_isoluminant_colours() {
    let three = bc1::block(std::array::from_fn(|i| {
        [[0; 3], [255; 3], [128; 3], [128; 3]][i % 4]
    }));
    assert_eq!(three, [0, 0, 255, 255, 0xa4, 0xa4, 0xa4, 0xa4]);
    let four = bc1::block(std::array::from_fn(|i| {
        [[0; 3], [85; 3], [170; 3], [255; 3]][i % 4]
    }));
    assert!(u16::from_le_bytes([four[0], four[1]]) > u16::from_le_bytes([four[2], four[3]]));
    assert_eq!(four[4..], [0x2d; 4]);
    let flat_luma = bc1::block(std::array::from_fn(|i| [[236, 0, 0], [0, 120, 0]][i % 2]));
    assert_ne!(flat_luma[..2], flat_luma[2..4]);
    assert_ne!(flat_luma[4] & 3, (flat_luma[4] >> 2) & 3);
}

#[test]
fn photo_lives_in_its_world_and_remains_readable_after_image_release() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let rgba = fixture();
    assert!(store(&rgba).is_err());
    let seed = Tgi {
        type_id: types::DDS,
        group: GROUP,
        instance: 41,
    };
    let mut writer = PackageWriter::new();
    writer.add(seed, b"claimed", false)?;
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    let mount = save_resource_scope::mount_saved_world(package.clone(), None, None)?;
    assert!(store(&rgba[..rgba.len() - 1]).is_err());
    assert!(store(&vec![0; rgba.len() + 1]).is_err());
    assert_eq!(save_resource_scope::keys_of_type(types::DDS), [seed]);
    let key = store(&rgba)?;
    assert_eq!((key.type_id, key.group), (types::DDS, 0x0269_d005));
    assert!(resources::resource_exists_by_key(&key));
    assert_eq!(
        resources::count_resources(key.instance, key.group, key.type_id),
        1
    );
    assert!(resources::keys_of_type(types::DDS).contains(&key));
    let image = windows::load_ui_image(key.instance, key.group, key.type_id).unwrap();
    assert_ne!(image, 0);
    windows::destroy_image(image);
    let delivered = windows::visit_image_bytes(key, |bytes| {
        assert!(resources::resource_exists_by_key(&key));
        assert_eq!(texture::parse(bytes).unwrap().mips().len(), 10);
    })?;
    assert_eq!(delivered, Some(()));
    for expected in [42, 43] {
        let allocated = save_resource_scope::add_photo(&package, seed, vec![1, 2, 3])?;
        assert_eq!(allocated.instance, expected);
    }
    assert_eq!(
        save_resource_scope::with_resource(&seed, |b| Ok(b.to_vec()))?.unwrap(),
        b"claimed"
    );
    drop(mount);
    assert!(!resources::resource_exists_by_key(&key));
    assert_eq!(
        windows::visit_image_bytes(key, |_| panic!("stale picture"))?,
        None
    );
    assert!(save_resource_scope::add_photo(&package, seed, vec![]).is_err());
    Ok(())
}
