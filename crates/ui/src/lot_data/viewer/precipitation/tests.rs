//! Rain over a saved house with the installed models. Pictures go to
//! `OPENHOOD_TEST_FRAME_OUTPUT` when it is set, never to the repository.
use std::{path::Path, time::Instant};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use oh_render::preview::{
    wgpu, PendingSceneTiming, PreviewRenderer, RenderTarget, SceneLight, SceneRenderer,
};
use oh_world::{lot_weather::Snapshot, precipitation::Precipitation};

use super::super::{
    open_lot_with_install, BuildingView, LotCamera, LotFrameOptions, LotFrameStatus, OpenLot,
    RoofVisibility,
};

const SIZE: [u32; 2] = [1920, 1080];

struct Stage {
    device: wgpu::Device,
    queue: wgpu::Queue,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
    target: RenderTarget,
    lot: OpenLot,
}

impl Stage {
    fn open() -> Result<Self> {
        let save = std::env::var("OPENHOOD_TEST_SAVE_WORLD")?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?;
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: adapter.features()
                    & (wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::TIMESTAMP_QUERY),
                required_limits: adapter.limits(),
                ..Default::default()
            }))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, Default::default())?;
        let lot = open_lot_with_install(
            &format!("world:{save}#D063545B:00000000:AE66005049690AF0"),
            &[],
            (Some(Path::new(&game)), None),
            0,
            1 << 30,
            (&device, &queue),
            &preview,
        )?;
        let target = RenderTarget::new(&device, SIZE);
        Ok(Self {
            device,
            queue,
            preview,
            renderer,
            target,
            lot,
        })
    }

    fn weather(&mut self, kind: u32, strength: f32, seconds: f32) {
        let mut state = Snapshot::default();
        state.environment.precipitation = Precipitation {
            kind,
            strength,
            seconds,
            ground: f32::MIN,
        };
        self.lot.set_weather(state);
    }

    fn draw(&mut self, pose: [[f32; 3]; 2], view: BuildingView) -> Result<bool> {
        let (status, _) = self.submit(pose, view, false)?;
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(status.pending_resources == 0 && status.loading == 0)
    }

    fn submit(
        &mut self,
        [eye, aim]: [[f32; 3]; 2],
        view: BuildingView,
        timestamps: bool,
    ) -> Result<(LotFrameStatus, Option<PendingSceneTiming>)> {
        let camera = LotCamera::facing(eye.into(), aim.into()).view(SIZE)?;
        let options = LotFrameOptions {
            view,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight {
                timestamps,
                ..Default::default()
            },
        };
        let (status, timing) = self.lot.draw(
            (&self.device, &self.queue),
            &self.preview,
            &self.renderer,
            &self.target,
            &camera,
            &options,
        )?;
        ensure!(
            !status.issues.iter().any(|issue| issue.starts_with("Rain")),
            "{:?}",
            status.issues
        );
        Ok((status, timing))
    }

    /// Draws until every model of the view has arrived.
    fn settle(&mut self, pose: [[f32; 3]; 2], view: BuildingView) -> Result<()> {
        let start = Instant::now();
        while !self.draw(pose, view)? || self.lot.rain.waits() {
            ensure!(start.elapsed().as_secs() < 180, "the lot did not load");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.draw(pose, view)?;
        Ok(())
    }

    fn picture(&self) -> Result<image::RgbaImage> {
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(SIZE[0] * SIZE[1] * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let texture = self.target.color.texture();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(SIZE[0] * 4),
                    ..Default::default()
                },
            },
            texture.size(),
        );
        encoder.map_buffer_on_submit(&buffer, wgpu::MapMode::Read, .., |r| r.unwrap());
        self.queue.submit([encoder.finish()]);
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        let pixels = buffer.slice(..).get_mapped_range()?.to_vec();
        image::RgbaImage::from_raw(SIZE[0], SIZE[1], pixels).context("frame size")
    }
}

fn save(name: &str, picture: &image::RgbaImage) -> Result<()> {
    if let Some(folder) = std::env::var_os("OPENHOOD_TEST_FRAME_OUTPUT") {
        std::fs::create_dir_all(&folder)?;
        picture.save(Path::new(&folder).join(format!("{name}.png")))?;
    }
    Ok(())
}

fn changed(a: &image::RgbaImage, b: &image::RgbaImage) -> usize {
    a.pixels().zip(b.pixels()).filter(|(a, b)| a != b).count()
}

