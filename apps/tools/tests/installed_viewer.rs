use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

use oh_assets::catalog::Catalog;
use oh_render::preview::{wgpu, OrbitCamera, PreviewRenderer, RenderTarget};
use oh_tools::viewer_data::{
    catalog_items, load_default_specular_probe, load_preview, CatalogItem, ModelPreview,
    TextureOptions,
};
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and the two Monotone mirror catalog objects"]
fn keeps_catalog_color_off_monotone_mirror_faces() -> anyhow::Result<()> {
    let path = std::env::var_os("OPENHOOD_GAME_DIR")
        .ok_or_else(|| anyhow::anyhow!("set OPENHOOD_GAME_DIR to the local game installation"))?;
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let catalog = Catalog::new(&vfs, 0)?;
    let (probe, bytes) = load_default_specular_probe(&vfs, 8192, 8 * 1024 * 1024)?;
    assert_eq!(bytes, 131_064);
    for face in &probe.faces {
        assert_eq!(face.len(), 7);
        assert_eq!(face[0].size, [64, 64]);
        assert_eq!(face[6].size, [1, 1]);
    }
    for key in [
        "319E4F1D:00000000:0000000000000616",
        "319E4F1D:00000000:00000000000005B5",
    ] {
        let preview = load_preview(
            &vfs,
            &catalog,
            key.parse()?,
            TextureOptions {
                bc: false,
                max_dimension: 8192,
            },
        )?;
        let lod = &preview.lods[0];
        assert_eq!(lod.mirror_parts.len(), 1, "{key}");
        let mirror = lod.mirror_parts[0];
        assert!(!lod.mesh.parts[mirror].is_empty(), "{key}");
        assert!(lod.materials[mirror].is_none(), "{key}");
        assert!(
            lod.mesh
                .parts
                .iter()
                .zip(&lod.materials)
                .any(|(range, image)| !range.is_empty() && image.is_some()),
            "the mirror frame of {key} must keep its authored diffuse draw"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn prepares_textured_previews_for_the_purchase_catalog() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let catalog = Catalog::new(&vfs, 0)?;
    let items = catalog_items(&vfs, &catalog)?;
    for bc in [true, false] {
        let options = TextureOptions {
            bc,
            max_dimension: 8192,
        };
        let mut textured = 0;
        let mut highest_textured = 0;
        let opened = each_preview(&vfs, &catalog, &items, options, |preview| {
            textured += usize::from(!preview.images.is_empty());
            highest_textured += usize::from(preview.lods[0].materials.iter().any(Option::is_some));
            Ok(())
        })?;
        let total = items.len();
        println!("BC enabled: {bc}, catalog: {total}, opened: {opened}, textured: {textured}, highest LOD textured: {highest_textured}");
        assert!(total > 0 && highest_textured * 100 >= total * 95);
    }
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and a local wgpu adapter"]
fn draws_textured_previews_on_the_gpu() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let catalog = Catalog::new(&vfs, 0)?;
    let items = catalog_items(&vfs, &catalog)?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    let bc = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
    let mut modes = vec![wgpu::Features::empty()];
    if !bc.is_empty() {
        modes.push(bc);
    }
    for features in modes {
        let drawn = draw_catalog(&adapter, features, &vfs, &catalog, &items)?;
        println!(
            "BC enabled: {}, catalog: {}, drawn with diffuse: {drawn}",
            !features.is_empty(),
            items.len()
        );
        assert!(!items.is_empty() && drawn * 100 >= items.len() * 95);
    }
    Ok(())
}

#[cfg(feature = "render-tracy")]
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, a local wgpu adapter, and a Tracy collector"]
fn profiles_installed_scene_submission() -> anyhow::Result<()> {
    use std::time::{Duration, Instant};

    use anyhow::{ensure, Context};
    use oh_render::{
        preview::{CascadeSettings, SceneBatches, SceneLight, SceneRenderer, StaticBatch},
        profiling,
    };

    const FRAMES: usize = 20;
    const SIZE: [u32; 2] = [128, 128];

    let path = std::env::var_os("OPENHOOD_GAME_DIR")
        .context("set OPENHOOD_GAME_DIR to the installed game")?;
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let catalog = Catalog::new(&vfs, 0)?;
    let items = catalog_items(&vfs, &catalog)?;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))?;
    let features = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))?;
    let options = TextureOptions {
        bc: features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        max_dimension: device.limits().max_texture_dimension_2d,
    };
    let model = items
        .iter()
        .filter_map(|item| load_preview(&vfs, &catalog, item.key, options).ok())
        .find(|model| {
            model
                .lods
                .first()
                .is_some_and(|lod| lod.materials.iter().any(Option::is_some))
        })
        .context("no textured mesh available in the installed purchase catalog")?;
    let lod = &model.lods[0];

    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, SIZE);
    let materials = preview.upload_images(&device, &queue, &model.images);
    let mesh = preview.upload(&device, &lod.mesh, &materials, &lod.materials)?;
    let view = OrbitCamera::default().view(SIZE, lod.mesh.center, lod.mesh.radius);
    let scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &mesh,
            parts: None,
        }],
        objects: None,
    };

    let adapter_info = adapter.get_info();
    println!(
        "Adapter: {} ({:?}), installed packages: {}, catalog entries: {}, selected mesh: {} triangles",
        adapter_info.name,
        adapter_info.backend,
        install.sources().len(),
        items.len(),
        lod.mesh.triangles.len() / 3,
    );
    profiling::start();
    let connect_deadline = Instant::now() + Duration::from_secs(10);
    while !profiling::is_connected() {
        ensure!(
            Instant::now() < connect_deadline,
            "Tracy collector did not connect within 10 seconds"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    for _ in 0..FRAMES {
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            &view,
            &scene,
            SceneLight::default(),
        )?;
    }
    ensure!(
        profiling::is_connected(),
        "Tracy collector disconnected during scene submission"
    );
    device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(5)),
    })?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(error.into());
    }
    println!("Submitted {FRAMES} offscreen scene frames");

    let disconnect_deadline = Instant::now() + Duration::from_secs(15);
    while profiling::is_connected() {
        ensure!(
            Instant::now() < disconnect_deadline,
            "Tracy collector did not disconnect within 15 seconds after submission"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn draw_catalog(
    adapter: &wgpu::Adapter,
    features: wgpu::Features,
    vfs: &Vfs,
    catalog: &Catalog<'_>,
    items: &[CatalogItem],
) -> anyhow::Result<usize> {
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let renderer = PreviewRenderer::new(&device, &queue);
    let target = RenderTarget::new(&device, [96, 96]);
    let camera = OrbitCamera::default();
    let options = TextureOptions {
        bc: features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        max_dimension: device.limits().max_texture_dimension_2d,
    };
    let (probe, _) = load_default_specular_probe(vfs, options.max_dimension, 8 * 1024 * 1024)?;
    let probe = renderer.upload_cube(&device, &queue, &probe)?;
    let mut drawn = 0;
    each_preview(vfs, catalog, items, options, |model| {
        let lod = &model.lods[0];
        if !lod.materials.iter().any(Option::is_some) {
            return Ok(());
        }
        let materials = renderer.upload_images(&device, &queue, &model.images);
        let mut mesh = renderer.upload(&device, &lod.mesh, &materials, &lod.materials)?;
        if !lod.mirror_parts.is_empty() {
            mesh.set_mirror_parts(&lod.mirror_parts, Some(probe.clone()))?;
        }
        renderer.draw(&device, &queue, &target, &mesh, &camera, false);
        drawn += 1;
        if drawn % 32 == 0 {
            device.poll(wgpu::PollType::wait_indefinitely())?;
        }
        Ok(())
    })?;
    device.poll(wgpu::PollType::wait_indefinitely())?;
    if let Some(error) = pollster::block_on(scope.pop()) {
        return Err(error.into());
    }
    Ok(drawn)
}

/// Loads the previews on several threads and hands each one that opens to `visit` on this
/// thread. The bounded channel keeps few decoded models in memory. Returns their count.
fn each_preview(
    vfs: &Vfs,
    catalog: &Catalog<'_>,
    items: &[CatalogItem],
    options: TextureOptions,
    mut visit: impl FnMut(ModelPreview) -> anyhow::Result<()>,
) -> anyhow::Result<usize> {
    let workers = thread::available_parallelism()?.get().min(12);
    let next = AtomicUsize::new(0);
    let load = |sender: mpsc::SyncSender<ModelPreview>| {
        while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
            let Ok(preview) = load_preview(vfs, catalog, item.key, options) else {
                continue;
            };
            if sender.send(preview).is_err() {
                break;
            }
        }
    };
    thread::scope(|scope| {
        let (sender, receiver) = mpsc::sync_channel(workers);
        for _ in 0..workers {
            let sender = sender.clone();
            scope.spawn(|| load(sender));
        }
        drop(sender);
        let mut opened = 0;
        for preview in receiver {
            opened += 1;
            visit(preview)?;
        }
        Ok(opened)
    })
}
