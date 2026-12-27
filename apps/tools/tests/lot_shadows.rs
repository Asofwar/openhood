mod support;

use glam::{Mat4, Vec3};
use oh_formats::rcol::Mesh;
use oh_render::{
    character_material::Compositor,
    preview::{
        camera_cascades, prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, Influence,
        Instance, InstanceBatch, InstanceBuffer, MirrorMode, PixelLayout, PreparedCube,
        PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneInstances, SceneLight,
        SceneProbe, SceneRenderer, SkinningPipeline, SkyGradient, StaticBatch,
    },
};
use oh_tools::lot_data::{
    prepare_terrain,
    structures::{prepare_structures, BuildingView, RoofVisibility},
};
use oh_world::lot::{
    GridRect, LevelSpec, LotSpec, MaterialSpec, RoofShape, RoofSpec, RoomSpec, TerrainSpec,
    WallSpec,
};

const SIZE: u32 = 384;
const CLIP: [f32; 2] = [0.5, 80.];
const LIGHT: [f32; 3] = [1., 1., 0.];

#[test]
#[ignore = "requires a local wgpu adapter"]
fn exterior_probe_captures_offscreen_geometry_above_the_camera() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, [33; 2]);
    let mut probe = SceneProbe::new(&device, &preview, 32)?;
    let panel = |center: Vec3, half: f32| {
        prepare_mesh(&Mesh {
            positions: [[-half, -half], [half, -half], [half, half], [-half, half]]
                .map(|[x, y]| (center + Vec3::new(x, y, 0.)).to_array())
                .into(),
            normals: vec![[0., 0., 1.]; 4],
            uvs: vec![[0., 0.]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        })
    };
    let mut mirror = preview.upload(
        &device,
        &panel(Vec3::ZERO, 1.)?,
        &preview.bind_images([]),
        &[None],
    )?;
    mirror.set_mirror_parts(&[0], None)?;
    let red = preview.upload_images(
        &device,
        &queue,
        &[PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![255, 0, 0, 255],
        }],
    );
    let marker = preview.upload(
        &device,
        &panel(Vec3::new(0., 30., 16.), 5.)?,
        &red,
        &[Some(0)],
    )?;
    let camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., CLIP)?;
    let light = SceneLight {
        toward_light: [0., 0., -1.],
        shadows: false,
        timestamps: false,
    };
    let surfaces = [
        StaticBatch {
            mesh: &mirror,
            parts: None,
        },
        StaticBatch {
            mesh: &marker,
            parts: None,
        },
    ];
    let scene = SceneBatches {
        surfaces: &surfaces,
        objects: None,
    };
    renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
    let center = |pixels: Vec<[u8; 4]>| pixels[16 * 33 + 16];
    let before = center(support::read_texture(
        &device,
        &queue,
        target.color.texture(),
    )?);
    assert!(renderer.capture_probe(
        (&device, &queue),
        &preview,
        &mut probe,
        (&camera, 0.),
        &scene,
        light,
    )?);
    assert!(probe.is_pending());
    assert!(!probe.is_ready());
    assert!(!renderer.capture_probe(
        (&device, &queue),
        &preview,
        &mut probe,
        (&camera, 0.),
        &scene,
        light,
    )?);
    device.poll(wgpu::PollType::wait_indefinitely())?;
    assert!(probe.poll((&device, &queue), &preview, || 1.)?);
    assert!(!probe.is_pending());
    assert!(probe.is_ready());
    renderer.draw_with_probe(
        (&device, &queue),
        &preview,
        &target,
        (&camera, 0., Some(&probe)),
        &scene,
        light,
    )?;
    let after = center(support::read_texture(
        &device,
        &queue,
        target.color.texture(),
    )?);
    assert!(
        after[0] > 128 && after[1] < 10 && after[2] < 10,
        "{after:?}"
    );
    assert_ne!(before, after);
    assert!(renderer.capture_probe(
        (&device, &queue),
        &preview,
        &mut probe,
        (&camera, 0.),
        &scene,
        light,
    )?);
    assert!(
        probe.is_ready(),
        "the prior filtered probe remains ready during a refresh"
    );
    device.poll(wgpu::PollType::wait_indefinitely())?;
    assert!(probe.poll((&device, &queue), &preview, || 1.)?);
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(error.into());
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn exterior_probe_keeps_raw_midtone_rgb_separate_from_camera_gamma() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let gpu = (&device, &queue);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, [33; 2]);
    let mut probe = SceneProbe::new(&device, &preview, 32)?;
    let panel = |center: Vec3, half: f32| {
        prepare_mesh(&Mesh {
            positions: [[-half, -half], [half, -half], [half, half], [-half, half]]
                .map(|[x, y]| (center + Vec3::new(x, y, 0.)).to_array())
                .into(),
            normals: vec![[0., 0., 1.]; 4],
            uvs: vec![[0., 0.]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        })
    };
    let images = preview.upload_images(
        &device,
        &queue,
        &[PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![96, 128, 160, 255],
        }],
    );
    let marker = preview.upload(
        &device,
        &panel(Vec3::new(0., 30., 24.), 6.)?,
        &images,
        &[Some(0)],
    )?;
    let mut mirror = preview.upload(
        &device,
        &panel(Vec3::ZERO, 1.)?,
        &preview.bind_images([]),
        &[None],
    )?;
    mirror.set_mirror_parts(&[0], None)?;
    let scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &marker,
            parts: None,
        }],
        objects: None,
    };
    let reflection = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &mirror,
            parts: None,
        }],
        objects: None,
    };
    let camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., CLIP)?;
    let presentation_camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., CLIP)?
        .with_gamma_curve(GammaCurve::new([0.4; 3])?);
    let marker_camera = CameraView::look_at([0., 30., 27.], [0., 30., 24.], 1., CLIP)?;
    let light = SceneLight {
        toward_light: [1., 0., 0.],
        shadows: false,
        timestamps: false,
    };
    let center = || -> anyhow::Result<[u8; 4]> {
        Ok(support::read_texture(&device, &queue, target.color.texture())?[16 * 33 + 16])
    };
    let mut reflected = [[0; 4]; 2];
    for (raw, pixel) in [false, true].into_iter().zip(&mut reflected) {
        probe.set_raw_capture_color(raw);
        assert!(renderer.capture_probe(
            gpu,
            &preview,
            &mut probe,
            (&presentation_camera, 0.),
            &scene,
            light
        )?);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        assert!(probe.poll(gpu, &preview, || 1.)?);
        renderer.draw_with_probe(
            gpu,
            &preview,
            &target,
            (&camera, 0., Some(&probe)),
            &reflection,
            light,
        )?;
        *pixel = center()?;
    }
    renderer.draw_with_probe(
        gpu,
        &preview,
        &target,
        (&presentation_camera, 0., Some(&probe)),
        &reflection,
        light,
    )?;
    let presented = center()?;
    renderer.draw(gpu, &preview, &target, &marker_camera, &scene, light)?;
    let camera_rgb = center()?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(error.into());
    }

    // The texture upload decodes sRGB. Perpendicular lighting leaves the 0.42 ambient term.
    let linear = [13u8, 23, 38, 255];
    let gamma = [65u8, 86, 107, 255];
    // GammaBlit applies 1.4*c/(c+0.4) to the quantized linear reflection.
    for (actual, expected) in [
        (reflected[0], gamma),
        (reflected[1], linear),
        (presented, [40, 66, 97, 255]),
        (camera_rgb, gamma),
    ] {
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 3),
            "expected {expected:?}, got {actual:?}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn exterior_probe_reflects_the_configured_sky_by_cube_face() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let gpu = (&device, &queue);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, [33; 2]);
    let camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., CLIP)?;
    let light = SceneLight {
        shadows: false,
        ..Default::default()
    };
    let make_mirror = |up: Vec3| -> anyhow::Result<_> {
        let panel = prepare_mesh(&Mesh {
            positions: [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]]
                .map(|[x, y]| (Vec3::X * x + up * y).to_array())
                .into(),
            normals: vec![Vec3::X.cross(up).to_array(); 4],
            uvs: vec![[0., 0.]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        })?;
        let mut mesh = preview.upload(&device, &panel, &preview.bind_images([]), &[None])?;
        mesh.set_mirror_parts(&[0], None)?;
        Ok(mesh)
    };
    // The center ray approaches along -Z. The angled panel redirects it up to +Y.
    let horizon_mirror = make_mirror(Vec3::Y)?;
    let zenith_mirror = make_mirror((Vec3::Y - Vec3::Z).normalize())?;
    let nadir_mirror = make_mirror((Vec3::Y + Vec3::Z).normalize())?;
    let capture = |probe: &mut SceneProbe| -> anyhow::Result<()> {
        assert!(renderer.capture_probe(
            gpu,
            &preview,
            probe,
            (&camera, 0.),
            &SceneBatches::default(),
            light,
        )?);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        assert!(probe.poll(gpu, &preview, || 1.)?);
        Ok(())
    };
    let reflect = |probe: &SceneProbe, mesh| -> anyhow::Result<[u8; 4]> {
        let scene = SceneBatches {
            surfaces: &[StaticBatch { mesh, parts: None }],
            objects: None,
        };
        renderer.draw_with_probe(
            gpu,
            &preview,
            &target,
            (&camera, 0., Some(probe)),
            &scene,
            light,
        )?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        Ok(pixels[16 * 33 + 16])
    };

    let mut probe = SceneProbe::new(&device, &preview, 64)?;
    capture(&mut probe)?;
    let fallback = reflect(&probe, &zenith_mirror)?;
    assert_eq!(fallback, [32, 32, 32, 255]);
    let gradient = SkyGradient::new([[0.6, 0.25, 0.1]; 4], [0., 1., 0.])?;
    probe.configure_capture_sky(
        gradient.with_minimum_y(0.)?,
        PreparedCube {
            faces: std::array::from_fn(|face| {
                vec![PreparedTexture {
                    size: [1, 1],
                    row_pitch: 4,
                    layout: PixelLayout::Rgba8,
                    data: vec![if face == 2 { 192 } else { 0 }, 0, 0, 255],
                }]
            }),
        },
    );
    capture(&mut probe)?;
    let zenith = reflect(&probe, &zenith_mirror)?;
    let horizon = reflect(&probe, &horizon_mirror)?;
    assert_eq!(reflect(&probe, &nadir_mirror)?, [32, 32, 32, 255]);

    probe.configure_capture_sky(
        gradient.with_world_dome([0., 1000., 0.], 0.)?,
        PreparedCube {
            faces: std::array::from_fn(|_| {
                vec![PreparedTexture {
                    size: [1, 1],
                    row_pitch: 4,
                    layout: PixelLayout::Rgba8,
                    data: vec![255, 0, 0, 255],
                }]
            }),
        },
    );
    capture(&mut probe)?;
    // The horizontal local ray intersects the dome high above the world horizon.
    let elevated_horizon = reflect(&probe, &horizon_mirror)?;

    // Use a nonintegral footprint and alternating mip colors to reveal mip blending.
    let mut mip_probe = SceneProbe::new(&device, &preview, 52)?;
    mip_probe.configure_capture_sky(
        gradient,
        PreparedCube {
            faces: std::array::from_fn(|_| {
                (0..8)
                    .map(|level| {
                        let side = 128u32 >> level;
                        PreparedTexture {
                            size: [side, side],
                            row_pitch: 4 * side,
                            layout: PixelLayout::Rgba8,
                            data: [if level % 2 == 0 { 255 } else { 0 }, 0, 0, 255]
                                .repeat((side * side) as usize),
                        }
                    })
                    .collect()
            }),
        },
    );
    capture(&mut mip_probe)?;
    let nearest_mip = reflect(&mip_probe, &zenith_mirror)?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(error.into());
    }
    // Zenith includes the +Y cube mask after sRGB decoding. At the horizon, the
    // mask contribution goes to zero, even on a face with a different texel.
    for (sample, expected) in [
        (zenith, [190, 79, 32, 255]),
        (horizon, [122, 51, 20, 255]),
        (elevated_horizon, [255, 128, 51, 255]),
        (nearest_mip, [255, 128, 51, 255]),
    ] {
        assert!(
            sample
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 3),
            "expected sky reflection {expected:?}, got {sample:?}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn flat_mirror_samples_the_cube_in_world_axes() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, [33; 2]);
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let blue = [0, 0, 255, 255];
    let cube = preview.upload_cube(
        &device,
        &queue,
        &PreparedCube {
            faces: [red, blue, [0; 4], [0; 4], green, [0; 4]].map(|color| {
                vec![PreparedTexture {
                    size: [1, 1],
                    row_pitch: 4,
                    layout: PixelLayout::Rgba8,
                    data: color.to_vec(),
                }]
            }),
        },
    )?;
    let mesh = prepare_mesh(&Mesh {
        positions: vec![[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]],
        normals: vec![[0., 0., 1.]; 4],
        uvs: vec![[0., 0.]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    })?;
    let mut mesh = preview.upload(&device, &mesh, &preview.bind_images([]), &[None])?;
    let camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., CLIP)?;
    let quarter_turn = std::f32::consts::FRAC_PI_2;
    for (mode, grayscale) in [(MirrorMode::Sharp, false), (MirrorMode::Exterior, true)] {
        mesh.set_mirror_parts_with_mode(&[0], Some(cube.clone()), mode)?;
        for (yaw, rgb, weight) in [
            (0., green, 0.67_f32),
            (quarter_turn, red, 0.21),
            (-quarter_turn, blue, 0.12),
        ] {
            renderer.draw_with_probe_yaw(
                (&device, &queue),
                &preview,
                &target,
                (&camera, yaw),
                &SceneBatches {
                    surfaces: &[StaticBatch {
                        mesh: &mesh,
                        parts: None,
                    }],
                    objects: None,
                },
                SceneLight {
                    shadows: false,
                    ..Default::default()
                },
            )?;
            let pixels = support::read_texture(&device, &queue, target.color.texture())?;
            let pixel = pixels[16 * 33 + 16];
            if grayscale {
                // Rgba8Unorm stores the shader output directly.
                let gray = (weight * 255.).round() as u8;
                assert_eq!(pixel[..3], [pixel[0]; 3]);
                assert_eq!(pixel[3], 255);
                assert!(pixel[0].abs_diff(gray) <= 1, "yaw {yaw}: {pixel:?}");
            } else {
                assert_eq!(pixel, rgb);
            }
        }
    }
    mesh.set_mirror_parts(&[0], Some(cube))?;
    let instances = InstanceBuffer::new(&device, 1)?;
    preview.draw_instances(
        &device,
        &queue,
        &target,
        &camera,
        (&instances, &[Instance::new([0.; 3], 1., 0.)]),
        &[InstanceBatch {
            mesh: &mesh,
            instances: 0..1,
            opacity: 1.,
        }],
    )?;
    let pixels = support::read_texture(&device, &queue, target.color.texture())?;
    assert_eq!(pixels[16 * 33 + 16], green);
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(error.into());
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn skinned_geometry_moves_together_in_lot_color_and_shadows() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let skinning = SkinningPipeline::new(&device)?;
    let target = RenderTarget::new(&device, [SIZE; 2]);
    let lot = lot();
    let terrain = prepare_terrain(&lot, 8, |_| unreachable!())?;
    let color = terrain.paint(&device, &queue, &Compositor::new(&device, 1024), [1, 1])?;
    let ground = preview.upload(
        &device,
        &terrain.mesh,
        &preview.bind_terrain_color(&device, color),
        &vec![Some(0); terrain.mesh.parts.len()],
    )?;
    let plate = |shift| Mesh {
        positions: [[10., 2., 8.], [10., 2., 10.], [12., 2., 10.], [12., 2., 8.]]
            .map(|[x, y, z]| [x + shift, y, z])
            .into(),
        normals: vec![[0., 1., 0.]; 4],
        uvs: vec![[0., 0.]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    let materials = preview.bind_images([]);
    let (mesh, skin) = skinning.upload(
        &device,
        &preview,
        &prepare_mesh(&plate(0.))?,
        (&materials, &[None]),
        &[Influence::new([0; 4], [1., 0., 0., 0.], 1)?; 4],
        1,
    )?;
    let eye = [6., 16., 27.];
    let at = [13., 0., 12.];
    let view = CameraView::look_at(eye, at, 1., CLIP)?;
    let draw = |mesh: &oh_render::preview::GpuMesh, shadows| {
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            &view,
            &SceneBatches {
                surfaces: &[
                    StaticBatch {
                        mesh: &ground,
                        parts: None,
                    },
                    StaticBatch { mesh, parts: None },
                ],
                objects: None,
            },
            SceneLight {
                toward_light: LIGHT,
                shadows,
                timestamps: false,
            },
        )?;
        support::read_texture(&device, &queue, target.color.texture())
    };
    let mut rest = None;
    for shift in [0., 4., 0.] {
        skinning.dispatch(
            &device,
            &queue,
            &skin,
            &[Mat4::from_translation(Vec3::X * shift)],
        )?;
        let reference =
            preview.upload(&device, &prepare_mesh(&plate(shift))?, &materials, &[None])?;
        let color = draw(&mesh, false)?;
        let shadowed = draw(&mesh, true)?;
        assert!(
            color == draw(&reference, false)?,
            "color pass differs from CPU geometry"
        );
        assert!(
            shadowed == draw(&reference, true)?,
            "shadow pass differs from CPU geometry"
        );
        let point = [9. + shift, 0., 9.];
        assert!(sample(&color, eye, at, point) > sample(&shadowed, eye, at, point) + 20);
        if let Some(rest) = &rest {
            assert_eq!(&shadowed == rest, shift == 0.);
        } else {
            rest = Some(shadowed);
        }
    }
    assert!(pollster::block_on(validation.pop()).is_none());
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn lit_lot_casts_shadows_and_keeps_them_stable_through_cutaway_and_cascades() -> anyhow::Result<()>
{
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))?;
    println!("Adapter: {}", adapter.get_info().name);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings::default();
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let target = RenderTarget::new(&device, [SIZE, SIZE]);
    let lot = lot();
    let terrain = prepare_terrain(&lot, 8, |_| unreachable!())?;
    let terrain_texture =
        terrain.paint(&device, &queue, &Compositor::new(&device, 1024), [1, 1])?;
    let colors = preview.bind_terrain_color(&device, terrain_texture);
    let terrain = preview.upload(
        &device,
        &terrain.mesh,
        &colors,
        &vec![Some(0); terrain.mesh.parts.len()],
    )?;
    let structures = prepare_structures(&lot)?.unwrap();
    let (building, errors) = structures.upload(&device, &queue, &preview, |_| unreachable!())?;
    assert!(errors.is_empty());

    let object = prepare_mesh(&Mesh {
        positions: vec![[0., 2., 0.], [0., 2., 1.], [1., 2., 1.], [1., 2., 0.]],
        normals: vec![[0., 1., 0.]; 4],
        uvs: vec![[0., 0.], [0., 1.], [1., 1.], [1., 0.]],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    })?;
    let object = preview.upload(&device, &object, &preview.bind_images([]), &[None])?;
    let object_buffer = InstanceBuffer::new(&device, 1)?;
    let transforms = [Instance::new([20., 0., 8.], 1., 0.)];
    let objects = [InstanceBatch {
        mesh: &object,
        instances: 0..1,
        opacity: 1.,
    }];

    let draw = |view: &CameraView, selected: &[usize], shadows, timestamps| {
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            view,
            &SceneBatches {
                surfaces: &[
                    StaticBatch {
                        mesh: &terrain,
                        parts: None,
                    },
                    StaticBatch {
                        mesh: &building,
                        parts: Some(selected),
                    },
                ],
                objects: Some(SceneInstances {
                    buffer: &object_buffer,
                    transforms: &transforms,
                    batches: &objects,
                    individual_draws: false,
                }),
            },
            SceneLight {
                toward_light: LIGHT,
                shadows,
                timestamps,
            },
        )
    };
    let read = || support::read_texture(&device, &queue, target.color.texture());
    let eye = [6., 16., 27.];
    let at = [13., 0., 12.];
    let view = CameraView::look_at(eye, at, 1., CLIP)?;
    let mut wall = Vec::new();
    structures.visible_parts(
        eye,
        BuildingView::Exterior,
        RoofVisibility::Hidden,
        &mut wall,
    )?;
    draw(&view, &wall, false, false)?;
    let unlit = read()?;
    draw(&view, &wall, true, false)?;
    let lit = read()?;
    let ground = |pixels: &[_], x, z| sample(pixels, eye, at, [x, 0., z]);
    for (label, x, z) in [("wall", 9.5, 12.), ("instance", 18.5, 8.5)] {
        assert!(
            ground(&unlit, x, z) > ground(&lit, x, z) + 25,
            "{label} should cast toward negative X"
        );
    }
    for (x, z) in [(7.7, 12.), (12.3, 12.), (17.7, 8.5)] {
        assert!(
            ground(&unlit, x, z).abs_diff(ground(&lit, x, z)) < 3,
            "outside predicted shadow at {x},{z}"
        );
    }
    for x in [8.15, 11.85] {
        assert!(
            ground(&unlit, x, 12.) > ground(&lit, x, 12.) + 25,
            "inside the four-metre wall shadow at {x}"
        );
    }
    let mut cut = Vec::new();
    structures.visible_parts(
        eye,
        BuildingView::Cutaway(1),
        RoofVisibility::ExteriorOnly,
        &mut cut,
    )?;
    assert!(!cut.is_empty(), "the lowered wall is gone");
    assert!(cut.iter().all(|&i| structures.parts()[i].lowered()));
    draw(&view, &cut, true, false)?;
    let open = read()?;
    assert!(ground(&open, 9.5, 12.).abs_diff(ground(&unlit, 9.5, 12.)) < 3);
    assert_eq!(ground(&open, 18.5, 8.5), ground(&lit, 18.5, 8.5));
    let mut entire = Vec::new();
    structures.visible_parts(
        eye,
        BuildingView::Exterior,
        RoofVisibility::ExteriorOnly,
        &mut entire,
    )?;
    draw(&view, &entire, true, false)?;
    let closed = read()?;
    assert!(
        ground(&lit, 14.5, 17.) > ground(&closed, 14.5, 17.) + 25,
        "the upper roof casts only when visible"
    );

    let cascades = camera_cascades(&view, LIGHT, settings)?.unwrap();
    for split in cascades.iter().take(2).map(|cascade| cascade.far) {
        let at = [8., 0., 12.];
        for step in -5..=5 {
            let depth = split + step as f32 * 0.16;
            let eye = [8., 0.8 * depth, 12. + 0.6 * depth];
            let route = CameraView::look_at(eye, at, 1., CLIP)?;
            draw(&route, &wall, true, false)?;
            let frame = read()?;
            let shadow = sample(&frame, eye, at, [8.27, 0., 12.]);
            let clear = sample(&frame, eye, at, [7.73, 0., 12.]);
            assert!(
                clear > shadow + 25,
                "edge at split {split:.2} step {step}: {clear}, {shadow}"
            );
        }
    }
    if features.contains(wgpu::Features::TIMESTAMP_QUERY) {
        draw(&view, &entire, false, false)?;
        draw(&view, &entire, true, false)?;
        let mut enabled_color = Vec::new();
        let mut disabled_color = Vec::new();
        let mut shadow_time = [Vec::new(), Vec::new(), Vec::new()];
        for _ in 0..9 {
            let enabled = draw(&view, &entire, true, true)?.unwrap().read(&device)?;
            let disabled = draw(&view, &entire, false, true)?.unwrap().read(&device)?;
            assert_eq!(enabled.shadow_passes_ns.len(), 3);
            assert!(disabled.shadow_passes_ns.is_empty());
            enabled_color.push(enabled.color_pass_ns);
            disabled_color.push(disabled.color_pass_ns);
            for (times, ns) in shadow_time.iter_mut().zip(enabled.shadow_passes_ns) {
                times.push(ns);
            }
        }
        let median = |mut samples: Vec<f64>| {
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2] / 1000.
        };
        println!(
            "GPU medians (us): depth {:?}; color with {:.2}; color without {:.2}",
            shadow_time.map(median),
            median(enabled_color),
            median(disabled_color)
        );
    }
    assert!(pollster::block_on(validation.pop()).is_none());
    Ok(())
}

