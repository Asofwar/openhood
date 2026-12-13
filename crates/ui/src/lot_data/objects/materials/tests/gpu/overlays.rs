use super::*;
use crate::lot_data::objects::open_assets;
use crate::viewer_data::{load_geometry, TextureOptions};
use glam::Vec3;
use oh_assets::catalog::Catalog;
use oh_render::preview::{CascadeSettings, SceneBatches, SceneLight, SceneRenderer};
use oh_world::native_objects::appearance::{ModelDrawState, SCRATCH_FIXUP};
use std::path::PathBuf;

#[test]
#[ignore = "requires a local GPU adapter"]
fn overlay_alpha_is_per_owner_and_does_not_change_the_base_texture() -> Result<()> {
    let mut pair = Pair::new()?;
    let mut view = View::new()?;
    let mut draw = |id: Option<u64>| -> Result<_> {
        let overlay = id.map(|n| ObjectOverlay {
            guid: FIRST,
            group: None,
            diffuse: Some(texture(pair.keys[0], n)),
            specular: None,
        });
        pair.objects.set_object_overlays(overlay.as_slice());
        let frame = pair.frame(0, &[])?;
        view.draw(&frame, &pair.near)
    };
    let base = draw(None)?;
    assert!(base == draw(Some(6))?);
    let half = draw(Some(7))?;
    let solid = draw(Some(4))?;
    assert!(half == draw(Some(7))?);
    assert!(base == draw(None)?);
    let mut sides = [0; 2];
    let mut blended = 0;
    let (base, _) = base.as_chunks::<4>();
    let (half, _) = half.as_chunks::<4>();
    let (solid, _) = solid.as_chunks::<4>();
    for (index, ((a, b), c)) in base.iter().zip(half).zip(solid).enumerate() {
        if a != c {
            sides[index % 128 / 64] += 1;
            // The source is linearized before interpolation and gamma-corrected after lighting.
            if a[0].abs_diff(c[0]) > 8 {
                let linear = |x: u8| f32::from(x).powf(2.2);
                let expected =
                    (linear(a[0]) + (linear(c[0]) - linear(a[0])) * (128. / 255.)).powf(1. / 2.2);
                assert!((f32::from(b[0]) - expected).abs() < 2.);
                blended += 1;
            }
        } else {
            assert_eq!(a, b);
        }
    }
    assert!(blended > 0);
    assert_ne!(sides[0] == 0, sides[1] == 0);
    Ok(())
}

