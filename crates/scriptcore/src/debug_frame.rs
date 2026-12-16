//! The world overlay is collected once per displayed frame, before UI composition.
use std::ffi::c_void;

/// Endpoints in world coordinates and a packed managed ARGB value.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebugLineV1 {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub color: u32,
}

/// The sink borrows the context only for the duration of the visit.
pub type DebugSinkV1 = extern "system" fn(*mut c_void, DebugLineV1);
pub type VisitDebugFrameV1 = extern "system" fn(DebugSinkV1, *mut c_void);
pub const VISIT_DEBUG_FRAME_V1: &[u8] = b"oh_visit_debug_frame_v1\0";

#[cfg(native_stubs)]
pub(crate) use commands::{circle, line, remove, set_active};

#[cfg(any(native_stubs, test))]
mod commands {
    use super::*;
    #[cfg(native_stubs)]
    use std::sync::{Mutex, MutexGuard};
    use std::time::Instant;

    #[derive(Clone, Copy)]
    enum Shape {
        Line(DebugLineV1),
        Circle([f32; 3], f32, u32),
    }

    impl Shape {
        fn visit(self, mut emit: impl FnMut(DebugLineV1)) {
            match self {
                Self::Line(line) => emit(line),
                Self::Circle([x, y, z], radius, color) => {
                    const STEPS: u32 = 16;
                    let first = [x, y, z + radius];
                    let mut start = first;
                    for step in 1..=STEPS {
                        let end = if step == STEPS {
                            first
                        } else {
                            let angle = std::f32::consts::TAU * step as f32 / STEPS as f32;
                            let (s, c) = angle.sin_cos();
                            [x + radius * s, y, z + radius * c]
                        };
                        emit(DebugLineV1 { start, end, color });
                        start = end;
                    }
                }
            }
        }
    }

    struct Command {
        id: u64,
        shape: Shape,
        start: Instant,
        seconds: f32,
    }

    impl Command {
        fn active(&self, now: Instant) -> bool {
            self.id != 0 && now.saturating_duration_since(self.start).as_secs_f32() < self.seconds
        }
    }

    #[derive(Default)]
    struct Overlay {
        active: bool,
        serial: u64,
        commands: Vec<Command>,
    }

    impl Overlay {
        fn submit(&mut self, shape: Shape, duration: Option<f32>, now: Instant) -> u64 {
            if !self.active || duration.is_some_and(|value| !value.is_finite()) {
                return 0;
            }
            let id = if duration.is_some() {
                self.serial = self.serial.wrapping_add(1).max(1);
                self.serial
            } else {
                0
            };
            self.commands.push(Command {
                id,
                shape,
                start: now,
                seconds: duration.unwrap_or_default(),
            });
            id
        }

        fn remove(&mut self, id: u64, now: Instant) -> bool {
            let Some(i) = self.commands.iter().position(|c| id != 0 && c.id == id) else {
                return false;
            };
            let cmd = self.commands.remove(i);
            cmd.seconds <= 0.0 || cmd.active(now)
        }

        fn frame(&mut self, now: Instant) -> Vec<Shape> {
            let mut shapes = Vec::with_capacity(self.commands.len());
            self.commands.retain(|cmd| {
                let keep = cmd.active(now);
                if keep || cmd.seconds <= 0.0 {
                    shapes.push(cmd.shape);
                }
                keep
            });
            shapes
        }
    }

    #[cfg(native_stubs)]
    fn overlay() -> MutexGuard<'static, Overlay> {
        static OVERLAY: std::sync::LazyLock<Mutex<Overlay>> =
            std::sync::LazyLock::new(Default::default);
        OVERLAY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(native_stubs)]
    pub(crate) fn set_active(active: bool) {
        let mut overlay = overlay();
        overlay.commands.clear();
        overlay.active = active;
    }

    #[cfg(native_stubs)]
    pub(crate) fn line(start: [f32; 3], end: [f32; 3], color: u32, duration: Option<f32>) -> u64 {
        if !start.into_iter().chain(end).all(f32::is_finite) {
            return 0;
        }
        overlay().submit(
            Shape::Line(DebugLineV1 { start, end, color }),
            duration,
            Instant::now(),
        )
    }

    #[cfg(native_stubs)]
    pub(crate) fn circle(center: [f32; 3], radius: f32, color: u32, duration: Option<f32>) -> u64 {
        if !center.into_iter().all(f32::is_finite) || !radius.is_finite() {
            return 0;
        }
        overlay().submit(
            Shape::Circle(center, radius, color),
            duration,
            Instant::now(),
        )
    }

    #[cfg(native_stubs)]
    pub(crate) fn remove(id: u64) -> i8 {
        i8::from(overlay().remove(id, Instant::now()))
    }

    #[cfg(native_stubs)]
    #[allow(unsafe_code)]
    #[no_mangle]
    pub extern "system" fn oh_visit_debug_frame_v1(sink: DebugSinkV1, context: *mut c_void) {
        let shapes = overlay().frame(Instant::now());
        for shape in shapes {
            shape.visit(|segment| sink(context, segment));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::Duration;

        #[test]
        fn frames_consume_immediate_commands_and_expire_or_cancel_timed_commands() {
            let mut queue = Overlay::default();
            let now = Instant::now();
            let shape = Shape::Line(DebugLineV1 {
                start: [1.; 3],
                end: [2.; 3],
                color: 42,
            });
            assert_eq!(queue.submit(shape, Some(1.), now), 0);
            queue.active = true;
            queue.serial = u64::from(u32::MAX);
            queue.submit(shape, None, now);
            let id = queue.submit(shape, Some(2.), now);
            let next = queue.submit(shape, Some(3.), now);
            assert_eq!(id, 1 << 32);
            assert_ne!(next, id);
            assert!(!queue.remove(0, now));
            assert_eq!(queue.frame(now).len(), 3);
            assert_eq!(queue.frame(now).len(), 2);
            assert!(queue.remove(next, now));
            assert!(!queue.remove(next, now));
            assert!(queue.frame(now + Duration::from_secs(2)).is_empty());
            assert!(!queue.remove(id, now));
        }

        #[test]
        fn circle_is_a_closed_horizontal_ring() {
            let mut lines = Vec::new();
            Shape::Circle([3., 4., 5.], 2., 0x7f010203).visit(|line| lines.push(line));
            assert_eq!(lines.len(), 16);
            for (i, line) in lines.iter().enumerate() {
                assert_eq!(line.end, lines[(i + 1) % lines.len()].start);
                assert_eq!(line.color, 0x7f010203);
                let [x, y, z] = line.start;
                assert_eq!(y, 4.);
                assert!(((x - 3.).hypot(z - 5.) - 2.).abs() < 1e-5);
            }
        }
    }
}
