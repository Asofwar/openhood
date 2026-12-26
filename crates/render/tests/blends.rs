//! Parts that mix with the solid scene, on a wall behind a pane.
use anyhow::Result;
use oh_formats::rcol::{Blend, Mesh, MeshPart};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, Instance, InstanceBatch,
    InstanceBuffer, PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches,
    SceneInstances, SceneLight, SceneRenderer,
};

const CORNERS: [[f32; 2]; 4] = [[-9., -9.], [9., -9.], [9., 9.], [-9., 9.]];

/// A wall at the origin and a pane one metre in front of it, whose normal is
/// `normal`. Both cover the whole picture.
fn room(normal: [f32; 3]) -> Mesh {
    let plane = |z| CORNERS.map(|[x, y]| [x, y, z]);
    let part = |indices| MeshPart {
        name: 0,
        flags: 0,
        indices,
        materials: Vec::new(),
        textures: Vec::new(),
    };
    Mesh {
        positions: [plane(0.), plane(1.)].concat(),
        normals: [[[0., 0., 1.]; 4], [normal; 4]].concat(),
        uvs: vec![[0.5; 2]; 8],
        indices: vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
        parts: vec![part(0..6), part(6..12)],
        part_shaders: vec![None; 2],
        ..Default::default()
    }
}

/// The middle of the picture with the pane mixed in, with a map if given.
fn picture(blend: Blend, normal: [f32; 3], map: Option<[u8; 4]>) -> Result<[f32; 3]> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let texel = |rgba: [u8; 4]| PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: rgba.to_vec(),
    };
    let maps = [texel([188, 188, 188, 255]), texel(map.unwrap_or_default())];
    let images = preview.upload_images(&device, &queue, &maps);
    let used = [Some(0), map.map(|_| 1)];
    let mesh = prepare_mesh(&room(normal))?;
    let mut mesh = preview.upload(&device, &mesh, &images, &used)?;
    preview.set_mesh_blends(&device, &mut mesh, &[(1, blend)])?;
    let buffer = InstanceBuffer::new(&device, 1)?;
    let objects = SceneInstances {
        buffer: &buffer,
        transforms: &[Instance::new([0.; 3], 1., 0.)],
        batches: &[InstanceBatch {
            mesh: &mesh,
            instances: 0..1,
            opacity: 1.,
        }],
        individual_draws: false,
    };
    let scene = SceneBatches {
        surfaces: &[],
        objects: Some(objects),
    };
    // So large a coefficient leaves the values as they are.
    let view = CameraView::look_at([0., 0., 5.], [0.; 3], 1., [0.1, 50.])?
        .with_gamma_curve(GammaCurve::new([1e6; 3])?);
    let target = RenderTarget::new(&device, [1; 2]);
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
    let rgba = *pixel
        .slice(..)
        .get_mapped_range()?
        .first_chunk::<4>()
        .unwrap();
    assert!(pollster::block_on(scope.pop()).is_none());
    Ok([rgba[0], rgba[1], rgba[2]].map(|channel| f32::from(channel) / 255.))
}

fn near(got: [f32; 3], expected: [f32; 3]) {
    let close = got
        .iter()
        .zip(expected)
        .all(|(a, b)| (a - b).abs() <= 0.012);
    assert!(close, "{got:?} instead of {expected:?}");
}

const TOWARD_EYE: [f32; 3] = [0., 0., 1.];

#[test]
#[ignore = "requires a local wgpu adapter"]
fn glass_lets_the_scene_through_by_its_alpha() -> Result<()> {
    let glass = |diffuse, map| picture(Blend::Glass { diffuse }, TOWARD_EYE, map);
    let wall = glass([0.; 4], None)?;
    assert!(wall[0] > 0.1, "the wall is lit: {wall:?}");
    let through =
        |share: f32, color: [f32; 3]| [0, 1, 2].map(|i| wall[i] * (1. - share) + color[i] * share);
    // Unlit: the colour is the authored one.
    near(glass([0., 0., 0., 0.3], None)?, through(0.3, [0.; 3]));
    let blue = [0.1, 0.2, 0.8];
    near(glass([0.1, 0.2, 0.8, 0.5], None)?, through(0.5, blue));
    // A map multiplies the colour and the alpha.
    let half = glass([0.1, 0.2, 0.8, 1.], Some([255, 0, 255, 128]))?;
    near(half, through(128. / 255., [0.1, 0., 0.8]));
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_glow_adds_its_colour_and_never_darkens() -> Result<()> {
    let glow = |color: f32, contour, fade, normal| {
        let diffuse = [color, color, color, 1.];
        let blend = Blend::Glow {
            diffuse,
            contour,
            fade,
        };
        picture(blend, normal, Some([255, 0, 0, 255]))
    };
    // The black cone of a lamp that is off.
    let wall = glow(0., 1., 500., TOWARD_EYE)?;
    assert!(wall[0] > 0.1, "the wall is lit: {wall:?}");
    let more = |red: f32| [wall[0] + red, wall[1], wall[2]];
    near(glow(0.25, 1., 500., TOWARD_EYE)?, more(0.25));
    // The pane is four metres from the camera.
    near(glow(0.25, 1., 2., TOWARD_EYE)?, more(0.125));
    let aside = [0.8, 0., 0.6];
    near(glow(0.25, 2., 500., aside)?, more(0.25 * 0.36));
    near(glow(0.25, 1., 500., [0., 0., -1.])?, wall);
    Ok(())
}
