//! Compares a rebuilt building with a lot that is opened with the same edits.

use super::*;
use anyhow::Context;
use oh_render::preview::{CascadeSettings, SceneLight, SceneRenderer};

const SIZE: [u32; 2] = [960, 540];

/// The streams that a session wrote out for its `number`-th edit, named
/// `<number>_<type>_<group>_<instance>[.removed]`.
fn dumped(directory: &Path, number: u32) -> Result<LotEdits> {
    let mut edits = LotEdits::new();
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&format!("{number:02}_")) else {
            continue;
        };
        let (rest, removed) = match rest.strip_suffix(".removed") {
            Some(rest) => (rest, true),
            None => (rest, false),
        };
        let parts: Vec<_> = rest.split('_').collect();
        let [type_id, group, instance] = parts[..] else {
            continue;
        };
        let key = Tgi {
            type_id: u32::from_str_radix(type_id, 16)?,
            group: u32::from_str_radix(group, 16)?,
            instance: u64::from_str_radix(instance, 16)?,
        };
        let bytes = if removed {
            None
        } else {
            Some(std::fs::read(&path)?)
        };
        edits.push((key, bytes));
    }
    ensure!(!edits.is_empty(), "no edit {number}");
    Ok(edits)
}

struct Bench {
    device: wgpu::Device,
    queue: wgpu::Queue,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
    target: RenderTarget,
}

impl Bench {
    fn new() -> Result<Self> {
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
                ..Default::default()
            }))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let target = RenderTarget::new(&device, SIZE);
        Ok(Self {
            device,
            queue,
            preview,
            renderer,
            target,
        })
    }

    fn open(&self, edits: LotEdits) -> Result<OpenLot> {
        let package =
            std::env::var("OPENHOOD_SAVED_LOT_NHD").context("set OPENHOOD_SAVED_LOT_NHD")?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        open_lot_with_edits(
            &format!("world:{package}#D063545B:00000000:AE66005049690AF0"),
            (&[], edits),
            (Some(Path::new(&game)), None),
            0,
            256 << 20,
            (&self.device, &self.queue),
            &self.preview,
        )
    }

    fn frame(&self, lot: &mut OpenLot) -> Result<LotFrameStatus> {
        let camera = lot.start.view(SIZE)?;
        let options = LotFrameOptions {
            view: BuildingView::Exterior,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
        };
        let gpu = (&self.device, &self.queue);
        let (status, _) = lot.draw(
            gpu,
            &self.preview,
            &self.renderer,
            &self.target,
            &camera,
            &options,
        )?;
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(status)
    }

    /// Draws until nothing loads any more, and returns the last picture.
    fn settle(&self, lot: &mut OpenLot) -> Result<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_secs(300);
        let mut quiet = 0;
        while quiet < 20 {
            let status = self.frame(lot)?;
            let done = status.loading == 0
                && status.pending_resources == 0
                && lot.lot_lighting_readiness() != LotDetailStatus::Pending;
            quiet = if done { quiet + 1 } else { 0 };
            ensure!(Instant::now() < deadline, "the lot did not settle");
            std::thread::sleep(Duration::from_millis(5));
        }
        self.picture()
    }

    fn picture(&self) -> Result<Vec<u8>> {
        let row = (SIZE[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Rebuilt lot picture"),
            size: u64::from(row * SIZE[1]),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: SIZE[0],
                height: SIZE[1],
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        receiver.recv()??;
        let mapped = buffer.slice(..).get_mapped_range()?;
        Ok(mapped.to_vec())
    }
}

/// The share of the pixels that differ visibly.
fn difference(a: &[u8], b: &[u8]) -> f32 {
    let pixels = a.chunks(4).zip(b.chunks(4));
    let differ = pixels.filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 12));
    differ.count() as f32 / (a.len() / 4) as f32
}

/// `OPENHOOD_TEST_EDITS` names the directory with the streams of the edits.
#[test]
#[ignore = "requires the installed game, the Aurora save, edits of a session and a wgpu adapter"]
fn a_rebuilt_building_is_the_one_of_a_new_opening() -> Result<()> {
    let directory = std::env::var_os("OPENHOOD_TEST_EDITS").context("set OPENHOOD_TEST_EDITS")?;
    let bench = Bench::new()?;
    let mut lot = bench.open(Vec::new())?;
    bench.settle(&mut lot)?;
    for number in 1..=4 {
        let edits = dumped(Path::new(&directory), number)?;
        let before = bench.frame(&mut lot)?;
        let begin = Instant::now();
        let job = lot.rebuild().context("an installed lot has streams")?;
        let read = begin.elapsed();
        let begin = Instant::now();
        let rebuilt = job.run(
            edits.clone(),
            LiveSurfaces::default(),
            (&bench.device, &bench.queue),
            &bench.preview,
            &AtomicBool::new(false),
        )?;
        let ran = begin.elapsed();
        let Rebuilt::Building(building) = rebuilt else {
            panic!("edit {number} needs the whole lot");
        };
        let begin = Instant::now();
        lot.install(&bench.device, *building)?;
        let installed = begin.elapsed();
        let begin = Instant::now();
        let first = bench.frame(&mut lot)?;
        eprintln!(
            "edit {number}: read {read:.1?}, run {ran:.1?}, install {installed:.1?}, first frame {:.1?}, {} drawn after {}, {} loading",
            begin.elapsed(),
            first.drawn,
            before.drawn,
            first.loading,
        );
        assert!(first.drawn > 0 && first.drawn + 8 >= before.drawn);
        let shown = bench.settle(&mut lot)?;

        let mut fresh = bench.open(edits)?;
        fresh.start = lot.start;
        let expected = bench.settle(&mut fresh)?;
        assert_eq!(lot.scene.snapshot(), fresh.scene.snapshot());
        assert_eq!(lot.objects.placed(), fresh.objects.placed());
        let again = bench.settle(&mut lot)?;
        let (differs, noise) = (difference(&shown, &expected), difference(&shown, &again));
        eprintln!("edit {number}: {differs:.4} of the picture differs, {noise:.4} by itself");
        assert!(differs <= noise + 0.002, "{differs} {noise}");
    }
    Ok(())
}
