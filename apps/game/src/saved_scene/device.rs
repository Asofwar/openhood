//! Tell why the GPU device was lost, and when another one is still worth building.

use std::{
    collections::VecDeque,
    fmt::Write as _,
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Once,
    },
    time::{Duration, Instant},
};

use anyhow::{anyhow, Result};

use super::{event_loop, surface_setup::Refused, wgpu};

/// Seconds before each attempt to build a device again. A machine at its limit
/// gets more time with every loss or failure in [`WINDOW`], then no more devices.
const PAUSES: [u64; 8] = [0, 1, 5, 15, 30, 60, 60, 60];
const WINDOW: Duration = Duration::from_secs(600);
/// Stack lines printed with a loss: enough to pass wgpu and name our caller.
const STACK_LINES: usize = 40;
/// How long a failed frame waits for the news of a loss. wgpu refuses work on
/// a lost device before the callback runs, and a destroyed device releases all
/// its resources in between. A failure of another kind ends the session anyway.
const NEWS: Duration = Duration::from_secs(5);

/// Latches the loss of the GPU device that the window shares with the render
/// worker. egui's renderer panics on its next buffer upload to a lost device,
/// so the window must stop painting as soon as the latch is set.
#[derive(Clone, Default)]
pub(super) struct DeviceLoss(Arc<AtomicBool>, Refused);

impl DeviceLoss {
    /// Takes the device's only loss callback and logs the loss once.
    ///
    /// wgpu calls it inside the call that failed, so the stack names that
    /// call. The Vulkan backend itself drops the `VkResult`.
    pub(super) fn watch(device: &wgpu::Device, adapter: &wgpu::AdapterInfo) -> Self {
        log_backend_errors();
        let loss = Self::default();
        loss.1.watch(device);
        let lost = loss.0.clone();
        let adapter = format!(
            "backend={:?} adapter={:?} driver={:?} {:?}",
            adapter.backend, adapter.name, adapter.driver, adapter.driver_info
        );
        device.set_device_lost_callback(move |reason, message| {
            if !lost.swap(true, Ordering::AcqRel) {
                let thread = std::thread::current();
                eprintln!(
                    "LIVE_WINDOW_DEVICE_LOST reason={reason:?} message={message} {adapter} thread={}\n{}",
                    thread.name().unwrap_or("unnamed"),
                    stack(&std::backtrace::Backtrace::force_capture().to_string())
                );
            }
        });
        loss
    }

    /// Tells when the window's surface on this device has to be set up again.
    pub(super) fn refused(&self) -> &Refused {
        &self.1
    }

    /// Whether both belong to one device. wgpu compares devices by an id that
    /// starts again in every instance, so a new device equals the lost one.
    pub(super) fn same_device(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(super) fn is_lost(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// Whether a frame failed because of a loss that may just be coming in.
    fn explains_failure(&self) -> bool {
        let failed = Instant::now();
        while !self.is_lost() && failed.elapsed() < NEWS {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.is_lost()
    }

    #[cfg(test)]
    pub(super) fn lose(&self) {
        self.0.store(true, Ordering::Release);
    }
}

/// The function names of a formatted backtrace, without their source lines.
fn stack(backtrace: &str) -> String {
    let mut lines = String::new();
    let frames = backtrace.lines().filter(|line| {
        let line = line.trim_start();
        !line.starts_with("at ") && !line.contains("backtrace::")
    });
    for line in frames.take(STACK_LINES) {
        let _ = writeln!(lines, "LIVE_WINDOW_DEVICE_LOST_AT {}", line.trim());
    }
    lines
}

/// Prints the errors that wgpu's backends only write to the `log` facade. The
/// DX12 backend names the failed call and its `HRESULT` there.
fn log_backend_errors() {
    struct Backend;
    impl log::Log for Backend {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() == log::Level::Error && metadata.target().starts_with("wgpu")
        }
        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) {
                eprintln!("GPU_ERROR {}: {}", record.target(), record.args());
            } else if record.level() == log::Level::Error && record.target().starts_with("eframe") {
                event_loop::note_error(record.args().to_string());
            }
        }
        fn flush(&self) {}
    }
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if log::set_logger(&Backend).is_ok() {
            log::set_max_level(log::LevelFilter::Error);
        }
    });
}

