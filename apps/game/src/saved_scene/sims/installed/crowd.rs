//! What the composed colors of a crowd cost, measured on the Sims of a save.
use super::*;

/// Sims of the save, assembled once. The world has fewer than the largest
/// crowd, so the crowd wears some outfits twice, as copies that share nothing.
struct Cast {
    server: AssetServer,
    sims: Vec<(
        game_character::GameCharacter,
        Vec<u8>,
        character_assembly::CharacterScene,
        Tgi,
    )>,
}

impl Cast {
    fn open() -> Result<Self> {
        let root = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?);
        let world = env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("OPENHOOD_TEST_SAVE_WORLD")?;
        let package = Package::open(world)?;
        let game = GameInstall::discover_with_user_content(&root, None)?;
        let cache = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(game.sources().to_vec(), &cache.path().join("index"))?;
        let mut server = AssetServer::new(vfs, 2, crate::saved_scene::ASSET_BUDGET)?;
        character_assembly::register(&mut server)?;
        let outfits = outfits(&package)?;
        let mut sims = Vec::new();
        for sim in placements(&package)? {
            let bytes = &outfits[&sim.outfit];
            let outfit = sim_presets::parse_simo(bytes)?;
            let character = game_character::from_outfit(server.vfs(), sim.outfit, outfit)?;
            let request = character_assembly::request_installed(&server, &character.spec)?;
            while request.is_pending() {
                std::thread::sleep(Duration::from_millis(1));
            }
            let scene = request.scene().context("assemble a saved Sim")?;
            sims.push((character, bytes.clone(), scene, sim.rig));
        }
        Ok(Self { server, sims })
    }

    fn model(&self, index: usize) -> Result<model::Model> {
        let (character, bytes, scene, rig) = &self.sims[index % self.sims.len()];
        let vfs = self.server.vfs();
        abi::with_model(character, bytes, scene, Some(*rig), vfs, |data| {
            // SAFETY: the adapter lends every attribute until this callback returns.
            unsafe { model::Model::copy(data, vfs) }
        })?
    }
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_TEST_SAVE_WORLD and a GPU"]
fn the_cost_of_a_crowd() -> Result<()> {
    let cast = Cast::open()?;
    let vfs = cast.server.vfs();
    let render = super::super::super::SavedSceneRenderer::open()?;
    let gpu = (&render.device, &render.queue);
    let pipelines = Pipelines {
        skinning: SkinningPipeline::new(gpu.0)?,
        colors: Arc::new(Compositor::new(gpu.0, 1 << 40)),
    };
    let mib = |bytes: usize| bytes as f64 / f64::from(1 << 20);
    let mut crowd = Vec::new();
    let (mut worst, mut total, mut flight) = (Duration::ZERO, Duration::ZERO, 0);
    let mut sizes = BTreeMap::new();
    for index in 0..60 {
        let model = cast.model(index)?;
        let settled = pipelines.colors.resident_bytes();
        let start = Instant::now();
        let colors = model.appearance.compose(vfs, gpu, &pipelines.colors)?;
        let took = start.elapsed();
        for map in &colors.maps {
            let texture = map.texture();
            *sizes
                .entry([texture.width(), texture.height()])
                .or_insert(0usize) += 1;
        }
        let maps = colors.maps.len();
        flight = flight.max(pipelines.colors.resident_bytes() - settled);
        gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
        let kept = pipelines.colors.resident_bytes() - settled;
        eprintln!(
            "sim={index} maps={maps} parts={} kept={:.1} MiB compose={took:?} gpu_done={:?}",
            model.mesh.parts.len(),
            mib(kept),
            start.elapsed()
        );
        worst = worst.max(took);
        total += took;
        crowd.push(colors);
        if matches!(crowd.len(), 1 | 10 | 30 | 60) {
            eprintln!(
                "CROWD sims={} resident={:.1} MiB mean={:?} worst={worst:?} most in flight for one={:.1} MiB",
                crowd.len(),
                mib(pipelines.colors.resident_bytes()),
                total / crowd.len() as u32,
                mib(flight)
            );
        }
    }
    eprintln!("map sizes {sizes:?}");
    // Outfits back and forth: nothing may stay behind.
    crowd.truncate(1);
    gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
    for change in 0..20 {
        let model = cast.model(change % 2)?;
        crowd[0] = model.appearance.compose(vfs, gpu, &pipelines.colors)?;
        gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
        eprintln!(
            "CHANGE {change} resident={:.1} MiB",
            mib(pipelines.colors.resident_bytes())
        );
    }
    drop(crowd);
    gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
    assert_eq!(pipelines.colors.resident_bytes(), 0);
    Ok(())
}

/// A Sim of the crowd: its handle, the member of the cast it looks like and
/// its place.
#[derive(Clone, Copy)]
struct Extra {
    guid: u64,
    handle: u32,
    look: usize,
    place: [f32; 3],
}

thread_local! {
    static CAST: std::cell::RefCell<Option<Cast>> = const { std::cell::RefCell::new(None) };
    /// The longest time in which one model was sent.
    static MODELS: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
    static CROWD: std::cell::RefCell<Vec<Extra>> = const { std::cell::RefCell::new(Vec::new()) };
}

