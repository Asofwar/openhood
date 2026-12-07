use oh_dbpf::Tgi;
use oh_formats::{geom, rcol::DIFFUSE_MAP, types};
use proptest::prelude::*;

const SKIN: Tgi = Tgi {
    type_id: types::BONE,
    group: 2,
    instance: 7,
};
const DIFFUSE: Tgi = Tgi {
    type_id: types::DDS,
    group: 3,
    instance: 8,
};

#[test]
fn decodes_wrapped_geometry_with_multiple_uvs_and_stable_ids() {
    let fixture = fixture(true);
    let wrapped = rcol(&fixture.bytes);
    let mesh = geom::parse(&wrapped).unwrap();
    assert_eq!(mesh.version, 5);
    assert_eq!(mesh.vertex_count, 3);
    assert_eq!(mesh.vertex_stride, 64);
    assert_eq!(mesh.vertex_bytes.len(), 3 * mesh.vertex_stride);
    assert_eq!(mesh.indices, [0, 2, 1]);
    assert_eq!(
        mesh.positions.as_deref(),
        Some(&[[1., 2., 3.], [3., 2., 3.], [1., 4., 3.]][..])
    );
    assert_eq!(mesh.normals.as_deref(), Some(&[[0., 0., 1.]; 3][..]));
    assert_eq!(
        mesh.uv_channels,
        [
            vec![[0., 0.], [1., 0.], [0., 1.]],
            vec![[0.25, 0.75], [0.75, 0.75], [0.25, 0.25]],
        ]
    );
    assert_eq!(mesh.vertex_ids.as_deref(), Some(&[900, 15, 301][..]));
    assert_eq!(
        mesh.bone_indices.as_deref(),
        Some(&[[0, 1, 255, 255]; 3][..])
    );
    assert_eq!(
        mesh.bone_weights.as_deref(),
        Some(
            &[
                [0.75, 0.25, 0., 0.],
                [0.5, 0.5, 0., 0.],
                [0.25, 0.75, 0., 0.]
            ][..]
        )
    );
    assert_eq!(mesh.bone_hashes, [11, 22]);
    assert_eq!(mesh.skin_controller, Some(SKIN));
    assert_eq!(
        mesh.material.as_ref().unwrap().textures[0].parameter,
        DIFFUSE_MAP
    );
    assert_eq!(mesh.material.as_ref().unwrap().textures[0].texture, DIFFUSE);
    assert!(mesh.has_geometry());
}

#[test]
fn accepts_wide_indices_and_distinguishes_the_one_byte_placeholder() {
    let fixture = fixture_with_index_width(false, 4);
    let mesh = geom::parse(&fixture.bytes).unwrap();
    assert_eq!(mesh.index_width, 4);
    assert_eq!(mesh.indices, [0, 2, 1]);
    assert!(matches!(geom::parse(&[0]), Err(geom::Error::Placeholder)));
}

#[test]
fn keeps_missing_vertex_attributes_explicit() {
    let fixture = fixture(false);
    let mesh = geom::parse(&fixture.bytes).unwrap();
    assert!(mesh.has_geometry());
    assert!(mesh.normals.is_none());
    assert!(mesh.uv_channels.is_empty());
    assert!(mesh.vertex_ids.is_none());
    assert!(mesh.bone_indices.is_none());
    assert!(mesh.bone_weights.is_none());
}

#[test]
fn rejects_overrun_indices_out_of_range_bones_and_nonfinite_vertices() {
    let mut truncated = fixture(true);
    truncated.bytes[truncated.vertex_count..truncated.vertex_count + 4]
        .copy_from_slice(&4u32.to_le_bytes());
    assert!(geom::parse(&truncated.bytes).is_err());
    let mut unrelated_face = fixture(true);
    unrelated_face.bytes[unrelated_face.indices..unrelated_face.indices + 2]
        .copy_from_slice(&3u16.to_le_bytes());
    assert!(matches!(
        geom::parse(&unrelated_face.bytes),
        Err(geom::Error::VertexIndex { index: 3, .. })
    ));
    let mut invalid_bone = fixture(true);
    invalid_bone.bytes[invalid_bone.vertex + 12] = 3;
    assert!(matches!(
        geom::parse(&invalid_bone.bytes),
        Err(geom::Error::BoneIndex { index: 3, .. })
    ));
    let mut nonfinite = fixture(true);
    nonfinite.bytes[nonfinite.vertex..nonfinite.vertex + 4]
        .copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(geom::parse(&nonfinite.bytes).is_err());
}

