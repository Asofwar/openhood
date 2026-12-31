//! The event loop of the live window: `eframe::run_native` with a handler of
//! ours around eframe's.
//!
//! Vulkan forbids a submission beside the wait for the whole device with which
//! wgpu replaces or drops a surface. eframe does both inside its handler, so
//! ours holds the other threads back first.

use std::cell::RefCell;

use anyhow::{anyhow, Result};
use eframe::{AppCreator, EframeWinitApplication, NativeOptions, UserEvent};
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    platform::run_on_demand::EventLoopExtRunOnDemand,
    window::WindowId,
};

use super::surface_setup;

thread_local! {
    /// winit allows one event loop, which all windows of a thread share.
    static EVENT_LOOP: RefCell<Option<EventLoop<UserEvent>>> = const { RefCell::new(None) };
    /// Why eframe left its event loop. It tells this only to the log.
    static REASON: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Notes an error that eframe logs.
pub(super) fn note_error(message: String) {
    REASON.set(Some(message));
}

/// Opens one window and returns when it has closed. The app has to call
/// [`surface_setup::lift`] before it waits for another thread, and
/// [`surface_setup::close`] when eframe tells it that it exits.
pub(super) fn run(title: &str, options: NativeOptions, creator: AppCreator<'_>) -> Result<()> {
    surface_setup::open();
    REASON.set(None);
    let creator: AppCreator<'_> = Box::new(|context| {
        // The first setup is done.
        surface_setup::lift();
        creator(context)
    });
    let application = run_with(title, options, creator, |eframe| Application {
        eframe: Some(eframe),
        failed: false,
    })?;
    if application.failed {
        let reason = REASON.take();
        return Err(anyhow!(
            reason.unwrap_or_else(|| "eframe gave no reason".to_owned())
        ));
    }
    Ok(())
}

fn run_with<'a, H: ApplicationHandler<UserEvent>>(
    title: &str,
    mut options: NativeOptions,
    creator: AppCreator<'a>,
    wrap: impl FnOnce(EframeWinitApplication<'a>) -> H,
) -> Result<H> {
    EVENT_LOOP.with_borrow_mut(|event_loop| {
        let event_loop = match event_loop {
            Some(event_loop) => event_loop,
            None => {
                let mut builder = EventLoop::with_user_event();
                if let Some(hook) = options.event_loop_builder.take() {
                    hook(&mut builder);
                }
                event_loop.insert(builder.build()?)
            }
        };
        let mut handler = wrap(eframe::create_native(title, options, creator, event_loop));
        event_loop.run_app_on_demand(&mut handler)?;
        Ok(handler)
    })
}

/// Lets the other threads go on when an event is over, also after a panic.
struct Event;

impl Drop for Event {
    fn drop(&mut self) {
        surface_setup::lift();
    }
}

struct Application<'a> {
    /// `None` only while this is dropped.
    eframe: Option<EframeWinitApplication<'a>>,
    /// eframe left the loop with its app still open, which only an error does.
    failed: bool,
}

impl<'a> Application<'a> {
    /// Hands one event to eframe. Any of them may paint or close the window.
    fn pass_on(&mut self, handle: impl FnOnce(&mut EframeWinitApplication<'a>)) {
        let _event = Event;
        if let Some(eframe) = &mut self.eframe {
            handle(eframe);
        }
    }
}

impl Drop for Application<'_> {
    /// After a panic the surface is still there and goes with eframe.
    fn drop(&mut self) {
        let _event = Event;
        if !surface_setup::is_closed() {
            surface_setup::pause();
        }
        self.eframe = None;
    }
}

