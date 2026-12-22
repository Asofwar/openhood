//! The tiled world routing graph.

use thiserror::Error;

/// World routing resource type.
pub const TYPE_ID: u32 = 0x05CD_4BB3;

/// A decoded world routing graph with dense node indices.
#[derive(Debug)]
pub struct Graph {
    /// Tile columns and rows.
    pub dimensions: [u32; 2],
    /// Vertices in tile and local-index order.
    pub nodes: Vec<Node>,
}

/// One vertex in a routing tile.
#[derive(Debug)]
pub struct Node {
    /// Tile column and row.
    pub tile: [u32; 2],
    /// Quantized position inside the tile.
    pub point: [u8; 2],
    /// Vertex kind and flags in the low byte, the ground surface in the high one.
    pub usage: u16,
    /// Outgoing paths.
    pub edges: Vec<Edge>,
}

/// An outgoing path to another vertex in the same graph.
#[derive(Debug, PartialEq, Eq)]
pub struct Edge {
    /// Dense target index in the graph's node list.
    pub target: usize,
    /// Raw path kind byte, zero when a version 1 vertex stores none. The graph
    /// consumer determines its admissibility.
    pub kind: u8,
}

/// Failure to decode the routing graph.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("truncated world routing graph")]
    Truncated,
    #[error("invalid world routing grid")]
    Grid,
    #[error("invalid world routing tile {0}")]
    Tile(usize),
    #[error("invalid vertex {1} in world routing tile {0}")]
    Vertex(usize, usize),
    #[error("invalid world routing target for tile {0}, vertex {1}")]
    Target(usize, usize),
}

const HEADER: usize = 12;
const TILE_INDEX_BYTES: usize = 4;
const VERTEX_INDEX_BYTES: usize = 2;
const MAX_TILE_VERTICES: usize = 1024;

/// Decodes a world routing graph and validates all cross-tile endpoints.
pub fn parse(data: &[u8]) -> Result<Graph, Error> {
    let version = word32(data, 0).ok_or(Error::Truncated)?;
    // The original refuses no version number.
    let layout = if version < 2 {
        Layout::First
    } else {
        Layout::Second
    };
    let dimensions = [
        word32(data, 4).ok_or(Error::Truncated)?,
        word32(data, 8).ok_or(Error::Truncated)?,
    ];
    let [columns, rows] = dimensions.map(|size| size as usize);
    if columns == 0 || rows == 0 {
        return Err(Error::Grid);
    }
    let tile_count = columns.checked_mul(rows).ok_or(Error::Grid)?;
    let index_end = tile_count
        .checked_mul(TILE_INDEX_BYTES)
        .and_then(|length| HEADER.checked_add(length))
        .ok_or(Error::Grid)?;
    let index = data.get(HEADER..index_end).ok_or(Error::Truncated)?;
    let tiles = data.get(index_end..).ok_or(Error::Truncated)?;
    if word32(index, 0) != Some(0) {
        return Err(Error::Tile(0));
    }
    let mut tile_starts = Vec::with_capacity(tile_count + 1);
    let mut nodes = Vec::new();
    for tile in 0..tile_count {
        tile_starts.push(nodes.len());
        let bytes = tile_bytes(index, tiles, tile)?;
        let vertex_count = word16(bytes, 0).ok_or(Error::Tile(tile))? as usize;
        let data_start = 2 + VERTEX_INDEX_BYTES * vertex_count;
        if vertex_count > MAX_TILE_VERTICES
            || first_vertex_offset(bytes, vertex_count) != Some(data_start)
        {
            return Err(Error::Tile(tile));
        }
        let coords = [(tile % columns) as u32, (tile / columns) as u32];
        for vertex in 0..vertex_count {
            let entry = layout.vertex(bytes, data_start, tile, vertex, vertex_count)?;
            nodes.push(Node {
                tile: coords,
                point: entry.point,
                usage: entry.usage,
                edges: Vec::new(),
            });
        }
    }
    tile_starts.push(nodes.len());

    for tile in 0..tile_count {
        let bytes = tile_bytes(index, tiles, tile)?;
        let vertex_count = tile_starts[tile + 1] - tile_starts[tile];
        let data_start = 2 + VERTEX_INDEX_BYTES * vertex_count;
        for vertex in 0..vertex_count {
            let entry = layout.vertex(bytes, data_start, tile, vertex, vertex_count)?;
            let mut edges = Vec::with_capacity(entry.targets.len() / 2);
            for (edge, target) in entry.targets.chunks_exact(2).enumerate() {
                let target = u16::from_le_bytes([target[0], target[1]]);
                let dx = isize::from(((target >> 10) & 7) as u8) - 3;
                let dz = isize::from((target >> 13) as u8) - 3;
                let x = (tile % columns)
                    .checked_add_signed(dx)
                    .filter(|&x| x < columns);
                let z = (tile / columns)
                    .checked_add_signed(dz)
                    .filter(|&z| z < rows);
                let target_tile = x
                    .zip(z)
                    .map(|(x, z)| z * columns + x)
                    .ok_or(Error::Target(tile, vertex))?;
                let target_index = tile_starts[target_tile] + usize::from(target & 0x03ff);
                if target_index >= tile_starts[target_tile + 1] {
                    return Err(Error::Target(tile, vertex));
                }
                edges.push(Edge {
                    target: target_index,
                    kind: entry.kinds.get(edge).copied().unwrap_or_default(),
                });
            }
            nodes[tile_starts[tile] + vertex].edges = edges;
        }
    }
    Ok(Graph { dimensions, nodes })
}

