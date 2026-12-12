//! The ponds of an installed world package.
//!
//! A pond resource holds the water level, the frame the pond was painted in,
//! a triangle list of the water surface for drawing, and a quadtree that
//! answers whether a point holds pond water. The quadtree roots sit in a grid
//! of cells about 32 metres wide laid over the frame; the grid size is not
//! stored but derived from the frame.

use thiserror::Error;

/// Resource type of one world pond, read at group zero with one instance per pond.
/// The instance is the pond's index; point queries take the first pond, in
/// index order, that holds the point.
pub const TYPE_ID: u32 = 0x707C_A200;

/// Nominal side of one quadtree root cell in metres.
pub const ROOT_CELL: f32 = 32.;

/// One pond of the world.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldPond {
    pub version: u16,
    /// World height of the pond surface.
    pub water_level: f32,
    /// Frame of the pond in whole world metres, in the order minimum X,
    /// minimum Z, maximum X, maximum Z.
    pub tiles: [i32; 4],
    /// Centre of the pond; the middle of the frame before version 5.
    pub centre: [f32; 2],
    /// Version of the geometry that follows the header; 0 when absent.
    pub geometry_version: u32,
    /// Water surface triangles, three vertices each, at the water level.
    pub surface: Vec<SurfaceVertex>,
    /// Quadtree nodes of the water area.
    pub nodes: Vec<WaterNode>,
    /// Root node of each grid cell: `roots[column][row]`, negative when the
    /// cell holds no water.
    pub roots: Vec<Vec<i32>>,
}

/// One vertex of the drawn water surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceVertex {
    /// Homogeneous X and Z, a drawing attribute, and the common divisor.
    pub packed: [i16; 4],
    /// Further drawing attributes.
    pub attributes: [u8; 3],
}

impl SurfaceVertex {
    /// World X and Z of the vertex.
    pub fn position(&self) -> [f32; 2] {
        let [x, z, _, w] = self.packed.map(f32::from);
        if w == 0. {
            [x, z]
        } else {
            [x / w, z / w]
        }
    }
}

/// One node of the water quadtree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterNode {
    /// Minimum X, minimum Z, maximum X, maximum Z; edges belong to the node.
    pub rect: [f32; 4],
    pub leaf: bool,
    /// Whether a leaf lies under the pond water.
    pub water: bool,
    pub flags: u8,
    pub depth: u32,
    /// Child node indices, negative where absent.
    pub children: [i32; 4],
}

impl WaterNode {
    fn contains(&self, [x, z]: [f32; 2]) -> bool {
        let [min_x, min_z, max_x, max_z] = self.rect;
        (min_x..=max_x).contains(&x) && (min_z..=max_z).contains(&z)
    }
}

impl WorldPond {
    /// Whether a world X/Z lies within the frame the pond was painted in.
    pub fn bounds_contain(&self, [x, z]: [f32; 2]) -> bool {
        let [min_x, min_z, max_x, max_z] = self.tiles.map(|tile| tile as f32);
        (min_x..=max_x + 1.).contains(&x) && (min_z..=max_z + 1.).contains(&z)
    }

    /// Columns and rows of the root grid and the size of one cell.
    pub fn root_grid(&self) -> ([usize; 2], [f32; 2]) {
        let [min_x, min_z, max_x, max_z] = self.tiles.map(|value| value as f32);
        let sizes = [max_x - min_x, max_z - min_z];
        let counts = sizes.map(|size| ((size / ROOT_CELL) as i64).max(1) as usize);
        (
            counts,
            [sizes[0] / counts[0] as f32, sizes[1] / counts[1] as f32],
        )
    }

    /// Whether the quadtree marks a world X/Z as pond water. The terrain
    /// under the point still has to lie below [`Self::water_level`] for the
    /// point to be in the pond.
    pub fn water_at(&self, point: [f32; 2]) -> bool {
        let ([columns, rows], [width, depth]) = self.root_grid();
        let local = [
            (point[0] - self.tiles[0] as f32) / width,
            (point[1] - self.tiles[1] as f32) / depth,
        ];
        if !local.iter().all(|value| value.is_finite() && *value >= 0.) {
            return false;
        }
        let [column, row] = local.map(|value| value.floor() as usize);
        if column >= columns || row >= rows {
            return false;
        }
        let Some(&root) = self.roots.get(column).and_then(|column| column.get(row)) else {
            return false;
        };
        let mut node = root;
        // A well-formed tree is at most a few levels deep; the bound keeps a
        // malformed one from looping.
        for _ in 0..=self.nodes.len() {
            let Some(current) = usize::try_from(node)
                .ok()
                .and_then(|index| self.nodes.get(index))
            else {
                return false;
            };
            if current.leaf {
                return current.water;
            }
            let next = current.children.iter().copied().find(|&child| {
                usize::try_from(child)
                    .ok()
                    .and_then(|index| self.nodes.get(index))
                    .is_some_and(|child| child.contains(point))
            });
            let Some(next) = next else {
                return false;
            };
            node = next;
        }
        false
    }

