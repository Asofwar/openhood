//! CAS design preset queries. See docs/scriptcore/CASUtils.md.

const CHANNELS: [&str; 4] = [
    "Diffuse Color",
    "Highlight Color",
    "Root Color",
    "Tip Color",
];

const BROW: &str = "Tint Color";

pub(crate) fn brow(units: &[u16]) -> u32 {
    String::from_utf16(units)
        .ok()
        .and_then(|xml| oh_formats::objd::material_value_words(&xml, [BROW])[0])
        .unwrap_or_default()
}

#[cfg(native_stubs)]
pub(crate) fn extract_eyebrow(preset: Option<Vec<u16>>) -> *mut std::ffi::c_void {
    let Some(preset) = preset else {
        return std::ptr::null_mut();
    };
    crate::slots::allocate_words(&[brow(&preset)]).unwrap_or_else(|_| {
        crate::saved_native_reader::record_unimplemented("CASUtils_ExtractEyebrowColorImpl");
        std::ptr::null_mut()
    })
}

#[cfg(native_stubs)]
pub(crate) fn replace(preset: Option<Vec<u16>>, colors: Option<[u32; 4]>) -> *mut std::ffi::c_void {
    let (Some(preset), Some(colors)) = (preset, colors) else {
        return std::ptr::null_mut();
    };
    oh_formats::objd::replace_preset_colors(&preset, CHANNELS, colors)
        .and_then(|result| crate::resources::task_string(result.as_ref(), 0u16).ok())
        .map_or(std::ptr::null_mut(), |p| p.cast())
}

#[cfg(native_stubs)]
pub(crate) fn inject_eyebrow(
    handle: u32,
    part: [u8; 72],
    preset: Option<Vec<u16>>,
    color: u32,
) -> *mut std::ffi::c_void {
    let Some(preset) = preset.filter(|_| crate::sim_builder::is_live(handle)) else {
        return std::ptr::null_mut();
    };
    let Some(result) = oh_formats::objd::replace_required_color(&preset, BROW, color) else {
        return std::ptr::null_mut();
    };
    if let std::borrow::Cow::Owned(changed) = &result {
        if !crate::sim_builder::apply_preset::apply_design(handle, part, changed) {
            return std::ptr::null_mut();
        }
    }
    crate::resources::task_string(result.as_ref(), 0u16).map_or(std::ptr::null_mut(), |p| p.cast())
}

fn words(units: &[u16]) -> [u32; 4] {
    let Ok(xml) = String::from_utf16(units) else {
        return [0; 4];
    };
    // The host copies four words even when a lookup did not write its output.
    // Keep such slots deterministic without exposing uninitialized memory.
    oh_formats::objd::material_value_words(&xml, CHANNELS).map(Option::unwrap_or_default)
}

#[cfg(native_stubs)]
pub(crate) fn extract(preset: Option<Vec<u16>>) -> *mut std::ffi::c_void {
    extract_with(preset, crate::slots::allocate_words)
}

/// The original export returns four unsigned words owned by Automation.
#[cfg(native_stubs)]
pub(crate) fn raw_extract(preset: Option<Vec<u16>>) -> *mut std::ffi::c_void {
    extract_with(preset, crate::native::safearray::allocate)
}

#[cfg(native_stubs)]
fn extract_with(
    preset: Option<Vec<u16>>,
    allocate: impl FnOnce(&[u32]) -> anyhow::Result<*mut std::ffi::c_void>,
) -> *mut std::ffi::c_void {
    let Some(preset) = preset else {
        return std::ptr::null_mut();
    };
    allocate(&words(&preset)).unwrap_or_else(|_| {
        crate::saved_native_reader::record_unimplemented("CASUtils_ExtractHairColorImpl");
        std::ptr::null_mut()
    })
}

fn update<'a>(
    original: &'a [u16],
    colors: [u32; 4],
    apply: impl FnOnce(&[u16]) -> bool,
) -> Option<std::borrow::Cow<'a, [u16]>> {
    let preset = oh_formats::objd::replace_material_colors(original, CHANNELS, colors)?;
    if let std::borrow::Cow::Owned(changed) = &preset {
        if !apply(changed) {
            return None;
        }
    }
    Some(preset)
}

