//! Set the window's surface up while other threads send work to its device.
//!
//! wgpu waits for the device before it sets a surface up, and refuses when
//! another thread submitted meanwhile. Vulkan even forbids such a submission.
//! So the other threads hold their work back while [`pause`] is in force:
//! [`super::event_loop`] takes it before eframe sets a surface up or drops it.
//! A wait has a limit, so a refusal is still possible. It is noted, and
//! [`Repair`] lets egui set the surface up again before the next paint.

use std::{
    cell::{Cell, RefCell},
    error::Error,
    marker::PhantomData,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

use eframe::egui_wgpu::{SurfaceConfig, SurfaceErrorAction, WgpuConfiguration};

use super::wgpu;

/// How long the window and the workers wait for each other. The work goes on
/// after it, so that a wait in a circle can never stop the game.
const TURN_WAIT: Duration = Duration::from_secs(5);

/// The work of all threads that submit beside the window.
static WORK: Turns = Turns::new();

thread_local! {
    /// The permits of this thread.
    static HELD: Cell<usize> = const { Cell::new(0) };
    /// The pause that this window thread has taken.
    static PAUSE: RefCell<Option<Quiet<'static>>> = const { RefCell::new(None) };
    /// Whether the app of this thread's window was told that it exits.
    static CLOSED: Cell<bool> = const { Cell::new(false) };
}

/// Holds the work of the other threads back until [`lift`], and waits for the
/// work under way.
pub(super) fn pause() {
    if PAUSE.with_borrow(Option::is_none) {
        let quiet = WORK.quiet(TURN_WAIT);
        PAUSE.set(Some(quiet));
    }
}

/// Lets the other threads go on. The window may wait for them after it.
pub(super) fn lift() {
    drop(PAUSE.take());
}

/// A new window begins on this thread.
pub(super) fn open() {
    CLOSED.set(false);
}

/// The app exits. eframe drops the surface next, within the same event.
pub(super) fn close() {
    CLOSED.set(true);
    pause();
}

pub(super) fn is_closed() -> bool {
    CLOSED.get()
}

/// How many permits and how many pauses are out.
#[cfg(all(test, windows))]
pub(super) fn turns() -> (usize, usize) {
    let state = WORK.lock();
    (state.working, state.quiet)
}

/// Tells that this thread may submit until the permit is dropped. A thread
/// holds one at most, and none while it waits for the scripts.
pub(super) fn work() -> Permit<'static> {
    WORK.work(TURN_WAIT)
}

/// Runs a long job that submits only with a permit of its own. The window need
/// not wait for it: the permit of this thread is given back meanwhile.
pub(super) fn rest<T>(job: impl FnOnce() -> T) -> T {
    WORK.rest(TURN_WAIT, job)
}

#[derive(Default)]
struct State {
    working: usize,
    quiet: usize,
}

struct Turns {
    state: Mutex<State>,
    changed: Condvar,
}

impl Turns {
    const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                working: 0,
                quiet: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait(&self, limit: Duration, blocked: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        self.changed
            .wait_timeout_while(self.lock(), limit, |state| blocked(state))
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    fn work(&self, limit: Duration) -> Permit<'_> {
        self.wait(limit, |state| state.quiet > 0).working += 1;
        HELD.set(HELD.get() + 1);
        Permit(self, PhantomData)
    }

    fn rest<T>(&self, limit: Duration, job: impl FnOnce() -> T) -> T {
        /// Takes the permits again, also when the job panics.
        struct Back<'a>(&'a Turns, usize, Duration);
        impl Drop for Back<'_> {
            fn drop(&mut self) {
                for _ in 0..self.1 {
                    std::mem::forget(self.0.work(self.2));
                }
            }
        }
        let held = HELD.replace(0);
        self.lock().working -= held;
        self.changed.notify_all();
        let _back = Back(self, held, limit);
        job()
    }

    /// Lets no new work begin and waits for the work under way.
    fn quiet(&self, limit: Duration) -> Quiet<'_> {
        self.lock().quiet += 1;
        let quiet = Quiet(self);
        drop(self.wait(limit, |state| state.working > 0));
        quiet
    }
}

