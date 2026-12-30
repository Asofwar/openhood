//! Pictures of every kind of ghost and occult Sim, and what a crowd of ghosts
//! costs. The Sims come from a saved world, the places and looks from the test.
use std::cell::{Cell, RefCell};

use oh_render::preview::{RenderTarget, SceneLight};
use oh_ui::lot_data::{
    structures::{BuildingView, RoofVisibility},
    viewer::{open_lot_with_install, LotFrameOptions},
};

use super::{
    lot_frame::{read_rgb, Entry},
    *,
};
use crate::saved_scene::{finish_gpu_work, SavedSceneRenderer, ASSET_BUDGET};

const KINDS: u32 = 26;

/// How often every actor is there and how they look: how many of them are
/// ghosts, their type and their opacity.
#[derive(Clone, Copy)]
struct Crowd {
    copies: usize,
    ghosts: usize,
    kind: u32,
    opacity: f32,
    /// The occult look of all.
    occult: u32,
}

const LIVING: Crowd = Crowd {
    copies: 1,
    ghosts: 0,
    kind: 0,
    opacity: 1.,
    occult: 0,
};

thread_local! {
    static CROWD: Cell<Crowd> = const { Cell::new(LIVING) };
    static ACTORS: RefCell<Option<(AssetServer, Vec<Entry>)>> = const { RefCell::new(None) };
}

extern "system" fn visit(
    _: u64,
    need: Option<abi::NeedSimModelV1>,
    sink: Option<abi::SimSinkV7>,
    context: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    let crowd = CROWD.get();
    ACTORS.with_borrow(|actors| {
        let Some((server, actors)) = actors else {
            return -1;
        };
        let count = crowd.copies * actors.len();
        for index in 0..count {
            let (copy, entry) = (index / actors.len(), &actors[index % actors.len()]);
            // Each copy is a Sim of its own: a Sim wears one model at a time.
            let guid = entry.sim.guid ^ ((copy as u64) << 48);
            let mut world = entry.world;
            world[3][2] += 1.2 * copy as f32 * (actors.len() as f32 / 9.).ceil();
            let state = entry.character.outfit.appearance.age_gender_species();
            let kind = if index < crowd.ghosts { crowd.kind } else { 0 };
            let ghost = SimActorV6 {
                base: SimActorV5 {
                    base: SimActorV4 {
                        base: SimActorV3 {
                            base: SimActorV2 {
                                guid,
                                handle: index as u32 + 1,
                                level: 0,
                                world,
                                status: abi::READY,
                                samples: entry.sim.samples.as_slice().into(),
                                model: std::ptr::null(),
                            },
                            rotations: [].as_slice().into(),
                        },
                        translations: [].as_slice().into(),
                    },
                    opacity: crowd.opacity,
                },
                ghost: [kind, state],
                shader_seconds: 3.,
            };
            let mut actor = abi::SimActorV7 {
                base: ghost,
                ik_targets: [].as_slice().into(),
                occult: crowd.occult,
            };
            if need(context, guid, index as u32 + 1) == 0 {
                sink(context, &actor);
                continue;
            }
            let sent = abi::with_model(
                &entry.character,
                &entry.outfit_bytes,
                &entry.scene,
                Some(entry.sim.rig),
                server.vfs(),
                |model| {
                    actor.base.base.base.base.base.model = model;
                    sink(context, &actor);
                },
            );
            if let Err(error) = sent {
                eprintln!("saved Sim {:016X}: {error:#}", entry.sim.guid);
                return -1;
            }
        }
        count as i32
    })
}

/// The lot with the actors in rows and the camera before them.
struct Stage {
    render: SavedSceneRenderer,
    lot: OpenLot,
    id: u64,
    level: u32,
    eye: Vec3,
    aim: Vec3,
    _cache: tempfile::TempDir,
}

