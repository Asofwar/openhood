use oh_dbpf::Tgi;
use oh_formats::types;
use oh_render::{
    character_material::Compositor,
    preview::{prepare_texture, wgpu, OrbitCamera, PreviewRenderer, RenderTarget},
};
use oh_tools::lot_data::prepare_terrain;
use oh_world::lot::{AssetKey, LotSpec, MaterialSpec, TerrainLayer, TerrainSpec};

#[test]
fn resolves_only_used_materials_and_reports_missing_images() -> anyhow::Result<()> {
    let lot = lot(false);
    let mut looked_up = Vec::new();
    let preview = prepare_terrain(&lot, 1, |key| {
        looked_up.push(key.instance);
        anyhow::bail!("missing texture")
    })?;
    assert_eq!(looked_up, [1, 2]);
    assert_eq!(
        preview.texture_errors.keys().copied().collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(preview.mesh.center, [2., 0., 1.]);
    let mut invalid = lot;
    invalid.terrain.layers[0].coverage.pop();
    assert!(prepare_terrain(&invalid, 1, |_| unreachable!()).is_err());
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn painted_terrain_matches_coverage_and_renders_without_chunk_seams() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let bc = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: bc,
        ..Default::default()
    }))?;
    println!(
        "Adapter: {}, BC: {}",
        adapter.get_info().name,
        !bc.is_empty()
    );
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let compositor = Compositor::new(&device, 1024 * 1024);
    let renderer = PreviewRenderer::new(&device, &queue);
    let target = RenderTarget::new(&device, [192, 160]);
    let dds = red_dds();
    for compressed in [false, true]
        .into_iter()
        .filter(|&value| !value || !bc.is_empty())
    {
        for slope in [false, true] {
            let lot = lot(slope);
            let preview = prepare_terrain(&lot, 1, |key| {
                anyhow::ensure!(key.instance == 1, "missing blue texture");
                prepare_texture(&dds, compressed)
            })?;
            assert_eq!(preview.texture_errors.len(), 1);
            assert_eq!(preview.mesh.parts.len(), 2);
            let paint = preview.paint(&device, &queue, &compositor, [65, 65])?;
            let atlas = read_texture(&device, &queue, paint.texture())?;
            let center = atlas[32 * 65 + 32];
            // The center covers (127 + 191) / 2 out of 255, blended in linear light.
            for (actual, expected) in center.into_iter().zip([165u8, 0, 207, 255]) {
                assert!(actual.abs_diff(expected) <= 2, "center: {center:?}");
            }
            assert!(atlas[0][0] > 245 && atlas[64][2] > 245);
            assert!(atlas[64 * 65 + 32][2] > atlas[32][2]);
            let materials = renderer.bind_terrain_color(&device, paint);
            let mesh = renderer.upload(&device, &preview.mesh, &materials, &[Some(0); 2])?;
            let mut camera = OrbitCamera::default();
            for (dx, dy) in [(0., 55.), (95., 5.), (115., -10.)] {
                camera.orbit(dx, dy);
                renderer.draw(&device, &queue, &target, &mesh, &camera, false);
                let pixels = read_texture(&device, &queue, target.color.texture())?;
                let background = pixels[0];
                assert!(
                    pixels
                        .iter()
                        .filter(|p| i32::from(p[0]) - i32::from(p[2]) > 80)
                        .count()
                        > 100
                );
                assert!(
                    pixels
                        .iter()
                        .filter(|p| i32::from(p[2]) - i32::from(p[0]) > 80)
                        .count()
                        > 100
                );
                let mut wide_rows = 0;
                for row in pixels.chunks_exact(target.size[0] as usize) {
                    if let (Some(first), Some(last)) = (
                        row.iter().position(|p| *p != background),
                        row.iter().rposition(|p| *p != background),
                    ) {
                        wide_rows += usize::from(last - first > 25);
                        assert!(row[first..=last].iter().all(|p| *p != background));
                    }
                }
                assert!(wide_rows > 30);
            }
        }
    }
    assert!(pollster::block_on(validation.pop()).is_none());
    Ok(())
}

fn lot(slope: bool) -> LotSpec {
    let material = |id, color| MaterialSpec {
        id,
        color,
        texture: Some(AssetKey(Tgi {
            type_id: types::DDS,
            group: 0,
            instance: u64::from(id),
        })),
    };
    LotSpec {
        version: 1,
        size: [2, 1],
        cell_size: 2.,
        terrain: TerrainSpec {
            heights: if slope {
                vec![0., 0.2, 0.4, 0.4, 0.6, 0.8]
            } else {
                vec![0.; 6]
            },
            material: 1,
            layers: vec![TerrainLayer {
                material: 2,
                coverage: vec![0, 127, 255, 0, 191, 255],
            }],
        },
        materials: vec![
            material(1, [255, 0, 0, 255]),
            material(2, [0, 0, 255, 255]),
            material(3, [0; 4]),
        ],
        levels: Vec::new(),
        rooms: Vec::new(),
        walls: Vec::new(),
        floors: Vec::new(),
        roofs: Vec::new(),
        objects: Vec::new(),
    }
}

fn red_dds() -> Vec<u8> {
    let mut dds = vec![0; 128];
    dds[..4].copy_from_slice(b"DDS ");
    for (offset, value) in [
        (4, 124u32),
        (8, 0x1007),
        (12, 4),
        (16, 4),
        (76, 32),
        (80, 4),
    ] {
        dds[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    dds[84..88].copy_from_slice(b"DXT1");
    dds.extend([0, 0xf8, 0xe0, 7, 0, 0, 0, 0]);
    dds
}

fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> anyhow::Result<Vec<[u8; 4]>> {
    let size = texture.size();
    let row_bytes = size.width * 4;
    let pitch =
        row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Terrain test readback"),
        size: u64::from(pitch) * u64::from(size.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(pitch),
                rows_per_image: None,
                offset: 0,
            },
        },
        size,
    );
    queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receive.recv_timeout(std::time::Duration::from_secs(3))??;
    let view = buffer.slice(..).get_mapped_range()?;
    Ok(view
        .chunks_exact(pitch as usize)
        .flat_map(|row| row[..row_bytes as usize].as_chunks::<4>().0.iter().copied())
        .collect())
}