#[test]
#[ignore = "requires the installed objects, scratch textures and a GPU"]
fn installed_scratch_and_reset_match_each_furniture_lod() -> Result<()> {
    let root = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("game root")?);
    let vfs = Vfs::new(oh_vfs::GameInstall::discover(&root)?.sources().to_vec())?;
    let catalog = Catalog::new(&vfs, 0)?;
    let model = if let Ok(value) = std::env::var("OPENHOOD_OVERLAY_MODEL") {
        value.parse::<Tgi>()?
    } else {
        vfs.iter_type(types::OBJD)
            .map(|r| r.tgi())
            .filter(|key| key.group == 0)
            .find(|&key| {
                catalog
                    .describe(key)
                    .is_ok_and(|(_, obj)| obj.internal_name.to_ascii_lowercase().contains(":sofa"))
            })
            .context("base furniture model")?
    };
    let (_, _, levels) = load_geometry(&vfs, &catalog, model)?;
    ensure!(levels.len() >= 2, "furniture test needs two LODs");
    let mut state = ModelDrawState::default();
    state.visual_overrides.insert(SCRATCH_FIXUP, Vec::new());
    let [color, specular] = state.scratch_overlay().context("scratch resources")?;
    assert!(vfs.get(&color.texture).is_some() && vfs.get(&specular.texture).is_some());
    let scratch = ObjectOverlay {
        guid: FIRST,
        group: None,
        diffuse: Some(color.texture),
        specular: Some(specular.texture),
    };
    let assets = open_assets(
        vfs,
        2,
        128 << 20,
        0,
        TextureOptions {
            bc: false,
            max_dimension: 4096,
        },
    )?;
    let mut lot = demo::courtyard();
    lot.objects.truncate(1);
    let object = &mut lot.objects[0];
    object.model.0 = model;
    object.position = [4., 0., 4.];
    object.yaw = 0.;
    object.scale = 1.;
    let ids = BTreeMap::from([(object.id, FIRST)]);
    let mut objects = LotObjects::new(&lot, 10.)?;
    objects.bind_native_ids(&ids, &Default::default());
    let mut view = View::new()?;
    let renderer = SceneRenderer::new(
        &view.device,
        &view.renderer,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&view.device, [512; 2]);
    let output = std::env::var_os("OPENHOOD_TEST_OVERLAY_OUTPUT").map(PathBuf::from);
    for (index, lod) in levels.iter().enumerate() {
        let center = Vec3::from_array(
            objects.placements[0]
                .transform
                .transform_point(lod.mesh.center),
        );
        let eye = center + Vec3::new(0.5, 0.6, 1.).normalize() * (lod.mesh.radius * 2.7);
        objects.lod_distance =
            eye.distance(objects.placements[0].position) / 2f32.powf(index as f32 - 0.5);
        let camera = CameraView::look_at(eye.to_array(), center.to_array(), 1., [0.001, 50.])?;
        let mut draw = |active: bool| -> Result<_> {
            let overlay = active.then_some(scratch);
            objects.set_object_overlays(overlay.as_slice());
            let deadline = Instant::now() + Duration::from_secs(15);
            let frame = loop {
                let frame = objects.update(&assets, &camera);
                ensure!(
                    frame.missing_textures.is_empty(),
                    "missing image: {:?}",
                    frame.missing_textures
                );
                if frame.groups.len() == 1 && frame.groups[0].lod_index == index {
                    break frame;
                }
                ensure!(
                    Instant::now() < deadline,
                    "model timed out: {:?}",
                    frame.objects
                );
                std::thread::sleep(Duration::from_millis(1));
            };
            let group = &frame.groups[0];
            for (i, slot) in lod.overlay_slots.iter().enumerate() {
                let expected = slot.and_then(|s| if active { scratch.diffuse } else { s.authored });
                assert_eq!(
                    group
                        .overlays
                        .get(i)
                        .copied()
                        .flatten()
                        .map(|image| image.key),
                    expected
                );
            }
            let validation = view.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let gpu = (&view.device, &view.queue);
            let prepared = view.gpu.prepare(gpu, &view.renderer, &frame)?;
            assert_eq!(prepared.stats.omitted_by_budget, 0);
            let uploads = prepared.stats.texture_uploads;
            renderer.draw_with_prepared_terrain_shadow(
                gpu,
                &view.renderer,
                &target,
                (&camera, 0., None, None),
                &SceneBatches {
                    surfaces: &[],
                    objects: Some(prepared.scene_instances()),
                },
                SceneLight {
                    shadows: false,
                    ..Default::default()
                },
            )?;
            Ok((view.read(&target, validation)?, uploads))
        };
        let base = draw(false)?.0;
        let (marked, uploads) = draw(true)?;
        let (again, repeat) = draw(true)?;
        let (reset, reused) = draw(false)?;
        assert!(marked == again && base == reset);
        assert_eq!((repeat, reused), (0, 0));
        let (before, _) = base.as_chunks::<4>();
        let (after, _) = marked.as_chunks::<4>();
        let changed = before
            .iter()
            .zip(after)
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        eprintln!("model {model} lod {index} changed {changed} uploads {uploads} repeat {repeat} reset {reused}");
        assert!(changed > 0);
        if let Some(path) = &output {
            std::fs::create_dir_all(path)?;
            for (name, bytes) in [("clean", base), ("marked", marked), ("reset", reset)] {
                image::save_buffer(
                    path.join(format!("lod{index}-{name}.png")),
                    &bytes,
                    512,
                    512,
                    image::ColorType::Rgba8,
                )?;
            }
        }
    }
    Ok(())
}
