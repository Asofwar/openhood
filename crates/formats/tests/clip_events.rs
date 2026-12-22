use oh_formats::clip::{parse_events, EffectStart, Error, EventKind};
use proptest::prelude::*;

struct Record {
    kind: u32,
    id: u32,
    time: f32,
    intervals: [f32; 2],
    flags: u32,
    name: &'static [u8],
    payload: usize,
}

fn script(id: u32, time: f32) -> Record {
    Record {
        kind: 4,
        id,
        time,
        intervals: [-1.; 2],
        flags: 3,
        name: b"abcd",
        payload: 0,
    }
}

fn resource(version: u32, declared: u32, records: &[Record]) -> Vec<u8> {
    let mut data = Vec::new();
    for record in records {
        data.extend((0xc1e4_0000 | record.kind).to_le_bytes());
        data.extend(record.id.to_le_bytes());
        for value in [record.time, record.intervals[0], record.intervals[1]] {
            data.extend(value.to_le_bytes());
        }
        data.extend(record.flags.to_le_bytes());
        data.extend((record.name.len() as u32).to_le_bytes());
        data.extend(record.name);
        data.resize(data.len() + 4 - record.name.len() % 4, 0);
        data.resize(data.len() + record.payload, 7);
    }
    let mut bytes = vec![0; 44];
    bytes[..4].copy_from_slice(&oh_formats::types::CLIP.to_le_bytes());
    bytes[24..28].copy_from_slice(&20u32.to_le_bytes());
    bytes.extend(b"=CE=");
    for word in [version, declared, data.len() as u32, 4] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(data);
    bytes
}

#[test]
fn a_clip_without_a_table_has_no_events() {
    let mut bytes = resource(0x103, 0, &[]);
    assert_eq!(parse_events(&bytes).unwrap().events, []);
    bytes[24..28].fill(0);
    assert_eq!(parse_events(&bytes).unwrap().version, 0);
}

#[test]
fn events_are_ordered_by_time_and_keep_the_table_order_within_a_moment() {
    let sound = Record {
        kind: 3,
        payload: 128,
        ..script(7, 0.5)
    };
    let bytes = resource(
        0x103,
        4,
        &[script(3, 1.), sound, script(1, 0.5), script(2, 0.)],
    );
    let table = parse_events(&bytes).unwrap();
    assert_eq!(table.stopped, None);
    let order: Vec<_> = table.events.iter().map(|event| event.id).collect();
    assert_eq!(order, [2, 7, 1, 3]);
    assert_eq!(table.events[1].kind, EventKind::Sound);
    assert_eq!(table.events[1].payload, [7; 128]);
    assert_eq!(table.events[1].name, b"abcd");
}

#[test]
fn omitted_intervals_take_defaults_and_the_lead_stays_inside_the_clip() {
    let set = Record {
        intervals: [0.25, 0.75],
        ..script(1, 2.)
    };
    let bytes = resource(0x103, 3, &[script(3, 0.), set, script(2, 3.)]);
    let events = parse_events(&bytes).unwrap().events;
    let intervals: Vec<_> = events.iter().map(|e| (e.lead, e.tail)).collect();
    assert_eq!(
        intervals,
        [(0., 1. / 30.), (0.25, 0.75), (1. / 120., 1. / 30.)]
    );
}

#[test]
fn the_default_lead_depends_on_the_type() {
    for (kind, payload, lead) in [
        (1, 80, 1. / 120.),
        (2, 4, 1. / 120.),
        (3, 128, 0.3),
        (5, 24, 0.),
        (6, 4, 1. / 120.),
        (8, 16, 1. / 120.),
        (9, 4, 1. / 120.),
        (10, 8, 0.),
    ] {
        let record = Record {
            kind,
            payload,
            ..script(1, 1.)
        };
        let bytes = resource(0x103, 1, &[record]);
        let events = parse_events(&bytes).unwrap().events;
        assert_eq!((events[0].lead, events[0].tail), (lead, 1. / 30.), "{kind}");
    }
}

