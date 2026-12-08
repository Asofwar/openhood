use std::path::PathBuf;

use oh_assets::catalog::Catalog;
use oh_render::preview::{wgpu, OrbitCamera, PreviewRenderer, RenderTarget};
use oh_tools::viewer_data::{catalog_items, load_preview, TextureOptions};
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and the two Monotone mirror catalog objects"]
fn keeps_catalog_color_off_monotone_mirror_faces() -> anyhow::Result<()> {
    let path = std::env::var_os("OPENHOOD_GAME_DIR")
        .ok_or_else(|| anyhow::anyhow!("set OPENHOOD_GAME_DIR to the local game installation"))?;
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let catalog = Catalog::new(&vfs, 0)?;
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
        assert!(
            lod.mesh
                .parts
                .iter()
                .zip(&lod.materials)
                .any(|(range, image)| range.is_empty() && image.is_none()),
            "the reflection-only part of {key} must have no diffuse draw"
        );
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
        let mut opened = 0;
        let mut textured = 0;
        let mut highest_textured = 0;
        for item in &items {
            if let Ok(preview) = load_preview(&vfs, &catalog, item.key, options) {
                opened += 1;
                textured += usize::from(!preview.images.is_empty());
                highest_textured +=
                    usize::from(preview.lods[0].materials.iter().any(Option::is_some));
            }
        }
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

fn draw_catalog(
    adapter: &wgpu::Adapter,
    features: wgpu::Features,
    vfs: &Vfs,
    catalog: &Catalog<'_>,
    items: &[oh_tools::viewer_data::CatalogItem],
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
    let mut drawn = 0;
    for item in items {
        let Ok(model) = load_preview(vfs, catalog, item.key, options) else {
            continue;
        };
        let lod = &model.lods[0];
        if !lod.materials.iter().any(Option::is_some) {
            continue;
        }
        let materials = renderer.upload_images(&device, &queue, &model.images);
        let mesh = renderer.upload(&device, &lod.mesh, &materials, &lod.materials)?;
        renderer.draw(&device, &queue, &target, &mesh, &camera, false);
        drawn += 1;
        if drawn % 32 == 0 {
            device.poll(wgpu::PollType::wait_indefinitely())?;
        }
    }
    device.poll(wgpu::PollType::wait_indefinitely())?;
    if let Some(error) = pollster::block_on(scope.pop()) {
        return Err(error.into());
    }
    Ok(drawn)
}
