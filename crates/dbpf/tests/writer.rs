use oh_dbpf::{Package, PackageWriter, Tgi};
use proptest::prelude::*;

#[test]
fn empty_package_has_no_index() {
    let bytes = PackageWriter::new().finish().unwrap();
    assert_eq!(bytes.len(), 96);
    assert!(Package::from_slice(&bytes).unwrap().entries().is_empty());
}

#[test]
fn decoded_resource_snapshots_preserve_raw_storage_and_previous_reads() {
    let key = Tgi {
        type_id: 7,
        group: 1,
        instance: 9,
    };
    let mut writer = PackageWriter::new();
    writer.add(key, &[1; 64], true).unwrap();
    writer.add(key, &[2; 64], false).unwrap();
    let encoded = writer.finish().unwrap();
    let base = Package::from_slice(&encoded).unwrap();
    let first = base.with_replacements([(0, vec![3; 64])]).unwrap();
    let second = first.with_replacements([(1, vec![4; 64])]).unwrap();
    assert!(second.shares_backing(&base));
    assert!(!second.shares_backing(&Package::from_bytes(encoded).unwrap()));
    for (package, values) in [(&base, [1, 2]), (&first, [3, 2]), (&second, [3, 4])] {
        for (entry, value) in package.entries().iter().zip(values) {
            assert_eq!(&*package.read(entry).unwrap(), &[value; 64]);
            assert_eq!(package.raw(entry).unwrap(), base.raw(entry).unwrap());
        }
    }
    assert!(second.with_replacements([(2, vec![0; 64])]).is_err());
    assert!(second.with_replacements([(0, vec![0; 63])]).is_err());
}

#[test]
fn writer_uses_shared_key_fields_and_writes_storage_metadata() {
    let first = Tgi {
        type_id: 0x1234,
        group: 0x8000_0042,
        instance: 0x0123_4567_89ab_cdef,
    };
    for (second_type, second_group, mask, size) in [
        (0xabcd, 0x4444, 0u32, 68u32),
        (first.type_id, 0x4444, 1, 64),
        (0xabcd, first.group, 2, 64),
        (first.type_id, first.group, 3, 60),
    ] {
        let mut writer = PackageWriter::new();
        let second = Tgi {
            type_id: second_type,
            group: second_group,
            instance: 0x9876_5432_10fe_dcba,
        };
        writer.add(first, b"abc", false).unwrap();
        writer.add(second, &[42; 64], true).unwrap();
        let bytes = writer.finish().unwrap();
        let index = u32::from_le_bytes(bytes[64..68].try_into().unwrap()) as usize;
        assert_eq!(&bytes[44..48], &size.to_le_bytes());
        assert_eq!(&bytes[index..index + 4], &mask.to_le_bytes());
        let shared = mask.count_ones() as usize;
        let first_size = index + 4 + shared * 4 + (5 - shared) * 4;
        assert_eq!(
            &bytes[first_size..first_size + 4],
            &0x8000_0003u32.to_le_bytes()
        );
        assert_eq!(&bytes[first_size + 8..first_size + 12], &[0, 0, 1, 0]);

        let package = Package::from_bytes(bytes).unwrap();
        let entries = package.entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].tgi, first);
        assert_eq!(entries[1].tgi, second);
        assert!(!entries[0].compressed);
        assert!(entries[1].compressed);
        assert_eq!(package.read(&entries[0]).unwrap().as_ref(), b"abc");
        assert_eq!(package.read(&entries[1]).unwrap().as_ref(), &[42; 64]);
    }
}

#[test]
fn empty_resources_round_trip_in_both_encodings() {
    let tgi = Tgi {
        type_id: 1,
        group: 2,
        instance: 3,
    };
    let mut writer = PackageWriter::new();
    writer.add(tgi, b"", false).unwrap();
    writer.add(tgi, b"", true).unwrap();
    let package = Package::from_bytes(writer.finish().unwrap()).unwrap();
    assert_eq!(package.entries().len(), 2);
    for entry in package.entries() {
        assert_eq!(entry.tgi, tgi);
        assert!(package.read(entry).unwrap().is_empty());
    }
}

proptest! {
    #[test]
    fn round_trips_generated_packages(
        input in prop::collection::vec(
            (any::<u32>(), any::<u32>(), any::<u64>(), prop::collection::vec(any::<u8>(), 0..512), any::<bool>()),
            0..20,
        ),
    ) {
        let mut writer = PackageWriter::new();
        for (type_id, group, instance, data, compressed) in &input {
            writer.add(Tgi { type_id: *type_id, group: *group, instance: *instance }, data, *compressed).unwrap();
        }
        let package = Package::from_bytes(writer.finish().unwrap()).unwrap();
        prop_assert_eq!(package.entries().len(), input.len());
        for (entry, (type_id, group, instance, data, compressed)) in package.entries().iter().zip(input) {
            prop_assert_eq!(entry.tgi, Tgi { type_id, group, instance });
            prop_assert_eq!(entry.compressed, compressed);
            let decoded = package.read(entry).unwrap();
            prop_assert_eq!(decoded.as_ref(), data.as_slice());
        }
    }
}