fn sample(pixels: &[[u8; 4]], eye: [f32; 3], at: [f32; 3], point: [f32; 3]) -> u8 {
    let camera = Mat4::perspective_rh(45f32.to_radians(), 1., CLIP[0], CLIP[1])
        * Mat4::look_at_rh(Vec3::from_array(eye), Vec3::from_array(at), Vec3::Y);
    let clip = camera.project_point3(Vec3::from_array(point));
    assert!(
        clip.x.abs() < 1. && clip.y.abs() < 1.,
        "point outside frame: {point:?}"
    );
    let x = ((clip.x + 1.) * 0.5 * SIZE as f32) as usize;
    let y = ((1. - clip.y) * 0.5 * SIZE as f32) as usize;
    pixels[y * SIZE as usize + x][0]
}

fn lot() -> LotSpec {
    LotSpec {
        version: 1,
        size: [28, 28],
        cell_size: 1.,
        terrain: TerrainSpec {
            heights: vec![0.; 29 * 29],
            material: 1,
            layers: Vec::new(),
        },
        materials: vec![MaterialSpec {
            id: 1,
            color: [185, 185, 185, 255],
            texture: None,
        }],
        levels: vec![
            LevelSpec {
                id: 1,
                elevation: 0.,
            },
            LevelSpec {
                id: 2,
                elevation: 3.,
            },
        ],
        rooms: vec![RoomSpec {
            id: 1,
            level: 1,
            bounds: GridRect {
                min: [12, 9],
                max: [16, 15],
            },
        }],
        walls: vec![WallSpec {
            id: 1,
            level: 1,
            room: Some(1),
            from: [12, 9],
            to: [12, 15],
            height: 4.,
            material: 1,
            openings: Vec::new(),
        }],
        floors: Vec::new(),
        roofs: vec![RoofSpec {
            id: 1,
            level: 2,
            bounds: GridRect {
                min: [18, 16],
                max: [20, 19],
            },
            offset: 1.5,
            material: 1,
            shape: RoofShape::Flat,
        }],
        objects: Vec::new(),
    }
}
