use super::*;

fn key(id: u64) -> Tgi {
    Tgi {
        type_id: 0x10fe,
        group: 0x73a,
        instance: id,
    }
}

#[test]
fn a_catalog_record_keeps_utf16_and_64_bit_keys() -> anyhow::Result<()> {
    let id = 0xa000_1234_7fff_9999;
    let record = Collection {
        name: "木 🌿".encode_utf16().collect(),
        flags: 1,
        icon: key(id),
        items: vec![(key(id + 1), 0xffff_0001), (key(7), 0)],
    };
    let bytes = record.encode()?;
    assert_eq!(Collection::decode(&bytes), Some(record));
    for cut in 0..bytes.len() {
        assert!(Collection::decode(&bytes[..cut]).is_none());
    }
    let mut invalid = bytes;
    invalid[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Collection::decode(&invalid).is_none());
    Ok(())
}

#[test]
fn order_package_and_key_table_have_different_strides() -> anyhow::Result<()> {
    let id = 0xa012_3456_789a_bcde_u64;
    let mut bytes = [1u32, 1]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    bytes.extend(id.to_le_bytes());
    let p = Package::from_bytes(package(ORDER, &bytes)?)?;
    let row = &p.entries()[0];
    assert_eq!(row.tgi, ORDER);
    assert_eq!(read_order(&p.read(row)?), Some(vec![id]));
    let mut table = 1u32.to_le_bytes().to_vec();
    table.extend(resources::managed_key_bytes(Some(key(id))));
    assert_eq!(read_keys(&table, vec![7]), Some(vec![(key(id), 7)]));
    assert_eq!(read_keys(&table, vec![]), None);
    assert_eq!(read_keys(&table[..table.len() - 1], vec![7]), None);
    Ok(())
}

#[test]
fn order_is_scoped_to_user_rows_and_split_for_both_managed_readers() {
    let mut library = Library::default();
    for (id, flags) in [(23, 0x100), (8, USER), (2, 0x10), (1, USER)] {
        library.insert(id, vec![65], flags, key(id));
    }
    library.set_order(vec![8, 2, 999, 1]);
    library.set_order(vec![]);
    assert_eq!(library.order, [8, 1]);
    let text = String::from_utf16(&library.describe()).unwrap();
    let records = text.split_terminator('\u{19}').collect::<Vec<_>>();
    assert_eq!(records.len(), 4);
    for (record, id) in records.into_iter().zip([2, 23, 8, 1]) {
        let fields = record.split_terminator('\u{1d}').collect::<Vec<_>>();
        assert_eq!(fields.len(), 8);
        assert_eq!(fields[0], format!("0x{id:016x}"));
        assert_eq!(fields[2], "0x10FE");
        assert_eq!(fields[3], fields[0]);
        assert_eq!(fields[4], "0x73A");
        assert_eq!(fields[6], "A");
    }
    library.remove(8);
    assert_eq!(library.order, [1]);
    assert!(!library.edit(8, |_| panic!("deleted record")));
}

#[test]
fn distinct_presets_of_one_product_move_around_a_missing_product() {
    let a = (key(7), 5);
    let b = (key(7), 6);
    let missing = (key(19), 0);
    let mut record = Collection {
        name: vec![],
        flags: USER,
        icon: key(1),
        items: vec![],
    };
    for item in [a, a, missing, b] {
        record.update(true, item);
    }
    record.reorder(vec![b, a]);
    assert_eq!(record.items, [b, missing, a]);
    record.update(false, b);
    record.reorder(vec![a, missing]);
    assert_eq!(record.items, [a, missing]);
}

proptest::proptest! {
    #[test]
    fn collection_parsers_bound_all_counts(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..4096)) {
        let _ = Collection::decode(&bytes);
        let _ = read_order(&bytes);
        let _ = read_keys(&bytes, Vec::new());
    }
}
