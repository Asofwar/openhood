mod support;

use glam::{Quat, Vec3};
use oh_render::{
    preview::{
        wgpu, CameraView, CascadeSettings, FullBrightPart, GammaCurve, GpuMesh, Instance,
        InstanceBatch, InstanceBuffer, PartLighting, PixelLayout, PreparedCube, PreparedTexture,
        PreviewRenderer, RenderTarget, SceneBatches, SceneInstances, SceneLight, SceneProbe,
        SceneRenderer, SkyGradient, StaticBatch, TerrainFog, TerrainPaintLayer, TerrainShadowFrame,
        WorldFarTerrainSource, WorldTerrainChunk, WorldTerrainLightMaps, WorldTerrainNormalMaps,
        WorldTerrainPaint,
    },
    terrain::TerrainGrid,
};

fn solid_texture(side: u32, rgba: [u8; 4]) -> PreparedTexture {
    PreparedTexture {
        size: [side; 2],
        row_pitch: side * 4,
        layout: PixelLayout::Rgba8,
        data: rgba.repeat((side * side) as usize),
    }
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn sky_gradient_matches_view_rays_without_gamma_transfer() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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

    let [width, height] = [81, 51];
    let aspect = width as f32 / height as f32;
    let target = RenderTarget::new(&device, [width, height]);
    let eye = Vec3::new(3., 2., -5.);
    let look_at = Vec3::new(3.6, 2.16, -4.);
    let camera = || CameraView::look_at(eye.to_array(), look_at.to_array(), aspect, [0.1, 100.]);
    let light = SceneLight {
        toward_light: [0., 1., 0.],
        shadows: false,
        timestamps: false,
    };
    let render = |view: &CameraView| {
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            view,
            &SceneBatches::default(),
            light,
        )?;
        support::read_texture(&device, &queue, target.color.texture())
    };
    let default_pixels = render(&camera()?)?;
    assert!(default_pixels
        .iter()
        .all(|&pixel| pixel == [23, 28, 36, 255]));

    let colors = [
        [0.08, 0.20, 0.36],
        [0.86, 0.30, 0.13],
        [0.17, 0.26, 0.72],
        [0.69, 0.81, 0.24],
    ];
    let sky_sun = Vec3::new(0.66, 0.37, -0.32).normalize();
    let gradient = SkyGradient::new(colors, sky_sun.to_array())?;
    let view = camera()?.with_sky_gradient(gradient);
    let pixels = render(&view)?;
    let clipped_pixels = render(&camera()?.with_sky_gradient(gradient.with_minimum_y(0.)?))?;
    let [horizon_dark, horizon_light, zenith_dark, zenith_light] = colors.map(Vec3::from_array);
    let forward = (look_at - eye).normalize();
    let right = forward.cross(Vec3::Y).normalize();
    let up = right.cross(forward);
    let tan_half_vertical_fov = 22.5_f32.to_radians().tan();

    // Both sides of the view at saturated zenith, intermediate altitude, and below the horizon.
    for [x, y] in [[13, 3], [65, 8], [16, 17], [67, 21], [19, 42], [59, 43]] {
        let ndc_x = 2. * (x as f32 + 0.5) / width as f32 - 1.;
        let ndc_y = 1. - 2. * (y as f32 + 0.5) / height as f32;
        let ray =
            (forward + tan_half_vertical_fov * (ndc_x * aspect * right + ndc_y * up)).normalize();
        let sunlight = ((1. + ray.dot(sky_sun)) * 0.5).clamp(0., 1.);
        let altitude = (3. * ray.y).clamp(0., 1.);
        let horizon = horizon_dark.lerp(horizon_light, sunlight);
        let zenith = zenith_dark.lerp(zenith_light, sunlight);
        let expected = horizon.lerp(zenith, altitude).to_array();
        let [r, g, b] = expected.map(|value| (value * 255.).round() as u8);
        let expected = [r, g, b, 255];
        let index = (y * width + x) as usize;
        let actual = pixels[index];
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= 2),
            "sky pixel at ({x}, {y}): expected {expected:?}, got {actual:?}"
        );
        let far_y = eye.y + ray.y * 100. / ray.dot(forward);
        assert_eq!(
            clipped_pixels[index],
            if far_y < 0. {
                default_pixels[index]
            } else {
                actual
            },
            "sky clipping at ({x}, {y}) with far-plane Y={far_y}",
        );
    }
    assert_eq!(render(&camera()?)?, default_pixels);
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("sky gradient GPU validation: {error}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn gamma_blit_transfers_the_sky_and_linear_material_once() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [33; 2]);
    let view = || CameraView::look_at([2., 6., 2.], [2., 0., 2.], 1., [0.1, 100.]);
    let gamma = GammaCurve::new([0.4; 3])?;
    let gradient = SkyGradient::new([[0.20, 0.37, 0.73]; 4], [0., 1., 0.])?;
    let terrain = TerrainGrid::new([1; 2], 4., &[0.; 4])?.mesh(1)?;
    let images = preview.upload_images(&device, &queue, &[solid_texture(1, [64, 128, 192, 255])]);
    let mesh = preview.upload(&device, &terrain, &images, &[Some(0)])?;
    let surface = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &mesh,
            parts: None,
        }],
        objects: None,
    };
    let empty = SceneBatches::default();
    let render_with_light = |camera: &CameraView,
                             scene: &SceneBatches<'_>,
                             toward_light: [f32; 3]|
     -> anyhow::Result<[u8; 4]> {
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            camera,
            scene,
            SceneLight {
                toward_light,
                shadows: false,
                timestamps: false,
            },
        )?;
        Ok(support::read_texture(&device, &queue, target.color.texture())?[16 * 33 + 16])
    };
    let render = |camera: &CameraView, scene: &SceneBatches<'_>| {
        render_with_light(camera, scene, [0., 1., 0.])
    };

    let sky_native = render(
        &view()?.with_sky_gradient(gradient).with_gamma_curve(gamma),
        &empty,
    )?;
    let material_native = render(&view()?.with_gamma_curve(gamma), &surface)?;
    let sky_generic = render(&view()?.with_sky_gradient(gradient), &empty)?;
    let material_generic = render(&view()?, &surface)?;

    let mut tinted = preview.upload(&device, &terrain, &images, &[Some(0)])?;
    preview.set_mesh_fullbright(
        &device,
        &mut tinted,
        &vec![[0.5, 1.0, 0.25]; terrain.vertices.len()],
        &[Some(FullBrightPart {
            tint_scale: [0.5, 0.5, 1.0],
            bloom_factor: 0.0,
            alpha_threshold: None,
        })],
    )?;
    let tinted_surface = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &tinted,
            parts: None,
        }],
        objects: None,
    };
    let raw_view = view()?.with_gamma_curve(gamma);
    let tinted_native = render(&raw_view, &tinted_surface)?;
    assert_eq!(
        render_with_light(&raw_view, &tinted_surface, [0., -1., 0.])?,
        tinted_native,
    );
    // Without the curve the material is as free of the light as with it.
    let tinted_generic = render(&view()?, &tinted_surface)?;
    assert_eq!(
        render_with_light(&view()?, &tinted_surface, [0., -1., 0.])?,
        tinted_generic,
    );
    preview.set_mesh_fullbright(
        &device,
        &mut tinted,
        &[],
        &[Some(FullBrightPart {
            tint_scale: [1.0; 3],
            bloom_factor: 0.0,
            alpha_threshold: None,
        })],
    )?;
    let white_surface = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &tinted,
            parts: None,
        }],
        objects: None,
    };
    assert_eq!(
        render_with_light(&raw_view, &white_surface, [0., -1., 0.])?,
        material_native,
    );
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("GammaBlit GPU validation: {error}");
    }
    // The linear sky and sRGB-decoded diffuse quantize to [51, 94, 186] and
    // [13, 55, 134]. GammaBlit applies x * 1.4 / (x + 0.4) to those bytes.
    for (label, actual, expected) in [
        ("native sky", sky_native, [119, 171, 231, 255]),
        ("native material", material_native, [40, 125, 203, 255]),
        ("native tinted material", tinted_native, [10, 77, 89, 255]),
        ("generic sky", sky_generic, [51, 94, 186, 255]),
        ("generic material", material_generic, [66, 127, 191, 255]),
        // The tint scales the linear color by [0.25, 0.5, 0.25].
        (
            "generic tinted material",
            tinted_generic,
            [35, 93, 101, 255],
        ),
    ] {
        assert!(
            actual[..3]
                .iter()
                .zip(expected)
                .all(|(&actual, expected)| actual.abs_diff(expected) <= 2),
            "{label}: expected {expected:?}, got {actual:?}"
        );
        assert_eq!(actual[3], expected[3], "{label} alpha");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn bloom_spreads_from_sky_onto_opaque_ground() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let [width, height] = [43, 35];
    let target = RenderTarget::new(&device, [width, height]);
    let gamma = GammaCurve::new([0.4; 3])?;
    let view = || {
        let aspect = width as f32 / height as f32;
        Ok::<_, anyhow::Error>(
            CameraView::look_at([2., 7., 2.], [2., 0., 2.], aspect, [0.1, 100.])?
                .with_gamma_curve(gamma),
        )
    };
    let sky = SkyGradient::new([[0.8, 0.6, 0.4]; 4], [0., 1., 0.])?.with_bloom_weight(0.8)?;
    let terrain = TerrainGrid::new([1; 2], 4., &[0.; 4])?.mesh(1)?;
    let images = preview.upload_images(&device, &queue, &[solid_texture(1, [64, 128, 192, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &images, &[Some(0)])?;
    let render = |mesh: &GpuMesh, camera: &CameraView| {
        let scene = SceneBatches {
            surfaces: &[StaticBatch { mesh, parts: None }],
            objects: None,
        };
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            camera,
            &scene,
            SceneLight {
                toward_light: [0., 1., 0.],
                shadows: false,
                timestamps: false,
            },
        )?;
        support::read_texture(&device, &queue, target.color.texture())
    };

    let without_sky = render(&mesh, &view()?)?;
    let without_bloom = render(&mesh, &view()?.with_sky_gradient(sky))?;
    let row_start = (height / 2 * width) as usize;
    let center = row_start + (width / 2) as usize;
    let ground = without_sky[center];
    assert_eq!(without_bloom[center], ground);
    // Find the first ground pixel beside the sky on the unobstructed middle row.
    let edge = (row_start + 1..center)
        .find(|&index| without_bloom[index] == ground && without_bloom[index - 1] != ground)
        .expect("ground next to sky on the middle row");

    for high_resolution in [false, true] {
        assert_eq!(
            render(&mesh, &view()?.with_bloom(high_resolution))?,
            without_sky
        );
        let with_bloom = render(
            &mesh,
            &view()?.with_sky_gradient(sky).with_bloom(high_resolution),
        )?;
        assert!(
            with_bloom[edge][0].saturating_sub(ground[0]) >= 8,
            "bloom should reach the ground edge in mode {high_resolution}: {ground:?} -> {:?}",
            with_bloom[edge]
        );
        assert!(with_bloom
            .iter()
            .zip(&without_bloom)
            .all(|(after, before)| {
                after[3] == 255 && (0..3).all(|channel| after[channel] >= before[channel])
            }));
        assert_eq!(
            render(&mesh, &view()?.with_sky_gradient(sky))?,
            without_bloom
        );
    }

    let bloom_view = view()?.with_bloom(false);
    let lower_alpha =
        preview.upload_images(&device, &queue, &[solid_texture(1, [64, 128, 192, 128])]);
    let mut lower_alpha_mesh = preview.upload(&device, &terrain, &lower_alpha, &[Some(0)])?;
    preview.set_mesh_bloom_factors(&device, &mut mesh, &[Some(1.)])?;
    preview.set_mesh_bloom_factors(&device, &mut lower_alpha_mesh, &[Some(1.)])?;
    assert_eq!(render(&mesh, &view()?)?, without_sky);
    assert_eq!(render(&lower_alpha_mesh, &view()?)?, without_sky);
    let low = render(&lower_alpha_mesh, &bloom_view)?[center];
    let high = render(&mesh, &bloom_view)?[center];
    assert!(
        ground[2] < low[2] && low[2] < high[2],
        "{ground:?} {low:?} {high:?}"
    );
    assert_eq!([low[3], high[3]], [255; 2]);
    preview.set_mesh_bloom_factors(&device, &mut mesh, &[None])?;
    assert_eq!(render(&mesh, &bloom_view)?, without_sky);

    let set_fullbright = |mesh: &mut GpuMesh, alpha_threshold| {
        preview.set_mesh_fullbright(
            &device,
            mesh,
            &[],
            &[Some(FullBrightPart {
                tint_scale: [1.0; 3],
                bloom_factor: 0.5,
                alpha_threshold,
            })],
        )
    };
    set_fullbright(&mut mesh, None)?;
    let ordinary = render(&mesh, &bloom_view)?[center];
    set_fullbright(&mut mesh, Some(1.0))?;
    set_fullbright(&mut lower_alpha_mesh, Some(1.0))?;
    assert_eq!(render(&mesh, &view()?)?[center], ground);
    assert_eq!(
        render(&lower_alpha_mesh, &bloom_view)?[center],
        without_sky[0]
    );
    let tested = render(&mesh, &bloom_view)?[center];
    assert!(tested[2] > ordinary[2], "{ordinary:?} -> {tested:?}");
    assert_eq!(tested[3], 255);
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("bloom GPU validation: {error}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn sky_gradient_uses_the_world_dome_triangle_directions() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [33; 2]);
    let origin = Vec3::new(820., 64., -310.);
    let yaw = 0.63;
    let world_to_lot = Quat::from_rotation_y(-yaw);
    let eye = Vec3::new(-600., 60., -1200.);
    let sun = Vec3::new(0.8, 0.2, 0.45).normalize();
    // Keep altitude and sun heading in separate channels.
    let colors = [[0., 0., 0.3], [0., 1., 0.3], [1., 0., 0.3], [1., 1., 0.3]];
    let gradient = SkyGradient::new(colors, (world_to_lot * sun).to_array())?
        .with_world_dome(origin.to_array(), yaw)?;
    let light = SceneLight {
        shadows: false,
        ..Default::default()
    };
    let to_local = |world: Vec3| (world_to_lot * (world - origin)).to_array();
    let expected_color = |direction: Vec3| {
        let altitude = (3. * direction.y).clamp(0., 1.);
        let heading = (0.5 + 0.5 * direction.dot(sun)).clamp(0., 1.);
        [altitude, heading, 0.3, 1.].map(|value| (value * 255.).round() as u8)
    };
    // The dome stands round the camera, and its colors go by the direction from
    // the middle of the world.
    let dome_vertex = |u: f32, v: f32| (eye + 2400. * Vec3::new(-u, v, 1.)).normalize();

    // Both view-center rays hit the same +Z cell at points on opposite sides
    // of its diagonal. Interpolate the three authored directions in each triangle.
    for [u, v] in [[0.77, 0.22], [0.73, 0.29]] {
        let hit = eye + 2400. * Vec3::new(-u, v, 1.);
        let x = (u - 0.5) * 2.;
        let y = v * 2.;
        let diagonal = x + y - 1.;
        let direction = if diagonal < 0. {
            dome_vertex(0.5, 0.) * -diagonal + dome_vertex(1., 0.) * x + dome_vertex(0.5, 0.5) * y
        } else {
            dome_vertex(1., 0.5) * diagonal
                + dome_vertex(1., 0.) * (1. - y)
                + dome_vertex(0.5, 0.5) * (1. - x)
        }
        .normalize();
        let expected = expected_color(direction);
        let undiscretized = expected_color(hit.normalize());
        let camera_ray = expected_color((hit - eye).normalize());
        assert!(expected[0].abs_diff(undiscretized[0]) > 5);
        assert!(expected[0].abs_diff(camera_ray[0]) > 5);

        let camera = CameraView::look_at(to_local(eye), to_local(hit), 1., [0.25, 6000.])?
            .with_sky_gradient(gradient);
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            &camera,
            &SceneBatches::default(),
            light,
        )?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        let actual = pixels[16 * 33 + 16];
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= 2),
            "sky at world face coordinate ({u}, {v}): expected {expected:?}, got {actual:?}"
        );
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("world dome sky GPU validation: {error}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn terrain_fog_blends_vertex_weights_after_paint_and_before_gamma() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [33; 2]);
    let terrain = TerrainGrid::new([1; 2], 4.0, &[0.0; 4])?.mesh(1)?;
    let fallback = preview.upload_images(&device, &queue, &[solid_texture(1, [255, 0, 255, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &fallback, &[Some(0)])?;
    let world = WorldTerrainPaint {
        origin: [64.; 2],
        axes: [[1., 0.], [0., 1.]],
        detail: 1.,
        colors: &[vec![solid_texture(2, [0, 0, 255, 255])]],
        chunks: &[WorldTerrainChunk {
            origin: [0; 2],
            layers: &[0],
            masks: &[],
        }],
    };
    let gpu = (&device, &queue);
    let budget = 2 * 1024 * 1024;
    preview.set_world_terrain_paint(gpu, &mut mesh, &[], [0; 2], &world, budget)?;

    let view = || CameraView::look_at([2., 6., 2.], [2., 0., 2.], 1., [0.1, 100.]);
    let fog = TerrainFog::new([0., 10., 2.], [1., 0., 0.])?;
    let fogged = view()?.with_terrain_fog(fog);
    let render = |mesh: &GpuMesh, camera: &CameraView| -> anyhow::Result<[u8; 4]> {
        renderer.draw(
            gpu,
            &preview,
            &target,
            camera,
            &SceneBatches {
                surfaces: &[StaticBatch { mesh, parts: None }],
                objects: None,
            },
            SceneLight {
                toward_light: [0., 1., 0.],
                shadows: false,
                timestamps: false,
            },
        )?;
        Ok(support::read_texture(&device, &queue, target.color.texture())?[16 * 33 + 16])
    };
    // All four vertices are sqrt(44) from the eye, so they each contribute 0.44 fog.
    let encode = |linear: f32| (linear.powf(1. / 2.2) * 255.).round() as u8;
    let check = |pixel: [u8; 4], expected: [u8; 4]| {
        assert!(
            pixel
                .into_iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= 2),
            "expected {expected:?}, got {pixel:?}"
        );
    };
    check(
        render(&mesh, &fogged)?,
        [encode(0.44), 0, encode(0.56), 255],
    );
    // Signed depth 0.5 blends the two fog colors equally and adds 0.02 of the remaining opacity.
    let submerged = view()?.with_terrain_fog(fog.with_underwater(1., 0.5, 0.04, [0., 1., 0.])?);
    check(
        render(&mesh, &submerged)?,
        [encode(0.2256), encode(0.2256), encode(0.5488), 255],
    );
    let no_water_tint = view()?.with_terrain_fog(fog.above_water_only(1.)?);
    assert_eq!(render(&mesh, &no_water_tint)?, [0, 0, 255, 255]);
    let above_shore = view()?.with_terrain_fog(fog.above_water_only(-1.)?);
    assert_eq!(render(&mesh, &above_shore)?, render(&mesh, &fogged)?);

    // The center ray hits the sloped surface at sea level. Clamping signed depth
    // at the vertices would leave a visible underwater tint at that pixel.
    let shore = TerrainGrid::new([1; 2], 4., &[-1., 1., -1., 1.])?.mesh(1)?;
    let mut shore = preview.upload(&device, &shore, &fallback, &[Some(0)])?;
    preview.set_world_terrain_paint(gpu, &mut shore, &[], [0; 2], &world, budget)?;
    let waterline = view()?.with_terrain_fog(fog.with_underwater(0., 0.5, 0.04, [0., 1., 0.])?);
    check(render(&shore, &waterline)?, render(&shore, &fogged)?);
    assert_eq!(render(&mesh, &view()?)?, [0, 0, 255, 255]);

    preview.set_world_terrain_paint(
        gpu,
        &mut mesh,
        &[TerrainPaintLayer {
            mips: &[solid_texture(1, [0, 255, 0, 255])],
            coverage: &[255],
        }],
        [1; 2],
        &world,
        budget,
    )?;
    check(
        render(&mesh, &fogged)?,
        [encode(0.44), encode(0.56), 0, 255],
    );

    let mut baked = preview.upload(&device, &terrain, &fallback, &[Some(0)])?;
    assert_eq!(render(&baked, &fogged)?, [255, 0, 255, 255]);
    baked.mark_as_terrain();
    check(render(&baked, &fogged)?, [255, 0, encode(0.56), 255]);
    assert_eq!(render(&baked, &view()?)?, [255, 0, 255, 255]);
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("terrain fog GPU validation: {error}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn live_lot_paint_selects_authored_mips_from_screen_footprint() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let base = preview.upload_images(&device, &queue, &[solid_texture(1, [0, 255, 0, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &base, &[Some(0)])?;

    let mips: Vec<_> = (0..=8)
        .map(|level| {
            let rgba = match level {
                0 => [255, 0, 0, 255],
                4 | 5 => [0, 0, 255, 255],
                _ => [0, 255, 0, 255],
            };
            solid_texture(256 >> level, rgba)
        })
        .collect();
    let mut coverage = [0; 33 * 33];
    for row in coverage.as_chunks_mut::<33>().0.iter_mut().skip(12).take(9) {
        row[12..21].fill(255);
    }
    preview.set_terrain_paint(
        (&device, &queue),
        &mut mesh,
        &[TerrainPaintLayer {
            mips: &mips,
            coverage: &coverage,
        }],
        [33; 2],
        2 * 1024 * 1024,
    )?;

    let scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &mesh,
            parts: None,
        }],
        objects: None,
    };
    let light = SceneLight {
        toward_light: [0.0, 1.0, 0.0],
        shadows: false,
        timestamps: false,
    };
    let render_center = |height| -> anyhow::Result<[u8; 4]> {
        let camera = CameraView::look_at([4.0, height, 4.0], [4.0, 0.0, 4.0], 1.0, [0.1, 100.0])?;
        renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        Ok(pixels[48 * 97 + 48])
    };

    // Both cameras sample the same painted patch. Its footprint is smaller than
    // a base texel nearby and lies between mips 4 and 5 from far away.
    let near = render_center(1.0)?;
    let far = render_center(80.0)?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("lot paint GPU validation: {error}");
    }
    assert!(
        near[0] > 192 && near[1] < 64 && near[2] < 64,
        "near view should be red from the base mip, got {near:?}"
    );
    assert!(
        far[2] > 192 && far[0] < 64 && far[1] < 64,
        "far view should be blue from mip 4 or 5, got {far:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn live_world_paint_selects_authored_mips_and_blends_the_matching_chunk() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let fallback = preview.upload_images(&device, &queue, &[solid_texture(1, [255, 0, 255, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &fallback, &[Some(0)])?;

    let colors = [
        (0..=8)
            .map(|level| {
                let rgba = match level {
                    0 => [255, 0, 0, 255],
                    4 | 5 => [0, 0, 255, 255],
                    _ => [0, 255, 0, 255],
                };
                solid_texture(256 >> level, rgba)
            })
            .collect(),
        (0..=8)
            .map(|level| solid_texture(256 >> level, [0, 255, 0, 95]))
            .collect(),
    ];
    let left_mask = [[0, 128, 128, 128].repeat(256 * 256)];
    let right_mask = [[0, (-40_i8) as u8, 128, 128].repeat(256 * 256)];
    let world = WorldTerrainPaint {
        origin: [252.0, 16.0],
        axes: [[1.0, 0.0], [0.0, 1.0]],
        detail: 1.0,
        colors: &colors,
        chunks: &[
            WorldTerrainChunk {
                origin: [0, 0],
                layers: &[0, 1],
                masks: &left_mask,
            },
            WorldTerrainChunk {
                origin: [256, 0],
                layers: &[0, 1],
                masks: &right_mask,
            },
        ],
    };
    preview.set_world_terrain_paint(
        (&device, &queue),
        &mut mesh,
        &[],
        [0; 2],
        &world,
        4 * 1024 * 1024,
    )?;

    let light = SceneLight {
        toward_light: [0.0, 1.0, 0.0],
        shadows: false,
        timestamps: false,
    };
    let render_center = |mesh: &GpuMesh, x, height| -> anyhow::Result<[u8; 4]> {
        let scene = SceneBatches {
            surfaces: &[StaticBatch { mesh, parts: None }],
            objects: None,
        };
        let camera = CameraView::look_at([x, height, 4.0], [x, 0.0, 4.0], 1.0, [0.1, 100.0])?;
        renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        Ok(pixels[48 * 97 + 48])
    };

    let near = render_center(&mesh, 2.0, 1.0)?;
    let far = render_center(&mesh, 2.0, 80.0)?;
    let adjacent = render_center(&mesh, 6.0, 1.0)?;

    // The second local mask covers both the first paint group and the blue world mip.
    // The weights in a group add together. Local color alpha does not enter this blend.
    let red = [solid_texture(1, [255, 0, 0, 0])];
    let green = [solid_texture(1, [0, 255, 0, 0])];
    let weights = [[128], [0], [0], [0], [64], [32]];
    let layers: [_; 6] = std::array::from_fn(|i| TerrainPaintLayer {
        mips: if i == 4 { &green } else { &red },
        coverage: &weights[i],
    });
    preview.set_world_terrain_paint(
        (&device, &queue),
        &mut mesh,
        &layers,
        [1; 2],
        &world,
        4 * 1024 * 1024,
    )?;
    let painted = render_center(&mesh, 2.0, 80.0)?;
    let remaining = 1.0 - 96.0 / 255.0;
    let expected = [
        128.0 / 255.0 * remaining + 32.0 / 255.0,
        64.0 / 255.0,
        (1.0 - 128.0 / 255.0) * remaining,
    ]
    .map(|linear: f32| (linear.powf(1. / 2.2) * 255.).round() as u8);
    assert!(
        painted
            .into_iter()
            .zip(expected)
            .all(|(actual, value)| actual.abs_diff(value) <= 2),
        "expected two local groups over blue {expected:?}, got {painted:?}"
    );
    // Other local layers go over the same world, and so does none.
    let paint = mesh.terrain_paint().expect("the mesh has paint");
    for (layers, expected) in [(&layers[4..5], [0, 137, 224, 255]), (&[], far)] {
        let paint = preview.repaint_terrain((&device, &queue), &paint, layers, [1; 2])?;
        mesh.replace_terrain_paint(paint);
        let repainted = render_center(&mesh, 2.0, 80.0)?;
        assert!(
            (repainted.into_iter().zip(expected)).all(|(a, b)| a.abs_diff(b) <= 2),
            "expected {expected:?} after a new stroke, got {repainted:?}"
        );
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("world paint GPU validation: {error}");
    }
    assert!(
        near[0] > 192 && near[1] < 64 && near[2] < 64,
        "near view should sample the red base mip in the left chunk, got {near:?}"
    );
    assert!(
        far[2] > 192 && far[0] < 64 && far[1] < 64,
        "far view should sample the blue authored mips in the same chunk, got {far:?}"
    );
    // The right chunk uses 4 * (95/255 - 40/127), or about 23% green in linear space.
    assert!(
        adjacent[0] > 160 && (80..175).contains(&adjacent[1]) && adjacent[2] < 64,
        "right chunk should partially blend green using signed mask and diffuse alpha, got {adjacent:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn live_world_composite_samples_authored_mips_in_chunk_coordinates() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 64.0, &[0.0; 4])?.mesh(1)?;
    let fallback = preview.upload_images(&device, &queue, &[solid_texture(1, [255, 0, 255, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &fallback, &[Some(0)])?;

    let mut left_base = solid_texture(256, [0, 255, 0, 255]);
    for row in left_base.data.as_chunks_mut::<{ 256 * 4 }>().0 {
        for texel in row[192 * 4..].as_chunks_mut::<4>().0 {
            *texel = [255, 0, 0, 255];
        }
    }
    let colors = [
        vec![
            left_base,
            solid_texture(128, [0, 255, 0, 255]),
            solid_texture(64, [0, 0, 255, 255]),
        ],
        (0..=2)
            .map(|level| solid_texture(256 >> level, [255, 255, 0, 255]))
            .collect(),
    ];
    let world = WorldTerrainPaint {
        origin: [224.0, 70.0],
        axes: [[1.0, 0.0], [0.0, 1.0]],
        detail: 1.0,
        colors: &colors,
        chunks: &[
            WorldTerrainChunk {
                origin: [256, 0],
                layers: &[1],
                masks: &[],
            },
            WorldTerrainChunk {
                origin: [0, 0],
                layers: &[0],
                masks: &[],
            },
        ],
    };
    preview.set_world_terrain_paint(
        (&device, &queue),
        &mut mesh,
        &[],
        [0; 2],
        &world,
        2 * 1024 * 1024,
    )?;

    let scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &mesh,
            parts: None,
        }],
        objects: None,
    };
    let light = SceneLight {
        toward_light: [0.0, 1.0, 0.0],
        shadows: false,
        timestamps: false,
    };
    let render_center = |x, height| -> anyhow::Result<[u8; 4]> {
        let camera = CameraView::look_at([x, height, 32.0], [x, 0.0, 32.0], 1.0, [0.1, 1000.0])?;
        renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        Ok(pixels[48 * 97 + 48])
    };

    // World X 234.25 gives U > .75 within the left chunk and U < .5 with repeating /8 UVs.
    let near = render_center(10.25, 1.0)?;
    let edge = render_center(31.8, 1.0)?;
    let fractional = render_center(10.25, 280.0)?;
    let far = render_center(10.25, 650.0)?;
    let adjacent = render_center(48.0, 1.0)?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("world composite GPU validation: {error}");
    }
    assert!(
        near[0] > 192 && near[1] < 64 && near[2] < 64,
        "near view should sample the red band within the native left chunk, got {near:?}"
    );
    assert!(
        edge[0] > 192 && edge[1] < 64 && edge[2] < 64,
        "chunk edge must clamp to the red texel instead of wrapping, got {edge:?}"
    );
    assert!(
        fractional[1] > 192 && fractional[0] < 64 && fractional[2] < 64,
        "fractional LOD should choose the green mip without blending blue, got {fractional:?}"
    );
    assert!(
        far[2] > 192 && far[0] < 64 && far[1] < 64,
        "far view should sample the blue final authored mip in the same chunk, got {far:?}"
    );
    assert!(
        adjacent[0] > 192 && adjacent[1] > 192 && adjacent[2] < 64,
        "view across the boundary should sample the yellow right chunk, got {adjacent:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn world_terrain_selects_near_and_far_per_chunk() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let base = preview.upload_images(&device, &queue, &[solid_texture(1, [255, 0, 255, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &base, &[Some(0)])?;

    let near_colors = [[255, 0, 0, 255], [0, 255, 0, 255]].map(|color| {
        [4, 2, 1]
            .into_iter()
            .map(|side| solid_texture(side, color))
            .collect()
    });
    let far_colors =
        [[0, 0, 255, 255], [255, 255, 0, 255]].map(|color| vec![solid_texture(2, color)]);
    let masks = [[0, 128, 128, 128].repeat(256 * 256)];
    let origin = [252.0, 16.0];
    let axes = [[1.0, 0.0], [0.0, 1.0]];
    let near = WorldTerrainPaint {
        origin,
        axes,
        detail: 1.0,
        colors: &near_colors,
        chunks: &[
            WorldTerrainChunk {
                origin: [0, 0],
                layers: &[0],
                masks: &masks,
            },
            WorldTerrainChunk {
                origin: [256, 0],
                layers: &[1],
                masks: &masks,
            },
        ],
    };
    let far = WorldTerrainPaint {
        origin,
        axes,
        detail: 1.0,
        colors: &far_colors,
        chunks: &[
            WorldTerrainChunk {
                origin: [256, 0],
                layers: &[1],
                masks: &[],
            },
            WorldTerrainChunk {
                origin: [0, 0],
                layers: &[0],
                masks: &[],
            },
        ],
    };
    preview.set_world_terrain_lod_paint(
        (&device, &queue),
        &mut mesh,
        &[],
        [0; 2],
        (&near, &far),
        2 * 1024 * 1024,
    )?;

    let light = SceneLight {
        toward_light: [0.0, 1.0, 0.0],
        shadows: false,
        timestamps: false,
    };
    let mut pixels_by_mask = [[[0; 4]; 2]; 2];
    for (near_mask, pixels) in [0b01, 0b10].into_iter().zip(&mut pixels_by_mask) {
        mesh.set_world_terrain_near_chunks(&queue, near_mask);
        let scene = SceneBatches {
            surfaces: &[StaticBatch {
                mesh: &mesh,
                parts: None,
            }],
            objects: None,
        };
        for (x, center) in [2.0, 6.0].into_iter().zip(pixels) {
            let camera = CameraView::look_at([x, 1.0, 4.0], [x, 0.0, 4.0], 1.0, [0.1, 100.0])?;
            renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
            let pixels = support::read_texture(&device, &queue, target.color.texture())?;
            *center = pixels[48 * 97 + 48];
        }
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("world terrain LOD GPU validation: {error}");
    }
    let colors = pixels_by_mask.map(|pair| pair.map(|[r, g, b, _]| [r > 192, g > 192, b > 192]));
    assert_eq!(
        colors,
        [
            [[true, false, false], [true, true, false]],
            [[false, false, true], [false, true, false]],
        ],
        "expected near red and far yellow, then far blue and near green, got {pixels_by_mask:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn lamps_light_the_near_ground_at_night_as_they_light_the_far_one() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);

    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let base = preview.upload_images(&device, &queue, &[solid_texture(1, [255, 0, 255, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &base, &[Some(0)])?;

    let gray = [128, 128, 128, 255];
    let near_colors = [[4, 2, 1].map(|side| solid_texture(side, gray)).to_vec()];
    let masks = [[0, 128, 128, 128].repeat(256 * 256)];
    let paint = |colors, masks| WorldTerrainPaint {
        origin: [64.0; 2],
        axes: [[1.0, 0.0], [0.0, 1.0]],
        detail: 1.0,
        colors,
        chunks: masks,
    };
    let near_chunks = [WorldTerrainChunk {
        origin: [0, 0],
        layers: &[0],
        masks: &masks,
    }];
    let far_chunks = [WorldTerrainChunk {
        origin: [0, 0],
        layers: &[0],
        masks: &[],
    }];
    let far_colors = [vec![solid_texture(2, gray)]];
    let lights = WorldTerrainLightMaps {
        radius: 10.0,
        colors: &[vec![solid_texture(2, [0, 0, 0, 255])]],
        origins: &[[0, 0]],
    };
    preview.set_world_terrain_sources(
        (&device, &queue),
        &mut mesh,
        &[],
        [0; 2],
        (
            &paint(&near_colors, &near_chunks),
            Some(&paint(&far_colors, &far_chunks)),
            Some(&lights),
        ),
        2 * 1024 * 1024,
    )?;

    let center = |mesh: &_, glow| -> anyhow::Result<[u8; 4]> {
        let camera = CameraView::look_at([4.0, 2.0, 4.0], [4.0, 0.0, 4.0], 1.0, [0.1, 100.0])?
            .with_night_glow(glow);
        let scene = SceneBatches {
            surfaces: &[StaticBatch { mesh, parts: None }],
            objects: None,
        };
        let light = SceneLight {
            toward_light: [0.0, 1.0, 0.0],
            shadows: false,
            timestamps: false,
        };
        renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        Ok(pixels[48 * 97 + 48])
    };
    mesh.set_world_terrain_near_chunks(&queue, 1);
    let dark = center(&mesh, 1.0)?;
    let lamp = [solid_texture(2, [0, 100, 0, 255])];
    mesh.update_world_light_map(&queue, 0, &lamp)?;
    let near = center(&mesh, 1.0)?;
    let day = center(&mesh, 0.0)?;
    mesh.set_world_terrain_near_chunks(&queue, 0);
    let far = center(&mesh, 1.0)?;
    assert!(mesh.update_world_light_map(&queue, 1, &lamp).is_err());
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("lamp light GPU validation: {error}");
    }
    assert!(near[1] > dark[1] + 10, "lit {near:?}, unlit {dark:?}");
    assert_eq!([near[0], near[2]], [dark[0], dark[2]]);
    assert_eq!(day, dark, "no lamp shows by day");
    assert_eq!(far, near);
    Ok(())
}

/// The light map of the world lights a street at night as it lights the ground,
/// from the paint of the lot and from the atlas of the distant land.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn lamps_light_a_street_at_night() -> anyhow::Result<()> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    if cfg!(windows) {
        descriptor.backends = wgpu::Backends::DX12;
    }
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let gpu = (&device, &queue);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, [97; 2]);
    let plane = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let gray = solid_texture(1, [128, 128, 128, 255]);
    let base = preview.upload_images(&device, &queue, &[gray]);
    let upload = || preview.upload(&device, &plane, &base, &[Some(0)]);
    let (mut ground, mut street, mut far) = (upload()?, upload()?, upload()?);

    // The ground under the street has a color of its own, which must not show.
    let colors = [vec![solid_texture(2, [255, 0, 255, 255])]];
    let source = WorldTerrainPaint {
        origin: [64.0; 2],
        axes: [[1.0, 0.0], [0.0, 1.0]],
        detail: 1.0,
        colors: &colors,
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &[],
        }],
    };
    let budget = 2 * 1024 * 1024;
    let maps = |color| [vec![solid_texture(2, color)]];
    let (black, green) = (maps([0, 0, 0, 255]), maps([0, 100, 0, 255]));
    let lights = |colors| WorldTerrainLightMaps {
        radius: 10.0,
        colors,
        origins: &[[0, 0]],
    };
    assert!(!street.light_street_by(&ground), "no paint yet");
    preview.set_world_terrain_sources(
        gpu,
        &mut ground,
        &[],
        [0; 2],
        (&source, None, Some(&lights(&black))),
        budget,
    )?;
    let atlas = preview.upload_world_far_atlas(
        gpu,
        &WorldFarTerrainSource {
            origin: source.origin,
            axes: source.axes,
            origins: &[[0, 0]],
            colors: &colors,
            light_maps: Some(lights(&green)),
            normal_maps: None,
        },
        budget,
    )?;

    let center = |mesh: &_, glow| -> anyhow::Result<[u8; 4]> {
        let camera = CameraView::look_at([4.0, 2.0, 4.0], [4.0, 0.0, 4.0], 1.0, [0.1, 100.0])?
            .with_night_glow(glow);
        let scene = SceneBatches {
            surfaces: &[StaticBatch { mesh, parts: None }],
            objects: None,
        };
        let light = SceneLight {
            toward_light: [0.0, 1.0, 0.0],
            shadows: false,
            timestamps: false,
        };
        renderer.draw(gpu, &preview, &target, &camera, &scene, light)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        Ok(pixels[48 * 97 + 48])
    };
    let plain = center(&street, 1.0)?;
    assert!(street.light_street_by(&ground));
    let dark = center(&street, 1.0)?;
    // A lamp drawn into the map of the ground reaches the street too.
    ground.update_world_light_map(&queue, 0, &green[0])?;
    let lit = center(&street, 1.0)?;
    let day = center(&street, 0.0)?;
    assert!(preview.light_street_by_far_tile(&device, &mut far, &atlas, [0, 0])?);
    let distant = center(&far, 1.0)?;
    assert!(!preview.light_street_by_far_tile(&device, &mut far, &atlas, [256, 0])?);
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("street light GPU validation: {error}");
    }
    assert_eq!(dark, plain, "the street keeps its own color");
    assert!(lit[1] > dark[1] + 10, "lit {lit:?}, unlit {dark:?}");
    assert_eq!([lit[0], lit[2]], [dark[0], dark[2]]);
    assert_eq!(day, dark, "no lamp shows by day");
    assert_eq!(distant, lit);
    Ok(())
}

