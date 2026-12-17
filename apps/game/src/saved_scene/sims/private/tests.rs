use super::*;

#[test]
fn scene_box_uses_its_center_zoom_and_orientation_independently_of_the_head() -> Result<()> {
    let mut scene = UiSimSceneV2 {
        head: UiSimHeadV1 {
            size: [256., 128.],
            camera: UiSimCameraV1 {
                horizontal_fov: 60.,
                depths: [0.1, 100.],
                half_edge: 0.2,
                lift: 0.03,
                ..Default::default()
            },
            ..Default::default()
        },
        view: UiSimViewV2 {
            mode: abi::UI_FRAME_BOUND,
            angles: [std::f32::consts::FRAC_PI_2, 0., 0.],
            bounds: [[-1., 0., 0.], [1., 2., 2.]],
            zoom: 1.,
        },
    };
    let body = scene_camera(Vec3::ZERO, scene)?;
    assert_eq!(body.target(), [0., 1., 1.]);
    assert!((body.direction()[0] + 1.).abs() < 1e-5);
    scene.view.zoom *= 2.;
    scene.view.mode = abi::UI_FRAME_ALL;
    let farther = scene_camera(Vec3::Y, scene)?;
    assert!((farther.eye()[0] - body.eye()[0] * 2.).abs() < 1e-5);
    scene.view.mode = abi::UI_FRAME_HEAD;
    scene.view.angles = [0., std::f32::consts::FRAC_PI_2, 0.4];
    let head = scene_camera(Vec3::Y, scene)?;
    assert!((head.target()[1] - 1.03).abs() < 1e-5);
    assert!((head.direction()[0] + 0.4f32.sin()).abs() < 1e-5);
    Ok(())
}

#[test]
fn private_fit_tracks_the_animated_head_and_keeps_distance_across_aspects() -> Result<()> {
    let joint = Vec3::new(0.4, 1.45, -0.02);
    let mut fit = UiSimCameraV1 {
        horizontal_fov: 18.,
        scale: 1.3,
        half_edge: 0.2,
        lift: 0.05,
        depths: [0.1, 100.],
    };
    let human = camera(joint, fit, [160., 100.])?;
    let square = camera(joint, fit, [100., 100.])?;
    assert_eq!(human.eye(), square.eye());
    assert_eq!(human.direction(), [0., 0., -1.]);
    assert!((human.target()[1] - 1.5).abs() < 1e-5);
    let expected = 1.3 * Vec3::new(0.2, 0.15, 0.2).length() / 9f32.to_radians().sin();
    assert!((human.eye()[2] - (joint.z + expected)).abs() < 1e-5);
    fit.half_edge *= 0.5;
    fit.lift = -0.03;
    let smaller = camera(joint, fit, [150., 150.])?;
    assert!(smaller.eye()[2] < square.eye()[2]);
    assert!((smaller.target()[1] - 1.42).abs() < 1e-5);
    assert!(camera(joint, fit, [0., 0.]).is_err());
    Ok(())
}

#[test]
#[ignore = "requires a local offscreen wgpu adapter"]
fn head_mask_uses_rest_positions_and_follows_a_moving_skin() -> Result<()> {
    use oh_formats::rcol::{Mesh, MeshPart};
    use oh_render::preview::{prepare_mesh, HeadLights, Influence, PixelLayout, PreparedTexture};
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let gpu = (&device, &queue);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let renderer = PreviewRenderer::new(&device, &queue);
    let skinning = SkinningPipeline::new(&device)?;
    let mut lights = HeadLights::default();
    lights.directions[0][2] = 1.;
    lights.colors[0][0] = 1.;
    lights.directions[4][2] = 1.;
    lights.colors[4][1] = 0.25;
    let pipeline = HeadPipeline::new(&device, &renderer, &lights);
    let prepared = prepare_mesh(&Mesh {
        positions: vec![[-0.15, -0.12, 0.], [0.15, -0.12, 0.], [0., 0.18, 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.; 2]; 3],
        indices: vec![0, 1, 2],
        parts: vec![MeshPart {
            name: 0,
            indices: 0..3,
            flags: 0,
            materials: vec![],
            textures: vec![],
        }],
        ..Default::default()
    })?;
    let materials = renderer.bind_images(std::iter::empty());
    let influence = Influence::new([0; 4], [1., 0., 0., 0.], 1)?;
    let (mesh, skin) = skinning.upload(
        &device,
        &renderer,
        &prepared,
        (&materials, &[None]),
        &[influence; 3],
        1,
    )?;
    let view = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
    let target = RenderTarget::new(&device, [97; 2]);
    let sample = |radius, pet, fade_y, fade_z, dx, x: usize| -> Result<[u8; 4]> {
        skinning.dispatch(
            &device,
            &queue,
            &skin,
            &[Mat4::from_translation(Vec3::X * dx)],
        )?;
        let draw = HeadDraw {
            lights: None,
            mesh: &mesh,
            skin: &skin,
            radius,
            fade_y,
            fade_z,
            pet,
        };
        pipeline.draw(&renderer, gpu, &target, &view, &[draw])?;
        let pixels = portrait::readback(gpu, &target)?;
        let start = (48 * 97 + x) * 4;
        Ok(pixels[start..start + 4].try_into()?)
    };
    let color = sample(0.2, false, 0., 0., 0., 48)?;
    assert!(color[0] > color[1] && color[1] > 0);
    assert_eq!([color[2], color[3]], [0, 255]);
    // All three vertices are outside the smaller sphere. A per-pixel sphere
    // test would incorrectly retain the middle of this triangle.
    assert_eq!(sample(0.14, false, 0., 0., 0., 48)?, [0; 4]);
    assert_eq!(sample(-1., true, 10., 10., 0., 48)?, color);
    assert_eq!(sample(0.2, false, 0., 0., 0.45, 74)?, color);
    assert_eq!(sample(0.2, false, 0., 0., 0.45, 48)?, [0; 4]);
    assert_eq!(sample(0., true, -0.2, -0.1, 0., 48)?, color);
    assert_eq!(sample(0., true, -0.2, 0.1, 0., 48)?, [0; 4]);
    assert_eq!(sample(0., true, 0.2, -0.1, 0., 48)?, [0; 4]);
    for (alpha, expected) in [(127, 0), (128, 255)] {
        let colors = renderer.upload_images(
            &device,
            &queue,
            &[PreparedTexture {
                size: [1; 2],
                row_pitch: 4,
                layout: PixelLayout::Rgba8,
                data: vec![255, 255, 255, alpha],
            }],
        );
        let (cutout, bind) = skinning.upload(
            &device,
            &renderer,
            &prepared,
            (&colors, &[Some(0)]),
            &[influence; 3],
            1,
        )?;
        skinning.dispatch(&device, &queue, &bind, &[Mat4::IDENTITY])?;
        let draw = HeadDraw {
            lights: None,
            mesh: &cutout,
            skin: &bind,
            radius: 0.2,
            fade_y: 0.,
            fade_z: 0.,
            pet: false,
        };
        pipeline.draw(&renderer, gpu, &target, &view, &[draw])?;
        let pixels = portrait::readback(gpu, &target)?;
        assert_eq!(pixels[(48 * 97 + 48) * 4 + 3], expected);
    }
    crate::saved_scene::finish_gpu_work(&device, validation)
}
