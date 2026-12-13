use super::*;
use crate::{
    save_resource_scope,
    saved_native_reader::TEST_WORLD,
    sim_builder::{self as builder, blends, parts},
};
use anyhow::Context;
use oh_dbpf::{Package, PackageWriter};
use oh_formats::sim_presets::parse_simo;
use std::sync::Arc;

fn units(name: &str) -> Vec<u16> {
    name.encode_utf16().collect()
}

#[test]
fn retry_suffix_is_unsigned_decimal_appended_to_the_original_name() {
    let mut instances = Vec::new();
    let key = choose_key(units("One Ж"), true, 0x1100_2233, |k| {
        instances.push(k.instance);
        instances.len() < 3
    })
    .unwrap();
    assert_eq!(key.type_id, types::SIMO);
    assert_eq!(key.group, 1);
    assert_eq!(
        instances,
        ["oNE Ж", "One Ж_872328684", "One Ж_3100584898"].map(|s| string_key(&units(s)))
    );
    assert_ne!(key.instance, string_key(&units("One ж_3100584898")));
    let mut probes = 0;
    assert!(choose_key(units("occupied"), false, 1, |key| {
        assert_eq!(key.group, 0);
        probes += 1;
        true
    })
    .is_none());
    assert_eq!(probes, 1000);
}

#[test]
fn cache_detaches_selected_parts_presets_and_nonzero_face_weights() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mut writer = PackageWriter::new();
    let face = |instance| Tgi {
        type_id: types::FACE,
        group: 2,
        instance,
    };
    let teen = face(string_key(&units("bodyTeen")));
    let extra = face(11);
    let zero = face(12);
    let mut blend = 3u32.to_le_bytes().to_vec();
    blend.push(0);
    blend.extend(6u32.to_le_bytes());
    blend.extend(0u32.to_le_bytes());
    for key in [teen, extra, zero] {
        writer.add(key, &blend, false)?;
    }
    let _mount = save_resource_scope::mount_saved_world(
        Arc::new(Package::from_bytes(writer.finish()?)?),
        None,
        None,
    )?;
    let h = builder::create();
    let bytes = |key| managed_key_bytes(Some(key));
    let casp = |group| Tgi {
        type_id: types::CASP,
        group,
        instance: 0x100_0000_0001,
    };
    for group in [1, 2, 3, 4, 5, 1] {
        assert!(parts::add(h, bytes(casp(group))));
    }
    let preset = units("<synthetic label='Ж'/>");
    parts::set_preset(h, bytes(casp(1)), Some(preset.clone()));
    let category = |key: Tgi| match key.group {
        1 => Some(3),
        2 => Some(32),
        3 => Some(63),
        4 => Some(67),
        _ => None,
    };
    for (key, amount) in [(teen, 0.125), (extra, -1.25), (zero, -0.)] {
        assert!(blends::set(h, bytes(key), amount));
    }
    let tone = Tgi {
        type_id: types::TONE,
        group: 2,
        instance: 100,
    };
    let fur = Tgi {
        type_id: types::DDS,
        group: 8,
        instance: 200,
    };
    builder::set_skin_tone(h, bytes(tone));
    builder::set_skin_tone_index(h, 0.25);
    builder::set_num_curls(h, 4.5);
    builder::set_curl_pixel_radius(h, 2.);
    builder::set_fur_map(h, bytes(fur));
    builder::set_age_gender_species(h, 0xaaaa_94a0);
    builder::set_secondary_normal_map_weight(h, 0, 0.75);
    builder::set_secondary_normal_map_weight(h, 1, -0.25);
    for (i, weight) in [0.1, -0.2, 0.8, 0.5].into_iter().enumerate() {
        builder::set_morph_weight(h, i, weight);
    }
    for (i, color) in [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]
        .into_iter()
        .enumerate()
    {
        builder::set_hair_color(h, i, color);
    }

    let mask = (1 << 3) | (1 << 63);
    let key = publish(h, units("First"), mask, false, category)?.unwrap();
    assert_eq!(
        key,
        Tgi {
            type_id: types::SIMO,
            group: 0,
            instance: string_key(&units("FIRST"))
        }
    );
    let other = publish(h, units("first"), u64::MAX, true, category)?.unwrap();
    assert_eq!(other, Tgi { group: 1, ..key });
    let third = publish(h, units("FIRST"), 0, false, category)?.unwrap();
    assert_ne!(third, key);
    assert!(builder::is_dirty(h));
    parts::clear(h, false, std::ptr::null_mut());
    builder::free(h);
    assert_eq!(save(h, Some(units("stale")), u64::MAX, false), [0; 16]);
    let cached = |key| resources::with_outfit(key, |data| Ok(parse_simo(data)?));
    let first = cached(key)?;
    assert_eq!(first.uniform_components, mask);
    assert_eq!(first.parts.len(), 3);
    assert_eq!(
        first
            .parts
            .iter()
            .map(|p| (p.key, p.category))
            .collect::<Vec<_>>(),
        [
            (Some(casp(1)), Some(3)),
            (Some(casp(3)), Some(63)),
            (Some(casp(1)), Some(3)),
        ]
    );
    assert_eq!(
        first.xml[0].xml_utf16le,
        preset
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    );
    assert!(first.xml[2].xml_utf16le.is_empty());
    let appearance = &first.appearance;
    assert_eq!(appearance.age_gender_species(), 0x9420);
    assert_eq!(appearance.body_weights, Some([0.1, -0.2, 0.8]));
    assert_eq!(appearance.morph_d, Some(0.5));
    assert_eq!(appearance.skin_tone, Some(tone));
    assert_eq!(appearance.skin_tone_position, Some(0.25));
    assert_eq!(appearance.fur_map, Some(fur));
    assert_eq!(appearance.num_curls, Some(4.5));
    assert_eq!(appearance.curl_pixel_radius, Some(2.));
    assert_eq!(
        appearance.hair_colors,
        Some([0xffff_0000, 0xff00_ff00, 0xff00_00ff])
    );
    assert_eq!(appearance.muscle, Some(0.75));
    assert_eq!(appearance.breast, Some(-0.25));
    assert_eq!(first.face_blends.len(), 1);
    assert_eq!(first.face_blends[0].key, Some(teen));
    let all = cached(other)?;
    assert_eq!(all.parts.len(), 4);
    assert_eq!(all.face_blends.len(), 2);
    assert_eq!(all.face_blends[0].key, Some(extra));
    assert_eq!(all.face_blends[0].weight, -1.25);
    assert_eq!(all.face_blends[1].key, Some(teen));
    assert!(cached(third)?.parts.is_empty());
    Ok(())
}

