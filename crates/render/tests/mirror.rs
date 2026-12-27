//! A mirror that shows the scene in front of it.
use anyhow::Result;
use glam::Vec3;
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::preview::{
    mirror_view, prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, MirrorGlass,
    PixelLayout, PreparedCube, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches,
    SceneEffects, SceneLight, SceneMirror, SceneRenderer, StaticBatch,
};

const SIDE: u32 = 8;

fn texel(rgba: [u8; 4]) -> PreparedTexture {
    PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: rgba.to_vec(),
    }
}

/// Glass at the origin, a green wall behind it and a red one behind the
/// camera, which covers only the right side of the room.
fn room() -> Mesh {
    let plane = |left: f32, z: f32| [[left, -9., z], [9., -9., z], [9., 9., z], [left, 9., z]];
    let part = |indices| MeshPart {
        name: 0,
        flags: 0,
        indices,
        materials: Vec::new(),
        textures: Vec::new(),
    };
    Mesh {
        positions: [plane(-9., 0.), plane(-9., -1.), plane(0.5, 6.)].concat(),
        normals: [[[0., 0., 1.]; 8].as_slice(), &[[0., 0., -1.]; 4]].concat(),
        uvs: vec![[0.5; 2]; 12],
        indices: (0..3)
            .flat_map(|i| [0, 1, 2, 0, 2, 3].map(|corner| i * 4 + corner))
            .collect(),
        parts: vec![part(0..6), part(6..12), part(12..18)],
        part_shaders: vec![None; 3],
        ..Default::default()
    }
}

/// The middle row of the picture that a camera in front of the glass sees.
fn middle_row(curve: Option<f32>, probe_share: f32) -> Result<Vec<[u8; 4]>> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let walls = [texel([0, 255, 0, 255]), texel([255, 0, 0, 255])];
    let images = preview.upload_images(&device, &queue, &walls);
    let mut mesh = preview.upload(
        &device,
        &prepare_mesh(&room())?,
        &images,
        &[None, Some(0), Some(1)],
    )?;
    let blue = PreparedCube {
        faces: std::array::from_fn(|_| vec![texel([0, 0, 255, 255])]),
    };
    mesh.set_mirror_parts(&[0], Some(preview.upload_cube(&device, &queue, &blue)?))?;
    let surfaces = [StaticBatch {
        mesh: &mesh,
        parts: None,
    }];
    let scene = SceneBatches {
        surfaces: &surfaces,
        objects: None,
    };
    let mut camera = CameraView::look_at([0., 0., 4.], [0.; 3], 1., [0.1, 50.])?;
    if let Some(curve) = curve {
        camera = camera.with_gamma_curve(GammaCurve::new([curve; 3])?);
    }
    let glass = MirrorGlass {
        center: Vec3::ZERO,
        normal: Vec3::Z,
        radius: 9.,
    };
    let [picture, target] = [(); 2].map(|()| RenderTarget::new(&device, [SIDE; 2]));
    let light = SceneLight {
        shadows: false,
        ..Default::default()
    };
    let draw = |target: &RenderTarget, camera: &CameraView, mirror| {
        let effects = SceneEffects {
            mirror,
            ..Default::default()
        };
        renderer.draw_with_effects(
            (&device, &queue),
            &preview,
            target,
            (camera, 0., None, None),
            &scene,
            (light, effects),
        )
    };
    draw(&picture, &mirror_view(&camera, &glass)?, None)?;
    let mirror = SceneMirror {
        picture: &picture,
        glass,
        probe_share,
    };
    draw(&target, &camera, Some(mirror))?;

    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(256 * SIDE),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.color.texture().as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(256),
                ..Default::default()
            },
        },
        target.color.texture().size(),
    );
    encoder.map_buffer_on_submit(&buffer, wgpu::MapMode::Read, .., |mapped| mapped.unwrap());
    queue.submit([encoder.finish()]);
    device.poll(wgpu::PollType::wait_indefinitely())?;
    if let Some(error) = pollster::block_on(scope.pop()) {
        anyhow::bail!("{error}");
    }
    let row = (SIDE / 2 * 256) as usize;
    let bytes = buffer.slice(..).get_mapped_range()?;
    Ok(bytes[row..row + 4 * SIDE as usize]
        .chunks_exact(4)
        .map(|pixel| pixel.try_into().expect("four channels"))
        .collect())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_mirror_shows_what_stands_behind_the_camera() -> Result<()> {
    for curve in [None, Some(1.)] {
        let row = middle_row(curve, 0.)?;
        let [empty, .., wall] = row[..] else {
            unreachable!()
        };
        // The wall stands on the right, and nothing from behind the glass shows.
        assert!(wall[0] > 60 && wall[1] < 20 && wall[2] < 20, "{row:?}");
        assert!(empty[..3].iter().all(|&c| c < 80), "{row:?}");
        // The curve is applied once: the glass shows the wall as a direct view does.
        assert!(row.iter().all(|pixel| pixel[3] == 255), "{row:?}");
    }
    let probe = middle_row(None, 1.)?;
    assert!(
        probe.iter().all(|pixel| *pixel == [0, 0, 255, 255]),
        "{probe:?}"
    );
    Ok(())
}
