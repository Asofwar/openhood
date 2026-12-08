mod support;

use oh_render::{
    preview::{
        wgpu, CameraView, CascadeSettings, PixelLayout, PreparedTexture, PreviewRenderer,
        RenderTarget, SceneBatches, SceneLight, SceneRenderer, StaticBatch, TerrainPaintLayer,
    },
    terrain::TerrainGrid,
};

fn solid_texture(side: u32, rgba: [u8; 4]) -> PreparedTexture {
    PreparedTexture {
        size: [side; 2],
        row_pitch: side * 4,
        layout: PixelLayout::Rgba8,
        data: rgba.repeat((side * side) as usize),
    }
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn live_lot_paint_selects_authored_mips_from_screen_footprint() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);

    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let base = preview.upload_images(&device, &queue, &[solid_texture(1, [0, 255, 0, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &base, &[Some(0)])?;

    let mips: Vec<_> = (0..=8)
        .map(|level| {
            let rgba = match level {
                0 => [255, 0, 0, 255],
                4 | 5 => [0, 0, 255, 255],
                _ => [0, 255, 0, 255],
            };
            solid_texture(256 >> level, rgba)
        })
        .collect();
    let mut coverage = [0; 33 * 33];
    for row in coverage.as_chunks_mut::<33>().0.iter_mut().skip(12).take(9) {
        row[12..21].fill(255);
    }
    preview.set_terrain_paint(
        (&device, &queue),
        &mut mesh,
        &[TerrainPaintLayer {
            mips: &mips,
            coverage: &coverage,
        }],
        [33; 2],
        2 * 1024 * 1024,
    )?;

    let scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &mesh,
            parts: None,
        }],
        objects: None,
    };
    let light = SceneLight {
        toward_light: [0.0, 1.0, 0.0],
        shadows: false,
        timestamps: false,
    };
    let render_center = |height| -> anyhow::Result<[u8; 4]> {
        let camera = CameraView::look_at([4.0, height, 4.0], [4.0, 0.0, 4.0], 1.0, [0.1, 100.0])?;
        renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        Ok(pixels[48 * 97 + 48])
    };

    // Both cameras sample the same painted patch. Its footprint is smaller than
    // a base texel nearby and lies between mips 4 and 5 from far away.
    let near = render_center(1.0)?;
    let far = render_center(80.0)?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("lot paint GPU validation: {error}");
    }
    assert!(
        near[0] > 192 && near[1] < 64 && near[2] < 64,
        "near view should be red from the base mip, got {near:?}"
    );
    assert!(
        far[2] > 192 && far[0] < 64 && far[1] < 64,
        "far view should be blue from mip 4 or 5, got {far:?}"
    );
    Ok(())
}
