//! Several samples per pixel soften the edges of the main picture and nothing else.
use anyhow::{Context, Result};
use glam::Vec3;
use oh_formats::rcol::{IndicatorMaterial, Mesh};
use oh_render::preview::{
    mirror_view, prepare_mesh, supported_samples, wgpu, CameraView, CascadeSettings, GammaCurve,
    IndicatorDraw, MirrorGlass, PixelLayout, PreparedCube, PreparedTexture, PreviewRenderer,
    RenderTarget, SceneBatches, SceneEffects, SceneLight, SceneRenderer, StaticBatch,
};

const SIZE: u32 = 64;

fn colors(frame: &[u8]) -> usize {
    let mut colors = frame.as_chunks::<4>().0.to_vec();
    colors.sort_unstable();
    colors.dedup();
    colors.len()
}

/// The pixels that differ, most of them on an edge.
fn changed(a: &[u8], b: &[u8]) -> usize {
    let pixels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
    pixels.filter(|(a, b)| a != b).count()
}

#[test]
#[ignore = "requires a local DX12 adapter"]
fn every_step_softens_the_edges_of_the_main_picture_only() -> Result<()> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    let gpu = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: adapter.features()
            & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES,
        ..Default::default()
    }))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = std::cell::RefCell::new(SceneRenderer::new(&device, &preview, settings)?);
    let mesh = Mesh {
        positions: vec![[1., 0., 0.], [-0.6, 0.8, 0.], [-0.6, -0.8, 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    let images = preview.bind_images([]);
    let triangle = preview.upload(&device, &prepare_mesh(&mesh)?, &images, &[None])?;
    let faces = std::array::from_fn(|_| {
        vec![PreparedTexture {
            size: [1; 2],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![0; 4],
        }]
    });
    let cube = preview.upload_cube(&device, &queue, &PreparedCube { faces })?;
    let target = RenderTarget::new(&device, [SIZE; 2]);
    let draw = |view: &CameraView, samples: u32, indicator: Option<f32>| -> Result<Vec<u8>> {
        let indicator = indicator.map(|depth| IndicatorDraw {
            mesh: &triangle,
            part: 0,
            material: IndicatorMaterial {
                rotation_speed: 1.,
                bounce: 0.,
                diffuse: [1.; 3],
                specular: [0.; 3],
                fresnel: 0.,
                refraction: 0.,
            },
            local: [[0.5, 0., 0.], [0., 0.5, 0.], [0., 0., 0.5], [0., 0., depth]],
            shader_seconds: std::f32::consts::FRAC_PI_2,
            argb: 0xff00_ff00,
            room_light: None,
        });
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        let effects = SceneEffects {
            indicators: indicator.as_slice(),
            fallback: Some(&cube),
            ..Default::default()
        };
        let surfaces = [StaticBatch {
            mesh: &triangle,
            parts: None,
        }];
        let scene = SceneBatches {
            surfaces: &surfaces,
            objects: None,
        };
        let gpu = (&device, &queue);
        let view = (view, 0., None, None);
        let mut renderer = renderer.borrow_mut();
        renderer.set_samples(samples);
        renderer.draw_with_effects(gpu, &preview, &target, view, &scene, (light, effects))?;
        let texture = target.color.texture();
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(4 * SIZE * SIZE),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let layout = wgpu::TexelCopyBufferLayout {
            bytes_per_row: Some(4 * SIZE),
            ..Default::default()
        };
        let buffer = &frame;
        let copy = wgpu::TexelCopyBufferInfo { buffer, layout };
        encoder.copy_texture_to_buffer(texture.as_image_copy(), copy, texture.size());
        encoder.map_buffer_on_submit(&frame, wgpu::MapMode::Read, .., |result| result.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let bytes = frame.slice(..).get_mapped_range()?.to_vec();
        Ok(bytes)
    };
    let plain = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
    let corrected = plain.clone().with_gamma_curve(GammaCurve::new([1.; 3])?);
    let glass = MirrorGlass {
        center: Vec3::new(0., 0., -1.),
        normal: Vec3::Z,
        radius: 2.,
    };
    for view in [plain, corrected] {
        let mirror = mirror_view(&view, &[glass], 15.).context("the glass is seen")?;
        let reflected = draw(&mirror, 1, None)?;
        let hard = draw(&view, 1, None)?;
        let marked = draw(&view, 1, Some(0.5))?;
        // One color of the triangle, one of the background.
        assert_eq!([colors(&reflected), colors(&hard)], [2; 2]);
        for samples in [2, 4, 8] {
            if supported_samples(&adapter, samples) != samples {
                eprintln!("no {samples} samples here");
                continue;
            }
            let soft = draw(&view, samples, None)?;
            assert!(colors(&soft) > 2, "{samples} samples mix the colors");
            let edge = changed(&soft, &hard);
            assert!(
                edge < 4 * SIZE as usize,
                "{edge} pixels at {samples} samples"
            );
            assert!(
                draw(&mirror, samples, None)? == reflected,
                "a mirror keeps one"
            );
            // The second pass goes on with the samples and the depth of the first.
            assert!(
                draw(&view, samples, Some(-0.5))? == soft,
                "the triangle hides the indicator"
            );
            let soft_marked = draw(&view, samples, Some(0.5))?;
            assert!(colors(&soft_marked) > colors(&marked).max(colors(&soft)));
            let edge = changed(&soft_marked, &marked);
            assert!(
                edge < 6 * SIZE as usize,
                "{edge} pixels at {samples} samples"
            );
            assert!(draw(&view, 1, None)? == hard, "off is the old picture");
        }
    }
    let error = pollster::block_on(scope.pop()).map(|error| error.to_string());
    assert_eq!(error, None);
    Ok(())
}
