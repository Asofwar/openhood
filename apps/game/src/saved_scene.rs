use std::{
    io::{self, Write},
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    sync::{
        mpsc::{self, Sender},
        Mutex,
    },
    thread::{self, JoinHandle},
};

use anyhow::{ensure, Context, Result};
use oh_render::preview::{
    wgpu, CascadeSettings, PreviewRenderer, RenderTarget, SceneLight, SceneRenderer,
};
use oh_scriptcore::SavedLotSelection;
use oh_ui::lot_data::{
    structures::{BuildingView, RoofVisibility},
    viewer::{open_lot_with_install, LotFrameOptions, LotFrameStatus, OpenLot},
};

const FRAME_SIZE: [u32; 2] = [640, 360];
const ASSET_BUDGET: usize = 256 * 1024 * 1024;

type ProduceFrame = extern "system" fn(u64) -> u64;
type SetFrameProducer = extern "system" fn(Option<ProduceFrame>) -> i32;

static REQUESTS: Mutex<Option<Sender<FrameRequest>>> = Mutex::new(None);

/// Keeps the producer registered on the same native library that Mono imports.
pub(super) struct SavedSceneBinding {
    setter: SetFrameProducer,
    _library: libloading::Library,
    _worker: SavedSceneWorker,
}

impl SavedSceneBinding {
    pub(super) fn attach(library: &Path, game: &Path, save: &Path) -> Result<Self> {
        // SAFETY: `library` is the trusted OpenHood DLL already selected for Mono.
        let library = unsafe { libloading::Library::new(library) }
            .context("open the frame producer library mapped into Mono")?;
        // SAFETY: this export is defined as SetFrameProducer by oh-scriptcore.
        let setter = *unsafe { library.get::<SetFrameProducer>(b"oh_saved_set_frame_producer") }
            .context("find the saved frame registration export")?;
        let worker = SavedSceneWorker::start(game, save)?;
        let mut requests = REQUESTS
            .lock()
            .map_err(|_| anyhow::anyhow!("frame lock poisoned"))?;
        ensure!(
            requests.is_none(),
            "saved scene producer is already attached"
        );
        *requests = worker.requests.clone();
        if setter(Some(produce_frame)) != 1 {
            requests.take();
            anyhow::bail!("native library rejected saved scene producer registration");
        }
        Ok(Self {
            setter,
            _library: library,
            _worker: worker,
        })
    }
}

impl Drop for SavedSceneBinding {
    fn drop(&mut self) {
        // Unregister waits until any native frame callback has returned.
        (self.setter)(None);
        REQUESTS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
    }
}

extern "system" fn produce_frame(lot_id: u64) -> u64 {
    catch_unwind(AssertUnwindSafe(|| {
        let result = REQUESTS
            .lock()
            .map_err(|_| anyhow::anyhow!("frame lock poisoned"))
            .and_then(|requests| {
                requests
                    .as_ref()
                    .context("saved scene producer is unavailable")
                    .and_then(|requests| request_frame(requests, lot_id))
            });
        match result {
            Ok(frame) => {
                if frame.number == 1 {
                    let _ = writeln!(
                        io::stdout().lock(),
                        "BOOT_STAGE\tCompleted saved-lot frame {} (lot {:016X}, {} placements, {} drawn, {} pending)",
                        frame.number, frame.lot_id, frame.status.placed, frame.status.drawn,
                        frame.status.pending_resources,
                    );
                }
                frame.number
            }
            Err(error) => {
                let _ = writeln!(io::stderr().lock(), "Saved scene render failed: {error:#}");
                0
            }
        }
    }))
    .unwrap_or(0)
}

struct CompletedSavedFrame {
    number: u64,
    lot_id: u64,
    status: LotFrameStatus,
}

struct FrameRequest {
    lot_id: u64,
    reply: Sender<Result<CompletedSavedFrame>>,
}

struct SavedSceneWorker {
    requests: Option<Sender<FrameRequest>>,
    thread: Option<JoinHandle<()>>,
}

impl SavedSceneWorker {
    fn start(game: &Path, save: &Path) -> Result<Self> {
        let selection = SavedLotSelection::open(save).context("select the saved household lot")?;
        let game = game.to_path_buf();
        let (requests, incoming) = mpsc::channel::<FrameRequest>();
        let worker = thread::Builder::new()
            .name("saved-lot-renderer".to_owned())
            .spawn(move || {
                let lot_id = selection.key.instance;
                let mut renderer = None;
                for request in incoming {
                    if request.lot_id != lot_id {
                        let _ = request.reply.send(Err(anyhow::anyhow!(
                            "requested lot does not match the active saved lot"
                        )));
                        continue;
                    }
                    let renderer = renderer.get_or_insert_with(|| {
                        SavedSceneRenderer::open(&game, &selection)
                            .map_err(|error| format!("{error:#}"))
                    });
                    let result = match renderer {
                        Ok(renderer) => renderer.draw(),
                        Err(error) => Err(anyhow::anyhow!("{error}")),
                    };
                    let _ = request.reply.send(result);
                }
            })
            .context("start the saved-lot render worker")?;
        Ok(Self {
            requests: Some(requests),
            thread: Some(worker),
        })
    }
}

