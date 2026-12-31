//! Hand one simulation step at a time from the window thread to the thread
//! that owns Mono. The window keeps presenting while a step runs; the step
//! itself issues the same managed and native calls, in the same order, as
//! when the window waited for it.
//!
//! A window that draws nothing cannot start steps at their usual rate: eframe
//! calls it ten times a second at most. The Mono thread then starts the next
//! step itself, from the same loop and still one at a time.

use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use oh_scriptcore::ui_frame::ResizeUiV1;

use super::{speed::KeptSpeed, NativeProfile, Surface, WindowDriver};

/// The shortest time between the starts of two steps that no window frame
/// starts. The display holds a seen window back, and nothing else would keep a
/// paused game from drawing its lot as often as the GPU can.
const UNSEEN_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// What is left of [`UNSEEN_INTERVAL`]. A slower step is not held back.
fn rest(started: Instant, now: Instant) -> Duration {
    UNSEEN_INTERVAL.saturating_sub(now.saturating_duration_since(started))
}

enum Request {
    /// `oh_resize_ui_v1` can enter the managed UI, so only the Mono thread calls it.
    Resize(ResizeUiV1, [u32; 2], Sender<()>),
    Step {
        speed: i32,
        follow: bool,
        read_speed: bool,
    },
}

/// One finished simulation step, timed on the Mono thread.
pub(super) struct Completed {
    pub(super) ticks: i64,
    pub(super) started: Instant,
    pub(super) finished: Instant,
    /// The game's own speed after the step, when the window asked for it.
    pub(super) speed: Option<i32>,
    /// The game has left the live scene. This step may have no frame, and the
    /// window closes in order.
    pub(super) ended: bool,
    /// The game clock of the step's frame, if the active lot delivered one.
    pub(super) seconds: Option<f32>,
    pub(super) scene_hidden: bool,
    /// The speed command the step carried, or -1.
    pub(super) command: i32,
    /// The Mono thread has started the next step without the window.
    pub(super) goes_on: bool,
}

/// What both ends read between two steps.
struct Shared {
    speeds: Mutex<SpeedKeys>,
    /// Nobody sees the window, so it does not start the steps.
    unseen: AtomicBool,
    /// No step starts without the window at or after this tick.
    limit: AtomicI64,
    /// The player closes the window and the game has not heard of it yet.
    closes: AtomicBool,
}

impl Shared {
    fn speeds(&self) -> MutexGuard<'_, SpeedKeys> {
        self.speeds.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the Mono thread starts the next step itself. The window still
    /// judges a last step, an ended game and a step without a frame.
    fn goes_on(&self, done: &Completed) -> bool {
        self.unseen.load(Ordering::Acquire)
            && !done.ended
            && done.seconds.is_some_and(f32::is_finite)
            && done.ticks < self.limit.load(Ordering::Acquire)
    }
}

/// The window's end of the handoff. At most one step is in flight.
pub(super) struct Link {
    requests: Sender<Request>,
    completed: Receiver<Result<Completed>>,
    in_flight: bool,
    shared: Arc<Shared>,
}

/// The Mono thread's end of the handoff.
pub(super) struct Server {
    requests: Receiver<Request>,
    completed: Sender<Result<Completed>>,
    shared: Arc<Shared>,
}

pub(super) fn pair() -> (Link, Server) {
    let shared = Arc::new(Shared {
        speeds: Mutex::default(),
        unseen: AtomicBool::new(false),
        limit: AtomicI64::new(i64::MAX),
        closes: AtomicBool::new(false),
    });
    let (requests, incoming) = mpsc::channel();
    let (finished, completed) = mpsc::channel();
    (
        Link {
            requests,
            completed,
            in_flight: false,
            shared: shared.clone(),
        },
        Server {
            requests: incoming,
            completed: finished,
            shared,
        },
    )
}

impl Link {
    pub(super) fn in_flight(&self) -> bool {
        self.in_flight
    }

