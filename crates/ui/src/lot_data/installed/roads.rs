//! Streets around an installed lot, built from the world's road centrelines.
//!
//! The world stores only centrelines and surface textures. The cross-section is fixed:
//! the reference noon capture shows an 8 m carriageway with 2 m sidewalks, and stock
//! lot edges on Sunset Valley lie exactly 6 m from the nearest centreline.

mod drape;
mod network;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::{ensure, Context, Result};
use glam::{UVec2, Vec2, Vec3};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::world_roads::Curve,
    rcol::{Mesh, MeshPart},
    texture, types,
};
use oh_render::preview::{prepare_mesh, PixelLayout, PreparedMesh, PreparedTexture};
use oh_vfs::Vfs;

use super::land_rim::Rim;
use super::world_mesh::{self, Levels};
use drape::Drape;
use network::{Network, Node};

/// Centreline to curb.
const HALF_CARRIAGEWAY: f32 = 4.;
/// Centreline to the back of the sidewalk.
const HALF_STREET: f32 = 6.;
/// Road spans stop this far from the junction node they meet.
const JUNCTION_REACH: f32 = 6.;
/// Streets farther from the lot than this are left to the terrain paint.
const RADIUS: f32 = 256.;
const STEP: f32 = 2.;
/// Surface lifts above the drawn triangles of the land.
const CARRIAGEWAY_LIFT: f32 = 0.07;
const SIDEWALK_LIFT: f32 = 0.05;
/// Asphalt and sidewalk textures repeat every two metres; the marking strip spans the
/// carriageway and repeats every eight metres along it.
const TILE: f32 = 2.;
const MARKING_REPEAT: f32 = 2. * HALF_CARRIAGEWAY;
const CARRIAGEWAY_PIXELS: u32 = 1024;
/// Side of one terrain mesh of the world.
const TILE_METRES: u32 = 256;

/// Draw ranges of [`PreparedRoads::mesh`], in texture order.
const CARRIAGEWAY: usize = 0;
const JUNCTION: usize = 1;
const SIDEWALK: usize = 2;
const CROSSING: usize = 3;
const CORNER: usize = 4;
const PARTS: usize = 5;

/// Each visible texture set retains all ranges, including empty junctions.
pub(in crate::lot_data) fn is_sidewalk(part: usize) -> bool {
    matches!(part % PARTS, SIDEWALK | CORNER)
}

/// The streets on one tile of the land, for each level of detail the tile is
/// drawn with. The levels differ by up to a metre, more than a street is lifted.
pub(in crate::lot_data) struct RoadChunk {
    pub tile: [u32; 2],
    pub sparse: Option<PreparedMesh>,
    pub dense: Option<PreparedMesh>,
    /// The border of the dense streets.
    pub rim: Rim,
}

pub(in crate::lot_data) struct PreparedRoads {
    /// One chunk for each close tile, in their order, then one for each other tile.
    pub chunks: Vec<RoadChunk>,
    /// Marked carriageway, plain asphalt and sidewalk per visible set, in draw order.
    pub textures: Vec<PreparedTexture>,
}

impl PreparedRoads {
    pub fn bytes(&self) -> usize {
        let meshes = (self.chunks.iter()).flat_map(|chunk| chunk.sparse.iter().chain(&chunk.dense));
        let textures = self.textures.iter();
        meshes.map(PreparedMesh::buffer_bytes).sum::<usize>()
            + textures
                .map(|texture| texture.srgb_upload_bytes() as usize)
                .sum::<usize>()
    }
}

/// Builds the streets near the selected lot in its frame, or `None` if none is drawn.
/// The `close` tiles of the land are drawn with the given levels, all others sparse.
pub(in crate::lot_data) fn load(
    world: &Path,
    vfs: &Vfs,
    origin: [f32; 3],
    heading: f32,
    (levels, close): (Levels, &[[u32; 2]]),
) -> Result<Option<PreparedRoads>> {
    let centre = Vec2::new(origin[0], origin[2]);
    prepare(world, vfs, (origin, heading), (levels, close), centre, true)
}

/// Builds the streets on one tile of the land at both levels of detail, in the
/// frame of the lot at `place`, or `None` if no street crosses the tile.
pub(in crate::lot_data) fn load_tile(
    world: &Path,
    vfs: &Vfs,
    place: ([f32; 3], f32),
    tile: [u32; 2],
) -> Result<Option<PreparedRoads>> {
    let centre = Vec2::from_array(tile.map(|side| (side + TILE_METRES / 2) as f32));
    prepare(world, vfs, place, (Levels::Both, &[tile]), centre, false)
}

/// World heights at the corners of the texels of a map of each tile, X first.
/// `sides` counts the texels.
pub(in crate::lot_data) fn tile_heights(
    world: &Path,
    tiles: &[[u32; 2]],
    sides: &[[u32; 2]],
) -> Result<Vec<Vec<f32>>> {
    let package = Package::open(world).with_context(|| format!("open {}", world.display()))?;
    let heights = Heights::read(&package)?;
    let tile = |(tile, &[width, depth]): (&[u32; 2], &[u32; 2])| {
        let corner = UVec2::from_array(*tile).as_vec2();
        let metres = TILE_METRES as f32 / Vec2::new(width as f32, depth as f32);
        (0..=depth)
            .flat_map(|z| (0..=width).map(move |x| Vec2::new(x as f32, z as f32)))
            .map(|step| heights.at(corner + step * metres))
            .collect()
    };
    Ok(tiles.iter().zip(sides).map(tile).collect())
}

