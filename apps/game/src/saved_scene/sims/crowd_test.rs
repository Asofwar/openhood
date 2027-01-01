//! Many Sims, broken ones and changes of outfit on a lot without game data.
use std::{
    collections::BTreeSet,
    sync::Mutex,
    time::{Duration, Instant},
};

use oh_formats::types;
use oh_render::preview::{prepare_mesh, CameraView, Influence};
use oh_ui::lot_data::{demo, viewer::open_lot};

use super::{portrait::elsewhere::Elsewhere, *};
use crate::saved_scene::{held_for_portraits, SavedSceneRenderer, ASSET_BUDGET};

/// The type of rig keys whose models [`model`] builds. The instance selects
/// the outfit.
pub(super) const SYNTHETIC: u32 = 0x5e5e_0001;
const PAINT: u64 = 3;
/// One Sim of these tests in full detail: one map of 1024 by 1024 with its
/// smaller levels down to 32 by 32.
const FULL: usize = 4 * 1024 * 1365;
/// The same Sim with half the edges.
const HALF: usize = 4 * 1024 * 341;
/// Room for sixteen Sims in full detail.
const ROOM: usize = 16 * FULL;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
/// Outfits whose geometry cannot be read, and those without their texture.
static NO_MESH: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
static NO_PAINT: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

fn set(list: &Mutex<BTreeSet<u64>>, outfits: &[u64]) {
    let mut list = list
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *list = outfits.iter().copied().collect();
}

fn has(list: &Mutex<BTreeSet<u64>>, outfit: u64) -> bool {
    list.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&outfit)
}

fn rig() -> Result<pose::Rig> {
    Ok(pose::Rig::new(oh_anim::Skeleton::from_json(
        br#"{"version":1,"joints":[{"id":23,"name":"root"}]}"#,
    )?))
}

