use oh_dbpf::Tgi;
use oh_formats::save_native::{parse, Error, NativePayload};
use proptest::prelude::*;

fn fixture() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(4u32.to_le_bytes());
    bytes.extend([1, 2, 3, 4]);
    bytes.extend(b"NOBJ");
    for word in [0x101u32, 3, 28, 1, 52, 68] {
        bytes.extend(word.to_le_bytes());
    }
    for word in [17u32, 0, 29, u32::MAX, 31, 3] {
        bytes.extend(word.to_le_bytes());
    }
    for word in [0x1234_u32, 0x5678, 0x89AB_CDEF, 0x0123_4567] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend([5, 6, 7, 8, 9]);
    bytes
}

#[test]
fn preserves_ordinals_across_absent_slots_and_uses_payload_relative_offsets() {
    let bytes = fixture();
    let parsed = parse(&bytes).unwrap();
    let first = NativePayload {
        type_id: 17,
        bytes: &[5, 6, 7],
    };
    let third = NativePayload {
        type_id: 31,
        bytes: &[8, 9],
    };
    assert_eq!(parsed.len(), 3);
    assert_eq!(parsed.get(0), Some(first));
    assert_eq!(parsed.get(1), None);
    assert_eq!(parsed.get(2), Some(third));
    assert_eq!(parsed.get(3), None);
    assert_eq!(parsed.iter().collect::<Vec<_>>(), [(0, first), (2, third)]);
    assert_eq!(
        parsed.resource_keys().collect::<Vec<_>>(),
        [Tgi {
            type_id: 0x1234,
            group: 0x5678,
            instance: 0x0123_4567_89AB_CDEF,
        }]
    );
}

#[test]
fn rejects_overlapping_regions_and_invalid_slot_offsets() {
    let bytes = fixture();
    for (at, word) in [
        (4, u32::MAX),
        (20, u32::MAX),
        (32, 51),
        (36, 67),
        (44, 4),
        (60, 6),
        (60, u32::MAX - 1),
    ] {
        let mut invalid = bytes.clone();
        invalid[at..at + 4].copy_from_slice(&word.to_le_bytes());
        assert!(parse(&invalid).is_err(), "accepted invalid word at {at}");
    }
    assert_eq!(parse(&bytes[..20]).unwrap_err(), Error::Truncated);
}

proptest! {
    #[test]
    fn arbitrary_bytes_and_mutated_envelopes_do_not_panic(
        data in proptest::collection::vec(any::<u8>(), 0..512),
        mutations in proptest::collection::vec((any::<usize>(), any::<u8>()), 0..16),
    ) {
        let mut bytes = fixture();
        for (index, value) in mutations {
            let index = index % bytes.len();
            bytes[index] = value;
        }
        for input in [&data[..], &bytes[..]] {
            if let Ok(table) = parse(input) {
                let _ = table.iter().count();
                let _ = table.resource_keys().count();
            }
        }
    }
}
