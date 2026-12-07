use oh_formats::rcol::Mesh;
use oh_render::preview::{prepare_mesh, prepare_texture, PixelLayout};

#[test]
fn packs_triangle_vertices_and_wire_edges() {
    let mesh = Mesh {
        positions: vec![[0., 0., 0.], [2., 0., 0.], [0., 2., 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0., 0.], [1., 0.], [0., 1.]],
        indices: vec![0, 1, 2],
        ..Mesh::default()
    };
    let packed = prepare_mesh(&mesh).unwrap();
    assert_eq!(packed.vertices[1].position, [2., 0., 0.]);
    assert_eq!(packed.vertices[2].uv, [0., 1.]);
    assert_eq!(packed.triangles, [0, 1, 2]);
    assert_eq!(packed.lines, [0, 1, 1, 2, 2, 0]);
}

#[test]
fn dds_block_upload_and_cpu_fallback_keep_the_same_color() {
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
    let red_bc1 = [0, 0xf8, 0xe0, 7, 0, 0, 0, 0];
    dds.extend(red_bc1);

    let compressed = prepare_texture(&dds, true).unwrap();
    assert_eq!(compressed.layout, PixelLayout::Bc1);
    assert_eq!(compressed.data, red_bc1);
    assert_eq!(compressed.row_pitch, 8);
    let rgba = prepare_texture(&dds, false).unwrap();
    assert_eq!(rgba.layout, PixelLayout::Rgba8);
    assert_eq!(rgba.data, [255, 0, 0, 255].repeat(16));
    assert_eq!(rgba.row_pitch, 16);
}
