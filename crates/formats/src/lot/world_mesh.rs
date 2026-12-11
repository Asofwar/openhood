//! Quantized geometry and material ranges for PC world terrain chunks.

use super::{Error, Reader};

const VERSION: u32 = 0x200;
const VERTEX_BYTES: usize = 8;
const INDEX_BYTES: usize = 2;
const RANGE_MIN_BYTES: usize = 19;

/// One terrain mesh in the coordinate system of its source chunk.
#[derive(Debug)]
pub struct Chunk {
    /// Quantized minimum and maximum XYZ coordinates.
    pub bounds: [[i16; 3]; 2],
    /// Decoded signed XYZ coordinates and signed height-morph lane in stored order.
    pub vertices: Vec<[i16; 4]>,
    /// Primary triangle-list indices in their authored order and winding.
    pub indices: Vec<u16>,
    /// Total index count after expanding all material ranges into triangles.
    pub expanded_index_count: usize,
    /// Material ranges in authored draw order. May be empty.
    pub ranges: Vec<Range>,
}

/// One terrain material range referencing the primary triangles of its chunk.
#[derive(Debug)]
pub struct Range {
    /// Quantized minimum and maximum XYZ coordinates.
    pub bounds: [[i16; 3]; 2],
    /// Two stored control bytes.
    pub flags: [u8; 2],
    /// Layer ordinals in the stored order.
    pub layers: Vec<u8>,
    /// Absolute primary triangle ordinals, including repeated references.
    pub triangles: Vec<u32>,
}

/// Decodes a v0x200 mesh chunk, consuming the entire resource.
pub fn parse(bytes: &[u8]) -> Result<Chunk, Error> {
    let mut reader = Reader::new(bytes, "world terrain mesh header");
    let version = reader.word()?;
    if version != VERSION {
        return Err(Error::Version {
            kind: "world terrain mesh",
            version,
        });
    }
    let vertex_count = reader.count()?;
    let index_count = reader.count()?;
    let expanded_index_count = reader.count()?;
    let range_count = reader.count()?;
    let bounds = read_bounds(&mut reader)?;
    if index_count % 3 != 0 {
        return Err(Error::Invalid("world terrain primary triangle count"));
    }

    let mut payload = Reader::new(reader.remaining(), "world terrain mesh payload");
    let vertex_bytes = take_elements(&mut payload, vertex_count, VERTEX_BYTES)?;
    let index_bytes = take_elements(&mut payload, index_count, INDEX_BYTES)?;
    if range_count > payload.remaining().len() / RANGE_MIN_BYTES {
        return Err(Error::Truncated("world terrain material ranges"));
    }

    let vertices = read_vertices(vertex_bytes, vertex_count, bounds)?;
    let indices = read_indices(index_bytes, index_count, vertex_count)?;

    let mut ranges = Vec::new();
    ranges
        .try_reserve_exact(range_count)
        .map_err(crate::rcol::Error::from)?;
    let mut material = Reader::new(payload.remaining(), "world terrain material range");
    let mut remaining_expanded = expanded_index_count;
    for _ in 0..range_count {
        ranges.push(read_range(
            &mut material,
            index_count / 3,
            &mut remaining_expanded,
        )?);
    }
    if remaining_expanded != 0 {
        return Err(Error::Invalid("world terrain expanded index count"));
    }
    if !material.remaining().is_empty() {
        return Err(Error::Invalid("world terrain mesh trailer"));
    }

    Ok(Chunk {
        bounds,
        vertices,
        indices,
        expanded_index_count,
        ranges,
    })
}

fn take_elements<'a>(
    reader: &mut Reader<'a>,
    count: usize,
    size: usize,
) -> Result<&'a [u8], Error> {
    let length = count
        .checked_mul(size)
        .ok_or(Error::Invalid("world terrain mesh count overflow"))?;
    Ok(reader.take(length)?)
}

