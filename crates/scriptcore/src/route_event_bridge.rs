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

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Event {
    pub(crate) follower: u64,
    pub(crate) kind: u16,
    pub(crate) object: u64,
    pub(crate) source: [f32; 3],
    pub(crate) position: [f32; 3],
    pub(crate) direction: [f32; 3],
    pub(crate) travelled: f32,
    pub(crate) remaining: f32,
    pub(crate) data: [u32; 2],
}

/// # Safety
/// Each non-null destination must accept a float. Managed byrefs may alias.
pub(crate) unsafe fn write_coordinates(
    value: Option<[f32; 3]>,
    out: [*mut core::ffi::c_void; 3],
) -> u32 {
    let Some(value) = value else { return 0 };
    if out.iter().any(|p| p.is_null()) {
        return 0;
    }
    for (ptr, coordinate) in out.into_iter().zip(value) {
        // SAFETY: the caller supplies three writable outputs, written in XYZ order.
        unsafe { ptr.cast::<f32>().write_unaligned(coordinate) };
    }
    1
}

impl Event {
    pub(crate) fn deliver(self) -> Result<(), Unsupported> {
        self.send(EVENT.get().copied())
    }

    fn send(self, callback: Option<Callback>) -> Result<(), Unsupported> {
        let [x, y, z] = self.position;
        let [dx, dy, dz] = self.direction;
        let [first, second] = self.data;
        let [sx, sy, sz] = self.source;
        let status = callback.ok_or(Unsupported)?(
            self.follower,
            self.object,
            u32::from(self.kind),
            x,
            y,
            z,
            sx,
            sy,
            sz,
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

type OffPath = extern "system" fn(u64);

static OFF_PATH: OnceLock<OffPath> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_save_enable_route_off_path(callback: Option<OffPath>) -> i32 {
    i32::from(callback.is_some_and(|delegate| OFF_PATH.set(delegate).is_ok()))
}

/// Actor, target object, position and rotation, two lists of objects to ignore
/// and whether the body is tested as a whole. Zero forbids the movement.
type TurnQuery =
    extern "system" fn(u64, u64, &[f32; 7], *const u64, u32, *const u64, u32, u32) -> i32;

static TURN: OnceLock<TurnQuery> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_save_enable_route_turn(callback: Option<TurnQuery>) -> i32 {
    i32::from(callback.is_some_and(|delegate| TURN.set(delegate).is_ok()))
}

/// A world event whose handler decides how the route goes on. No reader or
/// payload borrow may be held while it is asked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Question {
    /// World event 58 with an empty obstacle list and a forced replan.
    OffPath { follower: u64 },
    /// World event 60 before the last turn or step of a quadruped.
    Turn {
        follower: u64,
        target: u64,
        position: [f32; 3],
        rotation: [f32; 4],
        /// Objects ignored by the route, then by its final turn.
        ignored: [Vec<u64>; 2],
        whole: bool,
    },
}

impl Question {
    /// Without a handler nothing is forbidden.
    pub(crate) fn ask(&self) -> bool {
        #[cfg(test)]
        if let Some(allowed) = tests::answer(self) {
            return allowed;
        }
        match self {
            Self::OffPath { follower } => {
                if let Some(send) = OFF_PATH.get() {
                    send(*follower);
                }
                true
            }
            Self::Turn {
                follower,
                target,
                position: [x, y, z],
                rotation: [qx, qy, qz, qw],
                ignored: [route, turn],
                whole,
            } => TURN.get().map_or(true, |query| {
                let pose = [*x, *y, *z, *qx, *qy, *qz, *qw];
                query(
                    *follower,
                    *target,
                    &pose,
                    route.as_ptr(),
                    route.len() as u32,
                    turn.as_ptr(),
                    turn.len() as u32,
                    u32::from(*whole),
                ) != 0
            }),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    type Handler = Box<dyn FnMut(&Question) -> bool>;

    thread_local! {
        static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
    }

    /// Stand in for the scripts until the returned handler is replaced.
    pub(crate) fn handle(handler: Option<Handler>) {
        HANDLER.with(|slot| *slot.borrow_mut() = handler);
    }

    pub(super) fn answer(question: &Question) -> Option<bool> {
        HANDLER.with(|slot| slot.borrow_mut().as_mut().map(|handler| handler(question)))
    }

    #[test]
    fn missing_and_aliased_event_vectors_follow_the_output_contract() {
        let mut out = 19.5_f32;
        let ptr = std::ptr::addr_of_mut!(out).cast();
        // SAFETY: all three writes target the same live float in sequence.
        unsafe {
            assert_eq!(write_coordinates(None, [ptr; 3]), 0);
            assert_eq!(out, 19.5);
            assert_eq!(write_coordinates(Some([5., 6., 7.]), [ptr; 3]), 1);
            assert_eq!(out, 7.);
        }
    }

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
            source: [0.; 3],
            object: 0,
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
