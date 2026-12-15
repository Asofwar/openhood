//! Script stopwatches store raw ticks, a running origin and a unit multiplier.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

#[allow(unsafe_code)]
mod host;

const TAG: u32 = 0x1000_0000;
const MAX_INDEX: u32 = 0x00ff_ffff;
// The integer API rounds below the mathematical midpoint at a tie.
const ROUND_BIAS: f64 = 0.49999_f32 as f64;

static STOPWATCHES: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

#[derive(Clone, Copy)]
struct Clock {
    frequency: u64,
    overhead: u64,
}

impl Clock {
    fn unit(self, style: i32, ratio: impl FnOnce() -> Option<f32>) -> Option<f32> {
        let seconds = 1.0 / self.frequency as f64;
        Some(match style {
            1 => ratio()?,
            2 => (seconds * 1e9) as f32,
            3 => (seconds * 1e6) as f32,
            4 => (seconds * 1e3) as f32,
            5 => seconds as f32,
            6 => (seconds * f64::from(1.0_f32 / 60.0)) as f32,
            ..=0 | 7 => 1.0,
            _ => return None,
        })
    }
}

#[derive(Default)]
struct Registry {
    last_index: u32,
    timers: HashMap<u32, Stopwatch>,
}

impl Registry {
    fn insert(&mut self, timer: Stopwatch) -> u32 {
        for _ in 0..MAX_INDEX {
            self.last_index = self.last_index % MAX_INDEX + 1;
            let handle = TAG | self.last_index;
            if let std::collections::hash_map::Entry::Vacant(slot) = self.timers.entry(handle) {
                slot.insert(timer);
                return handle;
            }
        }
        0
    }
}

struct Stopwatch {
    unit: f32,
    overhead: u64,
    cycles: bool,
    accumulated: u64,
    started: Option<u64>,
}

impl Stopwatch {
    fn new(clock: Clock, style: i32, ratio: impl FnOnce() -> Option<f32>) -> Option<Self> {
        Some(Self {
            unit: clock.unit(style, ratio)?,
            overhead: clock.overhead,
            cycles: style == 1,
            accumulated: 0,
            started: None,
        })
    }

    fn now(&self) -> u64 {
        if self.cycles {
            host::cycles()
        } else {
            host::counter()
        }
    }

    fn start(&mut self, now: u64) {
        self.started.get_or_insert(now);
    }

    fn stop(&mut self, now: u64) {
        self.accumulated = self.ticks(now);
        self.started = None;
    }

    fn reset(&mut self) {
        self.accumulated = 0;
        self.started = None;
    }

    fn restart(&mut self, now: u64) {
        self.accumulated = 0;
        self.started = Some(now);
    }

    fn ticks(&self, now: u64) -> u64 {
        let running = self.started.map_or(0, |start| {
            now.wrapping_sub(start).saturating_sub(self.overhead).max(1)
        });
        self.accumulated.wrapping_add(running)
    }

    fn elapsed(&self, now: u64) -> f64 {
        self.ticks(now) as f64 * f64::from(self.unit)
    }

    fn integer(&self, now: u64) -> u32 {
        convert(self.elapsed(now) + ROUND_BIAS) as u32
    }

    // Writing elapsed time replaces the accumulated part. A running interval
    // retains its original start even if the value is set repeatedly.
    fn set(&mut self, value: f64, bias: f64) {
        self.accumulated = convert(value / f64::from(self.unit) + bias);
    }
}

// The signed floating-point conversion truncates and returns the integer
// indefinite value for NaN and overflow. The accumulator is read unsigned.
fn convert(value: f64) -> u64 {
    if (i64::MIN as f64..-(i64::MIN as f64)).contains(&value) {
        value as i64 as u64
    } else {
        i64::MIN as u64
    }
}

fn with_timer<T: Default>(handle: u32, operation: impl FnOnce(&mut Stopwatch) -> T) -> T {
    let Ok(mut registry) = STOPWATCHES.lock() else {
        return T::default();
    };
    registry
        .timers
        .get_mut(&handle)
        .map_or_else(T::default, operation)
}

pub(crate) fn create(style: i32) -> u32 {
    let Some(timer) = host::CLOCK
        .as_ref()
        .and_then(|clock| Stopwatch::new(*clock, style, host::counter_per_cycle))
    else {
        return 0;
    };
    STOPWATCHES
        .lock()
        .map_or(0, |mut registry| registry.insert(timer))
}

