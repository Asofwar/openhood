//! CAS design preset queries. See docs/scriptcore/CASUtils.md.

const CHANNELS: [&str; 4] = [
    "Diffuse Color",
    "Highlight Color",
    "Root Color",
    "Tip Color",
];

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
    let Some(preset) = preset else {
        return std::ptr::null_mut();
    };
    crate::slots::allocate_words(&words(&preset)).unwrap_or_else(|_| {
        crate::saved_native_reader::record_unimplemented("CASUtils_ExtractHairColorImpl");
        std::ptr::null_mut()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        extern "system" {
            fn CoTaskMemFree(block: *mut std::ffi::c_void);
        }
        assert!(extract(None).is_null());
        let preset = r#"<preset><complate name="Test">
            <value key="Root Color" value="1,1,1,1"/>
            </complate></preset>"#;
        let block = extract(Some(preset.encode_utf16().collect()));
        assert!(!block.is_null());
        // The fresh result is allocated by allocate_words and owned by this test.
        let words = unsafe { block.cast::<[u32; 5]>().read() };
        unsafe { CoTaskMemFree(block) };
        assert_eq!(words, [4, 0, 0, 0xffff_ffff, 0]);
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
