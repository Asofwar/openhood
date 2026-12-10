use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{
    rcol::{Mesh, MeshPart},
    types,
};
use oh_render::preview::{prepare_mesh, prepare_texture};
use oh_tools::viewer_data::{ModelPreview, PreviewLod};

pub(super) const NAME: &str = "Synthetic calibration cube";
pub(super) const KEY: Tgi = Tgi {
    type_id: types::MLOD,
    group: 0,
    instance: 1,
};

pub(super) fn cube(bc: bool) -> Result<ModelPreview> {
    let texture_key = Tgi {
        type_id: types::DDS,
        group: 0,
        instance: 1,
    };
    let image = prepare_texture(&checker(), bc)?;
    Ok(ModelPreview {
        model: KEY,
        name: NAME.into(),
        lods: vec![cube_lod(0, 2)?, cube_lod(1, 1)?],
        images: vec![image],
        texture_keys: vec![texture_key],
    })
}

fn cube_lod(id: u32, divisions: u32) -> Result<PreviewLod> {
    let mut mesh = Mesh::default();
    for (axis, direction) in [(0, 1.), (0, -1.), (1, 1.), (1, -1.), (2, 1.), (2, -1.)] {
        let mut normal = [0.; 3];
        normal[axis] = direction;
        for x in 0..divisions {
            for y in 0..divisions {
                let start = mesh.positions.len() as u32;
                for (u, v) in [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)] {
                    let (u, v) = (u as f32 / divisions as f32, v as f32 / divisions as f32);
                    let mut point = normal;
                    point[(axis + 1) % 3] = direction * (2. * u - 1.);
                    point[(axis + 2) % 3] = 2. * v - 1.;
                    mesh.positions.push(point);
                    mesh.normals.push(normal);
                    mesh.uvs.push([u, 1. - v]);
                }
                mesh.indices
                    .extend([0, 1, 2, 0, 2, 3].map(|index| start + index));
            }
        }
    }
    mesh.parts.push(MeshPart {
        name: 0,
        indices: 0..mesh.indices.len(),
        flags: 0,
        materials: Vec::new(),
        textures: Vec::new(),
    });
    Ok(PreviewLod {
        id,
        mesh: prepare_mesh(&mesh)?,
        materials: vec![Some(0)],
        mirror_parts: Vec::new(),
    })
}

fn checker() -> Vec<u8> {
    let mut bytes = vec![0; 128];
    bytes[..4].copy_from_slice(b"DDS ");
    bytes[84..88].copy_from_slice(b"DXT1");
    for (offset, value) in [
        (4, 124u32),
        (8, 0x1007),
        (12, 128),
        (16, 128),
        (76, 32),
        (80, 4),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    for y in 0..32 {
        for x in 0..32 {
            let color: u16 = if x % 8 == 0 || y % 8 == 0 {
                0xA73C
            } else if (x / 8 + y / 8) % 2 == 0 {
                0x34B4
            } else {
                0x126B
            };
            bytes.extend(color.to_le_bytes());
            bytes.extend([0; 6]);
        }
    }
    bytes
}