impl ApplicationHandler<UserEvent> for Application<'_> {
    /// Opens the window with its first surface.
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.pass_on(|eframe| {
            surface_setup::pause();
            eframe.resumed(event_loop);
        });
    }

    /// eframe sets the surface up for a new size and then paints at once. A
    /// new scale does not touch the surface, a new size follows it.
    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        self.pass_on(|eframe| {
            if matches!(event, WindowEvent::Resized(_)) {
                surface_setup::pause();
            }
            eframe.window_event(event_loop, id, event);
        });
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.failed = !surface_setup::is_closed();
        self.pass_on(|eframe| eframe.exiting(event_loop));
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        self.pass_on(|eframe| eframe.new_events(event_loop, cause));
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        self.pass_on(|eframe| eframe.user_event(event_loop, event));
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, id: DeviceId, event: DeviceEvent) {
        self.pass_on(|eframe| eframe.device_event(event_loop, id, event));
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.pass_on(|eframe| eframe.about_to_wait(event_loop));
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.pass_on(|eframe| eframe.suspended(event_loop));
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.pass_on(|eframe| eframe.memory_warning(event_loop));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::{
        super::{device::DeviceLoss, wgpu, window::event_loop_on_any_thread},
        *,
    };
    use eframe::{egui, egui_wgpu};
    use std::{
        cell::Cell,
        panic::{catch_unwind, AssertUnwindSafe},
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        thread,
        time::Duration,
    };
    use winit::{dpi::PhysicalSize, window::Window};

    const SETUPS: u32 = 60;

    #[derive(Default)]
    struct Seen {
        /// eframe has just set the surface up for a new size.
        resized: Cell<bool>,
        setups: Cell<u32>,
        /// Setups after which a worker held a permit.
        beside: Cell<u32>,
        refused: Cell<u32>,
    }

    /// Notes the event that eframe gets next.
    struct Watch<'a, H>(H, &'a Seen);

    impl<H: ApplicationHandler<UserEvent>> ApplicationHandler<UserEvent> for Watch<'_, H> {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            self.0.resumed(event_loop);
        }
        fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
            self.1.resized.set(matches!(event, WindowEvent::Resized(_)));
            self.0.window_event(event_loop, id, event);
            // A repair of the bare eframe ends with its event too.
            surface_setup::lift();
        }
        fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
            self.0.new_events(event_loop, cause);
        }
        fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
            self.0.user_event(event_loop, event);
        }
        fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
            self.0.about_to_wait(event_loop);
        }
        fn exiting(&mut self, event_loop: &ActiveEventLoop) {
            self.0.exiting(event_loop);
        }
    }

    /// Asks for another size after each setup.
    struct Resizes<'a> {
        window: Arc<Window>,
        loss: DeviceLoss,
        repair: surface_setup::Repair,
        seen: &'a Seen,
    }

    impl eframe::App for Resizes<'_> {
        /// The first call of ours after a setup.
        fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
            let seen = self.seen;
            let first = seen.setups.get() == 0;
            if seen.resized.take() || first {
                let beside = !first && surface_setup::turns().0 > 0;
                seen.beside.set(seen.beside.get() + u32::from(beside));
                seen.setups.set(seen.setups.get() + 1);
                let side = 300 + 100 * (seen.setups.get() % 5);
                let _ = self
                    .window
                    .request_inner_size(PhysicalSize::new(side, side));
            }
            surface_setup::lift();
            if seen.setups.get() > SETUPS || self.loss.is_lost() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint_after(Duration::from_millis(20));
        }
        fn raw_input_hook(&mut self, _: &egui::Context, _: &mut egui::RawInput) {
            // As in `Repair::begin_frame`, but `logic` has to see the pause.
            self.repair = Default::default();
        }
        fn ui(&mut self, _: &mut egui::Ui, frame: &mut eframe::Frame) {
            let current = frame.wgpu_surface_config();
            if let Some(config) = self.repair.end_pass(self.loss.refused(), current) {
                self.seen.refused.set(self.seen.refused.get() + 1);
                frame.set_wgpu_surface_config(config);
            }
        }
        fn on_exit(&mut self) {
            surface_setup::close();
        }
    }

    fn options(setup: &egui_wgpu::WgpuSetupExisting, loss: &DeviceLoss) -> NativeOptions {
        NativeOptions {
            renderer: eframe::Renderer::Wgpu,
            viewport: egui::ViewportBuilder::default()
                .with_position([-9000., -9000.])
                .with_active(false),
            wgpu_options: egui_wgpu::WgpuConfiguration {
                wgpu_setup: setup.clone().into(),
                ..loss.refused().configuration()
            },
            event_loop_builder: Some(Box::new(event_loop_on_any_thread)),
            ..Default::default()
        }
    }

    #[test]
    #[ignore = "requires a desktop and a DX12 adapter, opens windows outside the screen"]
    fn no_surface_is_set_up_while_a_worker_may_submit() -> Result<()> {
        // Never Vulkan: this load made the driver reset the user's GPU.
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::DX12;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let loss = DeviceLoss::watch(&device, &adapter.get_info());
        let setup = egui_wgpu::WgpuSetupExisting {
            instance,
            adapter,
            device: device.clone(),
            queue: queue.clone(),
        };

        // An error of eframe is still the result, and another window opens after it.
        let failed = run(
            "fails",
            options(&setup, &loss),
            Box::new(|_| Err("no app".into())),
        );
        let failed = failed.unwrap_err().to_string();
        assert!(failed.contains("no app"), "{failed}");

        struct End<'a>(&'a AtomicBool);
        impl Drop for End<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let end = AtomicBool::new(false);
        let (with, without) = (Seen::default(), Seen::default());
        thread::scope(|scope| -> Result<()> {
            let _end = End(&end);
            scope.spawn(|| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: 1 << 24,
                    usage: wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                while !end.load(Ordering::Acquire) && !loss.is_lost() {
                    let _permit = surface_setup::work();
                    for _ in 0..8 {
                        let mut encoder = device.create_command_encoder(&Default::default());
                        encoder.clear_buffer(&buffer, 0, None);
                        queue.submit([encoder.finish()]);
                    }
                }
            });
            for (seen, guarded) in [(&with, true), (&without, false)] {
                surface_setup::open();
                if !guarded {
                    // wgpu cannot paint a surface whose first setup was refused.
                    surface_setup::pause();
                }
                let app: AppCreator<'_> = Box::new(|context| {
                    assert_eq!(surface_setup::turns(), (0, 1), "the first setup");
                    surface_setup::lift();
                    let window = context.winit_window().ok_or("no window")?;
                    Ok(Box::new(Resizes {
                        window: Arc::clone(window),
                        loss: loss.clone(),
                        repair: Default::default(),
                        seen,
                    }))
                });
                if guarded {
                    let ran = run_with("with", options(&setup, &loss), app, |eframe| {
                        let application = Application {
                            eframe: Some(eframe),
                            failed: false,
                        };
                        Watch(application, seen)
                    })?;
                    assert!(!ran.0.failed);
                } else {
                    run_with("without", options(&setup, &loss), app, |eframe| {
                        Watch(eframe, seen)
                    })?;
                }
                assert!(surface_setup::is_closed() && !loss.is_lost());
                eprintln!(
                    "our handler {guarded}: {} setups, {} beside a permit, {} refused",
                    seen.setups.get() - 1,
                    seen.beside.get(),
                    seen.refused.get()
                );
            }
            // A panic ends the window with its surface, and the workers go on.
            let open = || {
                run(
                    "panics",
                    options(&setup, &loss),
                    Box::new(|_| panic!("no app")),
                )
            };
            assert!(catch_unwind(AssertUnwindSafe(open)).is_err());
            assert_eq!(surface_setup::turns().1, 0);
            Ok(())
        })?;
        assert!(with.setups.get() > SETUPS && without.setups.get() > SETUPS);
        assert_eq!((with.beside.get(), with.refused.get()), (0, 0));
        assert!(without.beside.get() > 0);
        Ok(())
    }
}