extern "system" fn visit(
    _: u64,
    need: Option<abi::NeedSimModelV1>,
    sink: Option<abi::SimSinkV2>,
    context: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    CAST.with_borrow(|cast| {
        let Some(cast) = cast else { return -1 };
        CROWD.with_borrow(|crowd| {
            for extra in crowd {
                let actor = |model| SimActorV2 {
                    guid: extra.guid,
                    handle: extra.handle,
                    level: 0,
                    world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], extra.place],
                    status: abi::READY,
                    samples: [].as_slice().into(),
                    model,
                };
                if need(context, extra.guid, extra.handle) == 0 {
                    sink(context, &actor(std::ptr::null()));
                    continue;
                }
                let (character, bytes, scene, rig) = &cast.sims[extra.look % cast.sims.len()];
                let vfs = cast.server.vfs();
                let start = Instant::now();
                let sent = abi::with_model(character, bytes, scene, Some(*rig), vfs, |model| {
                    sink(context, &actor(model));
                });
                MODELS.set(MODELS.get().max(start.elapsed()));
                if let Err(error) = sent {
                    eprintln!("crowd: {error:#}");
                    return -1;
                }
            }
            crowd.len() as i32
        })
    })
}

/// Time of the frames as the crowd grows, changes clothes and leaves.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_TEST_SAVE_WORLD, OPENHOOD_TEST_LOT and a GPU"]
fn frames_with_a_crowd() -> Result<()> {
    let root = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?);
    let world = env::var("OPENHOOD_TEST_SAVE_WORLD")?;
    let id = Tgi {
        type_id: types::LDES,
        group: 0,
        instance: u64::from_str_radix(&env::var("OPENHOOD_TEST_LOT")?, 16)?,
    };
    CAST.set(Some(Cast::open()?));
    let render = super::super::super::SavedSceneRenderer::open()?;
    let gpu = (&render.device, &render.queue);
    for budget in [
        crate::saved_scene::device::sim_budget(&render.adapter, false),
        crate::saved_scene::ASSET_BUDGET,
    ] {
        let mut lot = oh_ui::lot_data::viewer::open_lot_with_install(
            &format!("world:{world}#{id}"),
            &[],
            (Some(&root), None),
            0,
            crate::saved_scene::ASSET_BUDGET,
            gpu,
            &render.preview,
        )?;
        lot.place_in_world([0.; 3]);
        let colors = Arc::new(Compositor::new(gpu.0, budget));
        let mut scene = Scene::sharing(gpu.0, &colors)?;
        scene.impatient = true;
        let mut peak = 0;
        let mut run = |lot: &mut OpenLot, name: &str, crowd: &[Extra]| -> Result<()> {
            CROWD.set(crowd.to_vec());
            let start = Instant::now();
            let (mut frames, mut calm, mut ready) = (Vec::new(), 0, None);
            while calm < 5 {
                ensure!(start.elapsed() < Duration::from_secs(300), "no end");
                let frame = Instant::now();
                let source = Some(Source::V2(visit));
                let levels = scene.crowd.levels();
                scene.prepare(source, 1, lot, gpu, &render.preview, None)?;
                frames.push(frame.elapsed());
                peak = peak.max(colors.resident_bytes());
                let [eye, target] = [[-3., 2., 0.], [9., 1., 0.]]
                    .map(|point| lot.world_vector_to_lot(Vec3::from_array(point)).to_array());
                let camera =
                    oh_render::preview::CameraView::look_at(eye, target, 1.5, [0.1, 1000.])?;
                scene.see(&camera, lot);
                gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
                if !scene.crowd.waiting {
                    ready.get_or_insert(start.elapsed());
                }
                let still = !scene.crowd.waiting && !scene.crowd.busy();
                let same = levels == scene.crowd.levels();
                calm = if still && same { calm + 1 } else { 0 };
                std::thread::sleep(Duration::from_millis(4));
            }
            ensure!(scene.actors.len() == crowd.len(), "some Sims have no model");
            frames.sort();
            let levels = scene.crowd.levels();
            let count = |level| levels.iter().filter(|&&l| l == level).count();
            eprintln!(
                "FRAMES {name} budget={} MiB sims={} dressed after {:?}; prepare median={:?} p99={:?} worst={:?} of {}, sending a model took up to {:?}; resident={} MiB peak={} MiB levels={:?}",
                budget >> 20,
                levels.len(),
                ready.unwrap_or_default(),
                frames[frames.len() / 2],
                frames[frames.len() * 99 / 100],
                frames[frames.len() - 1],
                frames.len(),
                MODELS.take(),
                colors.resident_bytes() >> 20,
                peak >> 20,
                [count(0), count(1), count(2), count(3)]
            );
            Ok(())
        };
        let mut crowd: Vec<Extra> = (0..60)
            .map(|index| Extra {
                guid: 100 + index as u64,
                handle: 1 + index as u32,
                look: index,
                place: [(index / 3) as f32 * 3., 0., (index % 3) as f32 * 2. - 2.],
            })
            .collect();
        // The last looks stay free for the changes of outfit.
        crowd
            .iter_mut()
            .filter(|sim| (51..53).contains(&sim.look))
            .for_each(|sim| sim.look = 0);
        for count in [1, 10, 30, 60] {
            run(&mut lot, "arrivals", &crowd[..count])?;
        }
        for change in 0..6 {
            // Somewhere in the crowd nobody else has these looks.
            crowd[0].handle = 1000 + change;
            crowd[0].look = 51 + change as usize % 2;
            run(&mut lot, "outfit", &crowd)?;
        }
        run(&mut lot, "left", &crowd[..10])?;
        run(&mut lot, "empty", &[])?;
        ensure!(colors.resident_bytes() == 0, "something stays behind");
    }
    Ok(())
}