/// Builds the streets around `centre` on the `close` tiles and, with `beyond`,
/// on all others that they cross.
fn prepare(
    world: &Path,
    vfs: &Vfs,
    (origin, heading): ([f32; 3], f32),
    (levels, close): (Levels, &[[u32; 2]]),
    centre: Vec2,
    beyond: bool,
) -> Result<Option<PreparedRoads>> {
    let package = Package::open(world).with_context(|| format!("open {}", world.display()))?;
    let roads = Network::read(&super::resource(
        &package,
        Tgi {
            type_id: types::WORLD_ROADS,
            group: 0,
            instance: 1,
        },
    )?)?;
    let heights = Heights::read(&package)?;
    let frame = Frame::new(origin, heading);
    let Some((mesh, sets)) = build(&roads, &|point| heights.at(point), frame, centre)? else {
        return Ok(None);
    };
    let drape = Drape::new(&mesh);
    let crossed = tiles(&mesh, frame, heights.size);
    let land = |tile, sparse| {
        let place = (origin, [frame.x_axis, frame.z_axis]);
        world_mesh::read_tile(&package, (tile, sparse), heights.scale, place)
    };
    let lay = |tile: &[u32; 2], sparse| {
        if !crossed.contains(tile) {
            return Ok(None);
        }
        let (land, rim) = land(*tile, sparse)?;
        drape.over(&land, &rim)
    };
    let mut chunks = Vec::with_capacity(crossed.len());
    for tile in close {
        let dense = (levels != Levels::Sparse)
            .then(|| lay(tile, false))
            .transpose()?
            .flatten();
        let (dense, rim) = dense.unzip();
        chunks.push(RoadChunk {
            tile: *tile,
            sparse: (levels != Levels::Dense)
                .then(|| lay(tile, true))
                .transpose()?
                .flatten()
                .map(|(streets, _)| streets),
            dense,
            rim: rim.unwrap_or_default(),
        });
    }
    for tile in crossed
        .iter()
        .filter(|tile| beyond && !close.contains(tile))
    {
        let sparse = lay(tile, true)?.map(|(streets, _)| streets);
        if sparse.is_some() {
            chunks.push(RoadChunk {
                tile: *tile,
                sparse,
                dense: None,
                rim: Rim::default(),
            });
        }
    }
    if (chunks.iter()).all(|chunk| chunk.sparse.is_none() && chunk.dense.is_none()) {
        return Ok(None);
    }
    let read = |key: Tgi| {
        if let Some(entry) = package.entries().iter().find(|entry| entry.tgi == key) {
            return package
                .read(entry)
                .with_context(|| format!("read {key} in selected world"));
        }
        let resource = vfs.find(&key).with_context(|| format!("missing {key}"))?;
        vfs.read(&resource).with_context(|| format!("read {key}"))
    };
    let mut textures = Vec::with_capacity(sets.len() * PARTS);
    for id in sets {
        let keys = roads.textures(id)?;
        let asphalt = read(keys.asphalt)?;
        let sidewalk = read(keys.sidewalk)?;
        let markings = read(keys.markings)?;
        textures.extend([
            carriageway_texture(&asphalt, &markings).context("compose carriageway")?,
            rgba(&asphalt, 0).context("decode asphalt")?,
            rgba(&sidewalk, 0).context("decode sidewalk")?,
            // A set may do without crossings: its junctions are plain asphalt there.
            read(keys.crossing)
                .and_then(|crossing| over_asphalt(&asphalt, &crossing))
                .or_else(|_| rgba(&asphalt, 0))
                .context("decode asphalt")?,
            read(keys.corner)
                .and_then(|corner| over_asphalt(&asphalt, &corner))
                .or_else(|_| rgba(&sidewalk, 0))
                .map(|corner| mirrored(&corner))
                .context("decode sidewalk")?,
        ]);
    }
    Ok(Some(PreparedRoads { chunks, textures }))
}

/// The tiles of the world that the streets may cross.
fn tiles(streets: &PreparedMesh, frame: Frame, size: [usize; 2]) -> BTreeSet<[u32; 2]> {
    let limit = size.map(|side| side as f32 - 1.);
    let mut tiles = BTreeSet::new();
    for vertex in &streets.vertices {
        let world = frame.world(vertex.position);
        // No triangle is longer than this.
        let reach = 2. * HALF_STREET;
        for corner in [[-1., -1.], [-1., 1.], [1., -1.], [1., 1.]] {
            let [x, z] = (world + Vec2::from_array(corner) * reach).to_array();
            if (0. ..limit[0]).contains(&x) && (0. ..limit[1]).contains(&z) {
                tiles.insert([x, z].map(|side| side as u32 / TILE_METRES * TILE_METRES));
            }
        }
    }
    tiles
}

#[derive(Clone, Copy)]
struct Frame {
    origin: Vec2,
    origin_y: f32,
    x_axis: Vec2,
    z_axis: Vec2,
}

impl Frame {
    fn new(origin: [f32; 3], heading: f32) -> Self {
        let (sin, cos) = heading.sin_cos();
        Self {
            origin: Vec2::new(origin[0], origin[2]),
            origin_y: origin[1],
            x_axis: Vec2::new(cos, -sin),
            z_axis: Vec2::new(sin, cos),
        }
    }

    fn local(self, world: Vec2, y: f32) -> Vec3 {
        let offset = world - self.origin;
        Vec3::new(
            offset.dot(self.x_axis),
            y - self.origin_y,
            offset.dot(self.z_axis),
        )
    }

    fn world(self, [x, _, z]: [f32; 3]) -> Vec2 {
        self.origin + self.x_axis * x + self.z_axis * z
    }

    fn local_normal(self, normal: Vec3) -> Vec3 {
        let planar = Vec2::new(normal.x, normal.z);
        Vec3::new(planar.dot(self.x_axis), normal.y, planar.dot(self.z_axis))
    }
}

