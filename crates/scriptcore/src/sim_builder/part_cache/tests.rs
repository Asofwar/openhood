use super::*;
use crate::{
    resources::managed_key_bytes,
    sim_builder::{create, free},
};
use oh_vfs::Source;
use std::time::{Duration, Instant};

#[test]
fn poll_uses_canonical_resource_and_uncache_releases_only_full_key() -> Result<()> {
    let root = tempfile::tempdir()?;
    let package = root.path().join("parts.package");
    let simo = Tgi {
        type_id: types::SIMO,
        group: 0,
        instance: 4,
    };
    let part = Tgi {
        type_id: types::CASP,
        group: 0,
        instance: 5,
    };
    let first = Tgi { group: 21, ..part };
    let second = Tgi { group: 23, ..part };
    std::fs::write(&package, crate::sim_models::tests::outfit_package(simo)?)?;
    let server = mount(Vfs::with_cache(
        vec![Source::new(package, 0)],
        &root.path().join("index"),
    )?)?;
    let h = create();
    with(h, |b| {
        b.ensure_cache(server.clone());
    });
    let poll = |key| cache(h, managed_key_bytes(Some(key)));
    for key in [
        first,
        second,
        Tgi {
            instance: 1234,
            ..part
        },
    ] {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !poll(key) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
    let loads = server.metrics().loads;
    assert!(poll(first));
    assert_eq!(server.metrics().loads, loads);
    uncache(h, managed_key_bytes(Some(first)));
    with(h, |b| {
        let entries = &b.part_cache.as_ref().unwrap().entries;
        assert_eq!(entries.len(), 2);
        assert!(!entries.contains_key(&first));
        let ready = &entries[&second];
        assert!(ready.geometry.scene().unwrap().bounds.is_some());
        assert!(ready.leases.contains_key(&part));
        assert_eq!(b.dirty_atlases, [0x1f; 2]);
    });
    free(h);
    assert!(poll(second));
    Ok(())
}
