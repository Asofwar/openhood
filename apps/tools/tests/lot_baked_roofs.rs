mod support;

use std::path::Path;

use anyhow::{Context, Result};
use oh_render::preview::{
    wgpu, CameraView, CascadeSettings, PreviewRenderer, RenderTarget, SceneLight, SceneRenderer,
};
use oh_tools::lot_data::{
    structures::{BuildingView, RoofVisibility},
    viewer::{open_lot_with_install, LotFrameOptions},
};

#[test]
#[ignore = "requires the Aurora Skies P01 save, installed game and a GPU adapter"]
fn aurora_saved_and_detailed_roofs_match_gpu_pixels() -> Result<()> {
    let save = std::env::var("OPENHOOD_TEST_SAVE_WORLD").context("missing P01 NHD")?;
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game directory")?;
    let user = std::env::var_os("OPENHOOD_USER_DIR").context("missing user directory")?;
    let base_world = Path::new(&user).join("InstalledWorlds/Aurora Skies.world");
    let preset = format!("world:{save}#D063545B:00000000:AE66005049690AF0");
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let gpu = (&device, &queue);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    const SIDE: usize = 129;
    let target = RenderTarget::new(&device, [SIDE as u32; 2]);
    let mut lot = open_lot_with_install(
        &preset,
        &[base_world],
        (Some(Path::new(&game)), Some(Path::new(&user))),
        0,
        512 * 1024 * 1024,
        gpu,
        &preview,
    )?;
    let camera = CameraView::look_at([34.5, 28., 56.], [34.5, 7., 53.], 1., [0.1, 100.])?;
    let mut draw = |view, roofs| -> Result<_> {
        let options = LotFrameOptions {
            view,
            roofs,
            light: SceneLight {
                toward_light: [0.32, 0.81, 0.27],
                shadows: false,
                timestamps: false,
            },
        };
        lot.draw(gpu, &preview, &renderer, &target, &camera, &options)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        let center = SIDE / 2;
        let rows = center - 4..=center + 4;
        Ok(rows
            .flat_map(|y| {
                pixels[y * SIDE + center - 4..=y * SIDE + center + 4]
                    .iter()
                    .copied()
            })
            .collect::<Vec<_>>())
    };
    let reference = draw(BuildingView::SavedExterior, RoofVisibility::Always)?;
    let detailed = draw(BuildingView::Exterior, RoofVisibility::Always)?;
    let hidden = draw(BuildingView::Exterior, RoofVisibility::Hidden)?;
    println!(
        "{}: center reference {:?}, detailed {:?}, hidden {:?}",
        adapter.get_info().name,
        reference[40],
        detailed[40],
        hidden[40]
    );
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(error.into());
    }
    assert_ne!(detailed, hidden, "the probe must intersect a visible roof");
    let max_error = reference
        .iter()
        .zip(&detailed)
        .flat_map(|(a, b)| a[..3].iter().zip(&b[..3]).map(|(&a, &b)| a.abs_diff(b)))
        .max()
        .unwrap();
    assert!(
        max_error <= 2,
        "roof shading differs by {max_error} RGB levels"
    );
    Ok(())
}
