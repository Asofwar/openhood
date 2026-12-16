use super::*;
use crate::resources::managed_key_bytes;
use crate::sim_builder::{create, free, parts};

const PART: Tgi = Tgi {
    type_id: types::CASP,
    group: 0x4500_0007,
    instance: 123,
};
const PRESET: &str = r#"<preset>
    <complate reskey="key:11:0:1">
        <value key="partType" value="Top"/>
        <value key="Accent" value="0.5, 1, 0, 1"/>
        <value key="Contrast" value="false"/>
        <pattern variable="Lining" name="seam" reskey="key:11:0:2">
            <value key="Hue" value="0.1,0.2,0.3,1"/>
        </pattern>
    </complate>
</preset>"#;

fn load(key: Tgi) -> Option<CompNode> {
    let xml = match key.instance {
        1 => {
            r#"<complate name="Coat">
            <variables>
                <param name="daeFileName" type="string" default="piece"/>
                <param name="Lining" type="pattern" default=""/>
                <param name="Contrast" type="bool" default="true"/>
                <param name="partType" type="string" default="Hair"/>
            </variables>
            <texturePart part="($partType)">
                <destination textureName="Diffuse">
                    <step type="ColorFill" color="($Accent)"/>
                    <step type="DrawFabric" pattern="($daeFileName)Lining"/>
                    <step type="DrawImage" enabled="($Contrast)"/>
                </destination>
                <destination textureName="Specular">
                    <step type="SetTarget" renderTarget="RenderTarget_B"/>
                </destination>
            </texturePart>
        </complate>"#
        }
        2 => {
            r#"<complate name="Seam" type="fabric" patternSize="large">
            <texturePart><destination><step type="ColorFill" color="($Hue)"/></destination></texturePart>
        </complate>"#
        }
        _ => return None,
    };
    parse_comp(xml.as_bytes()).ok()
}