    pub(super) fn speeds(&self) -> MutexGuard<'_, SpeedKeys> {
        self.shared.speeds()
    }

    /// Whether the steps go on without the window. After `false` the running
    /// step is the last one that the window did not start, or the next one.
    pub(super) fn set_unseen(&self, unseen: bool) {
        self.shared.unseen.store(unseen, Ordering::Release);
    }

    pub(super) fn set_limit(&self, limit: i64) {
        self.shared.limit.store(limit, Ordering::Release);
    }

    /// Has the next step tell the game that the player closes the window.
    pub(super) fn ask_game_to_quit(&self) {
        self.shared.closes.store(true, Ordering::Release);
    }

    #[cfg(test)]
    pub(super) fn game_is_asked(&self) -> bool {
        self.shared.closes.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(super) fn forget_question(&self) {
        self.shared.closes.store(false, Ordering::Release);
    }

    /// Never waits. A failed step is returned as an error, so a render failure
    /// still ends the session while a slow step only delays the next one.
    pub(super) fn poll(&mut self) -> Result<Option<Completed>> {
        if !self.in_flight {
            return Ok(None);
        }
        match self.completed.try_recv() {
            Ok(result) => {
                self.in_flight = result.as_ref().is_ok_and(|done| done.goes_on);
                result.map(Some)
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => anyhow::bail!("the simulation thread stopped"),
        }
    }

    /// Applies the client size on the Mono thread between steps and waits for it.
    pub(super) fn resize(&self, resize: ResizeUiV1, size: [u32; 2]) -> Result<()> {
        ensure!(!self.in_flight, "the UI cannot be resized during a step");
        let (done, applied) = mpsc::channel();
        self.requests
            .send(Request::Resize(resize, size, done))
            .context("the simulation thread stopped")?;
        applied.recv().context("the simulation thread stopped")
    }

    pub(super) fn launch(&mut self, speed: i32, follow: bool, read_speed: bool) -> Result<()> {
        ensure!(!self.in_flight, "a simulation step is already running");
        self.requests
            .send(Request::Step {
                speed,
                follow,
                read_speed,
            })
            .context("the simulation thread stopped")?;
        self.in_flight = true;
        Ok(())
    }
}

impl Server {
    /// Runs requests on the calling thread until the window drops its link.
    ///
    /// Returns the ticks of the last successful step, or zero before the
    /// first. A failed step ends the service and is returned here whether or
    /// not the window still reads its copy, so a dying window cannot lose it.
    pub(super) fn serve(
        self,
        driver: &mut dyn WindowDriver,
        surface: &Surface,
        profile: Option<NativeProfile>,
    ) -> Result<i64> {
        let mut ticks = 0;
        for request in self.requests {
            match request {
                Request::Resize(resize, [width, height], done) => {
                    resize(width, height);
                    let _ = done.send(());
                }
                Request::Step {
                    mut speed,
                    follow,
                    read_speed,
                } => loop {
                    // No script runs beside the picture of the last step.
                    let told = surface.picture.finish().and_then(|()| {
                        if self.shared.closes.swap(false, Ordering::AcqRel) {
                            driver.ask_to_quit()
                        } else {
                            Ok(())
                        }
                    });
                    let mut done = match told
                        .and_then(|()| step(driver, surface, speed, follow, read_speed, profile))
                    {
                        Ok(done) => done,
                        Err(error) => {
                            let _ = self.completed.send(Err(anyhow::anyhow!("{error:#}")));
                            return Err(error);
                        }
                    };
                    ticks = done.ticks;
                    let goes_on = self.shared.goes_on(&done);
                    done.goes_on = goes_on;
                    let (current, started) = (done.speed, done.started);
                    if self.completed.send(Ok(done)).is_err() {
                        return Ok(ticks);
                    }
                    if !goes_on {
                        break;
                    }
                    thread::sleep(rest(started, Instant::now()));
                    // What the window does between two steps of its own.
                    let mut speeds = self.shared.speeds();
                    if let Some(current) = current {
                        speeds.kept.observe(current);
                    }
                    speed = speeds.next();
                    drop(speeds);
                    surface.picture.wait();
                    surface.picture.frame().completed_seconds = None;
                },
            }
        }
        Ok(ticks)
    }
}

/// Runs the session from `ticks` to `limit` on the calling thread after its
/// window is gone. Every step keeps the window's contract: no speed command,
/// and the active lot must deliver a timed frame.
pub(super) fn finish_without_window(
    driver: &mut dyn WindowDriver,
    surface: &Surface,
    profile: Option<NativeProfile>,
    mut ticks: i64,
    limit: i64,
) -> Result<i64> {
    while ticks < limit {
        surface.picture.frame().completed_seconds = None;
        ticks = step(driver, surface, -1, false, false, profile)?.ticks;
        surface.picture.finish()?;
        let seconds = surface
            .picture
            .frame()
            .completed_seconds
            .context("the active lot did not deliver a timed live frame")?;
        ensure!(seconds.is_finite(), "invalid saved game clock");
    }
    Ok(ticks)
}

fn step(
    driver: &mut dyn WindowDriver,
    surface: &Surface,
    speed: i32,
    follow: bool,
    read_speed: bool,
    profile: Option<NativeProfile>,
) -> Result<Completed> {
    surface.picture.finish()?;
    surface.doors.ask();
    if follow {
        let selected = driver.selected_actor()?;
        if let Some(follow) = &mut surface.lock().follow {
            follow.selected = selected;
        }
    }
    let started = Instant::now();
    let ticks = driver.advance(speed)?;
    let finished = Instant::now();
    if let Some(profile) = profile {
        let micros = finished.duration_since(started).as_micros();
        (profile.frame)(u64::try_from(micros).unwrap_or(u64::MAX));
    }
    let current = read_speed.then(|| driver.current_speed()).transpose()?;
    let ended = driver.ended()?;
    if ended {
        surface.picture.finish()?;
    }
    let frame = surface.picture.frame();
    Ok(Completed {
        ticks,
        started,
        finished,
        speed: current,
        ended,
        seconds: frame.completed_seconds,
        scene_hidden: frame.scene_hidden,
        command: speed,
        goes_on: false,
    })
}

/// Speed keys pressed while a step runs. Each step receives at most one
/// command, as when every window frame ran one step. A later speed replaces
/// an earlier one and two adjacent pause toggles cancel, so at most three
/// commands wait: a pause, the latest speed and another pause. Steps without
/// a key may carry the command of `kept`.
#[derive(Default)]
pub(super) struct SpeedKeys {
    queue: VecDeque<i32>,
    pub(super) kept: KeptSpeed,
}

impl SpeedKeys {
    pub(super) fn press(&mut self, speed: i32) {
        self.kept.pressed(speed);
        match speed {
            -1 => {}
            0 if self.queue.back() == Some(&0) => {
                self.queue.pop_back();
            }
            0 => self.queue.push_back(0),
            _ => {
                self.queue.retain(|&queued| queued == 0);
                // Removing the old speed can leave two toggles side by side.
                let mut kept = VecDeque::with_capacity(self.queue.len() + 1);
                for pause in self.queue.drain(..) {
                    if kept.back() == Some(&pause) {
                        kept.pop_back();
                    } else {
                        kept.push_back(pause);
                    }
                }
                kept.push_back(speed);
                self.queue = kept;
            }
        }
    }

    pub(super) fn next(&mut self) -> i32 {
        self.queue
            .pop_front()
            .unwrap_or_else(|| self.kept.command())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    extern "system" fn no_display(_: u32, _: u32, _: u32, _: u8) {}

    struct Slow {
        delay: Duration,
        speeds: Vec<i32>,
        calls: Vec<&'static str>,
        fail: bool,
    }

    impl WindowDriver for Slow {
        fn advance(&mut self, speed: i32) -> Result<i64> {
            self.calls.push("advance");
            thread::sleep(self.delay);
            anyhow::ensure!(
                !self.fail,
                "No completed rendered frame for the active saved lot."
            );
            self.speeds.push(speed);
            Ok(self.speeds.len() as i64 * 25)
        }

        fn current_speed(&mut self) -> Result<i32> {
            anyhow::bail!("the window did not ask for the game's speed")
        }

        fn selected_actor(&mut self) -> Result<Option<u64>> {
            self.calls.push("selected");
            Ok(Some(0xf000_0000_0000_0021))
        }
    }

    fn slow(delay: Duration) -> Slow {
        Slow {
            delay,
            speeds: Vec::new(),
            calls: Vec::new(),
            fail: false,
        }
    }

    #[test]
    fn doors_are_asked_about_before_the_step_without_the_viewport() -> Result<()> {
        static SURFACE: Mutex<Option<Surface>> = Mutex::new(None);
        static ASKED: Mutex<Vec<thread::ThreadId>> = Mutex::new(Vec::new());
        extern "system" fn rule(_: u64) -> u64 {
            1
        }
        extern "system" fn stays(_: u64) -> i32 {
            let surface = SURFACE.lock().unwrap().clone().unwrap();
            drop(surface.lock());
            ASKED.lock().unwrap().push(thread::current().id());
            1
        }
        struct Driver;
        impl WindowDriver for Driver {
            fn advance(&mut self, _: i32) -> Result<i64> {
                assert_eq!(*ASKED.lock().unwrap(), [thread::current().id()]);
                Ok(25)
            }
            fn current_speed(&mut self) -> Result<i32> {
                Ok(1)
            }
            fn selected_actor(&mut self) -> Result<Option<u64>> {
                Ok(None)
            }
        }
        let surface = Surface::new(7, no_display);
        *SURFACE.lock().unwrap() = Some(surface.clone());
        surface.doors.connect((rule, stays));
        surface.doors.wait(7, 1, vec![9]);
        for _ in 0..2 {
            step(&mut Driver, &surface, -1, false, false, None)?;
        }
        assert_eq!(surface.doors.take_answers(7, 1), [(9, true)]);
        Ok(())
    }

    /// Each step gets its answer while its picture holds the viewport.
    struct Recorded {
        surface: Surface,
        pictures: Sender<Recording>,
        ended: Arc<AtomicI64>,
        ticks: i64,
    }

    type Recording = (i64, Sender<Result<super::super::CompletedSavedFrame>>);

    impl WindowDriver for Recorded {
        fn advance(&mut self, _: i32) -> Result<i64> {
            assert_eq!(self.ended.load(Ordering::Acquire), self.ticks);
            self.ticks += 1;
            let (reply, answer) = mpsc::channel();
            self.pictures.send((self.ticks, reply))?;
            answer.recv()??;
            assert!(self.surface.viewport.try_lock().is_err());
            Ok(self.ticks)
        }
        fn current_speed(&mut self) -> Result<i32> {
            Ok(1)
        }
        fn selected_actor(&mut self) -> Result<Option<u64>> {
            Ok(None)
        }
    }

    /// Records the pictures of [`Recorded`]. The one of step `fails` fails.
    fn record(surface: &Surface, pictures: Receiver<Recording>, ended: &AtomicI64, fails: i64) {
        use crate::saved_scene::{picture, CompletedSavedFrame, Status};
        for (number, reply) in pictures {
            let answer = picture::Answer::new(reply);
            let viewport = surface.lock();
            let step = picture::StepFrame {
                completed_seconds: Some(number as f32),
                scene_hidden: false,
            };
            let frame = || CompletedSavedFrame {
                number: number as u64,
                lot_id: 7,
                status: Default::default(),
                pending_nodes: 0,
                wall_geometry: Status::Complete,
                room_lighting: Status::Complete,
            };
            answer.give(&surface.picture, step, frame());
            thread::sleep(Duration::from_millis(60));
            drop(viewport);
            ended.store(number, Ordering::Release);
            answer.end(if number == fails {
                Err(anyhow::anyhow!("recording failed"))
            } else {
                Ok(frame())
            });
        }
    }

    #[test]
    fn a_step_ends_before_its_picture_and_the_next_one_starts_after_it() {
        let surface = Surface::new(7, no_display);
        let ended = Arc::new(AtomicI64::new(0));
        let (pictures, recordings) = mpsc::channel();
        let mut driver = Recorded {
            surface: surface.clone(),
            pictures,
            ended: ended.clone(),
            ticks: 0,
        };
        thread::scope(|scope| {
            let (shown, ended) = (surface.clone(), &ended);
            scope.spawn(move || record(&shown, recordings, ended, 3));
            for number in 1..=3 {
                let done = step(&mut driver, &surface, -1, false, false, None).unwrap();
                // The picture of the step still sleeps.
                assert_eq!(ended.load(Ordering::Acquire), number - 1);
                assert_eq!(done.seconds, Some(number as f32));
            }
            let error = step(&mut driver, &surface, -1, false, false, None);
            let error = error.err().unwrap().to_string();
            assert!(error.contains("recording failed"), "{error}");
            assert_eq!(driver.ticks, 3, "no script ran after the failed picture");
            drop(driver);
        });
    }

    #[test]
    fn a_session_without_a_window_ends_after_its_last_picture() {
        for fails in [0, 2] {
            let surface = Surface::new(7, no_display);
            let ended = Arc::new(AtomicI64::new(0));
            let (pictures, recordings) = mpsc::channel();
            let mut driver = Recorded {
                surface: surface.clone(),
                pictures,
                ended: ended.clone(),
                ticks: 0,
            };
            thread::scope(|scope| {
                let (shown, ended) = (surface.clone(), &ended);
                scope.spawn(move || record(&shown, recordings, ended, fails));
                let result = finish_without_window(&mut driver, &surface, None, 0, 2);
                assert_eq!(ended.load(Ordering::Acquire), 2);
                assert_eq!(result.is_err(), fails == 2);
                drop(driver);
            });
        }
    }

    #[test]
    fn a_slow_step_does_not_stop_window_frames() -> Result<()> {
        let surface = Surface::new(7, no_display);
        let (mut link, server) = pair();
        let mut driver = slow(Duration::from_millis(400));
        let window = thread::scope(|scope| {
            let window = scope.spawn(move || -> Result<(usize, Duration, i64)> {
                let mut frames = 0;
                let started = Instant::now();
                link.launch(3, false, false)?;
                let done = loop {
                    if let Some(done) = link.poll()? {
                        break done;
                    }
                    assert!(link.in_flight());
                    frames += 1;
                    thread::sleep(Duration::from_millis(4));
                };
                Ok((frames, started.elapsed(), done.ticks))
            });
            server.serve(&mut driver, &surface, None)?;
            window.join().unwrap()
        })?;
        let (frames, elapsed, ticks) = window;
        assert!(elapsed >= Duration::from_millis(400));
        // About 100 frames at 4 ms; a frozen loop would see none.
        assert!(frames >= 30, "only {frames} frames during a 400 ms step");
        assert_eq!(ticks, 25);
        assert_eq!(driver.speeds, [3]);
        Ok(())
    }

    #[test]
    fn a_failed_step_surfaces_once_and_a_second_launch_needs_its_result() -> Result<()> {
        let surface = Surface::new(7, no_display);
        let (mut link, server) = pair();
        let mut driver = slow(Duration::from_millis(20));
        driver.fail = true;
        let error = thread::scope(|scope| {
            let window = scope.spawn(move || {
                link.launch(-1, false, false).unwrap();
                assert!(link.launch(-1, false, false).is_err());
                loop {
                    match link.poll() {
                        Ok(None) => thread::yield_now(),
                        Ok(Some(_)) => panic!("a failed step reported a frame"),
                        Err(error) => break error,
                    }
                }
            });
            // The server keeps the failure even though the window took a copy.
            let served = server.serve(&mut driver, &surface, None).unwrap_err();
            assert!(format!("{served:#}").contains("No completed rendered frame"));
            window.join().unwrap()
        });
        assert!(format!("{error:#}").contains("No completed rendered frame"));
        Ok(())
    }

    /// Advances 25 ticks a step and reports a timed frame like the render worker.
    struct Timed {
        surface: Surface,
        ticks: i64,
        speeds: Vec<i32>,
        frames: bool,
    }

    impl WindowDriver for Timed {
        fn advance(&mut self, speed: i32) -> Result<i64> {
            self.speeds.push(speed);
            self.ticks += 25;
            if self.frames {
                self.surface.picture.frame().completed_seconds = Some(self.ticks as f32);
            }
            Ok(self.ticks)
        }

        fn current_speed(&mut self) -> Result<i32> {
            anyhow::bail!("the window did not ask for the game's speed")
        }

        fn selected_actor(&mut self) -> Result<Option<u64>> {
            anyhow::bail!("a session without a window follows no Sim")
        }
    }

    #[test]
    fn a_window_that_dies_mid_step_leaves_the_session_to_finish_without_it() -> Result<()> {
        let surface = Surface::new(7, no_display);
        let (mut link, server) = pair();
        let mut driver = Timed {
            surface: surface.clone(),
            ticks: 0,
            speeds: Vec::new(),
            frames: true,
        };
        let ticks = thread::scope(|scope| {
            let window = scope.spawn(move || {
                link.launch(2, false, false).unwrap();
                while link.poll().unwrap().is_none() {
                    thread::yield_now();
                }
                link.launch(-1, false, false).unwrap();
                // The window is lost while its second step is in flight.
                drop(link);
            });
            let ticks = server.serve(&mut driver, &surface, None);
            window.join().unwrap();
            ticks
        })?;
        assert_eq!(ticks, 50);
        assert_eq!(
            finish_without_window(&mut driver, &surface, None, ticks, 120)?,
            125
        );
        assert_eq!(driver.speeds, [2, -1, -1, -1, -1]);
        // A step without a rendered frame still ends the session.
        driver.frames = false;
        let error = finish_without_window(&mut driver, &surface, None, 125, 200).unwrap_err();
        assert!(error.to_string().contains("timed live frame"));
        // A reached limit runs nothing.
        assert_eq!(
            finish_without_window(&mut driver, &surface, None, 200, 200)?,
            200
        );
        assert_eq!(driver.speeds.len(), 6);
        Ok(())
    }

    #[test]
    fn a_failed_step_is_returned_by_the_server_while_the_window_ignores_it() {
        let surface = Surface::new(7, no_display);
        let (mut link, server) = pair();
        let mut driver = slow(Duration::from_millis(20));
        driver.fail = true;
        link.launch(-1, false, false).unwrap();
        // A window that is closing or unwinding still holds its link but no
        // longer polls it: the failure must not stay unread in the channel.
        let error = server.serve(&mut driver, &surface, None).unwrap_err();
        assert!(format!("{error:#}").contains("No completed rendered frame"));
        assert!(link.in_flight());
    }

    #[test]
    fn resize_and_selection_run_on_the_mono_thread_before_the_step() -> Result<()> {
        static ORDER: Mutex<Vec<(String, Option<thread::ThreadId>)>> = Mutex::new(Vec::new());
        extern "system" fn resize(width: u32, height: u32) {
            ORDER.lock().unwrap().push((
                format!("resize {width}x{height}"),
                Some(thread::current().id()),
            ));
        }
        let surface = Surface::new(7, no_display);
        surface.lock().follow = Some(super::super::Follow::default());
        let (mut link, server) = pair();
        let mut driver = slow(Duration::ZERO);
        let mono = thread::current().id();
        thread::scope(|scope| {
            let window = scope.spawn(move || -> Result<()> {
                link.resize(resize, [1280, 720])?;
                link.launch(0, true, false)?;
                while link.poll()?.is_none() {
                    thread::yield_now();
                }
                anyhow::ensure!(link.resize(resize, [800, 600]).is_ok());
                Ok(())
            });
            server.serve(&mut driver, &surface, None)?;
            window.join().unwrap()
        })?;
        let order = ORDER.lock().unwrap();
        assert_eq!(
            order
                .iter()
                .map(|(call, _)| call.as_str())
                .collect::<Vec<_>>(),
            ["resize 1280x720", "resize 800x600"]
        );
        assert!(order.iter().all(|(_, thread)| *thread == Some(mono)));
        assert_eq!(driver.calls, ["selected", "advance"]);
        assert_eq!(driver.speeds, [0]);
        assert_eq!(surface.lock().selected_actor(), Some(0xf000_0000_0000_0021));
        Ok(())
    }

    #[test]
    fn a_game_that_leaves_the_scene_ends_the_session_without_a_failure() -> Result<()> {
        struct Leaving(i64);
        impl WindowDriver for Leaving {
            fn advance(&mut self, _: i32) -> Result<i64> {
                self.0 += 25;
                Ok(self.0)
            }
            fn current_speed(&mut self) -> Result<i32> {
                Ok(0)
            }
            fn selected_actor(&mut self) -> Result<Option<u64>> {
                Ok(None)
            }
            fn ended(&mut self) -> Result<bool> {
                Ok(self.0 >= 50)
            }
        }
        let surface = Surface::new(7, no_display);
        let (mut link, server) = pair();
        let ticks = thread::scope(|scope| {
            let window = scope.spawn(move || -> Result<()> {
                for ended in [false, true] {
                    link.launch(-1, false, false)?;
                    let done = loop {
                        if let Some(done) = link.poll()? {
                            break done;
                        }
                        thread::yield_now();
                    };
                    anyhow::ensure!(done.ended == ended, "tick {}", done.ticks);
                }
                Ok(())
            });
            let ticks = server.serve(&mut Leaving(0), &surface, None);
            window.join().unwrap()?;
            ticks
        })?;
        assert_eq!(ticks, 50);
        Ok(())
    }

    #[test]
    fn a_closed_window_is_told_to_the_game_once_and_before_the_next_step() {
        #[derive(Default)]
        struct Asked(Vec<&'static str>);
        impl WindowDriver for Asked {
            fn advance(&mut self, _: i32) -> Result<i64> {
                self.0.push("advance");
                Ok(1)
            }
            fn current_speed(&mut self) -> Result<i32> {
                Ok(0)
            }
            fn selected_actor(&mut self) -> Result<Option<u64>> {
                Ok(None)
            }
            fn ask_to_quit(&mut self) -> Result<()> {
                self.0.push("quit?");
                Ok(())
            }
        }
        let surface = Surface::new(7, no_display);
        let (mut link, server) = pair();
        let mut game = Asked::default();
        thread::scope(|scope| {
            scope.spawn(move || {
                for closes in [false, true, false] {
                    if closes {
                        link.ask_game_to_quit();
                    }
                    link.launch(-1, false, false).unwrap();
                    settle(&mut link);
                }
            });
            server.serve(&mut game, &surface, None).unwrap();
        });
        assert_eq!(game.0, ["advance", "quit?", "advance", "advance"]);
    }

    /// Reads results until the server waits for the window again.
    fn settle(link: &mut Link) -> Vec<Completed> {
        let mut all = Vec::new();
        while link.in_flight() {
            match link.poll().unwrap() {
                Some(done) => all.push(done),
                None => thread::yield_now(),
            }
        }
        all
    }

    fn unseen_rig<R: Send>(
        frames: bool,
        window: impl FnOnce(Link, &Surface) -> R + Send,
    ) -> (R, i64, Vec<i32>) {
        let surface = Surface::new(7, no_display);
        let (link, server) = pair();
        let mut driver = Timed {
            surface: surface.clone(),
            ticks: 0,
            speeds: Vec::new(),
            frames,
        };
        let (seen, ticks) = thread::scope(|scope| {
            let window = scope.spawn(|| window(link, &surface));
            let ticks = server.serve(&mut driver, &surface, None).unwrap();
            (window.join().unwrap(), ticks)
        });
        (seen, ticks, driver.speeds)
    }

    #[test]
    fn an_unseen_window_starts_one_step_and_the_rest_follow_in_order() {
        let (seen, ticks, commands) = unseen_rig(true, |mut link, _| {
            link.set_unseen(true);
            link.set_limit(250);
            // A key that still waited when the window went out of sight.
            link.speeds().press(0);
            link.speeds().press(2);
            let first = link.speeds().next();
            link.launch(first, false, false).unwrap();
            settle(&mut link)
        });
        // One launch, ten steps: each has its own frame, clock and times.
        assert_eq!(ticks, 250);
        assert_eq!(commands, [0, 2, -1, -1, -1, -1, -1, -1, -1, -1]);
        assert_eq!(seen.iter().map(|d| d.command).collect::<Vec<_>>(), commands);
        for (n, done) in (1..).zip(&seen) {
            assert_eq!((done.ticks, done.goes_on), (n * 25, n < 10));
            assert_eq!(done.seconds, Some(done.ticks as f32));
        }
        assert!(seen.windows(2).all(|two| two[0].finished <= two[1].started));
        // These steps take no time, so only the interval holds them back.
        for two in seen.windows(2) {
            assert!(two[1].started - two[0].started >= UNSEEN_INTERVAL);
        }
    }

    #[test]
    fn a_step_slower_than_the_interval_is_not_held_back() {
        let started = Instant::now();
        let after = |millis| rest(started, started + Duration::from_millis(millis));
        assert_eq!(after(0), UNSEEN_INTERVAL);
        assert_eq!(after(10), UNSEEN_INTERVAL - Duration::from_millis(10));
        assert_eq!((after(17), after(80)), (Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn a_speed_the_game_lowers_unseen_is_requested_again() {
        use super::super::speed::tests::Game;
        struct Lowered(Game, Surface);
        impl WindowDriver for Lowered {
            fn advance(&mut self, speed: i32) -> Result<i64> {
                let ticks = self.0.advance(speed)?;
                if ticks == 5 {
                    self.0.speed = 1;
                }
                self.1.picture.frame().completed_seconds = Some(ticks as f32);
                Ok(ticks)
            }
            fn current_speed(&mut self) -> Result<i32> {
                self.0.current_speed()
            }
            fn selected_actor(&mut self) -> Result<Option<u64>> {
                Ok(None)
            }
        }
        let surface = Surface::new(7, no_display);
        let (mut link, server) = pair();
        let mut driver = Lowered(Game::new(), surface.clone());
        thread::scope(|scope| {
            scope.spawn(move || {
                link.speeds().kept = KeptSpeed::new(Some(3));
                link.set_unseen(true);
                link.set_limit(8);
                link.launch(-1, false, true).unwrap();
                assert_eq!(settle(&mut link).len(), 8);
            });
            server.serve(&mut driver, &surface, None).unwrap();
        });
        assert_eq!(driver.0.commands, [-1, 3, -1, -1, -1, 3, -1, -1]);
    }

    #[test]
    fn a_window_that_is_seen_again_starts_its_own_steps() {
        let (_, _, commands) = unseen_rig(true, |mut link, _| {
            link.set_unseen(true);
            link.launch(1, false, false).unwrap();
            for _ in 0..3 {
                while link.poll().unwrap().is_none() {
                    thread::yield_now();
                }
                assert!(link.in_flight());
                assert!(link.launch(1, false, false).is_err());
            }
            link.set_unseen(false);
            let rest = settle(&mut link);
            assert!(!rest.last().unwrap().goes_on);
            link.launch(3, false, false).unwrap();
            assert_eq!(settle(&mut link).len(), 1);
        });
        assert_eq!((commands[0], commands[commands.len() - 1]), (1, 3));
    }

    #[test]
    fn an_unseen_step_without_a_frame_is_the_last_one() {
        let (seen, ticks, _) = unseen_rig(false, |mut link, surface| {
            surface.picture.frame().completed_seconds = None;
            link.set_unseen(true);
            link.launch(-1, false, false).unwrap();
            settle(&mut link)
        });
        assert_eq!((seen.len(), seen[0].seconds, ticks), (1, None, 25));
    }

    #[test]
    fn a_window_that_closes_out_of_sight_ends_the_service() {
        let (_, ticks, commands) = unseen_rig(true, |mut link, _| {
            link.set_unseen(true);
            link.launch(-1, false, false).unwrap();
            while link.poll().unwrap().is_none() {
                thread::yield_now();
            }
        });
        assert_eq!(ticks, commands.len() as i64 * 25);
    }

    fn drain(keys: &mut SpeedKeys) -> Vec<i32> {
        std::iter::from_fn(|| Some(keys.next()).filter(|&s| s != -1)).collect()
    }

    #[test]
    fn speed_keys_pressed_during_a_step_reach_later_steps_one_at_a_time() {
        let mut keys = SpeedKeys::default();
        for speed in [-1, 2, 0, 3] {
            keys.press(speed);
        }
        assert_eq!(drain(&mut keys), [0, 3]);
        assert_eq!(keys.next(), -1);
        // Three pauses toggle once; a pause after the speed still applies.
        for speed in [0, 0, 0, 1, 0] {
            keys.press(speed);
        }
        assert_eq!(drain(&mut keys), [0, 1, 0]);
    }

    #[test]
    fn held_speed_keys_stay_bounded_and_keep_the_toggle_parity() {
        let mut keys = SpeedKeys::default();
        for n in 0..1000 {
            keys.press([0, 1, 0, 2, 3, 0][n % 6]);
            assert!(keys.queue.len() <= 3, "{:?}", keys.queue);
        }
        // 500 pause presses toggle an even number of times; 2 came last.
        assert_eq!(drain(&mut keys), [2]);
    }

    #[test]
    fn a_closed_window_ends_serving_and_a_stopped_server_fails_the_window() {
        let surface = Surface::new(7, no_display);
        let (link, server) = pair();
        drop(link);
        assert_eq!(
            server
                .serve(&mut slow(Duration::ZERO), &surface, None)
                .unwrap(),
            0
        );
        let (mut link, server) = pair();
        link.launch(-1, false, false).unwrap();
        drop(server);
        assert!(link.poll().is_err());
    }
}