/// What the driver itself says about a device. wgpu also gives up a device
/// that the driver still serves.
pub(super) fn driver_state(device: &wgpu::Device) -> String {
    #[cfg(not(target_vendor = "apple"))]
    // SAFETY: the fence belongs to this call. It is never submitted, and it is
    // destroyed before the guard that keeps the device alive.
    if let Some(vulkan) = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() } {
        let raw = vulkan.raw_device();
        let status = unsafe {
            raw.create_fence(&Default::default(), None)
                .and_then(|fence| {
                    let status = raw.get_fence_status(fence);
                    raw.destroy_fence(fence, None);
                    status
                })
        };
        return match status {
            Ok(_) => "alive".to_owned(),
            Err(error) => format!("vk={error:?}"),
        };
    }
    #[cfg(windows)]
    // SAFETY: the call only reads the state of a device that the guard keeps alive.
    if let Some(dx12) = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() } {
        return match unsafe { dx12.raw_device().GetDeviceRemovedReason() } {
            Ok(()) => "alive".to_owned(),
            Err(error) => format!("removed_reason={error:?}"),
        };
    }
    "unknown".to_owned()
}

/// GPU bytes for the objects of one lot. The main view of a full lot and its
/// reflection do not fit into the base budget together, and then each capture
/// uploads models again; the largest home seen so far needs about 400 MiB.
/// A card with little memory keeps the base.
/// So does one that was `lost` before, perhaps for want of memory.
pub(super) fn object_budget(adapter: &wgpu::Adapter, lost: bool) -> u64 {
    object_budget_for(adapter.get_info().device_type, own_memory(adapter), lost)
}

fn object_budget_for(kind: wgpu::DeviceType, own_memory: Option<u64>, lost: bool) -> u64 {
    /// The object budget is a small part of such a card even with several lots open.
    const ENOUGH: u64 = 4 << 30;
    let large = !lost
        && kind == wgpu::DeviceType::DiscreteGpu
        && own_memory.is_some_and(|bytes| bytes >= ENOUGH - ENOUGH / 16);
    if large {
        448 << 20
    } else {
        super::ASSET_BUDGET as u64
    }
}

/// GPU bytes for the composed colors of all Sims. One Sim in full quality has
/// 19 to 36 MiB, so the base budget holds about ten of them. A sixteenth of a
/// card's own memory leaves the rest to the world. After a loss the Sims keep
/// to the base, like the objects.
pub(super) fn sim_budget(adapter: &wgpu::Adapter, lost: bool) -> usize {
    sim_budget_for(adapter.get_info().device_type, own_memory(adapter), lost)
}

fn sim_budget_for(kind: wgpu::DeviceType, own_memory: Option<u64>, lost: bool) -> usize {
    const MOST: usize = 1 << 30;
    let share = own_memory
        .filter(|_| !lost && kind == wgpu::DeviceType::DiscreteGpu)
        .map_or(0, |bytes| usize::try_from(bytes / 16).unwrap_or(MOST));
    share.clamp(super::ASSET_BUDGET, MOST)
}

/// Memory of the card itself, without what it borrows from the system.
fn own_memory(adapter: &wgpu::Adapter) -> Option<u64> {
    #[cfg(not(target_vendor = "apple"))]
    // SAFETY: the calls only read the properties of an adapter that the guard keeps alive.
    if let Some(vulkan) = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() } {
        const DEVICE_LOCAL: u32 = 1;
        let instance = vulkan.shared_instance().raw_instance();
        let memory =
            unsafe { instance.get_physical_device_memory_properties(vulkan.raw_physical_device()) };
        return memory.memory_heaps[..memory.memory_heap_count as usize]
            .iter()
            .filter(|heap| heap.flags.as_raw() & DEVICE_LOCAL != 0)
            .map(|heap| heap.size)
            .max();
    }
    #[cfg(windows)]
    // SAFETY: as above.
    if let Some(dx12) = unsafe { adapter.as_hal::<wgpu::hal::api::Dx12>() } {
        let description = unsafe { dx12.raw_adapter().GetDesc() };
        return description
            .ok()
            .map(|description| description.DedicatedVideoMemory as u64);
    }
    None
}

