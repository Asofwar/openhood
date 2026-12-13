use std::sync::Arc;

use anyhow::Result;
use oh_dbpf::{Package, PackageWriter, Tgi};

use super::*;
use crate::saved_native_reader::TEST_WORLD;

const KEY: Tgi = Tgi {
    type_id: types::COMPOUND_BLEND,
    group: 0x1234,
    instance: 0x1000_0000_0000_0042,
};

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|word| word.to_le_bytes()).collect()
}

#[test]
fn loaded_preset_exposes_ordered_weights_until_its_own_handle_is_freed() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mut bytes = words(&[2, 1]);
    bytes.extend(0x03a9_u16.to_le_bytes());
    bytes.extend(words(&[0x200, 0x8000_0001, 5]));
    let id = 0x1122_3344_5566_7788_u64;
    for (weight, instance) in [
        (0.0_f32, 1),
        (0.5, id),
        (-0.0, 2),
        (1.0, EXCLUDED_INSTANCE),
        (-0.125, id),
    ] {
        bytes.extend(weight.to_le_bytes());
        bytes.extend(instance.to_le_bytes());
        bytes.extend(words(&[0xaabb_ccdd, types::FACE]));
    }
    let mut writer = PackageWriter::new();
    writer.add(KEY, &bytes, true)?;
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    let mount = save_resource_scope::mount_saved_world(package, None, None)?;
    let key = resources::managed_key_bytes(Some(KEY));
    let first = load(key);
    let second = load(key);
    drop(mount);
    assert_eq!(first >> 24, 0x35);
    assert_ne!(first, second);
    assert_eq!(region(first), 0x200);
    assert_eq!(age_gender(first), 0x8000_0001);
    assert_eq!(count(first), 2);
    assert_eq!(lock()[&first].name, [0x03a9]);
    for (index, amount) in [(0, 0.5_f32), (1, -0.125)] {
        let actual = info(first, index);
        assert_eq!(actual[..8], words(&[types::FACE, 0xaabb_ccdd]));
        assert_eq!(actual[8..16], id.to_le_bytes());
        assert_eq!(actual[16..20], amount.to_le_bytes());
        assert_eq!(actual[20..], [0; 4]);
    }
    assert_eq!(info(first, 2), [0; 24]);
    free(first);
    free(first);
    assert_eq!(count(second), 2);
    free(second);
    for handle in [0, first, second, first ^ (1 << 31)] {
        assert_eq!(
            (region(handle), age_gender(handle), count(handle)),
            (0, 0, 0)
        );
        assert_eq!(info(handle, 0), [0; 24]);
        assert!(name(handle).is_null());
    }
    Ok(())
}

#[test]
fn bad_resource_never_publishes_a_handle_and_legacy_name_is_null() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mut writer = PackageWriter::new();
    let broken = Tgi { group: 0, ..KEY };
    let wrong_type = Tgi {
        type_id: types::FACE,
        ..KEY
    };
    let legacy = words(&[1, 7, 0]);
    writer.add(KEY, &legacy, false)?;
    writer.add(broken, &words(&[3, 1, 0]), false)?;
    writer.add(wrong_type, &legacy, false)?;
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    let _mount = save_resource_scope::mount_saved_world(package, None, None)?;
    for key in [broken, wrong_type] {
        assert_eq!(load(resources::managed_key_bytes(Some(key))), 0);
    }
    let handle = load(resources::managed_key_bytes(Some(KEY)));
    assert_eq!(age_gender(handle), 7);
    assert_eq!(region(handle), 0);
    assert!(name(handle).is_null());
    free(handle);
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn load_compound_blends_from_the_installed_catalog() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let catalog = resources::player_vfs()?;
    let mut total = 0;
    let mut entries = 0;
    for resource in catalog.iter_type(types::COMPOUND_BLEND) {
        let key = resource.tgi();
        let handle = load(resources::managed_key_bytes(Some(key)));
        assert_ne!(handle, 0, "{key}");
        let length = count(handle);
        for index in 0..length {
            let record = info(handle, index);
            assert_ne!(&record[..16], &[0; 16], "{key}");
            assert_eq!(&record[20..], &[0; 4], "{key}");
        }
        free(handle);
        total += 1;
        entries += length;
    }
    eprintln!("{total} compound blends, {entries} entries");
    assert!(total > 0 && entries > 0);
    Ok(())
}
