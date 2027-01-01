//! Offscreen readback of a Swarm sprite that bends the scene behind it. The
//! wall behind is red on the left and blue on the right. All images are synthetic.

use anyhow::Result;
use oh_formats::rcol::Mesh;
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, ParticleBlend, ParticleFluid,
    ParticlePass, ParticleSprite, PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget,
    SceneBatches, SceneEffects, SceneLight, SceneRenderer, StaticBatch,
};
use std::collections::BTreeMap;

const SIDE: u32 = 64;

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_fluid_sprite_shows_the_scene_beside_it_and_hides_below_its_cutoff() -> Result<()> {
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
    let image = |size, data: Vec<u8>| PreparedTexture {
        size,
        row_pitch: size[0] * 4,
        layout: PixelLayout::Rgba8,
        data,
    };
    let halves = [[[255, 0, 0, 255]; 4], [[0, 0, 255, 255]; 4]];
    let wall_image = image([8, 1], halves.concat().concat());
    let mesh = Mesh {
        positions: vec![[-4., -4., 0.], [4., -4., 0.], [4., 4., 0.], [-4., 4., 0.]],
        normals: vec![[0., 0., 1.]; 4],
        uvs: vec![[0., 0.5], [1., 0.5], [1., 0.5], [0., 0.5]],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    let materials = preview.upload_images(&device, &queue, &[wall_image]);
    let wall = preview.upload(&device, &prepare_mesh(&mesh)?, &materials, &[Some(0)])?;
    let images = BTreeMap::from([
        ((0, 0, 1), image([1; 2], vec![255; 4])),
        ((0, 0, 2), image([1; 2], vec![255, 128, 128, 255])),
    ]);
    let target = RenderTarget::new(&device, [SIDE; 2]);
    let pixels = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIDE * SIDE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut particles = ParticlePass::new(&device);
    let fluid = ParticleFluid {
        normal: (0, 0, 2),
        alpha_cutoff: 0.5,
        opacity: 1.,
        distortion: 0.,
        highlight: 0.,
        edge_darkening: 0.,
        multiply: 1.,
        add: 0.,
        light: ([0.; 3], [0.; 3]),
    };
    // The sprite lies over the left half of the picture. Reads one row of pixels.
    let mut shot = |fluid: Option<ParticleFluid>, alpha: f32, linear: bool| -> Result<Vec<u8>> {
        let view = CameraView::look_at([0., 0., 4.], [0.; 3], 1., [0.1, 10.])?;
        let camera = if linear {
            view.with_gamma_curve(GammaCurve::new([1.; 3])?)
        } else {
            view
        };
        let sprites: Vec<_> = fluid
            .into_iter()
            .map(|fluid| ParticleSprite {
                reflected: true,
                key: (0, 0, 1),
                batch_id: -1,
                position: [-0.6, 0., 1.],
                size: [0.8; 2],
                rotation: 0.,
                velocity_basis: None,
                uv: [0., 0., 1., 1.],
                color: [1., 1., 1., alpha],
                light: None,
                blend: ParticleBlend::Fluid(fluid),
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
                surfaces: &[StaticBatch {
                    mesh: &wall,
                    parts: None,
                }],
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
        let row = (SIDE * SIDE / 2 * 4) as usize;
        let data = pixels.slice(..).get_mapped_range()?[row..row + SIDE as usize * 4].to_vec();
        pixels.unmap();
        Ok(data)
    };
    for linear in [false, true] {
        let bare = shot(None, 1., linear)?;
        let near = |a: &[u8], b: &[u8]| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 2);
        let at = |row: &[u8], x: usize| [row[x * 4], row[x * 4 + 1], row[x * 4 + 2]];
        // The sprite covers this pixel. The other one lies beside it.
        let (inside, beside) = (18, 60);
        assert!(at(&bare, inside)[0] > 40 && at(&bare, inside)[2] < 5);

        // Without distortion the sprite is clear water: the picture stays.
        let clear = shot(Some(fluid), 1., linear)?;
        assert!(near(&clear, &bare), "linear {linear}");

        // A normal along X shows what lies half a picture to the right.
        let bent = ParticleFluid {
            distortion: 5.,
            ..fluid
        };
        let shifted = shot(Some(bent), 1., linear)?;
        let source = at(&bare, inside + SIDE as usize / 2);
        assert!(near(&at(&shifted, inside), &source), "linear {linear}");
        assert!(source[2] > 40 && source[0] < 5);
        assert_eq!(at(&shifted, beside), at(&bare, beside));

        // The opacity of the material scales the distortion, it hides nothing.
        let still = ParticleFluid {
            opacity: 0.,
            ..bent
        };
        assert!(near(&shot(Some(still), 1., linear)?, &bare));

        // Below the cutoff nothing is left of the sprite.
        assert!(near(&shot(Some(bent), 0.4, linear)?, &bare));

        // The factor and the addend work on the picture behind.
        let dark = ParticleFluid {
            multiply: 0.,
            add: 1.,
            ..bent
        };
        assert_eq!(at(&shot(Some(dark), 1., linear)?, inside), [255; 3]);
    }
    let error = pollster::block_on(validation.pop()).map(|e| e.to_string());
    assert_eq!(error, None);
    Ok(())
}
