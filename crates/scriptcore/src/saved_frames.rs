use std::sync::RwLock;

type Producer = extern "system" fn(u64) -> u64;

static SAVED_FRAME_PRODUCER: RwLock<Option<Producer>> = RwLock::new(None);

pub(crate) fn has_frame_producer() -> bool {
    SAVED_FRAME_PRODUCER
        .read()
        .is_ok_and(|active| active.is_some())
}

/// Registers one application producer. Unregister waits for in-flight callbacks.
#[no_mangle]
pub extern "system" fn oh_saved_set_frame_producer(producer: Option<Producer>) -> i32 {
    let Ok(mut active) = SAVED_FRAME_PRODUCER.write() else {
        return 0;
    };
    if producer.is_some() && active.is_some() {
        return 0;
    }
    *active = producer;
    1
}

/// Returns the completed frame number for this saved lot, or zero on failure.
#[no_mangle]
pub extern "system" fn oh_saved_produce_frame(lot_id: u64) -> u64 {
    if lot_id == 0 {
        return 0;
    }
    SAVED_FRAME_PRODUCER
        .read()
        .ok()
        .and_then(|active| active.as_ref().map(|produce| produce(lot_id)))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "system" fn producer(lot_id: u64) -> u64 {
        lot_id
    }

    #[test]
    fn saved_frame_requests_reach_only_the_registered_producer() {
        assert!(!has_frame_producer());
        assert_eq!(oh_saved_produce_frame(17), 0);
        assert_eq!(oh_saved_set_frame_producer(Some(producer)), 1);
        assert!(has_frame_producer());
        assert_eq!(oh_saved_set_frame_producer(Some(producer)), 0);
        assert_eq!(oh_saved_produce_frame(0), 0);
        assert_eq!(oh_saved_produce_frame(17), 17);
        assert_eq!(oh_saved_set_frame_producer(None), 1);
        assert!(!has_frame_producer());
        assert_eq!(oh_saved_produce_frame(17), 0);
    }
}
