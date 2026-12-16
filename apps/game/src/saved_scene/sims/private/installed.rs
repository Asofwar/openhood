//! Exercise the native model ABI and GPU using only installation packages.
use std::{
    env,
    path::PathBuf,
    time::{Duration, Instant},
};

use oh_assets::{character_assembly, game_character, AssetServer};
use oh_vfs::GameInstall;

use super::*;
use crate::saved_scene::{finish_gpu_work, SavedSceneRenderer, ASSET_BUDGET};

#[test]
#[ignore = "requires installed SIMO, menu camera and CLIP parameters and an offscreen GPU"]
fn menu_actor_moves_without_reloading_the_model() -> Result<()> {
    let root = PathBuf::from(env::var("OPENHOOD_GAME_DIR")?);
    let simo = Tgi {
        type_id: oh_formats::types::SIMO,
        group: 1,
        instance: u64::from_str_radix(&env::var("OPENHOOD_TEST_MENU_SIMO")?, 16)?,
    };
    let clip_instance = u64::from_str_radix(&env::var("OPENHOOD_TEST_MENU_CLIP")?, 16)?;
    let [horizontal_fov, scale, half_edge, lift, near, far, radius, fade_y]: [f32; 8] =
        serde_json::from_str(&env::var("OPENHOOD_TEST_MENU_PARAMS")?)?;
    let cache = tempfile::tempdir()?;
    let install = GameInstall::discover(&root)?;
    eprintln!("menu installation packages: {}", install.sources().len());
    let vfs = Vfs::with_cache(install.sources().to_vec(), &cache.path().join("index"))?;
    let mut server = AssetServer::new(vfs, 2, ASSET_BUDGET)?;
    character_assembly::register(&mut server)?;
    let vfs = server.vfs();
    let character = game_character::load(vfs, simo)?;
    let request = character_assembly::request_installed(&server, &character.spec)?;
    let start = Instant::now();
    let assembled = loop {
        if let Some(scene) = request.scene() {
            break scene;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(30),
            "assembly timeout"
        );
        std::thread::sleep(Duration::from_millis(1));
    };

    let render = SavedSceneRenderer::open()?;
    let gpu = (&render.device, &render.queue);
    let validation = render
        .device
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let mut scene = Scene::default();
    let mut uploads = 0;
    let head = UiSimHeadV1 {
        window: 37,
        size: [256.; 2],
        extent: [256; 2],
        age_gender_species: character.outfit.appearance.age_gender_species(),
        camera: UiSimCameraV1 {
            horizontal_fov,
            scale,
            half_edge,
            lift,
            depths: [near, far],
        },
        pie: Default::default(),
    };
    let (still, moved, masked) = abi::with_model(
        &character,
        &read(vfs, simo)?,
        &assembled,
        character.rig_key(),
        vfs,
        |model| -> Result<_> {
            let mut draw = |seconds, radius| -> Result<_> {
                let samples = [SimSampleV1 {
                    clip_instance,
                    priority: 10_000,
                    weight: 1.,
                    seconds,
                    ..Default::default()
                }];
                let mut actor = SimActorV2 {
                    guid: (1 << 60) + 9,
                    level: 0,
                    handle: 5,
                    status: abi::READY,
                    world: [
                        Vec3::X.to_array(),
                        Vec3::Y.to_array(),
                        Vec3::Z.to_array(),
                        [0.; 3],
                    ],
                    samples: samples.as_slice().into(),
                    model: std::ptr::null(),
                };
                let mut params = head;
                params.pie.radius = radius;
                params.pie.fade_y = fade_y;
                let images = scene.prepare_heads_with(
                    |need, sink, ctx| {
                        if need(ctx, actor.guid, actor.handle) != 0 {
                            uploads += 1;
                            actor.model = model;
                        }
                        sink(
                            ctx,
                            &actor,
                            &UiSimSceneV2 {
                                head: params,
                                view: UiSimViewV2 {
                                    mode: abi::UI_FRAME_MENU,
                                    ..Default::default()
                                },
                            },
                        );
                        1
                    },
                    |_| 0,
                    vfs,
                    gpu,
                    &render.preview,
                )?;
                let target = &scene.private.windows[&head.window].target;
                assert_eq!(images[&head.window], target.color);
                portrait::readback(gpu, target)
            };
            let still = draw(0., radius)?;
            assert_eq!(still, draw(0., radius)?);
            Ok((still, draw(1.2, radius)?, draw(1.2, radius * 0.5)?))
        },
    )??;
    assert_eq!(uploads, 1);
    let visible = |data: &[u8]| data.chunks_exact(4).filter(|p| p[3] != 0).count();
    let changes = still
        .chunks_exact(4)
        .zip(moved.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    eprintln!(
        "menu pixels: {}, moved {}, changed {}, half radius {}, uploads {uploads}",
        visible(&still),
        visible(&moved),
        changes,
        visible(&masked)
    );
    assert!(changes > 0 && visible(&still) > 0 && visible(&still) < 256 * 256);
    assert!(visible(&moved) > visible(&masked));
    let images = scene.prepare_heads_with(|_, _, _| 0, |_| 0, vfs, gpu, &render.preview)?;
    assert!(
        images.is_empty() && scene.private.actors.is_empty() && scene.private.windows.is_empty()
    );
    finish_gpu_work(&render.device, validation)?;
    if let Some(path) = env::var_os("OPENHOOD_TEST_MENU_OUTPUT").map(PathBuf::from) {
        for (name, pixels) in [("still", still), ("moved", moved), ("half-radius", masked)] {
            image::save_buffer(
                path.join(format!("{name}.png")),
                &pixels,
                256,
                256,
                image::ColorType::Rgba8,
            )?;
        }
    }
    Ok(())
}
