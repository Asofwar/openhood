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
fn wide_picture_keeps_the_final_two_by_one_level() -> Result<()> {
    let data = encode_image(&vec![255; 512 * 256 * 4], [512, 256])?;
    let dds = texture::parse(&data)?;
    assert_eq!(dds.mips()[8].dimensions(), (2, 1));
    assert_eq!(dds.mips()[9].dimensions(), (1, 1));
    assert_eq!(dds.to_rgba8(9)?, vec![255; 4]);
    Ok(())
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
fn deleting_a_photo_retires_only_that_travel_key_and_preserves_active_reads() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let key = Tgi {
        type_id: types::DDS,
        group: GROUP,
        instance: 0x4455_6677_8899_aabb,
    };
    let mut managed = [0; 16];
    managed[..4].copy_from_slice(&key.type_id.to_le_bytes());
    managed[4..8].copy_from_slice(&key.group.to_le_bytes());
    managed[8..].copy_from_slice(&key.instance.to_le_bytes());
    assert_eq!(delete(managed), 0);
    let other = Tgi { group: 9, ..key };
    let mut writer = PackageWriter::new();
    writer.add(other, b"separate group", false)?;
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    let _mount = save_resource_scope::mount_saved_world(package.clone(), None, None)?;
    assert_eq!(
        save_resource_scope::add_photo(&package, key, vec![2, 7])?,
        key
    );
    assert!(!save_resource_scope::delete_photo(&other));
    assert_eq!(resources::resource_exists(managed), 1);
    let result = save_resource_scope::with_resource(&key, |data| {
        assert_eq!(delete(managed), 1);
        assert_eq!(delete(managed), 0);
        assert_eq!(resources::resource_exists(managed), 0);
        Ok(data.to_vec())
    })?;
    assert_eq!(result.unwrap(), [2, 7]);
    assert_eq!(save_resource_scope::keys_of_type(types::DDS), [other]);
    Ok(())
}

#[test]
fn travel_mount_reads_only_memory_photos_and_cannot_modify_the_archive() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let root = tempfile::tempdir()?;
    let slot = root.path().join("Story.sims3");
    std::fs::create_dir(&slot)?;
    let key = Tgi {
        type_id: types::DDS,
        group: GROUP,
        instance: 9,
    };
    let unrelated = Tgi { group: 22, ..key };
    let unmounted = Tgi {
        instance: 10,
        ..key
    };
    let mut fixture = PackageWriter::new();
    fixture.add(Tgi { type_id: 42, ..key }, b"world data", false)?;
    std::fs::write(slot.join("Home.nhd"), fixture.finish()?)?;
    let mut companion = PackageWriter::new();
    companion.add(unmounted, b"other archive", false)?;
    std::fs::write(slot.join("Companion.package"), companion.finish()?)?;
    let mut travel = PackageWriter::new();
    travel.add(key, b"fixture picture", true)?;
    travel.add(unrelated, b"other group", true)?;
    let expected = travel.finish()?;
    let db = slot.join("TRAVELdb.Package");
    std::fs::write(&db, &expected)?;
    let opened = crate::save_slot::IndexedSaveSlot::open(&slot)?;
    let package = opened.active_world_package();
    let mount = save_resource_scope::mount_saved_world(package.clone(), None, None)?;
    mount.add_travel_photos(opened.travel_database().unwrap())?;
    drop(opened);
    assert_eq!(save_resource_scope::keys_of_type(types::DDS), [key]);
    assert!(!resources::resource_exists_by_key(&unmounted));
    assert!(!resources::resource_exists_by_key(&unrelated));
    assert_eq!(
        windows::visit_image_bytes(key, |bytes| assert_eq!(bytes, b"fixture picture"))?,
        Some(())
    );
    let capture = save_resource_scope::add_photo(&package, key, vec![3])?;
    assert_eq!(capture.instance, key.instance + 1);
    assert!(save_resource_scope::delete_photo(&key));
    assert!(!resources::resource_exists_by_key(&key));
    assert!(resources::resource_exists_by_key(&capture));
    drop(mount);
    assert_eq!(std::fs::read(db)?, expected);
    Ok(())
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
