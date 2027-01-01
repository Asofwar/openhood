//! Authored exterior terrain geometry around an installed lot.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::{ensure, Context, Result};
use glam::{Vec2, Vec3};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot::world_mesh, rcol::Mesh, types};
use oh_render::preview::{prepare_mesh, PreparedMesh};

use super::{land_rim::Rim, world_ground::WorldGround};

const CHUNK_METRES: u32 = 256;
const CHUNK_CENTRE: f32 = CHUNK_METRES as f32 / 2.;
// The PC mesh format spans a 256 m chunk with signed horizontal bounds of +/-8192.
const XZ_SCALE: f32 = CHUNK_CENTRE / 8192.;
/// The authored skirt hangs 2 m from the border of a tile. The surfaces of a dense
/// and a sparse neighbour differ by up to 5.5 m (Aurora Skies), so it is drawn longer by this.
const LONGER_SKIRT: f32 = 6.;
const SPARSE_INSTANCE_BIT: u64 = 1 << 48;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::lot_data) enum Levels {
    Sparse,
    Dense,
    Both,
}

pub(in crate::lot_data) struct WorldMeshChunk {
    pub origin: [u32; 2],
    pub sparse: Option<PreparedMesh>,
    pub dense: Option<PreparedMesh>,
    /// The border of the dense mesh.
    pub rim: Rim,
}

/// One authored sparse terrain mesh in the selected lot frame.
pub(in crate::lot_data) struct DistantMeshChunk {
    pub origin: [u32; 2],
    pub mesh: PreparedMesh,
}

#[derive(Clone, Copy)]
struct LotFrame {
    origin: Vec2,
    axes: [Vec2; 2],
    origin_y: f32,
}

/// Reads the source geometry variants for the same chunk rectangle as the lot's world paint.
pub(in crate::lot_data) fn load(
    world: &Path,
    ground: &WorldGround,
    origin_y: f32,
    origins: &[[u32; 2]],
    levels: Levels,
) -> Result<Vec<WorldMeshChunk>> {
    let package = Package::open(world).with_context(|| format!("open {}", world.display()))?;
    let (world_size, height_scale) = height_parameters(&package)?;
    let frame = lot_frame(ground, origin_y)?;

    let [x, z] = ground.mask_origin;
    let [width, depth] = ground.mask_size;
    let end_x = x
        .checked_add(width)
        .context("world terrain X extent overflow")?;
    let end_z = z
        .checked_add(depth)
        .context("world terrain Z extent overflow")?;
    ensure!(
        width != 0 && depth != 0 && end_x <= world_size[0] && end_z <= world_size[1],
        "world terrain footprint outside the height map"
    );
    validate_origins([x, z], [end_x, end_z], origins)?;

    let mut chunks = Vec::with_capacity(origins.len());
    for &origin in origins {
        let dense = matches!(levels, Levels::Dense | Levels::Both)
            .then(|| read_mesh(&package, origin, false, height_scale, frame))
            .transpose()?;
        let (dense, rim) = dense.unzip();
        let sparse = matches!(levels, Levels::Sparse | Levels::Both)
            .then(|| read_mesh(&package, origin, true, height_scale, frame))
            .transpose()?
            .map(|(mesh, _)| mesh);
        chunks.push(WorldMeshChunk {
            origin,
            sparse,
            dense,
            rim: rim.unwrap_or_default(),
        });
    }
    Ok(chunks)
}

/// Reads native sparse geometry for the requested world tiles in the supplied order.
pub(in crate::lot_data) fn load_distant(
    world: &Path,
    ground: &WorldGround,
    origin_y: f32,
    origins: &[[u32; 2]],
) -> Result<Vec<DistantMeshChunk>> {
    if origins.is_empty() {
        return Ok(Vec::new());
    }
    let package = Package::open(world).with_context(|| format!("open {}", world.display()))?;
    let (world_size, height_scale) = height_parameters(&package)?;
    let frame = lot_frame(ground, origin_y)?;
    validate_distant_origins(world_size, origins)?;
    origins
        .iter()
        .map(|&origin| {
            let (mesh, _) = read_mesh(&package, origin, true, height_scale, frame)?;
            Ok(DistantMeshChunk { origin, mesh })
        })
        .collect()
}

