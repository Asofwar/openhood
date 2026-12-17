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

pub(crate) fn parsed(flags: u32, parts: &[Tgi]) -> oh_formats::sim_presets::Outfit {
    let parts = parts.iter().copied().map(part).collect::<Vec<_>>();
    let mut value = fixture(&parts);
    value.age_gender_species = flags;
    parse_simo(&value.encode().unwrap()).unwrap()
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
fn sim_outfit_preset_queries_copy_utf16_from_the_first_exact_part() -> Result<()> {
    use crate::resources::outfit::preset_units;
    let _world = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let base = Tgi {
        type_id: types::CASP,
        group: 1,
        instance: 17,
    };
    let target = Tgi { group: 2, ..base };
    let empty = Tgi { group: 3, ..base };
    let mut parts = [part(base), part(target), part(target), part(empty)];
    parts[0].preset = "other group".encode_utf16().collect();
    parts[1].preset =
        r#"<preset><complate name="Test"><value key="Label" value="Ω🌱"/></complate></preset>"#
            .encode_utf16()
            .collect();
    parts[2].preset = "second match".encode_utf16().collect();
    let package = Arc::new(Package::from_bytes(PackageWriter::new().finish()?)?);
    let _scope = save_resource_scope::mount_saved_world(package, None, None)?;
    store(KEY, fixture(&parts))?;
    let outfit_key = resources::managed_key_bytes(Some(KEY));
    let handle = resources::sim_outfit_load(outfit_key);
    assert_ne!(handle, 0);
    let second = resources::sim_outfit_load(outfit_key);
    let text: Vec<_> = "Ω🌱".encode_utf16().collect();
    let selected = resources::managed_key_bytes(Some(target));
    let original = preset_units(handle, target).unwrap();
    let set = crate::resources::outfit::set_preset;
    set(handle, selected, Some(text.clone()));
    set(second, selected, None);
    assert_eq!(preset_units(second, target), Some(text.clone()));
    let model = resources::with_outfit(KEY, |bytes| Ok(parse_simo(bytes)?))?;
    let encoded = |units: &[u16]| {
        units
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .collect::<Vec<_>>()
    };
    assert_eq!(model.xml_preset(1).unwrap().xml_utf16le, encoded(&text));
    assert_eq!(
        model.xml_preset(2).unwrap().xml_utf16le,
        encoded(&parts[2].preset)
    );
    set(second, selected, Some(vec![]));
    assert_eq!(preset_units(handle, target), None);
    set(second, selected, Some(parts[1].preset.clone()));
    assert_eq!(preset_units(handle, target).unwrap(), original);
    resources::sim_outfit_free(second);
    assert_eq!(uncache(outfit_key), 1);
    let query = |part| preset_units(handle, part);
    assert!(query(empty).is_none());
    assert!(query(Tgi {
        instance: 18,
        ..target
    })
    .is_none());
    let units = query(target).expect("matching preset");
    resources::sim_outfit_free(handle);
    assert!(query(target).is_none());
    let xml = String::from_utf16(&units)?;
    assert!(xml.starts_with("<?xml"));
    assert!(xml.contains(r#"<value key="Label" value="Ω🌱"/>"#));
    Ok(())
}

#[test]
fn sim_outfit_getters_share_package_and_builder_semantics() -> Result<()> {
    use crate::resources::outfit::*;
    let _world = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let source = fixture(&[]);
    let from_package = Tgi { group: 0, ..KEY };
    let mut writer = PackageWriter::new();
    writer.add(from_package, &source.encode()?, true)?;
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    let _scope = save_resource_scope::mount_saved_world(package, None, None)?;
    store(KEY, fixture(&[]))?;
    for key in [KEY, from_package] {
        let key = resources::managed_key_bytes(Some(key));
        let h = resources::sim_outfit_load(key);
        assert_ne!(h, 0);
        assert_eq!(uncache(key), i8::from(resources::managed_key(key) == KEY));
        assert_eq!(uniform(h), source.uniform_components);
        assert_eq!(curls(h), source.num_curls);
        assert_eq!(curl_radius(h), source.curl_pixel_radius);
        assert_eq!(resources::managed_key(fur_map(h)), source.fur_map);
        assert_eq!(resources::managed_key(skin_tone(h)), source.skin_tone);
        assert_eq!(skin_tone_index(h), source.skin_tone_index);
        assert_eq!(
            [normal(h, 0), normal(h, 1)],
            source.secondary_normal_map_weights
        );
        assert_eq!(normal(h, 2), 0.);
        assert_eq!(std::array::from_fn(|i| morph(h, i)), source.morph_weights);
        assert_eq!(color(h, 0), [0., 128. / 255., 1.]);
        assert_eq!(color(h, 1), [1., 0., 0.]);
        assert_eq!(color(h, 2), [0., 1., 0.]);
        assert_eq!(blend_count(h), 1);
        let mut info = [0; 24];
        let (blend_key, weight) = source.face_blends[0];
        info[..16].copy_from_slice(&resources::managed_key_bytes(Some(blend_key)));
        info[16..20].copy_from_slice(&weight.to_le_bytes());
        assert_eq!(blend(h, 0), info);
        assert_eq!(blend(h, 1), [0; 24]);
        resources::sim_outfit_free(h);
        assert_eq!(blend_count(h), 0);
        assert_eq!(blend(h, 0), [0; 24]);
        assert_eq!(uniform(h), u64::MAX);
        assert_eq!(color(h, 0), [0.; 3]);
        assert_eq!(fur_map(h), [0; 16]);
        assert_eq!(curls(h), 0.);
        assert_eq!(curl_radius(h), 0.);
    }
    Ok(())
}

#[test]
fn outfit_aliases_and_model_requests_follow_the_loaded_resource_generation() -> Result<()> {
    use crate::resources::outfit::{
        curl_radius, curls, fur_map, morph, set_curl_radius, set_curls, set_fur_map, set_morph,
    };

    let _world = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let package = Arc::new(Package::from_bytes(PackageWriter::new().finish()?)?);
    let _scope = save_resource_scope::mount_saved_world(package, None, None)?;
    let source = fixture(&[]);
    store(KEY, fixture(&[]))?;
    let key = resources::managed_key_bytes(Some(KEY));
    let first = resources::sim_outfit_load(key);
    let other = resources::sim_outfit_load(key);
    assert_ne!(first, other);
    set_morph(first, 1, 0.875);
    set_morph(first, 3, -0.25);
    let fur = Tgi {
        group: 7,
        instance: 0x0102_0304_0506_0708,
        ..source.fur_map
    };
    let packed = resources::managed_key_bytes(Some(fur));
    set_curls(first, -1.5);
    set_curl_radius(other, -0.);
    set_fur_map(first, packed);
    resources::sim_outfit_free(first);
    assert_eq!(morph(other, 1), 0.875);
    set_curls(first, 2.);
    assert_eq!(curls(other), -1.5);
    assert_eq!(curl_radius(other).to_bits(), (-0_f32).to_bits());
    assert_eq!(fur_map(other), packed);
    let model = resources::with_outfit(KEY, |bytes| Ok(parse_simo(bytes)?.appearance))?;
    assert_eq!(model.body_weights.unwrap()[1], 0.875);
    assert_eq!(model.morph_d, Some(-0.25));
    assert_eq!(model.fur_map, Some(fur));
    assert_eq!(model.num_curls, Some(-1.5));
    assert_eq!(
        model.curl_pixel_radius.unwrap().to_bits(),
        (-0_f32).to_bits()
    );
    set_fur_map(other, [0; 16]);
    assert_eq!(fur_map(other), [0; 16]);
    assert_eq!(
        resources::with_outfit(KEY, |bytes| Ok(parse_simo(bytes)?.appearance.fur_map))?,
        None
    );
    let original = save_resource_scope::with_resource(&KEY, |bytes| Ok(bytes.to_vec()))?;
    assert_eq!(original.unwrap(), source.encode()?);
    assert_eq!(uncache(key), 1);
    store(KEY, fixture(&[]))?;
    let next = resources::sim_outfit_load(key);
    assert_eq!(morph(next, 1), source.morph_weights[1]);
    assert_eq!(curls(next), source.num_curls);
    assert_eq!(
        fur_map(next),
        resources::managed_key_bytes(Some(source.fur_map))
    );
    assert_eq!(morph(other, 3), -0.25);
    resources::sim_outfit_free(other);
    resources::sim_outfit_free(next);
    Ok(())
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
