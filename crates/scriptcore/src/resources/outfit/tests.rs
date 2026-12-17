use super::*;
use crate::{outfit_cache::tests::parsed, resources};
use oh_formats::{sim_presets::BinaryPreset, types};

extern "system" {
    fn CoTaskMemFree(block: *mut c_void);
}

#[test]
fn dump_visits_both_channels_in_atlas_order_and_ignores_stale_handles() {
    let key = |instance| Tgi {
        type_id: types::TXTC,
        group: 0,
        instance,
    };
    let parts = [1, 2].map(|instance| Tgi {
        type_id: types::CASP,
        ..key(instance)
    });
    let mut data = parsed(0x2410, &parts);
    data.parts[0].material_pairs = vec![[None, None]; 6];
    data.parts[0].material_pairs[1] = [Some(key(5)), Some(key(6))];
    data.parts[0].material_pairs[4] = [None, Some(key(5))];
    data.parts[0].material_pairs[5] = [Some(key(99)), None];
    data.parts[1].material_pairs = vec![[Some(key(2)), None]];
    let h = resources::register_sim_outfit(data, None);
    let mut seen = Vec::new();
    visit_materials(h, |slot, atlas, channel, k| {
        seen.push((slot, atlas, channel, k.instance))
    });
    assert_eq!(
        seen,
        [(0, 1, 0, 5), (0, 1, 1, 6), (0, 4, 1, 5), (1, 0, 0, 2)]
    );
    resources::sim_outfit_free(h);
    visit_materials(h, |_, _, _, _| panic!("stale handle"));
}

#[test]
fn sim_outfit_morph_writes_preserve_bits_and_other_channels_until_release() {
    let mut data = parsed(0x2410, &[]);
    data.appearance.body_weights = Some([0.25, 0.5, 0.75]);
    data.appearance.morph_d = Some(-0.5);
    let h = resources::register_sim_outfit(data, None);
    let mut expected = [0.25_f32, 0.5, 0.75, -0.5].map(f32::to_bits);
    let get = |handle| std::array::from_fn::<_, 4, _>(|i| morph(handle, i).to_bits());
    assert_eq!(get(h), expected);
    for (i, value) in [-1.5, 1.25, -0.0, f32::from_bits(0x7fc0_5555)]
        .into_iter()
        .enumerate()
    {
        set_morph(h, i, value);
        expected[i] = value.to_bits();
        assert_eq!(get(h), expected);
    }
    set_morph(h ^ 0xff00_0000, 0, 123.);
    set_morph(h, 4, 123.);
    assert_eq!(get(h), expected);
    resources::sim_outfit_free(h);
    set_morph(h, 1, 0.5);
    assert_eq!(get(h), [0; 4]);
}

#[test]
fn sim_outfit_can_write_the_fourth_weight_when_absent_from_the_stream() {
    let mut data = parsed(0x2410, &[]);
    data.appearance.body_weights = Some([0.125, 0., 1.]);
    data.appearance.morph_d = None;
    let h = resources::register_sim_outfit(data, None);
    assert_eq!(morph(h, 3), 0.);
    set_morph(h, 3, 0.625);
    assert_eq!(morph(h, 0), 0.125);
    assert_eq!(morph(h, 3), 0.625);
    resources::sim_outfit_free(h);
}