/// Places the Sims `pick` keeps side by side, `columns` in a row, on open
/// ground of the lot.
fn stage(columns: usize, pick: impl Fn(&[Saved], &Saved) -> bool) -> Result<Stage> {
    let root = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?);
    let path = env::var("OPENHOOD_TEST_NHD").context("OPENHOOD_TEST_NHD")?;
    let id = env::var("OPENHOOD_TEST_LOT").context("OPENHOOD_TEST_LOT")?;
    let id = u64::from_str_radix(&id, 16)?;
    let package = Package::open(&path)?;
    let cache = tempfile::tempdir()?;
    let player = env::var_os("OPENHOOD_USER_DIR").map(PathBuf::from);
    let user_dir = player.as_deref().unwrap_or_else(|| cache.path());
    let game = GameInstall::discover_with_user_content(&root, Some(user_dir))?;
    let vfs = Vfs::with_cache(game.sources().to_vec(), &cache.path().join("index"))?;
    let mut server = AssetServer::new(vfs, 2, ASSET_BUDGET)?;
    character_assembly::register(&mut server)?;

    let render = SavedSceneRenderer::open()?;
    let lot = open_lot_with_install(
        &format!("world:{path}#{:08X}:00000000:{id:016X}", types::LDES),
        &[],
        (Some(&root), Some(user_dir)),
        0,
        ASSET_BUDGET,
        (&render.device, &render.queue),
        &render.preview,
    )?;
    let outfits = outfits(&package)?;
    let all = placements(&package)?;
    // The first Sim that stands on this lot tells where open ground is.
    let place = all
        .iter()
        .filter(|sim| sim.location.is_some_and(|l| l.level != i32::MAX))
        .filter_map(|sim| sim.transform.as_ref())
        .find(|transform| {
            transform.parent.is_none() && lot.particle_position(transform.position, true).is_some()
        })
        .map(|transform| Vec3::from_array(transform.position))
        .context("nobody stands on this lot")?;
    let mut chosen: Vec<Saved> = Vec::new();
    for sim in all {
        if pick(&chosen, &sim) {
            chosen.push(sim);
        }
    }
    ensure!(!chosen.is_empty(), "no Sims to draw");
    let rows = chosen.len().div_ceil(columns);
    let mut actors = Vec::new();
    for (index, sim) in chosen.into_iter().enumerate() {
        let (row, column) = (index / columns, index % columns);
        let x = column as f32 - (columns - 1) as f32 / 2.;
        let offset = Vec3::new(x, 0., 1.2 * row as f32);
        let world = [
            [-1., 0., 0.],
            [0., 1., 0.],
            [0., 0., -1.],
            (place + offset).to_array(),
        ];
        let bytes = &outfits[&sim.outfit];
        actors.push(Entry::assemble(&server, sim, bytes, world)?);
    }
    ACTORS.set(Some((server, actors)));
    let level = lot.level_id(0).context("missing ground floor")?;
    let distance = 2. + 0.9 * columns as f32 + 0.3 * rows as f32;
    Ok(Stage {
        render,
        lot,
        id,
        level,
        eye: place + Vec3::new(-0.35 * distance, 1.4 + 0.15 * distance, -distance),
        aim: place + Vec3::new(0., 0.8, 0.6 * (rows - 1) as f32),
        _cache: cache,
    })
}

impl Stage {
    fn frame(&mut self, scene: &mut Scene, target: &RenderTarget, crowd: Crowd) -> Result<bool> {
        CROWD.set(crowd);
        let gpu = (&self.render.device, &self.render.queue);
        let camera =
            self.lot
                .view_from_world_pose(self.eye.to_array(), self.aim.to_array(), target.size)?;
        let preview = &self.render.preview;
        let source = Some(Source::V7(visit));
        let validation = gpu.0.push_error_scope(wgpu::ErrorFilter::Validation);
        scene.prepare(source, self.id, &mut self.lot, gpu, preview, None)?;
        let options = LotFrameOptions {
            view: BuildingView::WallsDown(self.level),
            roofs: RoofVisibility::Hidden,
            light: SceneLight::default(),
        };
        let renderer = &self.render.renderer;
        let (status, _) = self
            .lot
            .draw(gpu, preview, renderer, target, &camera, &options)?;
        finish_gpu_work(gpu.0, validation)?;
        ensure!(status.actors_drawn > 0, "the crowd is out of view");
        Ok(status.pending_resources == 0 && status.loading == 0)
    }

