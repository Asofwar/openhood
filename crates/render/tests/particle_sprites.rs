//! Swarm sprites read their images like the other colors of the frame.
use anyhow::Result;
use oh_render::preview::{
    wgpu, CameraView, CascadeSettings, GammaCurve, ParticleBlend, ParticlePass, ParticleSprite,
    PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneLight,
    SceneRenderer,
};
use std::collections::BTreeMap;

#[test]
#[ignore = "requires a local wgpu adapter"]
fn sprite_images_repeat_and_decode_srgb_before_the_presentation_curve() -> Result<()> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let target = RenderTarget::new(&device, [1; 2]);
    let pixel = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    // The sprite covers the frame with the middle of the first texel, one
    // repeat of the image away. A clamped image would show the black texel.
    let key = (0, 0, 1);
    let sprite = ParticleSprite {
        reflected: true,
        key,
        batch_id: -1,
        position: [0.; 3],
        size: [8.; 2],
        rotation: 0.,
        velocity_basis: None,
        uv: [1.25, 0.5, 1.25, 0.5],
        color: [1.; 4],
        light: None,
        blend: ParticleBlend::Alpha,
        ribbon: None,
    };
    let image = PreparedTexture {
        size: [2, 1],
        row_pitch: 8,
        layout: PixelLayout::Rgba8,
        data: vec![128, 128, 128, 255, 0, 0, 0, 255],
    };
    let images = BTreeMap::from([(key, image)]);
    let mut particles = ParticlePass::new(&device);
    let mut draw = |camera: &CameraView| -> Result<[u8; 4]> {
        particles.prepare(
            &device,
            &queue,
            camera,
            std::slice::from_ref(&sprite),
            &images,
        )?;
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        renderer.draw_with_particles(
            (&device, &queue),
            &preview,
            &target,
            (camera, 0., None, None),
            &SceneBatches {
                surfaces: &[],
                objects: None,
            },
            (light, Some(&particles)),
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            wgpu::Extent3d::default(),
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
    let stored = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
    let presented = stored.clone().with_gamma_curve(GammaCurve::new([0.4; 3])?);
    // sRGB 128 is 0.216 in linear light, and the curve shows that as 125.
    // The stored value put through the curve would come out as 198.
    let shown = draw(&presented)?;
    assert!(shown[..3].iter().all(|v| v.abs_diff(125) <= 1), "{shown:?}");
    // A frame without the curve holds display values and gets the stored one.
    assert_eq!(draw(&stored)?[..3], [128; 3]);
    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "{error:?}");
    Ok(())
}
