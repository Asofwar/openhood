use oh_dbpf::Tgi;
use oh_formats::object_overrides::{parse, Error, Override, Value};
use proptest::prelude::*;

fn overrides(records: &[Override<'_>]) -> Vec<u8> {
    let mut bytes = i32::try_from(records.len()).unwrap().to_le_bytes().to_vec();
    for record in records {
        bytes.push(match record.value {
            Value::String(_) => 0,
            Value::Resource(_) => 1,
            Value::Integer(_) => 2,
        });
        bytes.push(u8::try_from(record.key.len()).unwrap());
        bytes.extend(record.key.bytes());
        match record.value {
            Value::String(value) => {
                bytes.push(u8::try_from(value.len()).unwrap());
                bytes.extend(value.bytes());
            }
            Value::Resource(key) => {
                bytes.extend(key.instance.to_le_bytes());
                bytes.extend(key.group.to_le_bytes());
                bytes.extend(key.type_id.to_le_bytes());
            }
            Value::Integer(value) => bytes.extend(value.to_le_bytes()),
        }
    }
    bytes
}

#[test]
fn parses_typed_records_and_ignores_unused_buffer_capacity() {
    let records = [
        Override {
            key: "ScriptClass",
            value: Value::String("Fixture.Phone"),
        },
        Override {
            key: "catalog",
            value: Value::Resource(Tgi {
                type_id: 0x319e_4f1d,
                group: 0x1234_5678,
                instance: 0x1122_3344_5566_7788,
            }),
        },
        Override {
            key: "flags",
            value: Value::Integer(0xfedc_ba98),
        },
        Override {
            key: "flags",
            value: Value::Integer(1),
        },
    ];
    let mut bytes = overrides(&records);
    for length in 0..bytes.len() {
        assert!(parse(&bytes[..length]).is_err(), "length {length}");
    }
    bytes.extend([0xfe, 0xff, 0x01]);
    assert_eq!(parse(&bytes).unwrap(), records);
    assert!(parse(&[0, 0, 0, 0, 0xff]).unwrap().is_empty());
}

#[test]
fn rejects_invalid_counts_tags_and_unsupported_text() {
    assert_eq!(parse(&(-1_i32).to_le_bytes()), Err(Error::InvalidCount));
    assert_eq!(parse(&i32::MAX.to_le_bytes()), Err(Error::Truncated));
    assert_eq!(parse(&[1, 0, 0, 0, 4, 1, b'k']), Err(Error::ValueType(4)));
    assert_eq!(
        parse(&[1, 0, 0, 0, 0, 1, b'k', 1, 0xff]),
        Err(Error::StringEncoding)
    );
    assert_eq!(parse(&[1, 0, 0, 0, 0, 1, 0, 0]), Err(Error::StringEncoding));
}

proptest! {
    #[test]
    fn arbitrary_override_bytes_do_not_panic(data in prop::collection::vec(any::<u8>(), 0..256)) {
        let _ = parse(&data);
    }
}
