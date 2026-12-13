use super::*;
use crate::saved_native_reader::TEST_WORLD;
use oh_dbpf::{Package, PackageWriter};
use oh_formats::sim_presets::parse_simo;
use std::sync::Arc;

const KEY: Tgi = Tgi {
    type_id: types::SIMO,
    group: 1,
    instance: 42,
};

fn part(key: Tgi) -> Part {
    Part {
        key,
        category: 3,
        preset: Vec::new(),
        materials: [[resources::managed_key([0; 16]); 2]; 5],
    }
}

fn fixture(parts: &[Part]) -> Outfit<'_> {
    Outfit {
        uniform_components: 0x1abc_def0_0000_0008,
        age_gender_species: 0x2410,
        skin_tone: Tgi {
            type_id: types::TONE,
            group: 0,
            instance: 2,
        },
        skin_tone_index: 0.25,
        secondary_normal_map_weights: [0.5, 0.125],
        morph_weights: [0.1, 0.2, 0.3, 0.4],
        hair_colors: [0xff00_80ff, 0xffff_0000, 0xff00_ff00],
        num_curls: 12.,
        curl_pixel_radius: 3.5,
        fur_map: Tgi {
            type_id: types::DDS,
            group: 3,
            instance: 7,
        },
        parts,
        face_blends: &[(
            Tgi {
                type_id: types::PET_BLEND,
                group: 0,
                instance: 12,
            },
            -0.625,
        )],
    }
}

pub(crate) fn store_model_outfit(key: Tgi, casp: Tgi) -> Result<()> {
    let empty = resources::managed_key([0; 16]);
    store(
        key,
        Outfit {
            age_gender_species: 0x20,
            skin_tone: empty,
            fur_map: empty,
            face_blends: &[],
            ..fixture(&[part(casp)])
        },
    )
}

#[test]
fn world_cache_is_distinct_from_handles_and_owned_model_bytes() -> Result<()> {
    let _world = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let key = resources::managed_key_bytes(Some(KEY));
    assert!(store(KEY, fixture(&[])).is_err());
    let package = Arc::new(Package::from_bytes(PackageWriter::new().finish()?)?);
    let scope = save_resource_scope::mount_saved_world(package.clone(), None, None)?;
    let parts = [part(Tgi {
        type_id: types::CASP,
        group: 0,
        instance: 5,
    })];
    assert!(store(parts[0].key, fixture(&parts)).is_err());
    store(KEY, fixture(&parts))?;
    assert!(store(KEY, fixture(&[])).is_err());
    assert_eq!(resources::resource_exists(key), 1);
    assert!(resources::keys_of_type(types::SIMO).contains(&KEY));
    assert_eq!(
        resources::count_resources(KEY.instance, KEY.group, KEY.type_id),
        1
    );
    let first = resources::sim_outfit_load(key);
    let second = resources::sim_outfit_load(key);
    assert_ne!(first, second);
    assert_eq!(resources::sim_outfit_part_count(first), 1);
    resources::sim_outfit_free(first);
    assert_eq!(resources::sim_outfit_part_count(first), 0);
    let bytes = resources::with_outfit(KEY, |bytes| Ok(bytes.to_vec()))?;
    add_ref(key);
    assert_eq!(uncache(key), 1);
    assert_eq!(uncache(key), 0);
    assert_eq!(resources::resource_exists(key), 0);
    assert_eq!(resources::sim_outfit_age_gender_species(second), 0x2410);
    assert_eq!(parse_simo(&bytes)?.parts[0].key, Some(parts[0].key));
    resources::sim_outfit_free(second);
    store(KEY, fixture(&[]))?;
    drop(scope);
    let _new = save_resource_scope::mount_saved_world(package, None, None)?;
    assert!(!save_resource_scope::contains(&KEY));
    assert_eq!(uncache(key), 0);
    Ok(())
}