struct Heights {
    size: [usize; 2],
    scale: f32,
    samples: Vec<u16>,
}

impl Heights {
    fn read(package: &Package) -> Result<Self> {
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
        let size = [width, depth].map(|side| u32::from_le_bytes(*side) as usize);
        let scale = f32::from_le_bytes(*scale);
        let (samples, tail) = samples.as_chunks::<2>();
        ensure!(
            size.iter().all(|&side| side > 1)
                && size[0].checked_mul(size[1]) == Some(samples.len())
                && tail.is_empty()
                && f32::from_le_bytes(*spacing) == 1.
                && scale.is_finite()
                && scale > 0.,
            "unsupported world height map"
        );
        Ok(Self {
            size,
            scale,
            samples: samples.iter().copied().map(u16::from_le_bytes).collect(),
        })
    }

    /// Bilinear height in metres, clamped to the map edge.
    fn at(&self, point: Vec2) -> f32 {
        let limit = Vec2::new(self.size[0] as f32 - 1., self.size[1] as f32 - 1.);
        let point = point.clamp(Vec2::ZERO, limit);
        let cell = point.floor().min(limit - 1.);
        let [x, z] = [cell.x as usize, cell.y as usize];
        let fraction = point - cell;
        let sample = |x: usize, z: usize| f32::from(self.samples[z * self.size[0] + x]);
        let near = sample(x, z) + (sample(x + 1, z) - sample(x, z)) * fraction.x;
        let far = sample(x, z + 1) + (sample(x + 1, z + 1) - sample(x, z + 1)) * fraction.x;
        (near + (far - near) * fraction.y) * self.scale
    }
}

#[derive(Default)]
struct Builder {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    set: u16,
    parts: BTreeMap<u16, [Vec<u32>; PARTS]>,
}

impl Builder {
    /// Adds a triangle facing up in the lot frame; degenerate triangles are dropped.
    fn triangle(&mut self, part: usize, [a, b, c]: [u32; 3]) {
        let position = |index: u32| Vec3::from_array(self.positions[index as usize]);
        let up = (position(b) - position(a))
            .cross(position(c) - position(a))
            .y;
        if up.abs() <= 1e-6 {
            return;
        }
        let face = if up > 0. { [a, b, c] } else { [a, c, b] };
        self.parts.entry(self.set).or_default()[part].extend(face);
    }

    fn quad(&mut self, part: usize, [a, b, c, d]: [u32; 4]) {
        self.triangle(part, [a, b, c]);
        self.triangle(part, [a, c, d]);
    }

    fn finish(self) -> Result<Option<(PreparedMesh, Vec<u16>)>> {
        if self.parts.is_empty() {
            return Ok(None);
        }
        let sets = self.parts.keys().copied().collect();
        let mesh = Mesh {
            positions: self.positions,
            normals: self.normals,
            uvs: self.uvs,
            ..Default::default()
        };
        with_parts(mesh, self.parts.into_values().flatten()).map(|mesh| Some((mesh, sets)))
    }
}

/// Prepares a mesh with one draw range for each list of indices.
fn with_parts(mut mesh: Mesh, parts: impl IntoIterator<Item = Vec<u32>>) -> Result<PreparedMesh> {
    for part in parts {
        let start = mesh.indices.len();
        mesh.indices.extend(part);
        mesh.parts.push(MeshPart {
            name: 0,
            indices: start..mesh.indices.len(),
            flags: 0,
            materials: Vec::new(),
            textures: Vec::new(),
        });
    }
    prepare_mesh(&mesh)
}

struct Surface<'a> {
    height: &'a dyn Fn(Vec2) -> f32,
    frame: Frame,
}

impl Surface<'_> {
    /// Adds a vertex on the height map. [`Drape`] lays the streets on the drawn land.
    fn vertex(&self, builder: &mut Builder, world: Vec2, uv: [f32; 2]) -> u32 {
        let height = self.height;
        let slope = Vec2::new(
            height(world + Vec2::X) - height(world - Vec2::X),
            height(world + Vec2::Y) - height(world - Vec2::Y),
        ) / 2.;
        let normal = Vec3::new(-slope.x, 1., -slope.y).normalize();
        let index = builder.positions.len() as u32;
        builder
            .positions
            .push(self.frame.local(world, height(world)).to_array());
        builder
            .normals
            .push(self.frame.local_normal(normal).to_array());
        builder.uvs.push(uv);
        index
    }
}

fn planar_uv(world: Vec2) -> [f32; 2] {
    (world / TILE).to_array()
}

fn left(direction: Vec2) -> Vec2 {
    Vec2::new(-direction.y, direction.x)
}

fn direction(curve: &Curve, t: f32) -> Vec2 {
    Vec2::from_array(curve.tangent(t))
        .try_normalize()
        .or_else(|| {
            (Vec2::from_array(curve.points[3]) - Vec2::from_array(curve.points[0])).try_normalize()
        })
        .unwrap_or(Vec2::X)
}

fn near(curve: &Curve, centre: Vec2, radius: f32) -> bool {
    curve
        .points
        .iter()
        .any(|&point| Vec2::from_array(point).distance(centre) <= radius)
}

/// Builds the carriageway, junction and sidewalk draw ranges near `around`.
fn build(
    roads: &Network,
    height: &dyn Fn(Vec2) -> f32,
    frame: Frame,
    around: Vec2,
) -> Result<Option<(PreparedMesh, Vec<u16>)>> {
    let surface = Surface { height, frame };
    let mut builder = Builder::default();
    for (curve, set) in &roads.roads {
        if near(curve, around, RADIUS) {
            builder.set = *set;
            span(&surface, &mut builder, curve);
        }
    }
    for node in &roads.nodes {
        if node.centre.distance(around) <= RADIUS + JUNCTION_REACH {
            builder.set = node.set;
            junction(&surface, &mut builder, node);
        }
    }
    builder.finish()
}

