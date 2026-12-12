use oh_formats::audio_layers::{
    layer_list, layer_list_names, layer_world_name, name_hash, parse_area_probe, parse_layer,
    LayerKind, IS_ENABLED,
};
use proptest::prelude::*;

/// One property as written in a tuning record.
enum Value<'a> {
    Unsigned(u32),
    Float(f32),
    Bool(bool),
    Reference(u64),
    Floats(&'a [f32]),
    Utf16(&'a [&'a str]),
    Ascii(&'a [&'a str]),
}

fn record(properties: &[(u32, Value)]) -> Vec<u8> {
    let mut bytes = (properties.len() as u32).to_be_bytes().to_vec();
    for (key, value) in properties {
        bytes.extend(key.to_be_bytes());
        let (kind, flags): (u16, u16) = match value {
            Value::Unsigned(_) => (0x0A, 0),
            Value::Float(_) => (0x0D, 0),
            Value::Bool(_) => (1, 0),
            Value::Reference(_) => (0x03E8, 0x001C),
            Value::Floats(_) => (0x0D, 0x009C),
            Value::Utf16(_) => (0x13, 0x009C),
            Value::Ascii(_) => (0x12, 0x009C),
        };
        bytes.extend(kind.to_be_bytes());
        bytes.extend(flags.to_be_bytes());
        match value {
            Value::Unsigned(v) => bytes.extend(v.to_be_bytes()),
            Value::Float(v) => bytes.extend(v.to_be_bytes()),
            Value::Bool(v) => bytes.push(u8::from(*v)),
            Value::Reference(instance) => {
                bytes.extend(1u32.to_be_bytes());
                bytes.extend(16u32.to_be_bytes());
                bytes.extend(instance.to_le_bytes());
                bytes.extend(u32::MAX.to_le_bytes());
                bytes.extend(0u32.to_le_bytes());
            }
            Value::Floats(values) => {
                bytes.extend((values.len() as u32).to_be_bytes());
                bytes.extend(4u32.to_be_bytes());
                for v in *values {
                    bytes.extend(v.to_be_bytes());
                }
            }
            Value::Utf16(texts) | Value::Ascii(texts) => {
                bytes.extend((texts.len() as u32).to_be_bytes());
                bytes.extend(16u32.to_be_bytes());
                for text in *texts {
                    let utf16 = matches!(value, Value::Utf16(_));
                    if utf16 {
                        let units: Vec<u16> = text.encode_utf16().collect();
                        bytes.extend((units.len() as u32).to_be_bytes());
                        for unit in units {
                            bytes.extend(unit.to_le_bytes());
                        }
                    } else {
                        bytes.extend((text.len() as u32).to_be_bytes());
                        bytes.extend(text.as_bytes());
                    }
                }
            }
        }
    }
    bytes
}

#[test]
fn reads_a_distributed_layer_with_its_primitives_and_curves() {
    let bytes = record(&[
        (name_hash("type"), Value::Unsigned(name_hash("distributed"))),
        (name_hash("sound"), Value::Reference(0x1234_5678_9ABC_DEF0)),
        (name_hash("delay"), Value::Float(0.5)),
        (name_hash("polyphony"), Value::Unsigned(8)),
        (0x9F2F_44FD, Value::Unsigned(name_hash("tree"))),
        (name_hash("radius"), Value::Float(100.)),
        (
            name_hash("primitives"),
            Value::Utf16(&[
                "isenabled:timeofday:timeofdaycurve",
                "isenabled:Undersea:underseaCurve",
                "isenabled:outside",
                "isenabled:israin:missingcurve",
                "broken",
            ]),
        ),
        (
            name_hash("timeofdaycurve"),
            Value::Floats(&[0., 0., 9., 1., 12., 0.]),
        ),
        (name_hash("underseacurve"), Value::Floats(&[0., 1., 1., 0.])),
    ]);
    let layer = parse_layer(&bytes).unwrap().expect("a layer");
    assert_eq!(
        layer.kind,
        LayerKind::Distributed {
            emitter: name_hash("tree"),
            radius: 100.
        }
    );
    assert_eq!(layer.sound, 0x1234_5678_9ABC_DEF0);
    assert_eq!((layer.delay, layer.polyphony), (0.5, 8));
    assert!(layer.stop_when_disabled);
    assert_eq!(layer.primitives.len(), 3);
    assert!(layer.primitives.iter().all(|p| p.target == IS_ENABLED));
    assert_eq!(layer.primitives[0].input, "timeofday");
    assert_eq!(
        layer.primitives[0].curve.as_deref(),
        Some(&[0., 0., 9., 1., 12., 0.][..])
    );
    // Curve names are looked up without case.
    assert_eq!(layer.primitives[1].input, "undersea");
    assert_eq!(
        layer.primitives[1].curve.as_deref(),
        Some(&[0., 1., 1., 0.][..])
    );
    assert_eq!(layer.primitives[2].curve, None);
}

