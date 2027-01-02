//! Compares a rebuilt building with a lot that is opened with the same edits.

use super::*;
use anyhow::Context;
use oh_render::preview::{CascadeSettings, SceneLight, SceneRenderer};

const SIZE: [u32; 2] = [960, 540];
/// The home of the family.
const LOT: u64 = 0xAE66_0050_4969_0AF0;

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
    view: BuildingView,
}

impl Bench {
    fn new() -> Result<Self> {
        let gpu =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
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
            view: BuildingView::Exterior,
        })
    }

    fn open(&self, edits: LotEdits) -> Result<OpenLot> {
        let package =
            std::env::var("OPENHOOD_SAVED_LOT_NHD").context("set OPENHOOD_SAVED_LOT_NHD")?;
        self.open_in(&package, LOT, edits)
    }

    fn open_in(&self, package: &str, lot: u64, edits: LotEdits) -> Result<OpenLot> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        open_lot_with_edits(
            &format!("world:{package}#D063545B:00000000:{lot:016X}"),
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
            view: self.view,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
        };
        let gpu = (&self.device, &self.queue);
        // Whole pictures are compared, so the water stands still.
        lot.pools.ripples = Default::default();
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
        let deadline = Instant::now() + Duration::from_secs(900);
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

/// The building of `lot` with `edits`, not installed.
fn rebuilt(bench: &Bench, lot: &mut OpenLot, edits: LotEdits) -> Result<Box<RebuiltBuilding>> {
    let job = lot.rebuild().context("an installed lot has streams")?;
    let rebuilt = job.run(
        edits,
        LiveSurfaces::default(),
        (&bench.device, &bench.queue),
        &bench.preview,
        &AtomicBool::new(false),
    )?;
    match rebuilt {
        Rebuilt::Building(building) => Ok(building),
        Rebuilt::Whole(reason) => anyhow::bail!("the edit needs the whole lot: {reason}"),
    }
}

/// Rebuilds the building of `lot` with `edits` and compares it with a lot
/// that is opened with them.
fn check(bench: &Bench, lot: &mut OpenLot, name: &str, edits: LotEdits) -> Result<()> {
    let fresh = bench.open(edits.clone())?;
    check_with(bench, lot, name, (edits, fresh))
}

/// Compares with `fresh`, the lot that was opened with the edits.
fn check_with(
    bench: &Bench,
    lot: &mut OpenLot,
    name: &str,
    (edits, mut fresh): (LotEdits, OpenLot),
) -> Result<()> {
    let before = bench.frame(lot)?;
    let begin = Instant::now();
    let building = rebuilt(bench, lot, edits).with_context(|| name.to_owned())?;
    let ran = begin.elapsed();
    let begin = Instant::now();
    lot.install(&bench.device, *building)?;
    let installed = begin.elapsed();
    let begin = Instant::now();
    let first = bench.frame(lot)?;
    eprintln!(
        "{name}: run {ran:.1?}, install {installed:.1?}, first frame {:.1?}, {} drawn after {}, {} loading",
        begin.elapsed(),
        first.drawn,
        before.drawn,
        first.loading,
    );
    assert!(first.drawn > 0 && first.drawn + 8 >= before.drawn);
    let shown = bench.settle(lot)?;

    fresh.start = lot.start;
    let expected = bench.settle(&mut fresh)?;
    assert_eq!(lot.scene.snapshot(), fresh.scene.snapshot());
    assert_eq!(lot.objects.placed(), fresh.objects.placed());
    let again = bench.settle(lot)?;
    let (differs, noise) = (difference(&shown, &expected), difference(&shown, &again));
    eprintln!("{name}: {differs:.4} of the picture differs, {noise:.4} by itself");
    assert!(differs <= noise + 0.002, "{differs} {noise}");
    Ok(())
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
        check(&bench, &mut lot, &format!("edit {number}"), edits)?;
    }
    Ok(())
}