fn span(surface: &Surface<'_>, builder: &mut Builder, curve: &Curve) {
    let control: f32 = curve
        .points
        .windows(2)
        .map(|pair| Vec2::from_array(pair[0]).distance(Vec2::from_array(pair[1])))
        .sum();
    let steps = (control / STEP).ceil().max(1.) as usize;
    // Sidewalk back, curb, centre, curb, sidewalk back. Curbs are split per surface.
    let offsets = [
        -HALF_STREET,
        -HALF_CARRIAGEWAY,
        -HALF_CARRIAGEWAY,
        0.,
        HALF_CARRIAGEWAY,
        HALF_CARRIAGEWAY,
        HALF_STREET,
    ];
    let mut previous: Option<[u32; 7]> = None;
    let mut along = 0.;
    let mut last = Vec2::from_array(curve.points[0]);
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        let centre = Vec2::from_array(curve.point(t));
        along += centre.distance(last);
        last = centre;
        let side = left(direction(curve, t));
        let v = along / MARKING_REPEAT;
        let row: [u32; 7] = std::array::from_fn(|index| {
            let offset = offsets[index];
            let world = centre + side * offset;
            if (2..=4).contains(&index) {
                let u = (offset + HALF_CARRIAGEWAY) / (2. * HALF_CARRIAGEWAY);
                surface.vertex(builder, world, [u, v])
            } else {
                surface.vertex(builder, world, planar_uv(world))
            }
        });
        if let Some(previous) = previous {
            for (part, [a, b]) in [
                (SIDEWALK, [0, 1]),
                (CARRIAGEWAY, [2, 3]),
                (CARRIAGEWAY, [3, 4]),
                (SIDEWALK, [5, 6]),
            ] {
                builder.quad(part, [previous[a], previous[b], row[b], row[a]]);
            }
        }
        previous = Some(row);
    }
}

/// A junction is a square of tiles: the asphalt between the curbs, four sides and four
/// corners. A side is a crossing if a road is linked to it, else sidewalk. A corner is
/// rounded between two linked sides, else plain sidewalk. The rounded one lies level with
/// the asphalt beside it, on plain sidewalk that closes the step to the street behind.
fn junction(surface: &Surface<'_>, builder: &mut Builder, node: &Node) {
    let sides = [0, 1, 2, 3].map(|side| node.side(side) * HALF_CARRIAGEWAY);
    let square = [0, 1, 2, 3].map(|side| {
        let point = node.centre + sides[side] + sides[(side + 1) % 4];
        surface.vertex(builder, point, planar_uv(point))
    });
    builder.quad(JUNCTION, square);
    for side in 0..4 {
        let part = if node.linked[side] {
            CROSSING
        } else {
            SIDEWALK
        };
        let curbs = [HALF_CARRIAGEWAY, -HALF_CARRIAGEWAY];
        edge_tile(surface, builder, part, node, side, curbs);
        let corner = [HALF_STREET, HALF_CARRIAGEWAY];
        edge_tile(surface, builder, SIDEWALK, node, side, corner);
        if node.linked[side] && node.linked[(side + 1) % 4] {
            edge_tile(surface, builder, CORNER, node, side, corner);
        }
    }
}

/// A tile at the edge of a junction, between two distances to the left of the direction
/// of `side`. The texture starts at the first of them and runs from the centre outwards.
fn edge_tile(
    surface: &Surface<'_>,
    builder: &mut Builder,
    part: usize,
    node: &Node,
    side: usize,
    [from, to]: [f32; 2],
) {
    let outward = node.side(side);
    let corners = [
        (from, HALF_CARRIAGEWAY),
        (to, HALF_CARRIAGEWAY),
        (to, HALF_STREET),
        (from, HALF_STREET),
    ]
    .map(|(across, out)| {
        let point = node.centre + left(outward) * across + outward * out;
        let mut uv = [(from - across) / TILE, (out - HALF_CARRIAGEWAY) / TILE];
        if part == CORNER {
            // The first quarter of the `mirrored` texture.
            uv = uv.map(|v| v / 2.);
        }
        surface.vertex(builder, point, uv)
    });
    builder.quad(part, corners);
}

fn parse_2d(bytes: &[u8]) -> Result<texture::Texture<'_>> {
    let image = texture::parse(bytes)?;
    ensure!(image.face_count() == 1, "road texture is not a 2D image");
    Ok(image)
}

fn rgba(bytes: &[u8], mip: usize) -> Result<PreparedTexture> {
    let image = parse_2d(bytes)?;
    let level = image.mips().get(mip).context("missing road texture mip")?;
    let (width, height) = level.dimensions();
    Ok(PreparedTexture {
        size: [width, height],
        row_pitch: width * 4,
        layout: PixelLayout::Rgba8,
        data: image.to_rgba8(mip)?,
    })
}

