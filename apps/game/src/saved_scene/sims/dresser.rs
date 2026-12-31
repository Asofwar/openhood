//! Reads the models of Sims and composes their colors away from the thread
//! that draws the frames. One Sim takes about a second or two of deforming,
//! decoding and painting.
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, TryRecvError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

use oh_assets::SharedVfs;
use oh_render::character_material::BudgetExceeded;

use super::{
    super::surface_setup,
    materials::{Appearance, Colors},
    portrait::Packed,
    *,
};

/// Sims prepared at the same time.
pub(super) const WORKERS: usize = 2;
/// How long the end of a scene waits for its work, which looks at the stop
/// flag between two maps.
const STOP_WAIT: Duration = Duration::from_secs(2);
/// The GPU copies a few textures for one map. Longer means a lost device.
const GPU_WAIT: Duration = Duration::from_secs(5);

/// Asks the native side for one model, which it deforms on the thread that
/// asks. The result is nothing if the Sim has gone or changed meanwhile.
pub(super) type Fetch = Box<dyn FnOnce(&AtomicBool) -> Result<Option<Packed>> + Send>;

/// What one Sim needs.
pub(super) enum Work {
    /// The arrays of a new model.
    Fetch(Fetch),
    /// A new model, perhaps with colors that are composed already. The flag
    /// tells that someone else counts and releases them.
    New(Box<Packed>, Option<(Colors, bool)>),
    /// The maps of a resident model once more.
    Again(Arc<Appearance>),
}

/// What a worker has finished.
pub(super) enum Done {
    /// The model that was asked for. Its colors are the next work, and the
    /// frame knows which of them are composed already.
    Fetched(Option<Box<Packed>>),
    Dressed(Box<Dressed>),
}

/// The result, without anything bound to the renderer.
pub(super) struct Dressed {
    /// Only for new models.
    pub model: Option<model::Model>,
    pub colors: Colors,
    /// The colors belong to someone else, who counts and releases them.
    pub shared: bool,
    /// Why some map is absent.
    pub flaw: Option<anyhow::Error>,
}

struct Job {
    handle: u32,
    guid: u64,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<Done>>,
}

/// The Sims that are being prepared.
#[derive(Default)]
pub(super) struct Dresser(Vec<Job>);

impl Dresser {
    pub fn free(&self) -> usize {
        WORKERS.saturating_sub(self.0.len())
    }

    pub fn busy(&self) -> bool {
        !self.0.is_empty()
    }

    #[cfg(test)]
    pub fn wait(&mut self) {
        for job in &mut self.0 {
            if let Ok(result) = job.done.recv() {
                let (sender, done) = mpsc::channel();
                let _ = sender.send(result);
                job.done = done;
            }
        }
    }

    pub fn works_on(&self, handle: u32, guid: u64) -> bool {
        self.0
            .iter()
            .any(|job| job.handle == handle && job.guid == guid)
    }