    /// The leaves of the quadtree that lie under water.
    pub fn water_cells(&self) -> impl Iterator<Item = &WaterNode> {
        self.nodes.iter().filter(|node| node.leaf && node.water)
    }

    /// The water surface as world X/Z triangles.
    pub fn triangles(&self) -> impl Iterator<Item = [[f32; 2]; 3]> + '_ {
        self.surface
            .chunks_exact(3)
            .map(|triangle| [0, 1, 2].map(|corner| triangle[corner].position()))
    }
}

/// Failure to decode a pond resource.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum WorldPondError {
    #[error("truncated world pond resource")]
    Truncated,
    #[error("world pond surface has {0} vertices, not whole triangles")]
    PartialTriangle(u32),
    #[error("world pond resource has {0} unread bytes")]
    TrailingBytes(usize),
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], WorldPondError> {
        let bytes = self
            .bytes
            .get(self.offset..)
            .and_then(|rest| rest.get(..N))
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(WorldPondError::Truncated)?;
        self.offset += N;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, WorldPondError> {
        Ok(self.take::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, WorldPondError> {
        self.take().map(u16::from_le_bytes)
    }

    fn i16(&mut self) -> Result<i16, WorldPondError> {
        self.take().map(i16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, WorldPondError> {
        self.take().map(u32::from_le_bytes)
    }

    fn i32(&mut self) -> Result<i32, WorldPondError> {
        self.take().map(i32::from_le_bytes)
    }

    fn f32(&mut self) -> Result<f32, WorldPondError> {
        self.take().map(f32::from_le_bytes)
    }

    /// A count of records of `size` bytes, refused when the rest of the
    /// resource cannot hold them.
    fn count(&mut self, size: usize) -> Result<usize, WorldPondError> {
        let count = self.u32()? as usize;
        let left = self.bytes.len().saturating_sub(self.offset);
        if count.checked_mul(size).map_or(true, |bytes| bytes > left) {
            return Err(WorldPondError::Truncated);
        }
        Ok(count)
    }
}

/// Reads a whole pond resource. Version 5 adds the centre; geometry
/// version 2 adds the surface and version 3 the quadtree and its root grid.
pub fn parse(bytes: &[u8]) -> Result<WorldPond, WorldPondError> {
    let mut reader = Reader { bytes, offset: 0 };
    let version = reader.u16()?;
    let water_level = reader.f32()?;
    let tiles = [reader.i32()?, reader.i32()?, reader.i32()?, reader.i32()?];
    let centre = if version >= 5 {
        [reader.f32()?, reader.f32()?]
    } else {
        [
            (tiles[0] as f32 + tiles[2] as f32) / 2.,
            (tiles[1] as f32 + tiles[3] as f32) / 2.,
        ]
    };
    let mut pond = WorldPond {
        version,
        water_level,
        tiles,
        centre,
        geometry_version: 0,
        surface: Vec::new(),
        nodes: Vec::new(),
        roots: Vec::new(),
    };
    if reader.offset == bytes.len() {
        return Ok(pond);
    }
    pond.geometry_version = reader.u32()?;
    if pond.geometry_version >= 2 {
        let count = reader.count(11)?;
        if count % 3 != 0 {
            return Err(WorldPondError::PartialTriangle(count as u32));
        }
        pond.surface = (0..count)
            .map(|_| {
                Ok(SurfaceVertex {
                    packed: [reader.i16()?, reader.i16()?, reader.i16()?, reader.i16()?],
                    attributes: [reader.u8()?, reader.u8()?, reader.u8()?],
                })
            })
            .collect::<Result<_, WorldPondError>>()?;
    }
    if pond.geometry_version >= 3 {
        let count = reader.count(39)?;
        pond.nodes = (0..count)
            .map(|_| {
                Ok(WaterNode {
                    rect: [reader.f32()?, reader.f32()?, reader.f32()?, reader.f32()?],
                    leaf: reader.u8()? != 0,
                    water: reader.u8()? != 0,
                    flags: reader.u8()?,
                    depth: reader.u32()?,
                    children: [reader.i32()?, reader.i32()?, reader.i32()?, reader.i32()?],
                })
            })
            .collect::<Result<_, WorldPondError>>()?;
        let columns = reader.count(4)?;
        pond.roots = (0..columns)
            .map(|_| {
                let rows = reader.count(4)?;
                (0..rows).map(|_| reader.i32()).collect()
            })
            .collect::<Result<_, WorldPondError>>()?;
    }
    match bytes.len() - reader.offset {
        0 => Ok(pond),
        left => Err(WorldPondError::TrailingBytes(left)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn header(version: u16, frame: [i32; 4]) -> Vec<u8> {
        let mut bytes = version.to_le_bytes().to_vec();
        bytes.extend(72.5_f32.to_le_bytes());
        for value in frame {
            bytes.extend(value.to_le_bytes());
        }
        bytes
    }

    fn node(bytes: &mut Vec<u8>, rect: [f32; 4], leaf: bool, water: bool, children: [i32; 4]) {
        for value in rect {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend([u8::from(leaf), u8::from(water), 0]);
        bytes.extend(0_u32.to_le_bytes());
        for child in children {
            bytes.extend(child.to_le_bytes());
        }
    }

    /// A 64 by 32 metre pond: two root cells, the first split into four
    /// quarters of which only the north-east one holds water, the second
    /// without water.
    fn sample() -> Vec<u8> {
        let mut bytes = header(5, [100, 200, 164, 232]);
        bytes.extend(130.0_f32.to_le_bytes());
        bytes.extend(215.0_f32.to_le_bytes());
        bytes.extend(3_u32.to_le_bytes());
        bytes.extend(3_u32.to_le_bytes());
        for vertex in [[400_i16, 800], [440, 800], [400, 840]] {
            for value in [vertex[0], vertex[1], 0, 4] {
                bytes.extend(value.to_le_bytes());
            }
            bytes.extend([1, 2, 3]);
        }
        bytes.extend(5_u32.to_le_bytes());
        node(
            &mut bytes,
            [100., 200., 132., 232.],
            false,
            false,
            [1, 2, 3, 4],
        );
        node(&mut bytes, [100., 200., 116., 216.], true, false, [-1; 4]);
        node(&mut bytes, [116., 200., 132., 216.], true, false, [-1; 4]);
        node(&mut bytes, [100., 216., 116., 232.], true, false, [-1; 4]);
        node(&mut bytes, [116., 216., 132., 232.], true, true, [-1; 4]);
        bytes.extend(2_u32.to_le_bytes());
        for root in [0_i32, -1] {
            bytes.extend(1_u32.to_le_bytes());
            bytes.extend(root.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn reads_the_header_surface_quadtree_and_root_grid() {
        let pond = parse(&sample()).unwrap();
        assert_eq!(pond.version, 5);
        assert_eq!(pond.water_level, 72.5);
        assert_eq!(pond.tiles, [100, 200, 164, 232]);
        assert_eq!(pond.centre, [130., 215.]);
        assert_eq!(pond.geometry_version, 3);
        assert_eq!(
            pond.triangles().collect::<Vec<_>>(),
            [[[100., 200.], [110., 200.], [100., 210.]]]
        );
        assert_eq!(pond.nodes.len(), 5);
        assert_eq!(pond.roots, [vec![0], vec![-1]]);
        assert_eq!(pond.root_grid(), ([2, 1], [32., 32.]));
        assert_eq!(pond.water_cells().count(), 1);
    }

    #[test]
    fn water_follows_the_quadtree_from_the_root_cell() {
        let pond = parse(&sample()).unwrap();
        assert!(pond.water_at([120., 220.]));
        // Shared edges belong to the first child that holds them.
        assert!(!pond.water_at([116., 216.]));
        assert!(pond.water_at([131.9, 231.9]));
        // Cells start at the frame minimum: X 132 already lies in the second one.
        assert!(!pond.water_at([132., 231.9]));
        assert!(!pond.water_at([105., 205.]));
        // The second cell has no root, and points outside the grid have none.
        assert!(!pond.water_at([140., 220.]));
        assert!(!pond.water_at([99., 220.]));
        assert!(!pond.water_at([120., 233.]));
        assert!(!pond.water_at([f32::NAN, 220.]));
    }

    #[test]
    fn older_versions_centre_the_frame_and_may_stop_after_the_header() {
        let pond = parse(&header(4, [0, 0, 10, 20])).unwrap();
        assert_eq!(pond.centre, [5., 10.]);
        assert_eq!(pond.geometry_version, 0);
        assert!(!pond.water_at([5., 5.]));
    }

    #[test]
    fn refuses_truncated_partial_and_trailing_data() {
        let bytes = sample();
        assert_eq!(parse(&bytes[..21]), Err(WorldPondError::Truncated));
        assert_eq!(
            parse(&bytes[..bytes.len() - 1]),
            Err(WorldPondError::Truncated)
        );
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(parse(&longer), Err(WorldPondError::TrailingBytes(1)));
        let mut partial = header(5, [0; 4]);
        partial.extend([0; 8]);
        partial.extend(2_u32.to_le_bytes());
        partial.extend(2_u32.to_le_bytes());
        partial.extend([0; 22]);
        assert_eq!(parse(&partial), Err(WorldPondError::PartialTriangle(2)));
    }

    #[test]
    fn frame_bounds_include_the_last_metre() {
        let pond = parse(
            &header(5, [1255, 806, 1527, 1078])
                .into_iter()
                .chain([0; 8])
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(pond.bounds_contain([1255.0, 806.0]));
        assert!(pond.bounds_contain([1528.0, 1079.0]));
        assert!(!pond.bounds_contain([1185.3, 1071.9]));
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
            if let Ok(pond) = parse(&bytes) {
                let _ = pond.water_at([0., 0.]);
                let _ = pond.triangles().count();
            }
        }

        #[test]
        fn mutated_samples_never_panic(index in 0_usize..400, value in any::<u8>(), x in -10.0_f32..200., z in 150.0_f32..300.) {
            let mut bytes = sample();
            if let Some(byte) = bytes.get_mut(index) {
                *byte = value;
            }
            if let Ok(pond) = parse(&bytes) {
                let _ = pond.water_at([x, z]);
            }
        }
    }
}