/// A light map of the world lights the picture of a tree that stands on its chunk,
/// and no other model of the same draw.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn lamps_light_the_picture_of_a_tree_at_night() -> anyhow::Result<()> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    if cfg!(windows) {
        descriptor.backends = wgpu::Backends::DX12;
    }
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let gpu = (&device, &queue);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, [97; 2]);
    let plane = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let gray = solid_texture(1, [128, 128, 128, 255]);
    let base = preview.upload_images(&device, &queue, &[gray]);
    let mesh = preview.upload(&device, &plane, &base, &[Some(0)])?;

    // The lot begins 6 m before the edge between the first two chunks.
    let solid = |color| vec![solid_texture(2, color)];
    let colors = [(); 3].map(|()| solid([255, 0, 255, 255]));
    let map = preview.upload_world_far_atlas(
        gpu,
        &WorldFarTerrainSource {
            origin: [250.0, 64.0],
            axes: [[1.0, 0.0], [0.0, 1.0]],
            origins: &[[0, 0], [256, 0], [512, 0]],
            colors: &colors,
            light_maps: Some(WorldTerrainLightMaps {
                radius: 10.0,
                colors: &[solid([0, 0, 100, 255]), solid([0, 100, 0, 255])],
                origins: &[[256, 0], [0, 0]],
            }),
            normal_maps: None,
        },
        2 * 1024 * 1024,
    )?;
    let map = preview.lamp_map(&device, &map)?.expect("two light maps");
    let tile = |x| map.tiles().at([x, 0.0]);
    assert!(tile(300.0).is_none(), "the third chunk has no light map");
    let mut buffer = InstanceBuffer::new_with_billboards(&device, 1)?;
    let mut center = |map: Option<_>, instance: Instance, glow, opacity| {
        buffer.set_lamp_map(map);
        let camera = CameraView::look_at([4.0, 2.0, 4.0], [4.0, 0.0, 4.0], 1.0, [0.1, 100.0])?
            .with_night_glow(glow);
        let scene = SceneBatches {
            surfaces: &[],
            objects: Some(SceneInstances {
                buffer: &buffer,
                transforms: &[instance],
                batches: &[InstanceBatch {
                    mesh: &mesh,
                    instances: 0..1,
                    opacity,
                }],
                individual_draws: false,
            }),
        };
        let light = SceneLight {
            toward_light: [0.0, 1.0, 0.0],
            shadows: false,
            timestamps: false,
        };
        renderer.draw(gpu, &preview, &target, &camera, &scene, light)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        anyhow::Ok(pixels[48 * 97 + 48])
    };
    let plain = Instance::new([0.0; 3], 1.0, 0.0);
    let unit = [0.0, 0.0, 1.0, 1.0];
    let tree = plain.with_billboard_frames(unit, unit, 0.0, 0.3);
    let first = tree.with_lamp_tile(tile(0.0).expect("the first chunk"));
    let second = tree.with_lamp_tile(tile(8.0).expect("the second chunk"));
    let map = || Some(map.clone());
    let dark = center(None, tree, 1.0, 1.0)?;
    let green = center(map(), first, 1.0, 1.0)?;
    let blue = center(map(), second, 1.0, 1.0)?;
    let day = center(map(), first, 0.0, 1.0)?;
    let unlit = center(map(), tree, 1.0, 1.0)?;
    let model = center(map(), plain, 1.0, 1.0)?;
    let fading_dark = center(None, tree, 1.0, 0.5)?;
    let fading = center(map(), first, 1.0, 0.5)?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("tree light GPU validation: {error}");
    }
    assert!(green[1] > dark[1] + 10, "lit {green:?}, unlit {dark:?}");
    assert_eq!([green[0], green[2]], [dark[0], dark[2]]);
    assert!(blue[2] > dark[2] + 10, "lit {blue:?}, unlit {dark:?}");
    assert_eq!(blue[..2], dark[..2], "the chunk of the root lights it all");
    assert_eq!(day, dark, "no lamp shows by day");
    assert_eq!(unlit, dark, "a tree off the maps");
    assert_eq!(model, dark, "an ordinary model takes no light map");
    assert!(fading[1] > fading_dark[1] + 5, "{fading:?} {fading_dark:?}");
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn far_world_normal_map_lights_only_unpainted_far_terrain() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let gpu = (&device, &queue);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let diffuse = [192, 192, 192, 255];
    let base = preview.upload_images(&device, &queue, &[solid_texture(1, diffuse)]);
    let mut mesh = preview.upload(&device, &terrain, &base, &[Some(0)])?;

    let colors = [vec![solid_texture(2, diffuse), solid_texture(1, diffuse)]];
    let world_masks = [[0, 128, 128, 128].repeat(256 * 256)];
    let near = WorldTerrainPaint {
        origin: [64., 64.],
        axes: [[1., 0.], [0., 1.]],
        detail: 1.,
        colors: &colors,
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &world_masks,
        }],
    };
    let far = WorldTerrainPaint {
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &[],
        }],
        ..near
    };
    let mut coverage = [0; 33 * 33];
    for row in coverage.as_chunks_mut::<33>().0 {
        row[17..].fill(255);
    }
    let layers = [TerrainPaintLayer {
        mips: &colors[0],
        coverage: &coverage,
    }];
    let camera = CameraView::look_at([4., 8., 4.], [4., 0., 4.], 1.0, [0.1, 100.])?;
    let mut render = |normal: Option<[u8; 4]>,
                      toward_light,
                      probe: Option<&SceneProbe>|
     -> anyhow::Result<[[[u8; 4]; 2]; 2]> {
        let maps = normal.map(|rgba| [vec![solid_texture(2, rgba)]]);
        let normals = maps.as_ref().map(|normals| WorldTerrainNormalMaps {
            normals,
            origins: &[[0, 0]],
        });
        preview.set_world_terrain_paint_with_maps(
            gpu,
            &mut mesh,
            &layers,
            [33; 2],
            (&near, Some(&far), None, normals.as_ref()),
            2 * 1024 * 1024,
        )?;
        let mut samples = [[[0; 4]; 2]; 2];
        for (mask, sample) in [0, 1].into_iter().zip(&mut samples) {
            mesh.set_world_terrain_near_chunks(&queue, mask);
            let scene = SceneBatches {
                surfaces: &[StaticBatch {
                    mesh: &mesh,
                    parts: None,
                }],
                objects: None,
            };
            let light = SceneLight {
                toward_light,
                shadows: false,
                timestamps: false,
            };
            renderer.draw_with_probe(
                gpu,
                &preview,
                &target,
                (&camera, 0., probe),
                &scene,
                light,
            )?;
            let pixels = support::read_texture(&device, &queue, target.color.texture())?;
            // With +Z up, the right pixel has smaller local X and no lot paint.
            *sample = [pixels[48 * 97 + 80], pixels[48 * 97 + 16]];
        }
        Ok(samples)
    };
    let flat = [32, 128, 217, 128];
    for (tilted, light) in [
        ([32, 128, 217, 230], [1., 0., 0.]),
        ([32, 230, 217, 128], [0., 0., 1.]),
    ] {
        let [[flat_far, flat_paint], flat_near] = render(Some(flat), light, None)?;
        let [[tilted_far, tilted_paint], tilted_near] = render(Some(tilted), light, None)?;
        assert!(
            tilted_far[0] > flat_far[0].saturating_add(35),
            "normal {tilted:?} should turn toward {light:?}, got {flat_far:?} and {tilted_far:?}"
        );
        assert_eq!(
            flat_paint, tilted_paint,
            "local paint must ignore the normal map"
        );
        assert_eq!(
            flat_near, tilted_near,
            "near terrain must ignore the normal map"
        );
        assert_eq!(flat_paint, flat_near[1]);
        for pixel in [flat_far, tilted_far, flat_paint, flat_near[0]] {
            assert_eq!(pixel, [pixel[0], pixel[0], pixel[0], 255]);
        }
    }

    let mut probe = SceneProbe::new(&device, &preview, 16)?;
    probe.configure_exterior_diffuse(
        [[0.; 3]; 2],
        PreparedCube {
            faces: std::array::from_fn(|_| vec![solid_texture(1, [255, 0, 0, 255])]),
        },
    )?;
    probe.prepare_diffuse_fallback(gpu)?;
    let light = [-1., 0., 0.];
    let [[unprobed_far, unprobed_paint], _] = render(Some(flat), light, None)?;
    let [[probed_far, probed_paint], probed_near] = render(Some(flat), light, Some(&probe))?;
    assert!(
        probed_far[0] > unprobed_far[0].saturating_add(35)
            && probed_far[1] < 24
            && probed_far[2] < 24
            && probed_far[3] == 255,
        "mapped far terrain should pick up red diffuse probe light, got {probed_far:?}"
    );
    // The main pass lights local paint and near terrain with the exterior probe along the
    // geometric normal, so the normal map still reaches only the unpainted far terrain.
    let [[_, tilted_paint], tilted_near] = render(Some([32, 128, 217, 230]), light, Some(&probe))?;
    assert_eq!(
        (probed_paint, probed_near),
        (tilted_paint, tilted_near),
        "local paint and near terrain must ignore the normal map under the probe"
    );
    assert_eq!(probed_paint, probed_near[1]);
    for pixel in [probed_paint, probed_near[0]] {
        assert!(
            pixel[0] > unprobed_paint[0].saturating_add(35)
                && pixel[1] < 24
                && pixel[2] < 24
                && pixel[3] == 255,
            "geometric-normal terrain should pick up red diffuse probe light, got {pixel:?}"
        );
    }
    let [[unmapped_far, unmapped_paint], unmapped_near] = render(None, light, Some(&probe))?;
    assert_eq!(
        (unmapped_far, unmapped_paint, unmapped_near),
        (probed_near[0], probed_paint, probed_near),
        "terrain without a mapped normal should take the probe along its geometric normal"
    );
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("far world normal map and exterior probe GPU validation: {error}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn near_world_normal_map_lights_the_land_but_not_the_lot() -> anyhow::Result<()> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let gpu = (&device, &queue);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [33; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let gray = [192, 192, 192, 255];
    let base = preview.upload_images(&device, &queue, &[solid_texture(1, gray)]);
    let colors = [vec![solid_texture(2, gray), solid_texture(1, gray)]];
    let masks = [[0, 128, 128, 128].repeat(256 * 256)];
    let world = WorldTerrainPaint {
        origin: [64., 64.],
        axes: [[1., 0.], [0., 1.]],
        detail: 1.,
        colors: &colors,
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &masks,
        }],
    };
    let far = WorldTerrainPaint {
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &[],
        }],
        ..world
    };
    // No coverage: the lot has a local layer and still shows the world ground.
    let painted = [TerrainPaintLayer {
        mips: &colors[0],
        coverage: &[0; 4],
    }];
    let camera = CameraView::look_at([4., 8., 4.], [4., 0., 4.], 1.0, [0.1, 100.])?;
    let draw = |mesh: &GpuMesh| -> anyhow::Result<[u8; 4]> {
        let scene = SceneBatches {
            surfaces: &[StaticBatch { mesh, parts: None }],
            objects: None,
        };
        let light = SceneLight {
            toward_light: [1., 0., 0.],
            shadows: false,
            timestamps: false,
        };
        renderer.draw(gpu, &preview, &target, &camera, &scene, light)?;
        Ok(support::read_texture(&device, &queue, target.color.texture())?[16 * 33 + 16])
    };
    // The land, the lot, and the lot after a demolition.
    let render = |layers: &[TerrainPaintLayer<'_>],
                  normal: Option<[u8; 4]>|
     -> anyhow::Result<[[u8; 4]; 3]> {
        let maps = normal.map(|rgba| [vec![solid_texture(2, rgba)]]);
        let normals = maps.as_ref().map(|normals| WorldTerrainNormalMaps {
            normals,
            origins: &[[0, 0]],
        });
        let mut lot = preview.upload(&device, &terrain, &base, &[Some(0)])?;
        preview.set_world_terrain_paint_with_maps(
            gpu,
            &mut lot,
            layers,
            [2; 2],
            (&world, Some(&far), None, normals.as_ref()),
            2 * 1024 * 1024,
        )?;
        lot.set_world_terrain_near_chunks(&queue, 1);
        let mut land = preview.upload(&device, &terrain, &base, &[Some(0)])?;
        anyhow::ensure!(land.inherit_world_terrain(&lot), "the lot has world ground");
        let before = draw(&lot)?;
        lot.restore_ground_cells(&device, &terrain)?;
        Ok([draw(&land)?, before, draw(&lot)?])
    };
    for layers in [&painted[..], &[]] {
        let [unmapped_land, ..] = render(layers, None)?;
        let [flat_land, flat_lot, flat_restored] = render(layers, Some([32, 128, 217, 128]))?;
        let [tilted_land, tilted_lot, tilted_restored] = render(layers, Some([32, 128, 217, 230]))?;
        assert!(
            tilted_land[0] > flat_land[0].saturating_add(35),
            "the land should turn toward the sun, got {flat_land:?} and {tilted_land:?}"
        );
        assert_eq!(
            unmapped_land, flat_lot,
            "land without a map keeps its vertex normals"
        );
        assert_eq!(flat_lot, tilted_lot, "the lot must ignore the normal map");
        assert_eq!(
            (flat_restored, tilted_restored),
            (flat_lot, flat_lot),
            "the lot must ignore the normal map after a demolition"
        );
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("near world normal map GPU validation: {error}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn far_world_light_map_alpha_attenuates_direct_light_with_vertex_distance() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let fallback = preview.upload_images(&device, &queue, &[solid_texture(1, [0, 255, 0, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &fallback, &[Some(0)])?;

    let world = WorldTerrainPaint {
        origin: [64.0, 64.0],
        axes: [[1.0, 0.0], [0.0, 1.0]],
        detail: 1.0,
        colors: &[vec![solid_texture(2, [192, 192, 192, 255])]],
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &[],
        }],
    };
    let lights = WorldTerrainLightMaps {
        radius: 10.0,
        colors: &[vec![solid_texture(2, [255, 0, 255, 0])]],
        origins: &[[0, 0]],
    };
    preview.set_world_terrain_sources(
        (&device, &queue),
        &mut mesh,
        &[],
        [0; 2],
        (&world, None, Some(&lights)),
        2 * 1024 * 1024,
    )?;

    let scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &mesh,
            parts: None,
        }],
        objects: None,
    };
    let render_center = |height, toward_light| -> anyhow::Result<[u8; 4]> {
        let camera = CameraView::look_at([4.0, height, 4.0], [4.0, 0.0, 4.0], 1.0, [0.1, 100.0])?;
        let light = SceneLight {
            toward_light,
            shadows: false,
            timestamps: false,
        };
        renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        Ok(pixels[48 * 97 + 48])
    };

    let overhead = [0.0, 1.0, 0.0];
    let ambient = render_center(20.0, [1.0, 0.0, 0.0])?;
    let fully_lit = render_center(20.0, overhead)?;
    let close = render_center(2.0, overhead)?;
    let transition = render_center((9.5_f32.powi(2) - 32.0).sqrt(), overhead)?;
    // The pixel is 8.5 m from the eye, but all four vertices are farther than 10 m.
    let vertex_gate = render_center(8.5, overhead)?;

    let atlas = preview.upload_world_far_atlas(
        (&device, &queue),
        &WorldFarTerrainSource {
            origin: world.origin,
            axes: world.axes,
            origins: &[[0, 0]],
            colors: world.colors,
            light_maps: Some(lights),
            normal_maps: None,
        },
        2 * 1024 * 1024,
    )?;
    let mut distant = preview.upload(&device, &terrain, &fallback, &[Some(0)])?;
    preview.bind_world_far_tile(&device, &mut distant, &atlas, [0, 0])?;
    let distant_scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &distant,
            parts: None,
        }],
        objects: None,
    };
    let camera = CameraView::look_at([4., 2., 4.], [4., 0., 4.], 1., [0.1, 100.])?;
    renderer.draw(
        (&device, &queue),
        &preview,
        &target,
        &camera,
        &distant_scene,
        SceneLight {
            toward_light: overhead,
            shadows: true,
            timestamps: false,
        },
    )?;
    let distant_pixels = support::read_texture(&device, &queue, target.color.texture())?;
    assert_eq!(
        distant_pixels[48 * 97 + 48],
        close,
        "a distant tile keeps baked visibility without a terrain shadow projection"
    );

    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("far world light map GPU validation: {error}");
    }
    assert!(
        ambient[0] > 64 && fully_lit[0] > ambient[0].saturating_add(32),
        "expected distinct ambient and fully lit controls, got {ambient:?} and {fully_lit:?}"
    );
    assert_eq!(close, ambient, "zero alpha should remove only direct light");
    assert!(
        transition[0] > ambient[0].saturating_add(8)
            && fully_lit[0] > transition[0].saturating_add(8),
        "expected partial direct light in the vertex fade, got {transition:?}"
    );
    assert_eq!(
        vertex_gate, fully_lit,
        "distance should be measured at the vertices"
    );
    for pixel in [close, transition, vertex_gate, fully_lit] {
        assert_eq!(
            pixel,
            [pixel[0], pixel[0], pixel[0], 255],
            "expected opaque gray terrain"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn far_world_light_map_alpha_takes_over_at_the_terrain_shadow_edge() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let fallback = preview.upload_images(&device, &queue, &[solid_texture(1, [255, 0, 255, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &fallback, &[Some(0)])?;

    let world = WorldTerrainPaint {
        origin: [64.0, 64.0],
        axes: [[1.0, 0.0], [0.0, 1.0]],
        detail: 1.0,
        colors: &[vec![solid_texture(2, [192, 192, 192, 255])]],
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &[],
        }],
    };
    let light_maps = WorldTerrainLightMaps {
        radius: 10.0,
        colors: &[vec![solid_texture(2, [255, 0, 255, 0])]],
        origins: &[[0, 0]],
    };
    preview.set_world_terrain_sources(
        (&device, &queue),
        &mut mesh,
        &[],
        [0; 2],
        (&world, None, Some(&light_maps)),
        2 * 1024 * 1024,
    )?;

    let scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &mesh,
            parts: None,
        }],
        objects: None,
    };
    let camera = CameraView::look_at([4.0, 2.0, 4.0], [4.0, 0.0, 4.0], 1.0, [0.1, 100.0])?;
    let light = SceneLight {
        toward_light: [0.0, 1.0, 0.0],
        shadows: true,
        timestamps: false,
    };
    let render_center =
        |renderer: &SceneRenderer, terrain_shadow, light| -> anyhow::Result<[u8; 4]> {
            renderer.draw_with_terrain_shadow(
                (&device, &queue),
                &preview,
                &target,
                (&camera, 0., None, terrain_shadow),
                &scene,
                light,
            )?;
            let pixels = support::read_texture(&device, &queue, target.color.texture())?;
            Ok(pixels[48 * 97 + 48])
        };
    let frame = |center_clip_x: f32| TerrainShadowFrame {
        projection: [
            [0.0625, 0.0, 0.0, 0.0],
            [0.0, 0.0, -0.0625, 0.0],
            [0.0, 0.0625, 0.0, 0.0],
            [center_clip_x - 0.25, -0.25, 0.5, 1.0],
        ],
        resolution: 1024,
    };

    // Only the light projection changes. The test point remains at depth 0.5,
    // while its distance from the shadow map center in U is 0, 7/16, then 9/16.
    let interior = render_center(&renderer, Some(frame(0.0)), light)?;
    let transition = render_center(&renderer, Some(frame(0.875)), light)?;
    let exterior = render_center(&renderer, Some(frame(1.125)), light)?;
    let baked = render_center(
        &renderer,
        None,
        SceneLight {
            shadows: false,
            ..light
        },
    )?;
    let no_cascades = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            max_distance: 0.05,
            ..CascadeSettings::default()
        },
    )?;
    assert_eq!(
        render_center(&no_cascades, Some(frame(0.0)), light)?,
        interior
    );
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("terrain shadow edge GPU validation: {error}");
    }

    assert_eq!(
        exterior, baked,
        "outside the map, authored alpha takes over"
    );
    assert!(
        interior[0] > transition[0].saturating_add(16)
            && transition[0] > exterior[0].saturating_add(16),
        "expected full, partial and baked-only visibility, got {interior:?}, {transition:?}, {exterior:?}"
    );
    for pixel in [interior, transition, exterior] {
        assert_eq!(pixel, [pixel[0], pixel[0], pixel[0], 255]);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn prepared_terrain_shadow_draws_casters_from_the_separate_depth_scene() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
    let timestamps = features.contains(wgpu::Features::TIMESTAMP_QUERY);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let gpu = (&device, &queue);

    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            max_distance: 0.05,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [97; 2]);
    let images = preview.upload_images(&device, &queue, &[solid_texture(1, [255, 0, 255, 255])]);
    let receiver = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let mut receiver = preview.upload(&device, &receiver, &images, &[Some(0)])?;
    let world = WorldTerrainPaint {
        origin: [64.0, 64.0],
        axes: [[1.0, 0.0], [0.0, 1.0]],
        detail: 1.0,
        colors: &[vec![solid_texture(2, [192, 192, 192, 255])]],
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &[],
        }],
    };
    let light_maps = WorldTerrainLightMaps {
        radius: 16.0,
        colors: &[vec![solid_texture(2, [0, 0, 0, 255])]],
        origins: &[[0, 0]],
    };
    preview.set_world_terrain_sources(
        gpu,
        &mut receiver,
        &[],
        [0; 2],
        (&world, None, Some(&light_maps)),
        4096,
    )?;

    let caster = TerrainGrid::new([1; 2], 4.0, &[0.0; 4])?.mesh(1)?;
    let caster = preview.upload(&device, &caster, &images, &[Some(0)])?;
    let instances = InstanceBuffer::new(&device, 1)?;
    let batches = [InstanceBatch {
        mesh: &caster,
        instances: 0..1,
        opacity: 1.,
    }];
    let color_scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &receiver,
            parts: None,
        }],
        objects: Some(SceneInstances {
            buffer: &instances,
            transforms: &[Instance::new([100.0, 2.0, 2.0], 1., 0.)],
            batches: &batches,
            individual_draws: false,
        }),
    };
    // The color pass overwrites the same GPU instance slot with an offscreen transform.
    let depth_scene = SceneBatches {
        surfaces: &[],
        objects: Some(SceneInstances {
            buffer: &instances,
            transforms: &[Instance::new([2.0, 2.0, 2.0], 1., 0.)],
            batches: &batches,
            individual_draws: false,
        }),
    };
    let mut outside = TerrainGrid::new([1; 2], 4.0, &[2.0; 4])?.mesh(1)?;
    for vertex in &mut outside.vertices {
        vertex.position[0] += 2.0;
        vertex.position[2] += 2.0;
    }
    let mut outside = preview.upload(&device, &outside, &images, &[Some(0)])?;
    assert!(outside.inherit_world_terrain(&receiver));
    let terrain_depth_scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &outside,
            parts: None,
        }],
        objects: None,
    };
    let frame = TerrainShadowFrame {
        projection: [
            [0.0625, 0.0, 0.0, 0.0],
            [0.0, 0.0, -0.0625, 0.0],
            [0.0, 0.0625, 0.0, 0.0],
            [-0.25, -0.25, 0.5, 1.0],
        ],
        resolution: 1024,
    };
    let camera = CameraView::look_at([4.0, 12.0, 4.0], [4.0, 0.0, 4.0], 1.0, [0.1, 100.0])?;
    let light = SceneLight {
        toward_light: [0.0, 1.0, 0.0],
        shadows: true,
        timestamps,
    };
    let render = |casters: &SceneBatches<'_>| -> anyhow::Result<[[u8; 4]; 2]> {
        let shadow = renderer.prepare_terrain_shadow(gpu, &preview, frame, casters, timestamps)?;
        let timing = renderer.draw_with_prepared_terrain_shadow(
            gpu,
            &preview,
            &target,
            (&camera, 0., None, Some(shadow)),
            &color_scene,
            light,
        )?;
        assert_eq!(timing.is_some(), timestamps);
        if let Some(timing) = timing {
            let times = timing.read(&device)?;
            assert_eq!(times.shadow_passes_ns.len(), 1);
            assert!(times.shadow_passes_ns[0].is_finite() && times.color_pass_ns.is_finite());
        }
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        // Sample the center and a point outside the caster but inside the receiver.
        Ok([pixels[48 * 97 + 48], pixels[48 * 97 + 16]])
    };

    let [shadowed, lit_edge] = render(&depth_scene)?;
    let [terrain_shadowed, terrain_edge] = render(&terrain_depth_scene)?;
    let [lit_center, cleared_edge] = render(&SceneBatches::default())?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("prepared terrain shadow GPU validation: {error}");
    }
    assert!(
        lit_center[0] > 160 && lit_center[0] > shadowed[0].saturating_add(32),
        "expected the depth-only caster to darken the center, got {shadowed:?} and {lit_center:?}"
    );
    assert_eq!(lit_edge, cleared_edge, "the caster must leave the edge lit");
    assert_eq!(terrain_edge, cleared_edge);
    assert!(
        lit_center[0] > terrain_shadowed[0].saturating_add(32),
        "expected the surrounding terrain to cast into the dedicated map"
    );
    assert_eq!(lit_center, cleared_edge, "the empty depth map must be lit");
    for pixel in [shadowed, lit_center] {
        assert_eq!(pixel, [pixel[0], pixel[0], pixel[0], 255]);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn baked_near_world_paint_never_samples_finer_than_its_texel() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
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
    let target = RenderTarget::new(&device, [97; 2]);
    let terrain = TerrainGrid::new([1; 2], 8.0, &[0.0; 4])?.mesh(1)?;
    let base = preview.upload_images(&device, &queue, &[solid_texture(1, [255, 0, 255, 255])]);
    let mut mesh = preview.upload(&device, &terrain, &base, &[Some(0)])?;

    // A 256 texel layer tiles every 8 m, so a 0.5 m baked texel covers 16 texels: mip 4.
    let near_colors = [(0..=8)
        .map(|level| {
            let rgba = match level {
                0 => [255, 0, 0, 255],
                1..=3 => [0, 255, 0, 255],
                _ => [0, 0, 255, 255],
            };
            solid_texture(256 >> level, rgba)
        })
        .collect()];
    let far_colors = [vec![solid_texture(2, [255, 255, 0, 255])]];
    let masks = [[0, 128, 128, 128].repeat(256 * 256)];
    let origin = [252.0, 16.0];
    let axes = [[1.0, 0.0], [0.0, 1.0]];
    let near = WorldTerrainPaint {
        origin,
        axes,
        detail: 1.0,
        colors: &near_colors,
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &masks,
        }],
    };
    let far = WorldTerrainPaint {
        origin,
        axes,
        detail: 1.0,
        colors: &far_colors,
        chunks: &[WorldTerrainChunk {
            origin: [0, 0],
            layers: &[0],
            masks: &[],
        }],
    };
    preview.set_world_terrain_lod_paint(
        (&device, &queue),
        &mut mesh,
        &[],
        [0; 2],
        (&near, &far),
        4 * 1024 * 1024,
    )?;

    let light = SceneLight {
        toward_light: [0.0, 1.0, 0.0],
        shadows: false,
        timestamps: false,
    };
    let mut centers = [[0; 4]; 2];
    for (texel, center) in [0.0, 0.5].into_iter().zip(&mut centers) {
        mesh.set_world_terrain_near_detail(&queue, 0b1, texel);
        let scene = SceneBatches {
            surfaces: &[StaticBatch {
                mesh: &mesh,
                parts: None,
            }],
            objects: None,
        };
        let camera = CameraView::look_at([2.0, 1.0, 4.0], [2.0, 0.0, 4.0], 1.0, [0.1, 100.0])?;
        renderer.draw((&device, &queue), &preview, &target, &camera, &scene, light)?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        *center = pixels[48 * 97 + 48];
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("baked world paint GPU validation: {error}");
    }
    let [full, baked] = centers;
    assert!(
        full[0] > 192 && full[1] < 64 && full[2] < 64,
        "full detail should sample the red base mip up close, got {full:?}"
    );
    assert!(
        baked[2] > 160 && baked[0] < 64,
        "baked detail should sample the 0.5 m footprint mip, got {baked:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn wall_tops_take_the_exterior_light_from_above_whatever_their_facing() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let gpu = (&device, &queue);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [33; 2]);
    let quad = TerrainGrid::new([1; 2], 4., &[0.; 4])?.mesh(1)?;
    // The viewer's wall top color: sRGB 137, 0.25 in linear light.
    let images = preview.upload_images(&device, &queue, &[solid_texture(1, [137, 137, 137, 255])]);
    let upload = |lighting: PartLighting| -> anyhow::Result<_> {
        let mut mesh = preview.upload(&device, &quad, &images, &vec![Some(0); quad.parts.len()])?;
        preview.set_mesh_part_lighting(&device, &mut mesh, &vec![lighting; quad.parts.len()])?;
        Ok(mesh)
    };
    let mut probe = SceneProbe::new(&device, &preview, 16)?;
    probe.configure_exterior_diffuse(
        [[0.; 3]; 2],
        PreparedCube {
            faces: std::array::from_fn(|_| vec![solid_texture(1, [64, 0, 0, 255])]),
        },
    )?;
    probe.prepare_diffuse_fallback(gpu)?;
    let render = |lighting: PartLighting, eye_y: f32| -> anyhow::Result<[u8; 4]> {
        let mesh = upload(lighting)?;
        let scene = SceneBatches {
            surfaces: &[StaticBatch {
                mesh: &mesh,
                parts: None,
            }],
            objects: None,
        };
        let camera = CameraView::look_at([2., eye_y, 2.001], [2., 0., 2.], 1., [0.1, 100.])?
            .with_sun_color([0., 0.5, 0.]);
        renderer.draw_with_probe(
            gpu,
            &preview,
            &target,
            (&camera, 0., Some(&probe)),
            &scene,
            SceneLight {
                toward_light: [0., 1., 0.],
                shadows: false,
                timestamps: false,
            },
        )?;
        Ok(support::read_texture(&device, &queue, target.color.texture())?[16 * 33 + 16])
    };

    // Seen from above, the cap and an exterior floor share the from-above term.
    let floor = render(PartLighting::Exterior, 6.)?;
    let top = render(PartLighting::WallTop, 6.)?;
    assert_eq!(top, floor, "a wall top should light like an exterior floor");
    assert!(
        top[0] > 16 && top[1] > 16 && top[2] < 8,
        "the wall top should take both probe and sun light, got {top:?}"
    );
    // Seen from below, the exterior model faces away from the sun, but the cap
    // still takes the light from above.
    let underside = render(PartLighting::Exterior, -6.)?;
    assert!(
        underside[1] < 8,
        "the exterior underside should miss the sun, got {underside:?}"
    );
    assert_eq!(render(PartLighting::WallTop, -6.)?, top);
    // The interior model ignores the exterior probe, so the cap must not use it.
    assert_ne!(render(PartLighting::Interior, 6.)?, top);
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("wall top lighting GPU validation: {error}");
    }
    Ok(())
}