#[test]
fn a_visibility_event_only_shows_or_hides() {
    let fade = Record {
        kind: 6,
        payload: 4,
        ..script(1, 0.)
    };
    let mut bytes = resource(0x103, 2, &[fade, script(2, 0.)]);
    let opacity = 64 + 28 + 8;
    for (value, shown) in [
        (0., Some(false)),
        (1. / 65536., Some(false)),
        (-1., Some(false)),
        (0.25, Some(true)),
        (1., Some(true)),
        (f32::NAN, None),
    ] {
        bytes[opacity..opacity + 4].copy_from_slice(&f32::to_le_bytes(value));
        let table = parse_events(&bytes).unwrap();
        assert_eq!(table.events[0].shows(), shown, "{value}");
        assert_eq!(table.events[1].shows(), None);
    }
}

#[test]
fn a_parent_event_names_two_roles_a_bone_and_a_frame() {
    let parent = Record {
        kind: 1,
        payload: 80,
        flags: 0x63,
        ..script(1, 0.)
    };
    let leave = Record {
        kind: 2,
        payload: 4,
        flags: 0x13,
        ..script(2, 0.)
    };
    let mut bytes = resource(0x103, 3, &[parent, leave, script(3, 0.)]);
    let data = 64 + 28 + 8;
    let mut frame = [0f32; 16];
    for (index, value) in frame.iter_mut().enumerate() {
        *value = index as f32;
    }
    for (index, word) in [11, 22, 33, 0]
        .into_iter()
        .chain(frame.map(f32::to_bits))
        .enumerate()
    {
        bytes[data + index * 4..][..4].copy_from_slice(&word.to_le_bytes());
    }
    let table = parse_events(&bytes).unwrap();
    let [first, second, third] = &table.events[..] else {
        panic!("{table:?}")
    };
    let attachment = first.attachment().unwrap();
    assert_eq!(
        [attachment.child, attachment.parent, attachment.bone],
        [11, 22, 33]
    );
    assert_eq!(attachment.axes, [[0., 1., 2.], [4., 5., 6.], [8., 9., 10.]]);
    assert_eq!(attachment.origin, [12., 13., 14.]);
    assert!(first.restores() && first.occupies() && !first.disabled());
    assert_eq!(first.role(), None);
    assert_eq!(second.attachment(), None);
    assert_eq!(second.role(), Some(0x0707_0707));
    assert!(!second.restores() && !second.occupies() && second.disabled());
    assert_eq!((third.attachment(), third.role()), (None, None));

    bytes[data + 16..][..4].copy_from_slice(&f32::NAN.to_le_bytes());
    let table = parse_events(&bytes).unwrap();
    assert_eq!(table.events[0].attachment(), None);
    assert_eq!(table.stopped, None);
}

#[test]
fn old_tables_decide_by_type_which_events_survive_a_stop() {
    let visibility = Record {
        kind: 6,
        flags: 0x107,
        payload: 4,
        ..script(2, 1.)
    };
    let records = [script(1, 0.), visibility];
    let flags = |version| {
        let bytes = resource(version, 2, &records);
        let events = parse_events(&bytes).unwrap().events;
        [events[0].flags, events[1].flags]
    };
    assert_eq!(flags(0x101), [0x107, 3]);
    assert_eq!(flags(0x103), [0x107, 3]);
    assert_eq!(flags(0x104), [3, 0x107]);
}

