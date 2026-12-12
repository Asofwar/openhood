//! Quantized world collision triangles and their spatial index.

use super::{Error, Reader};
use crate::{rcol, types};

/// One of the 256-metre blocks of the world's collision surface.
#[derive(Debug)]
pub struct Chunk {
    /// Metres per signed coordinate in each axis.
    pub scale: [f32; 3],
    /// Inclusive quantized lower and upper bounds.
    pub bounds: [[i16; 3]; 2],
    /// Tree rooted at index zero.
    pub nodes: Vec<Node>,
    /// Signed coordinates relative to the centre of the block.
    pub vertices: Vec<[i16; 3]>,
    /// Vertex triples in leaf search order.
    pub triangles: Vec<[u16; 3]>,
}

/// A branch separates the lower child from the next node on the upper side.
/// Leaf ranges count triangles, not individual indices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Node {
    Split { axis: u8, plane: f32, child: u32 },
    Leaf { first: u32, count: u16 },
}

/// Parses the collision block in a PC world resource. See
/// `docs/formats/world-collision.md` for offsets and node packing.
pub fn parse(bytes: &[u8]) -> Result<Chunk, Error> {
    let container = rcol::parse(bytes)?;
    let block = container
        .chunks
        .iter()
        .find(|chunk| chunk.tgi.type_id == types::WORLD_TERRAIN_COLLISION)
        .ok_or(Error::Invalid("world collision RCOL block"))?;
    let mut data = Reader::new(block.data, "world collision");
    let version = data.word()?;
    if !(0x100..=0x1ff).contains(&version) {
        return Err(Error::Version {
            kind: "world collision",
            version,
        });
    }
    let (node_count, points, indices) = (data.count()?, data.count()?, data.count()?);
    let scale = [data.word()?, data.word()?, data.word()?].map(f32::from_bits);
    if !scale
        .iter()
        .all(|&s| s > 0. && (1. / s).is_finite() && (s * 65536.).is_finite())
    {
        return Err(Error::Invalid("world collision scale"));
    }
    let bounds = [vertex(&mut data)?, vertex(&mut data)?];
    if (0..3).any(|i| bounds[0][i] > bounds[1][i]) {
        return Err(Error::Invalid("world collision bounds"));
    }
    let size = node_count as u64 * 8 + points as u64 * 6 + indices as u64 * 2;
    if node_count == 0 || indices % 3 != 0 || size != data.remaining().len() as u64 {
        return Err(Error::Invalid("world collision table sizes"));
    }
    let nodes = read_nodes(&mut data, node_count, indices / 3)?;
    let mut vertices = Vec::with_capacity(points);
    for _ in 0..points {
        let v = vertex(&mut data)?;
        if (0..3).any(|i| v[i] < bounds[0][i] || v[i] > bounds[1][i]) {
            return Err(Error::Invalid("world collision vertex outside bounds"));
        }
        vertices.push(v);
    }
    let mut triangles = Vec::with_capacity(indices / 3);
    for _ in 0..indices / 3 {
        let face = [
            u16::from_le_bytes(data.array()?),
            u16::from_le_bytes(data.array()?),
            u16::from_le_bytes(data.array()?),
        ];
        if face.iter().any(|&i| usize::from(i) >= points) {
            return Err(Error::Invalid("world collision vertex index"));
        }
        triangles.push(face);
    }
    Ok(Chunk {
        scale,
        bounds,
        nodes,
        vertices,
        triangles,
    })
}

fn vertex(data: &mut Reader<'_>) -> Result<[i16; 3], Error> {
    Ok([
        i16::from_le_bytes(data.array()?),
        i16::from_le_bytes(data.array()?),
        i16::from_le_bytes(data.array()?),
    ])
}

