use std::sync::RwLock;

type Producer = extern "system" fn(u64) -> u64;
type TimedProducer = extern "system" fn(u64, f32) -> u64;

enum FrameProducer {
    Original(Producer),
    Timed(TimedProducer),
}

static SAVED_FRAME_PRODUCER: RwLock<Option<FrameProducer>> = RwLock::new(None);

pub(crate) fn has_frame_producer() -> bool {
    SAVED_FRAME_PRODUCER
        .read()
        .is_ok_and(|active| active.is_some())
}

/// Reports whether the application can receive saved-world frame requests.
#[no_mangle]
pub extern "system" fn oh_saved_has_frame_producer() -> i32 {
    i32::from(has_frame_producer())
}

fn register(producer: Option<FrameProducer>) -> i32 {
    let Ok(mut active) = SAVED_FRAME_PRODUCER.write() else {
        return 0;
    };
    if producer.is_some() && active.is_some() {
        return 0;
    }
    #[cfg(native_stubs)]
    if active.is_some() != producer.is_some() {
        crate::runtime_stats::frame_owner(producer.is_some());
        crate::debug_frame::set_active(producer.is_some());
        crate::mood::set_active(producer.is_some());
    }
    *active = producer;
    1
}

/// Registers one application producer. Unregister waits for in-flight callbacks.
#[no_mangle]
pub extern "system" fn oh_saved_set_frame_producer(producer: Option<Producer>) -> i32 {
    register(producer.map(FrameProducer::Original))
}

/// Registers a producer that accepts seconds since midnight from the game's clock.
/// Untimed requests deliver NaN so diagnostic frames do not invent a clock pose.
#[no_mangle]
pub extern "system" fn oh_saved_set_timed_frame_producer(producer: Option<TimedProducer>) -> i32 {
    register(producer.map(FrameProducer::Timed))
}

fn produce_frame(lot_id: u64, world_seconds: Option<f32>) -> u64 {
    if lot_id == 0 {
        return 0;
    }
    let Ok(active) = SAVED_FRAME_PRODUCER.read() else {
        return 0;
    };
    #[cfg(native_stubs)]
    if active.is_some() {
        crate::mood::process_device_changes();
    }
    match active.as_ref() {
        Some(FrameProducer::Original(produce)) => produce(lot_id),
        Some(FrameProducer::Timed(produce)) => produce(lot_id, world_seconds.unwrap_or(f32::NAN)),
        None => 0,
    }
}

/// Returns the completed frame number for this saved lot, or zero on failure.
#[no_mangle]
pub extern "system" fn oh_saved_produce_frame(lot_id: u64) -> u64 {
    produce_frame(lot_id, None)
}

#[no_mangle]
pub extern "system" fn oh_saved_produce_timed_frame(lot_id: u64, world_seconds: f32) -> u64 {
    #[cfg(all(native_stubs, feature = "tracy"))]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_saved_produce_timed_frame");
    if !world_seconds.is_finite() || world_seconds.abs() >= 86_400.0 {
        return 0;
    }
    #[cfg(native_stubs)]
    if lot_id != 0 && has_frame_producer() {
        crate::windows::advance_ui_frame();
    }
    produce_frame(lot_id, Some(world_seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "system" fn producer(lot_id: u64) -> u64 {
        lot_id
    }

    #[test]
    fn saved_frame_requests_reach_only_the_registered_producer() {
        assert_eq!(oh_saved_has_frame_producer(), 0);
        assert_eq!(oh_saved_produce_frame(17), 0);
        assert_eq!(oh_saved_set_frame_producer(Some(producer)), 1);
        #[cfg(native_stubs)]
        let reports = {
            let reports = crate::mood::reports();
            crate::mood::update(true, [1., 0., 0.], -85);
            crate::mood::update(false, [-1.; 3], 0);
            reports
        };
        assert_eq!(oh_saved_has_frame_producer(), 1);
        assert_eq!(oh_saved_set_frame_producer(Some(producer)), 0);
        assert_eq!(oh_saved_produce_frame(0), 0);
        assert_eq!(oh_saved_produce_frame(17), 17);
        assert_eq!(oh_saved_set_frame_producer(None), 1);
        #[cfg(native_stubs)]
        assert_eq!(
            *reports.lock().unwrap(),
            [
                [0x91, 0, 2, 0xb8, 0],
                [0x91, 191, 1, 0xb8, 0],
                [0x91, 0, 1, 0xb8, 0],
                [0x91, 128, 0, 0xb8, 0],
            ]
        );
        assert_eq!(oh_saved_has_frame_producer(), 0);
        assert_eq!(oh_saved_produce_frame(17), 0);
        extern "system" fn timed(_: u64, seconds: f32) -> u64 {
            u64::from(seconds.to_bits())
        }
        assert_eq!(oh_saved_set_timed_frame_producer(Some(timed)), 1);
        assert_eq!(
            oh_saved_produce_timed_frame(17, 17_000.),
            u64::from(17_000f32.to_bits())
        );
        assert_eq!(
            oh_saved_produce_timed_frame(17, -1.6),
            u64::from((-1.6f32).to_bits())
        );
        assert_eq!(oh_saved_produce_timed_frame(17, f32::NAN), 0);
        assert_eq!(oh_saved_produce_timed_frame(17, 86_400.), 0);
        assert!(f32::from_bits(oh_saved_produce_frame(17) as u32).is_nan());
        assert_eq!(oh_saved_set_timed_frame_producer(None), 1);
    }
}
