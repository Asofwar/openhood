use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

// Installed TS3W applies the game scale after capping the performance-counter interval.
const MAX_FRAME_SECONDS: f32 = 1.0 / 6.0;
const TICK_SECONDS: f32 = 1.0 / 30.0;
const MAX_TICKS_PER_FRAME: u32 = 10;
const MAX_PENDING_TICKS: u32 = 20;

struct LiveClock {
    last_frame: Instant,
    horizon: u64,
    pending_seconds: f32,
}

struct GameTime {
    scale: f32,
    level: i32,
    paused: bool,
    live: Option<LiveClock>,
}

impl GameTime {
    const fn new() -> Self {
        Self {
            scale: 1.0,
            level: 1,
            paused: false,
            live: None,
        }
    }

    fn start(&mut self, horizon: u64, now: Instant) -> bool {
        if self.live.is_some() || horizon > i64::MAX as u64 {
            return false;
        }
        self.live = Some(LiveClock {
            last_frame: now,
            horizon,
            pending_seconds: 0.0,
        });
        true
    }

    fn next_frame(&mut self, now: Instant) -> Option<u64> {
        let live = self.live.as_mut()?;
        let seconds = now
            .saturating_duration_since(live.last_frame)
            .as_secs_f32()
            .min(MAX_FRAME_SECONDS);
        live.last_frame = now;
        if !self.paused && self.scale > 0.0 {
            live.pending_seconds += seconds * self.scale;
            let due = (live.pending_seconds * TICK_SECONDS.recip()) as u32;
            if due >= MAX_PENDING_TICKS {
                live.pending_seconds = MAX_PENDING_TICKS as f32 * TICK_SECONDS;
            }
            let ticks = due.min(MAX_TICKS_PER_FRAME);
            live.pending_seconds = (live.pending_seconds - ticks as f32 * TICK_SECONDS).max(0.0);
            live.horizon = live
                .horizon
                .saturating_add(u64::from(ticks))
                .min(i64::MAX as u64);
        }
        Some(live.horizon)
    }
}

static GAME_TIME: Mutex<GameTime> = Mutex::new(GameTime::new());

fn state() -> MutexGuard<'static, GameTime> {
    GAME_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn set_scale(scale: f32) {
    if scale.is_finite() && scale >= 0.0 {
        state().scale = scale;
    }
}

pub(crate) fn scale() -> f32 {
    state().scale
}

pub(crate) fn set_level(level: i32) {
    state().level = level;
}

pub(crate) fn level() -> i32 {
    state().level
}

pub(crate) fn set_paused(paused: bool) {
    state().paused = paused;
}

pub(crate) fn paused() -> i8 {
    i8::from(state().paused)
}

/// Anchors the live clock to a published scheduler tick after scene activation.
#[no_mangle]
pub extern "system" fn oh_saved_clock_start(horizon: u64) -> i32 {
    i32::from(state().start(horizon, Instant::now()))
}

/// Samples one live frame against elapsed real time, or returns a failure sentinel.
#[no_mangle]
pub extern "system" fn oh_saved_clock_next_frame() -> u64 {
    state().next_frame(Instant::now()).unwrap_or(u64::MAX)
}

/// Releases a live clock at workload or scene shutdown.
#[no_mangle]
pub extern "system" fn oh_saved_clock_stop() {
    state().live = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn native_controls_keep_scale_speed_level_and_pause_independent() {
        set_scale(10.0);
        set_level(3);
        set_paused(true);
        assert_eq!((scale(), level(), paused()), (10.0, 3, 1));
        set_scale(f32::NAN);
        assert_eq!(scale(), 10.0);
        set_paused(false);
        assert_eq!((scale(), level(), paused()), (10.0, 3, 0));
        set_scale(1.0);
        set_level(1);
    }

    #[test]
    fn advances_from_wall_time_and_keeps_fractional_progress_across_frames() {
        let mut time = GameTime::new();
        let start = Instant::now();
        assert_eq!(time.next_frame(start), None);
        assert!(time.start(100, start));
        assert!(!time.start(200, start));
        for (ms, tick) in [(10, 100), (20, 100), (34, 101), (68, 102), (101, 103)] {
            assert_eq!(
                time.next_frame(start + Duration::from_millis(ms)),
                Some(tick)
            );
        }
        time.level = 3;
        assert_eq!(
            time.next_frame(start + Duration::from_millis(134)),
            Some(104)
        );
        time.scale = 10.0;
        assert_eq!(
            time.next_frame(start + Duration::from_millis(144)),
            Some(107)
        );
    }

    #[test]
    fn pause_and_frame_caps_prevent_unbounded_catch_up() {
        let mut time = GameTime::new();
        let start = Instant::now();
        assert!(time.start(5, start));
        assert_eq!(time.next_frame(start + Duration::from_secs(2)), Some(10));
        time.scale = 10.0;
        assert_eq!(time.next_frame(start + Duration::from_secs(4)), Some(20));
        time.paused = true;
        assert_eq!(time.next_frame(start + Duration::from_secs(8)), Some(20));
        time.paused = false;
        time.scale = 0.0;
        assert_eq!(time.next_frame(start + Duration::from_secs(10)), Some(20));
        time.scale = 1.0;
        assert_eq!(time.next_frame(start + Duration::from_secs(10)), Some(30));
        assert_eq!(time.next_frame(start + Duration::from_secs(10)), Some(30));
    }
}
