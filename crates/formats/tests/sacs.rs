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
    graph_with_decision(actor_reference, 0, Vec::new())
}

fn graph_with_decision(
    actor_reference: u32,
    decision_reference: u32,
    decision: Vec<u8>,
) -> Vec<u8> {
    graph_with_clip_names(actor_reference, decision_reference, decision, &[])
}

fn graph_with_clip_names(
    actor_reference: u32,
    decision_reference: u32,
    decision: Vec<u8>,
    clip_names: &[[u32; 3]],
) -> Vec<u8> {
    const TYPES: [u32; 5] = [
        sacs::GRAPH_TYPE,
        0x02ee_db2f,
        0x02ee_db46,
        0x02ee_dafe,
        0x02ee_db18,
    ];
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
            clip_names.len() as u32,
        ],
    );
    put_words(&mut root, clip_names.as_flattened());
    put_words(&mut root, &[0xdead_beef, 0x103, 0, 0, 0, 0, 0, 0]);
    let mut actor = b"S_AD".to_vec();
    put_words(&mut actor, &[0x100, 1, 0]);
    let mut parameter = b"S_PD".to_vec();
    put_words(&mut parameter, &[0x100, 2, 77]);
    let mut state = b"S_St".to_vec();
    put_words(
        &mut state,
        &[0x101, 3, 0, decision_reference, 1, 0x1000_0003, 6],
    );

    let mut rcol = Vec::new();
    put_words(&mut rcol, &[3, 1, 0, 0, 5]);
    for type_id in TYPES {
        put_words(&mut rcol, &[0, 0, type_id, 0]);
    }
    let chunks = [root, actor, parameter, state, decision];
    let mut start = rcol.len() as u32 + chunks.len() as u32 * 8;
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
    assert_eq!(graph.flags, 0x103);
    assert_eq!(graph.actors.into_iter().collect::<Vec<_>>(), [1]);
    assert_eq!(graph.parameters.get(&2), Some(&77));
    assert_eq!(graph.states.into_iter().collect::<Vec<_>>(), [3]);
    assert!(graph.empty_states.is_empty());
    assert!(sacs::parse_graph_definitions(&graph_fixture(0x1000_0002)).is_err());
    assert!(sacs::parse_graph_definitions(&graph_fixture(0x1000_0011)).is_err());
}

#[test]
fn a_graph_says_which_role_a_clip_means_by_a_name() {
    let rows = [
        [70, 71, 1],
        [70, 72, 2],
        [80, 71, 3],
        // A later row for the same name replaces the earlier one.
        [80, 71, 4],
        // Incomplete rows say nothing.
        [0, 71, 1],
        [70, 0, 1],
        [70, 73, 0],
    ];
    let bytes = graph_with_clip_names(0x1000_0001, 0, Vec::new(), &rows);
    let graph = sacs::parse_graph_definitions(&bytes).unwrap();
    let names: Vec<_> = graph.clip_names.into_iter().collect();
    assert_eq!(names, [((70, 71), 1), ((70, 72), 2), ((80, 71), 4)]);
    assert_eq!(graph.flags, 0x103);
}

#[test]
fn identifies_states_with_a_link_to_an_empty_decision_graph() {
    let mut decision = b"S_DG".to_vec();
    put_words(&mut decision, &[0x101, 0, 0, 0, 0xdead_beef]);
    let graph =
        sacs::parse_graph_definitions(&graph_with_decision(0x1000_0001, 0x1000_0004, decision))
            .unwrap();
    assert_eq!(graph.empty_states.into_iter().collect::<Vec<_>>(), [3]);
}