fn read_bounds(reader: &mut Reader<'_>) -> Result<[[i16; 3]; 2], Error> {
    let mut bounds = [[0; 3]; 2];
    for point in &mut bounds {
        for coordinate in point {
            *coordinate = i16::from_le_bytes(reader.array()?);
        }
    }
    let [minimum, maximum] = bounds;
    if minimum.into_iter().zip(maximum).any(|(min, max)| min > max) {
        return Err(Error::Invalid("world terrain quantized bounds"));
    }
    Ok(bounds)
}

fn read_vertices(
    bytes: &[u8],
    count: usize,
    [minimum, maximum]: [[i16; 3]; 2],
) -> Result<Vec<[i16; 4]>, Error> {
    let mut reader = Reader::new(bytes, "world terrain vertex deltas");
    let mut vertices = Vec::new();
    vertices
        .try_reserve_exact(count)
        .map_err(crate::rcol::Error::from)?;
    let mut previous = [0u16; 4];
    for _ in 0..count {
        for lane in &mut previous {
            *lane = lane.wrapping_add(u16::from_le_bytes(reader.array()?));
        }
        let vertex = previous.map(|lane| lane as i16);
        if (0..3).any(|axis| vertex[axis] < minimum[axis] || vertex[axis] > maximum[axis]) {
            return Err(Error::Invalid(
                "world terrain vertex outside quantized bounds",
            ));
        }
        vertices.push(vertex);
    }
    Ok(vertices)
}

fn read_indices(bytes: &[u8], count: usize, vertex_count: usize) -> Result<Vec<u16>, Error> {
    let mut reader = Reader::new(bytes, "world terrain primary index deltas");
    let mut indices = Vec::new();
    indices
        .try_reserve_exact(count)
        .map_err(crate::rcol::Error::from)?;
    let mut previous = 0u16;
    for _ in 0..count {
        previous = previous.wrapping_add(u16::from_le_bytes(reader.array()?));
        if usize::from(previous) >= vertex_count {
            return Err(Error::Invalid(
                "world terrain primary index outside vertex array",
            ));
        }
        indices.push(previous);
    }
    Ok(indices)
}

