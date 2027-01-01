use oh_render::preview::{CameraView, Instance};

#[test]
fn instance_transform_preserves_pivot_and_positive_y_rotation() {
    let instance = Instance::new([4., 2., 7.], 2., std::f32::consts::FRAC_PI_2);
    assert_eq!(instance.transform_point([0.; 3]), [4., 2., 7.]);
    let point = instance.transform_point([1., 1., 0.]);
    for (actual, expected) in point.into_iter().zip([4., 4., 5.]) {
        assert!((actual - expected).abs() < 1e-5);
    }
}

#[test]
fn culling_keeps_bounds_intersecting_the_view_and_rejects_hidden_spheres() -> anyhow::Result<()> {
    let view = CameraView::look_at([0., 0., 0.], [0., 0., -1.], 1., [1., 10.])?;
    assert!(view.sphere_visible([0., 0., -4.], 0.5));
    assert!(view.sphere_visible([0., 0., -0.6], 0.5));
    assert!(view.sphere_visible([1.8, 0., -4.], 0.3));
    assert!(!view.sphere_visible([2.5, 0., -4.], 0.3));
    assert!(!view.sphere_visible([0., 0., 2.], 0.5));
    assert!(!view.sphere_visible([0., 0., -12.], 0.5));
    assert!(CameraView::look_at([0.; 3], [0.; 3], 1., [1., 10.]).is_err());
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn lights_of_objects_survive_a_shared_billboard_stream() -> anyhow::Result<()> {
    use oh_formats::rcol::Mesh;
    use oh_render::preview::{
        prepare_mesh, wgpu, CascadeSettings, GammaCurve, InstanceBatch, InstanceBuffer, ObjectLamp,
        PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneInstances,
        SceneLight, SceneRenderer,
    };

    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [1, 1]);
    let view = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?
        .with_gamma_curve(GammaCurve::new([0.4; 3])?);
    let triangle = prepare_mesh(&Mesh {
        positions: vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    })?;
    let white = PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: vec![255; 4],
    };
    let images = preview.upload_images(&device, &queue, &[white]);
    let mesh = preview.upload(&device, &triangle, &images, &[Some(0)])?;
    let model = Instance::new([0.; 3], 1., 0.).with_object_light(
        [0.4, 0.3, 0.2],
        [0.3, 0.2, 0.1],
        [0., 0., 1.],
    );
    let outdoors = Instance::new([0.; 3], 1., 0.);
    // One lamp in front of the face, one behind it.
    let lamp = |z| ObjectLamp::new([0., 0., z], [0.3, 0.2, 0.1]);
    renderer.set_object_lamps(&queue, &[ObjectLamp::default(), lamp(1.), lamp(-1.)]);
    let sunless = SceneLight {
        shadows: false,
        toward_light: [0., 0., -1.],
        ..Default::default()
    };
    // The face behind the sun has 0.42 of its color, to which the lamp adds its own.
    let sum = Instance::new([0.; 3], 1., 0.).with_interior_light([0.72, 0.62, 0.52]);
    let cases = [
        (model, [227, 198, 153]),
        (outdoors, [183; 3]),
        (sum, [230, 216, 201]),
        (outdoors.with_lamps([1, 2]), [230, 216, 201]),
    ];
    let mut stream = InstanceBuffer::new(&device, 1)?;
    for (billboards, (model, wanted)) in [false, true]
        .into_iter()
        .flat_map(|on| cases.map(|case| (on, case)))
    {
        // Any atlas user in the scene switches all instanced objects to this pipeline.
        if billboards {
            stream.enable_billboards(&device)?;
        }
        let scene = SceneBatches {
            objects: Some(SceneInstances {
                buffer: &stream,
                transforms: &[model],
                batches: &[InstanceBatch {
                    mesh: &mesh,
                    instances: 0..1,
                    opacity: 1.,
                }],
                individual_draws: false,
            }),
            ..Default::default()
        };
        renderer.draw((&device, &queue), &preview, &target, &view, &scene, sunless)?;
        let pixel = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |result| result.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let rgba = pixel.slice(..).get_mapped_range()?;
        // Indoors the white face points at the source: [0.7, 0.5, 0.3] before GammaBlit.
        for (&actual, expected) in rgba.iter().zip(wanted) {
            assert!(
                actual.abs_diff(expected) <= 1,
                "billboards={billboards}: {:?}",
                &rgba[..]
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_tilt_turns_a_lying_mesh_and_its_normal_toward_the_camera() -> anyhow::Result<()> {
    use glam::Quat;
    use oh_formats::rcol::Mesh;
    use oh_render::preview::{
        prepare_mesh, wgpu, CascadeSettings, GammaCurve, InstanceBatch, InstanceBuffer,
        PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneInstances,
        SceneLight, SceneRenderer,
    };

    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [1, 1]);
    let view = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?
        .with_gamma_curve(GammaCurve::new([0.4; 3])?);
    // A floor triangle with its normal up: edge-on to a camera on +Z.
    let triangle = prepare_mesh(&Mesh {
        positions: vec![[-1., 0., 1.], [1., 0., 1.], [0., 0., -1.]],
        normals: vec![[0., 1., 0.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    })?;
    let white = PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: vec![255; 4],
    };
    let images = preview.upload_images(&device, &queue, &[white]);
    let mesh = preview.upload(&device, &triangle, &images, &[Some(0)])?;
    let stream = InstanceBuffer::new(&device, 1)?;
    let draw = |model: Instance| -> anyhow::Result<Vec<u8>> {
        let model = model.with_object_light([0.4, 0.3, 0.2], [0.3, 0.2, 0.1], [0., 0., 1.]);
        let scene = SceneBatches {
            objects: Some(SceneInstances {
                buffer: &stream,
                transforms: &[model],
                batches: &[InstanceBatch {
                    mesh: &mesh,
                    instances: 0..1,
                    opacity: 1.,
                }],
                individual_draws: false,
            }),
            ..Default::default()
        };
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            &view,
            &scene,
            SceneLight {
                shadows: false,
                ..Default::default()
            },
        )?;
        let pixel = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |result| result.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let rgba = pixel.slice(..).get_mapped_range()?.to_vec();
        Ok(rgba)
    };
    // Standing the triangle up turns its normal toward the light on +Z, which
    // gives the same color as an upright face in the indoor light test.
    let up = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2).to_array();
    let lying = draw(Instance::new([0.; 3], 1., 0.7))?;
    let stood = draw(Instance::new([0.; 3], 1., 0.).with_tilt(up))?;
    let expected = [227u8, 198, 153];
    assert!(
        stood.iter().zip(expected).all(|(&a, e)| a.abs_diff(e) <= 1),
        "{stood:?}"
    );
    assert!(
        lying.iter().zip(expected).any(|(&a, e)| a.abs_diff(e) > 1),
        "{lying:?}"
    );
    assert!(pollster::block_on(validation.pop()).is_none());
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_fading_billboard_mixes_with_the_scene_behind_it() -> anyhow::Result<()> {
    use oh_formats::rcol::Mesh;
    use oh_render::preview::{
        prepare_mesh, wgpu, CascadeSettings, InstanceBatch, InstanceBuffer, PixelLayout,
        PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneInstances, SceneLight,
        SceneRenderer,
    };

    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let target = RenderTarget::new(&device, [1, 1]);
    let view = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
    let triangle = prepare_mesh(&Mesh {
        positions: vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    })?;
    let white = PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: vec![255; 4],
    };
    let images = preview.upload_images(&device, &queue, &[white]);
    let mesh = preview.upload(&device, &triangle, &images, &[Some(0)])?;
    let mut stream = InstanceBuffer::new(&device, 1)?;
    stream.enable_billboards(&device)?;
    let red = |opacity: f32| -> anyhow::Result<f32> {
        let scene = SceneBatches {
            objects: Some(SceneInstances {
                buffer: &stream,
                transforms: &[Instance::new([0.; 3], 1., 0.)],
                batches: &[InstanceBatch {
                    mesh: &mesh,
                    instances: 0..1,
                    opacity,
                }],
                individual_draws: false,
            }),
            ..Default::default()
        };
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        renderer.draw((&device, &queue), &preview, &target, &view, &scene, light)?;
        let pixel = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |result| result.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let red = pixel.slice(..).get_mapped_range()?[0];
        Ok(f32::from(red) / 255.)
    };
    let (background, solid) = (red(0.)?, red(1.)?);
    assert!((background - 0.09).abs() < 0.01, "{background}");
    assert!(solid > background + 0.1, "{solid}");
    let mixed = red(0.75)?;
    let expected = background * 0.25 + solid * 0.75;
    assert!((mixed - expected).abs() < 0.02, "{mixed} {expected}");
    Ok(())
}
