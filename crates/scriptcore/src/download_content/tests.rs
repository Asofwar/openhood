use super::*;

#[test]
fn sim_saved_registration_replaces_and_clears_the_previous_delegate() {
    let mut one = 1u8;
    let mut two = 2u8;
    for callback in [
        std::ptr::from_mut(&mut one).cast(),
        std::ptr::from_mut(&mut two).cast(),
        std::ptr::null_mut(),
    ] {
        set_sim_saved_callback(callback);
        assert_eq!(SIM_SAVED_CALLBACK.load(Ordering::Acquire), callback);
    }
}

#[test]
fn measured_objects_and_descriptions_share_one_stream_and_skip_occupied_ids() {
    let first = Source::measured();
    let replay = Source::measured();
    let start = first.object_guid(|_| false).unwrap();
    assert_eq!(start, 0xf000_0000_0000_0010);
    assert_eq!(replay.next(), Some(start));
    let occupied = first.next().unwrap();
    assert_eq!(occupied, start + 16);
    assert_eq!(replay.object_guid(|id| id == occupied), first.next());
    assert_eq!(replay.next(), first.object_guid(|_| false));
    let exhausted = Source::Measured(AtomicU64::new(u64::MAX - 15));
    assert_eq!(exhausted.next(), None);
    assert_eq!(exhausted.object_guid(|_| false), None);
}

#[test]
fn measured_ids_go_on_after_those_of_a_save() {
    let source = Source::measured();
    source.continue_after([0x6c11_001a_0000_0010, 0xffff_0000_0000_0010]);
    assert_eq!(source.next(), Some(0xf000_0000_0000_0010));
    let saved = [0xf000_0000_0001_3e10, 0xf000_0000_0000_0020];
    source.continue_after(saved);
    let next = source.next().unwrap();
    assert_eq!(next, 0xf000_0000_0010_0000);
    // An older save does not turn the counter back.
    source.continue_after([saved[1]]);
    assert_eq!(source.next(), Some(next + 16));
}

#[test]
fn measured_workers_never_reissue_a_counter_value() {
    let source = Source::measured();
    let mut results = std::thread::scope(|scope| {
        let workers = (0..4)
            .map(|_| scope.spawn(|| (0..256).map(|_| source.next().unwrap()).collect::<Vec<_>>()))
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect::<Vec<_>>()
    });
    results.sort_unstable();
    assert_eq!(results.len(), 1024);
    assert!(results.windows(2).all(|pair| pair[1] == pair[0] + 16));
}

#[test]
fn clock_uses_centiseconds_since_2006_and_wraps_after_36_bits() {
    let clock = Clock::new(EPOCH_FILETIME + 199_999, 100, 3, 2000);
    assert_eq!(clock.tick(100), 1);
    assert_eq!(clock.tick(122), 1); // 9.5 ms rounds down.
    assert_eq!(clock.tick(123), 2);
    assert_eq!(clock.tick(143), 3);
    let wrap = Clock::new(EPOCH_FILETIME + TICK_MASK * 100_000, 0, 0, 1000);
    assert_eq!(wrap.tick(1), TICK_MASK);
    assert_eq!(wrap.tick(10), 0);
}

#[test]
fn stamp_and_counter_leave_the_low_nibble_clear_and_ignore_forward_jumps() {
    let mut sequence = Sequence::new(71);
    let synthetic = 0x8001;
    let first = sequence.advance(71, synthetic).unwrap();
    assert_eq!(first & 15, 0);
    assert_eq!((first >> 4) & TICK_MASK, 71);
    assert_eq!((first >> 40) & 255, 1);
    assert_eq!(first >> 48, u64::from(synthetic));
    let second = sequence.advance(90, synthetic).unwrap();
    assert_eq!((second >> 4) & TICK_MASK, 72);
    assert_eq!((second >> 40) & 255, 0);
    assert_eq!(sequence.advance(90, synthetic), Some(second + 16));
    let wrapped = sequence.advance(0, synthetic).unwrap();
    assert_eq!((wrapped >> 4) & TICK_MASK, 0);
}

#[test]
fn only_an_immediate_duplicate_causes_a_retry_at_counter_saturation() {
    let mut sequence = Sequence::new(4);
    let start = sequence.advance(5, 0).unwrap();
    for i in 1..=255 {
        let next = sequence.advance(5, 0).unwrap();
        assert_eq!((next >> 40) & 255, i);
    }
    assert_eq!(sequence.advance(5, 0), Some(start));
    assert_eq!(sequence.advance(5, 0), None);
    assert_eq!(sequence.advance(6, 0), Some(start + 16));
}

#[test]
fn unavailable_local_status_uses_the_high_product_of_an_independent_random_word() {
    assert_eq!(machine_tag(|_, _| false, || 1), 54_261);
    assert_eq!(machine_tag(|_, _| false, || 0x1234_5678), 23_160);
    let mut requests = 0;
    let tag = machine_tag(
        |query, out| {
            requests += 1;
            if matches!(query, LocalQuery::Numbers) {
                out[..3].copy_from_slice(&[2, 1, 2]);
            }
            true
        },
        || 1,
    );
    assert_eq!(requests, 2);
    assert_eq!(tag, 54_261);
}

#[test]
fn local_tag_uses_six_synthetic_bytes_from_the_first_successful_status() {
    let result = machine_tag(
        |query, out| {
            match query {
                LocalQuery::Numbers => out[..4].copy_from_slice(&[3, 1, 7, 9]),
                LocalQuery::Status(1) => return false,
                LocalQuery::Status(7) => out[..7].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7]),
                LocalQuery::Status(_) => panic!("unexpected extra status query"),
            }
            true
        },
        || panic!("no random seed required"),
    );
    assert_eq!(result, 0x2245);
}
