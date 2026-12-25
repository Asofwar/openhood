//! Offscreen readback of falling rain in the open, below a roof and thinned.
//! All material and vertex values are synthetic.

use anyhow::Result;
use oh_formats::rcol::{JetMaterial, JetVertex, Mesh, MeshPart, ParticleJet, PRECIPITATION_SHADER};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, Instance, InstanceBuffer, PartLighting,
    PixelLayout, PlantDraw, PlantInstances, PlantMesh, PlantPart, PlantVertex, PrecipitationDraw,
    PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneEffects, SceneLight,
    SceneRenderer, StaticBatch,
};

fn part(indices: std::ops::Range<usize>) -> MeshPart {
    MeshPart {
        name: 0,
        flags: 0,
        indices,
        materials: Vec::new(),
        textures: Vec::new(),
    }
}

/// One large drop that hangs still at the origin during every birth.
fn drop() -> Mesh {
    drop_at(0.)
}

/// The same drop `aside` metres along X.
fn drop_at(aside: f32) -> Mesh {
    let positions = vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
    let vertices = positions
        .iter()
        .map(|&[x, y, _]| JetVertex {
            corner_clock: [x, y, 0., 1.],
            lifetime: [1.; 4],
            origin: [[aside; 4], [0.; 4], [0.; 4]],
            direction: [[0.; 4], [1.; 4], [0.; 4]],
            ..Default::default()
        })
        .collect();
    Mesh {
        positions,
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.; 2]; 3],
        indices: vec![0, 1, 2],
        parts: vec![part(0..3)],
        part_shaders: vec![Some(PRECIPITATION_SHADER)],
        particle_jets: vec![ParticleJet {
            part: 0,
            first_vertex: 0,
            vertices,
            material: JetMaterial {
                timeline: [4., 0.25, 0., 0.],
                births: [0., 1., 2., 3.],
                size_start: [1.; 2],
                size_end: [1.; 2],
                diffuse: [1.; 4],
                always_on: true,
                additive: true,
                ..Default::default()
            },
        }],
        ..Default::default()
    }
}