/// Reads one tile in the frame of a lot with the given place and world XZ axes.
pub(super) fn read_tile(
    package: &Package,
    (tile, sparse): ([u32; 2], bool),
    height_scale: f32,
    ([x, origin_y, z], axes): ([f32; 3], [Vec2; 2]),
) -> Result<(PreparedMesh, Rim)> {
    let frame = LotFrame {
        origin: Vec2::new(x, z),
        axes,
        origin_y,
    };
    read_mesh(package, tile, sparse, height_scale, frame)
}

fn lot_frame(ground: &WorldGround, origin_y: f32) -> Result<LotFrame> {
    let frame = LotFrame {
        origin: Vec2::from_array(ground.lot_origin),
        axes: ground.lot_axes.map(Vec2::from_array),
        origin_y,
    };
    ensure!(
        frame.origin.is_finite()
            && frame.axes.iter().all(|axis| axis.is_finite())
            && origin_y.is_finite(),
        "invalid world terrain lot frame"
    );
    Ok(frame)
}

fn validate_distant_origins(world_size: [u32; 2], origins: &[[u32; 2]]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for &origin in origins {
        ensure!(
            origin
                .into_iter()
                .zip(world_size)
                .all(|(coordinate, size)| {
                    coordinate.is_multiple_of(CHUNK_METRES)
                        && u8::try_from(coordinate / CHUNK_METRES).is_ok()
                        && coordinate
                            .checked_add(CHUNK_METRES)
                            .is_some_and(|end| end <= size)
                })
                && seen.insert(origin),
            "invalid distant world terrain chunk origin {origin:?}"
        );
    }
    Ok(())
}

fn validate_origins(start: [u32; 2], end: [u32; 2], origins: &[[u32; 2]]) -> Result<()> {
    let first = start.map(|coord| coord / CHUNK_METRES);
    let last = end.map(|coord| (coord - 1) / CHUNK_METRES);
    let count = u64::from(last[0] - first[0] + 1) * u64::from(last[1] - first[1] + 1);
    ensure!(
        count <= 4 && count == origins.len() as u64,
        "world terrain geometry and paint chunk counts differ"
    );
    for (index, origin) in origins.iter().enumerate() {
        ensure!(
            (0..2).all(|axis| {
                let tile = origin[axis] / CHUNK_METRES;
                origin[axis].is_multiple_of(CHUNK_METRES)
                    && (first[axis]..=last[axis]).contains(&tile)
            }) && !origins[..index].contains(origin),
            "invalid world terrain paint chunk origin {origin:?}"
        );
    }
    Ok(())
}

fn height_parameters(package: &Package) -> Result<([u32; 2], f32)> {
    let bytes = super::resource(
        package,
        Tgi {
            type_id: types::WORLD_HEIGHTMAP,
            group: 0,
            instance: 1,
        },
    )?;
    let (header, samples) = bytes
        .split_at_checked(20)
        .context("truncated world height map")?;
    let [width, depth, scale, spacing, _] = header.as_chunks::<4>().0 else {
        anyhow::bail!("invalid world height map header");
    };
    let size = [u32::from_le_bytes(*width), u32::from_le_bytes(*depth)];
    let scale = f32::from_le_bytes(*scale);
    ensure!(
        size.into_iter()
            .all(|side| side > 1 && (side - 1).is_multiple_of(CHUNK_METRES))
            && u64::from(size[0]) * u64::from(size[1]) == samples.len() as u64 / 2
            && samples.len().is_multiple_of(2)
            && f32::from_le_bytes(*spacing) == 1.
            && scale.is_finite()
            && scale > 0.
            && (f32::from(u16::MAX) * scale).is_finite(),
        "unsupported world height map"
    );
    Ok((size.map(|side| side - 1), scale))
}

fn read_mesh(
    package: &Package,
    origin: [u32; 2],
    sparse: bool,
    height_scale: f32,
    frame: LotFrame,
) -> Result<(PreparedMesh, Rim)> {
    let [x, z] = origin.map(|coordinate| coordinate / CHUNK_METRES);
    let [x, z] = [u8::try_from(x)?, u8::try_from(z)?];
    let key = Tgi {
        type_id: types::WORLD_TERRAIN_MESH,
        group: 1,
        instance: (u64::from(z) << 24)
            | (u64::from(x) << 8)
            | if sparse { SPARSE_INSTANCE_BIT } else { 0 },
    };
    let data = super::resource(package, key)?;
    let source =
        world_mesh::parse(&data).with_context(|| format!("parse world terrain mesh {key}"))?;
    validate_mesh_variant(&source, sparse)
        .with_context(|| format!("validate world terrain mesh {key}"))?;
    let [[min_x, _, min_z], [max_x, _, max_z]] = source.bounds;
    ensure!(
        [min_x, min_z, max_x, max_z] == [-8192, -8192, 8192, 8192],
        "unsupported horizontal bounds for world terrain mesh {key}"
    );
    prepare(&source, origin, height_scale, frame)
        .with_context(|| format!("prepare world terrain mesh {key}"))
}

