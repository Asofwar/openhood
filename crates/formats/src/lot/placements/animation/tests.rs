use super::*;

fn push_words(bytes: &mut Vec<u8>, words: impl IntoIterator<Item = u32>) {
    for word in words {
        bytes.extend(word.to_le_bytes());
    }
}

fn typed_controller(bytes: &mut Vec<u8>, tag: u32) {
    push_words(bytes, [1, tag, 1, 0]);
    bytes.push(0);
}

fn actor(bytes: &mut Vec<u8>, version: u32, instance: u32, seconds: f32, mirrored: bool) {
    typed_controller(bytes, 0xb489_fc2c);
    push_words(bytes, [version, 0, types::CLIP, 7, instance, 1, 0, 0, 0, 0]);
    push_words(bytes, [0; 5]);
    push_words(bytes, [seconds.to_bits(), 88f32.to_bits(), 0, 0, 0, 0]);
    // Three flags, the second for a mirrored clip.
    bytes.extend([1, u8::from(mirrored), 1]);
    if version == 3 {
        bytes.push(1);
    }
}

/// Reads one component and checks that writing it returns the same bytes.
fn read<'a>(reader: &mut Reader<'a>) -> AnimationState<'a> {
    let start = reader.remaining();
    let state = AnimationState::read(reader).unwrap();
    let read = &start[..start.len() - reader.remaining().len()];
    assert_eq!(state.to_bytes(), read);
    state
}

/// Priority of each slot and whether it holds a controller.
fn tracks(state: &AnimationState<'_>) -> Vec<(u32, bool)> {
    let tracks = state.tracks.iter().flatten();
    tracks.map(|t| (t.priority, t.root.is_some())).collect()
}

#[test]
fn carries_the_current_clip_time_and_weights_but_not_the_queue() {
    let mut data = vec![1, 0, 1];
    push_words(&mut data, [1, 1, 10_000]);
    typed_controller(&mut data, 0x067c_5cab);
    push_words(&mut data, [1, 0, 1f32.to_bits(), 0.25f32.to_bits()]);
    typed_controller(&mut data, 0x07a1_1ba8);
    push_words(&mut data, [1]);
    actor(&mut data, 2, 4, 2., true);
    push_words(&mut data, [0; 4]);
    actor(&mut data, 3, 5, 0.5, false);
    push_words(&mut data, [0, 0, 0, 0, 1]);
    actor(&mut data, 3, 6, 0., false);
    push_words(&mut data, [0; 4]);

    for end in 0..data.len() {
        assert!(AnimationState::read(&mut Reader::new(&data[..end], "truncated")).is_err());
    }
    let samples = read(&mut Reader::new(&data, "blend")).samples();
    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0].priority, 10_000);
    assert_eq!(
        samples[0].clip,
        Tgi {
            type_id: types::CLIP,
            group: 7,
            instance: 0x1_0000_0004
        }
    );
    assert_eq!(samples[0].seconds, 2.);
    assert_eq!(samples[0].weight, 0.75);
    assert!(samples[0].mirrored);
    assert!(!samples[1].mirrored);
    assert_eq!(samples[1].clip.instance, 0x1_0000_0005);
    assert_eq!(samples[1].seconds, 0.5);
    assert_eq!(samples[1].weight, 0.25);

    let factor = 3 + 12 + 17 + 12;
    data[factor..factor + 4].copy_from_slice(&(-1f32).to_le_bytes());
    let samples = read(&mut Reader::new(&data, "inactive")).samples();
    assert_eq!(samples.len(), 1);
    assert_eq!(
        (samples[0].clip.instance, samples[0].weight),
        (0x1_0000_0005, 1.)
    );
    // The game takes a share that is not a number for no transition.
    data[factor..factor + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    let state = AnimationState::parse(&data).unwrap();
    assert_eq!(state.samples().len(), 1);
}