    /// Draws until the surroundings are there, or stop getting better.
    fn settle(&mut self, scene: &mut Scene, target: &RenderTarget) -> Result<()> {
        let start = Instant::now();
        while !self.frame(scene, target, LIVING)? && start.elapsed() < Duration::from_secs(45) {}
        Ok(())
    }
}

#[test]
#[ignore = "requires the P01 .nhd, installation, lot ID and wgpu"]
fn every_kind_of_ghost_is_drawn_and_can_come_back_to_life() -> Result<()> {
    let output = env::var_os("OPENHOOD_TEST_FRAME_OUTPUT").map(PathBuf::from);
    // One Sim for every rig: people and animals.
    let mut stage = stage(4, |chosen, sim| {
        chosen.len() < 4 && chosen.iter().all(|other| other.rig != sim.rig)
    })?;
    let mut scene = Scene::default();
    let size = [512, 320];
    let target = RenderTarget::new(&stage.render.device, size);
    stage.settle(&mut scene, &target)?;
    let mut shot = |crowd: Crowd| -> Result<image::RgbImage> {
        stage.frame(&mut scene, &target, crowd)?;
        read_rgb((&stage.render.device, &stage.render.queue), &target)
    };
    let save = |image: &image::RgbImage, name: &str| -> Result<()> {
        if let Some(path) = &output {
            std::fs::create_dir_all(path)?;
            image.save(path.join(format!("{name}.png")))?;
        }
        Ok(())
    };
    let living = shot(LIVING)?;
    save(&living, "00")?;
    let changed = |image: &image::RgbImage| {
        let pairs = image.pixels().zip(living.pixels());
        pairs.filter(|(a, b)| a != b).count()
    };
    let ghosts = |kind, opacity| Crowd {
        copies: 1,
        ghosts: usize::MAX,
        kind,
        opacity,
        occult: 0,
    };
    // Scenery that still loads or moves changes some pixels by itself.
    let noise = changed(&shot(LIVING)?);
    let columns = 4;
    let rows = (KINDS + 1).div_ceil(columns);
    let mut sheet = image::RgbImage::new(columns * size[0], rows * size[1]);
    image::imageops::replace(&mut sheet, &living, 0, 0);
    for kind in 1..=KINDS {
        let image = shot(ghosts(kind, 1.))?;
        let count = changed(&image);
        eprintln!("type={kind} changed_pixels={count} still={noise}");
        assert!(count > noise + 1000, "ghost type {kind}");
        save(&image, &format!("{kind:02}"))?;
        let (x, y) = (kind % columns * size[0], kind / columns * size[1]);
        image::imageops::replace(&mut sheet, &image, x.into(), y.into());
    }
    save(&sheet, "all")?;
    save(&shot(ghosts(1, 0.5))?, "01-half-faded")?;
    // An unknown type and no type leave the Sims as they are.
    for kind in [KINDS + 1, 0] {
        assert!(changed(&shot(ghosts(kind, 1.))?) <= noise + 200);
    }
    ACTORS.set(None);
    Ok(())
}

