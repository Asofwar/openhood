//! Rain over a saved house with the installed models. Pictures go to
//! `OPENHOOD_TEST_FRAME_OUTPUT` when it is set, never to the repository.
use std::{
    collections::BTreeSet,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use oh_assets::{AssetServer, AssetState, Handle, LoadedAsset};
use oh_dbpf::Tgi;
use oh_formats::rcol::ParticleJet;
use oh_render::preview::{
    wgpu, PendingSceneTiming, PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget,
    SceneLight, SceneRenderer,
};
use oh_vfs::Vfs;
use oh_world::{
    lot_weather::{Haze, Snapshot},
    precipitation::Precipitation,
};

use super::super::super::demo;
use super::super::{
    open_lot_with_install, BuildingView, LotCamera, LotFrameOptions, LotFrameStatus, OpenLot,
    RoofVisibility,
};

use super::{Loaded, Model, ObjectImage, ObjectModel, RETRY};

/// Asks until the model is there or the load has failed.
fn wait(model: &mut Model, assets: &AssetServer, now: Instant) -> Option<Loaded> {
    let start = Instant::now();
    loop {
        let loaded = model.arrive(assets, 7, now);
        if loaded.is_some() || matches!(model, Model::Failed(..)) {
            return loaded;
        }
        assert!(start.elapsed().as_secs() < 20, "the model never came");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// While a lot opens, its files leave no memory for the snow of a game that
/// was saved in the snow. It has to fall as soon as they are drawn.
#[test]
fn a_model_without_memory_is_asked_for_again() -> Result<()> {
    const PART: usize = 4;
    let tgi = |instance| Tgi {
        type_id: 0,
        group: 0,
        instance,
    };
    let mut assets = AssetServer::with_resident_limit(Vfs::new(Vec::new())?, 1, 2 * PART)?;
    assets.register(|_, key| Ok(LoadedAsset::new((), key.instance as usize)))?;
    assets.register(move |_, _| {
        let lods = demo::model(demo::courtyard().objects[0].model.0)?;
        let mut lods = lods.context("no demo model")?;
        let mut jet = ParticleJet {
            part: 0,
            first_vertex: 0,
            material: Default::default(),
            vertices: Vec::new(),
        };
        jet.material.texture = Some(tgi(1));
        lods[0].particle_jets.push(jet);
        Ok(LoadedAsset::new(
            ObjectModel {
                lods,
                radius: 2.,
                fade: None,
            },
            PART,
        ))
    })?;
    assets.register(|_, _| {
        let image = PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![0; 4],
        };
        Ok(LoadedAsset::new(ObjectImage::still(image), PART))
    })?;
    let fill = |bytes: usize| -> Handle<()> {
        let lot = assets.load(tgi(bytes as u64));
        while matches!(lot.state(), AssetState::Loading) {
            std::thread::yield_now();
        }
        lot
    };
    let mut now = Instant::now();
    let mut model = Model::Failed(String::new(), now);
    // First there is no memory for the model, then none for its image.
    for bytes in [2 * PART, PART] {
        let lot = fill(bytes);
        assert!(matches!(lot.state(), AssetState::Ready(_)));
        assert!(wait(&mut model, &assets, now).is_none());
        let Model::Failed(error, again) = &model else {
            panic!("{bytes} bytes of the lot leave no memory for the model");
        };
        assert!(error.contains("budget exceeded"), "{error}");
        assert_eq!(*again, now + RETRY);
        drop(lot);
        let loads = assets.metrics().loads;
        assert!(model.arrive(&assets, 7, now + RETRY / 2).is_none());
        assert_eq!(assets.metrics().loads, loads, "no load on every frame");
        now += RETRY;
    }
    let loaded = wait(&mut model, &assets, now).context("the snow never falls")?;
    assert_eq!(loaded.images.len(), 1);
    Ok(())
}

pub(in super::super) const SIZE: [u32; 2] = [1920, 1080];

pub(in super::super) struct Stage {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub preview: PreviewRenderer,
    pub renderer: SceneRenderer,
    pub target: RenderTarget,
    pub lot: OpenLot,
}

impl Stage {
    fn open() -> Result<Self> {
        Self::open_within(1 << 30)
    }

    /// Opens the lot with a limit on the bytes of its decoded files.
    fn open_within(budget: usize) -> Result<Self> {
        let save = std::env::var("OPENHOOD_TEST_SAVE_WORLD")?;
        Self::open_lot(&save, "AE66005049690AF0", budget)
    }

    /// Opens a lot of any saved or installed world.
    pub fn open_lot(world: &str, lot: &str, budget: usize) -> Result<Self> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?;
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        // `WGPU_BACKEND` chooses the driver path, as in the game.
        descriptor.backends = wgpu::Backends::from_env().unwrap_or(descriptor.backends);
        let gpu = wgpu::Instance::new(descriptor);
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
            &format!("world:{world}#D063545B:00000000:{lot}"),
            &[],
            (Some(Path::new(&game)), None),
            0,
            budget,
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
        self.weather_under(Haze::default(), kind, strength, seconds);
    }

    fn weather_under(&mut self, haze: Haze, kind: u32, strength: f32, seconds: f32) {
        let mut state = Snapshot::default();
        state.environment.haze = haze;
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
        pose: [[f32; 3]; 2],
        view: BuildingView,
        timestamps: bool,
    ) -> Result<(LotFrameStatus, Option<PendingSceneTiming>)> {
        let (status, timing) = self.render(pose, view, timestamps)?;
        ensure!(
            !status.issues.iter().any(|issue| issue.starts_with("Rain")),
            "{:?}",
            status.issues
        );
        Ok((status, timing))
    }

    pub fn render(
        &mut self,
        [eye, aim]: [[f32; 3]; 2],
        view: BuildingView,
        timestamps: bool,
    ) -> Result<(LotFrameStatus, Option<PendingSceneTiming>)> {
        let camera = LotCamera::facing(eye.into(), aim.into()).view(SIZE)?;
        let camera = self.lot.weather_camera(camera)?;
        let options = LotFrameOptions {
            view,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight {
                timestamps,
                ..Default::default()
            },
        };
        // Whole pictures are compared, so the water stands still.
        self.lot.pools.ripples = Default::default();
        self.lot.draw(
            (&self.device, &self.queue),
            &self.preview,
            &self.renderer,
            &self.target,
            &camera,
            &options,
        )
    }

    /// Draws until the view is at rest: every model has arrived, a thread has
    /// worked out the room light, and all faces of the reflections are drawn.
    pub fn settle(&mut self, pose: [[f32; 3]; 2], view: BuildingView) -> Result<()> {
        let start = Instant::now();
        while !self.draw(pose, view)? || !self.rests() {
            ensure!(start.elapsed().as_secs() < 180, "the lot did not load");
            std::thread::sleep(Duration::from_millis(5));
        }
        self.draw(pose, view)?;
        Ok(())
    }

    fn rests(&self) -> bool {
        let lot = &self.lot;
        !lot.rain.waits()
            && (lot.lot_lighting.as_ref()).is_none_or(|light| light.settled())
            && (lot.exterior_probe.as_ref()).is_none_or(|probe| {
                probe.requested_at.is_some()
                    && probe.capture.is_none()
                    && !probe.target.is_pending()
            })
    }

    pub fn picture(&self) -> Result<image::RgbaImage> {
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

pub(in super::super) fn save(name: &str, picture: &image::RgbaImage) -> Result<()> {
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
    // Straight down below the crown of a tree nothing falls, and beside it rain does.
    let (_, _, tree, width) = (stage.lot.objects.trees().into_iter())
        .filter(|(_, _, at, width)| {
            *width > 3. && (0. ..stage.lot.lot_extent[0]).contains(&at.x) && at.z > 0.
        })
        .max_by(|a, b| a.3.total_cmp(&b.3))
        .context("no tree on the lot")?;
    eprintln!("tree at {tree}, {width} m wide");
    for (name, aside, wet) in [
        ("below-tree", 0.4, false),
        ("beside-tree", width + 1., true),
    ] {
        let eye = tree + Vec3::new(aside, 1.7, 0.3);
        let pose = [eye.to_array(), (eye - Vec3::new(0.02, 1., 0.)).to_array()];
        stage.weather(0, 1., 3.);
        stage.settle(pose, BuildingView::Exterior)?;
        let dry = stage.picture()?;
        stage.weather(1, 1., 3.);
        stage.settle(pose, BuildingView::Exterior)?;
        let rain = stage.picture()?;
        save(&format!("{name}-rain"), &rain)?;
        assert_eq!(changed(&dry, &rain) > 0, wet, "{name}");
        // The leaves themselves keep it dry, though the view does not hold them.
        let disc = |corner: &[f32; 3]| {
            corner[1] > tree.y + 3.
                && Vec3::from_array(*corner).with_y(tree.y).distance(tree) < width
        };
        let sheets = stage.lot.rain.sheets();
        assert!(
            !sheets.iter().flatten().any(disc),
            "{name}: a disc for a crown"
        );
    }
    // From the hall below the roof, and from there into the yard. Crowns reach
    // over this part of it, so the trees have to go.
    let plants: BTreeSet<_> = (stage.lot.objects.trees().iter())
        .map(|&(id, ..)| id)
        .collect();
    let owners: Vec<_> = (0..stage.lot.objects.placements_len())
        .filter_map(|index| stage.lot.objects.owner(index))
        .filter_map(|(id, owner)| plants.contains(&id).then_some(owner))
        .collect();
    stage.lot.objects.set_suppressed_models(&owners);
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

/// The scripts of a game saved in the snow ask for it at once, while the files
/// of the whole lot wait for their first frame and leave no memory for more.
#[test]
#[ignore = "requires the Aurora Skies P01 save, the game and a wgpu adapter"]
fn snow_falls_after_a_start_that_fills_the_memory() -> Result<()> {
    const FULL: usize = 3;
    let mut stage = Stage::open_within(256 << 20)?;
    let [x, z] = stage.lot.lot_extent.map(|side| side / 2.);
    let pose = [[x - 4., 14., z], [x + 10., 4., z]];
    let view = BuildingView::WallsDown(stage.lot.level_id(1).context("missing house floor")?);
    let start = Instant::now();
    let mut refused = false;
    for frame in 0.. {
        ensure!(start.elapsed().as_secs() < 180, "no snow");
        // The scripts run after two frames, and the game loads for seconds
        // between the first ones.
        stage.weather(if frame < 2 { 0 } else { 3 }, 1., 3.);
        let (status, _) = stage.render(pose, view, false)?;
        stage.device.poll(wgpu::PollType::wait_indefinitely())?;
        let issue = status.issues.iter().find(|line| line.starts_with("Rain"));
        if let Some(issue) = issue {
            ensure!(issue.contains("budget exceeded"), "{issue}");
            refused = true;
        }
        while frame <= FULL && stage.lot.assets.metrics().pending > 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        if frame > FULL && issue.is_none() && !stage.lot.rain.waits() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(refused, "the memory was never full");
    assert!(stage.lot.rain.held());
    Ok(())
}

/// The images of a whole home are asked for at once, more than the memory holds,
/// and the far ones find no room. When the camera came to the mailbox, its flag
/// was drawn and its body stayed away for good.
#[test]
#[ignore = "requires the Aurora Skies P01 save, the game and a wgpu adapter"]
fn a_start_that_fills_the_memory_leaves_no_object_torn() -> Result<()> {
    const FULL: usize = 3;
    // The first picture of the reflections needs about 250 MiB of images.
    const BUDGET: usize = 160 << 20;
    let mut stage = Stage::open_within(BUDGET)?;
    let far = ([1041.93, 44.97, 1740.67], [1038.93, 40.97, 1737.67]);
    let mailbox = ([981.93, 14.97, 1680.67], [978.93, 10.97, 1677.67]);
    let options = LotFrameOptions {
        view: BuildingView::Exterior,
        roofs: RoofVisibility::ExteriorOnly,
        light: SceneLight::default(),
    };
    let start = Instant::now();
    let mut most = 0;
    for frame in 0.. {
        let (eye, target) = if frame <= FULL { far } else { mailbox };
        let camera = stage.lot.view_from_world_pose(eye, target, SIZE)?;
        let (status, _) = stage.lot.draw(
            (&stage.device, &stage.queue),
            &stage.preview,
            &stage.renderer,
            &stage.target,
            &camera,
            &options,
        )?;
        stage.device.poll(wgpu::PollType::wait_indefinitely())?;
        most = most.max(status.cpu_cache_bytes);
        let refused = |issue: &&String| issue.contains("budget exceeded");
        let torn: Vec<_> = status.issues.iter().filter(refused).collect();
        while frame <= FULL && stage.lot.assets.metrics().pending > 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let settled = status.loading == 0 && status.pending_resources == 0;
        if frame > 4 * FULL && settled {
            save("mailbox", &stage.picture()?)?;
            assert!(torn.is_empty(), "{torn:#?}");
            break;
        }
        ensure!(start.elapsed().as_secs() < 400, "the lot did not load");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(most > BUDGET / 10 * 9, "the memory was never full");
    Ok(())
}

/// The shared sky of the installed game at noon: clear and stormy.
const CLEAR: Haze = Haze {
    distances: [30., 4500., 1.],
    horizon: [[0.392, 0.471, 0.725]; 2],
    falling: 0.,
};
const STORMY: Haze = Haze {
    distances: [0., 1000., 0.75],
    horizon: [[0.51, 0.51, 0.608]; 2],
    falling: 0.,
};

/// Every kind of weather a season script can ask for, from the street and
/// from above.
#[test]
#[ignore = "requires the Aurora Skies P01 save, the game and a wgpu adapter"]
fn every_weather_has_its_own_look() -> Result<()> {
    let mut stage = Stage::open()?;
    let [width, depth] = stage.lot.lot_extent;
    let [x, z] = [width / 2., depth / 2.];
    // Fog is thin over the few metres to the house and thick from afar.
    for (name, pose, fogged) in [
        ("street", [[x, 1.8, depth + 6.], [x, 3., z]], 0.),
        ("high", [[x + 28., 32., z + 28.], [x, 0., z]], 0.2),
    ] {
        let view = BuildingView::Exterior;
        stage.weather_under(CLEAR, 0, 0., 3.);
        stage.settle(pose, view)?;
        let dry = stage.picture()?;
        save(&format!("{name}-clear"), &dry)?;
        let mut shares = Vec::new();
        for (kind, label) in [(2, "hail"), (3, "snow"), (4, "blizzard"), (6, "drizzle")] {
            stage.weather_under(CLEAR, kind, 1., 3.);
            stage.settle(pose, view)?;
            let falling = stage.picture()?;
            shares.push(changed(&dry, &falling));
            // With the fog that the scripts ask for together with it.
            let falls = Haze {
                falling: 1.,
                ..CLEAR
            };
            stage.weather_under(falls, kind, 1., 3.);
            stage.settle(pose, view)?;
            save(&format!("{name}-{label}"), &stage.picture()?)?;
        }
        eprintln!("{name}: changed pixels {shares:?}");
        assert!(
            shares.iter().all(|&share| share > 1000),
            "{name}: {shares:?}"
        );
        // Five layers of the same flakes hide more than one.
        assert!(shares[2] > 2 * shares[1], "{name}: {shares:?}");
        // The heaviest fog comes with a sky as in a storm.
        let fog = Haze {
            falling: 1.,
            ..STORMY
        };
        stage.weather_under(fog, 0, 0., 3.);
        stage.settle(pose, view)?;
        let foggy = stage.picture()?;
        save(&format!("{name}-fog"), &foggy)?;
        let share = changed(&dry, &foggy) as f32 / (SIZE[0] * SIZE[1]) as f32;
        eprintln!("{name}: fog changes {share} of the picture");
        assert!(share > fogged, "{name}: fog changes {share} of the picture");
    }
    Ok(())
}

/// Prints what rain adds to a frame, step by step. `OPENHOOD_TEST_FALLING`
/// names another kind of weather than rain. Dry and rainy blocks take
/// turns, for other work on the machine moves all the times. Meaningful in an
/// optimized build only.
#[test]
#[ignore = "timing; requires the Aurora Skies P01 save, the game and a wgpu adapter"]
fn cost_of_rain() -> Result<()> {
    const STEPS: [&str; 4] = ["processor", "color pass", "cover pass", "first frame"];
    let kind: u32 = match std::env::var("OPENHOOD_TEST_FALLING") {
        Ok(kind) => kind.parse()?,
        Err(_) => 1,
    };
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
        // A real start: the model comes from the disk and goes to the GPU.
        // The longest frame of a start holds the upload.
        let mut starts = [Vec::new(), Vec::new()];
        for start in 0..20 {
            let wet = start % 2;
            stage.weather(0, 0., 3.);
            stage.settle(pose, view)?;
            stage.weather(wet as u32 * kind, 1., 3.);
            let mut longest = 0.0_f64;
            for _ in 0..60 {
                let begin = Instant::now();
                stage.submit(pose, view, false)?;
                longest = longest.max(begin.elapsed().as_secs_f64() * 1000.);
                stage.device.poll(wgpu::PollType::wait_indefinitely())?;
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(stage.lot.rain.held(), wet == 1);
            ensure!(!stage.lot.rain.waits(), "the model came too late");
            starts[wet].push(longest);
        }
        for (label, starts) in ["dry", "start of rain"].iter().zip(&mut starts) {
            starts.sort_unstable_by(f64::total_cmp);
            eprintln!(
                "{name} longest frame, {label}: median {:.2}, worst {:.2} ms",
                starts[starts.len() / 2],
                starts[starts.len() - 1]
            );
        }
        // Another lot shown in the rain has no model of its own yet, but the
        // loaded files are at hand, so the whole upload falls into one frame.
        let camera = LotCamera::facing(pose[0].into(), pose[1].into()).view(SIZE)?;
        let mut uploads = Vec::new();
        for _ in 0..40 {
            stage.weather(kind, 1., 3.);
            stage.settle(pose, view)?;
            stage.lot.release_rain();
            let mut longest = 0.0_f64;
            while !stage.lot.rain.held() || stage.lot.rain.waits() {
                let begin = Instant::now();
                stage.lot.rain.update(
                    (&stage.device, &stage.queue),
                    &stage.preview,
                    &stage.lot.assets,
                    &stage.lot.weather.state.environment.precipitation,
                    &super::Surroundings {
                        camera: &camera,
                        ground: 0.,
                        sea: None,
                    },
                );
                longest = longest.max(begin.elapsed().as_secs_f64() * 1000.);
            }
            uploads.push(longest);
        }
        uploads.sort_unstable_by(f64::total_cmp);
        eprintln!(
            "{name} upload of the model: median {:.2}, worst {:.2} ms",
            uploads[uploads.len() / 2],
            uploads[uploads.len() - 1]
        );
        stage.weather(kind, 1., 3.);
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
                stage.weather(wet as u32 * kind, wet as f32, 3. + frame as f32 / 60.);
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
