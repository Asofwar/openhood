//! Host registration for the managed world's routing event delegate.

use std::sync::OnceLock;

type Callback = extern "system" fn(
    u64,
    u64,
    u32,
    f32,
    f32,
    f32,
    f32,
    f32,
    f32,
    f32,
    f32,
    f32,
    f32,
    f32,
    u32,
    u32,
) -> i32;

static EVENT: OnceLock<Callback> = OnceLock::new();

/// The managed host keeps the delegate rooted for the duration of the load.
#[no_mangle]
pub extern "system" fn oh_save_enable_route_event(callback: Option<Callback>) -> i32 {
    i32::from(callback.is_some_and(|delegate| EVENT.set(delegate).is_ok()))
}

use crate::route_plan::Unsupported;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Event {
    pub(crate) follower: u64,
    pub(crate) kind: u32,
    pub(crate) position: [f32; 3],
    pub(crate) direction: [f32; 3],
    pub(crate) travelled: f32,
    pub(crate) remaining: f32,
    pub(crate) data: [u32; 2],
}

impl Event {
    pub(crate) fn deliver(self) -> Result<(), Unsupported> {
        self.send(EVENT.get().copied())
    }

    fn send(self, callback: Option<Callback>) -> Result<(), Unsupported> {
        let [x, y, z] = self.position;
        let [dx, dy, dz] = self.direction;
        let [first, second] = self.data;
        // These notices have no separate source object or source point.
        let status = callback.ok_or(Unsupported)?(
            self.follower,
            0,
            self.kind,
            x,
            y,
            z,
            0.,
            0.,
            0.,
            dx,
            dy,
            dz,
            self.travelled,
            self.remaining,
            first,
            second,
        );
        // A false result is still a dispatched event. Only the transport can fail.
        match status {
            0 | 1 => Ok(()),
            _ => Err(Unsupported),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_rejects_an_empty_delegate_without_consuming_the_slot() {
        assert_eq!(oh_save_enable_route_event(None), 0);
    }

    #[test]
    fn a_false_answer_is_distinct_from_failure_to_deliver_the_event() {
        extern "system" fn receive(
            object: u64,
            source: u64,
            kind: u32,
            x: f32,
            y: f32,
            z: f32,
            sx: f32,
            sy: f32,
            sz: f32,
            dx: f32,
            dy: f32,
            dz: f32,
            travelled: f32,
            remaining: f32,
            data0: u32,
            data1: u32,
        ) -> i32 {
            if object == u64::MAX
                && source == 0
                && kind == 4
                && [x, y, z, sx, sy, sz, dx, dy, dz] == [1., 2., 3., 0., 0., 0., -1., 0., 0.]
                && [travelled, remaining] == [42., 15.]
                && data0 == u32::MAX
            {
                data1 as i32
            } else {
                -1
            }
        }
        let mut e = Event {
            follower: u64::MAX,
            kind: 4,
            position: [1., 2., 3.],
            direction: [-1., 0., 0.],
            travelled: 42.,
            remaining: 15.,
            data: [u32::MAX, 0],
        };
        assert_eq!(e.send(None), Err(Unsupported));
        assert_eq!(e.send(Some(receive)), Ok(()));
        e.data[1] = 1;
        assert_eq!(e.send(Some(receive)), Ok(()));
        e.data[1] = u32::MAX;
        assert_eq!(e.send(Some(receive)), Err(Unsupported));
    }
}