fn tile_bytes<'a>(index: &[u8], tiles: &'a [u8], tile: usize) -> Result<&'a [u8], Error> {
    let index_offset = tile * TILE_INDEX_BYTES;
    let start = word32(index, index_offset).ok_or(Error::Tile(tile))? as usize;
    let end = word32(index, index_offset + TILE_INDEX_BYTES).map_or(tiles.len(), |x| x as usize);
    tiles.get(start..end).ok_or(Error::Tile(tile))
}

fn first_vertex_offset(bytes: &[u8], count: usize) -> Option<usize> {
    if count == 0 {
        Some(bytes.len())
    } else {
        word16(bytes, 2).map(usize::from)
    }
}

/// The two serialized vertex layouts.
#[derive(Clone, Copy)]
enum Layout {
    First,
    Second,
}

struct Vertex<'a> {
    usage: u16,
    point: [u8; 2],
    targets: &'a [u8],
    kinds: &'a [u8],
}

impl Layout {
    fn vertex(
        self,
        bytes: &[u8],
        data_start: usize,
        tile: usize,
        vertex: usize,
        vertex_count: usize,
    ) -> Result<Vertex<'_>, Error> {
        let offset = 2 + vertex * VERTEX_INDEX_BYTES;
        let error = || Error::Vertex(tile, vertex);
        let start = usize::from(word16(bytes, offset).ok_or_else(error)?);
        let end = if vertex + 1 == vertex_count {
            bytes.len()
        } else {
            usize::from(word16(bytes, offset + VERTEX_INDEX_BYTES).ok_or_else(error)?)
        };
        let entry = bytes.get(start..end).ok_or_else(error)?;
        let (usage, point, paths, has_kinds) = match (self, entry) {
            (Self::First, &[_, usage, x, z, ref paths @ ..]) => {
                (first_version_usage(usage), [x, z], paths, usage & 0x40 != 0)
            }
            (Self::Second, &[_, low, high, x, z, ref paths @ ..]) => {
                (u16::from_le_bytes([low, high]), [x, z], paths, true)
            }
            _ => return Err(error()),
        };
        let count = usize::from(entry[0]);
        let kinds = if has_kinds { count } else { 0 };
        if start < data_start || paths.len() != 2 * count + kinds {
            return Err(error());
        }
        let (targets, kinds) = paths.split_at(2 * count);
        Ok(Vertex {
            usage,
            point,
            targets,
            kinds,
        })
    }
}

/// The original widens the usage of version 1 on load. For the other kinds it
/// asks the terrain for the surface, which is zero in every version 2 graph.
fn first_version_usage(usage: u8) -> u16 {
    let surface = match usage & 0x1f {
        1 => 40,
        7 => 10,
        13 => 31,
        _ => 0,
    };
    u16::from_le_bytes([usage, surface])
}

fn word16(bytes: &[u8], offset: usize) -> Option<u16> {
    let field = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([field[0], field[1]]))
}