struct Fixture {
    bytes: Vec<u8>,
    vertex_count: usize,
    vertex: usize,
    indices: usize,
}

fn fixture(full: bool) -> Fixture {
    fixture_with_index_width(full, 2)
}

fn fixture_with_index_width(full: bool, index_width: u8) -> Fixture {
    let mut bytes = b"GEOM".to_vec();
    words(&mut bytes, &[5, 0, 36, 10, 48]);
    bytes.extend(b"MTNF");
    words(&mut bytes, &[0, 16, 1, DIFFUSE_MAP, 4, 4, 32, 1, 0, 0, 0]);
    words(&mut bytes, &[8, 9]);
    let vertex_count = bytes.len();
    let mut attributes = vec![(1, 1, 12)];
    if full {
        attributes.extend([
            (4, 2, 4),
            (3, 1, 8),
            (2, 1, 12),
            (10, 4, 4),
            (5, 1, 16),
            (3, 1, 8),
        ]);
    }
    words(&mut bytes, &[3, attributes.len() as u32]);
    for (usage, kind, width) in attributes {
        words(&mut bytes, &[usage, kind]);
        bytes.push(width);
    }
    let vertex = bytes.len();
    for (i, (x, y)) in [(1.0f32, 2.0f32), (3., 2.), (1., 4.)]
        .into_iter()
        .enumerate()
    {
        floats(&mut bytes, &[x, y, 3.]);
        if full {
            bytes.extend([0, 1, 255, 255]);
            floats(&mut bytes, &[[0., 0.], [1., 0.], [0., 1.]][i]);
            floats(&mut bytes, &[0., 0., 1.]);
            words(&mut bytes, &[[900, 15, 301][i]]);
            floats(
                &mut bytes,
                &[
                    [0.75, 0.25, 0., 0.],
                    [0.5, 0.5, 0., 0.],
                    [0.25, 0.75, 0., 0.],
                ][i],
            );
            floats(&mut bytes, &[[0.25, 0.75], [0.75, 0.75], [0.25, 0.25]][i]);
        }
    }
    words(&mut bytes, &[1]);
    bytes.push(index_width);
    words(&mut bytes, &[3]);
    let indices = bytes.len();
    if index_width == 2 {
        bytes.extend([0u16, 2, 1].into_iter().flat_map(u16::to_le_bytes));
    } else {
        words(&mut bytes, &[0, 2, 1]);
    }
    words(&mut bytes, &[0, 2, 11, 22]);
    let table_offset = (bytes.len() - 12) as u32;
    bytes[8..12].copy_from_slice(&table_offset.to_le_bytes());
    words(&mut bytes, &[2]);
    for key in [SKIN, DIFFUSE] {
        words(&mut bytes, &[key.type_id, key.group]);
        bytes.extend(key.instance.to_le_bytes());
    }
    Fixture {
        bytes,
        vertex_count,
        vertex,
        indices,
    }
}

fn rcol(geom: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    words(
        &mut data,
        &[3, 1, 0, 0, 1, 0, 0, 0, 0, 44, geom.len() as u32],
    );
    data.extend(geom);
    data
}

fn words(data: &mut Vec<u8>, words: &[u32]) {
    data.extend(words.iter().flat_map(|word| word.to_le_bytes()));
}

fn floats(data: &mut Vec<u8>, floats: &[f32]) {
    data.extend(floats.iter().flat_map(|value| value.to_le_bytes()));
}

proptest! {
    #[test]
    fn malformed_geometry_never_panics(
        bytes in prop::collection::vec(any::<u8>(), 0..512),
        edits in prop::collection::vec((any::<usize>(), any::<u8>()), 0..16),
    ) {
        let _ = geom::parse(&bytes);
        let mut geom = fixture(true).bytes;
        for (index, mask) in edits {
            let offset = index % geom.len();
            geom[offset] ^= mask;
        }
        let _ = geom::parse(&geom);
    }
}