/// A level square, two metres to each side of the origin.
fn roof(height: f32) -> Mesh {
    Mesh {
        positions: vec![
            [-2., height, -2.],
            [2., height, -2.],
            [2., height, 2.],
            [-2., height, 2.],
        ],
        normals: vec![[0., 1., 0.]; 4],
        uvs: vec![[0.; 2]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        parts: vec![part(0..6)],
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn rain_falls_in_the_open_and_not_below_a_roof_or_a_plant() -> Result<()> {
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
    let red = PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: vec![255, 0, 0, 255],
    };
    let materials = preview.upload_images(&device, &queue, &[red]);
    let source = drop();
    let upload =
        |mesh: &Mesh| preview.upload(&device, &prepare_mesh(mesh)?, &materials, &[Some(0)]);
    let mut rain = upload(&source)?;
    preview.set_mesh_particle_jets(&device, &mut rain, &source.particle_jets, &[None])?;
    let [above, below] = [upload(&roof(2.))?, upload(&roof(-2.))?];
    let target = RenderTarget::new(&device, [1; 2]);
    let camera = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
    let pixel = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("{error}");
    }
    let source = drop_at(1.5);
    let mut aside = upload(&source)?;
    preview.set_mesh_particle_jets(&device, &mut aside, &source.particle_jets, &[None])?;
    let layers = std::cell::Cell::new(1);
    let shot = |seconds,
                thinning,
                places: &[[f32; 3]],
                cover: &[StaticBatch<'_>],
                sheets: &[[[f32; 3]; 3]],
                plants: Option<PlantInstances<'_>>| {
        let scene = SceneBatches {
            surfaces: &[],
            objects: None,
        };
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        renderer.draw_with_effects(
            (&device, &queue),
            &preview,
            &target,
            (&camera, 0., None, None),
            &scene,
            (
                SceneLight {
                    shadows: false,
                    ..Default::default()
                },
                SceneEffects {
                    precipitation: Some(PrecipitationDraw {
                        model: if layers.get() > 1 { &aside } else { &rain },
                        places,
                        layers: layers.get(),
                        seconds,
                        thinning,
                        cover,
                        sheets,
                    }),
                    plants,
                    ..Default::default()
                },
            ),
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |r| r.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        if let Some(error) = pollster::block_on(validation.pop()) {
            anyhow::bail!("{error}");
        }
        let red = pixel.slice(..).get_mapped_range()?[0];
        pixel.unmap();
        anyhow::Ok(red)
    };
    let draw = |seconds, thinning, places: &[[f32; 3]], cover: &[StaticBatch<'_>]| {
        shot(seconds, thinning, places, cover, &[], None)
    };
    let roofed = |mesh| [StaticBatch { mesh, parts: None }];
    let here = [[0.; 3]];
    let dry = draw(0.25, 1., &[], &[])?;
    let wet = draw(0.25, 1., &here, &[])?;
    assert!(wet > dry + 50, "{wet} {dry}");
    assert_eq!(draw(0.25, 1., &here, &roofed(&above))?, dry);
    assert_eq!(draw(0.25, 1., &here, &roofed(&below))?, wet);
    // A sheet covers what lies below it. One that stands upright has no area
    // from above, so a tree needs the disc of its crown.
    let sheet = |y| [[-2., y, -2.], [2., y, -2.], [0., y, 2.]];
    let mut many = vec![sheet(-2.); 40];
    assert_eq!(shot(0.25, 1., &here, &[], &many, None)?, wet);
    many.push(sheet(2.));
    assert_eq!(shot(0.25, 1., &here, &[], &many, None)?, dry);
    let upright = [[-2., 3., 0.], [2., 3., 0.], [0., 2., 0.]];
    assert_eq!(shot(0.25, 1., &here, &[], &[upright], None)?, wet);
    // The leaf card of a grown plant covers too, though the camera sees it upright.
    let corners = [[1., 1.], [-1., 1.], [-1., -1.], [1., -1.]].map(|corner| PlantVertex {
        position: [0.; 3],
        corner,
        normal: [0., 1., 0.],
        uv: [0.5; 2],
        color: [1.; 3],
    });
    let leaf = PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: vec![0, 255, 0, 128],
    };
    let atlas = preview.upload_image(&device, &queue, &leaf);
    let mesh = PlantMesh::new(&device, &corners, &[0, 1, 2, 0, 2, 3], [None, Some(atlas)])?;
    let buffer = InstanceBuffer::new_with_billboards(&device, 1)?;
    let below = |height, threshold, opacity, out_of_view| {
        let unit = [0., 0., 1., 1.];
        let transforms = [Instance::new([0., height, 0.], 1., 0.)
            .with_billboard_frames(unit, unit, 0., threshold)];
        let parts = [PlantPart {
            indices: 0..6,
            bark: false,
            instances: 0..1,
        }];
        let draws = [PlantDraw {
            mesh: &mesh,
            parts: &parts,
            opacity,
            out_of_view,
        }];
        let plants = PlantInstances {
            buffer: &buffer,
            transforms: &transforms,
            draws: &draws,
        };
        shot(0.25, 1., &here, &[], &[], Some(plants))
    };
    let below_plant = |height, threshold, opacity| below(height, threshold, opacity, false);
    assert_eq!(below_plant(5., 0.33, 1.)?, dry);
    // One that the camera does not see does so too.
    assert_eq!(below(5., 0.33, 1., true)?, dry);
    // One that faded near the camera still keeps the rain out.
    assert_eq!(below_plant(5., 0.33, 0.)?, dry);
    assert_eq!(below_plant(-5., 0.33, 1.)?, wet);
    // Rain falls through where the leaf is cut away.
    assert_eq!(below_plant(5., 0.9, 1.)?, wet);
    // Of two layers the second is turned half round, so its drop hangs on the
    // other side of the cell's middle. A third of a turn brings none there.
    for (count, shown) in [(2, true), (3, false)] {
        layers.set(count);
        let red = draw(0.25, 1., &[[1.5, 0., 0.]], &[])?;
        assert_eq!(red > dry + 50, shown, "{count} layers");
    }
    layers.set(1);
    // At half density the births up to the twenty-fifth of fifty fall.
    for (birth, falls) in [
        (0., true),
        (25., true),
        (26., false),
        (49., false),
        (50., true),
    ] {
        let shown = draw(birth + 0.25, 2., &here, &[])? > dry + 50;
        assert_eq!(shown, falls, "birth {birth}");
        assert!(draw(birth + 0.25, 1., &here, &[])? > dry + 50);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn what_falls_dims_the_distance_and_rooms_only_from_afar() -> Result<()> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, Default::default())?;
    let red = PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: vec![255, 0, 0, 255],
    };
    let materials = preview.upload_images(&device, &queue, &[red]);
    let upload = || preview.upload(&device, &prepare_mesh(&roof(0.))?, &materials, &[Some(0)]);
    let (street, mut room) = (upload()?, upload()?);
    preview.set_mesh_part_lighting(&device, &mut room, &[PartLighting::Interior])?;
    let target = RenderTarget::new(&device, [1; 2]);
    let pixel = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    // How much of the blue horizon the red floor takes on.
    let blue = |mesh, distance: f32, start: f32, falling| {
        let eye = [0., distance * 0.8, distance * 0.6];
        let camera = CameraView::look_at(eye, [0.; 3], 1., [0.1, 200.])?.with_weather_fog(
            [start, start + 100., 1.],
            [0., 0., 1.],
            falling,
        )?;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        renderer.draw_with_effects(
            (&device, &queue),
            &preview,
            &target,
            (&camera, 0., None, None),
            &SceneBatches {
                surfaces: &[StaticBatch { mesh, parts: None }],
                objects: None,
            },
            (
                SceneLight {
                    shadows: false,
                    ..Default::default()
                },
                SceneEffects::default(),
            ),
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |r| r.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        if let Some(error) = pollster::block_on(validation.pop()) {
            anyhow::bail!("{error}");
        }
        let rgba = pixel.slice(..).get_mapped_range()?.to_vec();
        pixel.unmap();
        assert_eq!(rgba[1], 0, "the floor is out of the picture: {rgba:?}");
        anyhow::Ok(rgba[2])
    };
    let far = 1000.;
    assert_eq!(blue(&street, 74., far, 0.)?, 0);
    assert_eq!(blue(&street, 9., far, 1.)?, 0);
    let [half, near, full, beyond] = [(74., 0.5), (42., 1.), (74., 1.), (140., 1.)]
        .map(|(distance, falling)| blue(&street, distance, far, falling));
    let (half, near, full, beyond) = (half?, near?, full?, beyond?);
    assert!(half > 0 && full > half, "{half} {full}");
    assert_eq!((near, beyond), (half, full), "the fog grows over 64 m");
    // A room keeps out the fog of the sky, and that of the rain up to 40 m.
    assert!(blue(&street, 74., 0., 0.)? > 100);
    assert_eq!(blue(&room, 74., 0., 0.)?, 0);
    assert_eq!(blue(&room, 39., 0., 1.)?, 0);
    let half_way = blue(&room, 56., 0., 1.)?;
    let away = blue(&room, 74., 0., 1.)?;
    assert!(0 < half_way && half_way < away, "{half_way} {away}");
    assert_eq!(away, blue(&street, 74., 0., 1.)?);
    Ok(())
}