#[test]
fn a_bad_record_ends_the_table_and_keeps_the_events_before_it() {
    let bad = |record, version| {
        let bytes = resource(version, 3, &[script(1, 0.), record, script(2, 1.)]);
        let table = parse_events(&bytes).unwrap();
        assert_eq!(table.events.len(), 1);
        table.stopped.unwrap()
    };
    let unknown = Record {
        kind: 7,
        ..script(5, 0.)
    };
    assert_eq!(bad(unknown, 0x103), Error::Event(0xc1e4_0007));
    assert_eq!(
        bad(script(5, f32::NAN), 0x103),
        Error::Invalid("event time")
    );
    let effect = Record {
        kind: 5,
        payload: 24,
        ..script(5, 0.)
    };
    assert_eq!(
        bad(effect, 0x100),
        Error::Invalid("event type for the table version")
    );
    let bytes = resource(0x103, 2, &[script(1, 0.)]);
    let table = parse_events(&bytes).unwrap();
    assert_eq!(table.events.len(), 1);
    assert_eq!(table.stopped, Some(Error::Truncated("event type")));
}

#[test]
fn a_name_or_payload_never_reads_past_the_data() {
    let mut bytes = resource(0x103, 1, &[script(1, 0.)]);
    let length = 64 + 24;
    bytes[length..length + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        parse_events(&bytes).unwrap().stopped,
        Some(Error::Truncated("event name"))
    );
    let short = Record {
        kind: 3,
        payload: 124,
        ..script(1, 0.)
    };
    assert_eq!(
        parse_events(&resource(0x103, 1, &[short])).unwrap().stopped,
        Some(Error::Truncated("event data"))
    );
    let mut bytes = resource(0x103, 1, &[script(1, 0.)]);
    bytes[56] += 1;
    assert_eq!(parse_events(&bytes), Err(Error::Truncated("event data")));
}

proptest! {
    #[test]
    fn damaged_tables_never_panic(
        patches in prop::collection::vec((40usize..160, any::<u8>()), 0..12),
        end in 0usize..200,
    ) {
        let mut bytes = resource(0x103, 3, &[script(1, 0.), script(2, 1.), script(3, 2.)]);
        for (at, value) in patches {
            if let Some(byte) = bytes.get_mut(at) {
                *byte = value;
            }
        }
        bytes.truncate(end);
        let _ = parse_events(&bytes);
    }

    #[test]
    fn random_bytes_never_panic(mut bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        let _ = parse_events(&bytes);
        if bytes.len() >= 64 {
            bytes[..4].copy_from_slice(&oh_formats::types::CLIP.to_le_bytes());
            bytes[24..28].copy_from_slice(&20u32.to_le_bytes());
            bytes[44..48].copy_from_slice(b"=CE=");
            let _ = parse_events(&bytes);
        }
    }
}

#[test]
fn effects_are_named_by_what_starts_and_stops_them_and_a_sound_by_its_name() {
    let record = |kind, payload, id| Record {
        kind,
        payload,
        ..script(id, 0.)
    };
    let mut bytes = resource(
        0x103,
        3,
        &[record(5, 24, 1), record(10, 8, 2), record(3, 128, 3)],
    );
    let data = 64 + 28 + 8;
    for index in 0..6 {
        bytes[data + index * 4..][..4].copy_from_slice(&(index as u32).to_le_bytes());
    }
    let sound = data + 24 + 36 + 8 + 36;
    bytes[sound..][..6].copy_from_slice(b"step\0x");
    let table = parse_events(&bytes).unwrap();
    let [start, stop, step] = &table.events[..] else {
        panic!("{table:?}")
    };
    let expected = EffectStart {
        start: 2,
        target: 3,
        bone: 4,
    };
    assert_eq!((start.effect(), start.role()), (Some(expected), None));
    assert_eq!((stop.effect(), stop.role()), (None, Some(0x0707_0707)));
    assert_eq!(step.sound(), Some(&b"step"[..]));
    assert_eq!((start.sound(), step.effect()), (None, None));

    // A name may fill its field without a zero byte.
    bytes[sound..][..128].fill(b'a');
    let table = parse_events(&bytes).unwrap();
    assert_eq!(table.events[2].sound(), Some(&[b'a'; 128][..]));
}