fn validate_mesh_variant(chunk: &world_mesh::Chunk, sparse: bool) -> Result<()> {
    if sparse {
        ensure!(
            chunk.ranges.is_empty(),
            "sparse world terrain mesh contains material ranges"
        );
        return Ok(());
    }
    ensure!(
        !chunk.ranges.is_empty(),
        "dense world terrain mesh has no material ranges"
    );

    // The viewer draws the primary list once, so every triangle needs authored range coverage.
    let mut covered = vec![false; chunk.indices.len() / 3];
    for &triangle in chunk.ranges.iter().flat_map(|range| &range.triangles) {
        *covered
            .get_mut(triangle as usize)
            .context("world terrain range has an invalid primary triangle")? = true;
    }
    if let Some(triangle) = covered.iter().position(|&covered| !covered) {
        anyhow::bail!(
            "dense world terrain mesh has no material range for primary triangle {triangle}"
        );
    }
    Ok(())
}

/// Lowers the vertices on the border of the tile that hang below its surface.
fn lengthen_skirt(chunk: &world_mesh::Chunk, positions: &mut [Vec3]) {
    let mut surface = BTreeMap::new();
    let border = |&[x, _, z, _]: &[i16; 4]| {
        (x.unsigned_abs() == 8192 || z.unsigned_abs() == 8192).then_some((x, z))
    };
    for (vertex, position) in chunk.vertices.iter().zip(&*positions) {
        if let Some(place) = border(vertex) {
            let top = surface.entry(place).or_insert(position.y);
            *top = position.y.max(*top);
        }
    }
    for (vertex, position) in chunk.vertices.iter().zip(positions) {
        let top = border(vertex).and_then(|place| surface.get(&place));
        // At the bottom of the height map the skirt has less than its 2 m.
        let least = if vertex[1] == i16::MIN { 0.01 } else { 1. };
        if top.is_some_and(|top| top - position.y > least) {
            position.y -= LONGER_SKIRT;
        }
    }
}

fn prepare(
    chunk: &world_mesh::Chunk,
    origin: [u32; 2],
    height_scale: f32,
    frame: LotFrame,
) -> Result<(PreparedMesh, Rim)> {
    let centre_from_lot =
        Vec2::new(origin[0] as f32, origin[1] as f32) + Vec2::splat(CHUNK_CENTRE) - frame.origin;
    let mut positions: Vec<Vec3> = chunk
        .vertices
        .iter()
        .map(|&[x, y, z, _morph]| {
            let planar = Vec2::new(f32::from(x), f32::from(z)) * XZ_SCALE + centre_from_lot;
            // Undo the signed bias before applying the installed height map scale.
            let height = (f32::from(y) - f32::from(i16::MIN)) * height_scale;
            Vec3::new(
                planar.dot(frame.axes[0]),
                height - frame.origin_y,
                planar.dot(frame.axes[1]),
            )
        })
        .collect();

    // The original reads the normal of the ground from a map by place. So the skirt, which hangs
    // at the border of the tile and around each lot, adds nothing and takes the normal above it.
    let place = |index: usize| {
        let [x, _, z, _] = chunk.vertices[index];
        [x, z]
    };
    let mut normals = BTreeMap::<_, Vec3>::new();
    for face in chunk.indices.as_chunks::<3>().0 {
        let [a, b, c] = face.map(usize::from);
        let [[ax, az], [bx, bz], [cx, cz]] = [a, b, c].map(|index| place(index).map(i64::from));
        if (bx - ax) * (cz - az) == (bz - az) * (cx - ax) {
            continue;
        }
        let normal = (positions[b] - positions[a]).cross(positions[c] - positions[a]);
        for index in [a, b, c] {
            *normals.entry(place(index)).or_default() += normal;
        }
    }

    lengthen_skirt(chunk, &mut positions);

    // The fourth lane leads to the surface of the sparse mesh, whose own lane is zero.
    let mut rim = Rim::default();
    for (index, (&[x, _, z, way], position)) in chunk.vertices.iter().zip(&positions).enumerate() {
        let place = Vec2::new(f32::from(x), f32::from(z)) * XZ_SCALE + CHUNK_CENTRE;
        rim.add(index, position.y, place, f32::from(way) * height_scale);
    }

    let mesh = prepare_mesh(&Mesh {
        positions: positions
            .into_iter()
            .map(|position| position.to_array())
            .collect(),
        normals: (0..chunk.vertices.len())
            .map(|index| {
                let normal = normals.get(&place(index)).copied().unwrap_or_default();
                normal.try_normalize().unwrap_or(Vec3::Y).to_array()
            })
            .collect(),
        uvs: chunk
            .vertices
            .iter()
            .map(|&[x, _, z, _]| {
                [x, z].map(|coordinate| {
                    (f32::from(coordinate) * XZ_SCALE + CHUNK_CENTRE) / CHUNK_METRES as f32
                })
            })
            .collect(),
        indices: chunk.indices.iter().copied().map(u32::from).collect(),
        ..Default::default()
    })?;
    Ok((mesh, rim))
}

