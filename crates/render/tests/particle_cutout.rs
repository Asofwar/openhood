//! Offscreen readback of a thought balloon: an unblended bubble and a
//! blended picture at the same place. All images are synthetic.

use anyhow::Result;
use oh_render::preview::{
    wgpu, CameraView, CascadeSettings, ParticleBlend, ParticlePass, ParticleSprite, PixelLayout,
    PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneEffects, SceneLight,
    SceneRenderer,
};
use std::collections::BTreeMap;

const SIDE: u32 = 64;

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_picture_covers_the_bubble_at_its_place_and_faint_parts_of_the_bubble_are_absent() -> Result<()>
{
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    if cfg!(windows) {
        descriptor.backends = wgpu::Backends::DX12;
    }
    let gpu = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let image = |color: [u8; 4]| PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: color.to_vec(),
    };
    let images = BTreeMap::from([
        ((0, 0, 1), image([0, 0, 255, 200])),
        ((0, 0, 2), image([255, 0, 0, 255])),
        ((0, 0, 3), image([0, 0, 255, 100])),
    ]);
    let target = RenderTarget::new(&device, [SIDE; 2]);
    let pixels = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIDE * SIDE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut particles = ParticlePass::new(&device);
    let mut shot = |distance: f32, sprites: &[(u64, f32, ParticleBlend)]| -> Result<Vec<u8>> {
        let at = [103.7, 21.3, 57.9];
        let eye = [
            at[0] + 0.6 * distance,
            at[1] + 0.64 * distance,
            at[2] + 0.48 * distance,
        ];
        let camera = CameraView::look_at(eye, at, 1., [0.1, 1000.])?;
        let sprites: Vec<_> = sprites
            .iter()
            .map(|&(key, size, blend)| ParticleSprite {
                key: (0, 0, key),
                batch_id: -1,
                position: at,
                size: [size * distance; 2],
                rotation: 0.,
                velocity_basis: None,
                uv: [0., 0., 1., 1.],
                color: [1.; 4],
                light: None,
                blend,
                ribbon: None,
            })
            .collect();
        particles.prepare(&device, &queue, &camera, &sprites, &images)?;
        renderer.draw_with_effects(
            (&device, &queue),
            &preview,
            &target,
            (&camera, 0., None, None),
            &SceneBatches {
                surfaces: &[],
                objects: None,
            },
            (
                SceneLight {
                    shadows: false,
                    ..Default::default()
                },
                SceneEffects {
                    particles: Some(&particles),
                    ..Default::default()
                },
            ),
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixels,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(SIDE * 4),
                    rows_per_image: None,
                },
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixels, wgpu::MapMode::Read, .., |r| r.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let data = pixels.slice(..).get_mapped_range()?.to_vec();
        pixels.unmap();
        Ok(data)
    };
    let count = |data: &[u8], color: [u8; 3]| {
        let same = |p: &&[u8; 4]| p[..3].iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 2);
        data.as_chunks::<4>().0.iter().filter(same).count()
    };
    let (red, blue) = ([255, 0, 0], [0, 0, 255]);
    let empty = shot(5., &[])?;
    // Below the threshold nothing is left, not even a tint.
    assert!(shot(5., &[(3, 0.4, ParticleBlend::Cutout)])? == empty);
    for distance in [2.3, 7.1, 19.7, 53.9] {
        let picture = (2, 0.2, ParticleBlend::Alpha);
        let alone = count(&shot(distance, &[picture])?, red);
        let balloon = shot(distance, &[(1, 0.4, ParticleBlend::Cutout), picture])?;
        assert!(alone > 0);
        assert_eq!(count(&balloon, red), alone, "at {distance} m");
        // Alpha 200 does not let the ground through.
        assert!(count(&balloon, blue) > 2 * alone, "at {distance} m");
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("{error}");
    }
    Ok(())
}