/// Whether a lost device may be replaced now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Next {
    Now,
    Later,
    /// Too many attempts in a short time.
    Never,
}

/// The recent attempts to replace a lost device.
#[derive(Default)]
pub(super) struct Retry {
    attempts: VecDeque<Instant>,
    due: Option<Instant>,
}

impl Retry {
    /// Asked at `now` while the device is lost. [`Next::Now`] counts as an attempt.
    pub(super) fn next(&mut self, now: Instant) -> Next {
        while self
            .attempts
            .front()
            .is_some_and(|&attempt| now.saturating_duration_since(attempt) > WINDOW)
        {
            self.attempts.pop_front();
        }
        let Some(&pause) = PAUSES.get(self.attempts.len()) else {
            return Next::Never;
        };
        let due = *self.due.get_or_insert(now + Duration::from_secs(pause));
        if now < due {
            return Next::Later;
        }
        self.due = None;
        self.attempts.push_back(now);
        Next::Now
    }
}

/// The owner of a GPU device that can be built again.
pub(super) trait Rebuild {
    fn loss(&self) -> &DeviceLoss;
    fn retry(&mut self) -> &mut Retry;
    /// Replaces the device. A failure leaves the lost one in place.
    fn reopen(&mut self) -> Result<()>;

    /// Builds the device again if it was lost and an attempt is due.
    /// [`Next::Now`] means that there is a working device. wgpu panics when
    /// the new device is lost while it is set up, so a panic is a failure too.
    fn restore(&mut self) -> Next {
        while self.loss().is_lost() {
            let next = self.retry().next(Instant::now());
            if next != Next::Now {
                return next;
            }
            let reopened = catch_unwind(AssertUnwindSafe(|| self.reopen()))
                .unwrap_or_else(|_| Err(anyhow!("building the GPU device panicked")));
            if let Err(error) = reopened {
                eprintln!("LIVE_WINDOW_DEVICE_RESTORE_FAILED {error:#}");
            }
        }
        Next::Now
    }
}

/// Runs `draw`, again on a new device when it failed or panicked because the
/// device was lost, and `undrawn` while no device can be built. A panic with a
/// working device goes on to the caller. A step that is `answered` already gets
/// no second drawing and does not wait for a device either.
pub(super) fn draw_past_losses<D: Rebuild, R>(
    device: &mut D,
    mut draw: impl FnMut(&mut D) -> Result<R>,
    undrawn: impl FnOnce(&mut D) -> Result<R>,
    answered: impl Fn() -> bool,
) -> Result<R> {
    loop {
        let result = catch_unwind(AssertUnwindSafe(|| draw(device)));
        let failed = !matches!(result, Ok(Ok(_)));
        if !device.loss().is_lost() && !(failed && device.loss().explains_failure()) {
            return result.unwrap_or_else(|panic| resume_unwind(panic));
        }
        if answered() || device.restore() != Next::Now {
            return undrawn(device);
        }
    }
}

/// Work that may wait until a lost device is replaced.
pub(super) struct Patient<T> {
    waiting: Vec<T>,
    closed: bool,
}

impl<T> Default for Patient<T> {
    fn default() -> Self {
        Self {
            waiting: Vec::new(),
            closed: false,
        }
    }
}

impl<T> Patient<T> {
    /// Returns the work if it is to be done, or refused, at once.
    pub(super) fn offer(&mut self, work: T, device: Next) -> Option<T> {
        if self.closed || device != Next::Later {
            return Some(work);
        }
        self.waiting.push(work);
        None
    }

    /// The work that waits no longer, in arrival order.
    pub(super) fn release(&mut self, device: Next) -> Vec<T> {
        if self.closed || device != Next::Later {
            std::mem::take(&mut self.waiting)
        } else {
            Vec::new()
        }
    }

