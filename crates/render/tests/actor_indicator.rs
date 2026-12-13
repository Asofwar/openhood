//! Refractive surfaces share the scene's depth, background and output transform.
use anyhow::Result;
use oh_formats::rcol::{IndicatorMaterial, Mesh};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, IndicatorDraw, PixelLayout,
    PreparedCube, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneEffects,
    SceneLight, SceneRenderer, StaticBatch,
};

#[test]
#[ignore = "requires a local wgpu adapter"]
fn actor_indicator_samples_the_background_and_respects_depth() -> Result<()> {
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
    let view = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
    let mesh = Mesh {
        positions: vec![[1., 0., 0.], [-0.6, 0.8, 0.], [-0.6, -0.8, 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    let triangle = preview.upload(
        &device,
        &prepare_mesh(&mesh)?,
        &preview.bind_images([]),
        &[None],
    )?;
    let cube = preview.upload_cube(
        &device,
        &queue,
        &PreparedCube {
            faces: std::array::from_fn(|_| {
                vec![PreparedTexture {
                    size: [1; 2],
                    row_pitch: 4,
                    layout: PixelLayout::Rgba8,
                    data: vec![0; 4],
                }]
            }),
        },
    )?;
    let pixel = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let draw = |z: Option<f32>, size: u32, camera: &CameraView| -> Result<[u8; 4]> {
        let target = RenderTarget::new(&device, [size; 2]);
        let indicator = z.map(|depth| IndicatorDraw {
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
            local: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., depth]],
            shader_seconds: std::f32::consts::FRAC_PI_2,
            argb: 0xff00_ff00,
            room_light: None,
        });
        renderer.draw_with_effects(
            (&device, &queue),
            &preview,
            &target,
            (camera, 0., None, None),
            &SceneBatches {
                surfaces: &[StaticBatch {
                    mesh: &triangle,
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
                    indicators: indicator.as_slice(),
                    fallback: Some(&cube),
                    ..Default::default()
                },
            ),
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut src = target.color.texture().as_image_copy();
        src.origin.x = size / 2;
        src.origin.y = size / 2;
        encoder.copy_texture_to_buffer(
            src,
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
    let background = draw(None, 1, &view)?;
    assert_ne!(background[0], 0);
    assert_eq!(draw(Some(-0.5), 1, &view)?, background);
    let foreground = draw(Some(0.5), 1, &view)?;
    assert_eq!([foreground[0], foreground[2], foreground[3]], [0, 0, 102]);
    let expected = f32::from(background[1]) * 0.8 + 51.;
    assert!((f32::from(foreground[1]) - expected).abs() <= 1.);
    let gamma = view.with_gamma_curve(GammaCurve::new([1.; 3])?);
    let resized = draw(Some(0.5), 3, &gamma)?;
    assert!(resized[1] > resized[0] && resized[1] > resized[2]);
    assert_eq!(
        pollster::block_on(scope.pop()).map(|err| err.to_string()),
        None
    );
    Ok(())
}