pub(crate) fn destroy(handle: u32) {
    if let Ok(mut registry) = STOPWATCHES.lock() {
        registry.timers.remove(&handle);
    }
}

pub(crate) fn start(handle: u32) {
    with_timer(handle, |t| t.start(t.now()));
}
pub(crate) fn stop(handle: u32) {
    with_timer(handle, |t| t.stop(t.now()));
}
pub(crate) fn reset(handle: u32) {
    with_timer(handle, Stopwatch::reset);
}
pub(crate) fn restart(handle: u32) {
    with_timer(handle, |t| t.restart(t.now()));
}
pub(crate) fn elapsed(handle: u32) -> u32 {
    with_timer(handle, |t| t.integer(t.now()))
}
pub(crate) fn elapsed_f32(handle: u32) -> f32 {
    with_timer(handle, |t| t.elapsed(t.now()) as f32)
}
pub(crate) fn set_elapsed(handle: u32, value: u32) {
    with_timer(handle, |t| t.set(f64::from(value), ROUND_BIAS));
}
pub(crate) fn set_elapsed_f32(handle: u32, value: f32) {
    with_timer(handle, |t| t.set(f64::from(value), 0.0));
}
pub(crate) fn is_running(handle: u32) -> i8 {
    with_timer(handle, |t| i8::from(t.started.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timer(style: i32) -> Stopwatch {
        Stopwatch::new(
            Clock {
                frequency: 1_000_000,
                overhead: 2,
            },
            style,
            || Some(0.25),
        )
        .unwrap()
    }

    #[test]
    fn styles_select_their_clock_and_units() {
        for (style, expected) in [
            (0, 1_000_000.),
            (1, 250_000.),
            (2, 1e9),
            (3, 1e6),
            (4, 1e3),
            (5, 1.),
            (6, 1. / 60.),
            (7, 1e6),
            (-1, 1e6),
        ] {
            let mut t = timer(style);
            t.start(100);
            assert_eq!(t.cycles, style == 1);
            assert!((t.elapsed(1_000_102) - expected).abs() <= expected * 1e-6);
        }
        assert!(Stopwatch::new(
            Clock {
                frequency: 1,
                overhead: 0
            },
            8,
            || unreachable!()
        )
        .is_none());
    }

    #[test]
    fn seconds_style_reaches_the_ui_half_second_threshold_between_passes() {
        let mut t = timer(5);
        t.start(100);
        assert!((t.elapsed(499_102) as f32) < 0.5);
        assert_eq!(t.elapsed(500_102) as f32, 0.5);
        assert!(t.elapsed(501_102) as f32 > 0.5);
        assert_eq!(t.integer(500_102), 0);
        assert_eq!(t.integer(501_102), 1);
    }

    #[test]
    fn running_writes_preserve_the_origin_and_stopped_writes_replace_the_total() {
        let mut t = timer(1);
        t.start(20);
        t.start(25);
        t.set(3.4, 0.);
        assert_eq!(t.accumulated, 13);
        assert_eq!(t.elapsed(26), 4.25);
        t.stop(26);
        t.stop(100);
        assert_eq!(t.elapsed(102), 4.25);
        t.set(5., ROUND_BIAS);
        assert_eq!(t.elapsed(103), 5.);
        t.start(110);
        t.stop(111);
        assert_eq!(t.elapsed(140), 5.25);
        t.restart(150);
        assert_eq!(t.elapsed(154), 0.5);
        t.reset();
        assert_eq!(t.elapsed(160), 0.);
        assert_eq!(t.started, None);
        assert_eq!(t.unit, 0.25);
    }

    #[test]
    fn tagged_handles_and_unsigned_conversion_cover_boundary_cases() {
        let mut reg = Registry::default();
        let handle = reg.insert(timer(7));
        assert_eq!(handle >> 24, 0x10);
        assert!(reg.timers.remove(&handle).is_some());
        assert!(!reg.timers.contains_key(&handle));
        assert_ne!(reg.insert(timer(7)), handle);
        assert_eq!(convert(-1.9), u64::MAX);
        assert_eq!(convert(f64::NAN), 1 << 63);
        assert_eq!(convert(f64::INFINITY), 1 << 63);
        let mut t = timer(0);
        t.set(f64::from(u32::MAX), ROUND_BIAS);
        assert_eq!(t.integer(1), u32::MAX);
        t.start(1);
        t.stop(4);
        assert_eq!(t.integer(4), 0);
    }
}