#[test]
fn reads_wrapped_and_linked_controllers_without_consuming_the_next_component() {
    let mut data = vec![0, 0, 1]; // Key and present flag.
    push_words(&mut data, [1, 1, 3]);
    typed_controller(&mut data, 0x067c_5cab);
    push_words(&mut data, [1, 0, 0, 0]);
    typed_controller(&mut data, 0x07a1_1ba8);
    push_words(&mut data, [1, 1, 0]); // Wrapper version and a null nested controller.
    push_words(&mut data, [0; 4]); // First link trailer.
    typed_controller(&mut data, 0x0664_fb68);
    push_words(&mut data, [1, 0, 0, 0, 0]);
    push_words(&mut data, [1]); // One additional link.
    typed_controller(&mut data, 0x060c_aeef);
    push_words(&mut data, [1, 1, 0, 0, 0, 0]);

    for end in 0..data.len() {
        let mut truncated = Reader::new(&data[..end], "test truncated animation");
        assert!(
            AnimationState::read(&mut truncated).is_err(),
            "prefix {end}"
        );
    }
    data.push(0xff);
    let mut reader = Reader::new(&data, "test animation");
    assert_eq!(tracks(&read(&mut reader)), [(3, true)]);
    assert_eq!(reader.remaining(), [0xff]);
}

#[test]
fn reads_a_controller_played_at_another_speed() {
    let mut data = vec![0, 0, 1];
    push_words(&mut data, [1, 1, 10_000]);
    typed_controller(&mut data, 0x075e_3ecb);
    push_words(&mut data, [1]);
    let nested = data.len();
    actor(&mut data, 3, 4, 2., false);
    let tail = data.len();
    push_words(&mut data, [1.5f32.to_bits(), 3f32.to_bits()]); // Speed and scaled length.

    for end in 0..data.len() {
        assert!(AnimationState::read(&mut Reader::new(&data[..end], "truncated")).is_err());
    }
    data.push(0xff);
    let mut reader = Reader::new(&data, "test scaled animation");
    let component = read(&mut reader);
    assert_eq!(tracks(&component), [(10_000, true)]);
    // The nested controller keeps the time of the clip itself.
    assert_eq!(component.samples().len(), 1);
    assert_eq!(component.samples()[0].seconds, 2.);
    assert_eq!(reader.remaining(), [0xff]);

    // A held pose has speed zero, so its length is infinite.
    let mut held = data.clone();
    held[tail..tail + 4].copy_from_slice(&0f32.to_le_bytes());
    held[tail + 4..tail + 8].copy_from_slice(&f32::INFINITY.to_le_bytes());
    let mut reader = Reader::new(&held, "test held pose");
    assert_eq!(read(&mut reader).samples()[0].seconds, 2.);
    assert_eq!(reader.remaining(), [0xff]);

    // The game never saves a scaled controller without a nested one.
    data.splice(nested..tail, [1, 0, 0, 0, 0, 0, 0, 0]);
    assert!(AnimationState::read(&mut Reader::new(&data, "test empty scale")).is_err());
}

#[test]
fn consumes_counted_actor_data_and_flagged_parameter_records() {
    let mut data = vec![0, 0, 1];
    push_words(&mut data, [1, 1, 3]);
    typed_controller(&mut data, 0xb489_fc2c);
    push_words(&mut data, [3, 1]);
    data.extend([0; 32]); // Resource keys.
    push_words(&mut data, [0, 1, 1, 0, 0, 1]);
    data.extend([0; 20]); // One actor value.
    push_words(&mut data, [2, 0, 0, 0, 1]); // Two parameters, the first in mode zero.
    data.extend([0; 16]);
    push_words(&mut data, [1, 0, 0, 1, 0]); // Optional section with extended word.
    data.extend([0; 66 + 28]);
    data.push(0xff);

    let mut reader = Reader::new(&data, "test animation actor controller");
    assert_eq!(tracks(&read(&mut reader)), [(3, true)]);
    assert_eq!(reader.remaining(), [0xff]);
}

#[test]
fn reports_a_null_root_controller_as_an_empty_track() {
    let mut data = vec![7, 0, 1];
    push_words(&mut data, [1, 2, 10_000, 1, 0, 5]);
    typed_controller(&mut data, 0x0664_fb68);
    push_words(&mut data, [1]);
    data.push(0xff);
    let mut reader = Reader::new(&data, "test null animation track");
    let state = read(&mut reader);
    assert_eq!((state.rig, state.samples().len()), (7, 0));
    assert_eq!(tracks(&state), [(10_000, false), (5, true)]);
    assert_eq!(reader.remaining(), [0xff]);
}

#[test]
fn reads_an_animator_without_saved_controller_slots() {
    let mut reader = Reader::new(&[0x34, 0x12, 0, 0xff], "test static animator");
    let state = read(&mut reader);
    assert_eq!((state.rig, state.tracks), (0x1234, None));
    assert_eq!(reader.remaining(), [0xff]);
}