impl Drop for SavedSceneWorker {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn request_frame(requests: &Sender<FrameRequest>, lot_id: u64) -> Result<CompletedSavedFrame> {
    let (reply, frame) = mpsc::channel();
    requests
        .send(FrameRequest { lot_id, reply })
        .context("submit a saved-lot render request")?;
    frame
        .recv()
        .context("receive the completed saved-lot frame")?
}

struct SavedSceneRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
    target: RenderTarget,
    lot: OpenLot,
    lot_id: u64,
    frames: u64,
}

impl SavedSceneRenderer {
    fn open(game: &Path, selection: &SavedLotSelection) -> Result<Self> {
        let path = selection
            .world
            .to_str()
            .context("saved world path is not Unicode")?;
        let preset = format!("world:{path}#{}", selection.key);
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::PRIMARY;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .context("find an offscreen wgpu adapter")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
            ..Default::default()
        }))
        .context("open the renderer's GPU device")?;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let target = RenderTarget::new(&device, FRAME_SIZE);
        let lot = open_lot_with_install(
            &preset,
            &[],
            (Some(game), None),
            0,
            ASSET_BUDGET,
            (&device, &queue),
            &preview,
        )
        .context("open the active household's saved lot for rendering")?;
        finish_gpu_work(&device, validation)?;
        Ok(Self {
            device,
            queue,
            preview,
            renderer,
            target,
            lot,
            lot_id: selection.key.instance,
            frames: 0,
        })
    }

    fn draw(&mut self) -> Result<CompletedSavedFrame> {
        let camera = self.lot.start.view(self.target.size)?;
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let frame = self.lot.draw(
            (&self.device, &self.queue),
            &self.preview,
            &self.renderer,
            &self.target,
            &camera,
            &LotFrameOptions {
                view: BuildingView::Exterior,
                roofs: RoofVisibility::ExteriorOnly,
                light: SceneLight::default(),
            },
        );
        finish_gpu_work(&self.device, validation)?;
        let (status, _) = frame.context("draw the active saved lot")?;
        self.frames = self
            .frames
            .checked_add(1)
            .context("saved frame counter overflowed")?;
        Ok(CompletedSavedFrame {
            number: self.frames,
            lot_id: self.lot_id,
            status,
        })
    }
}

fn finish_gpu_work(device: &wgpu::Device, validation: wgpu::ErrorScopeGuard) -> Result<()> {
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .context("wait for saved-lot GPU work")?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(error).context("validate saved-lot GPU work");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_slot_without_a_saved_world() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let slot = directory.path().join("Fixture.sims3");
        std::fs::create_dir(&slot)?;
        let error = SavedSceneWorker::start(directory.path(), &slot)
            .err()
            .expect("empty save must be rejected before creating a GPU device");
        assert!(format!("{error:#}").contains("contains no .nhd worlds"));
        Ok(())
    }

    #[test]
    #[ignore = "requires installed game resources, the P01 save and its native bridge DLL"]
    fn renders_repeated_completed_frames_of_the_saved_lot() -> Result<()> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
        let dll =
            std::env::var_os("OPENHOOD_NATIVE_LIBRARY").context("set OPENHOOD_NATIVE_LIBRARY")?;
        let selection = SavedLotSelection::open(Path::new(&save))?;
        let lot_id = selection.key.instance;
        // SAFETY: the test explicitly selects its locally generated oh-scriptcore DLL.
        let library = unsafe { libloading::Library::new(&dll) }?;
        // SAFETY: the oh-scriptcore export accepts a lot ID and returns a frame number.
        let produce = unsafe { library.get::<ProduceFrame>(b"oh_saved_produce_frame") }?;
        assert_eq!(produce(lot_id), 0);
        {
            let binding =
                SavedSceneBinding::attach(Path::new(&dll), Path::new(&game), Path::new(&save))?;
            assert_eq!(produce(lot_id.wrapping_add(1)), 0);
            assert_eq!(produce(lot_id), 1);
            assert_eq!(produce(lot_id), 2);

            let requests = binding._worker.requests.as_ref().unwrap();
            let started = std::time::Instant::now();
            loop {
                let frame = request_frame(requests, lot_id)?;
                if frame.status.drawn > 0 {
                    eprintln!(
                        "Saved lot {:016X}, frame {}, {} placements, {} drawn, {} loading, {} pending",
                        frame.lot_id, frame.number, frame.status.placed, frame.status.drawn,
                        frame.status.loading, frame.status.pending_resources,
                    );
                    break;
                }
                ensure!(
                    started.elapsed() < std::time::Duration::from_secs(45),
                    "saved objects never reached a GPU frame ({} loading, {} pending)",
                    frame.status.loading,
                    frame.status.pending_resources,
                );
            }
        }
        assert_eq!(produce(lot_id), 0);
        Ok(())
    }
}