#[test]
fn a_global_layer_takes_a_float_polyphony_and_its_stop_flag() {
    let bytes = record(&[
        (name_hash("type"), Value::Unsigned(name_hash("global"))),
        (name_hash("sound"), Value::Reference(7)),
        (name_hash("delay"), Value::Float(4.)),
        (name_hash("polyphony"), Value::Float(1.)),
        (name_hash("primitives"), Value::Ascii(&["isenabled:israin"])),
    ]);
    let layer = parse_layer(&bytes).unwrap().unwrap();
    assert_eq!(layer.kind, LayerKind::Global);
    assert_eq!(layer.polyphony, 1);
    assert_eq!(layer.primitives[0].input, "israin");
    let stop = record(&[
        (name_hash("type"), Value::Unsigned(name_hash("global"))),
        (name_hash("sound"), Value::Reference(7)),
        (name_hash("delay"), Value::Float(4.)),
        (name_hash("polyphony"), Value::Unsigned(40)),
        (0x3705_4B49, Value::Bool(false)),
    ]);
    let layer = parse_layer(&stop).unwrap().unwrap();
    assert!(!layer.stop_when_disabled);
    assert_eq!(layer.polyphony, 32);
}

#[test]
fn records_without_the_layer_properties_are_not_layers() {
    let full = [
        (name_hash("type"), Value::Unsigned(name_hash("global"))),
        (name_hash("sound"), Value::Reference(7)),
        (name_hash("delay"), Value::Float(4.)),
        (name_hash("polyphony"), Value::Unsigned(2)),
    ];
    assert!(parse_layer(&record(&full)).unwrap().is_some());
    for skip in 0..full.len() {
        let partial: Vec<_> = full
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != skip)
            .map(|(_, (n, v))| {
                (
                    *n,
                    match v {
                        Value::Unsigned(x) => Value::Unsigned(*x),
                        Value::Float(x) => Value::Float(*x),
                        Value::Reference(x) => Value::Reference(*x),
                        _ => unreachable!(),
                    },
                )
            })
            .collect();
        assert!(parse_layer(&record(&partial)).unwrap().is_none(), "{skip}");
    }
    // A distributed layer needs its emitter type and radius.
    let distributed = record(&[
        (name_hash("type"), Value::Unsigned(name_hash("distributed"))),
        (name_hash("sound"), Value::Reference(7)),
        (name_hash("delay"), Value::Float(4.)),
        (name_hash("polyphony"), Value::Unsigned(2)),
        (name_hash("radius"), Value::Float(50.)),
    ]);
    assert!(parse_layer(&distributed).unwrap().is_none());
    assert!(parse_layer(&[0, 0, 0, 1]).is_err());
}

#[test]
fn the_first_present_list_is_used() {
    let bytes = record(&[
        (name_hash("layers"), Value::Ascii(&["layer_a", "layer_b"])),
        (
            name_hash("layers_Riverview_pets"),
            Value::Ascii(&["layer_c"]),
        ),
    ]);
    let names = layer_list_names(Some("Riverview"), &["_pets", "_seasons"]);
    assert_eq!(
        layer_list(&bytes, &names).unwrap(),
        Some(vec!["layer_c".to_owned()])
    );
    let names = layer_list_names(Some("Sunset Valley"), &[]);
    assert_eq!(
        layer_list(&bytes, &names).unwrap(),
        Some(vec!["layer_a".to_owned(), "layer_b".to_owned()])
    );
    assert_eq!(layer_list(&record(&[]), &names).unwrap(), None);
    assert_eq!(layer_world_name("Oasis Landing"), "OasisLanding");
    assert_eq!(layer_world_name("Sunset Valley"), "Sunset Valley");
    assert_eq!(
        layer_list_names(Some("Sunset Valley"), &[])[0],
        "layers_Sunset Valley"
    );
}

proptest! {
    #[test]
    fn arbitrary_bytes_do_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
        let _ = parse_layer(&bytes);
        let _ = parse_area_probe(&bytes);
        let _ = layer_list(&bytes, &layer_list_names(Some("x"), &["_a"]));
    }
}
