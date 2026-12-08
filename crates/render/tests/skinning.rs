use glam::{Mat4, Vec3};
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::preview::{
    prepare_mesh, wgpu, Influence, PreviewRenderer, SkinningPipeline, Vertex,
};

fn fixture() -> (Mesh, Vec<Influence>) {
    let mesh = Mesh {
        positions: vec![
            [0., 1., 0.],
            [-1., 0., 0.],
            [0., 0., 0.],
            [0., 1., 0.],
            [0., 0., 0.],
            [1., 0., 0.],
        ],
        normals: vec![[0., 0.6, 0.8]; 6],
        uvs: vec![[0.25, 0.75]; 6],
        indices: vec![0, 1, 2, 3, 4, 5],
        parts: [0..3, 3..6]
            .into_iter()
            .map(|indices| MeshPart {
                name: 0,
                indices,
                flags: 0,
                materials: vec![],
                textures: vec![],
            })
            .collect(),
        ..Default::default()
    };
    let shared = Influence::new([0, 1, 0, 0], [2., 6., 0., 0.], 2).unwrap();
    let empty = Influence::new([0; 4], [0.; 4], 2).unwrap();
    let rigid = Influence::new([1; 4], [1., 0., 0., 0.], 2).unwrap();
    (mesh, vec![shared, empty, rigid, shared, rigid, empty])
}

#[test]
fn rejects_invalid_indices_and_weights() {
    for (joints, weights) in [
        ([2; 4], [1.; 4]),
        ([2; 4], [0.; 4]),
        ([0; 4], [-1.; 4]),
        ([0; 4], [f32::NAN; 4]),
        ([0; 4], [f32::INFINITY; 4]),
    ] {
        assert!(Influence::new(joints, weights, 2).is_err());
    }
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn gpu_matches_cpu_through_two_poses_and_restores_the_group_seam() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    println!("Adapter: {}", adapter.get_info().name);
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let renderer = PreviewRenderer::new(&device, &queue);
    let pipeline = SkinningPipeline::new(&device)?;
    let (mesh, influences) = fixture();
    let prepared = prepare_mesh(&mesh)?;
    let materials = renderer.bind_images(std::iter::empty());
    let (_mesh, skin) = pipeline.upload(
        &device,
        &renderer,
        &prepared,
        (&materials, &[None, None]),
        &influences,
        2,
    )?;
    let size = std::mem::size_of_val(prepared.vertices.as_slice()) as u64;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let rest = [Mat4::IDENTITY; 2];
    let poses = [
        rest,
        [Mat4::from_translation(Vec3::X), Mat4::from_rotation_z(0.8)],
        [
            Mat4::from_rotation_x(-0.6),
            Mat4::from_scale(Vec3::new(2., 0.5, 1.)),
        ],
        rest,
    ];
    for (index, matrices) in poses.iter().enumerate() {
        pipeline.dispatch(&device, &queue, &skin, matrices)?;
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(skin.vertices(), 0, &readback, 0, size);
        queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        receiver.recv()??;
        let view = slice.get_mapped_range()?;
        let actual: &[Vertex] = bytemuck::cast_slice(&view);
        let position = |v: &Vertex| Vec3::from_array(v.position);
        let normal = |v: &Vertex| Vec3::from_array(v.normal);
        for (vertex, (actual, source)) in actual.iter().zip(&prepared.vertices).enumerate() {
            let weights = [
                [0.25, 0.75],
                [0., 0.],
                [0., 1.],
                [0.25, 0.75],
                [0., 1.],
                [0., 0.],
            ][vertex];
            let mut expected_position = position(source);
            let mut expected_normal = normal(source);
            if weights != [0., 0.] {
                expected_position = matrices[0].transform_point3(expected_position) * weights[0]
                    + matrices[1].transform_point3(expected_position) * weights[1];
                expected_normal = (matrices[0]
                    .inverse()
                    .transpose()
                    .transform_vector3(expected_normal)
                    * weights[0]
                    + matrices[1]
                        .inverse()
                        .transpose()
                        .transform_vector3(expected_normal)
                        * weights[1])
                    .normalize();
            }
            assert!(position(actual).abs_diff_eq(expected_position, 1e-5));
            assert!(normal(actual).abs_diff_eq(expected_normal, 1e-5));
            assert_eq!(actual.uv, source.uv);
        }
        assert_eq!(actual[0].position, actual[3].position);
        assert_eq!(actual[0].normal, actual[3].normal);
        if index == 1 || index == 2 {
            assert!(position(&actual[0]).distance(position(&prepared.vertices[0])) > 0.1);
        }
        drop(view);
        readback.unmap();
    }
    assert!(pollster::block_on(scope.pop()).is_none());
    Ok(())
}