/// Stays on its thread, which [`rest`] relies on.
pub(super) struct Permit<'a>(&'a Turns, PhantomData<*const ()>);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        HELD.set(HELD.get() - 1);
        self.0.lock().working -= 1;
        self.0.changed.notify_all();
    }
}

struct Quiet<'a>(&'a Turns);

impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        self.0.lock().quiet -= 1;
        self.0.changed.notify_all();
    }
}

/// Whether the surface on one device has to be set up again.
#[derive(Clone, Default)]
pub(super) struct Refused(Arc<AtomicBool>);

impl Refused {
    /// Notes a refused setup. Every other error that no scope takes stays
    /// fatal, with the words of wgpu.
    pub(super) fn watch(&self, device: &wgpu::Device) {
        let refused = self.clone();
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            if is_refused_setup(&error) {
                refused.0.store(true, Ordering::Release);
            } else {
                log::error!(target: "wgpu::backend::wgpu_core", "Handling wgpu errors as fatal by default");
                panic!("wgpu error: {error}\n");
            }
        }));
    }

    /// Whether a setup was refused since the last call.
    pub(super) fn take(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }

    /// egui sets an outdated surface up right after this decision. It makes a
    /// lost one anew at the start of the next paint and uses it at once, so the
    /// workers have to be quiet for that paint.
    pub(super) fn configuration(&self) -> WgpuConfiguration {
        let refused = self.clone();
        let mut configuration = WgpuConfiguration::default();
        let decide = configuration.on_surface_status;
        configuration.on_surface_status = Arc::new(move |status| {
            let action = decide(status);
            match action {
                SurfaceErrorAction::Reconfigure => pause(),
                SurfaceErrorAction::RecreateSurface => refused.0.store(true, Ordering::Release),
                SurfaceErrorAction::SkipFrame => {}
            }
            action
        });
        configuration
    }
}

fn is_refused_setup(error: &wgpu::Error) -> bool {
    use wgpu::wgc::present::ConfigureSurfaceError;
    let mut cause = error.source();
    while let Some(error) = cause {
        if let Some(error) = error.downcast_ref() {
            return matches!(error, ConfigureSurfaceError::GpuWaitTimeout);
        }
        cause = error.source();
    }
    false
}

/// Has a refused setup done again in the paint that follows an egui pass.
#[derive(Default)]
pub(super) struct Repair {
    /// The paint of this frame sets the surface up. egui may run several
    /// passes before it.
    in_frame: bool,
}

impl Repair {
    pub(super) fn begin_frame(&mut self) {
        self.in_frame = false;
        lift();
    }

    /// Ends a pass. After this the thread only paints. Returns the
    /// configuration that makes egui set the surface up.
    pub(super) fn end_pass(
        &mut self,
        refused: &Refused,
        current: Option<SurfaceConfig>,
    ) -> Option<SurfaceConfig> {
        let again = refused.take();
        self.in_frame |= again;
        if self.in_frame {
            let started = Instant::now();
            pause();
            eprintln!(
                "LIVE_WINDOW_SURFACE_AGAIN waited_ms={}",
                started.elapsed().as_millis()
            );
        }
        current.filter(|_| again).map(same_but_unequal)
    }
}

