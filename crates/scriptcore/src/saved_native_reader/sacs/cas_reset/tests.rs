use super::*;
use crate::saved_native_reader::{
    self as reader, sacs::acquire::acquire_driver_with, SavedNativeReader, TEST_WORLD,
};
use oh_formats::save_native::sacs::{GraphDefinitions, State};
use oh_world::native_objects::{appearance::Appearance, NativeObjects};
use std::sync::Arc;

fn graph() -> Arc<GraphDefinitions> {
    let enter = name("Enter");
    let loops = name("Loops");
    let state = |next| State {
        flags: 1,
        successors: vec![next],
        overlay: 6,
        roots: vec![],
        nodes: Default::default(),
    };
    Arc::new(GraphDefinitions {
        flags: 0,
        clip_names: Default::default(),
        name: name("cas"),
        actors: [name("x")].into(),
        parameters: parameters(0).into(),
        states: [enter, loops].into(),
        transitions: [(enter, state(loops)), (loops, state(enter))].into(),
        priority: 10_000,
        overlay: 2,
        empty_states: [enter, loops].into(),
        play_states: Default::default(),
    })
}

#[test]
fn uses_existing_driver_and_posts_opacity_only_to_the_scene() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        13,
        vec![],
        Default::default(),
        None,
    )?;
    let object = reader::stage_catalog_object(
        Tgi {
            type_id: oh_formats::types::OBJD,
            group: 0,
            instance: 17,
        },
        reader::CatalogModel {
            visual: None,
            slots: None,
            footprint: None,
            has_transform: true,
            appearance: Appearance::from_saved(Some(0), Some((0, 0x3212_3456))),
            steering: None,
            lighting: None,
        },
        reader::CatalogAnimation {
            sacs: true,
            animation_rig: Some(None),
        },
    )?;
    let guid = object.guid;
    let owner = world.handle();
    assert!(!start(owner, guid, 0x2510));
    let first = acquire_driver_with(guid, graph_key(), -2, |_| Ok(Some(graph())));
    let second = acquire_driver_with(guid, graph_key(), -2, |_| Ok(Some(graph())));
    assert_ne!(first, second);
    assert!(!start(owner.wrapping_add(1), guid, 0x2510));
    assert!(start(owner, guid, 0x2510));
    reader::with_driver(first, |d| {
        assert_eq!(d.param(name("x:Age")), name("young_adult"));
        assert_eq!(d.param(name("x:Sex")), name("female"));
        assert_eq!(d.param(name("x:Species")), name("littledog"));
        assert_eq!(d.route_trace_key().1.get(&name("x")), Some(&guid));
    })
    .unwrap();
    assert_eq!(reader::with_driver(second, |d| d.num_params()), Some(0));
    reveal(owner, guid);
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        assert_eq!(reader.runtime_drivers.len(), 2);
        reader.world.advance_material_blends(0.);
        assert_eq!(reader.world.visual_argb(guid), Some(0x3212_3456));
        assert_eq!(reader.world.scene_argb(guid), Some(0xff12_3456));
    }
    reader::rollback_object(object);
    Ok(())
}
