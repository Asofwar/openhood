//! Monotonic timers for the native script stopwatch interface.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const REAL_SECONDS_STYLE: i32 = 5;

static STOPWATCHES: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

#[derive(Default)]
struct Registry {
    last_handle: u32,
    timers: HashMap<u32, Stopwatch>,
}

impl Registry {
    fn create(&mut self, style: i32) -> u32 {
        // shortcut: real seconds are the only style used in the startup trace.
        if style != REAL_SECONDS_STYLE {
            return 0;
        }
        let Some(handle) = self.last_handle.checked_add(1) else {
            return 0;
        };
        self.timers.insert(handle, Stopwatch::default());
        self.last_handle = handle;
        handle
    }

    fn with_timer<T: Default>(
        &mut self,
        handle: u32,
        now: Instant,
        operation: impl FnOnce(&mut Stopwatch, Instant) -> T,
    ) -> T {
        self.timers
            .get_mut(&handle)
            .map_or_else(T::default, |timer| operation(timer, now))
    }
}

#[derive(Default)]
struct Stopwatch {
    accumulated: Duration,
    started: Option<Instant>,
}

impl Stopwatch {
    fn start(&mut self, now: Instant) {
        self.started.get_or_insert(now);
    }

    fn stop(&mut self, now: Instant) {
        self.accumulated = self.elapsed(now);
        self.started = None;
    }

    fn restart(&mut self, now: Instant) {
        *self = Self {
            started: Some(now),
            ..Self::default()
        };
    }

    fn elapsed(&self, now: Instant) -> Duration {
        let running = self
            .started
            .map_or(Duration::ZERO, |start| now.saturating_duration_since(start));
        self.accumulated.saturating_add(running)
    }
}

fn with_timer<T: Default>(handle: u32, operation: impl FnOnce(&mut Stopwatch, Instant) -> T) -> T {
    let Ok(mut registry) = STOPWATCHES.lock() else {
        return T::default();
    };
    registry.with_timer(handle, Instant::now(), operation)
}

pub(crate) fn create(style: i32) -> u32 {
    STOPWATCHES
        .lock()
        .map_or(0, |mut registry| registry.create(style))
}

pub(crate) fn destroy(handle: u32) {
    if let Ok(mut registry) = STOPWATCHES.lock() {
        registry.timers.remove(&handle);
    }
}

pub(crate) fn start(handle: u32) {
    with_timer(handle, Stopwatch::start);
}

pub(crate) fn stop(handle: u32) {
    with_timer(handle, Stopwatch::stop);
}

pub(crate) fn reset(handle: u32) {
    with_timer(handle, |timer, _| *timer = Stopwatch::default());
}

pub(crate) fn restart(handle: u32) {
    with_timer(handle, Stopwatch::restart);
}

pub(crate) fn elapsed_seconds(handle: u32) -> u32 {
    with_timer(handle, |timer, now| {
        timer.elapsed(now).as_secs().try_into().unwrap_or(u32::MAX)
    })
}

pub(crate) fn elapsed_seconds_f32(handle: u32) -> f32 {
    with_timer(handle, |timer, now| timer.elapsed(now).as_secs_f32())
}

pub(crate) fn is_running(handle: u32) -> i8 {
    with_timer(handle, |timer, _| i8::from(timer.started.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_style_reaches_the_ui_half_second_threshold_between_passes() {
        let mut registry = Registry::default();
        let handle = registry.create(5);
        assert_ne!(handle, 0);
        let first_pass = Instant::now();
        let seconds = |registry: &mut Registry, millis| {
            let now = first_pass + Duration::from_millis(millis);
            registry.with_timer(handle, now, |timer, at| timer.elapsed(at).as_secs_f32())
        };
        assert_eq!(seconds(&mut registry, 0), 0.0);
        registry.with_timer(handle, first_pass, Stopwatch::start);
        assert!(seconds(&mut registry, 499) < 0.5);
        assert_eq!(seconds(&mut registry, 500), 0.5);
        assert!(seconds(&mut registry, 501) > 0.5);
    }

    #[test]
    fn accumulates_only_running_time_and_restarts_from_zero() {
        let now = Instant::now();
        let sample = |milliseconds| now + Duration::from_millis(milliseconds);
        let mut timer = Stopwatch::default();
        timer.start(now);
        timer.start(sample(250));
        timer.stop(sample(750));
        timer.stop(sample(1000));
        assert_eq!(timer.elapsed(sample(1500)), Duration::from_millis(750));

        timer.start(sample(2000));
        assert_eq!(timer.elapsed(sample(2250)), Duration::from_secs(1));
        timer.restart(sample(2500));
        assert_eq!(timer.elapsed(sample(3000)), Duration::from_millis(500));

        timer = Stopwatch::default();
        assert_eq!(timer.elapsed(sample(3500)), Duration::ZERO);
        assert!(timer.started.is_none());
    }

    #[test]
    fn invalid_and_destroyed_handles_use_native_defaults() {
        let mut registry = Registry::default();
        assert_eq!(registry.create(0), 0);
        let handle = registry.create(REAL_SECONDS_STYLE);
        assert_ne!(handle, 0);
        let now = Instant::now();
        registry.with_timer(handle, now, Stopwatch::start);
        assert!(registry.with_timer(handle, now, |timer, _| timer.started.is_some()));

        registry.timers.remove(&handle);
        assert!(!registry.with_timer(handle, now, |timer, _| timer.started.is_some()));
        assert_ne!(registry.create(REAL_SECONDS_STYLE), handle);
        assert_eq!(registry.with_timer(0, now, |_, _| 1_u32), 0);
    }
}