    pub fn start(
        &mut self,
        (handle, guid): (u32, u64),
        work: Work,
        vfs: SharedVfs,
        gpu: Gpu<'_>,
        colors: &Arc<Compositor>,
    ) -> Result<()> {
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, done) = mpsc::channel();
        let flag = Arc::clone(&stop);
        let (device, queue) = (gpu.0.clone(), gpu.1.clone());
        let colors = Arc::clone(colors);
        thread::Builder::new()
            .name("sim-dresser".to_owned())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    dress(work, &vfs, (&device, &queue), &colors, &flag)
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("composing the Sim panicked")));
                // Without a receiver the maps are dropped here.
                let _ = sender.send(result);
            })?;
        self.0.push(Job {
            handle,
            guid,
            stop,
            done,
        });
        Ok(())
    }

    /// Takes one finished Sim.
    pub fn take(&mut self) -> Option<((u32, u64), Result<Done>)> {
        let mut index = 0;
        while let Some(job) = self.0.get(index) {
            let result = match job.done.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => {
                    index += 1;
                    continue;
                }
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("the Sim dresser died")),
            };
            let job = self.0.remove(index);
            // The Sim was gone for a while. That is no failure of its model.
            if result.is_err() && job.stop.load(Ordering::Relaxed) {
                continue;
            }
            return Some(((job.handle, job.guid), result));
        }
        None
    }

    /// Ends the work for Sims that are gone or changed again.
    pub fn retain(&mut self, wanted: impl Fn(u32, u64) -> bool) {
        for job in &self.0 {
            if !wanted(job.handle, job.guid) {
                job.stop.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl Drop for Dresser {
    /// The GPU device should outlive the work.
    fn drop(&mut self) {
        for job in &self.0 {
            job.stop.store(true, Ordering::Relaxed);
        }
        let end = Instant::now() + STOP_WAIT;
        for job in &self.0 {
            let left = end.saturating_duration_since(Instant::now());
            if let Err(RecvTimeoutError::Timeout) = job.done.recv_timeout(left) {
                eprintln!("Composing Sim {:016X} did not stop", job.guid);
            }
        }
    }
}

fn dress(
    work: Work,
    vfs: &Vfs,
    gpu: Gpu<'_>,
    colors: &Compositor,
    stop: &AtomicBool,
) -> Result<Done> {
    // Error scopes belong to a thread, so the frame does not see this one.
    let validation = gpu.0.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = compose(work, vfs, gpu, colors, stop);
    // Each map was waited for already. Another wait would block the device
    // until the frame's own work is done.
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(error).context("validate the maps of a Sim");
    }
    result
}

fn compose(
    work: Work,
    vfs: &Vfs,
    gpu: Gpu<'_>,
    colors: &Compositor,
    stop: &AtomicBool,
) -> Result<Done> {
    let mut flaw = None;
    // The scripts answer a fetch, and they may wait for a frame.
    let mut permit = (!matches!(work, Work::Fetch(_))).then(surface_setup::work);
    let mut step = |outcome: Result<()>| {
        ensure!(
            !stop.load(Ordering::Relaxed),
            "the Sim is not needed any more"
        );
        // Frees the sources of this map before the next one needs room.
        settle(gpu)?;
        // A window that is set up gets its turn between two maps.
        drop(permit.take());
        permit = Some(surface_setup::work());
        match outcome {
            Err(error) if !is_full(&error) => {
                // One that may pass decides whether to try again.
                if flaw.as_ref().map_or(true, is_absent) {
                    flaw = Some(error);
                }
                Ok(())
            }
            outcome => outcome,
        }
    };
    let (model, colors, shared) = match work {
        Work::Fetch(fetch) => return Ok(Done::Fetched(fetch(stop)?.map(Box::new))),
        Work::New(packed, Some((colors, shared))) => (Some(packed.unpack(vfs)?), colors, shared),
        Work::New(packed, None) => {
            let model = packed.unpack(vfs)?;
            let maps = model.appearance.compose_each(vfs, gpu, colors, &mut step)?;
            (Some(model), maps, false)
        }
        Work::Again(appearance) => (
            None,
            appearance.compose_each(vfs, gpu, colors, &mut step)?,
            false,
        ),
    };
    Ok(Done::Dressed(Box::new(Dressed {
        model,
        colors,
        shared,
        flaw,
    })))
}

/// Whether the error passes once other Sims release their maps.
pub(super) fn is_full(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<BudgetExceeded>())
}

/// Waits for the work submitted so far. A blocking poll would hold up the
/// submissions of the frame.
pub(super) fn settle((device, queue): Gpu<'_>) -> Result<()> {
    let done = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&done);
    queue.on_submitted_work_done(move || flag.store(true, Ordering::Release));
    let end = Instant::now() + GPU_WAIT;
    loop {
        device
            .poll(wgpu::PollType::Poll)
            .context("wait for the maps of a Sim")?;
        if done.load(Ordering::Acquire) {
            return Ok(());
        }
        ensure!(Instant::now() < end, "the GPU does not finish the maps");
        thread::sleep(Duration::from_millis(1));
    }
}