    /// No work waits any more.
    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    pub(super) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colors_of_the_sims_get_a_share_of_the_card() {
        use wgpu::DeviceType::{DiscreteGpu, IntegratedGpu};
        let mib = |kind, own: Option<u64>, lost| {
            sim_budget_for(kind, own.map(|gib| gib << 30), lost) >> 20
        };
        assert_eq!(mib(DiscreteGpu, Some(2), false), 256);
        assert_eq!(mib(DiscreteGpu, Some(8), false), 512);
        assert_eq!(mib(DiscreteGpu, Some(24), false), 1024);
        assert_eq!(mib(DiscreteGpu, Some(24), true), 256);
        assert_eq!(mib(DiscreteGpu, None, false), 256);
        assert_eq!(mib(IntegratedGpu, Some(16), false), 256);
    }

    #[test]
    fn only_a_card_with_memory_of_its_own_gets_the_larger_object_budget() {
        use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, VirtualGpu};
        let budget = |kind, gib: Option<u64>, lost| {
            object_budget_for(kind, gib.map(|g| g << 30), lost) >> 20
        };
        assert_eq!(budget(DiscreteGpu, Some(24), true), 256);
        let mib = |kind, gib| budget(kind, gib, false);
        assert_eq!(mib(DiscreteGpu, Some(4)), 448);
        assert_eq!(mib(DiscreteGpu, Some(24)), 448);
        assert_eq!(mib(DiscreteGpu, Some(3)), 256);
        assert_eq!(mib(DiscreteGpu, None), 256);
        // These call the memory of the system their own.
        for kind in [IntegratedGpu, VirtualGpu, Cpu] {
            assert_eq!(mib(kind, Some(24)), 256);
        }
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn the_adapter_tells_its_own_memory() {
        for backends in [wgpu::Backends::VULKAN, wgpu::Backends::DX12] {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = backends;
            let instance = wgpu::Instance::new(descriptor);
            let adapter = pollster::block_on(instance.request_adapter(&Default::default()));
            if let Ok(adapter) = adapter {
                let memory = own_memory(&adapter);
                eprintln!(
                    "{backends:?} {:?}: {} MiB of its own, objects {} MiB",
                    adapter.get_info().device_type,
                    memory.map_or(0, |bytes| bytes >> 20),
                    object_budget(&adapter, false) >> 20
                );
                assert!(memory.is_some());
            }
        }
    }

    /// Builds a device per entry: `true` works, `false` is lost in the making.
    struct Machine {
        loss: DeviceLoss,
        retry: Retry,
        devices: VecDeque<bool>,
    }

    impl Machine {
        fn new(devices: impl Into<VecDeque<bool>>) -> Self {
            Self {
                loss: Default::default(),
                retry: Default::default(),
                devices: devices.into(),
            }
        }
    }

    impl Rebuild for Machine {
        fn loss(&self) -> &DeviceLoss {
            &self.loss
        }
        fn retry(&mut self) -> &mut Retry {
            &mut self.retry
        }
        fn reopen(&mut self) -> Result<()> {
            assert_eq!(self.devices.pop_front(), Some(true), "lost again");
            self.loss = Default::default();
            Ok(())
        }
    }

    #[test]
    fn a_frame_that_panics_on_a_lost_device_is_drawn_on_the_next_one() {
        let mut machine = Machine::new([true]);
        let mut tries = 0;
        let drawn = draw_past_losses(
            &mut machine,
            |machine| {
                tries += 1;
                if tries == 1 {
                    machine.loss.lose();
                    panic!("wgpu on a lost device");
                }
                Ok(tries)
            },
            |_| unreachable!("the first attempt has no pause"),
            || false,
        );
        assert_eq!(drawn.unwrap(), 2);
    }