fn read_range(
    reader: &mut Reader<'_>,
    primary_triangles: usize,
    remaining_expanded: &mut usize,
) -> Result<Range, Error> {
    let bounds = read_bounds(reader)?;
    let flags = reader.array()?;
    let [layer_count] = reader.array()?;
    if layer_count > 4 {
        return Err(Error::Invalid("world terrain material range layer count"));
    }
    let layers = reader.take(usize::from(layer_count))?;
    let count = reader.count()?;
    *remaining_expanded = count
        .checked_mul(3)
        .and_then(|expanded| remaining_expanded.checked_sub(expanded))
        .ok_or(Error::Invalid("world terrain expanded index count"))?;
    let bytes = take_elements(reader, count, 4)?;
    let mut values = Reader::new(bytes, "world terrain material triangle ordinals");
    let mut triangles = Vec::new();
    triangles
        .try_reserve_exact(count)
        .map_err(crate::rcol::Error::from)?;
    for _ in 0..count {
        let triangle = values.word()?;
        if triangle as usize >= primary_triangles {
            return Err(Error::Invalid(
                "world terrain triangle ordinal outside primary array",
            ));
        }
        triangles.push(triangle);
    }
    Ok(Range {
        bounds,
        flags,
        layers: layers.to_vec(),
        triangles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const BOUNDS: [[i16; 3]; 2] = [[i16::MIN, -20, -5], [i16::MAX, 30, 9]];
    const VERTICES: [[i16; 4]; 3] = [
        [i16::MAX, -20, -5, i16::MIN],
        [i16::MIN, 30, 9, i16::MAX],
        [i16::MIN + 1, 12, 1, -1],
    ];
    const PRIMARY: [u16; 6] = [2, 0, 1, 1, 0, 0];
    const VERTEX_END: usize = 32 + VERTICES.len() * VERTEX_BYTES;
    const PRIMARY_END: usize = VERTEX_END + PRIMARY.len() * INDEX_BYTES;

    fn fixture(with_ranges: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        for word in [
            VERSION,
            3,
            6,
            if with_ranges { 9 } else { 0 },
            u32::from(with_ranges) * 2,
        ] {
            bytes.extend(word.to_le_bytes());
        }
        for axis in BOUNDS.into_iter().flatten() {
            bytes.extend(axis.to_le_bytes());
        }
        let mut previous = [0u16; 4];
        for vertex in VERTICES {
            for (value, lane) in vertex.into_iter().zip(&mut previous) {
                let stored = value as u16;
                bytes.extend(stored.wrapping_sub(*lane).to_le_bytes());
                *lane = stored;
            }
        }
        let mut previous = 0u16;
        for index in PRIMARY {
            bytes.extend(index.wrapping_sub(previous).to_le_bytes());
            previous = index;
        }
        if with_ranges {
            for (flags, layers, triangles) in [
                ([7, 3], &[2, 0][..], &[1u32, 0][..]),
                ([4, 0], &[3][..], &[0][..]),
            ] {
                for axis in BOUNDS.into_iter().flatten() {
                    bytes.extend(axis.to_le_bytes());
                }
                bytes.extend(flags);
                bytes.push(layers.len() as u8);
                bytes.extend_from_slice(layers);
                bytes.extend((triangles.len() as u32).to_le_bytes());
                for triangle in triangles {
                    bytes.extend(triangle.to_le_bytes());
                }
            }
        }
        bytes
    }

    #[test]
    fn decodes_wrapping_vertex_and_index_deltas_without_material_ranges() -> Result<(), Error> {
        let mesh = parse(&fixture(false))?;
        assert_eq!(mesh.bounds, BOUNDS);
        assert_eq!(mesh.vertices, VERTICES);
        assert_eq!(mesh.indices, PRIMARY);
        assert_eq!(mesh.expanded_index_count, 0);
        assert!(mesh.ranges.is_empty());
        Ok(())
    }

    #[test]
    fn retains_ordered_layer_and_triangle_references_in_material_ranges() -> Result<(), Error> {
        let mesh = parse(&fixture(true))?;
        assert_eq!(mesh.expanded_index_count, 9);
        assert_eq!(mesh.ranges.len(), 2);
        assert_eq!(mesh.ranges[0].bounds, BOUNDS);
        assert_eq!(mesh.ranges[0].flags, [7, 3]);
        assert_eq!(mesh.ranges[0].layers, [2, 0]);
        assert_eq!(mesh.ranges[0].triangles, [1, 0]);
        assert_eq!(mesh.ranges[1].flags, [4, 0]);
        assert_eq!(mesh.ranges[1].layers, [3]);
        assert_eq!(mesh.ranges[1].triangles, [0]);
        Ok(())
    }

    #[test]
    fn rejects_bad_counts_references_truncation_and_trailers() {
        let valid = fixture(true);
        assert!((0..valid.len()).all(|length| parse(&valid[..length]).is_err()));

        let mut extra = valid.clone();
        extra.push(0);
        assert!(parse(&extra).is_err());

        for (offset, count) in [
            (0, 0),
            (4, u32::MAX),
            (8, 5),
            (12, 8),
            (12, 12),
            (16, u32::MAX),
            (PRIMARY_END + 17, u32::MAX),
            (PRIMARY_END + 21, 2),
        ] {
            let mut data = valid.clone();
            data[offset..offset + 4].copy_from_slice(&count.to_le_bytes());
            assert!(parse(&data).is_err(), "accepted field at {offset}: {count}");
        }

        let mut index = valid.clone();
        index[VERTEX_END..VERTEX_END + 2].copy_from_slice(&3u16.to_le_bytes());
        assert!(parse(&index).is_err());

        let mut layer = valid;
        layer[PRIMARY_END + 14] = 5;
        assert!(parse(&layer).is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_and_mutated_world_meshes_do_not_panic(
            arbitrary in prop::collection::vec(any::<u8>(), 0..300),
            mutations in prop::collection::vec((any::<usize>(), any::<u8>()), 0..16),
        ) {
            let mut raw = VERSION.to_le_bytes().to_vec();
            raw.extend(arbitrary);
            let _ = parse(&raw);

            let mut valid = fixture(true);
            for (offset, value) in mutations {
                let index = offset % valid.len();
                valid[index] = value;
            }
            let _ = parse(&valid);
        }
    }
}