#[test]
#[ignore = "requires the P01 .nhd, installation, lot ID and wgpu"]
fn every_occult_look_shows_on_a_face_and_goes_away() -> Result<()> {
    let output = env::var_os("OPENHOOD_TEST_FRAME_OUTPUT").map(PathBuf::from);
    // The rig of an adult is that of most Sims.
    let adult = b"aurig"
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
            hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(*byte)
        });
    let mut stage = stage(1, |chosen, sim| {
        chosen.is_empty() && sim.rig.instance == adult
    })?;
    // Its clip could take it out of the picture.
    ACTORS.with_borrow_mut(|actors| {
        for actor in actors.iter_mut().flat_map(|(_, actors)| actors) {
            actor.sim.samples.clear();
        }
    });
    let place = stage.aim - Vec3::Y * 0.8;
    (stage.eye, stage.aim) = (place + Vec3::new(0.1, 1.68, -0.9), place + Vec3::Y * 1.62);
    let mut scene = Scene::default();
    let size = [512; 2];
    let target = RenderTarget::new(&stage.render.device, size);
    stage.settle(&mut scene, &target)?;
    let mut shot = |occult| -> Result<image::RgbImage> {
        stage.frame(&mut scene, &target, Crowd { occult, ..LIVING })?;
        read_rgb((&stage.render.device, &stage.render.queue), &target)
    };
    let living = shot(0)?;
    let changed = |image: &image::RgbImage| {
        let pairs = image.pixels().zip(living.pixels());
        pairs.filter(|(a, b)| a != b).count()
    };
    let noise = changed(&shot(0)?);
    let mut sheet = image::RgbImage::new(5 * size[0], size[1]);
    image::imageops::replace(&mut sheet, &living, 0, 0);
    let mut counts = Vec::new();
    let looks = [abi::VAMPIRE, abi::GENIE, abi::WEREWOLF, abi::ALIEN];
    for (index, look) in (1u32..).zip(looks) {
        let image = shot(look)?;
        let count = changed(&image);
        eprintln!("look={look} changed_pixels={count} still={noise}");
        counts.push(count);
        image::imageops::replace(&mut sheet, &image, (index * size[0]).into(), 0);
        assert!(changed(&shot(0)?) <= noise + 50, "after look {look}");
    }
    if let Some(path) = &output {
        std::fs::create_dir_all(path)?;
        sheet.save(path.join("occult.png"))?;
    }
    assert!(counts.iter().all(|&n| n > noise + 50), "{counts:?}");
    ACTORS.set(None);
    Ok(())
}

#[test]
#[ignore = "requires the P01 .nhd, installation, lot ID and wgpu; run it optimized"]
fn the_frame_time_of_a_crowd_with_and_without_ghosts() -> Result<()> {
    let mut stage = stage(9, |chosen, _| chosen.len() < 18)?;
    // Copies of a Sim do not share their colors, so a crowd takes more memory
    // than the game grants to one lot.
    let mut scene = Scene {
        pipelines: Some(Pipelines {
            skinning: SkinningPipeline::new(&stage.render.device)?,
            colors: Compositor::new(&stage.render.device, 8 * ASSET_BUDGET).into(),
        }),
        ..Default::default()
    };
    let target = RenderTarget::new(&stage.render.device, [1920, 1080]);
    stage.settle(&mut scene, &target)?;
    let crowds = [0, 1, 10, usize::MAX].map(|ghosts| Crowd {
        copies: 3,
        ghosts,
        kind: 1,
        opacity: 1.,
        occult: 0,
    });
    let mut times: [Vec<f64>; 4] = Default::default();
    // The looks take turns, so that a change of the clocks meets all of them.
    for round in 0..12 {
        for (crowd, times) in crowds.into_iter().zip(&mut times) {
            for frame in 0..25 {
                let start = Instant::now();
                stage.frame(&mut scene, &target, crowd)?;
                if round > 0 && frame > 4 {
                    times.push(start.elapsed().as_secs_f64() * 1000.);
                }
            }
        }
    }
    let count = scene.current.placed;
    for (crowd, times) in crowds.iter().zip(&mut times) {
        times.sort_by(f64::total_cmp);
        let at = |part: f64| times[(times.len() as f64 * part) as usize];
        eprintln!(
            "sims={count} ghosts={} median={:.3} ms p10={:.3} p90={:.3}",
            crowd.ghosts.min(count),
            at(0.5),
            at(0.1),
            at(0.9)
        );
    }
    ACTORS.set(None);
    Ok(())
}
