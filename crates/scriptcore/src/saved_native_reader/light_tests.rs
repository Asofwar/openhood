use super::*;
use oh_world::native_objects::appearance::Appearance;

fn mount() -> Result<SavedNativeReader> {
    let world = NativeObjects::from_saved([])?;
    let mounted = SavedNativeReader::mount(
        world,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        #[cfg(native_stubs)]
        None,
    )?;
    assert!(begin_initialization(mounted.handle()));
    Ok(mounted)
}

/// A published catalog object; `lighting` is what its creation path knows.
fn create(lighting: Option<bool>) -> Result<u64> {
    let catalog = Tgi {
        type_id: oh_formats::types::OBJD,
        group: 0,
        instance: 7,
    };
    let object = stage_catalog_object(
        catalog,
        CatalogModel {
            visual: None,
            slots: None,
            footprint: None,
            has_transform: false,
            appearance: Appearance::from_catalog(true, true),
            steering: None,
            lighting,
        },
        Default::default(),
    )?;
    assert!(publish_object(object));
    Ok(object.guid)
}

fn unsupported(entry: &str) -> usize {
    let readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    readers
        .active
        .as_ref()
        .and_then(|reader| reader.unimplemented.get(entry).copied())
        .unwrap_or(0)
}

#[test]
fn a_created_lighting_component_starts_at_full_dimmer() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount()?;
    let lamp = create(Some(true))?;
    let plain = create(Some(false))?;
    assert_eq!(light_dimmer(lamp), 1.0);
    set_light_dimmer(lamp, 0.25);
    assert_eq!(light_dimmer(lamp), 0.25);
    // Without the component both natives do nothing and read zero.
    set_light_dimmer(plain, 0.5);
    assert_eq!(light_dimmer(plain), 0.0);
    #[cfg(native_stubs)]
    {
        set_light_color(lamp, 0.5, 0.25, 1.0);
        set_light_color(plain, 0.5, 0.25, 1.0);
        let readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
        let world = &readers.active.as_ref().unwrap().world;
        assert_eq!(world.light_color(lamp), Some([0.5, 0.25, 1.0]));
        assert_eq!(world.light_color(plain), None);
    }
    for entry in [
        "World_LightGetDimmerImpl",
        "World_LightSetDimmerImpl",
        "World_LightSetColorImpl",
    ] {
        assert_eq!(unsupported(entry), 0, "{entry}");
    }
    Ok(())
}

#[test]
fn a_created_object_without_a_known_component_list_stays_unsupported() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount()?;
    let unknown = create(None)?;
    set_light_dimmer(unknown, 0.5);
    assert_eq!(light_dimmer(unknown), 0.0);
    assert_eq!(unsupported("World_LightSetDimmerImpl"), 1);
    assert_eq!(unsupported("World_LightGetDimmerImpl"), 1);
    assert_eq!(
        light_refusal_line("World_LightSetDimmerImpl", unknown, " value=0.5"),
        format!(
            "LIGHT_FAIL entry=World_LightSetDimmerImpl check=created_components \
             object={unknown:016X} value=0.5"
        )
    );
    Ok(())
}