#[test]
fn retains_state_declarations_when_emptiness_is_unproven() {
    let decision = |words| {
        let mut decision = b"S_DG".to_vec();
        put_words(&mut decision, words);
        decision
    };
    let empty = &[0x101, 0, 0, 0, 0xdead_beef];
    let cases = [
        (0x1000_0002, decision(empty)),
        (0x1000_0005, decision(empty)),
        (0x2000_0001, decision(empty)),
        (0x1000_0004, decision(&[0x102, 0, 0, 0, 0xdead_beef])),
        (0x1000_0004, decision(&[0x101, 0, 1, 0, 0, 0xdead_beef])),
        (0x1000_0004, decision(&[0x101, 0, 0, 1, 0, 0xdead_beef])),
        (0x1000_0004, decision(&[0x101, 0, 0, 0])),
        (0x1000_0004, decision(&[0x101, 0, 0, 0, 0])),
        (0x1000_0004, decision(&[0x101, 0, 0, 0, 0xdead_beef, 0])),
    ];
    for (link, chunk) in cases {
        let graph =
            sacs::parse_graph_definitions(&graph_with_decision(0x1000_0001, link, chunk)).unwrap();
        assert!(graph.states.contains(&3));
        assert!(graph.empty_states.is_empty());
    }
}

fn play_graph(state_flags: u32, play_words: &[u32], tail: &[u8]) -> Vec<u8> {
    playback_graph(state_flags, play_words, tail, None)
}