#[test]
fn sim_outfit_keeps_empty_blend_slots_without_exposing_their_weights() {
    use oh_formats::sim_presets::FaceBlend;

    let key = Tgi {
        type_id: 1,
        group: 3,
        instance: 7,
    };
    let mut data = parsed(0x2410, &[]);
    data.face_blends = [
        None,
        Some(Tgi { type_id: 0, ..key }),
        Some(Tgi {
            instance: crate::compound_blend::EXCLUDED_INSTANCE,
            ..key
        }),
        Some(key),
    ]
    .map(|key| FaceBlend { key, weight: -0.5 })
    .into();
    let h = resources::register_sim_outfit(data, None);
    assert_eq!(blend_count(h), 4);
    for i in 0..3 {
        assert_eq!(blend(h, i), [0; 24]);
    }
    assert_eq!(&blend(h, 3)[..16], &managed_key_bytes(Some(key)));
    assert_eq!(&blend(h, 3)[16..20], &(-0.5_f32).to_le_bytes());
    resources::sim_outfit_free(h);
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, reads the installation without a profile"]
fn sim_outfit_uses_the_installed_palette_only_for_legacy_colors() {
    let mut data = parsed(0x1120, &[]);
    data.version = 7;
    data.appearance.hair_colors = None;
    let handle = resources::register_sim_outfit(data, None);
    let colors = [0, 1, 2].map(|i| color(handle, i));
    resources::sim_outfit_free(handle);
    assert!(colors.iter().flatten().all(|v| (0.0..=1.0).contains(v)));
    assert!(colors[0] != colors[1] && colors[1] != colors[2]);
    assert_eq!(color(handle, 0), [0.; 3]);
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH without a profile"]
fn sim_outfit_installed_versions_use_the_same_resource_queries() -> anyhow::Result<()> {
    use std::collections::BTreeMap;
    let _world = crate::saved_native_reader::TEST_WORLD
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    anyhow::ensure!(
        std::env::var_os("OPENHOOD_USER_DIR").is_none(),
        "requires a clean installation"
    );
    let vfs = resources::player_vfs()?;
    let mut versions = BTreeMap::new();
    let mut tested = 0;
    for resource in vfs.iter_type(types::SIMO) {
        let data = oh_formats::sim_presets::parse_simo(&vfs.read(&resource)?)?;
        *versions.entry(data.version).or_insert(0) += 1;
        let h = resources::sim_outfit_load(managed_key_bytes(Some(resource.tgi())));
        anyhow::ensure!(h != 0, "SIMO lookup failed");
        assert_eq!(
            resources::sim_outfit_part_count(h) as usize,
            data.parts.len()
        );
        assert_eq!(blend_count(h) as usize, data.face_blends.len());
        assert_eq!(uniform(h), data.uniform_components);
        for index in 0..3 {
            let rgb = color(h, index);
            assert!(rgb.iter().all(|v| (0.0..=1.0).contains(v)));
        }
        resources::sim_outfit_free(h);
        tested += 1;
    }
    assert!(tested > 0);
    eprintln!("Installed SIMO handles checked: {tested}, versions: {versions:?}");
    Ok(())
}

#[test]
fn sim_outfit_returns_an_owned_wide_string_for_a_compiled_slot() {
    let part = Tgi {
        type_id: types::CASP,
        group: 3,
        instance: 5,
    };
    let other = Tgi { group: 0, ..part };
    let mut data = parsed(0x2410, &[part, other]);
    data.xml.remove(0);
    data.xml[0].xml_utf16le = "Ω".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut block = 4u32.to_le_bytes().to_vec();
    block.extend(b"\x00\x84Coat\x80");
    block.extend(1u32.to_le_bytes());
    block.extend(b"\x84Tint\x07\x01");
    block.extend(0u32.to_le_bytes());
    data.preset_keys = vec![Some(part)];
    data.binary_presets.push(BinaryPreset {
        part_index: 0,
        marker: 1,
        data: block,
        key_records: Vec::new(),
    });
    let h = resources::register_sim_outfit(data, None);
    assert_eq!(preset_units(h, other), Some(vec!['Ω' as u16]));
    let key = managed_key_bytes(Some(part));
    let string = part_preset(h, key);
    assert!(!string.is_null());
    resources::sim_outfit_free(h);
    assert!(part_preset(h, key).is_null());
    // SAFETY: this is the owned null-terminated UTF-16 string returned
    // to Mono. The test acts as the marshaler and releases it exactly once.
    let mut units = Vec::new();
    unsafe {
        let ptr = string.cast::<u16>();
        while *ptr.add(units.len()) != 0 {
            units.push(*ptr.add(units.len()));
        }
        CoTaskMemFree(string);
    }
    let xml = String::from_utf16(&units).unwrap();
    assert!(xml.contains(r#"<complate name="Coat" "#));
    assert!(xml.contains(r#"<value key="Tint" value="true"/>"#));
}
