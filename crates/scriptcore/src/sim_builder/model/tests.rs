use super::*;
use crate::{
    resources::managed_key_bytes,
    sim_builder::{self, parts},
};
use oh_vfs::Source;
use std::time::{Duration, Instant};

fn finish(h: u32) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while advance(h, None)? {
        assert!(Instant::now() < deadline);
    }
    assert!(!sim_builder::is_dirty(h));
    Ok(())
}

/// Create a Sim makes its actor with the handle of a finished model.
fn preview_actor_takes_the_finished_model(model: u32) -> Result<()> {
    use crate::{object_factory, saved_native_reader as reader, sim_models};
    let world = reader::SavedNativeReader::mount(
        oh_world::native_objects::NativeObjects::from_saved([])?,
        [],
        vec![],
        71,
        vec![],
        Default::default(),
        Some(crate::saved_world_routing::routing_fixture(0, false)),
    )?;
    let owner = world.handle();
    let _requests = sim_models::begin(owner, []);
    let slots = Tgi {
        type_id: oh_formats::lot::RSLT_TYPE,
        group: 0,
        instance: 0x77,
    };
    // Transform, Model, Animation and SACS, as the installed CASSim lists them.
    let objk =
        object_factory::tests::objk(&[0x54CB_7EBB, 0x2954_E734, 0xEE17_C6AD, 0x3AE9_A8E7], &[]);
    let create = |model| {
        object_factory::tests::create_entry(
            &objk,
            &object_factory::tests::preview_data(model, slots),
        )
    };
    let actor = create(model)?.context("no actor")?;
    let shown = sim_models::built_model(owner, actor).context("the actor has no model")?;
    assert!(Arc::ptr_eq(&shown, &lookup(model).context("no model")?));
    assert_eq!(reader::slot_table(actor), Some(Some(slots)));
    let initial = [-0.5_f32, 0., -0.5, 0.5, 1., 0.5];
    assert_eq!(
        reader::map_tag::object_box(actor).to_vec(),
        initial.map(f32::to_le_bytes).concat()
    );
    // A handle without a finished model makes no actor.
    assert!(create(model ^ 1).is_err());
    object_factory::destroy(actor);
    assert!(sim_models::built_model(owner, actor).is_none());
    sim_models::clear(owner);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn builder_handles_survive_surface_edits_and_expire_on_geometry_replacement() -> Result<()> {
    use crate::sim_models;
    let _world = crate::saved_native_reader::TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _serial = sim_models::SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = tempfile::tempdir()?;
    let package = root.path().join("outfit.package");
    let simo = Tgi {
        type_id: types::SIMO,
        group: 0,
        instance: 4,
    };
    std::fs::write(&package, crate::sim_models::tests::outfit_package(simo)?)?;
    let server = part_cache::mount(Vfs::with_cache(
        vec![Source::new(package, 0)],
        &root.path().join("index"),
    )?)?;
    let h = sim_builder::create();
    with(h, |b| {
        b.ensure_cache(server.clone());
        b.hair_colors = [Some(0xff112233); 3];
    });
    let key = managed_key_bytes(Some(Tgi {
        type_id: types::CASP,
        group: 23,
        instance: 5,
    }));
    assert!(parts::add(h, key));
    sim_builder::set_age_gender_species(h, 0x20);
    assert_eq!(get_handle(h), 0);
    begin(h, 0, server.clone())?;
    assert!(sim_builder::is_dirty(h));
    finish(h)?;
    assert!(sim_builder::is_rig_dirty(h));
    let model = get_handle(h);
    assert_ne!(model, 0);
    assert_eq!(model >> 24, 0x35);
    preview_actor_takes_the_finished_model(model)?;
    let guid = 0x1000_0000_0000_0001;
    let owner = 0x13;
    let _requests = sim_models::begin(owner, [guid]);
    let active = || sim_models::built_model(owner, guid).unwrap();
    assert!(lookup(h).is_none());
    let original = lookup(model).unwrap();
    swap::install(owner, guid, Some(original.clone()), false, None);
    assert!(Arc::ptr_eq(&active(), &original));
    sim_builder::set_skin_tone_index(h, 0.7);
    advance(h, Some(0))?;
    finish(h)?;
    assert_eq!(get_handle(h), model);
    let updated = lookup(model).unwrap();
    assert!(!Arc::ptr_eq(&updated, &original));
    swap::install(owner, guid, Some(updated.clone()), true, None);
    assert!(Arc::ptr_eq(&active(), &original));
    sim_models::abort_delayed(owner, guid);
    swap::complete(owner, guid);
    assert!(Arc::ptr_eq(&active(), &original));
    swap::install(owner, guid, Some(updated.clone()), true, None);
    with(h, |b| {
        let model = b.model.active.as_ref().unwrap();
        assert_eq!(model.scene.parts[0].category.0, 3);
        assert_eq!(model.scene.parts[0].key.group, 0);
        assert!(model.scene.bounds.is_some());
    });
    parts::remove(h, key);
    assert!(begin(h, 0, server).is_err());
    assert_eq!(get_handle(h), 0);
    sim_builder::free(h);
    assert!(lookup(model).is_none());
    swap::complete(owner, guid);
    assert!(Arc::ptr_eq(&active(), &updated));
    sim_models::clear(owner);
    assert!(!advance(h, None)?);
    assert_eq!(get_handle(h), 0);
    Ok(())
}