#[cfg(test)]
mod tests {
    use super::super::land_rim::distant_neighbours;
    use super::*;
    use oh_formats::lot;
    use std::path::PathBuf;

    #[test]
    fn only_the_skirt_on_the_border_is_drawn_longer() {
        let chunk = world_mesh::Chunk {
            bounds: [[-8192, 0, -8192], [8192, 0, 8192]],
            // The surface, its skirt, a wall inside the tile and its foot.
            vertices: vec![[8192, 0, 5, 0], [8192, 0, 5, 0], [9, 0, 9, 0], [9, 0, 9, 0]],
            indices: Vec::new(),
            expanded_index_count: 0,
            ranges: Vec::new(),
        };
        let mut positions = [7., 5., 7., 5.].map(|y| Vec3::new(0., y, 0.));
        lengthen_skirt(&chunk, &mut positions);
        assert_eq!(
            positions.map(|point| point.y),
            [7., 5. - LONGER_SKIRT, 7., 5.]
        );
    }

    #[test]
    fn the_skirt_does_not_tilt_the_ground_above_it() -> Result<()> {
        // Ground that rises by 1 m in 1 m along X, and the skirt below its edge at Z = 64.
        let (low, high) = (0, 100);
        let chunk = world_mesh::Chunk {
            bounds: [[0, -200, 0], [64, 100, 64]],
            vertices: vec![
                [0, low, 0, 0],
                [0, low, 64, 0],
                [64, high, 0, 0],
                [64, high, 64, 0],
                [0, low - 200, 64, 0],
                [64, high - 200, 64, 0],
            ],
            indices: vec![0, 1, 2, 2, 1, 3, 1, 4, 3, 3, 4, 5],
            expanded_index_count: 0,
            ranges: Vec::new(),
        };
        let frame = LotFrame {
            origin: Vec2::ZERO,
            axes: [Vec2::X, Vec2::Y],
            origin_y: 0.,
        };
        let (mesh, _) = prepare(&chunk, [0, 0], 0.01, frame)?;
        let slope = Vec3::new(-1., 1., 0.).normalize();
        for (index, vertex) in mesh.vertices.iter().enumerate() {
            let normal = Vec3::from_array(vertex.normal);
            assert!(normal.distance(slope) < 1e-3, "vertex {index}: {normal}");
        }
        Ok(())
    }

