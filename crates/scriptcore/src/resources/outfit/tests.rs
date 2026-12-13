use super::*;
use crate::{outfit_cache::tests::parsed, resources};
use oh_formats::{sim_presets::BinaryPreset, types};

extern "system" {
    fn CoTaskMemFree(block: *mut c_void);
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