fn playback_graph(
    state_flags: u32,
    play_words: &[u32],
    tail: &[u8],
    stop: Option<&[u32]>,
) -> Vec<u8> {
    const TYPES: [u32; 6] = [
        sacs::GRAPH_TYPE,
        0x02ee_db2f,
        0x02ee_db46,
        0x02ee_dafe,
        0x02ee_db18,
        0x02ee_db5f,
    ];
    let mut root = b"S_SM".to_vec();
    put_words(
        &mut root,
        &[
            0x202,
            9,
            1,
            0x1000_0001,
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
    put_words(&mut actor, &[0x100, 0xf94f_d9b6, 0]);
    let mut parameter = b"S_PD".to_vec();
    put_words(&mut parameter, &[0x100, 2, 77]);
    let mut state = b"S_St".to_vec();
    put_words(
        &mut state,
        &[0x101, 0x60e2_831a, state_flags, 0x1000_0004, 0, 6],
    );
    let mut decision = b"S_DG".to_vec();
    put_words(
        &mut decision,
        &[0x101, 0, 1 + u32::from(stop.is_some()), 0x1000_0005],
    );
    if stop.is_some() {
        put_words(&mut decision, &[0x1000_0006]);
    }
    put_words(&mut decision, &[1, 0x1000_0005, 0xdead_beef]);
    let mut play = b"Play".to_vec();
    put_words(&mut play, play_words);
    play.extend(tail);

    let mut chunks = vec![root, actor, parameter, state, decision, play];
    let mut types = TYPES.to_vec();
    if let Some(words) = stop {
        let mut node = b"Stop".to_vec();
        put_words(&mut node, words);
        node.extend(b"/DGN");
        chunks.push(node);
        types.push(0x0344_d438);
    }
    let mut rcol = Vec::new();
    put_words(&mut rcol, &[3, 1, 0, 0, types.len() as u32]);
    for type_id in types {
        put_words(&mut rcol, &[0, 0, type_id, 0]);
    }
    let mut start = rcol.len() as u32 + chunks.len() as u32 * 8;
    for chunk in &chunks {
        put_words(&mut rcol, &[start, chunk.len() as u32]);
        start += chunk.len() as u32;
    }
    rcol.extend(chunks.into_iter().flatten());
    rcol
}

fn play_words(actor: u32, successors: u32) -> Vec<u32> {
    let mut words = vec![0x105, 0xd614_6e2e, 0x5505_54d6, 0x6b20_c4f3, 0];
    words.extend([0; 9]);
    words.push(0xdead_beef);
    words.extend([0; 6]);
    words.push(0xdead_beef);
    words.extend([0x20e7, 0x1770, 0, 0, 0, 0, 0x3f80_0000, actor]);
    words.extend([0x2710, 0x10, 0, 0, 0, 0, 0, 0xdead_beef, successors]);
    words
}

/// Inserts the IK slot table and the slot suffix list of a `Play` node.
fn with_ik_lists(mut words: Vec<u32>, slots: &[[u32; 4]], suffixes: &[[u32; 2]]) -> Vec<u32> {
    let mut lists = vec![slots.len() as u32, 0, 0, 0];
    lists.extend(slots.iter().flatten());
    lists.push(suffixes.len() as u32);
    lists.extend(suffixes.iter().flatten());
    words.splice(9..14, lists);
    words
}

#[test]
fn play_node_with_ik_slots_and_suffixes_keeps_its_playback_fields() {
    let parse =
        |words: &[u32]| sacs::parse_graph_definitions(&play_graph(0x103, words, b"/DGN")).unwrap();
    let plain = parse(&play_words(0x1000_0001, 0));
    let slots = [
        [1, 2, 0xc011_5a9e, 0xbc9c_8316],
        [0, 0, 0x050c_5d67, 0xe75f_9bd4],
    ];
    let suffixes = [[0xf778_d4b5, 0x60d5_d98e], [0xd64c_7765, 0x3cfb_64d2]];
    let zeros = [[0; 4]; 26];
    for (slots, suffixes) in [
        (&slots[..], &[][..]),
        (&[], &suffixes),
        (&slots, &suffixes),
        (&zeros, &[]),
    ] {
        let words = with_ik_lists(play_words(0x1000_0001, 0), slots, suffixes);
        let mut graph = parse(&words);
        // Only the lists themselves.
        let states = graph.transitions.values_mut();
        let mut lists = Vec::new();
        for node in states.flat_map(|state| state.nodes.values_mut()) {
            if let sacs::Action::Animate { ik, .. } = node {
                lists.push(std::mem::take(ik));
            }
        }
        let [ik] = &lists[..] else {
            panic!("{lists:?}");
        };
        assert_eq!(ik.slots, slots);
        let pairs: Vec<_> = ik.endings.iter().map(|&(a, b)| [a, b]).collect();
        assert_eq!(pairs, suffixes);
        assert_eq!(graph.transitions, plain.transitions);
        assert_eq!(graph.play_states, plain.play_states);
    }
}

#[test]
fn play_node_with_an_oversized_or_cut_ik_list_is_not_executable() {
    let parse =
        |words: &[u32]| sacs::parse_graph_definitions(&play_graph(0x103, words, b"/DGN")).unwrap();
    // The original copies at most 26 slots; a longer table plays nothing.
    let oversized = with_ik_lists(play_words(0x1000_0001, 0), &[[0; 4]; 27], &[]);
    assert!(parse(&oversized).transitions.is_empty());
    let mut cut_slots = with_ik_lists(play_words(0x1000_0001, 0), &[[0; 4]], &[]);
    cut_slots[9] = 2;
    assert!(parse(&cut_slots).transitions.is_empty());
    let mut cut_suffixes = with_ik_lists(play_words(0x1000_0001, 0), &[], &[[1, 2]]);
    cut_suffixes[13] = u32::MAX;
    assert!(parse(&cut_suffixes).transitions.is_empty());
}

#[test]
fn playback_links_are_local_decisions_and_disable_the_direct_entry_path() {
    let mut play = play_words(0, 2);
    let mut stop = vec![0x104];
    stop.extend_from_slice(&play[22..]);
    play.extend([0x1000_0006, 0x1000_0005]);
    stop.extend([0x1000_0005, 0x1000_0006]);
    let parse = |p: &[u32], s: &[u32]| {
        sacs::parse_graph_definitions(&playback_graph(3, p, b"/DGN", Some(s))).unwrap()
    };
    let graph = parse(&play, &stop);
    let state = graph.transitions.values().next().unwrap();
    assert!(graph.play_states.is_empty());
    assert_eq!(state.roots, [0x1000_0005]);
    for (id, expected) in [(0x1000_0005, &play), (0x1000_0006, &stop)] {
        let sacs::Action::Animate { links, clip, .. } = &state.nodes[&id] else {
            panic!("missing playback decision");
        };
        assert_eq!(clip.is_some(), id == 0x1000_0005);
        assert_eq!(links, &expected[expected.len() - 2..]);
    }
    for invalid in [0, 0x1000_0001, 0x1000_0007, u32::MAX] {
        let mut damaged = stop.clone();
        *damaged.last_mut().unwrap() = invalid;
        assert!(parse(&play, &damaged).transitions.is_empty());
    }
    let mut truncated = play.clone();
    truncated.pop();
    assert!(parse(&truncated, &stop).transitions.is_empty());
    let mut self_link = play_words(0, 1);
    self_link.push(0x1000_0005);
    let graph = sacs::parse_graph_definitions(&play_graph(3, &self_link, b"/DGN")).unwrap();
    assert_eq!(graph.transitions.len(), 1);
    assert!(graph.play_states.is_empty());
}

#[test]
fn reads_state_edges_and_actions_without_executing_the_decision_graph() {
    let graph = play_graph(9, &play_words(0x1000_0001, 0), b"/DGN");
    let replace = |kind: u32, tag: &[u8; 4], words: &[u32]| {
        let offset = graph.len() - (play_words(0x1000_0001, 0).len() * 4 + 8);
        let mut bytes = graph[..offset].to_vec();
        bytes[108..112].copy_from_slice(&kind.to_le_bytes());
        bytes[160..164].copy_from_slice(&(8 + 4 * words.len() as u32).to_le_bytes());
        bytes.extend(tag);
        put_words(&mut bytes, words);
        bytes.extend(b"/DGN");
        sacs::parse_graph_definitions(&bytes).unwrap()
    };
    let next = replace(0x02ee_ebdc, b"SNSN", &[0x101, 0x1000_0003]);
    let state = &next.transitions[&0x60e2_831a];
    assert_eq!(state.flags, 9);
    assert_eq!(state.overlay, 6);
    assert_eq!(state.roots, [0x1000_0005]);
    assert_eq!(
        state.nodes[&state.roots[0]],
        sacs::Action::Next(0x60e2_831a)
    );
    let mirror = replace(
        0x02ee_ebde,
        b"AcOp",
        &[0x100, 0x1000_0001, 1, 1, 0, 0, 0, 0],
    );
    assert_eq!(
        mirror.transitions[&0x60e2_831a].nodes[&0x1000_0005],
        sacs::Action::Mirror {
            actor: 0xf94f_d9b6,
            enabled: true,
            links: vec![]
        }
    );
    for invalid in [
        vec![0x100, 0x1000_0001, 2, 1, 0, 0, 0, 0],
        vec![0x100, 0x1000_0001, 1, 1, 0, 0, 0, 1, 0x1000_0006],
        vec![0x100, 0x1000_0003, 1, 1, 0, 0, 0, 0],
    ] {
        let graph = replace(0x02ee_ebde, b"AcOp", &invalid);
        assert!(graph.transitions.is_empty());
    }
    let prop_words = [
        0x100,
        0x1000_0001,
        0x1000_0002,
        7,
        8,
        0x139f_7591,
        9,
        0,
        0,
        0,
        0,
        1,
        0x1000_0005,
    ];
    let prop = replace(0x02ee_ebdd, b"Prop", &prop_words);
    assert_eq!(
        prop.transitions[&0x60e2_831a].nodes[&0x1000_0005],
        sacs::Action::Prop {
            actor: Some(0xf94f_d9b6),
            parameter: Some(2),
            resource: oh_dbpf::Tgi {
                instance: (8 << 32) | 7,
                type_id: 0x139f_7591,
                group: 9
            },
            links: vec![0x1000_0005],
        }
    );
    let mut empty = prop_words;
    empty[1..11].fill(0);
    let empty = replace(0x02ee_ebdd, b"Prop", &empty);
    assert!(
        matches!(&empty.transitions[&0x60e2_831a].nodes[&0x1000_0005], sacs::Action::Prop {
        actor: None, parameter: None, links, ..
    } if links == &[0x1000_0005])
    );
    for (i, bad) in [
        (0, 0x101),
        (1, 0x1000_0002),
        (2, 0x1000_0001),
        (11, 2),
        (12, 0x1000_0006),
    ] {
        let mut words = prop_words;
        words[i] = bad;
        assert!(replace(0x02ee_ebdd, b"Prop", &words).transitions.is_empty());
    }
    let stop = replace(
        0x0344_d438,
        b"Stop",
        &[
            0x104,
            0,
            7,
            0,
            0,
            0,
            0,
            1f32.to_bits(),
            0x1000_0001,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0xdead_beef,
            0,
        ],
    );
    assert!(matches!(
        stop.transitions[&0x60e2_831a].nodes[&0x1000_0005],
        sacs::Action::Animate {
            clip: None,
            priority: 7,
            actor: Some(0xf94f_d9b6),
            ..
        }
    ));
    let invalid = replace(0x02ee_ebdc, b"SNSN", &[0x101, 0x1000_0002]);
    assert!(invalid.transitions.is_empty());
    assert!(invalid.states.contains(&0x60e2_831a));
}

#[test]
fn reads_parameterized_play_names_with_word_alignment_and_masks() {
    for text in ["{Part}", "a_{Part}_end", "a_{Part}_tail"] {
        let mut words = play_words(0x1000_0001, 0);
        words[1..5].copy_from_slice(&[0x02d5_df12, oh_formats::types::CLIP, 0, 0]);
        words[5..9].copy_from_slice(&[11, 22, oh_formats::types::TRACK_MASK, 33]);
        let mut units = text.encode_utf16().collect::<Vec<_>>();
        words[19] = units.len() as u32;
        units.push(0);
        if units.len() % 2 != 0 {
            units.push(0);
        }
        words.splice(
            20..20,
            units
                .chunks_exact(2)
                .map(|u| u32::from(u[0]) | (u32::from(u[1]) << 16)),
        );
        let parsed =
            |words: &[u32]| sacs::parse_graph_definitions(&play_graph(3, words, b"/DGN")).unwrap();
        let graph = parsed(&words);
        assert!(graph.play_states.is_empty());
        let sacs::Action::Animate {
            clip: Some(sacs::ClipSource::Template(template)),
            mask: Some(mask),
            ..
        } = &graph.transitions[&0x60e2_831a].nodes[&0x1000_0005]
        else {
            panic!("missing animation template");
        };
        assert_eq!(template, text);
        assert_eq!(
            (mask.type_id, mask.group, mask.instance),
            (oh_formats::types::TRACK_MASK, 33, 22u64 << 32 | 11)
        );
        let mut bad_name = words.clone();
        let count = words[19] as usize;
        bad_name[20 + count / 2] |= 1 << (16 * (count % 2));
        assert!(parsed(&bad_name).transitions.is_empty());
        words[19] = u32::MAX;
        assert!(parsed(&words).transitions.is_empty());
    }
}

#[test]
fn masked_fixed_clips_require_the_full_animation_controller() {
    let mut words = play_words(0x1000_0001, 0);
    words[1] = 0x02d5_df12;
    words[5..9].copy_from_slice(&[11, 22, oh_formats::types::TRACK_MASK, 33]);
    let graph = sacs::parse_graph_definitions(&play_graph(3, &words, b"/DGN")).unwrap();
    assert!(graph.play_states.is_empty());
    assert!(matches!(
        graph.transitions[&0x60e2_831a].nodes[&0x1000_0005],
        sacs::Action::Animate {
            clip: Some(sacs::ClipSource::Key(_)),
            mask: Some(_),
            ..
        }
    ));
}

#[test]
fn a_play_node_gives_the_lengths_of_its_changes() {
    let mut words = play_words(0x1000_0001, 0);
    // Flags, priority, a third length, then the ways in and out.
    let at = words.iter().position(|&word| word == 0x20e7).unwrap();
    words[at + 2..at + 6].copy_from_slice(&[7, 8, 9, 10]);
    let graph = sacs::parse_graph_definitions(&play_graph(3, &words, b"/DGN")).unwrap();
    assert!(matches!(
        graph.transitions[&0x60e2_831a].nodes[&0x1000_0005],
        sacs::Action::Animate { blend: [8, 9], .. }
    ));
}

#[test]
fn null_actor_uses_the_state_owner_but_dangling_actors_are_invalid() {
    let parse = |actor| {
        sacs::parse_graph_definitions(&play_graph(0x103, &play_words(actor, 0), b"/DGN")).unwrap()
    };
    let graph = parse(0);
    assert!(graph.transitions.contains_key(&0x60e2_831a));
    assert_eq!(graph.play_states[&0x60e2_831a][0].actor, None);
    for invalid in [0x1000_0002, 0x1000_0009, u32::MAX] {
        assert!(parse(invalid).transitions.is_empty());
    }
}

#[test]
fn reads_the_clips_an_entry_state_starts() {
    let graph =
        sacs::parse_graph_definitions(&play_graph(0x103, &play_words(0x1000_0001, 0), b"/DGN"))
            .unwrap();
    assert_eq!(
        graph.play_states.get(&0x60e2_831a),
        Some(&vec![sacs::PlayNode {
            clip: oh_dbpf::Tgi {
                type_id: 0x6b20_c4f3,
                group: 0,
                instance: 0x5505_54d6_d614_6e2e,
            },
            actor: Some(0xf94f_d9b6),
            flags: 0x20e7,
        }])
    );
    // Not an entry state, an actor reference to another chunk type, a node
    // with successors or a different tail is not a proven clip start.
    for bytes in [
        play_graph(0x101, &play_words(0x1000_0001, 0), b"/DGN"),
        play_graph(0x103, &play_words(0x1000_0002, 0), b"/DGN"),
        play_graph(0x103, &play_words(0x1000_0001, 1), b"/DGN"),
        play_graph(0x103, &play_words(0x1000_0001, 0), b"/DGX"),
    ] {
        let graph = sacs::parse_graph_definitions(&bytes).unwrap();
        assert!(graph.states.contains(&0x60e2_831a));
        assert!(graph.play_states.is_empty());
    }
}

#[test]
#[ignore = "requires the locally installed JAZZ package"]
fn installed_stuffed_animal_pose_plays_one_clip() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&root).join("Game/Bin/Jazz/JazzData.package"))?;
    let key = oh_dbpf::Tgi {
        type_id: sacs::GRAPH_TYPE,
        group: 0,
        instance: 0xc05b_85f5_33cd_5ba3,
    };
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == key)
        .ok_or("missing installed stuffedanimalcarry graph")?;
    let graph = sacs::parse_graph_definitions(&package.read(entry)?)?;
    let pose = graph
        .play_states
        .get(&0x60e2_831a)
        .ok_or("Pose is not a play state")?;
    assert_eq!(pose.len(), 1);
    assert_eq!(pose[0].clip.instance, 0x5505_54d6_d614_6e2e);
    assert_eq!(pose[0].actor, Some(0xf94f_d9b6));
    Ok(())
}

#[test]
#[ignore = "requires the locally installed JAZZ package"]
fn installed_facial_idle_declares_an_empty_enter_state() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&root).join("Game/Bin/Jazz/JazzData.package"))?;
    let key = oh_dbpf::Tgi {
        type_id: sacs::GRAPH_TYPE,
        group: 0,
        instance: 0xf145_7201_34d0_738e,
    };
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == key)
        .ok_or("missing installed facial_idle graph")?;
    let graph = sacs::parse_graph_definitions(&package.read(entry)?)?;
    assert!(graph.empty_states.contains(&0x8d31_b469));
    let state = &graph.transitions[&0x8d31_b469];
    assert!(state
        .successors
        .iter()
        .all(|name| graph.states.contains(name)));
    assert!(!state.successors.is_empty());
    assert!(graph.transitions.values().any(|state| state
        .nodes
        .values()
        .any(|node| matches!(node, sacs::Action::Animate { clip: None, .. }))));
    Ok(())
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
        let mut graph = play_graph(0x103, &play_words(0x1000_0001, 0), b"/DGN");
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
