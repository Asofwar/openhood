//! Public argument handles belong to the mounted route manager. The world
//! delegate receives its arguments by value, independently of these handles.
use super::super::{Readers, READERS, READER_SLOT_MASK};
use crate::route_event_bridge::Event;
use std::collections::BTreeMap;

const TAG: u32 = 0x26 << 24;

#[derive(Default)]
pub(super) struct Arguments(BTreeMap<u32, Event>);

impl Arguments {
    fn register(&mut self, serial: &mut u32, event: Event) -> u32 {
        let Some(next) = serial.checked_add(1).filter(|id| *id <= READER_SLOT_MASK) else {
            return 0;
        };
        *serial = next;
        let handle = TAG | next;
        self.0.insert(handle, event);
        handle
    }
}

pub(crate) fn create() -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Readers {
        active,
        last_object_slot,
        ..
    } = &mut *readers;
    let Some(reader) = active.as_mut() else {
        return 0;
    };
    reader
        .routes
        .events
        .register(last_object_slot, Event::default())
}

pub(crate) fn destroy(handle: u32) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.routes.events.0.remove(&handle);
        }
    }
}

pub(crate) fn lookup(handle: u32) -> Option<Event> {
    READERS
        .lock()
        .ok()?
        .active
        .as_ref()?
        .routes
        .events
        .0
        .get(&handle)
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_snapshots_and_do_not_alias_routes_or_later_events() {
        let mut table = Arguments::default();
        let mut serial = 17;
        let notice = Event {
            follower: 77,
            kind: u16::MAX,
            object: u64::MAX,
            position: [11., 12., 13.],
            source: [21., 22., 23.],
            direction: [0., 0., -1.],
            travelled: 3.75,
            remaining: 15.5,
            data: [18, 72],
        };
        let a = table.register(&mut serial, notice);
        let b = table.register(&mut serial, Event::default());
        assert_eq!(a, TAG | 18);
        assert_eq!(b, TAG | 19);
        table.0.remove(&0x2500_0012);
        assert_eq!(table.0.get(&a), Some(&notice));
        assert_eq!(table.0.get(&0x2700_0012), None);
        table.0.remove(&a);
        table.0.remove(&a);
        assert_eq!(table.0.get(&a), None);
        assert_eq!(table.0.get(&b), Some(&Event::default()));
        serial = READER_SLOT_MASK;
        assert_eq!(table.register(&mut serial, notice), 0);
        assert_eq!(serial, READER_SLOT_MASK);
    }
}
