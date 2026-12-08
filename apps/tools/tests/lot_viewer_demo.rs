mod support;

use oh_render::preview::{
    wgpu, CameraView, CascadeSettings, InstanceSubmission, PreviewRenderer, RenderTarget,
    SceneLight, SceneRenderer,
};
use oh_tools::{
    lot_data::{
        demo,
        objects::{LotObjects, ObjectStatus},
        structures::{BuildingView, RoofVisibility},
        viewer::{open_lot, LotFrameOptions},
    },
    viewer_data::TextureOptions,
};
use oh_vfs::Vfs;
use oh_world::lot::LotScene;

#[test]
fn courtyard_loads_original_models_without_game_packages() -> anyhow::Result<()> {
    let mut scene = LotScene::default();
    scene.replace(demo::courtyard())?;
    let lot = scene.snapshot().unwrap();
    assert_eq!(lot.levels.len(), 2);
    assert!(lot.walls.iter().any(|wall| !wall.openings.is_empty()));
    assert!(!lot.roofs.is_empty());
    let directory = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(vec![], &directory.path().join("empty.idx"))?;
    let assets = demo::open_assets(
        vfs,
        1,
        64 * 1024,
        0,
        TextureOptions {
            bc: false,
            max_dimension: 64,
        },
    )?;
    let mut objects = LotObjects::new(&lot, 40.)?;
    let camera = CameraView::look_at([12., 30., 35.], [12., 0., 10.], 1., [0.1, 100.])?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let frame = objects.update(&assets, &camera);
        if !frame
            .objects
            .values()
            .any(|status| *status == ObjectStatus::Loading)
        {
            assert!(frame.groups.len() >= 3);
            assert!(frame.groups.iter().any(|group| group.instances.len() >= 4));
            assert_eq!(
                frame
                    .objects
                    .values()
                    .filter(|status| matches!(status, ObjectStatus::Missing(_)))
                    .count(),
                1
            );
            assert!(frame.missing_textures.is_empty());
            return Ok(());
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn renders_the_same_demo_through_the_combined_lot_viewer_path() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let check = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 128,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [256, 192]);
    let mut lot = open_lot(
        demo::PRESET,
        &[],
        0,
        8 * 1024 * 1024,
        (&device, &queue),
        &preview,
    )?;
    let camera = lot.start.view(target.size)?;
    let mut options = LotFrameOptions {
        view: BuildingView::Exterior,
        roofs: RoofVisibility::ExteriorOnly,
        light: SceneLight::default(),
        submission: Default::default(),
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let (status, _) = lot.draw(
            (&device, &queue),
            &preview,
            &renderer,
            &target,
            &camera,
            &options,
        )?;
        if status.pending_resources == 0 && status.loading == 0 {
            assert_eq!(
                (status.drawn, status.placed, status.expected_omissions),
                (15, 16, 1)
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let exterior = support::read_texture(&device, &queue, target.color.texture())?;
    options.view = BuildingView::Cutaway(1);
    let (status, _) = lot.draw(
        (&device, &queue),
        &preview,
        &renderer,
        &target,
        &camera,
        &options,
    )?;
    assert_eq!(status.drawn, 13);
    let cutaway = support::read_texture(&device, &queue, target.color.texture())?;
    assert!(
        exterior
            .iter()
            .zip(&cutaway)
            .filter(|(a, b)| *a != *b)
            .count()
            > 500
    );
    options.submission = InstanceSubmission::Individual;
    let (individual, _) = lot.draw(
        (&device, &queue),
        &preview,
        &renderer,
        &target,
        &camera,
        &options,
    )?;
    assert_eq!(individual.drawn, status.drawn);
    assert!(individual.object_draw_calls > status.object_draw_calls);
    assert_eq!(
        cutaway,
        support::read_texture(&device, &queue, target.color.texture())?
    );
    assert!(pollster::block_on(check.pop()).is_none());
    Ok(())
}