    #[test]
    fn projects_source_vertices_into_the_lot_frame() -> Result<()> {
        let chunk = world_mesh::Chunk {
            bounds: [[0, i16::MIN, 0], [64, i16::MIN, 64]],
            vertices: vec![
                [0, i16::MIN, 0, 20],
                [0, i16::MIN, 64, 0],
                [64, i16::MIN, 0, -20],
            ],
            indices: vec![0, 1, 2],
            expanded_index_count: 0,
            ranges: Vec::new(),
        };
        let frame = LotFrame {
            origin: Vec2::new(130., 129.),
            axes: [Vec2::NEG_Y, Vec2::X],
            origin_y: 2.,
        };
        let (mesh, rim) = prepare(&chunk, [0, 0], 0.02, frame)?;
        assert_eq!(mesh.triangles, [0, 1, 2]);
        assert_eq!(mesh.vertices[0].position, [1., -2., -2.]);
        assert_eq!(mesh.vertices[1].position, [0., -2., -2.]);
        assert_eq!(mesh.vertices[2].position, [1., -2., -1.]);
        assert_eq!(mesh.vertices[0].normal, [0., 1., 0.]);
        // The sources lie 128 m from the border, where nothing moves.
        assert_eq!(rim.heights(), None);

        // On the border the fourth lane is the way to the distant surface.
        let mut chunk = chunk;
        chunk.vertices = [[8192, 0, 0, 50], [7680, 0, 64, 50], [7168, 0, 0, 50]]
            .map(|[x, _, z, way]| [x, i16::MIN, z, way])
            .to_vec();
        let (mut mesh, rim) = prepare(&chunk, [0, 0], 0.02, frame)?;
        rim.level(
            distant_neighbours([0, 0], |tile| tile == [256, 0]),
            &mut mesh.vertices,
        );
        let heights: Vec<_> = mesh.vertices.iter().map(|v| v.position[1]).collect();
        assert_eq!(heights, [-1., -1.5, -2.]);
        Ok(())
    }

    #[test]
    fn dense_ranges_cover_each_primary_triangle_and_match_the_requested_variant() -> Result<()> {
        let bounds = [[0; 3], [64; 3]];
        let range = |triangle| world_mesh::Range {
            bounds,
            flags: [1, 0],
            layers: vec![0],
            triangles: vec![triangle],
        };
        let mut source = world_mesh::Chunk {
            bounds,
            vertices: vec![[0, 0, 0, 0], [64, 0, 0, 0], [0, 0, 64, 0], [64, 0, 64, 0]],
            indices: vec![0, 2, 1, 1, 2, 3],
            expanded_index_count: 6,
            ranges: vec![range(0), range(0)],
        };
        assert!(validate_mesh_variant(&source, false).is_err());

        // Repeating triangle 0 in another range is valid once triangle 1 is covered.
        source.ranges[1].triangles.push(1);
        source.expanded_index_count += 3;
        validate_mesh_variant(&source, false)?;
        assert!(validate_mesh_variant(&source, true).is_err());

        source.ranges.clear();
        source.expanded_index_count = 0;
        validate_mesh_variant(&source, true)?;
        assert!(validate_mesh_variant(&source, false).is_err());
        Ok(())
    }

    #[test]
    fn accepts_either_paint_order_but_rejects_incomplete_chunk_coverage() -> Result<()> {
        let start = [250, 250];
        let end = [262, 262];
        validate_origins(start, end, &[[0, 0], [0, 256], [256, 0], [256, 256]])?;
        validate_origins(start, end, &[[0, 0], [256, 0], [0, 256], [256, 256]])?;
        assert!(validate_origins(start, end, &[[0, 0], [256, 0], [256, 0], [256, 256]]).is_err());
        assert!(validate_origins(start, end, &[[0, 0], [256, 0], [0, 257], [256, 256]]).is_err());
        assert!(validate_origins(start, end, &[[0, 0], [256, 0]]).is_err());
        Ok(())
    }