/// One texture across the curb-to-curb width: asphalt tiles under the lane markings.
fn carriageway_texture(asphalt: &[u8], markings: &[u8]) -> Result<PreparedTexture> {
    let side = CARRIAGEWAY_PIXELS;
    let tile_pixels = (side as f32 * TILE / MARKING_REPEAT) as u32;
    let level = parse_2d(asphalt)?
        .mips()
        .iter()
        .position(|mip| mip.dimensions().0 <= tile_pixels)
        .context("asphalt has no mip at the carriageway resolution")?;
    let tile = rgba(asphalt, level)?;
    let marks = rgba(markings, 0)?;
    ensure!(
        tile.size == [tile_pixels; 2]
            && marks.size[0] > 0
            && side.is_multiple_of(marks.size[0])
            && marks.size[1] > 0,
        "unexpected asphalt or lane marking size"
    );
    // Keep a marking strip's aspect ratio when its width is below the output width.
    let scale = side / marks.size[0];
    let mut data = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let base = ((y % tile_pixels) * tile_pixels + x % tile_pixels) as usize * 4;
            let mark = ((y / scale % marks.size[1]) * marks.size[0] + x / scale) as usize * 4;
            let alpha = f32::from(marks.data[mark + 3]) / 255.;
            for channel in 0..3 {
                let under = f32::from(tile.data[base + channel]);
                let over = f32::from(marks.data[mark + channel]);
                data.push((under + (over - under) * alpha).round() as u8);
            }
            data.push(u8::MAX);
        }
    }
    Ok(PreparedTexture {
        size: [side; 2],
        row_pitch: side * 4,
        layout: PixelLayout::Rgba8,
        data,
    })
}

/// One tile of asphalt under a tile of a junction that is clear in places.
fn over_asphalt(asphalt: &[u8], cover: &[u8]) -> Result<PreparedTexture> {
    let mut tile = rgba(asphalt, 0)?;
    let marks = rgba(cover, 0)?;
    let [width, height] = tile.size;
    for y in 0..height {
        for x in 0..width {
            let [mark_x, mark_y] = [x * marks.size[0] / width, y * marks.size[1] / height];
            let mark = (mark_y * marks.size[0] + mark_x) as usize * 4;
            let pixel = (y * width + x) as usize * 4;
            let alpha = f32::from(marks.data[mark + 3]) / 255.;
            for channel in 0..3 {
                let under = f32::from(tile.data[pixel + channel]);
                let over = f32::from(marks.data[mark + channel]);
                tile.data[pixel + channel] = (under + (over - under) * alpha).round() as u8;
            }
        }
    }
    Ok(tile)
}

