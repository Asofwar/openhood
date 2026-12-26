use oh_formats::rcol::{Blend, Mesh};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, Instance, InstanceBatch, InstanceBuffer,
    PickedGeometry, PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches,
    SceneInstances, SceneLight, ScenePicker, SceneRenderer, StaticBatch,
};

/// The cone around a lamp hangs in front of what the player points at.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_glow_that_is_off_lets_the_pointer_through() -> anyhow::Result<()> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let gpu = (&device, &queue);
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let target = RenderTarget::new(&device, [64; 2]);
    let view = CameraView::look_at([0., 0., 4.], [0.; 3], 1., [0.1, 10.])?;
    let triangle = prepare_mesh(&Mesh {
        positions: vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    })?;
    let images = preview.upload_images(&device, &queue, &[]);
    let solid = preview.upload(&device, &triangle, &images, &[None])?;
    let glow = |strength: f32| Blend::Glow {
        diffuse: [strength, strength, strength, 1.],
        contour: 1.,
        fade: 500.,
    };
    let clear = Blend::Glass { diffuse: [0.; 4] };
    let mut picker = ScenePicker::new(&device, &preview);
    for (blend, hit) in [(glow(0.), 0), (glow(0.5), 1), (clear, 1), (Blend::Alpha, 1)] {
        let mut front = preview.upload(&device, &triangle, &images, &[None])?;
        preview.set_mesh_blends(&device, &mut front, &[(0, blend)])?;
        let buffer = InstanceBuffer::new(&device, 2)?;
        let batch = |mesh, index| InstanceBatch {
            mesh,
            instances: index..index + 1,
            opacity: 1.,
        };
        let scene = SceneBatches {
            surfaces: &[],
            objects: Some(SceneInstances {
                buffer: &buffer,
                transforms: &[
                    Instance::new([0.; 3], 1., 0.),
                    Instance::new([0., 0., 1.], 1., 0.),
                ],
                batches: &[batch(&solid, 0), batch(&front, 1)],
                individual_draws: false,
            }),
        };
        let light = SceneLight::default();
        renderer.draw(gpu, &preview, &target, &view, &scene, light)?;
        picker.submit(gpu, &preview, (&view, target.size, None), &scene, [0.5; 2])?;
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let picked = picker.sample()?.map(|sample| sample.geometry);
        assert_eq!(picked, Some(PickedGeometry::Instance(hit)), "{blend:?}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn camera_ray_respects_cutouts_ranges_depth_and_current_instance_stream() -> anyhow::Result<()> {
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
    let target = RenderTarget::new(&device, [128, 64]);
    let view = CameraView::look_at_with_horizontal_fov(
        [0., 0., 2.],
        [0.; 3],
        2.,
        [0.1, 10.],
        std::f32::consts::FRAC_PI_2,
    )?;
    let triangle = prepare_mesh(&Mesh {
        positions: vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        ..Default::default()
    })?;
    let image = |alpha| PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: vec![255, 255, 255, alpha],
    };
    let images = preview.upload_images(&device, &queue, &[image(255), image(0)]);
    let opaque = preview.upload(&device, &triangle, &images, &[Some(0)])?;
    let cutout = preview.upload(&device, &triangle, &images, &[Some(1)])?;
    let transforms = [
        Instance::new([0., 0., 1.95], 1., 0.), // clipped before the near plane
        Instance::new([0., 0., 1.5], 1., 0.),  // transparent
        Instance::new([0.25, 0., 1.], 0.5, 0.),
    ];
    let batches = [
        InstanceBatch {
            mesh: &opaque,
            instances: 0..1,
            opacity: 1.,
        },
        InstanceBatch {
            mesh: &cutout,
            instances: 1..2,
            opacity: 1.,
        },
        InstanceBatch {
            mesh: &opaque,
            instances: 2..3,
            opacity: 1.,
        },
    ];
    let mut stream = InstanceBuffer::new(&device, 3)?;
    let mut picker = ScenePicker::new(&device, &preview);
    let light = SceneLight {
        shadows: false,
        ..Default::default()
    };
    for atlas in [false, true] {
        if atlas {
            stream.enable_billboards(&device)?;
        }
        let scene = SceneBatches {
            surfaces: &[
                StaticBatch {
                    mesh: &opaque,
                    parts: Some(&[]),
                },
                StaticBatch {
                    mesh: &opaque,
                    parts: Some(&[0]),
                },
            ],
            objects: Some(SceneInstances {
                buffer: &stream,
                transforms: &transforms,
                batches: &batches,
                individual_draws: false,
            }),
        };
        let gpu = (&device, &queue);
        renderer.draw(gpu, &preview, &target, &view, &scene, light)?;
        let mut pick = |cursor| -> anyhow::Result<_> {
            picker.submit(gpu, &preview, (&view, target.size, None), &scene, cursor)?;
            device.poll(wgpu::PollType::wait_indefinitely())?;
            picker.sample()
        };
        let hit = pick([0.625, 0.375])?.unwrap();
        assert_eq!(hit.geometry, PickedGeometry::Instance(2));
        for (x, expected) in hit.position.into_iter().zip([33. / 128., 15. / 128., 1.]) {
            assert!((x - expected).abs() < 0.00001, "{hit:?}");
        }
        let hit = pick([0.45, 0.5])?.unwrap();
        assert_eq!(hit.geometry, PickedGeometry::Surface { index: 1, part: 0 });
        assert!((hit.position[0] + 13. / 64.).abs() < 0.00001, "{hit:?}");
        assert_eq!(pick([0.99, 0.01])?, None);
    }
    // A displayed actor can be nowhere near the bounds of its rest mesh. A
    // pose rotates the triangle and places it in front of the static surface.
    use glam::{Mat4, Vec3};
    use oh_render::preview::{Influence, SkinningPipeline};
    let skinning = SkinningPipeline::new(&device)?;
    let mut rest = triangle;
    rest.translate([10., 0., 0.]);
    let (posed, skin) = skinning.upload(
        &device,
        &preview,
        &rest,
        (&images, &[Some(0)]),
        &[Influence::new([0; 4], [1., 0., 0., 0.], 1)?; 3],
        1,
    )?;
    let pose = Mat4::from_translation(Vec3::Z)
        * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_4)
        * Mat4::from_translation(-10. * Vec3::X);
    for (matrix, expected_part) in [(pose, 1), (Mat4::IDENTITY, 0)] {
        skinning.dispatch(&device, &queue, &skin, &[matrix])?;
        let scene = SceneBatches {
            surfaces: &[
                StaticBatch {
                    mesh: &opaque,
                    parts: None,
                },
                StaticBatch {
                    mesh: &posed,
                    parts: None,
                },
            ],
            objects: None,
        };
        let gpu = (&device, &queue);
        renderer.draw(gpu, &preview, &target, &view, &scene, light)?;
        picker.submit(
            gpu,
            &preview,
            (&view, target.size, None),
            &scene,
            [0.55, 0.5],
        )?;
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let hit = picker.sample()?.unwrap();
        assert_eq!(
            hit.geometry,
            PickedGeometry::Surface {
                index: expected_part,
                part: 0
            }
        );
        if expected_part == 1 {
            // Pixel center (70.5, 32.5) gives x=13*(2-z)/128 on the z=1-x face.
            assert!((hit.position[0] - 13. / 115.).abs() < 1e-5, "{hit:?}");
            assert!((hit.position[2] - 102. / 115.).abs() < 1e-5, "{hit:?}");
        }
    }
    Ok(())
}

