use super::*;

fn preset() -> Option<Vec<u16>> {
    Some(
        r#"<preset><complate name="Sample">
            <value key="Layer2Enabled" value="true"/>
            <value key="Layer4Enabled" value="true"/>
            <value key="Layer2ColorR" value="1,0,0,1"/>
            <value key="ColorGEnabled" value="false"/>
            <value key="UpperLeft" value="0.125,0.25"/>
            <value key="LowerRight" value="0.5,1"/>
            <value key="Layer1UpperLeft" value="0,0"/>
            <value key="Layer1LowerRight" value="1,1"/>
            <value key="Tint Color" value="0,0,1,1"/>
            <value key="Diffuse Color" value="1,0,0,1"/>
            <value key="Highlight Color" value="0,0,1,1"/>
            <value key="Root Color" value="1,1,1,1"/>
            <value key="Tip Color" value="0,1,0,1"/>
        </complate></preset>"#
            .encode_utf16()
            .collect(),
    )
}

// SAFETY: each test transfers a fresh Automation result, never an alias buffer.
unsafe fn take_array<T: safearray::Element>(result: *mut c_void) -> Vec<T> {
    let data = unsafe { safearray::read::<T>(result) };
    unsafe { safearray::destroy(result) };
    data.flatten().expect("typed array")
}

unsafe fn take_text(result: *mut c_void) -> Vec<u16> {
    let bstr = unsafe { variant::payload(result, 8) }.cast::<u16>();
    let len = unsafe { crate::native::SysStringLen(bstr) } as usize;
    let units = unsafe { std::slice::from_raw_parts(bstr, len) }.to_vec();
    unsafe { variant::destroy(result) };
    units
}

#[test]
fn getters_return_owned_arrays_with_matching_types_and_counts() {
    assert!(colors(None, 1).is_null());
    assert!(dimensions(None, true).is_null());
    assert!(eyebrow(None).is_null());
    assert!(layers(Some(Vec::new())).is_null());
    unsafe {
        assert_eq!(take_array::<u32>(layers(preset())), [1, 3]);
        assert_eq!(take_array::<u32>(colors(preset(), 2)), [0xffff_0000]);
        assert_eq!(take_array::<u32>(eyebrow(preset())), [0xff00_00ff]);
        let primary = dimensions(preset(), true);
        assert!(safearray::read::<u32>(primary).is_none());
        assert_eq!(take_array::<f32>(primary), [0.125, 0.25, 0.5, 1.]);
        let layered = take_array::<f32>(dimensions(preset(), false));
        assert_eq!(layered.len(), 20);
        assert_eq!(&layered[..4], &[0., 0., 1., 1.]);
    }
}

#[test]
fn tattoo_writes_return_bstr_variants_without_consuming_the_arrays() -> anyhow::Result<()> {
    let points = [0.25f32, 0., 1., 0.75, 3.];
    let coords = safearray::allocate(&points)?;
    let color = safearray::allocate(&[0xff00_ff00u32])?;
    unsafe {
        assert!(inject_dimensions(preset(), color).is_null());
        assert!(inject_colors(preset(), coords, 2).is_null());
        let units = take_text(inject_dimensions(preset(), coords));
        assert_eq!(safearray::read::<f32>(coords), Some(Some(points.to_vec())));
        safearray::destroy(coords);
        let units = take_text(inject_colors(Some(units), color, 2));
        assert_eq!(take_array::<u32>(color), [0xff00_ff00]);
        let revised = TattooPreset::read(units);
        assert_eq!(&revised.dimensions(false)[..4], &points[..4]);
        assert_eq!(revised.colors(2), [0xff00_ff00]);
    }
    Ok(())
}

#[test]
fn hair_uses_four_channels_and_tattoo_rejects_a_fifth() -> anyhow::Result<()> {
    let words = [0xff00_ff00u32, 0xff00_00ff, 0xffff_ffff, 0xffff_0000, 22];
    let input = safearray::allocate(&words)?;
    let short = safearray::allocate(&words[..3])?;
    let empty = safearray::allocate_allow_empty::<u32>(&[])?;
    let few = safearray::allocate(&[0.5_f32; 3])?;
    unsafe {
        assert!(inject_dimensions(preset(), few).is_null());
        assert!(inject_colors(preset(), input, 2).is_null());
        assert!(inject_colors(preset(), empty, 2).is_null());
        assert!(replace_hair(preset(), short).is_null());
        assert!(replace_hair(None, input).is_null());
        assert!(replace_hair(preset(), null_mut()).is_null());
        let units = take_text(replace_hair(preset(), input));
        let result = crate::hair_color::raw_extract(Some(units));
        assert_eq!(take_array::<u32>(result), words[..4]);
        assert_eq!(take_array::<u32>(input), words);
        safearray::destroy(short);
        safearray::destroy(empty);
        safearray::destroy(few);
    }
    Ok(())
}

#[test]
fn hair_injection_needs_a_live_builder_and_borrows_four_unsigned_channels() -> anyhow::Result<()> {
    let handle = crate::sim_builder::create();
    let words = [0xffff_0000u32, 0xff00_00ff, 0xffff_ffff, 0xff00_ff00, 11];
    let full = safearray::allocate(&words)?;
    let short = safearray::allocate(&words[..3])?;
    let wrong = safearray::allocate(&[0f32; 4])?;
    let part = [0u8; 72];
    // With matching colors the builder returns the exact XML and skips compilation.
    unsafe {
        assert!(inject_hair(handle, part, preset(), wrong).is_null());
        assert!(inject_hair(handle, part, preset(), short).is_null());
        assert!(inject_hair(handle, part, None, full).is_null());
        let result = inject_hair(handle, part, preset(), full);
        assert_eq!(take_text(result), preset().unwrap());
        assert!(inject_hair(0, part, preset(), full).is_null());
        crate::sim_builder::free(handle);
        assert_eq!(take_array::<u32>(full), words);
        safearray::destroy(short);
        safearray::destroy(wrong);
    }
    Ok(())
}

#[test]
fn an_invalid_builder_preserves_all_bone_outputs_and_has_no_name() {
    let mut position = [1f32; 3];
    let mut orientation = [2f32; 4];
    let mut scale = [3f32; 3];
    let name = unsafe {
        bone_delta(
            0,
            0,
            position.as_mut_ptr().cast(),
            orientation.as_mut_ptr().cast(),
            scale.as_mut_ptr().cast(),
        )
    };
    assert!(name.is_null());
    assert_eq!(position, [1.; 3]);
    assert_eq!(orientation, [2.; 4]);
    assert_eq!(scale, [3.; 3]);
}