#[test]
#[ignore = "requires the Aurora Skies P01 save, the game and a wgpu adapter"]
fn rain_falls_round_a_saved_house_and_not_in_it() -> Result<()> {
    let mut stage = Stage::open()?;
    let [width, depth] = stage.lot.lot_extent;
    let rooms = stage.lot.level_id(1).context("missing house floor")?;
    let floor = (stage.lot.levels.iter())
        .find(|entry| entry.id == rooms)
        .map_or(0., |entry| entry.elevation);
    let middle = Vec3::new(width / 2., 0., depth / 2.);
    let at = |x: f32, y: f32, z: f32| (middle + Vec3::new(x, y, z)).to_array();
    let views = [
        (
            "street",
            [at(0., 1.8, depth / 2. + 1.), at(0., 3., 0.)],
            BuildingView::Exterior,
        ),
        (
            "high",
            [at(28., 32., 28.), at(0., 0., 0.)],
            BuildingView::Exterior,
        ),
        (
            "opened",
            [at(14., 22., 26.), at(6., 0., 12.)],
            BuildingView::WallsDown(rooms),
        ),
    ];
    for (name, pose, view) in views {
        stage.weather(0, 1., 3.);
        stage.settle(pose, view)?;
        let dry = stage.picture()?;
        assert!(!stage.lot.rain.held(), "dry weather holds a model");
        stage.weather(1, 1., 3.);
        stage.settle(pose, view)?;
        let wet = stage.picture()?;
        save(&format!("{name}-dry"), &dry)?;
        save(&format!("{name}-rain"), &wet)?;
        let share = changed(&dry, &wet) as f32 / (SIZE[0] * SIZE[1]) as f32;
        eprintln!("{name}: {:.2} % of the picture is rain", share * 100.);
        assert!(share > 0.001, "{name} shows no rain");
        // A paused clock holds every drop, and the next moment moves them.
        stage.draw(pose, view)?;
        assert_eq!(changed(&wet, &stage.picture()?), 0);
        stage.weather(1, 1., 3.05);
        stage.draw(pose, view)?;
        assert!(changed(&wet, &stage.picture()?) > 0);
        for (kind, strength, label) in [(1, 0.3, "light"), (5, 1., "green")] {
            stage.weather(kind, strength, 3.);
            stage.settle(pose, view)?;
            save(&format!("{name}-{label}"), &stage.picture()?)?;
        }
        stage.weather(1, 0., 3.);
        stage.draw(pose, view)?;
        assert_eq!(changed(&dry, &stage.picture()?), 0);
        assert!(!stage.lot.rain.held(), "the model stays after the rain");
    }
    // From the hall below the roof, and from there into the open yard.
    let eye = [6., floor + 1.6, 13.];
    for (name, ahead, wet) in [("hall", 1., false), ("yard", -1.6, true)] {
        let [x, y, z] = eye;
        let pose = [at(x, y, z), at(x - 0.4, y - 1.6, z + ahead)];
        for view in [BuildingView::Exterior, BuildingView::WallsDown(rooms)] {
            stage.weather(0, 1., 3.);
            stage.settle(pose, view)?;
            let dry = stage.picture()?;
            stage.weather(1, 1., 3.);
            stage.settle(pose, view)?;
            let rain = stage.picture()?;
            save(&format!("{name}-rain"), &rain)?;
            // Only the wall of the closed view keeps the yard out of sight.
            let wet = wet && view != BuildingView::Exterior;
            assert_eq!(changed(&dry, &rain) > 0, wet, "{name} {view:?}");
        }
    }
    Ok(())
}

/// Prints what rain adds to a frame, step by step. Dry and rainy blocks take
/// turns, for other work on the machine moves all the times. Meaningful in an
/// optimized build only.
#[test]
#[ignore = "timing; requires the Aurora Skies P01 save, the game and a wgpu adapter"]
fn cost_of_rain() -> Result<()> {
    const STEPS: [&str; 4] = ["processor", "color pass", "cover pass", "first frame"];
    let mut stage = Stage::open()?;
    let [width, depth] = stage.lot.lot_extent;
    let [x, z] = [width / 2., depth / 2.];
    for (name, eye) in [
        ("street", [x, 1.8, depth + 6.]),
        ("yard", [x, 1.8, z]),
        ("high", [x + 28., 32., z + 28.]),
    ] {
        let pose = [eye, [x + 1., 2., z + 1.]];
        let view = BuildingView::Exterior;
        stage.weather(1, 1., 3.);
        stage.settle(pose, view)?;
        let mut times: [[Vec<f64>; 4]; 2] = Default::default();
        // The loaded model waits outside, so a start is only GPU setup.
        let mut kept = Some(std::mem::take(&mut stage.lot.rain));
        for block in 0..40 {
            let wet = block % 2;
            if wet == 1 {
                stage.lot.rain = kept.take().context("no rain model")?;
            }
            for frame in 0..40 {
                stage.weather(wet as u32, wet as f32, 3. + frame as f32 / 60.);
                let begin = Instant::now();
                let (_, timing) = stage.submit(pose, view, true)?;
                let processor = begin.elapsed().as_secs_f64() * 1000.;
                let passes = timing.context("no timestamps")?.read(&stage.device)?;
                match frame {
                    0 => times[wet][3].push(processor),
                    1..=9 => {}
                    _ => {
                        times[wet][0].push(processor);
                        times[wet][1].push(passes.color_pass_ns / 1e6);
                        times[wet][2].push(passes.rain_cover_ns.unwrap_or_default() / 1e6);
                    }
                }
            }
            if wet == 1 {
                kept = Some(std::mem::take(&mut stage.lot.rain));
            }
        }
        let [dry, wet] = times.map(|steps| {
            steps.map(|mut times| {
                times.sort_unstable_by(f64::total_cmp);
                times[times.len() / 2]
            })
        });
        for ((step, dry), wet) in STEPS.iter().zip(dry).zip(wet) {
            eprintln!(
                "{name} {step}: dry {dry:.3}, rain {wet:.3}, {:.3} ms more",
                wet - dry
            );
        }
        stage.lot.rain = kept.take().context("no rain model")?;
    }
    Ok(())
}