/// The window polls the device of the render worker. A poll takes the map callbacks of all
/// finished work and runs them one by one, so the worker's own wait can end before them.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_pick_waits_for_a_callback_that_another_thread_has_taken() -> anyhow::Result<()> {
    use std::{sync::mpsc, thread, time::Duration};

    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let view = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
    let scene = SceneBatches {
        surfaces: &[],
        objects: None,
    };
    let slow = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Slow map"),
        size: 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut cursor = ScenePicker::new(&device, &preview);
    let mut coverage = ScenePicker::for_coverage(&device, &preview);
    let worker = thread::current().id();
    for round in 0..3 {
        let (entered, taken) = mpsc::channel();
        for picker in [&mut coverage, &mut cursor] {
            let view = (&view, [64; 2], None);
            picker.submit((&device, &queue), &preview, view, &scene, [0.5; 2])?;
        }
        // An unused buffer is ready at once: its callback runs before those of the picks.
        slow.map_async(wgpu::MapMode::Read, .., move |_| {
            let _ = entered.send(thread::current().id());
            thread::sleep(Duration::from_millis(200));
        });
        thread::scope(|scope| -> anyhow::Result<()> {
            let other = scope.spawn(|| device.poll(wgpu::PollType::wait_indefinitely()));
            assert_ne!(taken.recv()?, worker);
            device.poll(wgpu::PollType::wait_indefinitely())?;
            if round < 2 {
                assert_eq!(cursor.sample()?, None);
                coverage.visit_coverage(|geometry, _| panic!("{geometry:?} in an empty scene"))?;
            } else {
                // A view nobody asked about leaves its answer unread. The next one waits too.
                let view = (&view, [64; 2], None);
                cursor.submit((&device, &queue), &preview, view, &scene, [0.5; 2])?;
            }
            other.join().expect("poll of the other thread")?;
            Ok(())
        })?;
        slow.unmap();
    }
    device.poll(wgpu::PollType::wait_indefinitely())?;
    assert_eq!(cursor.sample()?, None);
    Ok(())
}