/// egui sets the surface up again only for a configuration that differs.
/// Without a number wgpu takes two frames, so these two mean the same.
fn same_but_unequal(mut config: SurfaceConfig) -> SurfaceConfig {
    config.desired_maximum_frame_latency = match config.desired_maximum_frame_latency {
        None => Some(2),
        Some(_) => None,
    };
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context, Result};
    use std::{sync::atomic::AtomicUsize, thread};

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn work_begins_only_after_the_quiet_and_the_quiet_only_after_the_work() {
        let turns = Turns::new();
        let submitted = AtomicUsize::new(0);
        thread::scope(|scope| {
            let permit = turns.work(LONG);
            let window = scope.spawn(|| {
                let quiet = turns.quiet(LONG);
                let before = submitted.load(Ordering::SeqCst);
                thread::sleep(Duration::from_millis(50));
                let after = submitted.load(Ordering::SeqCst);
                drop(quiet);
                (before, after)
            });
            while turns.lock().quiet == 0 {
                thread::yield_now();
            }
            let worker = scope.spawn(|| {
                let _permit = turns.work(LONG);
                submitted.fetch_add(1, Ordering::SeqCst);
            });
            submitted.fetch_add(1, Ordering::SeqCst);
            drop(permit);
            assert_eq!(window.join().unwrap(), (1, 1));
            worker.join().unwrap();
        });
        assert_eq!(submitted.into_inner(), 2);
    }

    #[test]
    fn threads_that_wait_in_a_circle_go_on() {
        let turns = Turns::new();
        let _permit = turns.work(LONG);
        let _quiet = turns.quiet(Duration::from_millis(10));
        let _nested = turns.work(Duration::from_millis(10));
        assert_eq!(turns.lock().working, 2);
    }

    #[test]
    fn the_window_gets_its_turn_during_a_long_job_of_a_worker() {
        let turns = Turns::new();
        let permit = turns.work(LONG);
        turns.rest(LONG, || {
            assert_eq!(turns.lock().working, 0);
            // A submission of the job takes a permit of its own.
            drop(turns.work(LONG));
            drop(turns.quiet(LONG));
        });
        assert_eq!(turns.lock().working, 1);
        let job = || turns.rest(LONG, || panic!("the job failed"));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err());
        assert_eq!(turns.lock().working, 1);
        drop(permit);
        // Without a permit there is nothing to give back.
        turns.rest(LONG, || ());
        assert_eq!(turns.lock().working, 0);
    }

    /// The renderer opens a lot within a request, and the window is set up.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_BOOT_SAVE and a GPU"]
    fn the_window_does_not_wait_while_the_renderer_opens_a_lot() -> Result<()> {
        use super::super::{SavedLotSelection, SavedSceneRenderer};
        use std::path::Path;

        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
        let home = SavedLotSelection::open(Path::new(&save))?;
        let mut renderer = SavedSceneRenderer::open()?;
        let opened = AtomicBool::new(false);
        let _permit = work();
        thread::scope(|scope| {
            let window = scope.spawn(|| {
                let _quiet = WORK.quiet(LONG);
                opened.load(Ordering::Acquire)
            });
            let result = renderer.open_now(Path::new(&game), &home, None);
            opened.store(true, Ordering::Release);
            // Otherwise a window that still waits would do so for a minute.
            rest(|| assert!(!window.join().unwrap(), "the window waited for the lot"));
            result
        })
    }

    #[test]
    fn a_refused_setup_is_repeated_once_and_stays_quiet_for_the_whole_frame() {
        let paused = || PAUSE.with_borrow(Option::is_some);
        let refused = Refused::default();
        let config = SurfaceConfig::HIGH_THROUGHPUT;
        let mut repair = Repair::default();
        repair.begin_frame();
        assert!(repair.end_pass(&refused, Some(config)).is_none());
        assert!(!paused());
        refused.0.store(true, Ordering::Release);
        lift();
        let next = repair.end_pass(&refused, Some(config)).unwrap();
        assert!(next != config && same_but_unequal(next) == config);
        // A second pass of this frame keeps the new configuration.
        lift();
        assert!(!paused());
        assert!(repair.end_pass(&refused, Some(next)).is_none());
        assert!(paused());
        repair.begin_frame();
        assert!(!paused());
        assert!(repair.end_pass(&refused, Some(next)).is_none());
        assert!(!paused());
    }
}

