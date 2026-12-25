//! Pixel-level check of a synthetic lot using the real scene pipeline.
use anyhow::Result;
use oh_render::preview::{
    wgpu, BurntMaterial, BurntVertex, CameraView, CascadeSettings, PreviewRenderer, RenderTarget,
    SceneBatches, SceneEffects, SceneLight, SceneRenderer,
};

fn dds(format: [u32; 7], payload: &[u8]) -> Vec<u8> {
    let mut data = vec![0; 128];
    data[..4].copy_from_slice(b"DDS ");
    for (i, value) in [(4, 124), (12, 1), (16, 1), (76, 32)]
        .into_iter()
        .chain((80..108).step_by(4).zip(format))
    {
        data[i..i + 4].copy_from_slice(&value.to_le_bytes());
    }
    data.extend(payload);
    data
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn mask_threshold_and_noise_blend_lit_pixels_without_writing_bloom() -> Result<()> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let camera = CameraView::look_at([0.5, 2., 1.], [0.5, 0., 0.5], 1., [0.1, 10.])?;
    let target = RenderTarget::new(&device, [1, 1]);
    let stain = dds(
        [0x41, 0, 32, 0xff, 0xff00, 0xff0000, 0xff000000],
        &[255, 255, 255, 0],
    );
    let noise = dds([0x20000, 0, 8, 255, 0, 0, 0], &[128]);
    let material = BurntMaterial::from_dds((&device, &queue), &stain, &noise)?;
    let map = preview.upload_lightmap(&device, &queue, [1, 1], &[[255, 0, 0, 255]])?;
    let surface_of = |material: &BurntMaterial, room: [f32; 4]| {
        let vertices = [[0., 0.], [0., 1.], [1., 1.], [0., 0.], [1., 1.], [1., 0.]].map(|[x, z]| {
            BurntVertex {
                position: [x, 0., z],
                light_uv: [0.5; 2],
                room,
            }
        });
        renderer.burnt_floor(
            &device,
            material,
            &vertices,
            (room[3] == 1.).then_some(&map),
        )
    };
    let surface = |room| surface_of(&material, room);
    let indoor = surface([0., 1., 0., 1.])?;
    let outdoor = surface([0.; 4])?;
    let pixel = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let draw_from =
        |camera: &CameraView, floor: &oh_render::preview::BurntFloor, value| -> Result<[u8; 4]> {
            let mut mask = [0; 4096];
            mask[0] = value;
            floor.write_mask(&queue, &mask);
            renderer.draw_with_effects(
                (&device, &queue),
                &preview,
                &target,
                (camera, 0., None, None),
                &SceneBatches {
                    surfaces: &[],
                    objects: None,
                },
                (
                    SceneLight {
                        shadows: false,
                        toward_light: [0., 1., 0.],
                        ..Default::default()
                    },
                    SceneEffects {
                        burnt: &[floor],
                        ..Default::default()
                    },
                ),
            )?;
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                target.color.texture().as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &pixel,
                    layout: Default::default(),
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |result| result.unwrap());
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely())?;
            let rgba = *pixel
                .slice(..)
                .get_mapped_range()?
                .first_chunk::<4>()
                .unwrap();
            pixel.unmap();
            Ok(rgba)
        };
    let draw = |floor: &oh_render::preview::BurntFloor, value| draw_from(&camera, floor, value);
    let base = draw(&indoor, 0)?;
    assert_eq!(draw(&indoor, 38)?, base);
    for value in [77, 255] {
        let mixed = draw(&indoor, value)?;
        let weight = ((f32::from(value) / 255. - 0.15) * 3.3).clamp(0., 1.) * 128. / 255.;
        for (i, lit) in [255., 255., 0.].into_iter().enumerate() {
            let expected = f32::from(base[i]) * (1. - weight) + lit * weight;
            assert!((f32::from(mixed[i]) - expected).abs() <= 1.5, "{mixed:?}");
        }
        assert_eq!(mixed[3], base[3]);
    }
    let exterior = draw(&outdoor, 255)?;
    assert!(exterior[2] > base[2]);
    // Snow is part of the ground and fades into the horizon with it. Leaves and burn
    // marks do not.
    let foggy = CameraView::look_at([0.5, 2., 1.], [0.5, 0., 0.5], 1., [0.1, 10.])?
        .with_weather_fog([0., 0.1, 1.], [0., 0., 1.], 0.)?;
    let leaf = dds([0x41, 0, 32, 0xff, 0xff00, 0xff0000, 0xff000000], &[255; 4]);
    let leaves = BurntMaterial::from_leaves((&device, &queue), [&leaf; 3], &noise)?;
    for (material, code, fades) in [
        (&material, -2., true),
        (&leaves, -1., false),
        (&material, 0., false),
    ] {
        let ground = surface_of(material, [0., 0., 0., code])?;
        let clear = draw(&ground, 255)?;
        assert!(clear[0] > 100, "{code}: {clear:?}");
        let expected = if fades { [0, 0, 255, clear[3]] } else { clear };
        assert_eq!(draw_from(&foggy, &ground, 255)?, expected, "{code}");
    }
    assert_eq!(pollster::block_on(scope.pop()).map(|e| e.to_string()), None);
    Ok(())
}