/// The mask of a paint layer with the same strength everywhere.
fn even_mask(size: [u32; 2], strength: u8) -> Vec<u8> {
    let blocks = size.map(|side| side.div_ceil(4)).iter().product::<u32>();
    let mut mask: Vec<u8> = [1, size[0], size[1], 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let selectors = (0..blocks).flat_map(|block| (0x8000 | block as u16).to_le_bytes());
    mask.extend(selectors);
    mask.extend(vec![strength; blocks as usize]);
    mask
}

/// A stroke of the ground brush keeps the lot open and its objects drawn.
#[test]
#[ignore = "requires the installed game, the Aurora save and a wgpu adapter"]
fn new_paint_of_the_ground_is_the_one_of_a_new_opening() -> Result<()> {
    let bench = Bench::new()?;
    let mut lot = bench.open(Vec::new())?;
    let bare = bench.settle(&mut lot)?;
    let spec = lot.scene.snapshot().context("no lot")?;
    let layers = spec.terrain.layers.len() as u32;
    assert!(layers > 0, "the lot has no paint");
    let mut last = bare;
    for strength in [255, 0] {
        let mask = even_mask(spec.size.map(|side| 4 * side + 1), strength);
        let edits = (0..layers).map(|slot| {
            let key = Tgi {
                type_id: oh_formats::types::LOT_TERRAIN_PAINT,
                group: 0x00d4_daa4 + slot,
                instance: LOT,
            };
            (key, Some(mask.clone()))
        });
        let edits: LotEdits = edits.collect();
        check(&bench, &mut lot, &format!("paint {strength}"), edits)?;
        let now = bench.settle(&mut lot)?;
        let changed = difference(&last, &now);
        assert!(changed > 0.02, "the paint cannot be seen: {changed}");
        last = now;
    }
    Ok(())
}

/// A home of Sunset Valley with a pond.
const POND_LOT: u64 = 0x0908_001F_8249_47A0;

/// The water grid of the pond moved by `lift` metres, over a bed that is
/// `deeper` wherever there is water.
fn flooded(world: &str, lift: f32, deeper: f32) -> Result<LotEdits> {
    let package = oh_dbpf::Package::open(Path::new(world))?;
    let read = |key: Tgi| -> Result<Vec<u8>> {
        let mut entries = package.entries().iter();
        let entry = entries.find(|entry| entry.tgi == key).context("no grid")?;
        Ok(package.read(entry)?.into_owned())
    };
    let descriptor = Tgi {
        type_id: oh_formats::types::LDES,
        group: 0,
        instance: POND_LOT,
    };
    let level = oh_formats::lot::parse_description(&read(descriptor)?)?.level_range[0];
    let keys = [
        oh_formats::lot::floors::height_grid_key(POND_LOT),
        oh_formats::lot::floors::terrain_grid_key(POND_LOT),
    ];
    let [mut ground, mut water] = [read(keys[0])?, read(keys[1])?];
    let vertices = (water.len() - 12) / 4;
    let ground_level = 16 + 4 * level.unsigned_abs() as usize * vertices;
    for vertex in 0..vertices {
        let [bed, surface] = [ground_level + 4 * vertex, 12 + 4 * vertex];
        let height = |grid: &[u8], at: usize| -> Result<f32> {
            Ok(f32::from_le_bytes(grid[at..at + 4].try_into()?))
        };
        let [floor, top] = [height(&ground, bed)?, height(&water, surface)?];
        if top > floor {
            ground[bed..bed + 4].copy_from_slice(&(floor - deeper).to_le_bytes());
            water[surface..surface + 4].copy_from_slice(&(top + lift).to_le_bytes());
        }
    }
    Ok(vec![(keys[0], Some(ground)), (keys[1], Some(water))])
}

/// The pond on screen is that of the edited lot, and only a changed one is
/// uploaded.
#[test]
#[ignore = "requires the installed game and a wgpu adapter"]
fn a_pond_follows_the_edits_of_the_ground() -> Result<()> {
    let game = std::env::var("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let world = format!("{game}/GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let bench = Bench::new()?;
    // As the running game, which does not turn on the light of the lot tools.
    let open = |edits| bench.open_in(&world, POND_LOT, edits);
    let follow = |lot: &mut OpenLot, name, edits: LotEdits| {
        let mut fresh = open(edits.clone())?;
        assert_eq!(fresh.lot_water.is_some(), name != "filled");
        // The game sends the heights of the ground apart from the building.
        let heights = fresh.scene.snapshot().context("no lot")?.terrain.heights;
        lot.refresh_terrain(&bench.device, |revision, _, vertices| {
            vertices.copy_from_slice(&heights);
            revision + 1
        })?;
        check_with(&bench, lot, name, (edits, fresh))?;
        bench.settle(lot)
    };
    let mut lot = open(Vec::new())?;
    let shown = lot.pond.as_ref().and_then(|pond| pond.shown.clone());
    let shown = shown.context("the lot shows no pond")?;
    let vertices = shown.vertices.iter();
    let wet: Vec<_> = vertices.filter(|vertex| vertex.normal[0] > 0.).collect();
    let middle = wet.iter().map(|vertex| Vec3::from(vertex.position));
    let middle = middle.sum::<Vec3>() / wet.len() as f32;
    lot.start = LotCamera::facing(middle + Vec3::new(9., 4., 9.), middle);
    let first = bench.settle(&mut lot)?;

    let same = rebuilt(&bench, &mut lot, flooded(&world, 0., 0.)?)?;
    assert!(same.water.is_none(), "the same pond is uploaded again");
    let low = follow(&mut lot, "lower", flooded(&world, -0.2, 0.)?)?;
    let changed = difference(&first, &low);
    assert!(changed > 0.002, "the water level cannot be seen: {changed}");
    // The same water over another bed.
    follow(&mut lot, "deeper", flooded(&world, -0.2, 1.)?)?;
    follow(&mut lot, "filled", flooded(&world, -9., 0.)?)?;
    assert!(lot.lot_water.is_none());
    let undone = follow(&mut lot, "undone", Vec::new())?;
    let changed = difference(&first, &undone);
    assert!(changed < 0.01, "the undone pond is another: {changed}");
    Ok(())
}

/// A park of Sunset Valley with a pool.
const POOL_LOT: u64 = 0x0908_0021_70D5_7180;

/// The foundations of the pool lot without its pools.
fn drained(world: &str) -> Result<LotEdits> {
    use oh_formats::catalog_foundation::{self, POOL};
    let package = oh_dbpf::Package::open(Path::new(world))?;
    let key = oh_formats::lot::floors::deck_foundation_key(POOL_LOT);
    let mut entries = package.entries().iter();
    let entry = entries.find(|entry| entry.tgi == key).context("no grid")?;
    let mut data = package.read(entry)?.into_owned();
    let game = std::env::var("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let install = oh_vfs::GameInstall::discover(Path::new(&game))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut pools = 0;
    for product in data[16..].as_chunks_mut::<4>().0 {
        let found = vfs.iter_type(catalog_foundation::TYPE).any(|entry| {
            *product == (entry.tgi().instance as u32).to_le_bytes()
                && (vfs.read(&entry)).is_ok_and(|data| catalog_foundation::kind(&data) == Ok(POOL))
        });
        if *product != [0xff; 4] && found {
            product.fill(0xff);
            pools += 1;
        }
    }
    ensure!(pools > 0, "the lot has no pool");
    Ok(vec![(key, Some(data))])
}

/// The water of a pool goes with the pool and comes back when that is undone.
/// It hides with the storey whose floor it lies in.
#[test]
#[ignore = "requires the installed game and a wgpu adapter"]
fn a_pool_follows_the_edits_of_the_lot() -> Result<()> {
    let game = std::env::var("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let world = format!("{game}/GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let bench = Bench::new()?;
    let open = |edits| bench.open_in(&world, POOL_LOT, edits);
    let mut lot = open(Vec::new())?;
    let levels = lot.pools.shown.levels.clone();
    let [(&level, water)] = levels.iter().collect::<Vec<_>>()[..] else {
        anyhow::bail!("water on {} storeys", levels.len());
    };
    let points = water.vertices.iter().map(|v| Vec3::from(v.position));
    let middle = points.sum::<Vec3>() / water.vertices.len() as f32;
    lot.start = LotCamera::facing(middle + Vec3::new(1., 9., 1.), middle);
    let first = bench.settle(&mut lot)?;
    let camera = lot.start.view(SIZE)?;
    assert_eq!(lot.pools.batches(Some(&[level]), &camera).count(), 1);
    assert_eq!(lot.pools.batches(Some(&[level + 1]), &camera).count(), 0);

    let same = rebuilt(&bench, &mut lot, Vec::new())?;
    assert!(same.pools.is_none(), "the same pool is uploaded again");
    let edits = drained(&world)?;
    let fresh = open(edits.clone())?;
    assert!(fresh.pools.is_empty());
    check_with(&bench, &mut lot, "drained", (edits, fresh))?;
    assert!(lot.pools.is_empty());
    check_with(&bench, &mut lot, "undone", (Vec::new(), open(Vec::new())?))?;
    let undone = bench.settle(&mut lot)?;
    let changed = difference(&first, &undone);
    assert!(changed < 0.01, "the undone pool is another: {changed}");
    let edits = drained(&world)?;
    let fresh = open(edits.clone())?;
    check_with(&bench, &mut lot, "redone", (edits, fresh))?;
    assert!(lot.pools.is_empty());
    if let Some(path) = std::env::var_os("OPENHOOD_TEST_PICTURE") {
        // The rows of this picture carry no padding.
        let picture = image::RgbaImage::from_raw(SIZE[0], SIZE[1], undone).context("no picture")?;
        image::DynamicImage::from(picture).to_rgb8().save(path)?;
    }
    Ok(())
}

/// The editor builds a second pool upstairs, which the lot of an old world
/// shows one storey above the first one through undo and redo.
/// `OPENHOOD_TEST_EDITS` names the directory that the test
/// `the_pools_of_an_old_lot_keep_their_level_and_get_a_new_one` of
/// `oh-scriptcore` filled.
#[test]
#[ignore = "requires the installed game, an edit of the editor and a wgpu adapter"]
fn a_pool_of_the_editor_is_drawn_on_its_storey() -> Result<()> {
    let directory = std::env::var_os("OPENHOOD_TEST_EDITS").context("set OPENHOOD_TEST_EDITS")?;
    let game = std::env::var("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let world = format!("{game}/GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let edits = dumped(Path::new(&directory), 1)?;
    let bench = Bench::new()?;
    let open = |edits| bench.open_in(&world, POOL_LOT, edits);
    let mut lot = open(Vec::new())?;
    let stock = lot.pools.shown.levels.clone();
    assert_eq!(stock.keys().copied().collect::<Vec<_>>(), [1]);
    for name in ["built", "undone", "redone"] {
        let edits = if name == "undone" {
            Vec::new()
        } else {
            edits.clone()
        };
        let fresh = open(edits.clone())?;
        check_with(&bench, &mut lot, name, (edits, fresh))?;
        let levels = &lot.pools.shown.levels;
        assert_eq!(levels[&1].vertices, stock[&1].vertices, "{name}");
        let upstairs = levels.get(&2).map(|water| water.vertices.len());
        assert_eq!(upstairs, (name != "undone").then_some(9 * 4), "{name}");
    }
    let water = &lot.pools.shown.levels[&2];
    let points = water.vertices.iter().map(|v| Vec3::from(v.position));
    let middle = points.sum::<Vec3>() / water.vertices.len() as f32;
    lot.start = LotCamera::facing(middle + Vec3::new(4., 6., 4.), middle);
    let built = bench.settle(&mut lot)?;
    if let Some(path) = std::env::var_os("OPENHOOD_TEST_PICTURE") {
        // The rows of this picture carry no padding.
        let picture = image::RgbaImage::from_raw(SIZE[0], SIZE[1], built).context("no picture")?;
        image::DynamicImage::from(picture).to_rgb8().save(path)?;
    }
    Ok(())
}

/// A dug basement shows walls and a floor, where its mark alone shows nothing.
/// `OPENHOOD_TEST_EDITS` names the directory that the test
/// `a_basement_is_a_room_with_walls_and_a_floor` of `oh-scriptcore` filled.
/// `OPENHOOD_TEST_PICTURE` gets the mark and the basement under it.
#[test]
#[ignore = "requires the installed game, edits of the editor and a wgpu adapter"]
fn a_basement_of_the_editor_has_walls_and_a_floor() -> Result<()> {
    let directory = std::env::var_os("OPENHOOD_TEST_EDITS").context("set OPENHOOD_TEST_EDITS")?;
    let game = std::env::var("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let world = format!("{game}/GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let edits = |number| dumped(Path::new(&directory), number);
    let id = edits(2)?[0].0.instance;
    let mut bench = Bench::new()?;
    let mut lots = [1, 2].map(|number| bench.open_in(&world, id, edits(number)?));
    let [Ok(marked), Ok(built)] = &mut lots else {
        anyhow::bail!("the lot does not open");
    };
    // The level under the ground is the lowest one of the lot.
    bench.view = BuildingView::WallsUp(0);
    let scene = built.scene.snapshot().context("no lot")?;
    let before = marked.scene.snapshot().context("no lot")?;
    let old: Vec<_> = before.floors.iter().filter(|f| f.level == 0).collect();
    let new = scene.floors.iter().filter(|floor| floor.level == 0);
    let new: Vec<_> = new
        .filter(|floor| old.iter().all(|old| old.bounds.min != floor.bounds.min))
        .collect();
    let floor = new.first().context("no floor in the basement")?;
    let [x, z] = [0, 1].map(|i| (floor.bounds.min[i] + floor.bounds.max[i]) as f32 / 2.);
    let package = oh_dbpf::Package::open(Path::new(&world))?;
    let key = oh_formats::lot::floors::height_grid_key(id);
    let entry = package.entries().iter().find(|entry| entry.tgi == key);
    let heights = package.read(entry.context("no heights")?)?;
    let heights = oh_formats::lot::floors::HeightGrid::parse(&heights)?;
    let height = heights.height([x, z], 0).context("no height")?;
    let middle = Vec3::new(x, height as f32, z);
    let camera = || LotCamera::facing(middle + Vec3::new(5., 9., 5.), middle);
    marked.start = camera();
    built.start = camera();
    let mut picture = bench.settle(marked)?;
    let after = bench.settle(built)?;
    assert!(difference(&picture, &after) > 0.02);
    picture.extend(after);
    if let Some(path) = std::env::var_os("OPENHOOD_TEST_PICTURE") {
        // The rows of this picture carry no padding.
        let picture = image::RgbaImage::from_raw(SIZE[0], 2 * SIZE[1], picture);
        let picture = picture.context("no picture")?;
        image::DynamicImage::from(picture).to_rgb8().save(path)?;
    }
    Ok(())
}

/// A lot of the save that has no level under the ground gets a pool: its water
/// lies in an open ground, over a bottom, while it is dragged, when it is
/// built and when that is done again.
/// `OPENHOOD_TEST_EDITS` names the directory that the test
/// `a_dragged_pool_opens_the_ground_and_has_a_bottom` of `oh-scriptcore`
/// filled. `OPENHOOD_TEST_PICTURE` gets each stage under the one before.
#[test]
#[ignore = "requires the installed game, the Aurora save, edits of the editor and a wgpu adapter"]
fn a_pool_opens_the_ground_of_a_flat_lot() -> Result<()> {
    let directory = std::env::var_os("OPENHOOD_TEST_EDITS").context("set OPENHOOD_TEST_EDITS")?;
    let world = std::env::var("OPENHOOD_SAVED_LOT_NHD").context("set OPENHOOD_SAVED_LOT_NHD")?;
    let edits = |number| dumped(Path::new(&directory), number);
    let bench = Bench::new()?;
    let id = edits(1)?[0].0.instance;
    let open = |edits| bench.open_in(&world, id, edits);
    let mut lot = open(Vec::new())?;
    assert_eq!(lot.lot_lighting_lowest_level, 0);
    let closed = rebuilt(&bench, &mut lot, Vec::new())?.floor_holes;

    let mut wet = open(edits(3)?)?;
    let water = wet.pools.shown.levels.remove(&1).context("no water")?;
    let points = water.vertices.iter().map(|v| Vec3::from(v.position));
    let middle = points.sum::<Vec3>() / water.vertices.len() as f32;
    lot.start = LotCamera::facing(middle + Vec3::new(3., 7., 3.), middle);
    let mut last = bench.settle(&mut lot)?;
    let mut picture = last.clone();
    let stages = [
        ("dragged", 4),
        ("dragged on", 16),
        ("built", 16),
        ("undone", 0),
        ("redone", 16),
    ];
    for (number, (name, tiles)) in (1..).zip(stages) {
        let edits = edits(number)?;
        let holes = rebuilt(&bench, &mut lot, edits.clone())?.floor_holes;
        let new = holes.iter().zip(&closed).filter(|(now, old)| now != old);
        assert_eq!(new.count(), tiles, "{name}");
        let fresh = open(edits.clone())?;
        check_with(&bench, &mut lot, name, (edits, fresh))?;
        let water = lot.pools.shown.levels.get(&1);
        let water = water.map_or(0, |water| water.vertices.len());
        assert_eq!(water, 4 * tiles, "{name}");
        let shown = lot.scene.snapshot().context("no lot")?;
        let below = i32::from(tiles > 0);
        assert_eq!(lot.lot_lighting_lowest_level, -below, "{name}");
        if tiles > 0 {
            let bottom = shown.floors.iter().filter(|floor| floor.level == 0);
            let area = bottom.map(|floor| {
                let [min, max] = [floor.bounds.min, floor.bounds.max];
                ((max[0] - min[0]) * (max[1] - min[1])) as usize
            });
            assert_eq!(area.sum::<usize>(), tiles, "{name}");
        }
        let now = bench.settle(&mut lot)?;
        // The second drag and the pool that is built are the same.
        let changed = difference(&last, &now) > 0.02;
        assert_eq!(changed, name != "built", "{name}");
        last.clone_from(&now);
        picture.extend(now);
    }
    if let Some(path) = std::env::var_os("OPENHOOD_TEST_PICTURE") {
        // The rows of this picture carry no padding.
        let height = SIZE[1] * (1 + stages.len() as u32);
        let picture = image::RgbaImage::from_raw(SIZE[0], height, picture).context("no picture")?;
        image::DynamicImage::from(picture).to_rgb8().save(path)?;
    }
    Ok(())
}

/// Places of a lot with a basement.
struct Pits {
    /// The cells in the middle of 3x3 tiles of basement floor under whole ground.
    under_grass: Vec<[u32; 2]>,
    /// The same for tiles without such a floor whose ground is open.
    open: Vec<[u32; 2]>,
    /// The starts of the basement walls with whole ground on both sides, without and
    /// with a wall of the house on them.
    edges: [Vec<[u32; 2]>; 2],
}

fn pits(lot: &LotSpec, ground: &structures::IntactGround) -> Pits {
    let [width, depth] = lot.size;
    let below = ground.level - 1;
    let floored = |x: u32, z: u32| {
        lot.floors.iter().any(|floor| {
            let ([ax, az], [bx, bz]) = (floor.bounds.min, floor.bounds.max);
            floor.level == below && (ax..bx).contains(&x) && (az..bz).contains(&z)
        })
    };
    let whole = |x: u32, z: u32| ground.cells[(z * width + x) as usize];
    let inner = |x: u32, z: u32| (2..width - 2).contains(&x) && (2..depth - 2).contains(&z);
    let cells = |floor: bool| {
        let all = (2..depth - 2).flat_map(|z| (2..width - 2).map(move |x| [x, z]));
        let fits = all.filter(|&[x, z]| {
            let mut around = (z - 1..z + 2).flat_map(|z| (x - 1..x + 2).map(move |x| (x, z)));
            around.all(|(x, z)| floored(x, z) == floor && whole(x, z) == floor)
        });
        fits.collect()
    };
    let on = |level| lot.walls.iter().filter(move |wall| wall.level == level);
    let edges = [false, true].map(|house| {
        let walls = on(below).filter(|wall| {
            let [x, z] = [0, 1].map(|i| wall.from[i].min(wall.to[i]));
            let over = on(ground.level).any(|high| {
                [high.from, high.to] == [wall.from, wall.to]
                    || [high.to, high.from] == [wall.from, wall.to]
            });
            let beside = match wall.from[0] == wall.to[0] {
                true => [(x.wrapping_sub(1), z), (x, z)],
                false => [(x, z.wrapping_sub(1)), (x, z)],
            };
            over == house && beside.into_iter().all(|(x, z)| inner(x, z) && whole(x, z))
        });
        walls.map(|wall| wall.from).collect()
    });
    Pits {
        under_grass: cells(true),
        open: cells(false),
        edges,
    }
}

/// A basement of a lot of the game lies under grass. From its own level it is seen
/// without the ground, in front of black, and the pointer still finds the ground.
/// `OPENHOOD_TEST_PICTURE` gets a basement wall under the lawn and one under a
/// wall of the house from above, then the level of the basement in three places.
#[test]
#[ignore = "requires the installed game and a wgpu adapter"]
fn a_basement_under_grass_is_seen_from_its_level() -> Result<()> {
    let game = std::env::var("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let world = format!("{game}/EP2/GameData/Shared/NonPackaged/Worlds/Twinbrook.world");
    let mut bench = Bench::new()?;
    let id = 0x8C41_002E_4010_A220;
    let mut lot = bench.open_in(&world, id, Vec::new())?;
    // The building of an edit in the live game comes this way.
    let building = rebuilt(&bench, &mut lot, Vec::new())?;
    lot.install(&bench.device, *building)?;
    let spec = lot.scene.snapshot().context("no lot")?;
    let build = lot.build.as_ref().context("no building")?;
    let ground = build.room_surfaces.ground.as_ref().context("no ground")?;
    let pits = pits(&spec, ground);
    let level = ground.level - 1;
    let elevation = |id| {
        spec.levels
            .iter()
            .find(|level| level.id == id)
            .unwrap()
            .elevation
    };
    let (floor, lawn) = (elevation(level), elevation(ground.level));
    let middle = |[x, z]: [u32; 2], y| Vec3::new(x as f32 + 0.5, y, z as f32 + 0.5);
    let cells = &pits.under_grass;
    let pit = *cells
        .get(cells.len() / 2)
        .context("no basement under grass")?;
    let [bare, house] = &pits.edges;
    // The one that lies farthest from the house shows the lawn alone.
    let from_house = |place: &&[u32; 2]| {
        let house = spec.walls.iter().filter(|wall| wall.level == ground.level);
        let far = house.map(|wall| [0, 1].map(|i| wall.from[i].abs_diff(place[i])));
        far.map(|[x, z]| x.max(z)).min()
    };
    let bare = bare.iter().max_by_key(from_house);
    let bare = *bare.context("no basement wall under the lawn")?;
    let house = *house.first().context("no house wall over a basement")?;
    let high = |target| LotCamera::facing(target + Vec3::new(3., 14., 4.), target);

    let mut pictures = Vec::new();
    bench.view = BuildingView::WallsUp(ground.level);
    for place in [bare, house] {
        lot.start = high(middle(place, lawn));
        pictures.extend(bench.settle(&mut lot)?);
    }
    bench.view = BuildingView::WallsUp(level);
    lot.start = high(middle(pit, floor));
    let below = bench.settle(&mut lot)?;
    pictures.extend(&below);
    // Every place where nothing is drawn is black.
    let mut aside = Vec::new();
    let open = *pits.open.first().context("no open ground")?;
    for cell in [open, [1, 1]] {
        lot.start = high(middle(cell, lawn));
        let picture = bench.settle(&mut lot)?;
        aside.push(centre(&picture));
        let hit = picked(&bench, &mut lot)?;
        pictures.extend(picture);
        if cell == [1, 1] {
            let hit = hit.context("no ground under the pointer")?;
            assert_eq!((hit.kind, hit.guid), (SceneHitKind::Terrain, id));
        }
    }
    if let Some(path) = std::env::var_os("OPENHOOD_TEST_PICTURE") {
        let height = (pictures.len() / 4) as u32 / SIZE[0];
        let picture = image::RgbaImage::from_raw(SIZE[0], height, pictures);
        let picture = picture.context("no picture")?;
        image::DynamicImage::from(picture).to_rgb8().save(path)?;
    }
    lot.start = high(middle(pit, floor));
    let hit = picked(&bench, &mut lot)?.context("nothing under the pointer")?;
    assert_eq!((hit.kind, hit.level), (SceneHitKind::Floor, Some(-1)));
    assert_ne!(centre(&below), [0; 3]);
    assert!(aside.iter().all(|colour| *colour == [0; 3]), "{aside:?}");
    Ok(())
}

fn centre(picture: &[u8]) -> [u8; 3] {
    let pixel = (SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) as usize * 4;
    [picture[pixel], picture[pixel + 1], picture[pixel + 2]]
}

/// What the pointer in the middle of the picture finds.
fn picked(bench: &Bench, lot: &mut OpenLot) -> Result<Option<SceneHit>> {
    lot.set_pick_cursor(Some([0.5; 2]));
    bench.frame(lot)?;
    lot.picked()
}

/// The weather of a game whose sky has this hour, and its next reflection.
fn weather_at(hour: f32, next: f32) -> oh_world::lot_weather::Snapshot {
    use oh_world::lot_weather::{Environment, SkyLight, Snapshot};
    let sky = |hour: f32| {
        let night = !(6.0..=18.).contains(&hour);
        let toward = Vec3::new(0.8, if night { 0.9 } else { 0.4 }, 0.3).normalize();
        let shade = if night { 0.1 } else { 0.5 };
        SkyLight {
            known: 1,
            night: night.into(),
            hour,
            light: [shade, shade * 0.8, shade * 0.6],
            toward_light: toward.to_array(),
            toward_sun: toward.to_array(),
            horizon: [[shade; 3]; 2],
            zenith: [[shade * 0.5; 3], [shade; 3]],
            ambient: [[shade; 3]; 2],
            bloom: 0.,
            dome: Default::default(),
        }
    };
    Snapshot {
        environment: Environment {
            hour,
            sky: [sky(hour), sky(next)],
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A furnished house of Sunset Valley with windows.
const HOUSE: u64 = 0x6C11_001B_A64B_DAF0;

fn open_house(bench: &Bench) -> Result<OpenLot> {
    let game = std::env::var("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let world = format!("{game}/GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    bench.open_in(&world, HOUSE, Vec::new())
}

/// The game changes the openings of the building or clears it.
fn change(
    bench: &Bench,
    lot: &mut OpenLot,
    cleared: bool,
    openings: Vec<lot_build::Opening>,
) -> Result<()> {
    lot.refresh_build(&bench.device, &bench.queue, &bench.preview, |revision| {
        Ok(Some(lot_build::Snapshot {
            revision: revision + 1,
            cleared,
            openings,
        }))
    })
}

/// The next reflection is hours away. A change of the building must not wait
/// for it, least of all in build mode, where the clock stands still.
#[test]
#[ignore = "requires the installed game and a wgpu adapter"]
fn a_changed_building_is_reflected_at_once() -> Result<()> {
    let bench = Bench::new()?;
    let mut lot = open_house(&bench)?;
    lot.set_weather(weather_at(10., 13.75));
    let rest = |lot: &mut OpenLot| -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            bench.settle(lot)?;
            let probe = lot.exterior_probe.as_ref().context("no reflection")?;
            if !probe.target.is_pending() && !probe.until_capture().is_zero() {
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "the reflection never rests");
        }
    };
    let due = |lot: &OpenLot| {
        let probe = lot.exterior_probe.as_ref();
        probe.is_some_and(|probe| probe.until_capture().is_zero())
    };
    let mut late = Vec::new();

    rest(&mut lot)?;
    let building = rebuilt(&bench, &mut lot, Vec::new())?;
    assert!(!due(&lot));
    lot.install(&bench.device, *building)?;
    late.extend((!due(&lot)).then_some("a rebuilt building"));

    rest(&mut lot)?;
    let gpu = (&bench.device, &bench.queue, &bench.preview);
    lot.refresh_finishes(gpu, |revision| (revision + 1, Vec::new()), |_| Ok(None))?;
    late.extend((!due(&lot)).then_some("new finishes"));

    rest(&mut lot)?;
    let hole = lot_build::Opening {
        owner: 1,
        kind: lot_build::Opening::CLEAR_FLOOR,
        a: [5.5, 5.5],
        b: [1., 1.],
        ..Default::default()
    };
    change(&bench, &mut lot, false, vec![hole])?;
    late.extend((!due(&lot)).then_some("an opening"));

    rest(&mut lot)?;
    change(&bench, &mut lot, true, Vec::new())?;
    late.extend((!due(&lot)).then_some("a cleared lot"));
    assert!(late.is_empty(), "not reflected at once: {late:?}");
    Ok(())
}

/// A new solver of the rooms has the daylight of its start or none. It takes
/// that of the hour in its first frame.
#[test]
#[ignore = "requires the installed game and a wgpu adapter"]
fn the_rooms_of_a_new_building_have_the_daylight_of_the_hour() -> Result<()> {
    let bench = Bench::new()?;
    let mut lot = open_house(&bench)?;
    // The color of every room, once the solver is done.
    let light = |lot: &mut OpenLot| -> Result<Vec<_>> {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            bench.settle(lot)?;
            let rooms = lot.lot_lighting.as_ref().context("no light")?;
            if rooms.settled() {
                let all = (0..rooms.level_count())
                    .flat_map(|level| (0..64).map(move |room| (level, room)));
                return Ok(all
                    .filter_map(|(level, room)| rooms.room_ambient(level, room))
                    .collect());
            }
            ensure!(Instant::now() < deadline, "the rooms never settle");
        }
    };
    lot.set_weather(weather_at(17., 18.));
    let evening = light(&mut lot)?;
    assert!(!evening.is_empty());

    // The lot was empty for a while, so there is no light to go on from.
    change(&bench, &mut lot, true, Vec::new())?;
    bench.frame(&mut lot)?;
    assert!(lot.lot_lighting.is_none());
    let building = rebuilt(&bench, &mut lot, Vec::new())?;
    lot.install(&bench.device, *building)?;
    let after_clearing = light(&mut lot)?;

    // Night falls while the building is made.
    let building = rebuilt(&bench, &mut lot, Vec::new())?;
    lot.set_weather(weather_at(18.1, 19.));
    let night = light(&mut lot)?;
    assert!(night != evening, "the windows do not light the rooms");
    lot.install(&bench.device, *building)?;
    let after_dusk = light(&mut lot)?;
    let stale = [after_clearing != evening, after_dusk != night];
    assert_eq!(stale, [false; 2], "cleared before, begun by day");
    Ok(())
}
