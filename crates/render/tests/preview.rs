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

#[test]
fn srgb_mip_chain_averages_in_linear_light_down_to_one_texel() {
    use oh_render::preview::PreparedTexture;
    // A 4x2 black/white checker with padded rows: every level must average to
    // linear 0.5 (sRGB 188), not the gamma-space 128 that makes minified finishes dark.
    let row = |first: u8| -> Vec<u8> {
        let mut bytes: Vec<u8> = (0..4)
            .flat_map(|x| {
                let c = if (x % 2 == 0) == (first == 0) { 0 } else { 255 };
                [c, c, c, 255]
            })
            .collect();
        bytes.extend([9; 8]);
        bytes
    };
    let texture = PreparedTexture {
        size: [4, 2],
        row_pitch: 24,
        layout: PixelLayout::Rgba8,
        data: [row(0), row(255)].concat(),
    };
    let chain = texture.srgb_mip_chain();
    let generated: usize = chain.iter().map(|(_, bytes)| bytes.len()).sum();
    assert_eq!(generated, 12);
    assert_eq!(
        texture.srgb_upload_bytes(),
        (texture.data.len() + generated) as u64
    );
    let sizes: Vec<_> = chain.iter().map(|(size, _)| *size).collect();
    assert_eq!(sizes, [[2, 1], [1, 1]]);
    for (_, bytes) in &chain {
        for texel in bytes.as_chunks::<4>().0 {
            assert_eq!(*texel, [188, 188, 188, 255]);
        }
    }

    let block = PreparedTexture {
        size: [4, 4],
        row_pitch: 8,
        layout: PixelLayout::Bc1,
        data: vec![0; 8],
    };
    assert!(block.srgb_mip_chain().is_empty());
    assert_eq!(block.srgb_upload_bytes(), 8);
}

#[test]
fn a_compressed_texture_keeps_the_whole_blocks_of_its_smaller_levels() {
    use oh_render::preview::prepare_texture_levels;
    // 16, 8 and 4 texels wide, then two levels that are smaller than a block.
    let mut dds = vec![0; 128];
    dds[..4].copy_from_slice(b"DDS ");
    for (offset, value) in [
        (4, 124_u32),
        (8, 0x0002_1007),
        (12, 16),
        (16, 16),
        (20, 128),
        (28, 5),
        (76, 32),
        (80, 4),
        (108, 0x0040_1008),
    ] {
        dds[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    dds[84..88].copy_from_slice(b"DXT1");
    for (level, blocks) in [16, 4, 1, 1, 1].into_iter().enumerate() {
        dds.resize(dds.len() + blocks * 8, level as u8);
    }
    let (base, levels) = prepare_texture_levels(&dds, true).unwrap();
    assert_eq!((base.size, base.layout), ([16; 2], PixelLayout::Bc1));
    assert_eq!(levels, [([8; 2], vec![1; 32]), ([4; 2], vec![2; 8])]);
    // Without support for blocks the levels are made from the pixels.
    let (base, levels) = prepare_texture_levels(&dds, false).unwrap();
    assert_eq!(base.layout, PixelLayout::Rgba8);
    assert_eq!(levels.len(), 4);
}
