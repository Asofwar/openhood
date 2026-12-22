use oh_scripthost::task_runtime::TaskRuntime;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

// Installed TS3W applies the game scale after capping the performance-counter interval.
const MAX_FRAME_SECONDS: f32 = 1.0 / 6.0;
pub(crate) const TICK_SECONDS: f32 = 1.0 / 30.0;
const MAX_TICKS_PER_FRAME: u32 = 10;
const MAX_PENDING_TICKS: u32 = 20;

struct LiveClock {
    last_frame: Instant,
    average_seconds: f32,
    horizon: u64,
    pending_seconds: f32,
    // Consumed once by real-time Animation components, even on pause.
    frame_seconds: f32,
    effect_seconds: f32,
    shader_seconds: f32,
    // Scaled time that the particle scene has not consumed yet.
    particle_seconds: f32,
    // None while a callback can reenter the bridge, or after a failed delivery.
    routed_through: Option<u64>,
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
            average_seconds: 0.,
            horizon,
            pending_seconds: 0.0,
            frame_seconds: 0.0,
            effect_seconds: 0.,
            shader_seconds: 0.,
            particle_seconds: 0.,
            routed_through: Some(horizon),
        });
        true
    }

    fn next_live_frame(&mut self, now: Instant) -> Option<u64> {
        let live = self.live.as_ref()?;
        if live.routed_through != Some(live.horizon) {
            return None;
        }
        self.next_frame(now)
    }

    fn next_frame(&mut self, now: Instant) -> Option<u64> {
        let live = self.live.as_mut()?;
        let elapsed = now.saturating_duration_since(live.last_frame).as_secs_f32();
        live.average_seconds += 0.05 * (elapsed - live.average_seconds);
        let seconds = elapsed.min(MAX_FRAME_SECONDS);
        live.last_frame = now;
        live.frame_seconds = seconds;
        if !self.paused && self.scale > 0.0 {
            let interval = seconds * self.scale;
            // The frame shader clock uses the continuous scaled interval.
            // The scheduler quantizes and limits its own backlog separately.
            live.effect_seconds += interval;
            live.particle_seconds += interval;
            live.shader_seconds = (live.shader_seconds + interval) % 50_000.;
            live.pending_seconds += interval;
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

    fn take_particle_seconds(&mut self) -> Option<f32> {
        let live = self.live.as_mut()?;
        Some(std::mem::take(&mut live.particle_seconds))
    }
}

static GAME_TIME: Mutex<GameTime> = Mutex::new(GameTime::new());
#[cfg(any(native_stubs, test))]
fn frame_rate(time: &GameTime) -> f32 {
    let seconds = time.live.as_ref().map_or(0., |clock| clock.average_seconds);
    if seconds > 1.0e-5 {
        seconds.recip()
    } else {
        0.
    }
}

#[cfg(native_stubs)]
pub(crate) fn fps() -> f32 {
    frame_rate(&state())
}

#[cfg(native_stubs)]
pub(crate) fn dispatch_simulation(runtime: &TaskRuntime) -> bool {
    use crate::saved_native_reader::{
        advance_routes, component_queries::playback, resume_saved_sacs, update_sacs,
    };
    let advanced = dispatch_interval(&GAME_TIME, runtime, |end, seconds, unscaled| {
        if seconds > 0. {
            resume_saved_sacs();
            update_sacs();
            crate::saved_native_reader::long_sacs_waits(end);
            if !advance_routes(end, seconds) {
                return false;
            }
        }
        playback::advance(seconds, unscaled)
    });
    // Objects that the build tools or the host moved between two dispatches.
    crate::saved_native_reader::location_events::drain();
    advanced
}

// The live world receives the whole interval once, before the frame's tasks.
// Saved stack restoration drives SACS separately before this clock starts.
fn dispatch_interval(
    clock: &Mutex<GameTime>,
    runtime: &TaskRuntime,
    advance: impl FnOnce(u64, f32, f32) -> bool,
) -> bool {
    let Ok(now) = runtime.now() else {
        return false;
    };
    let state = || clock.lock().unwrap_or_else(PoisonError::into_inner);
    let (end, unscaled) = {
        let mut time = state();
        let Some(live) = time.live.as_mut() else {
            return true;
        };
        if live.routed_through != Some(now) {
            return false;
        }
        let unscaled = std::mem::take(&mut live.frame_seconds);
        if live.horizon == now && unscaled == 0. {
            return true;
        }
        live.routed_through = None;
        (live.horizon, unscaled)
    };

    // The managed listener can read the clock, register a worker or wake a task.
    if !advance(end, (end - now) as f32 * TICK_SECONDS, unscaled) {
        return false;
    }
    let mut time = state();
    let Some(live) = time.live.as_mut() else {
        return false;
    };
    if live.horizon != end || live.routed_through.is_some() {
        return false;
    }
    live.routed_through = Some(end);
    true
}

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

/// Scaled time since the last call, or `None` before the live clock starts.
#[cfg(native_stubs)]
pub(crate) fn take_particle_seconds() -> Option<f32> {
    state().take_particle_seconds()
}

#[cfg(native_stubs)]
pub(crate) fn effect_seconds() -> f32 {
    state().live.as_ref().map_or(0., |time| time.effect_seconds)
}

#[cfg(native_stubs)]
pub(crate) fn shader_seconds() -> f32 {
    state().live.as_ref().map_or(0., |time| time.shader_seconds)
}

/// Anchors the live clock to a published scheduler tick after scene activation.
#[no_mangle]
pub extern "system" fn oh_saved_clock_start(horizon: u64) -> i32 {
    i32::from(state().start(horizon, Instant::now()))
}

/// Samples one live frame against elapsed real time, or returns a failure sentinel.
#[no_mangle]
pub extern "system" fn oh_saved_clock_next_frame() -> u64 {
    state().next_live_frame(Instant::now()).unwrap_or(u64::MAX)
}

/// Releases a live clock at workload or scene shutdown.
#[no_mangle]
pub extern "system" fn oh_saved_clock_stop() {
    state().live = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scripthost::scheduler::FirstPermit;
    use std::time::Duration;

    #[test]
    fn frame_rate_uses_unscaled_wall_time_on_pause_including_long_frames() {
        let mut time = GameTime::new();
        let start = Instant::now();
        assert_eq!(frame_rate(&time), 0.);
        assert!(time.start(0, start));
        time.paused = true;
        time.next_frame(start + Duration::from_secs(1));
        assert_eq!(frame_rate(&time), 20.);
        time.next_frame(start + Duration::from_millis(1050));
        assert_eq!(frame_rate(&time), 20.);
    }

    #[test]
    fn shader_time_uses_the_scaled_interval_before_tick_rounding_and_wraps() {
        let mut time = GameTime::new();
        let start = Instant::now();
        assert!(time.start(99, start));
        time.scale = 2.;
        assert_eq!(time.next_frame(start + Duration::from_millis(10)), Some(99));
        assert_eq!(time.live.as_ref().unwrap().shader_seconds, 0.02);
        time.paused = true;
        time.next_frame(start + Duration::from_secs(5));
        assert_eq!(time.live.as_ref().unwrap().shader_seconds, 0.02);
        time.live.as_mut().unwrap().shader_seconds = 49_999.875;
        time.live.as_mut().unwrap().effect_seconds = 49_999.875;
        time.paused = false;
        time.next_frame(start + Duration::from_millis(5125));
        assert_eq!(time.live.as_ref().unwrap().shader_seconds, 0.125);
        assert_eq!(time.live.as_ref().unwrap().effect_seconds, 50_000.125);
    }

    #[test]
    fn particle_time_stops_on_pause_follows_the_speed_and_is_taken_once() {
        let mut time = GameTime::new();
        let start = Instant::now();
        assert_eq!(time.take_particle_seconds(), None, "no live clock yet");
        assert!(time.start(0, start));
        time.scale = 4.;
        time.next_frame(start + Duration::from_millis(125));
        assert_eq!(time.take_particle_seconds(), Some(0.5));
        assert_eq!(time.take_particle_seconds(), Some(0.));
        time.paused = true;
        time.next_frame(start + Duration::from_millis(250));
        assert_eq!(time.take_particle_seconds(), Some(0.));
    }

    #[test]
    fn a_second_frame_cannot_overwrite_a_pending_interval() {
        let mut time = GameTime::new();
        let start = Instant::now();
        assert!(time.start(100, start));
        assert_eq!(
            time.next_live_frame(start + Duration::from_millis(105)),
            Some(103)
        );
        assert_eq!(
            time.next_live_frame(start + Duration::from_millis(213)),
            None
        );
    }

    #[test]
    fn one_interval_precedes_the_workers_and_events_can_wake_parked_tasks() {
        let start = Instant::now();
        let tick = u64::from(u32::MAX) + 1;
        let runtime = TaskRuntime::new(tick);
        let sleeping = runtime.register_worker(7, FirstPermit::Waiting).unwrap();
        let due = runtime.register_worker(9, FirstPermit::Waiting).unwrap();
        assert!(runtime.resume_after(9, 2).unwrap());
        let clock = Mutex::new(GameTime::new());
        let mut calls = Vec::new();
        assert!(clock.lock().unwrap().start(tick, start));
        let end = clock
            .lock()
            .unwrap()
            .next_live_frame(start + Duration::from_millis(105))
            .unwrap();
        assert_eq!(end, tick + 3);
        runtime.begin_pass().unwrap();
        assert!(dispatch_interval(
            &clock,
            &runtime,
            |horizon, seconds, _| {
                calls.push((horizon, seconds));
                assert_eq!(runtime.now().unwrap(), tick);
                assert_eq!(clock.try_lock().unwrap().next_live_frame(start), None);
                assert!(!dispatch_interval(&clock, &runtime, |_, _, _| panic!(
                    "recursive movement"
                )));
                runtime.wake(7).unwrap()
            }
        ));
        assert_eq!(calls, [(tick + 3, 0.10000001)]);
        assert_eq!(runtime.dispatch(end).unwrap(), Some(7));
        assert_eq!(runtime.now().unwrap(), tick);
        sleeping
            .wait_for_start()
            .unwrap()
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(runtime.dispatch(end).unwrap(), Some(9));
        assert_eq!(runtime.now().unwrap(), tick + 2);
        due.wait_for_start().unwrap().unwrap().finish().unwrap();
        assert_eq!(runtime.dispatch(end).unwrap(), None);
        assert!(dispatch_interval(&clock, &runtime, |_, _, _| panic!(
            "duplicate movement"
        )));
    }

    #[test]
    fn unscaled_frame_delivery_survives_a_frozen_horizon_without_replay() {
        let start = Instant::now();
        let runtime = TaskRuntime::new(17);
        let mut time = GameTime::new();
        assert!(time.start(17, start));
        time.paused = true;
        let clock = Mutex::new(time);
        let mut frames = Vec::new();
        for millis in [15, 17, 1000] {
            assert_eq!(
                clock
                    .lock()
                    .unwrap()
                    .next_live_frame(start + Duration::from_millis(millis)),
                Some(17)
            );
            assert!(dispatch_interval(
                &clock,
                &runtime,
                |end, scaled, unscaled| {
                    frames.push((end, scaled, unscaled));
                    true
                }
            ));
            assert!(dispatch_interval(&clock, &runtime, |_, _, _| panic!(
                "duplicate frame"
            )));
        }
        assert_eq!(
            frames,
            [
                (17, 0., 0.015),
                (17, 0., 0.002),
                (17, 0., MAX_FRAME_SECONDS)
            ]
        );
    }

    #[test]
    fn only_live_elapsed_ticks_move_routes_including_capped_backlog() {
        let clock = Mutex::new(GameTime::new());
        let runtime = TaskRuntime::new(5);
        let start = Instant::now();
        let mut intervals = Vec::new();
        let mut deliver = || {
            assert!(dispatch_interval(&clock, &runtime, |end, seconds, _| {
                if seconds > 0. {
                    intervals.push((end, seconds));
                }
                true
            }));
        };
        deliver();
        assert!(clock.lock().unwrap().start(5, start));
        for (ms, scale, paused, expected) in [
            (12, 1.0, false, 5),
            (42, 1.0, false, 6),
            (72, 1.0, true, 6),
            (102, 0.0, false, 6),
            (250, 10.0, false, 16),
            (250, 10.0, false, 26),
            (250, 10.0, false, 26),
        ] {
            {
                let mut time = clock.lock().unwrap();
                time.scale = scale;
                time.paused = paused;
                assert_eq!(
                    time.next_live_frame(start + Duration::from_millis(ms)),
                    Some(expected)
                );
            }
            deliver();
            assert_eq!(runtime.dispatch(expected).unwrap(), None);
        }
        clock.lock().unwrap().live = None;
        deliver();
        assert_eq!(
            intervals,
            [(6, 0.033333335), (16, 0.33333334), (26, 0.33333334)]
        );
    }

    #[test]
    fn out_of_sync_or_failed_route_steps_do_not_replay_events() {
        let mut time = GameTime::new();
        let start = Instant::now();
        assert!(time.start(100, start));
        assert_eq!(
            time.next_live_frame(start + Duration::from_millis(40)),
            Some(101)
        );
        let clock = Mutex::new(time);
        let runtime = TaskRuntime::new(99);
        assert!(!dispatch_interval(&clock, &runtime, |_, _, _| panic!(
            "clock mismatch"
        )));
        assert_eq!(runtime.dispatch(100).unwrap(), None);
        let mut calls = 0;
        assert!(!dispatch_interval(&clock, &runtime, |_, _, _| {
            calls += 1;
            false
        }));
        assert_eq!(calls, 1);
        assert!(!dispatch_interval(&clock, &runtime, |_, _, _| panic!(
            "replayed after failure"
        )));
        assert_eq!(
            clock
                .lock()
                .unwrap()
                .next_live_frame(start + Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn only_reachable_ticks_are_delivered_and_a_restarted_clock_survives_the_callback() {
        let last_tick = i64::MAX as u64;
        let start = Instant::now();
        let mut time = GameTime::new();
        assert!(time.start(last_tick - 2, start));
        assert_eq!(
            time.next_live_frame(start + Duration::from_secs(1)),
            Some(last_tick)
        );
        let clock = Mutex::new(time);
        let runtime = TaskRuntime::new(last_tick - 2);
        assert!(!dispatch_interval(&clock, &runtime, |end, seconds, _| {
            assert_eq!((end, seconds), (last_tick, 0.06666667));
            let mut time = clock.try_lock().unwrap();
            time.live = None;
            time.start(last_tick, start)
        }));
        assert_eq!(
            clock.lock().unwrap().next_live_frame(start),
            Some(last_tick)
        );
    }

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