/// A real window beside a thread that submits.
#[cfg(all(test, windows))]
mod device_tests {
    use super::{super::device::DeviceLoss, *};
    use anyhow::{Context, Result};
    use eframe::{egui, egui_wgpu};
    use std::{num::NonZeroU32, thread};
    use winit::{
        application::ApplicationHandler,
        dpi::PhysicalSize,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, EventLoop},
        platform::windows::EventLoopBuilderExtWindows,
        window::{Window, WindowId},
    };

    /// Paints a hidden window the way eframe does, at a new size each time.
    struct Resizes {
        configuration: WgpuConfiguration,
        refused: Refused,
        turns: u32,
        result: Option<Result<u32>>,
    }

    impl Resizes {
        fn run(&self, event_loop: &ActiveEventLoop) -> Result<u32> {
            let attributes = Window::default_attributes().with_visible(false);
            let window = Arc::new(event_loop.create_window(attributes)?);
            let ctx = egui::Context::default();
            let id = egui::ViewportId::ROOT;
            let mut refusals = 0;
            // Each painter opens the window's surface anew.
            for opened in 0..self.turns {
                let mut painter = pollster::block_on(egui_wgpu::winit::Painter::new(
                    ctx.clone(),
                    self.configuration.clone(),
                    false,
                    Default::default(),
                ));
                let mut repair = Repair::default();
                pollster::block_on(painter.set_window(id, Some(Arc::clone(&window))))?;
                for turn in 0..20 {
                    if turn > 0 {
                        let side = 300 + 100 * ((opened + turn) % 5);
                        let _ = window.request_inner_size(PhysicalSize::new(side, side));
                        let size = window.inner_size();
                        let width = NonZeroU32::new(size.width).context("no width")?;
                        let height = NonZeroU32::new(size.height).context("no height")?;
                        painter.on_window_resized(id, width, height);
                    }
                    let size = window.inner_size();
                    let rect = egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(size.width as f32, size.height as f32),
                    );
                    repair.begin_frame();
                    let input = egui::RawInput {
                        screen_rect: Some(rect),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        ui.painter().rect_filled(rect, 0., egui::Color32::WHITE);
                    });
                    let current = painter.surface_config();
                    if let Some(config) = repair.end_pass(&self.refused, Some(current)) {
                        refusals += 1;
                        painter.set_surface_config(config);
                    }
                    let shapes = ctx.tessellate(output.shapes, 1.);
                    painter.paint_and_update_textures(
                        id,
                        1.,
                        [0.; 4],
                        &shapes,
                        &mut output.textures_delta,
                        Vec::new(),
                        &window,
                    );
                }
            }
            Ok(refusals)
        }
    }

    impl ApplicationHandler for Resizes {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.result.is_none() {
                self.result = Some(self.run(event_loop));
            }
            event_loop.exit();
        }
        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }

    #[test]
    #[ignore = "requires a desktop and a DX12 adapter, opens a hidden window"]
    fn a_surface_is_set_up_while_another_thread_submits_without_a_pause() -> Result<()> {
        // Always DX12. With Vulkan this load made the NVIDIA driver 635.05 reset
        // the GPU in some runs. wgpu refuses the setup before any backend.
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::DX12;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let loss = DeviceLoss::watch(&device, &adapter.get_info());
        let refused = loss.refused().clone();
        let mut configuration = refused.configuration();
        configuration.wgpu_setup = egui_wgpu::WgpuSetupExisting {
            instance,
            adapter,
            device: device.clone(),
            queue: queue.clone(),
        }
        .into();
        let mut resizes = Resizes {
            configuration,
            refused,
            turns: 20,
            result: None,
        };
        let event_loop = EventLoop::builder().with_any_thread(true).build()?;
        let end = AtomicBool::new(false);
        struct End<'a>(&'a AtomicBool);
        impl Drop for End<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let submitted = thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: 1 << 24,
                    usage: wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let mut submitted = 0_u32;
                while !end.load(Ordering::Acquire) {
                    // One request of the render worker has several submissions.
                    let _permit = work();
                    for _ in 0..8 {
                        let mut encoder = device.create_command_encoder(&Default::default());
                        encoder.clear_buffer(&buffer, 0, None);
                        queue.submit([encoder.finish()]);
                        submitted += 1;
                    }
                }
                submitted
            });
            let end = End(&end);
            let run = event_loop.run_app(&mut resizes);
            drop(end);
            run.map(|()| worker.join().unwrap())
        })?;
        let refusals = resizes.result.context("the window never opened")??;
        eprintln!("400 setups, {refusals} refused, {submitted} submissions beside them");
        anyhow::ensure!(refusals > 0, "the race did not happen");
        Ok(())
    }
}
