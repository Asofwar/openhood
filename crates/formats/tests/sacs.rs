use oh_formats::save_native::{sacs, NativePayload};
use proptest::prelude::*;

fn put_words(bytes: &mut Vec<u8>, words: &[u32]) {
    bytes.extend(words.iter().flat_map(|word| word.to_le_bytes()));
}

fn driver_fixture() -> Vec<u8> {
    let mut bytes = Vec::new();
    put_words(&mut bytes, &[sacs::GRAPH_TYPE, 7, 42, 0]);
    bytes.extend([0, 0, 1, 1]);
    put_words(&mut bytes, &[0, 17, 1]);
    bytes.extend([0, 0, 1, 1]);
    bytes.extend(0x1020_3040_5060_7080u64.to_le_bytes());
    bytes.extend([1, 0, 0, 0]);
    put_words(&mut bytes, &[3, 0, 0, 0, 0, 8, 4, 15, 3, 12]);
    put_words(&mut bytes, &[3, 13, u32::MAX]);
    bytes.extend([0, 1, 0, 1]);
    bytes.extend(0x0102_0304_0506_0708u64.to_le_bytes());
    put_words(&mut bytes, &[24]);
    bytes.extend([2, 0, 0, 1]);
    put_words(&mut bytes, &[25, 1, 31, 1]);
    bytes.extend([0, 0, 1, 1]);
    put_words(&mut bytes, &[2, 100, 2, 2]);
    bytes.extend([b'a', 0, b'b', 0]);
    bytes
}

fn driver_payload(bytes: &[u8]) -> NativePayload<'_> {
    NativePayload {
        type_id: sacs::DRIVER_TYPE,
        bytes,
    }
}

#[test]
fn parses_driver_with_bound_actor_states_tracks_and_parameters() {
    let bytes = driver_fixture();
    let state = sacs::parse_driver(driver_payload(&bytes)).unwrap();
    assert_eq!(state.graph.instance, 42);
    assert_eq!(state.priority, Some(17));
    assert_eq!(state.selected_actor, 1);
    assert_eq!(state.parameters, [(2, 100)]);
    assert_eq!(state.text_parameters, [(2, vec![97, 98])]);

    let actor = &state.actors[0];
    assert_eq!(actor.object, 0x1020_3040_5060_7080);
    assert_eq!(actor.states, [3, 0, 0, 0, 0, 4]);
    assert_eq!(actor.queued_states, [(3, 12)]);
    assert_eq!(actor.operations[0].driver, -1);
    assert_eq!(actor.track.counter, 31);
    assert_eq!(actor.track.layers[0].bindings, [(1, 25)]);

    for n in 0..bytes.len() {
        assert!(sacs::parse_driver(driver_payload(&bytes[..n])).is_err());
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert!(matches!(
        sacs::parse_driver(driver_payload(&trailing)),
        Err(sacs::Error::DriverTail)
    ));
}

fn graph_fixture(actor_reference: u32) -> Vec<u8> {
    const TYPES: [u32; 4] = [sacs::GRAPH_TYPE, 0x02ee_db2f, 0x02ee_db46, 0x02ee_dafe];
    let mut root = b"S_SM".to_vec();
    put_words(
        &mut root,
        &[
            0x202,
            9,
            1,
            actor_reference,
            1,
            0x1000_0002,
            1,
            0x1000_0003,
            0,
            0xdead_beef,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ],
    );
    let mut actor = b"S_AD".to_vec();
    put_words(&mut actor, &[0x100, 1, 0]);
    let mut parameter = b"S_PD".to_vec();
    put_words(&mut parameter, &[0x100, 2, 77]);
    let mut state = b"S_St".to_vec();
    put_words(&mut state, &[0x101, 3, 0, 0, 0, 0]);

    let mut rcol = Vec::new();
    put_words(&mut rcol, &[3, 1, 0, 0, 4]);
    for type_id in TYPES {
        put_words(&mut rcol, &[0, 0, type_id, 0]);
    }
    let chunks = [root, actor, parameter, state];
    let mut start = rcol.len() as u32 + 32;
    for chunk in &chunks {
        put_words(&mut rcol, &[start, chunk.len() as u32]);
        start += chunk.len() as u32;
    }
    rcol.extend(chunks.into_iter().flatten());
    rcol
}

#[test]
fn resolves_only_declared_jazz_definitions_through_rcol() {
    let graph = sacs::parse_graph_definitions(&graph_fixture(0x1000_0001)).unwrap();
    assert_eq!(graph.name, 9);
    assert_eq!(graph.actors.into_iter().collect::<Vec<_>>(), [1]);
    assert_eq!(graph.parameters.get(&2), Some(&77));
    assert_eq!(graph.states.into_iter().collect::<Vec<_>>(), [3]);
    assert!(sacs::parse_graph_definitions(&graph_fixture(0x1000_0002)).is_err());
    assert!(sacs::parse_graph_definitions(&graph_fixture(0x1000_0011)).is_err());
}

proptest! {
    #[test]
    fn malformed_sacs_and_jazz_data_do_not_panic(
        data in prop::collection::vec(any::<u8>(), 0..256),
        edits in prop::collection::vec((any::<usize>(), any::<u8>()), 0..16),
    ) {
        let _ = sacs::parse_driver(driver_payload(&data));
        let _ = sacs::parse_graph_definitions(&data);
        let mut driver = driver_fixture();
        let mut graph = graph_fixture(0x1000_0001);
        for (slot, value) in edits {
            let driver_slot = slot % driver.len();
            driver[driver_slot] = value;
            let graph_slot = slot % graph.len();
            graph[graph_slot] = value;
        }
        let _ = sacs::parse_driver(driver_payload(&driver));
        let _ = sacs::parse_graph_definitions(&graph);
    }
}
