//! Offscreen readback of falling rain in the open, below a roof and thinned.
//! All material and vertex values are synthetic.

use anyhow::Result;
use oh_formats::rcol::{JetMaterial, JetVertex, Mesh, MeshPart, ParticleJet, PRECIPITATION_SHADER};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, Instance, InstanceBuffer, PixelLayout,
    PlantDraw, PlantInstances, PlantMesh, PlantPart, PlantVertex, PrecipitationDraw,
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
    let positions = vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
    let vertices = positions
        .iter()
        .map(|&[x, y, _]| JetVertex {
            corner_clock: [x, y, 0., 1.],
            lifetime: [1.; 4],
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
                        model: &rain,
                        places,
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
    let below_plant = |height, threshold, opacity| {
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
        }];
        let plants = PlantInstances {
            buffer: &buffer,
            transforms: &transforms,
            draws: &draws,
        };
        shot(0.25, 1., &here, &[], &[], Some(plants))
    };
    assert_eq!(below_plant(5., 0.33, 1.)?, dry);
    // One that faded near the camera still keeps the rain out.
    assert_eq!(below_plant(5., 0.33, 0.)?, dry);
    assert_eq!(below_plant(-5., 0.33, 1.)?, wet);
    // Rain falls through where the leaf is cut away.
    assert_eq!(below_plant(5., 0.9, 1.)?, wet);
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