fn read_nodes(data: &mut Reader<'_>, count: usize, faces: usize) -> Result<Vec<Node>, Error> {
    // Validate reachability, unique parentage and the depth limit once so
    // repeated ray queries only have to follow the selected path.
    let mut depths = vec![0_u8; count];
    depths[0] = 1;
    let mut nodes = Vec::with_capacity(count);
    for index in 0..count {
        let packed = data.word()?;
        let plane = f32::from_bits(data.word()?);
        let depth = depths[index];
        if depth == 0 {
            return Err(Error::Invalid("unreachable world collision node"));
        }
        nodes.push(match (packed & 3) as u8 {
            0 => {
                let first = packed >> 2 & 0xF_FFFF;
                let count = (packed >> 22) as u16;
                if first as usize + usize::from(count) > faces {
                    return Err(Error::Invalid("world collision triangle range"));
                }
                Node::Leaf { first, count }
            }
            tag => {
                let child = packed >> 2;
                let left = child as usize;
                if depth >= 64
                    || !plane.is_finite()
                    || left <= index
                    || left + 1 >= count
                    || depths[left] != 0
                    || depths[left + 1] != 0
                {
                    return Err(Error::Invalid("world collision split"));
                }
                depths[left..=left + 1].fill(depth + 1);
                Node::Split {
                    axis: tag - 1,
                    plane,
                    child,
                }
            }
        });
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fixture() -> Vec<u8> {
        let mut data = Vec::new();
        let words = [
            0x100,
            3,
            3,
            3,
            1_f32.to_bits(),
            0.25_f32.to_bits(),
            1_f32.to_bits(),
        ];
        data.extend(words.into_iter().flat_map(u32::to_le_bytes));
        data.extend(
            [-4_i16, -8, -4, 4, 8, 4]
                .into_iter()
                .flat_map(i16::to_le_bytes),
        );
        data.extend(
            [5_u32, 0_f32.to_bits(), 0, 0, 1 << 22, 0]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        data.extend(
            [-4_i16, -8, 0, 4, -8, 0, 4, 8, 4]
                .into_iter()
                .flat_map(i16::to_le_bytes),
        );
        data.extend([2_u16, 1, 0].into_iter().flat_map(u16::to_le_bytes));
        let header = [
            1,
            1,
            0,
            0,
            1,
            0,
            0,
            types::WORLD_TERRAIN_COLLISION,
            1,
            44,
            data.len() as u32,
        ];
        let mut rcol = header
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        rcol.extend(data);
        rcol
    }

    #[test]
    fn tree_keeps_empty_leaves_and_signed_vertices() {
        let chunk = parse(&fixture()).unwrap();
        assert_eq!(chunk.scale, [1., 0.25, 1.]);
        assert_eq!(chunk.bounds, [[-4, -8, -4], [4, 8, 4]]);
        assert_eq!(
            chunk.nodes,
            [
                Node::Split {
                    axis: 0,
                    plane: 0.,
                    child: 1
                },
                Node::Leaf { first: 0, count: 0 },
                Node::Leaf { first: 0, count: 1 },
            ]
        );
        assert_eq!(chunk.vertices[0], [-4, -8, 0]);
        assert_eq!(chunk.triangles, [[2, 1, 0]]);
    }

    #[test]
    fn rejects_a_cycle_overflow_bad_index_and_truncated_tables() {
        let valid = fixture();
        for end in 0..valid.len() {
            assert!(parse(&valid[..end]).is_err());
        }
        for (field, value) in [
            (0, 0x200),
            (4, u32::MAX),
            (8, u32::MAX),
            (12, 5),
            (16, 0),
            (20, f32::NAN.to_bits()),
            (40, 1),
            (40, 9),
            (44, f32::INFINITY.to_bits()),
            (48, 2 << 22),
            (56, (1 << 22) | 4),
        ] {
            let mut broken = valid.clone();
            broken[44 + field..48 + field].copy_from_slice(&value.to_le_bytes());
            assert!(parse(&broken).is_err(), "accepted field {field} = {value}");
        }
        let mut broken = valid;
        *broken.last_mut().unwrap() = 1;
        assert!(parse(&broken).is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_and_mutated_collision_tables_never_panic(
            bytes in prop::collection::vec(any::<u8>(), 0..300),
            mutations in prop::collection::vec((any::<usize>(), any::<u8>()), 0..16)
        ) {
            let _ = parse(&bytes);
            let mut valid = fixture();
            for (offset, byte) in mutations {
                let index = offset % valid.len();
                valid[index] = byte;
            }
            let _ = parse(&valid);
        }
    }
}
