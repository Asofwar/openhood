//! Offscreen readback of a jet behind, in front of, and sharing a mesh
//! with an opaque triangle. All material and vertex values are synthetic.

use anyhow::Result;
use oh_formats::rcol::{JetMaterial, JetVertex, Mesh, MeshPart, ParticleJet, PARTICLE_JET_SHADER};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, Instance, InstanceBatch, InstanceBuffer,
    PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneInstances,
    SceneLight, SceneRenderer,
};

fn mesh() -> Mesh {
    let part = |indices| MeshPart {
        name: 0,
        flags: 0,
        indices,
        materials: Vec::new(),
        textures: Vec::new(),
    };
    let mut positions = vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
    let vertices = positions
        .iter()
        .map(|&[x, y, _]| JetVertex {
            corner_clock: [x, y, 0., 1.],
            lifetime: [1.; 4],
            direction: [[0.; 4], [1.; 4], [0.; 4]],
            origin: [[0.; 4], [0.; 4], [0.25, 0.25, -0.25, 0.25]],
            ..Default::default()
        })
        .collect();
    positions.extend_from_within(..);
    Mesh {
        positions,
        normals: vec![[0., 0., 1.]; 6],
        uvs: vec![[0.; 2]; 6],
        indices: vec![0, 1, 2, 3, 4, 5],
        parts: vec![part(0..3), part(3..6)],
        part_shaders: vec![None, Some(PARTICLE_JET_SHADER)],
        particle_jets: vec![ParticleJet {
            part: 1,
            first_vertex: 3,
            vertices,
            material: JetMaterial {
                timeline: [4., 0.25, 0., 0.],
                births: [0., 1., 2., 3.],
                size_start: [1.; 2],
                size_end: [1.; 2],
                diffuse: [1.; 4],
                always_on: true,
                ..Default::default()
            },
        }],
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn particle_jet_rate_is_quantized_per_birth_and_per_instance() -> Result<()> {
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
    let texture = |rgba: [u8; 4]| PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: rgba.to_vec(),
    };
    let materials = preview.upload_images(
        &device,
        &queue,
        &[texture([0, 0, 255, 255]), texture([255, 0, 0, 255])],
    );
    let source = mesh();
    let mut model = preview.upload(
        &device,
        &prepare_mesh(&source)?,
        &materials,
        &[Some(0), Some(1)],
    )?;
    preview.set_mesh_particle_jets(&device, &mut model, &source.particle_jets, &[None])?;
    let buffer = InstanceBuffer::new(&device, 2)?;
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
    let draw = |transforms: &[Instance]| -> Result<[u8; 4]> {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let scene = SceneBatches {
            surfaces: &[],
            objects: Some(SceneInstances {
                buffer: &buffer,
                transforms,
                individual_draws: false,
                batches: &[InstanceBatch {
                    mesh: &model,
                    instances: 0..transforms.len() as u32,
                    opacity: 1.,
                }],
            }),
        };
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            &camera,
            &scene,
            SceneLight {
                shadows: false,
                ..Default::default()
            },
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
        let rgba = *pixel
            .slice(..)
            .get_mapped_range()?
            .first_chunk::<4>()
            .unwrap();
        pixel.unmap();
        Ok(rgba)
    };
    let owner = Instance::new([0.; 3], 1., 0.);
    let stop = Some([1., 0., 51., 1.]);
    let stopped = owner.with_particle_jet(1.25, stop);
    let active = owner.with_particle_jet(1.25, None);
    let blue = draw(&[stopped])?;
    let red = draw(&[active])?;
    assert!(blue[2] > blue[0], "{blue:?}");
    assert!(red[0] > red[2], "{red:?}");
    assert_eq!(draw(&[owner.with_particle_jet(0.25, stop)])?, red);
    assert_eq!(draw(&[owner.with_particle_jet(2.25, None)])?, blue);
    assert_eq!(
        draw(&[owner.with_particle_jet(1.25, Some([1., 0., 51., 0.]))])?,
        blue
    );
    assert_eq!(
        draw(&[owner.with_particle_jet(0.25, Some([1., 0., 51., 0.]))])?,
        red
    );
    // Stretching the timeline leaves a gap between successive births.
    assert_eq!(
        draw(&[owner.with_particle_jet(1.25, Some([2., 0., 2., 1.]))])?,
        blue
    );
    assert_eq!(
        draw(&[owner.with_particle_jet(2.25, Some([2., 0., 2., 1.]))])?,
        red
    );
    assert_eq!(draw(&[stopped, active])?, red);
    assert_eq!(draw(&[active, stopped])?, red);
    Ok(())
}
