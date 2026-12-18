use std::collections::BTreeMap;

use oh_dbpf::{Package, Tgi};
use oh_formats::lot;

/// Saved Steering components keep the row their rig found when the object
/// was created: adults made by this installation name the adult row, the
/// little dog the elder one, and the Sims shipped with the world the teen row.
#[test]
#[ignore = "requires the P01 Aurora Skies .nhd in OPENHOOD_TEST_NHD"]
fn saved_sims_store_the_row_their_rig_found() {
    let package = Package::open(std::env::var_os("OPENHOOD_TEST_NHD").unwrap()).unwrap();
    let read = |key: Tgi| {
        let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
        Some(package.read(entry).unwrap().into_owned())
    };
    let mut sims = BTreeMap::new();
    let mut others = BTreeMap::new();
    for entry in package.entries() {
        if entry.tgi.type_id != 0x4d1a_5589 || entry.tgi.group != 0 {
            continue;
        }
        let placements = package.read(entry).unwrap();
        let Some(keys) = read(Tgi {
            type_id: 0x05ed_1226,
            group: 0x00f0_b54d,
            instance: entry.tgi.instance,
        }) else {
            continue;
        };
        let keys = lot::parse_key_table(&keys).unwrap();
        lot::parse_placements(&placements)
            .unwrap()
            .read_records(&keys, |object| {
                if let Some(flags) = object.steering_flags {
                    let counts = if object.sim_outfit_refs.is_some() {
                        &mut sims
                    } else {
                        &mut others
                    };
                    *counts.entry(flags).or_insert(0) += 1;
                }
            })
            .unwrap();
    }
    assert_eq!(
        sims,
        BTreeMap::from([(0x102, 2), (0x104, 4), (0x108, 41), (0x120, 6), (0x540, 1)])
    );
    assert_eq!(others.get(&0xe20), Some(&1));
    assert_eq!(others.keys().copied().collect::<Vec<_>>(), [0, 0xe20]);
}