    #[test]
    fn distant_origins_allow_subsets_and_reject_invalid_tiles() -> Result<()> {
        let world_size = [2048, 1024];
        validate_distant_origins(world_size, &[[1792, 768], [0, 0], [768, 512]])?;
        validate_distant_origins(world_size, &[])?;
        assert!(validate_distant_origins(world_size, &[[0, 0], [0, 0]]).is_err());
        assert!(validate_distant_origins(world_size, &[[0, 1]]).is_err());
        assert!(validate_distant_origins(world_size, &[[2048, 0]]).is_err());
        assert!(validate_distant_origins(world_size, &[[0, 1024]]).is_err());
        assert!(validate_distant_origins([u32::MAX, 1024], &[[65_536, 0]]).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed base world"]
    fn installed_world_meshes_preserve_all_stock_tiles() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let world =
            PathBuf::from(root).join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let package = Package::open(&world)?;
        let descriptor = super::super::resource(
            &package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: 0x6c11_001b_a64b_daf0,
            },
        )?;
        let lot = lot::parse_description(&descriptor)?;
        let ground = super::super::world_ground::read(&package, &lot, &world)?;
        let [width, depth] = height_parameters(&package)?.0;
        let mut origins: Vec<_> = (0..depth)
            .step_by(CHUNK_METRES as usize)
            .flat_map(|z| {
                (0..width)
                    .step_by(CHUNK_METRES as usize)
                    .map(move |x| [x, z])
            })
            .collect();
        origins.reverse();
        let chunks = load_distant(&world, &ground, lot.origin[1], &origins)?;
        assert_eq!(chunks.len(), 64);
        assert!(chunks.iter().map(|chunk| chunk.origin).eq(origins));
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.mesh.vertices.len())
                .sum::<usize>(),
            24_264
        );
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.mesh.triangles.len())
                .sum::<usize>(),
            133_206
        );
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.mesh.buffer_bytes())
                .sum::<usize>(),
            2_374_920
        );
        let mut dense_tiles = 0;
        let mut dense_triangles = 0;
        for entry in package.entries().iter().filter(|entry| {
            entry.tgi.type_id == types::WORLD_TERRAIN_MESH
                && entry.tgi.group == 1
                && entry.tgi.instance & SPARSE_INSTANCE_BIT == 0
        }) {
            let bytes = package.read(entry)?;
            let source = world_mesh::parse(&bytes)?;
            validate_mesh_variant(&source, false)
                .with_context(|| format!("validate installed dense tile {}", entry.tgi))?;
            dense_tiles += 1;
            dense_triangles += source.indices.len() / 3;
        }
        assert_eq!((dense_tiles, dense_triangles), (64, 405_713));
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed base world"]
    fn installed_monotone_meshes_keep_the_authored_lot_opening() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let world =
            PathBuf::from(root).join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let package = Package::open(&world)?;
        let descriptor = super::super::resource(
            &package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: 0x6c11_001b_a64b_daf0,
            },
        )?;
        let lot = lot::parse_description(&descriptor)?;
        let ground = super::super::world_ground::read(&package, &lot, &world)?;
        let origins = [[1024, 768], [1024, 1024]];
        let chunks = load(&world, &ground, lot.origin[1], &origins, Levels::Both)?;
        assert_eq!(chunks.len(), 2);
        for (chunk, (origin, dense, sparse, exterior)) in chunks.iter().zip([
            ([1024, 768], [8356, 22353], [463, 2346], [10., -8.]),
            ([1024, 1024], [15164, 33087], [653, 3108], [-8., 15.]),
        ]) {
            assert_eq!(chunk.origin, origin);
            for (mesh, counts) in [(&chunk.dense, dense), (&chunk.sparse, sparse)] {
                let mesh = mesh.as_ref().context("missing requested mesh level")?;
                assert_eq!([mesh.vertices.len(), mesh.triangles.len()], counts);
                let height = height_at(mesh, exterior).context("missing exterior triangle")?;
                assert!(height.abs() < 0.1, "{origin:?} exterior height {height}");
                for inside in [[0.5, 0.5], [10., 15.], [19.5, 29.5]] {
                    assert!(
                        height_at(mesh, inside).is_none(),
                        "{origin:?} covers {inside:?}"
                    );
                }
            }
        }
        for (level, expect_dense) in [(Levels::Dense, true), (Levels::Sparse, false)] {
            let selected = load(&world, &ground, lot.origin[1], &origins, level)?;
            assert_eq!(selected.len(), chunks.len());
            for (chunk, selected) in chunks.iter().zip(selected) {
                assert_eq!(chunk.origin, selected.origin);
                assert_eq!(selected.dense.is_some(), expect_dense);
                assert_eq!(selected.sparse.is_some(), !expect_dense);
            }
        }
        Ok(())
    }

    fn height_at(mesh: &PreparedMesh, point: [f32; 2]) -> Option<f32> {
        let point = Vec2::from_array(point);
        mesh.triangles.as_chunks::<3>().0.iter().find_map(|face| {
            let f = face.map(|index| Vec3::from_array(mesh.vertices[index as usize].position));
            let xz = |v: Vec3| Vec2::new(v.x, v.z);
            let ab = xz(f[1] - f[0]);
            let ac = xz(f[2] - f[0]);
            let at = point - xz(f[0]);
            let area = ab.perp_dot(ac);
            if area.abs() < 1e-6 {
                return None;
            }
            let wb = at.perp_dot(ac) / area;
            let wc = ab.perp_dot(at) / area;
            (wb.min(wc).min(1. - wb - wc) >= -1e-5)
                .then_some(f[0].y + (f[1].y - f[0].y) * wb + (f[2].y - f[0].y) * wc)
        })
    }
}
