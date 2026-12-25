//! Offscreen check for a saved lot with globally placed Sims. No save loader is used.
use std::cell::RefCell;

use glam::Quat;
use oh_assets::{character_assembly::CharacterScene, game_character::GameCharacter};
use oh_render::preview::{RenderTarget, SceneLight};
use oh_ui::lot_data::{
    structures::{BuildingView, RoofVisibility},
    viewer::{open_lot_with_install, LotFrameOptions},
};

use super::*;
use crate::saved_scene::{finish_gpu_work, SavedSceneRenderer, ASSET_BUDGET};

pub(super) struct Entry {
    pub sim: Saved,
    pub outfit_bytes: Vec<u8>,
    pub world: [[f32; 3]; 4],
    pub character: GameCharacter,
    pub scene: CharacterScene,
}

impl Entry {
    pub(super) fn assemble(
        server: &AssetServer,
        sim: Saved,
        outfit_bytes: &[u8],
        world: [[f32; 3]; 4],
    ) -> Result<Self> {
        let outfit = sim_presets::parse_simo(outfit_bytes)?;
        let character = game_character::from_outfit(server.vfs(), sim.outfit, outfit)?;
        let request = character_assembly::request_installed(server, &character.spec)?;
        let start = Instant::now();
        let scene = loop {
            if let Some(scene) = request.scene() {
                break scene;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(30),
                "assembly timeout"
            );
            std::thread::sleep(Duration::from_millis(1));
        };
        Ok(Self {
            sim,
            outfit_bytes: outfit_bytes.to_vec(),
            world,
            character,
            scene,
        })
    }
}

struct Snapshot {
    lot: u64,
    server: AssetServer,
    actors: Vec<Entry>,
    uploads: usize,
}

thread_local! {
    static SNAPSHOT: RefCell<Option<Snapshot>> = const { RefCell::new(None) };
}

extern "system" fn visit(
    lot: u64,
    need: Option<abi::NeedSimModelV1>,
    sink: Option<abi::SimSinkV2>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    SNAPSHOT.with_borrow_mut(|snapshot| {
        let Some(snapshot) = snapshot.as_mut().filter(|s| s.lot == lot) else {
            return -1;
        };
        for (index, entry) in snapshot.actors.iter().enumerate() {
            let mut actor = SimActorV2 {
                guid: entry.sim.guid,
                handle: index as u32 + 1,
                level: entry.sim.location.map_or(i32::MAX, |l| l.level),
                world: entry.world,
                status: abi::READY,
                samples: entry.sim.samples.as_slice().into(),
                model: std::ptr::null(),
            };
            if need.is_some_and(|n| n(context, actor.guid, actor.handle) == 0) {
                sink(context, &actor);
            } else {
                snapshot.uploads += 1;
                if let Err(error) = abi::with_model(
                    &entry.character,
                    &entry.outfit_bytes,
                    &entry.scene,
                    Some(entry.sim.rig),
                    snapshot.server.vfs(),
                    |model| {
                        actor.model = model;
                        sink(context, &actor);
                    },
                ) {
                    eprintln!("static saved Sim: {error:#}");
                    return -1;
                }
            }
        }
        snapshot.actors.len() as i32
    })
}

fn snapshot(package: &Package, server: AssetServer, lot: &OpenLot, id: u64) -> Result<Snapshot> {
    let outfits = outfits(package)?;
    let mut actors = Vec::new();
    for sim in placements(package)? {
        let (Some(transform), Some(location)) = (&sim.transform, sim.location) else {
            continue;
        };
        if transform.parent.is_some() || location.level == i32::MAX {
            continue;
        }
        let Some(local) = lot.particle_position(transform.position, true) else {
            continue;
        };
        assert!((local[0] - location.x).abs() < 0.001 && (local[2] - location.z).abs() < 0.001);
        let basis = Mat4::from_quat(Quat::from_array(transform.rotation));
        let world = [
            basis.x_axis.truncate().to_array(),
            basis.y_axis.truncate().to_array(),
            basis.z_axis.truncate().to_array(),
            transform.position,
        ];
        let bytes = &outfits[&sim.outfit];
        actors.push(Entry::assemble(&server, sim, bytes, world)?);
    }
    Ok(Snapshot {
        lot: id,
        server,
        actors,
        uploads: 0,
    })
}