    #[test]
    fn a_frame_may_fail_before_the_loss_is_known() {
        let mut machine = Machine::new([true]);
        let mut tries = 0;
        let drawn = draw_past_losses(
            &mut machine,
            |machine| {
                tries += 1;
                if tries == 1 {
                    let loss = machine.loss.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(20));
                        loss.lose();
                    });
                    anyhow::bail!("cannot stage instance data");
                }
                Ok(tries)
            },
            |_| unreachable!("the first attempt has no pause"),
            || false,
        );
        assert_eq!(drawn.unwrap(), 2);
    }

    #[test]
    fn a_device_lost_in_the_making_is_a_failed_attempt() {
        let mut machine = Machine::new([false, true]);
        machine.loss.lose();
        let frame =
            |machine: &mut Machine| draw_past_losses(machine, |_| Ok(1), |_| Ok(0), || false);
        let lost = |machine: &mut Machine| {
            draw_past_losses(
                machine,
                |_| -> Result<i32> { panic!("lost") },
                |_| Ok(0),
                || false,
            )
        };
        assert_eq!(lost(&mut machine).unwrap(), 0, "no picture meanwhile");
        assert_eq!(machine.restore(), Next::Later);
        machine.retry.due = Some(Instant::now());
        assert_eq!(machine.restore(), Next::Now);
        assert_eq!(frame(&mut machine).unwrap(), 1);
    }

    #[test]
    fn a_step_with_its_answer_gets_no_second_drawing() {
        // Without an attempt the device must not even be asked to reopen.
        let mut machine = Machine::new([]);
        let answered = std::cell::Cell::new(false);
        let mut tries = 0;
        let drawn = draw_past_losses(
            &mut machine,
            |machine| -> Result<i32> {
                tries += 1;
                answered.set(true);
                machine.loss.lose();
                anyhow::bail!("lost while the picture is recorded")
            },
            |_| Ok(0),
            || answered.get(),
        );
        assert_eq!((drawn.unwrap(), tries), (0, 1));
        assert!(machine.loss.is_lost());
    }

    #[test]
    fn a_panic_with_a_working_device_is_not_repeated() {
        let mut machine = Machine::new([]);
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            draw_past_losses(
                &mut machine,
                |_| -> Result<()> { panic!("a fault of ours") },
                |_| unreachable!(),
                || false,
            )
        }));
        assert!(panicked.is_err());
    }

    #[test]
    fn patient_work_waits_for_the_next_device_but_not_past_the_end() {
        let mut patient = Patient::default();
        assert_eq!(patient.offer('a', Next::Now), Some('a'));
        assert_eq!(patient.offer('b', Next::Later), None);
        assert_eq!(patient.offer('c', Next::Later), None);
        assert!(patient.release(Next::Later).is_empty());
        assert_eq!(patient.release(Next::Now), ['b', 'c']);
        assert!(patient.is_empty());
        // Without a device to come, or a scene, the work is refused at once.
        assert_eq!(patient.offer('d', Next::Never), Some('d'));
        assert_eq!(patient.offer('e', Next::Later), None);
        patient.close();
        assert_eq!(patient.release(Next::Later), ['e']);
        assert_eq!(patient.offer('f', Next::Later), Some('f'));
    }

    #[test]
    fn attempts_slow_down_and_stop_until_the_old_ones_are_forgotten() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut retry = Retry::default();
        // Every attempt fails at once, and the renderer asks each second.
        let attempts: Vec<_> = (0..=600)
            .filter(|&second| retry.next(after(second)) == Next::Now)
            .collect();
        assert_eq!(attempts, [0, 2, 8, 24, 55, 116, 177, 238]);
        assert_eq!(retry.next(after(600)), Next::Never);
        // The attempt at 0 is forgotten, so one more may follow its pause.
        assert_eq!(retry.next(after(601)), Next::Later);
        assert_eq!(retry.next(after(661)), Next::Now);
    }

    #[test]
    fn rare_losses_are_repaired_without_a_pause() {
        let start = Instant::now();
        let mut retry = Retry::default();
        for hour in 0..50 {
            let now = start + Duration::from_secs(hour * 3600);
            assert_eq!(retry.next(now), Next::Now, "hour {hour}");
        }
    }

    #[test]
    fn the_stack_keeps_functions_only() {
        let text = "   0: std::backtrace::Backtrace::create\n   1: wgpu_core::present::acquire\n             at C:\\present.rs:178\n   2: live_window\n";
        assert_eq!(
            stack(text),
            "LIVE_WINDOW_DEVICE_LOST_AT 1: wgpu_core::present::acquire\nLIVE_WINDOW_DEVICE_LOST_AT 2: live_window\n"
        );
    }
}
