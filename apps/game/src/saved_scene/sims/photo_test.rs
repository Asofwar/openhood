//! An off-camera subject must use the already dispatched GPU pose.
use super::*;
use crate::saved_scene::SavedSceneRenderer;
use oh_formats::audio_tuning::name_hash;
use oh_render::preview::{prepare_mesh, Influence};
use oh_ui::lot_data::{demo, structures::BuildingView, viewer::open_courtyard};

/// A triangle on two joints, no game data.
fn triangle(
    renderer: &SavedSceneRenderer,
    pipeline: &SkinningPipeline,
) -> Result<(GpuMesh, Skinning)> {
    let model = prepare_mesh(&oh_formats::rcol::Mesh {
        positions: vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    })?;
    let materials = renderer.preview.bind_images(std::iter::empty());
    let weight = Influence::new([0; 4], [1., 0., 0., 0.], 2)?;
    pipeline.upload(
        &renderer.device,
        &renderer.preview,
        &model,
        (&materials, &[None]),
        &[weight; 3],
        2,
    )
}

fn actor(guid: u64, skin: Skinning) -> Result<Actor> {
    Ok(Actor {
        guid,
        coverage: Default::default(),
        outfit: Tgi {
            type_id: 0,
            group: 0,
            instance: 1,
        },
        center: Vec3::ZERO,
        rig: pose::Rig {
            skeleton: oh_anim::Skeleton::from_json(
                br#"{"version":1,"joints":[{"id":23,"name":"b__Spine1__"}]}"#,
            )?,
            adjustments: Vec::new(),
        },
        shaders: vec![name_hash("SimSkin")],
        ghost: [0; 2],
        skin,
        last: None,
        shown: true,
    })
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_photo_frames_a_posed_offscreen_actor_without_advancing_the_live_view() -> Result<()> {
    let mut renderer = SavedSceneRenderer::open()?;
    renderer.frames = 71;
    let gpu = (&renderer.device, &renderer.queue);
    let mut lot = open_courtyard(demo::courtyard(), gpu, &renderer.preview)?;
    let start = lot.start;
    let level = lot.levels[0].id;
    let pipeline = SkinningPipeline::new(gpu.0)?;
    let (mesh, skin) = triangle(&renderer, &pipeline)?;
    let posed = Vec3::new(85., 30., 72.);
    assert!(!start.view([640, 480])?.sphere_visible(posed.to_array(), 2.));
    let palette = [Mat4::from_translation(posed), Mat4::IDENTITY];
    pipeline.dispatch(gpu.0, gpu.1, &skin, &palette)?;
    lot.set_actor_mesh(7, mesh);
    lot.publish_character(CharacterFrame {
        id: 7,
        level,
        position: [0.; 3],
        tick: 41,
        palette: palette.iter().map(Mat4::to_cols_array).collect(),
    })?;
    let guid = 0x7654_3210_fedc_ba98;
    let mut scene = Scene {
        tick: 41,
        ..Default::default()
    };
    scene.actors.insert(7, actor(guid, skin)?);
    renderer.lots.insert(5, (Default::default(), lot, scene));
    let directions = [(0., 1.); 12];
    assert!(renderer.capture_photo(5, 1, &[guid], None).is_err());
    assert!(renderer.capture_photo(5, 0, &[], None).is_err());
    assert!(renderer.capture_photo(5, 0, &[guid], None).is_err());
    assert!(renderer
        .capture_with_table(5, &[guid + 1], &directions, |_| unreachable!())
        .is_err());
    let image = renderer.capture_with_table(5, &[guid], &directions, |batch| {
        assert_eq!(batch.focus, posed.to_array());
        for eye in batch.eyes {
            assert!((Vec3::from_array(eye).distance(posed) - 10.).abs() < 0.0001);
        }
        Ok(())
    })?;
    assert_eq!(image.len(), 512 * 512 * 4);
    let center = (256 * 512 + 256) * 4;
    assert_ne!(&image[center..center + 3], &image[..3]);
    let (_, lot, scene) = &renderer.lots[&5];
    assert_eq!(renderer.frames, 71);
    assert_eq!(scene.tick, 41);
    assert_eq!(lot.photo_character(7).unwrap().tick, 41);
    assert_eq!(start.eye, lot.start.eye);
    assert_eq!(
        start.view([640, 480])?.target(),
        lot.start.view([640, 480])?.target()
    );
    // A Sim the last frame did not draw differs from one without a model.
    let absent = |renderer: &SavedSceneRenderer, lot, guid| {
        assert!(!renderer.has_photo_subject(lot, &[guid]));
        renderer.absent_photo_subjects(lot, &[guid])
    };
    assert!(renderer.has_photo_subject(5, &[guid + 1, guid]));
    let (_, lot, _) = renderer.lots.get_mut(&5).context("photo lot")?;
    lot.set_actor_visible(7, false);
    assert!(absent(&renderer, 5, guid).contains("loaded but not drawn"));
    assert!(absent(&renderer, 5, guid + 1).contains("nothing of it"));
    assert!(absent(&renderer, 6, guid).contains("not resident"));
    Ok(())
}

thread_local! {
    /// Level, place and opacity.
    static SIM: std::cell::Cell<(i32, [f32; 3], f32)> =
        const { std::cell::Cell::new((0, [0.; 3], 1.)) };
}

extern "system" fn sim_source(
    _: u64,
    need: Option<abi::NeedSimModelV1>,
    sink: Option<abi::SimSinkV5>,
    ctx: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    let (level, place, opacity) = SIM.get();
    let actor = abi::SimActorV5 {
        base: SimActorV4 {
            base: SimActorV3 {
                base: SimActorV2 {
                    guid: 12,
                    handle: 7,
                    level,
                    world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], place],
                    status: abi::READY,
                    samples: [].as_slice().into(),
                    model: std::ptr::null(),
                },
                rotations: [].as_slice().into(),
            },
            translations: [].as_slice().into(),
        },
        opacity,
    };
    if need(ctx, 12, 7) != 0 {
        return -1;
    }
    sink(ctx, &actor);
    1
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_BOOT_SAVE and a GPU"]
fn the_window_stays_on_a_followed_sim_that_turns_transparent_in_a_house() -> Result<()> {
    use crate::saved_scene::{window::Viewport, SavedLotSelection, INSTALLED_SCENE_TEST};
    let _test = INSTALLED_SCENE_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
    let start = SavedLotSelection::open(std::path::Path::new(&save))?;
    let mut renderer = SavedSceneRenderer::open()?;
    renderer.open_now(std::path::Path::new(&game), &start, None)?;
    let mut scene = Scene::default();
    let pipelines = Pipelines::get(&mut scene.pipelines, &renderer.device)?;
    let (mesh, skin) = triangle(&renderer, &pipelines.skinning)?;
    let gpu = (&renderer.device, &renderer.queue);
    let lot_id = start.key.instance;
    let (_, lot, _) = renderer.lots.get_mut(&lot_id).context("open lot")?;
    let level = lot.level_id(0).context("ground floor")?;
    let (_, place) = lot
        .camera_world_pose(&lot.start.view([320, 180])?)
        .context("a place on the lot")?;
    lot.set_actor_mesh(7, mesh);
    scene.actors.insert(7, actor(12, skin)?);
    let mut viewport = Viewport::default();
    viewport.image = Some((
        oh_render::preview::RenderTarget::new(gpu.0, [320, 180]),
        eframe::egui::TextureId::default(),
    ));
    viewport.follow_away(12, place);
    let mut seen = Vec::new();
    for opacity in [1., 0., 1.] {
        SIM.set((0, place, opacity));
        let source = Some(Source::V5(sim_source));
        let focus = scene.prepare(source, lot_id, lot, gpu, &renderer.preview, Some(12))?;
        assert_eq!(scene.actors[&7].shown, opacity > 0.);
        let (_, camera, view, _) = viewport.prepare(lot, None, focus, None, true)?;
        assert_eq!(viewport.on_sim(), Some(place));
        seen.push((camera.eye(), camera.target(), view));
    }
    // The house around the Sim stays open, too.
    assert_eq!(seen[0].2, BuildingView::WallsDown(level));
    assert_eq!(seen[1], seen[0]);
    assert_eq!(seen[2], seen[0]);
    // Without a model the place of the object leads the camera.
    let (_, camera, _, _) = viewport.prepare(lot, None, None, None, true)?;
    let feet = Vec3::from_array(lot.particle_position(place, false).context("place")?);
    let above = Vec3::from_array(camera.target()) - feet;
    assert!((above - Vec3::Y * crate::saved_scene::window::BODY_MIDDLE).length() < 1e-3);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_transparent_actor_keeps_its_place_and_is_neither_drawn_nor_covered() -> Result<()> {
    let renderer = SavedSceneRenderer::open()?;
    let gpu = (&renderer.device, &renderer.queue);
    let mut lot = open_courtyard(demo::courtyard(), gpu, &renderer.preview)?;
    lot.place_in_world([0.; 3]);
    let mut scene = Scene::default();
    let pipelines = Pipelines::get(&mut scene.pipelines, gpu.0)?;
    let (mesh, skin) = triangle(&renderer, &pipelines.skinning)?;
    lot.set_actor_mesh(7, mesh);
    scene.actors.insert(7, actor(12, skin)?);
    let everyone = std::iter::once(0).collect();
    for (opacity, shown) in [(1., true), (0.5, true), (0., false), (1., true)] {
        SIM.set((1, [3., 0., 5.], opacity));
        let source = Some(Source::V5(sim_source));
        scene.prepare(source, 1, &mut lot, gpu, &renderer.preview, None)?;
        assert_eq!(lot.photo_character(7).is_some(), shown, "{opacity}");
        let covered = scene.mosaic_bounds(&everyone).len();
        assert_eq!(covered, usize::from(shown), "{opacity}");
        assert!(scene.particle_anchors.contains_key(&12));
    }
    Ok(())
}