fn preset(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
#[allow(unsafe_code)]
fn automation_recipes_borrow_only_byte_arrays() -> anyhow::Result<()> {
    use crate::native::{cas, safearray};
    let h = create();
    let key = managed_key_bytes(Some(PART));
    assert!(parts::add(h, key));
    with(h, |b| b.dirty = 0);
    let bytes = 1u64.to_le_bytes();
    let wrong_kind = safearray::allocate(&[1u64])?;
    let valid = safearray::allocate(&bytes)?;
    // SAFETY: the test retains each descriptor through its use and releases
    // both before inspecting the recipe retained by the builder.
    unsafe {
        cas::set_compositor(h, key, 2, true, 3, wrong_kind);
        safearray::destroy(wrong_kind);
        assert!(!with(h, |b| b.parts[0].bindings.contains_key(&3)));
        cas::set_compositor(h, key, 2, true, 4, valid);
        assert_eq!(safearray::read::<u8>(valid), Some(Some(bytes.to_vec())));
        safearray::destroy(valid);
    }
    with(h, |b| {
        assert!(b.parts[0].bindings[&4].recipe.is_some());
        assert_eq!(b.dirty_atlases, [0, 2]);
    });
    free(h);
    Ok(())
}

#[test]
fn byte_stream_reuses_fabric_and_binds_by_argument_mask() {
    let h = create();
    let key = managed_key_bytes(Some(PART));
    let data = [1, 0, 0, 0, 0, 0, 0, 0];
    assert!(parts::add(h, key));
    let fabric = pattern_key(h, key, 17);
    with(h, |b| b.dirty = 0);
    set_compositor(h, key, 0x20, false, 18, &data);
    set_compositor(h, key, 3, true, 18, &data[..7]);
    set_compositor(h, [0; 16], 2, true, 18, &data);
    with(h, |b| {
        assert_eq!(b.dirty, 0);
        assert_eq!(b.parts[0].bindings.len(), 1);
    });
    set_compositor(h, key, 0, false, 17, &data);
    assert_eq!(pattern_key(h, key, 17), fabric);
    set_compositor(h, key, 0b1100, true, 18, &data);
    with(h, |b| {
        assert_eq!(b.dirty, 0x300);
        assert_eq!(b.dirty_atlases, [0, 0b1100]);
        let part = &b.parts[0];
        assert!(part.bindings[&17].recipe.is_some());
        assert!(part.channels[0].iter().all(Option::is_none));
        let material = part.channels[1][2].as_ref().unwrap();
        assert_eq!(material.key, part.bindings[&18].key);
        assert_eq!(material.key.type_id, types::TXTC);
        assert_eq!(material.recipe.as_ref().unwrap().part_type, 0);
        assert!(part.channels[1][3].is_none());
    });
    free(h);
}

#[test]
fn direct_pattern_lookup_reserves_the_key_used_by_later_compilation() {
    let h = create();
    let key = managed_key_bytes(Some(PART));
    let id = hash("pieceLining");
    let get = || pattern_key(h, key, id);
    assert_eq!(get(), [0; 16]);
    assert!(parts::add(h, key));
    assert!(parts::add(h, key));
    let other = managed_key_bytes(Some(Tgi {
        group: 0x4500_0009,
        ..PART
    }));
    assert_eq!(pattern_key(h, other, id), [0; 16]);
    let first = get();
    assert_eq!(resources::managed_key(first).type_id, types::TXTF);
    let seed = with(h, |b| b.material_seed);
    assert_eq!(get(), first);
    assert_eq!(with(h, |b| b.material_seed), seed);
    assert!(apply_with(h, PART, &preset(PRESET), load, |_| false));
    assert_eq!(get(), first);
    with(h, |b| {
        assert!(b.parts[0].bindings[&id].recipe.is_some());
        assert!(b.parts[1].bindings.is_empty());
    });
    parts::remove(h, key);
    assert_ne!(get(), first);
    free(h);
    assert_eq!(get(), [0; 16]);
}

#[test]
fn a_complete_recipe_is_bound_to_the_first_matching_key_and_reuses_its_names() {
    let h = create();
    let key = managed_key_bytes(Some(PART));
    assert!(parts::add(h, key));
    assert!(parts::add(h, key));
    parts::set_preset(h, key, Some(preset("prior")));
    with(h, |b| {
        b.dirty = 0;
        b.material_seed = 84;
    });
    assert!(apply_with(h, PART, &preset(PRESET), load, |_| false));
    let selected = with(h, |b| {
        assert_eq!(b.dirty, 0x300);
        assert_eq!(b.dirty_atlases, [8, 8]);
        assert_eq!(b.parts[0].preset, preset("prior"));
        assert!(b.parts[1].bindings.is_empty());
        let part = &b.parts[0];
        let material = &part.bindings[&hash("pieceLining")];
        assert_eq!(material.key.type_id, types::TXTF);
        let fabric = material.recipe.as_ref().unwrap();
        assert_eq!((fabric.part_type, fabric.pattern_size), (0, 1));
        let diffuse = part.channels[0][3].as_ref().unwrap();
        let recipe = diffuse.recipe.as_ref().unwrap();
        assert_eq!(recipe.steps.len(), 2);
        assert_eq!(recipe.steps[0].id, Some(0x9cd1_269d));
        let color = recipe.steps[0]
            .parameters
            .iter()
            .find(|v| v.property == hash("color"))
            .unwrap();
        assert_eq!(color.value, [0, 255, 128, 255]);
        assert_eq!(recipe.steps[1].references[0].key, Some(material.key));
        assert_eq!(diffuse.key.type_id, types::TXTC);
        assert_ne!(part.materials()[3][0], part.materials()[3][1]);
        Some((part.materials(), b.material_seed))
    })
    .unwrap();
    assert!(apply_with(h, PART, &preset(PRESET), load, |_| false));
    with(h, |b| {
        assert_eq!((b.parts[0].materials(), b.material_seed), selected);
        let refs = b.parts[0].release_preset_refs();
        assert_eq!(refs.len(), 3);
        assert_eq!(b.parts[0].materials(), selected.0);
    });
    assert!(apply_with(h, PART, &preset(PRESET), load, |_| false));
    with(h, |b| assert_ne!(b.parts[0].materials(), selected.0));
    free(h);
}

#[test]
fn rejected_inputs_and_missing_templates_do_not_publish_partial_channels() {
    let h = create();
    let mut record = [0xff; 72];
    record[..16].copy_from_slice(&managed_key_bytes(Some(PART)));
    assert!(!apply(h, record, None));
    assert!(!apply_with(h, PART, &[], load, |_| false));
    assert!(!apply_with(h, PART, &preset("<preset>"), load, |_| false));
    assert!(parts::add(h, managed_key_bytes(Some(PART))));
    for invalid in [
        PRESET.replace("key:11:0:2", "key:11:0:8"),
        PRESET.replace("key:11:0:1", "bad"),
        PRESET.replace("Lining", "Undefined"),
    ] {
        assert!(!apply_with(h, PART, &preset(&invalid), load, |_| false));
        with(h, |b| {
            assert_eq!(b.dirty_atlases, [0; 2]);
            assert!(b.parts[0].channels.iter().flatten().all(Option::is_none));
        });
    }
    free(h);
    assert!(!apply_with(
        h,
        PART,
        &preset(PRESET),
        |_| panic!(),
        |_| panic!()
    ));
}

#[test]
fn a_compiled_preset_succeeds_even_if_there_is_no_target_part() {
    let h = create();
    assert!(apply_with(h, PART, &preset(PRESET), load, |_| panic!()));
    with(h, |b| {
        assert_eq!(b.dirty, 0);
        assert!(b.parts.is_empty());
    });
    free(h);
}

#[test]
fn a_missing_instance_falls_back_to_the_name_and_empty_destinations_still_succeed() {
    let h = create();
    let source = preset(r#"<preset><complate name="plain" reskey="key:11:2:0"/></preset>"#);
    assert!(apply_with(
        h,
        PART,
        &source,
        |key| {
            assert_eq!(
                key,
                Tgi {
                    type_id: types::XML,
                    group: 0,
                    instance: crate::clip_ids::name_hash(b"plain")
                }
            );
            parse_comp(br#"<complate name="Empty"/>"#).ok()
        },
        |_| panic!()
    ));
    free(h);
}

#[test]
fn texture_keys_retry_collisions_with_two_ordered_draws_per_attempt() {
    let mut seed = 93;
    let key = allocate(&mut seed, types::TXTF, |k| {
        k.instance == 0x0017_e50a_228f_88ee
    });
    assert_eq!((key.type_id, key.group), (types::TXTF, 0));
    assert_eq!(key.instance, 0x8c02_54b1_ba82_4ec1);
    assert_eq!(seed, 0x4ec1_4559);

    let mut seed = 93;
    let last = allocate(&mut seed, types::TXTC, |_| true);
    assert_eq!(last.instance, 0xf51c_21c8_202a_04ce);
    assert_eq!(seed, 0x04ce_f10d);
}

#[test]
fn a_disabled_operation_must_still_have_a_valid_type_before_binding() {
    let source = preset(r#"<complate reskey="key:11:0:1"/>"#);
    let invalid = br#"<complate name="Coat">
        <variables><param name="Weave" type="pattern"/></variables>
        <texturePart part="Hair">
            <destination>
                <step type="Missing" enabled="false"/>
            </destination>
        </texturePart>
    </complate>"#;
    assert!(Template::read(&source, &|_| parse_comp(invalid).ok()).is_none());
    let invalid_key = preset(r#"<complate reskey="key:0:0:1"/>"#);
    assert!(Template::read(&invalid_key, &load).is_none());
}

#[test]
fn a_failed_child_keeps_the_reserved_name_and_leaves_the_part_untouched() {
    let h = create();
    assert!(parts::add(h, managed_key_bytes(Some(PART))));
    with(h, |b| {
        b.material_seed = 93;
        b.dirty = 0;
    });
    let invalid = preset(&PRESET.replace("Lining", "Undeclared"));
    assert!(!apply_with(h, PART, &invalid, load, |_| false));
    let reserved = with(h, |b| {
        assert_eq!(b.dirty, 0);
        assert_eq!(b.material_seed, 0x88ee_2ea3);
        let bindings = &b.parts[0].bindings;
        assert_eq!(bindings.len(), 1);
        let fabric = &bindings[&hash("pieceLining")];
        assert!(fabric.recipe.is_none());
        Some(fabric.key)
    })
    .unwrap();
    assert!(apply_with(h, PART, &preset(PRESET), load, |_| false));
    with(h, |b| {
        let fabric = &b.parts[0].bindings[&hash("pieceLining")];
        assert_eq!(fabric.key, reserved);
        assert!(fabric.recipe.is_some());
    });
    free(h);
}