#[test]
#[ignore = "requires the P01 .nhd, installation, lot ID and wgpu"]
fn repeated_lot_frames() -> Result<()> {
    let root = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?);
    let path = env::var("OPENHOOD_TEST_NHD")?;
    let package = Package::open(&path)?;
    let id = u64::from_str_radix(&env::var("OPENHOOD_TEST_LOT")?, 16)?;
    let cache = tempfile::tempdir()?;
    let player = env::var_os("OPENHOOD_USER_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let user_dir = player.as_deref().unwrap_or_else(|| cache.path());
    let game = GameInstall::discover_with_user_content(&root, Some(user_dir))?;
    let vfs = Vfs::with_cache(game.sources().to_vec(), &cache.path().join("index"))?;
    let mut server = AssetServer::new(vfs, 2, ASSET_BUDGET)?;
    character_assembly::register(&mut server)?;

    let render = SavedSceneRenderer::open()?;
    let gpu = (&render.device, &render.queue);
    let key = Tgi {
        type_id: types::LDES,
        group: 0,
        instance: id,
    };
    let mut lot = open_lot_with_install(
        &format!("world:{path}#{key}"),
        &[],
        (Some(&root), Some(user_dir)),
        0,
        ASSET_BUDGET,
        gpu,
        &render.preview,
    )?;
    let snapshot = snapshot(&package, server, &lot, id)?;
    assert_eq!(snapshot.actors.len(), 2);
    let target = RenderTarget::new(gpu.0, [1280, 720]);
    let mut views = Vec::new();
    if let Ok(view) = env::var("OPENHOOD_TEST_CAMERA") {
        let [eye, aim]: [[f32; 3]; 2] = serde_json::from_str(&view)?;
        views.push(("saved-camera".to_string(), eye, aim));
    }
    // The saved camera can target a different room. Frame the pair from
    // the side without changing either actor's pose or world position.
    let first = Vec3::from_array(snapshot.actors[0].world[3]);
    let second = Vec3::from_array(snapshot.actors[1].world[3]);
    let line = (second - first).normalize();
    let side = Vec3::Y.cross(line).normalize();
    let center = (first + second) * 0.5 + Vec3::Y * 0.87;
    let eye = center + side * 5.3 + line * 1.8 + Vec3::Y * 1.15;
    views.push(("actors".to_string(), eye.to_array(), center.to_array()));
    SNAPSHOT.set(Some(snapshot));
    let level = lot.level_id(0).context("missing ground floor")?;
    let options = LotFrameOptions {
        view: BuildingView::WallsDown(level),
        roofs: RoofVisibility::Hidden,
        light: SceneLight::default(),
    };
    let mut scene = Scene::default();
    let source = Source::V2(visit);
    for (name, eye, aim) in views {
        let camera = lot.view_from_world_pose(eye, aim, target.size)?;
        let start = Instant::now();
        let mut frames = 0;
        loop {
            let validation = gpu.0.push_error_scope(wgpu::ErrorFilter::Validation);
            scene.prepare(Some(source), id, &mut lot, gpu, &render.preview, None)?;
            let (status, _) = lot.draw(
                gpu,
                &render.preview,
                &render.renderer,
                &target,
                &camera,
                &options,
            )?;
            finish_gpu_work(gpu.0, validation)?;
            scene.report_completed(id, status.actors_drawn);
            assert_eq!((status.actors_drawn, scene.current.posed), (2, 2));
            frames += 1;
            // This test requires the actual character draws across successive frames.
            // The installation-only run lacks some props from the player archive.
            let settled = status.pending_resources == 0 && status.loading == 0;
            let has_background = status.drawn > 0 && lot.interior_lightmaps_ready();
            let elapsed = start.elapsed();
            if frames >= 2
                && ((settled && (player.is_none() || lot.interior_lightmaps_ready()))
                    || (player.is_none() && has_background && elapsed >= Duration::from_secs(12))
                    || elapsed >= Duration::from_secs(if player.is_some() { 150 } else { 45 }))
            {
                eprintln!("view={name} frames={frames} placements={} drawn={} pending={} loading={} issues={} detail_failures={} levels={level} lightmaps={}",
                    status.placed, status.drawn, status.pending_resources, status.loading, status.issues.len(), status.detail_load_failures,
                    lot.interior_lightmaps_ready());
                eprintln!(
                    "hidden={} over_budget={} cache={} uploads={}",
                    status.hidden,
                    status.over_budget,
                    status.cpu_cache_bytes,
                    status.resource_loads
                );
                if player.is_some() {
                    ensure!(
                        settled && lot.interior_lightmaps_ready(),
                        "P01 frame {name} did not finish loading its resources and lightmaps"
                    );
                }
                break;
            }
        }
        let full = read_rgb(gpu, &target)?;
        if let Some(output) = env::var_os("OPENHOOD_TEST_FRAME_OUTPUT") {
            let path = PathBuf::from(output);
            std::fs::create_dir_all(&path)?;
            full.save(path.join(format!("{name}.png")))?;
        }
        scene.prepare(None, id, &mut lot, gpu, &render.preview, None)?;
        let (hidden, _) = lot.draw(
            gpu,
            &render.preview,
            &render.renderer,
            &target,
            &camera,
            &options,
        )?;
        assert_eq!(hidden.actors_drawn, 0);
        let empty = read_rgb(gpu, &target)?;
        scene.prepare(Some(source), id, &mut lot, gpu, &render.preview, None)?;
        let (again, _) = lot.draw(
            gpu,
            &render.preview,
            &render.renderer,
            &target,
            &camera,
            &options,
        )?;
        assert_eq!(again.actors_drawn, 2);
        // Ignore one-way changes such as a prop becoming resident while
        // the actors were hidden. Count only pixels restored on reappearance.
        let restored = read_rgb(gpu, &target)?;
        let changed = full
            .pixels()
            .zip(empty.pixels())
            .zip(restored.pixels())
            .filter(|((a, b), c)| a != b && a == c)
            .count();
        eprintln!("view={name} restored_pixels={changed}");
        if name == "actors" {
            ensure!(changed > 0, "no actor pixels restored");
        }
    }
    SNAPSHOT.with_borrow_mut(|snapshot| {
        let frame = snapshot.as_mut().unwrap();
        assert_eq!(frame.uploads, 2, "unchanged models must stay resident");
        frame.actors.clear();
    });
    scene.prepare(Some(source), id, &mut lot, gpu, &render.preview, None)?;
    assert!(scene.actors.is_empty());
    assert!(lot.actor_mesh_mut(1).is_none() && lot.actor_mesh_mut(2).is_none());
    SNAPSHOT.set(None);
    Ok(())
}

pub(in crate::saved_scene::sims) fn read_rgb(
    (device, queue): Gpu<'_>,
    target: &RenderTarget,
) -> Result<image::RgbImage> {
    let [width, height] = target.size;
    let pitch = width * 4;
    ensure!(
        pitch % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT == 0,
        "unaligned frame width"
    );
    let texture = target.color.texture();
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        mapped_at_creation: false,
        size: u64::from(pitch) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &output,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(pitch),
                rows_per_image: None,
                offset: 0,
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    let data = output.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    data.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    rx.recv()??;
    let bytes = data.get_mapped_range()?;
    let pixels = bytes
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    image::RgbImage::from_raw(width, height, pixels).context("invalid frame size")
}
