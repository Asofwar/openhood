use oh_assets::character::CharacterSpec;

const SPEC: &[u8] = br#"{"version":1,"parts":[{"key":"034AEEcb:00000000:0000000000000001","material_variant":2},{"key":"034AEEcb:00000000:F000000000000002"}],"morphs":{"body_fit":0.25,"face_width":-0.125}}"#;

#[test]
fn own_preset_round_trips_explicit_parts_and_morphs() -> anyhow::Result<()> {
    let spec = CharacterSpec::from_json(SPEC)?;
    assert_eq!(spec.parts[0].key.instance, 1);
    assert_eq!(spec.parts[0].material_variant, Some(2));
    assert_eq!(spec.parts[1].key.instance, 0xF000_0000_0000_0002);
    assert_eq!(spec.parts[1].material_variant, None);
    assert_eq!(spec.morphs["face_width"], -0.125);
    let saved = spec.to_json()?;
    assert_eq!(CharacterSpec::from_json(&saved)?, spec);
    Ok(())
}

#[test]
fn rejects_unsupported_versions_invalid_weights_and_duplicate_parts() {
    let text = std::str::from_utf8(SPEC).unwrap();
    for invalid in [
        text.replace("\"version\":1", "\"version\":0"),
        text.replace("0.25", "1.25"),
        text.replace("0.25", "null"),
        text.replace("F000000000000002", "0000000000000001"),
        text.replace("034AEEcb", "00B2D882"),
    ] {
        assert!(CharacterSpec::from_json(invalid.as_bytes()).is_err());
    }
}
