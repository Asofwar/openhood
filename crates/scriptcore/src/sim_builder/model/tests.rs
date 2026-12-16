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

#[test]
fn builder_handles_survive_surface_edits_and_expire_on_geometry_replacement() -> Result<()> {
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
    sim_builder::set_skin_tone_index(h, 0.7);
    advance(h, Some(0))?;
    finish(h)?;
    assert_eq!(get_handle(h), model);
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
    assert!(!advance(h, None)?);
    assert_eq!(get_handle(h), 0);
    Ok(())
}