fn word32(bytes: &[u8], offset: usize) -> Option<u32> {
    let field = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([field[0], field[1], field[2], field[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_tiles() -> Vec<u8> {
        let mut graph = Vec::new();
        for field in [2u32, 2, 1, 0, 12] {
            graph.extend_from_slice(&field.to_le_bytes());
        }
        graph.extend_from_slice(&[1, 0, 4, 0, 1, 0x41, 0x28, 248, 64, 0, 0x70, 2]);
        graph.extend_from_slice(&[1, 0, 4, 0, 1, 66, 0, 8, 64, 0, 0x68, 1]);
        graph
    }

    #[test]
    fn decodes_tile_local_offsets_and_cross_tile_paths() {
        let graph = parse(&two_tiles()).unwrap();
        assert_eq!(graph.dimensions, [2, 1]);
        assert_eq!(graph.nodes.len(), 2);
        let left = &graph.nodes[0];
        assert_eq!(left.tile, [0, 0]);
        assert_eq!(left.point, [248, 64]);
        assert_eq!(left.usage, 0x2841);
        assert_eq!(left.edges, [Edge { target: 1, kind: 2 }]);
        let right = &graph.nodes[1];
        assert_eq!(right.tile, [1, 0]);
        assert_eq!(right.point, [8, 64]);
        assert_eq!(right.edges, [Edge { target: 0, kind: 1 }]);
    }

    /// The first version keeps one usage byte in a vertex.
    fn first_version() -> Vec<u8> {
        let mut graph = Vec::new();
        for field in [1u32, 2, 1, 0, 11] {
            graph.extend_from_slice(&field.to_le_bytes());
        }
        graph.extend_from_slice(&[1, 0, 4, 0, 1, 0x4d, 248, 64, 0, 0x70, 2]);
        // Without usage bit 6 the vertex stores no path kinds.
        graph.extend_from_slice(&[1, 0, 4, 0, 1, 0x10, 8, 64, 0, 0x68]);
        graph
    }

    #[test]
    fn reads_the_first_version_as_the_second() {
        let graph = parse(&first_version()).unwrap();
        assert_eq!(graph.dimensions, [2, 1]);
        let [left, right] = &graph.nodes[..] else {
            panic!("two vertices");
        };
        assert_eq!((left.usage, left.point), (0x1f4d, [248, 64]));
        assert_eq!(left.edges, [Edge { target: 1, kind: 2 }]);
        assert_eq!((right.usage, right.point), (0x10, [8, 64]));
        assert_eq!(right.edges, [Edge { target: 0, kind: 0 }]);

        for (usage, stored) in [(0x41, 0x2841), (0x47, 0x0a47), (0x50, 0x50), (0xcd, 0x1fcd)] {
            let mut bytes = first_version();
            bytes[25] = usage;
            assert_eq!(parse(&bytes).unwrap().nodes[0].usage, stored);
        }
        let mut bytes = first_version();
        bytes.pop();
        assert_eq!(parse(&bytes).unwrap_err(), Error::Vertex(1, 0));
    }

    #[test]
    fn an_unknown_version_is_read_as_the_nearest_known_one() {
        let mut first = first_version();
        first[0] = 0;
        assert_eq!(parse(&first).unwrap().nodes[0].usage, 0x1f4d);
        let mut second = two_tiles();
        second[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&second).unwrap().nodes[0].usage, 0x2841);
    }

    #[test]
    fn rejects_out_of_bounds_edges_and_truncated_records() {
        let mut graph = two_tiles();
        graph[29] = 1;
        assert_eq!(parse(&graph).unwrap_err(), Error::Target(0, 0));
        let mut graph = two_tiles();
        graph[30] = 0x68;
        assert_eq!(parse(&graph).unwrap_err(), Error::Target(0, 0));
        let mut graph = two_tiles();
        graph.pop();
        assert_eq!(parse(&graph).unwrap_err(), Error::Vertex(1, 0));
        let mut graph = two_tiles();
        graph[16] = 0;
        assert_eq!(parse(&graph).unwrap_err(), Error::Tile(0));
    }

    proptest::proptest! {
        #[test]
        fn rejects_or_parses_perturbed_graphs_without_panicking(
            mutations in proptest::collection::vec((0..44usize, proptest::num::u8::ANY), 0..8)
        ) {
            let mut bytes = two_tiles();
            for (offset, value) in mutations {
                bytes[offset] = value;
            }
            let _ = parse(&bytes);
        }
    }
}