#[test]
fn caching_drops_temporary_refs_but_keeps_assigned_materials_across_repeated_exports() -> Result<()>
{
    use oh_formats::character_materials::Recipe;
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let _mount = save_resource_scope::mount_saved_world(
        Arc::new(Package::from_bytes(PackageWriter::new().finish()?)?),
        None,
        None,
    )?;
    let h = builder::create();
    for slot in 0..3 {
        builder::set_hair_color(h, slot, [0.; 3]);
    }
    let key = |type_id, instance| Tgi {
        type_id,
        instance,
        group: 3,
    };
    for id in [1, 2] {
        assert!(parts::add(h, managed_key_bytes(Some(key(types::CASP, id)))));
    }
    let material = |id| parts::Material {
        key: key(types::TXTC, id),
        recipe: Some(Arc::new(Recipe {
            version: 8,
            pattern_size: 0,
            part_type: 1,
            steps: Vec::new(),
            embedded: Vec::new(),
        })),
    };
    let (assigned, temporary) = with(h, |b| {
        let a = material(71);
        let t = material(73);
        let refs = (
            Arc::downgrade(a.recipe.as_ref().unwrap()),
            Arc::downgrade(t.recipe.as_ref().unwrap()),
        );
        b.parts[0].channels[0][1] = Some(a.clone());
        b.parts[0].channels[1][4] = Some(material(72));
        b.parts[0].bindings.insert(1, a);
        b.parts[1].bindings.insert(2, t);
        refs
    });
    for name in ["A", "B"] {
        let simo = publish(h, units(name), 2, false, |k| Some(k.instance as u32))?.unwrap();
        assert!(with(h, |b| b.parts.iter().all(|p| p.bindings.is_empty())));
        assert!(temporary.upgrade().is_none());
        assert_eq!(assigned.strong_count(), 1);
        let outfit = resources::with_outfit(simo, |bytes| Ok(parse_simo(bytes)?))?;
        assert_eq!(outfit.parts.len(), 1);
        let mut expected = [[None; 2]; 5];
        expected[1][0] = Some(key(types::TXTC, 71));
        expected[4][1] = Some(key(types::TXTC, 72));
        assert_eq!(outfit.parts[0].material_pairs, expected);
    }
    builder::free(h);
    assert!(assigned.upgrade().is_none());
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and local installation only"]
fn installed_catalog_and_defaults_reach_a_new_in_memory_outfit() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    anyhow::ensure!(
        std::env::var_os("OPENHOOD_USER_DIR").is_none(),
        "run without a player profile"
    );
    let _mount = save_resource_scope::mount_saved_world(
        Arc::new(Package::from_bytes(PackageWriter::new().finish()?)?),
        None,
        None,
    )?;
    let vfs = resources::player_vfs()?;
    let key = vfs
        .iter_type(types::CASP)
        .map(|r| r.tgi())
        .find(|&key| catalog_category(key).is_some_and(|id| id < 64))
        .context("no installed CASP")?;
    let request = Tgi {
        group: key.group | 0x1234,
        ..key
    };
    eprintln!(
        "Installation contains {} packages, {} keys and {} CASP",
        vfs.package_counts().values().sum::<usize>(),
        vfs.len(),
        vfs.iter_type(types::CASP).count()
    );
    let h = builder::create();
    assert!(parts::add(h, managed_key_bytes(Some(request))));
    builder::set_hair_color(h, 1, [1., 0., 0.]);
    builder::set_age_gender_species(h, 0x1420);
    let key = save(h, Some(units("synthetic smoke test")), u64::MAX, false);
    builder::free(h);
    assert_ne!(key, [0; 16]);
    let outfit = resources::with_outfit(managed_key(key), |data| Ok(parse_simo(data)?))?;
    assert_eq!(outfit.parts.len(), 1);
    assert_eq!(outfit.parts[0].key, Some(request));
    assert_eq!(outfit.parts[0].category, catalog_category(request));
    let colors = outfit.appearance.hair_colors.unwrap();
    assert_eq!(colors[1], 0xffff_0000);
    assert!(colors.iter().all(|color| color >> 24 == 255));
    let loaded = resources::sim_outfit_load(key);
    assert_eq!(resources::sim_outfit_age_gender_species(loaded), 0x1420);
    assert_eq!(resources::sim_outfit_part_count(loaded), 1);
    resources::sim_outfit_free(loaded);
    Ok(())
}