/// The image and its reflections in a square of two by two. The sampler repeats textures,
/// and the arc of a corner ends at two edges: here each edge of the first quarter meets
/// itself at every mip, not the opposite one.
fn mirrored(tile: &PreparedTexture) -> PreparedTexture {
    let [width, height] = tile.size;
    let mut data = Vec::with_capacity(4 * tile.data.len());
    for y in (0..height).chain((0..height).rev()) {
        for x in (0..width).chain((0..width).rev()) {
            let pixel = (y * tile.row_pitch + x * 4) as usize;
            data.extend_from_slice(&tile.data[pixel..pixel + 4]);
        }
    }
    PreparedTexture {
        size: [2 * width, 2 * height],
        row_pitch: 2 * width * 4,
        layout: PixelLayout::Rgba8,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot::world_roads;
    use std::f32::consts::PI;

    fn straight(from: [f32; 2], to: [f32; 2]) -> Curve {
        let [a, b] = [Vec2::from_array(from), Vec2::from_array(to)];
        Curve {
            points: [a, a.lerp(b, 1. / 3.), a.lerp(b, 2. / 3.), b].map(|point| point.to_array()),
        }
    }

    fn part_area(mesh: &PreparedMesh, part: usize) -> f32 {
        (part_points(mesh, part).chunks(3))
            .map(|face| (face[1] - face[0]).cross(face[2] - face[0]).y / 2.)
            .sum()
    }

    /// A four-way junction at (100, 100) with 40 m arms.
    fn crossing() -> Network {
        let centre = Vec2::splat(100.);
        let roads = [Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y]
            .map(|direction| {
                (
                    straight(
                        (centre + direction * JUNCTION_REACH).to_array(),
                        (centre + direction * 40.).to_array(),
                    ),
                    1,
                )
            })
            .to_vec();
        Network {
            nodes: vec![Node {
                centre,
                set: 1,
                angle: 0.,
                linked: [true; 4],
            }],
            roads,
            sets: Vec::new(),
        }
    }

    fn flat(_: Vec2) -> f32 {
        10.
    }

    fn part_points(mesh: &PreparedMesh, part: usize) -> Vec<Vec3> {
        mesh.triangles[mesh.parts[part].start as usize..mesh.parts[part].end as usize]
            .iter()
            .map(|&index| Vec3::from_array(mesh.vertices[index as usize].position))
            .collect()
    }

    /// The meshes of streets that were loaded without close tiles.
    fn sparse_meshes(streets: &PreparedRoads) -> Vec<&PreparedMesh> {
        assert!(streets.chunks.iter().all(|chunk| chunk.dense.is_none()));
        (streets.chunks.iter())
            .filter_map(|chunk| chunk.sparse.as_ref())
            .collect()
    }

    #[test]
    fn spans_use_the_measured_cross_section_and_face_up() -> Result<()> {
        let mut roads = crossing();
        roads.roads.truncate(1);
        roads.nodes.clear();
        let frame = Frame::new([100., 8., 100.], 0.);
        let (mesh, sets) = build(&roads, &flat, frame, frame.origin)?.context("no mesh")?;
        assert_eq!(sets, [1]);
        let carriageway = part_points(&mesh, CARRIAGEWAY);
        let sidewalk = part_points(&mesh, SIDEWALK);
        assert!(carriageway
            .iter()
            .all(|p| p.z.abs() <= HALF_CARRIAGEWAY + 1e-4));
        assert!(carriageway.iter().all(|p| (p.y - 2.).abs() < 1e-4));
        assert!(sidewalk
            .iter()
            .all(|p| { (HALF_CARRIAGEWAY - 1e-4..=HALF_STREET + 1e-4).contains(&p.z.abs()) }));
        assert!(mesh.parts[JUNCTION].is_empty());
        for face in mesh.triangles.as_chunks::<3>().0 {
            let [a, b, c] =
                face.map(|index| Vec3::from_array(mesh.vertices[index as usize].position));
            assert!((b - a).cross(c - a).y > 0.);
        }
        // Marking strip spans curb to curb, one repeat per eight metres.
        let uvs: Vec<[f32; 2]> = mesh.triangles
            [mesh.parts[CARRIAGEWAY].start as usize..mesh.parts[CARRIAGEWAY].end as usize]
            .iter()
            .map(|&index| mesh.vertices[index as usize].uv)
            .collect();
        assert!(uvs.iter().all(|uv| (0. ..=1.).contains(&uv[0])));
        let v_max = uvs.iter().map(|uv| uv[1]).fold(0., f32::max);
        assert!((v_max - 34. / MARKING_REPEAT).abs() < 1e-3);
        Ok(())
    }

    /// A corner between two linked sides is the rounded tile, every other one sidewalk,
    /// and so is a side without a road, even where a street ends at it.
    #[test]
    fn corners_and_unlinked_sides_of_a_junction_are_sidewalk() -> Result<()> {
        let frame = Frame::new([100., 10., 100.], 0.);
        for (linked, angle, corners) in [
            ([true; 4], 0., 4),
            ([true, true, false, true], 0.4, 2),
            ([true, false, true, false], 0., 0),
            ([true, false, false, false], 0., 0),
            ([false; 4], 0., 0),
        ] {
            let mut roads = crossing();
            roads.nodes[0].linked = linked;
            roads.nodes[0].angle = angle;
            let (mesh, _) = build(&roads, &flat, frame, frame.origin)?.context("no mesh")?;
            let arms = linked.iter().filter(|linked| **linked).count() as f32;
            let corners = corners as f32;
            // The four streets have 34 m of sidewalk, 2 m wide on both sides.
            let streets = 4. * 34. * 4.;
            for (part, expected) in [
                (JUNCTION, 64.),
                (CROSSING, 16. * arms),
                (CORNER, 4. * corners),
                // Plain sidewalk lies under the rounded corners too.
                (SIDEWALK, streets + 16. * (4. - arms) + 4. * 4.),
            ] {
                let area = part_area(&mesh, part);
                assert!((area - expected).abs() < 0.05, "{linked:?} {part}: {area}");
            }
            // The clear corner of the image, U 1 and V 0, is where the curbs meet. The
            // image is the first quarter of the mirrored texture.
            for &index in
                &mesh.triangles[mesh.parts[CORNER].start as usize..mesh.parts[CORNER].end as usize]
            {
                let vertex = &mesh.vertices[index as usize];
                let point = Vec2::new(vertex.position[0], vertex.position[2]);
                let point = Vec2::from_angle(angle).rotate(point);
                let inside = |v: f32| (v.abs() - HALF_CARRIAGEWAY).abs() < 1e-3;
                assert!(vertex.uv.iter().all(|v| (0. ..=0.5).contains(v)));
                let clear = vertex.uv[0] > 0.49 && vertex.uv[1] < 0.01;
                assert_eq!(inside(point.x) && inside(point.y), clear, "{point}");
            }
        }
        Ok(())
    }

    /// White at the edges U 1 and V 0 must not show at U 0 and V 1, at any mip.
    #[test]
    fn the_arc_of_a_corner_does_not_reach_the_opposite_edges() {
        const SIDE: usize = 8;
        let data = (0..SIDE * SIDE)
            .flat_map(|pixel| {
                let white = pixel % SIDE == SIDE - 1 || pixel / SIDE == 0;
                [if white { 255 } else { 0 }; 4]
            })
            .collect();
        let texture = mirrored(&PreparedTexture {
            size: [SIDE as u32; 2],
            row_pitch: SIDE as u32 * 4,
            layout: PixelLayout::Rgba8,
            data,
        });
        assert_eq!(texture.size, [2 * SIDE as u32; 2]);
        let mut levels = vec![(texture.size, texture.data.clone())];
        levels.extend(texture.srgb_mip_chain());
        // Down to two texels for the image. The next level has only one.
        for ([width, height], data) in &levels[..3] {
            let [width, height] = [*width as usize, *height as usize];
            let red = |x: usize, y: usize| data[(y * width + x) * 4];
            for y in 0..height {
                assert_eq!(red(0, y), red(width - 1, y), "{width}");
                assert_eq!(red(width / 2 - 1, y), red(width / 2, y), "{width}");
            }
            for x in 0..width {
                assert_eq!(red(x, 0), red(x, height - 1), "{width}");
                assert_eq!(red(x, height / 2 - 1), red(x, height / 2), "{width}");
            }
            assert_eq!(red(0, height / 2 - 1), 0, "{width}");
        }
    }

    #[test]
    fn linked_sides_of_a_junction_have_crossings() -> Result<()> {
        let frame = Frame::new([100., 10., 100.], 0.);
        for (linked, angle) in [
            ([true; 4], 0.),
            ([true, true, false, true], 0.),
            ([true, false, false, false], 0.),
            ([true, true, false, true], 0.4),
        ] {
            let mut roads = crossing();
            roads.roads.truncate(1);
            roads.nodes[0].linked = linked;
            roads.nodes[0].angle = angle;
            let (mesh, _) = build(&roads, &flat, frame, frame.origin)?.context("no mesh")?;
            let count = linked.iter().filter(|linked| **linked).count() as f32;
            assert!((part_area(&mesh, CROSSING) - 16. * count).abs() < 1e-2);
            for &index in &mesh.triangles
                [mesh.parts[CROSSING].start as usize..mesh.parts[CROSSING].end as usize]
            {
                let vertex = &mesh.vertices[index as usize];
                let point = Vec2::new(vertex.position[0], vertex.position[2]);
                let (out, side) = (linked.iter().enumerate())
                    .filter(|(_, linked)| **linked)
                    .map(|(side, _)| Vec2::from_angle(side as f32 * PI / 2. - angle))
                    .map(|arm| (point.dot(arm), point.dot(left(arm))))
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .context("no arm")?;
                // Four metres each way across the street, four to six from the centre.
                // Corners at (4, 4) lie on two arms.
                assert!((side.abs() - 4.).abs() < 1e-3, "{point}");
                assert!(
                    (out - 4.).abs() < 1e-3 || (out - 6.).abs() < 1e-3,
                    "{point}"
                );
                if out > 5. {
                    assert!((vertex.uv[0] - (4. - side) / 2.).abs() < 1e-3);
                    assert!((vertex.uv[1] - 1.).abs() < 1e-3);
                } else {
                    assert!(vertex.uv[1].abs() < 1e-3);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn dead_ends_square_off_and_far_roads_are_skipped() -> Result<()> {
        let mut roads = crossing();
        roads.roads.truncate(1);
        roads.nodes[0].linked = [true, false, false, false];
        let (mesh, _) = build(
            &roads,
            &flat,
            Frame::new([100., 10., 100.], 0.),
            Vec2::splat(100.),
        )?
        .context("no mesh")?;
        let junction = part_points(&mesh, JUNCTION);
        assert!(junction
            .iter()
            .any(|p| (p.x + HALF_CARRIAGEWAY).abs() < 1e-3));
        let far = Frame::new([100. + 2. * RADIUS, 10., 100.], 0.);
        assert!(build(&roads, &flat, far, far.origin)?.is_none());
        Ok(())
    }

    #[test]
    fn a_junction_keeps_all_arms_across_material_boundaries() -> Result<()> {
        let mut roads = crossing();
        roads.roads[0].1 = 2;
        roads.nodes[0].set = 2;
        roads.roads.push((straight([500., 500.], [540., 500.]), 3));
        let frame = Frame::new([100., 10., 100.], 0.);
        let (mesh, sets) = build(&roads, &flat, frame, frame.origin)?.context("no mesh")?;
        let (uniform, _) = build(&crossing(), &flat, frame, frame.origin)?.context("no mesh")?;
        assert_eq!(sets, [1, 2]);
        assert_eq!(mesh.parts.len(), 2 * PARTS);
        assert_eq!(mesh.triangles.len(), uniform.triangles.len());
        assert!(mesh.parts[JUNCTION].is_empty());
        assert_eq!(
            part_points(&mesh, PARTS + JUNCTION),
            part_points(&uniform, JUNCTION)
        );
        assert!(part_points(&mesh, PARTS + CARRIAGEWAY)
            .iter()
            .all(|p| p.x >= JUNCTION_REACH));
        assert_eq!(
            mesh.parts[CARRIAGEWAY].len(),
            3 * mesh.parts[PARTS + CARRIAGEWAY].len()
        );
        Ok(())
    }

    #[test]
    fn lot_frame_rotates_by_heading() {
        let frame = Frame::new([10., 5., 20.], 0.349);
        let local = frame.local(
            Vec2::new(10., 20.) + Vec2::new(0.349f32.cos(), -0.349f32.sin()),
            7.,
        );
        assert!((local - Vec3::new(1., 2., 0.)).length() < 1e-5);
    }

    #[test]
    #[ignore = "requires OPENHOOD_TEST_WORLD pointing at the installed Aurora Skies.world"]
    fn installed_aurora_streets_use_world_textures_at_the_saved_lot() -> Result<()> {
        let path =
            std::env::var_os("OPENHOOD_TEST_WORLD").context("missing OPENHOOD_TEST_WORLD")?;
        let world = Path::new(&path);
        let package = Package::open(world)?;
        let bytes = super::super::resource(
            &package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: 0xae66_0050_4969_0af0,
            },
        )?;
        let lot = oh_formats::lot::parse_description(&bytes)?;
        let dir = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(Vec::new(), &dir.path().join("empty.idx"))?;
        let far = (Levels::Sparse, &[][..]);
        let streets =
            load(world, &vfs, lot.origin, lot.heading, far)?.context("missing Aurora streets")?;
        let meshes = sparse_meshes(&streets);
        assert!(!meshes.is_empty() && meshes.iter().all(|mesh| mesh.parts.len() == PARTS));
        assert_eq!(streets.textures.len(), PARTS);
        assert_eq!(streets.textures[CARRIAGEWAY].size, [CARRIAGEWAY_PIXELS; 2]);
        assert_eq!(streets.textures[SIDEWALK].size, [512; 2]);
        assert!(meshes.iter().all(|mesh| !mesh.triangles.is_empty()));
        eprintln!(
            "Aurora street tiles={} bytes={}",
            meshes.len(),
            streets.bytes()
        );
        // A second view looks at a transition between the two authored surfaces.
        let bytes = super::super::resource(
            &package,
            Tgi {
                type_id: types::WORLD_ROADS,
                group: 0,
                instance: 1,
            },
        )?;
        let roads = Network::read(&bytes)?;
        assert_eq!(
            (roads.roads.len(), roads.nodes.len(), roads.sets.len()),
            (94, 26, 3)
        );
        let centre = roads
            .nodes
            .iter()
            .map(|node| node.centre)
            .find(|&centre| {
                [1, 2].into_iter().all(|id| {
                    roads
                        .roads
                        .iter()
                        .any(|(curve, set)| *set == id && near(curve, centre, RADIUS))
                })
            })
            .context("no visible texture transition")?;
        let both = load(world, &vfs, [centre.x, 0., centre.y], 0., far)?
            .context("no streets at the transition")?;
        let meshes = sparse_meshes(&both);
        assert!(meshes.iter().all(|mesh| mesh.parts.len() == 2 * PARTS));
        assert_eq!(both.textures.len(), 2 * PARTS);
        for part in [CARRIAGEWAY, PARTS + CARRIAGEWAY] {
            assert!(meshes.iter().any(|mesh| !mesh.parts[part].is_empty()));
        }
        for part in [CARRIAGEWAY, JUNCTION, SIDEWALK, CROSSING] {
            assert!(both.textures[PARTS + part].data == streets.textures[part].data);
        }
        assert!(both.textures[CARRIAGEWAY].data != streets.textures[CARRIAGEWAY].data);
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed base world"]
    fn installed_monotone_sidewalk_meets_the_lot_edge() -> Result<()> {
        use oh_formats::lot;
        use std::path::PathBuf;

        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let world =
            PathBuf::from(&root).join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let package = Package::open(&world)?;
        let bytes = super::super::resource(
            &package,
            Tgi {
                type_id: types::WORLD_ROADS,
                group: 0,
                instance: 1,
            },
        )?;
        let roads = world_roads::parse(&bytes)?;
        assert_eq!(
            (
                roads.road_nodes,
                roads.nodes.len(),
                roads.roads.len(),
                roads.walkways.len()
            ),
            (54, 55, 142, 37)
        );
        assert_eq!(roads.materials.len(), 6);
        // The unread table of the file names the road that the game knows itself.
        let textures = Network::read(&bytes)?.textures(0)?;
        assert_eq!(textures.asphalt, roads.materials[0].texture);
        assert_eq!(textures.sidewalk, roads.materials[1].texture);
        assert_eq!(textures.markings, roads.materials[4].texture);
        let descriptor = super::super::resource(
            &package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: 0x6c11_001b_a64b_daf0,
            },
        )?;
        let lot = lot::parse_description(&descriptor)?;
        let heights = Heights::read(&package)?;
        let frame = Frame::new(lot.origin, lot.heading);
        let (mesh, sets) = build(
            &Network::read(&bytes)?,
            &|point| heights.at(point),
            frame,
            frame.origin,
        )?
        .context("no streets")?;
        assert_eq!(sets, [0]);
        // The street in front of the lot: its sidewalk ends on the lot's x = 0 edge.
        let sidewalk = part_points(&mesh, SIDEWALK);
        let [width, depth] = lot.dimensions.map(|side| side as f32);
        let on_edge = sidewalk
            .iter()
            .filter(|p| p.x.abs() < 0.05 && (0. ..=depth).contains(&p.z))
            .count();
        assert!(on_edge > 4, "{on_edge} sidewalk vertices on the lot edge");
        // No street surface reaches into the lot.
        for part in [CARRIAGEWAY, JUNCTION] {
            assert!(!part_points(&mesh, part)
                .iter()
                .any(|p| p.x > 0.05 && p.x < width - 0.05 && p.z > 0.05 && p.z < depth - 0.05));
        }
        let install = oh_vfs::GameInstall::discover(Path::new(&root))?;
        let dir = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(
            install.sources().to_vec(),
            &dir.path().join("installed.idx"),
        )?;
        let prepared = load(&world, &vfs, lot.origin, lot.heading, (Levels::Sparse, &[]))?
            .context("no streets")?;
        assert_eq!(prepared.textures[0].size, [CARRIAGEWAY_PIXELS; 2]);
        assert_eq!(prepared.textures[2].size, [512; 2]);
        Ok(())
    }

    /// Crossings of each installed world, and that every set in use has the textures of
    /// crossings and corners.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn installed_worlds_have_their_crossings() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let root = std::path::PathBuf::from(root);
        let install = oh_vfs::GameInstall::discover(&root)?;
        let dir = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(
            install.sources().to_vec(),
            &dir.path().join("installed.idx"),
        )?;
        let read = |key: Tgi| {
            let resource = vfs.find(&key).with_context(|| format!("missing {key}"))?;
            vfs.read(&resource).with_context(|| format!("read {key}"))
        };
        let mut total = 0;
        let packs = (1..=11).map(|pack| root.join(format!("EP{pack}")));
        for pack in packs.chain([root.clone()]) {
            let Ok(files) = std::fs::read_dir(pack.join("GameData/Shared/NonPackaged/Worlds"))
            else {
                continue;
            };
            for file in files {
                let path = file?.path();
                if path.extension() != Some("world".as_ref()) {
                    continue;
                }
                let key = Tgi {
                    type_id: types::WORLD_ROADS,
                    group: 0,
                    instance: 1,
                };
                let package = Package::open(&path)?;
                let Ok(bytes) = super::super::resource(&package, key) else {
                    continue;
                };
                let network = Network::read(&bytes)?;
                let mut sides = BTreeMap::new();
                for node in &network.nodes {
                    *sides.entry(node.set).or_insert(0) +=
                        node.linked.iter().filter(|linked| **linked).count();
                }
                for (&set, &count) in &sides {
                    let keys = network.textures(set)?;
                    let asphalt = read(keys.asphalt)?;
                    over_asphalt(&asphalt, &read(keys.crossing)?)?;
                    over_asphalt(&asphalt, &read(keys.corner)?)?;
                    total += count;
                }
                println!("{:?} {sides:?}", path.file_stem());
            }
        }
        assert_eq!(total, 1327);
        Ok(())
    }
}