/// What the worker builds instead of reading a rig and an outfit.
pub(super) fn model(outfit: u64) -> Result<model::Model> {
    ensure!(!has(&NO_MESH, outfit), "unreadable geometry");
    let mesh = prepare_mesh(&oh_formats::rcol::Mesh {
        positions: vec![[-1., 0., 0.], [1., 0., 0.], [0., 2., 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    })?;
    let mut appearance = parts_test::appearance()?;
    appearance.character.outfit_key.instance = outfit;
    appearance.bytes = outfit.to_le_bytes().to_vec().into();
    appearance.materials.truncate(1);
    if has(&NO_PAINT, outfit) {
        if let Some(diffuse) = &mut appearance.materials[0].diffuse {
            diffuse.instance = 404;
        }
    }
    let bone = Influence::new([0; 4], [1., 0., 0., 0.], 2)?;
    Ok(model::Model {
        rig: rig()?,
        influences: vec![bone; mesh.vertices.len()],
        mesh,
        shaders: vec![0],
        appearance,
    })
}

/// A Sim of the native side: its handle names the outfit it wears.
#[derive(Clone, Copy)]
struct Sim {
    guid: u64,
    outfit: u32,
    place: [f32; 3],
}

/// The frames and the workers look at the same Sims.
static SIMS: Mutex<Vec<Sim>> = Mutex::new(Vec::new());
/// The outfits whose models were sent.
static SENT: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// Held by a test that wants the models to take long.
static SLOW: Mutex<()> = Mutex::new(());

fn locked<T>(list: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    list.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

extern "system" fn visit(
    _: u64,
    need: Option<abi::NeedSimModelV1>,
    sink: Option<abi::SimSinkV5>,
    context: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    let sims = locked(&SIMS).clone();
    for sim in &sims {
        let key = |type_id| abi::SimKeyV1 {
            type_id,
            group: 0,
            instance: u64::from(sim.outfit),
        };
        let model = abi::SimModelV2 {
            rig: key(SYNTHETIC),
            outfit: key(types::SIMO),
            outfit_bytes: [].as_slice().into(),
            meshes: [].as_slice().into(),
            deltas: [].as_slice().into(),
        };
        let needed = need(context, sim.guid, sim.outfit) != 0;
        if needed {
            drop(locked(&SLOW));
            locked(&SENT).push(sim.outfit);
        }
        let actor = SimActorV5 {
            base: SimActorV4 {
                base: SimActorV3 {
                    base: SimActorV2 {
                        guid: sim.guid,
                        handle: sim.outfit,
                        level: 1,
                        world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], sim.place],
                        status: abi::READY,
                        samples: [].as_slice().into(),
                        model: if needed { &model } else { std::ptr::null() },
                    },
                    rotations: [].as_slice().into(),
                },
                translations: [].as_slice().into(),
            },
            opacity: 1.,
        };
        sink(context, &actor);
    }
    sims.len() as i32
}

/// An uncompressed DDS of 1024 by 1024.
fn paint() -> Vec<u8> {
    const EDGE: u32 = 1024;
    let mut words = [0u32; 31];
    words[..5].copy_from_slice(&[124, 0x100f, EDGE, EDGE, EDGE * 4]);
    let format = [32, 0x41, 0, 32, 0xff, 0xff00, 0x00ff_0000, 0xff00_0000];
    words[18..26].copy_from_slice(&format);
    words[26] = 0x1000;
    let mut dds = b"DDS ".to_vec();
    dds.extend(words.iter().flat_map(|word| word.to_le_bytes()));
    dds.resize(128 + (EDGE * EDGE * 4) as usize, 200);
    dds
}

fn open_courtyard(render: &SavedSceneRenderer, folder: &std::path::Path) -> Result<OpenLot> {
    let file = folder.join("lot.json");
    let mut lot = open_lot(
        file.to_str().context("a path that is not Unicode")?,
        &[folder.join("paint.package")],
        0,
        ASSET_BUDGET,
        (&render.device, &render.queue),
        &render.preview,
    )?;
    lot.place_in_world([0.; 3]);
    Ok(lot)
}

/// Takes some of the budget with reduced copies of [`HALF`], which need no more
/// than they keep.
fn fill(
    colors: &Compositor,
    source: &super::materials::Colors,
    gpu: Gpu<'_>,
    count: usize,
) -> Result<Vec<oh_render::character_material::ComposedMaterial>> {
    let copy = |_| colors.downsample(gpu.0, gpu.1, &source.maps[0]);
    let copies = (0..count).map(copy).collect::<Result<_>>()?;
    gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
    Ok(copies)
}

struct Stage {
    render: SavedSceneRenderer,
    lot: OpenLot,
    scene: Scene,
    colors: Arc<Compositor>,
    /// Holds the package that the lot reads. Dropped after the lot.
    _folder: tempfile::TempDir,
}

impl Stage {
    fn open(budget: usize) -> Result<Self> {
        let folder = tempfile::tempdir()?;
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(parts_test::key(types::DDS, PAINT), &paint(), true)?;
        let package = folder.path().join("paint.package");
        std::fs::write(&package, writer.finish()?)?;
        let file = folder.path().join("lot.json");
        std::fs::write(&file, serde_json::to_vec(&demo::courtyard())?)?;
        let render = SavedSceneRenderer::open()?;
        let lot = open_courtyard(&render, folder.path())?;
        // The budgets here are in maps as they are drawn.
        let colors = Arc::new(Compositor::unpacked(&render.device, budget));
        let scene = Scene::sharing(&render.device, &colors)?;
        Ok(Self {
            render,
            lot,
            scene,
            colors,
            _folder: folder,
        })
    }

    /// One frame as the renderer draws it, seen from beside the first Sim.
    fn frame(&mut self, sims: &[Sim], selected: Option<u64>) -> Result<()> {
        *locked(&SIMS) = sims.to_vec();
        let gpu = (&self.render.device, &self.render.queue);
        self.scene.prepare(
            Some(Source::V5(visit)),
            1,
            &mut self.lot,
            gpu,
            &self.render.preview,
            selected,
        )?;
        let camera = CameraView::look_at([-1., 1., 0.], [9., 1., 0.], 1., [0.1, 1000.])?;
        self.scene.see(&camera, &mut self.lot);
        gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(())
    }

    /// Frames until the levels stay, and the work behind them is done.
    fn settle(&mut self, sims: &[Sim], selected: Option<u64>) -> Result<()> {
        let mut calm = 0;
        for _ in 0..2000 {
            let before = self.scene.crowd.levels();
            self.frame(sims, selected)?;
            let still = before == self.scene.crowd.levels() && !self.scene.crowd.busy();
            calm = if still { calm + 1 } else { 0 };
            if calm == 3 {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        anyhow::bail!("the crowd does not come to rest")
    }

    /// Maps in the same budget that are not of the crowd, as of portraits.
    fn hold(&self, count: usize) -> Result<Vec<super::materials::Colors>> {
        let gpu = (&self.render.device, &self.render.queue);
        let look = model(900)?.appearance;
        let compose = |_| {
            let colors = look.compose(self.lot.asset_vfs(), gpu, &self.colors)?;
            gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
            Ok(colors)
        };
        (0..count).map(compose).collect()
    }

    fn drawn(&self) -> Vec<u32> {
        let visible = |id: &&u32| self.lot.photo_character(**id).is_some();
        self.scene.actors.keys().filter(visible).copied().collect()
    }
}

fn alone() -> std::sync::MutexGuard<'static, ()> {
    let guard = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    set(&NO_MESH, &[]);
    set(&NO_PAINT, &[]);
    guard
}

/// Sims in a row away from the camera.
fn row(count: u32) -> Vec<Sim> {
    (1..=count)
        .map(|number| Sim {
            guid: 1000 + u64::from(number),
            outfit: number,
            place: [number as f32 * 4., 0., 0.],
        })
        .collect()
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_crowd_beyond_the_budget_loses_detail_far_away_and_gets_it_back() -> Result<()> {
    let _alone = alone();
    let budget = ROOM;
    let mut stage = Stage::open(budget)?;
    let sims = row(30);
    assert!(sims.len() * FULL > budget);
    let last = sims[29].guid;
    stage.settle(&sims, Some(last))?;
    assert_eq!(stage.drawn().len(), 30, "every Sim is drawn");
    assert!(stage.colors.resident_bytes() <= budget);
    let levels = stage.scene.crowd.levels();
    assert_eq!(levels[..5], [0; 5], "close Sims keep full detail");
    assert_eq!(levels[29], 0, "and so does the selected one");
    assert!(levels[28] > 0);
    assert!(levels[..29].windows(2).all(|pair| pair[0] <= pair[1]));

    // The others leave: the rest gets everything back, even the look of a Sim
    // whose new one is broken.
    set(&NO_MESH, &[77]);
    let mut few = [&sims[..3], &sims[20..24]].concat();
    few[6].outfit = 77;
    stage.settle(&few, None)?;
    assert_eq!(stage.scene.crowd.levels(), [0; 7]);
    assert_eq!(stage.colors.resident_bytes(), 7 * FULL);
    stage.settle(&[], None)?;
    assert_eq!(stage.colors.resident_bytes(), 0);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_sim_on_the_street_ends_at_a_kilometre() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ROOM)?;
    let mut sims = row(3);
    // One on the lot and two beside it. The camera is at x = -1.
    for (sim, x) in sims.iter_mut().zip([4., 998., 1001.]) {
        sim.place = [x, 0., 1.];
    }
    stage.settle(&sims, None)?;
    assert_eq!(stage.scene.actors.len(), 3);
    assert_eq!(stage.drawn(), [1, 2]);
    Ok(())
}

/// A town has many Sims in its streets. One that the camera does not see keeps
/// its last pose, and shows itself again only in the one it has now.
#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_sim_on_the_street_behind_the_camera_is_not_posed() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ROOM)?;
    let mut sims = row(2);
    let posed = |stage: &Stage, sim: Sim| {
        let last = stage.scene.actors[&sim.outfit].last.as_ref();
        last.map(|pose| pose.world[3][0])
    };
    // One on the lot, and one on the street behind the camera at x = -1.
    (sims[0].place, sims[1].place) = ([4., 0., 1.], [-60., 0., 1.]);
    stage.settle(&sims, None)?;
    (sims[0].place[0], sims[1].place[0]) = (5., -70.);
    stage.frame(&sims, None)?;
    assert_eq!(
        sims.iter().map(|&s| posed(&stage, s)).collect::<Vec<_>>(),
        [Some(5.), Some(-60.)]
    );
    // It comes into view: the first frame notes that, the next one draws it.
    sims[1].place[0] = 60.;
    stage.frame(&sims, None)?;
    assert_eq!(stage.drawn(), [1]);
    stage.frame(&sims, None)?;
    assert_eq!(posed(&stage, sims[1]), Some(60.));
    assert_eq!(stage.drawn(), [1, 2]);
    Ok(())
}

/// Portraits of the household and Sims of other lots take from the same
/// budget. The crowd gives way until the next guest has room.
#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn guests_go_on_coming_while_portraits_hold_maps() -> Result<()> {
    let _alone = alone();
    let budget = ROOM;
    let mut stage = Stage::open(budget)?;
    let held = stage.hold(3)?;
    assert_eq!(stage.colors.resident_bytes(), 3 * FULL);
    let mut sims = Vec::new();
    for guest in row(20) {
        sims.push(guest);
        stage.frame(&sims, None)?;
        assert_eq!(stage.drawn().len(), sims.len());
    }
    stage.settle(&sims, None)?;
    assert!(stage.colors.resident_bytes() <= budget);
    // The portraits go, and detail returns to all that fit with some room to
    // spare.
    drop(held);
    stage.settle(&sims[..10], None)?;
    assert_eq!(stage.scene.crowd.levels(), [0; 10]);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn only_the_sims_of_lots_that_are_not_shown_give_way() -> Result<()> {
    const SHOWN: u64 = 1;
    const OTHER: u64 = 2;
    let _alone = alone();
    let mut stage = Stage::open(ROOM)?;
    stage.settle(&row(6), None)?;
    let lot = open_courtyard(&stage.render, stage._folder.path())?;
    let lot = std::mem::replace(&mut stage.lot, lot);
    let scene = Scene::sharing(&stage.render.device, &stage.colors)?;
    let scene = std::mem::replace(&mut stage.scene, scene);
    stage.settle(&row(6), None)?;
    let held = stage.hold(1)?;
    let Stage {
        _folder,
        mut render,
        lot: other_lot,
        scene: other_scene,
        colors,
    } = stage;
    render.lots = BTreeMap::from([
        (SHOWN, (Default::default(), lot, scene)),
        (OTHER, (Default::default(), other_lot, other_scene)),
    ]);
    let levels = |render: &SavedSceneRenderer, lot| render.lots[&lot].2.crowd.levels();
    assert_eq!(levels(&render, SHOWN), [0; 6]);
    assert_eq!(levels(&render, OTHER), [0; 6]);

    // Nothing is free for the smaller copies: that is no failure of a Sim.
    let gpu = (&render.device, &render.queue);
    let filler = fill(&colors, &held[0], gpu, 12)?;
    assert!(colors.budget_bytes() - colors.resident_bytes() < HALF);
    render.rest_sims(SHOWN);
    assert_eq!(levels(&render, OTHER), [0; 6]);
    assert!((1..=6).all(|handle| !render.lots[&OTHER].2.crowd.failed(handle)));

    drop((held, filler));
    render.rest_sims(SHOWN);
    assert_eq!(levels(&render, OTHER), [2; 6]);
    assert_eq!(levels(&render, SHOWN), [0; 6], "the shown lot keeps detail");
    Ok(())
}

/// One frame in which the HUD asks for the portrait model of one Sim. Returns
/// whether the model was sent and whether it is there.
fn ask(portraits: &mut Elsewhere, stage: &Stage, outfit: u32) -> Result<(bool, bool)> {
    ask_beside(portraits, stage, outfit, |_, _| false)
}

/// [`ask`] while lots have the models that `open` tells.
fn ask_beside(
    portraits: &mut Elsewhere,
    stage: &Stage,
    outfit: u32,
    open: impl Fn(u32, u64) -> bool,
) -> Result<(bool, bool)> {
    let sent = Arc::new(AtomicBool::new(false));
    let asked = Arc::clone(&sent);
    portraits.refresh(
        &[5],
        move |_, context| {
            let key = |type_id| abi::SimKeyV1 {
                type_id,
                group: 0,
                instance: u64::from(outfit),
            };
            let model = abi::SimModelV2 {
                rig: key(SYNTHETIC),
                outfit: key(types::SIMO),
                outfit_bytes: [].as_slice().into(),
                meshes: [].as_slice().into(),
                deltas: [].as_slice().into(),
            };
            let sent = need_model(context, 5, outfit) != 0;
            asked.fetch_or(sent, Ordering::Relaxed);
            let actor = SimActorV2 {
                guid: 5,
                handle: outfit,
                level: 0,
                world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.; 3]],
                status: abi::READY,
                samples: [].as_slice().into(),
                model: if sent { &model } else { std::ptr::null() },
            };
            accept(context, &actor);
            1
        },
        open,
        stage.lot.character_assets(),
        (&stage.render.device, &stage.render.queue),
        &stage.render.preview,
    )?;
    (stage.render.device).poll(wgpu::PollType::wait_indefinitely())?;
    let mut models = Vec::new();
    portraits.publish([].into_iter(), &mut models);
    Ok((sent.load(Ordering::Relaxed), models.len() == 1))
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_portrait_does_not_wait_for_a_lot_that_gets_no_frames() -> Result<()> {
    const SHOWN: u64 = 1;
    const OTHER: u64 = 2;
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    stage.scene.impatient = true;
    let mut sims = row(1);
    sims[0].guid = 5;
    stage.frame(&sims, None)?;
    let lot = open_courtyard(&stage.render, stage._folder.path())?;
    let lot = std::mem::replace(&mut stage.lot, lot);
    let scene = std::mem::take(&mut stage.scene);
    assert!(scene.prepares(1, 5) && !scene.holds(1, 5));
    let lots = BTreeMap::from([(OTHER, (Default::default(), lot, scene))]);
    let mut portraits = Elsewhere::sharing(&stage.render.device, &stage.colors)?;
    // While the lot is shown, its next frame brings the model.
    let open = held_for_portraits(&lots, OTHER);
    let asked = ask_beside(&mut portraits, &stage, 1, open)?;
    assert_eq!(asked, (false, false));
    let open = held_for_portraits(&lots, SHOWN);
    let asked = ask_beside(&mut portraits, &stage, 1, open)?;
    assert_eq!(asked, (true, true));
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_portrait_without_memory_comes_when_there_is_some() -> Result<()> {
    let _alone = alone();
    let pause = || std::thread::sleep(crowd::FULL_PAUSE + Duration::from_millis(50));
    let stage = Stage::open(4 * FULL)?;
    let mut portraits = Elsewhere::sharing(&stage.render.device, &stage.colors)?;
    // Enough to begin with, too little to finish.
    let gpu = (&stage.render.device, &stage.render.queue);
    let held = stage.hold(1)?;
    let filler = fill(&stage.colors, &held[0], gpu, 7)?;
    let error = ask(&mut portraits, &stage, 1).expect_err("no memory");
    assert!(dresser::is_full(&error), "{error:#}");
    assert_eq!(ask(&mut portraits, &stage, 1)?, (false, false), "a pause");
    pause();
    // The log names the Sim once.
    assert_eq!(ask(&mut portraits, &stage, 1)?, (true, false));
    // Without room nobody tries.
    let rest = fill(&stage.colors, &held[0], gpu, 5)?;
    pause();
    assert_eq!(ask(&mut portraits, &stage, 1)?, (false, false));
    drop((held, filler, rest));
    assert_eq!(ask(&mut portraits, &stage, 1)?, (true, true));
    assert_eq!(ask(&mut portraits, &stage, 1)?, (false, true));
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn maps_that_do_not_fit_together_are_composed_one_after_another() -> Result<()> {
    let _alone = alone();
    // Each of the four maps keeps FULL and needs 12 MiB more until it is done:
    // that much for the last one after the others, more for any two at once.
    let stage = Stage::open(4 * FULL + (12 << 20))?;
    let mut look = model(1)?.appearance;
    let first = look.materials[0];
    look.materials = (0..4)
        .map(|index| super::materials::Material {
            category: 100 + index,
            ..first
        })
        .collect();
    let gpu = (&stage.render.device, &stage.render.queue);
    let colors = look.compose(stage.lot.asset_vfs(), gpu, &stage.colors)?;
    assert_eq!(colors.maps.len(), 4);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_portrait_without_a_texture_is_drawn_and_named_once() -> Result<()> {
    let _alone = alone();
    let stage = Stage::open(ASSET_BUDGET)?;
    let mut portraits = Elsewhere::sharing(&stage.render.device, &stage.colors)?;
    set(&NO_PAINT, &[3]);
    let error = ask(&mut portraits, &stage, 3).expect_err("a missing texture");
    assert!(format!("{error:#}").starts_with("a map of Sim 0000000000000005 is missing"));
    assert_eq!(ask(&mut portraits, &stage, 3)?, (false, true));
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn one_broken_sim_costs_neither_the_frame_nor_the_others() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    set(&NO_MESH, &[2]);
    set(&NO_PAINT, &[3]);
    let mut sims = row(4);
    stage.settle(&sims, None)?;
    // Without a mesh there is nothing to draw; without a texture there is.
    assert_eq!(stage.drawn(), [1, 3, 4]);
    // Nobody asks for the broken model in every frame.
    locked(&SENT).clear();
    stage.frame(&sims, None)?;
    assert!(locked(&SENT).is_empty());

    // Good Sims that change into something broken keep what they wear.
    set(&NO_MESH, &[2, 11]);
    set(&NO_PAINT, &[14]);
    (sims[0].outfit, sims[3].outfit) = (11, 14);
    sims[0].place = [5., 0., 0.];
    stage.settle(&sims, None)?;
    assert_eq!(stage.drawn(), [1, 3, 4]);
    let moved = stage.lot.photo_character(1).context("the first Sim")?;
    assert_eq!(moved.position, [5., 0., 0.], "it goes on moving");

    // One bad place is a matter of that Sim, too.
    let good = sims[2].place;
    sims[2].place = [f32::NAN; 3];
    stage.frame(&sims, None)?;
    assert_eq!(stage.drawn(), [1, 3, 4]);
    sims[2].place = good;

    // The outfits are repaired. The next attempts dress these Sims. The one
    // drawn without its texture still names a file that nobody has.
    set(&NO_MESH, &[]);
    set(&NO_PAINT, &[]);
    stage.scene.crowd.retry_now();
    stage.settle(&sims, None)?;
    assert_eq!(stage.drawn(), [2, 3, 11, 14]);
    let failed = |sim: &&Sim| stage.scene.crowd.failed(sim.outfit);
    let failed: Vec<u32> = sims.iter().filter(failed).map(|sim| sim.outfit).collect();
    assert_eq!(failed, [3]);
    assert_eq!(stage.colors.resident_bytes(), 3 * FULL);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn an_outfit_changed_two_hundred_times_leaves_nothing_behind() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(12 * FULL)?;
    let mut sims = row(2);
    for change in 0..200 {
        // Back and forth, each time as a model of its own.
        sims[0].outfit = 100 + change;
        stage.frame(&sims, None)?;
        assert_eq!(stage.scene.actors.len(), 2, "change {change}");
        assert_eq!(stage.colors.resident_bytes(), 2 * FULL, "change {change}");
    }
    assert_eq!(stage.drawn(), [2, 299]);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_sim_wears_the_old_outfit_until_the_new_one_is_ready() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    let mut sims = row(1);
    stage.frame(&sims, None)?;
    stage.scene.impatient = true;
    sims[0].outfit = 7;
    stage.frame(&sims, None)?;
    assert_eq!(stage.drawn(), [1], "the frame does not wait");
    assert!(
        stage.scene.prepares(7, sims[0].guid),
        "but the work goes on"
    );
    assert!(!stage.scene.nodes_pending(), "nor does the lot");
    for _ in 0..2000 {
        stage.frame(&sims, None)?;
        assert_eq!(stage.drawn().len(), 1, "never without an outfit");
        if stage.drawn() == [7] {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    anyhow::bail!("the new outfit never came")
}

impl Stage {
    /// Frames that do not wait, until the scene draws exactly these models.
    /// No frame may draw anything but these or the `old` ones.
    fn draw_only(&mut self, sims: &[Sim], old: &[u32], new: &[u32]) -> Result<()> {
        for _ in 0..5000 {
            self.frame(sims, None)?;
            let drawn = self.drawn();
            if drawn == new {
                return Ok(());
            }
            assert_eq!(drawn, old, "neither the old models nor the new ones");
            std::thread::sleep(Duration::from_millis(2));
        }
        anyhow::bail!("the models {new:?} never came")
    }
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn no_frame_waits_for_a_model_and_the_old_one_stays() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    stage.scene.impatient = true;
    let mut sims = row(1);
    let slow = locked(&SLOW);
    // A frame that waits for the model never ends here.
    stage.frame(&sims, None)?;
    assert!(stage.drawn().is_empty(), "nothing is drawn for a new Sim");
    assert!(stage.scene.crowd.waiting);
    drop(slow);
    stage.draw_only(&sims, &[], &[1])?;

    let slow = locked(&SLOW);
    sims[0].outfit = 7;
    for step in 0..5 {
        sims[0].place[0] = step as f32;
        stage.frame(&sims, None)?;
        assert_eq!(stage.drawn(), [1], "the old outfit stays");
        let place = stage.lot.photo_character(1).context("the Sim")?.position;
        assert_eq!(place[0], step as f32, "and goes on moving");
    }
    drop(slow);
    stage.draw_only(&sims, &[1], &[7])
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn the_newest_of_three_changes_wins() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    stage.scene.impatient = true;
    let mut sims = row(1);
    stage.draw_only(&sims, &[], &[1])?;
    let slow = locked(&SLOW);
    for outfit in [7, 8, 9] {
        sims[0].outfit = outfit;
        stage.frame(&sims, None)?;
        assert_eq!(stage.drawn(), [1]);
    }
    drop(slow);
    // Neither 7 nor 8 may show itself.
    stage.draw_only(&sims, &[1], &[9])?;
    stage.settle(&sims, None)?;
    assert_eq!(stage.drawn(), [9]);
    assert_eq!(stage.colors.resident_bytes(), FULL);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_sim_that_is_gone_leaves_nothing_and_may_come_back() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    stage.scene.impatient = true;
    let sims = row(1);
    let slow = locked(&SLOW);
    stage.frame(&sims, None)?;
    stage.frame(&[], None)?;
    drop(slow);
    stage.settle(&[], None)?;
    assert!(stage.scene.actors.is_empty() && stage.drawn().is_empty());
    assert_eq!(stage.colors.resident_bytes(), 0);

    // It is back before the work for it has stopped. That is no failure.
    let slow = locked(&SLOW);
    stage.frame(&sims, None)?;
    stage.frame(&[], None)?;
    stage.frame(&sims, None)?;
    drop(slow);
    stage.draw_only(&sims, &[], &[1])?;
    assert!(!stage.scene.crowd.failed(1));
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn the_household_comes_first_and_then_the_nearest() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    stage.scene.impatient = true;
    let sims = row(5);
    stage.scene.urgent = vec![sims[3].guid];
    let slow = locked(&SLOW);
    for _ in 0..3 {
        stage.frame(&sims, None)?;
    }
    let works = |sim: &&Sim| stage.scene.crowd.works_on(sim.outfit, sim.guid);
    let first: Vec<u32> = sims.iter().filter(works).map(|sim| sim.outfit).collect();
    assert_eq!(first, [1, 4], "two workers");
    drop(slow);
    stage.settle(&sims, None)?;
    assert_eq!(stage.drawn(), [1, 2, 3, 4, 5]);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn the_sim_of_a_photo_comes_before_the_household() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    stage.scene.impatient = true;
    let sims = row(5);
    stage.scene.urgent = vec![sims[1].guid, sims[2].guid];
    stage.scene.photographed = vec![sims[4].guid];
    let slow = locked(&SLOW);
    stage.frame(&sims, None)?;
    let works = |sim: &&Sim| stage.scene.crowd.works_on(sim.outfit, sim.guid);
    let first: Vec<u32> = sims.iter().filter(works).map(|sim| sim.outfit).collect();
    assert_eq!(first, [5]);
    assert!(stage.scene.awaits(&[sims[4].guid]));
    drop(slow);
    stage.settle(&sims, None)?;
    assert!(!stage.scene.awaits(&[sims[4].guid]), "it has its model");
    Ok(())
}

/// The native side may wait for a lock that the scripts hold.
#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_scene_ends_while_a_model_is_stuck() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    stage.scene.impatient = true;
    let slow = locked(&SLOW);
    stage.frame(&row(2), None)?;
    stage.frame(&row(2), None)?;
    let start = Instant::now();
    stage.scene = Scene::default();
    assert!(start.elapsed() < Duration::from_secs(4), "one short wait");
    drop(slow);
    Ok(())
}

/// The lot of these tests has no menu lights, so no head can be drawn.
#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_menu_without_its_picture_does_not_end_the_frame() -> Result<()> {
    let _alone = alone();
    let mut stage = Stage::open(ASSET_BUDGET)?;
    let gpu = (&stage.render.device, &stage.render.queue);
    for _ in 0..2 {
        let images = stage.scene.prepare_heads_with(
            |need, sink, context| {
                let key = |type_id| abi::SimKeyV1 {
                    type_id,
                    group: 0,
                    instance: 1,
                };
                let model = abi::SimModelV2 {
                    rig: key(SYNTHETIC),
                    outfit: key(types::SIMO),
                    outfit_bytes: [].as_slice().into(),
                    meshes: [].as_slice().into(),
                    deltas: [].as_slice().into(),
                };
                let needed = need(context, 5, 9) != 0;
                let actor = SimActorV2 {
                    guid: 5,
                    handle: 9,
                    level: 0,
                    world: [[0.; 3]; 4],
                    status: abi::READY,
                    samples: [].as_slice().into(),
                    model: if needed { &model } else { std::ptr::null() },
                };
                let mut scene = abi::UiSimSceneV2::default();
                scene.head.window = 3;
                (scene.head.size, scene.head.extent) = ([64.; 2], [64; 2]);
                sink(context, &actor, &scene);
                1
            },
            |_| 0,
            stage.lot.asset_vfs(),
            gpu,
            &stage.render.preview,
        )?;
        assert!(images.is_empty());
    }
    Ok(())
}