#[cfg(native_stubs)]
pub(crate) fn inject(
    handle: u32,
    part: [u8; 72],
    preset: Option<Vec<u16>>,
    colors: Option<[u32; 4]>,
) -> *mut std::ffi::c_void {
    let (Some(preset), Some(colors)) = (preset, colors) else {
        return std::ptr::null_mut();
    };
    // The builder must exist even if every channel already matches.
    if !crate::sim_builder::is_live(handle) {
        return std::ptr::null_mut();
    }
    let Some(result) = update(&preset, colors, |xml| {
        crate::sim_builder::apply_preset::apply_design(handle, part, xml)
    }) else {
        return std::ptr::null_mut();
    };
    crate::resources::task_string(result.as_ref(), 0u16).map_or(std::ptr::null_mut(), |p| p.cast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brow_requires_tint_and_keeps_matching_text() {
        use oh_formats::objd::replace_required_color;
        let preset: Vec<_> = r#"<preset><complate name="Test"><value key="Tint Color" value="1,0,0,1"/></complate></preset>"#.encode_utf16().collect();
        assert_eq!(brow(&preset), 0xffff_0000);
        assert!(matches!(
            replace_required_color(&preset, BROW, 0xffff_0000),
            Some(std::borrow::Cow::Borrowed(_))
        ));
        let painted = replace_required_color(&preset, BROW, 0x8000_00ff).unwrap();
        assert_eq!(brow(&painted), 0x8000_00ff);
        assert!(replace_required_color(&preset, "tint color", 1).is_none());
    }

    #[test]
    fn detached_hair_keeps_changes_before_a_missing_channel() {
        let preset: Vec<_> = r#"<preset><complate name="Test"><value key="Diffuse Color" value="0,0,0,1"/><value key="Tip Color" value="0,0,1,1"/></complate></preset>"#.encode_utf16().collect();
        let changes = [0xff00_ff00; 4];
        let result = oh_formats::objd::replace_preset_colors(&preset, CHANNELS, changes).unwrap();
        assert_eq!(words(&result), [0xff00_ff00, 0, 0, 0xff00_00ff]);
        assert!(update(&preset, changes, |_| true).is_none());
    }

    #[test]
    fn changed_hair_compiles_once_and_an_unchanged_design_keeps_its_exact_input() {
        let preset: Vec<u16> = r#"<preset><complate name="Tint">
            <value key="Diffuse Color" value="0,0,0,1"/>
            <value key="Highlight Color" value="1,1,1,1"/>
            <value key="Root Color" value="0,1,0,1"/>
            <value key="Tip Color" value="1,0,0,1"/>
        </complate></preset>"#
            .encode_utf16()
            .collect();
        let expected = [0x80123456, 0xffff_ffff, 0x01424140, 0xf000_0000];
        let mut compiled = false;
        let replacement = update(&preset, expected, |data| {
            compiled = true;
            assert_eq!(words(data), expected);
            true
        })
        .unwrap();
        assert!(compiled);
        assert_eq!(words(&replacement), expected);
        assert!(update(&preset, expected, |_| false).is_none());
        let kept = update(&preset, words(&preset), |_| {
            panic!("unchanged material compiled")
        })
        .unwrap();
        assert_eq!(kept.as_ref(), preset);
        assert!(std::ptr::eq(kept.as_ptr(), preset.as_ptr()));
    }

    #[cfg(native_stubs)]
    #[test]
    fn injection_requires_a_live_builder_a_non_null_design_and_four_channels() {
        let handle = crate::sim_builder::create();
        let colors = Some([0; 4]);
        assert!(inject(handle, [0; 72], None, colors).is_null());
        assert!(inject(handle, [0; 72], Some(Vec::new()), None).is_null());
        crate::sim_builder::free(handle);
        assert!(inject(handle, [0; 72], Some(Vec::new()), colors).is_null());
    }

    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires the installed Pets expansion and a player resource index"]
    fn installed_animal_hair_compiles_with_four_replaced_channels() -> anyhow::Result<()> {
        use crate::{resources, sim_builder};
        let vfs = resources::player_vfs()?;
        let mut checked = 0;
        for entry in vfs.iter_type(oh_formats::types::CASP) {
            let Ok(data) = vfs.read(&entry) else { continue };
            let Ok(part) = oh_formats::casp::parse(&data) else {
                continue;
            };
            for preset in part.presets {
                let source = oh_formats::objd::material_xml(preset.xml_utf16le);
                let text = String::from_utf16_lossy(&source);
                if !text.contains("name=\"AnimalHair\"")
                    || oh_formats::objd::material_value_words(&text, CHANNELS).contains(&None)
                {
                    continue;
                }
                let colors = words(&source).map(|c| c ^ 0x0012_3456);
                let mut record = [0; 72];
                let key = resources::managed_key_bytes(Some(entry.tgi()));
                record[..16].copy_from_slice(&key);
                let handle = sim_builder::create();
                assert!(sim_builder::parts::add(handle, key));
                let result = update(&source, colors, |xml| {
                    sim_builder::apply_preset::apply_design(handle, record, xml)
                });
                sim_builder::free(handle);
                let result =
                    result.unwrap_or_else(|| panic!("recompile hair part {}", entry.tgi()));
                assert_ne!(source, result.as_ref());
                assert_eq!(words(&result), colors);
                checked += 1;
            }
        }
        eprintln!("CASP: compiled {checked} animal hair designs with new colors");
        assert!(checked > 0);
        Ok(())
    }

    fn extract_words(xml: &str) -> [u32; 4] {
        words(&xml.encode_utf16().collect::<Vec<_>>())
    }

    #[test]
    fn returns_all_four_channels_in_script_order_after_the_trace_limit() {
        let xml = format!(
            r#"<preset><complate name="Test">
            <value key="Tip Color" value="1,0,0,0.5"/>
            <pattern name="Nested"><value key="Diffuse Color" value="1,0,1,1"/></pattern>
            <!--{}-->
            <value key="Root Color" value="0,0,1,1"/>
            <value key="Diffuse Color" value="0,0.5,0.25,1"/>
            <value key="Highlight Color" value="1,1,0,0"/>
            </complate></preset>"#,
            "x".repeat(5000)
        );
        assert_eq!(
            extract_words(&xml),
            [0xff00_8040, 0x00ff_ff00, 0xff00_00ff, 0x80ff_0000]
        );
    }

    #[test]
    fn duplicate_names_select_the_first_value_in_unsigned_id_order() {
        let xml = r#"<preset><complate name="Test">
            <value key="Diffuse Color" value="1,0,0,1"/>
            <value key="Diffuse Color" value="0,0,1,1"/>
            <value key="Diffuse Color" value="0,1,0,1"/>
            </complate></preset>"#;
        assert_eq!(extract_words(xml), [0xff00_00ff, 0, 0, 0]);
    }

    #[cfg(native_stubs)]
    #[allow(unsafe_code)]
    #[test]
    fn the_array_marshaler_receives_a_count_and_four_words_or_null() {
        use crate::native::safearray;
        extern "system" {
            fn CoTaskMemFree(block: *mut std::ffi::c_void);
        }
        assert!(extract(None).is_null());
        assert!(raw_extract(None).is_null());
        let preset = r#"<preset><complate name="Test">
            <value key="Root Color" value="1,1,1,1"/>
            </complate></preset>"#;
        let block = extract(Some(preset.encode_utf16().collect()));
        let array = raw_extract(Some(preset.encode_utf16().collect()));
        assert!(!array.is_null());
        // SAFETY: the original export hands ownership of this array to the test.
        let native_words = unsafe { safearray::read::<u32>(array) };
        unsafe { safearray::destroy(array) };
        assert!(!block.is_null());
        // The fresh result is allocated by allocate_words and owned by this test.
        let words = unsafe { block.cast::<[u32; 5]>().read() };
        unsafe { CoTaskMemFree(block) };
        assert_eq!(words, [4, 0, 0, 0xffff_ffff, 0]);
        assert_eq!(native_words, Some(Some(words[1..].to_vec())));
    }

    #[test]
    fn keeps_defined_words_when_other_channels_are_unwritten() {
        let xml = r#"<preset><complate name="Test">
            <value key="Diffuse Color" value="0.125"/>
            <value key="Highlight Color" value="true"/>
            <value key="root color" value="1,0,0,1"/>
            <value key="Tip Color" value="key:1:2:123456789ABCDEF0"/>
            </complate></preset>"#;
        assert_eq!(extract_words(xml), [0.125f32.to_bits(), 0, 0, 0x9abc_def0]);
        assert_eq!(extract_words(""), [0; 4]);
        assert_eq!(extract_words("<preset>"), [0; 4]);
        assert_eq!(words(&[0xd800]), [0; 4]);
    }
}
