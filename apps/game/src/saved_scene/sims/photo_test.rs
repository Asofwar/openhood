//! An off-camera subject must use the already dispatched GPU pose.
use super::*;
use crate::saved_scene::SavedSceneRenderer;
use oh_render::preview::{prepare_mesh, Influence};
use oh_ui::lot_data::{demo, viewer::open_courtyard};

const GUID: u64 = 0x7654_3210_fedc_ba98;

/// A courtyard with one triangular actor, which stands at `posed`.
fn posed_actor(renderer: &SavedSceneRenderer, posed: Vec3) -> Result<(OpenLot, Scene)> {
    let gpu = (&renderer.device, &renderer.queue);
    let mut lot = open_courtyard(demo::courtyard(), gpu, &renderer.preview)?;
    let level = lot.levels[0].id;
    let model = prepare_mesh(&oh_formats::rcol::Mesh {
        positions: vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    })?;
    let mut scene = Scene {
        tick: 41,
        ..Default::default()
    };
    // The next frame of the scene poses this actor again with its own pipeline.
    let pipeline = &Pipelines::get(&mut scene.pipelines, gpu.0)?.skinning;
    let materials = renderer.preview.bind_images(std::iter::empty());
    let weight = Influence::new([0; 4], [1., 0., 0., 0.], 2)?;
    let (mesh, skin) = pipeline.upload(
        gpu.0,
        &renderer.preview,
        &model,
        (&materials, &[None]),
        &[weight; 3],
        2,
    )?;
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
    scene.actors.insert(
        7,
        Actor {
            guid: GUID,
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
            skin,
            last: None,
            shown: true,
        },
    );
    Ok((lot, scene))
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_photo_frames_a_posed_offscreen_actor_without_advancing_the_live_view() -> Result<()> {
    let mut renderer = SavedSceneRenderer::open()?;
    renderer.frames = 71;
    let posed = Vec3::new(85., 30., 72.);
    let (lot, scene) = posed_actor(&renderer, posed)?;
    let guid = GUID;
    let start = lot.start;
    assert!(!start.view([640, 480])?.sphere_visible(posed.to_array(), 2.));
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

/// The percentage of opacity stands in for the lot.
extern "system" fn faded_actor(
    percent: u64,
    _: Option<abi::NeedSimModelV1>,
    sink: Option<abi::SimSinkV5>,
    ctx: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    let actor = SimActorV5 {
        base: SimActorV4 {
            base: SimActorV3 {
                base: SimActorV2 {
                    guid: GUID,
                    handle: 7,
                    level: 1,
                    world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [3., 0., 5.]],
                    status: abi::READY,
                    samples: [].as_slice().into(),
                    model: std::ptr::null(),
                },
                rotations: [].as_slice().into(),
            },
            translations: [].as_slice().into(),
        },
        opacity: percent as f32 / 100.,
    };
    sink(ctx, &actor);
    1
}

#[test]
#[ignore = "requires a local wgpu adapter, no game data"]
fn a_transparent_actor_keeps_its_place_and_is_neither_drawn_nor_covered() -> Result<()> {
    let renderer = SavedSceneRenderer::open()?;
    let gpu = (&renderer.device, &renderer.queue);
    let (mut lot, mut scene) = posed_actor(&renderer, Vec3::ZERO)?;
    lot.place_in_world([0.; 3]);
    let everyone = std::iter::once(0).collect();
    for (percent, shown) in [(100, true), (50, true), (0, false), (100, true)] {
        let source = Some(Source::V5(faded_actor));
        scene.prepare(source, percent, &mut lot, gpu, &renderer.preview, None)?;
        assert_eq!(lot.photo_character(7).is_some(), shown, "{percent}");
        let covered = scene.mosaic_bounds(&everyone).len();
        assert_eq!(covered, usize::from(shown), "{percent}");
        assert!(scene.particle_anchors.contains_key(&GUID));
    }
    Ok(())
}
