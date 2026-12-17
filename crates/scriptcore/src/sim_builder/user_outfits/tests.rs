use super::*;
use crate::sim_builder::{self as builder, parts};
use oh_formats::sim_presets::parse_simo;

#[test]
fn names_cover_the_full_key_and_the_coat_mask_is_exact() {
    let flags = 0x12a18;
    let mut coat = base_key(COAT_COMPONENTS, flags, 2);
    coat.instance = 0x0000_00c0_def0_00ff;
    assert_eq!(coat.type_id, COAT);
    assert_eq!(coat.group, 0x0a02);
    assert_eq!(filename(coat), "0x00000a02!0x000000c0def000ff.coatSet");
    assert_eq!(parse_name(&filename(coat)), Some(coat));
    let basic = base_key(COAT_COMPONENTS | 1, flags, 2);
    assert_eq!(basic.type_id, types::SIMO);
    assert_eq!(basic.group, 2);
    let name = "prefix_0X00000002!label_0x0000000000000001.SIMOUTFIT";
    assert_eq!(
        parse_name(OsStr::new(name)),
        Some(Tgi {
            instance: 1,
            ..basic
        })
    );
    assert!(parse_name(OsStr::new("outfit.package")).is_none());
}

#[test]
fn save_detaches_bytes_and_unsupported_operations_do_not_modify_the_directory() -> Result<()> {
    let h = builder::create();
    builder::set_age_gender_species(h, 0x2410);
    for slot in 0..3 {
        builder::set_hair_color(h, slot, [0.1, 0.2, 0.3]);
    }
    let part = |group| Tgi {
        type_id: types::CASP,
        group,
        instance: 45,
    };
    for i in 1..=3 {
        assert!(parts::add(h, resources::managed_key_bytes(Some(part(i)))));
    }
    let mut snapshot = with(h, |b| Some(Snapshot::capture(b, u64::MAX))).unwrap()?;
    snapshot.select_parts(|k| Some(k.group));
    let complete = snapshot.outfit().encode()?;
    assert_eq!(parse_simo(&complete)?.parts.len(), 3);
    snapshot.restrict(1 << 2);
    let bytes = snapshot.outfit().encode()?;
    builder::free(h);
    assert_eq!(save(h, 0), [0; 16]);
    assert!(!share(h, Some(vec![87]), None, 0));
    let key = base_key(1 << 2, 0x2410, 2);
    let mut db = Database::default();
    let mut stored = Vec::new();
    let first = db
        .store(key, bytes.clone(), 456, |_, b| {
            stored.extend_from_slice(b);
            Ok(())
        })?
        .unwrap();
    let other = db.store(key, bytes.clone(), 456, |_, _| Ok(()))?.unwrap();
    assert_ne!(first, other);
    let kept = db.data(first, |_| panic!("already loaded")).unwrap();
    assert_eq!(&*kept, stored);
    let decoded = parse_simo(&kept)?;
    assert_eq!(decoded.uniform_components, 1 << 2);
    assert_eq!(decoded.appearance.age_gender_species(), 0x2410);
    assert_eq!(decoded.parts.len(), 1);
    assert_eq!(decoded.parts[0].key, Some(part(2)));
    assert!(!db.free(first, |_| false));
    assert!(!db.free(Tgi { group: 1, ..first }, |_| panic!("wrong key")));
    assert!(db.free(first, |filename| parse_name(filename) == Some(first)));
    assert!(!db.free(first, |_| panic!("removed twice")));
    assert!(db.data(first, |_| unreachable!()).is_none());
    assert!(db.data(other, |_| unreachable!()).is_some());
    assert_eq!(&*kept, bytes);
    assert!(db
        .store(key, bytes, 456, |_, _| Err(
            io::ErrorKind::PermissionDenied.into()
        ))
        .is_err());
    assert!(!db.0.contains_key(&first));
    Ok(())
}

#[test]
fn a_hundred_collisions_fail_without_overwriting_a_prior_file() -> Result<()> {
    let key = base_key(u64::MAX, 0, 2);
    let mut db = Database::default();
    for n in 0..100 {
        assert!(db.store(key, vec![n], 123, |_, _| Ok(()))?.is_some());
    }
    assert!(db
        .store(key, vec![], 123, |_, _| panic!("occupied"))?
        .is_none());
    assert_eq!(db.0.len(), 100);
    Ok(())
}
