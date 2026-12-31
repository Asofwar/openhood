//! Lays flat streets on the triangles that draw the land.
//!
//! The land is drawn from simplified meshes, not from the height map, so a street
//! at the heights of the map sinks into the land and shows holes. The original
//! has no such mesh: it bakes the streets into the picture of the land.

use std::collections::HashMap;

use anyhow::Result;
use glam::{Vec2, Vec3};
use oh_formats::rcol::Mesh;
use oh_render::preview::{PreparedMesh, Vertex};

use super::super::land_rim::Rim;
use super::{with_parts, CARRIAGEWAY_LIFT, PARTS, SIDEWALK, SIDEWALK_LIFT};

/// Side of the squares that sort the triangles of the streets.
const CELL: f32 = 8.;
/// Corners are rounded to this part of a metre, so that neighbours share them.
const GRID: f32 = 1024.;

type Corners = [Vec3; 3];

/// Streets sorted by place.
pub(super) struct Drape<'a> {
    streets: &'a PreparedMesh,
    /// Triangles in each square, with the draw range they belong to.
    cells: HashMap<[i32; 2], Vec<(usize, usize)>>,
}

impl<'a> Drape<'a> {
    pub fn new(streets: &'a PreparedMesh) -> Self {
        let mut cells: HashMap<_, Vec<_>> = HashMap::new();
        for (part, range) in streets.parts.iter().enumerate() {
            for first in (range.start as usize..range.end as usize).step_by(3) {
                let corners = corners(streets, first).1;
                for cell in squares(corners) {
                    cells.entry(cell).or_default().push((part, first));
                }
            }
        }
        Self { streets, cells }
    }

    /// Cuts the streets along the triangles of the land and lifts each piece above
    /// its triangle. The draw ranges stay. Streets beside the land are left out,
    /// and nothing remains when no street crosses it. The rim of the land gives the
    /// one of the streets, so that they stay on the land when its border moves.
    pub fn over(&self, land: &PreparedMesh, rim: &Rim) -> Result<Option<(PreparedMesh, Rim)>> {
        let mut mesh = Mesh::default();
        let feet = rim.feet(land.vertices.len());
        let mut rim = Rim::default();
        let mut parts = vec![Vec::new(); self.streets.parts.len()];
        let mut known = HashMap::new();
        let mut found = Vec::new();
        for first in (0..land.triangles.len()).step_by(3) {
            let ground = corners(land, first).1;
            let Some(on_ground) = Plane::new(ground) else {
                continue;
            };
            let feet = std::array::from_fn(|corner| feet[land.triangles[first + corner] as usize]);
            found.clear();
            found.extend((squares(ground).filter_map(|cell| self.cells.get(&cell))).flatten());
            found.sort_unstable();
            found.dedup();
            for &(part, first) in &found {
                let (vertices, street) = corners(self.streets, first);
                let Some(on_street) = Plane::new(street) else {
                    continue;
                };
                let lift = if part % PARTS == SIDEWALK {
                    SIDEWALK_LIFT
                } else {
                    CARRIAGEWAY_LIFT
                };
                let mut corner = |point: Vec2| {
                    let point = (point * GRID).round() / GRID;
                    let weights = on_street.weights(point);
                    let uv = blend(vertices.map(|v| Vec2::from_array(v.uv)), weights);
                    let key = [point.x, point.y, uv.x, uv.y].map(|v| (v * GRID).round() as i32);
                    *known.entry((part, key)).or_insert_with(|| {
                        let on_land = on_ground.weights(point);
                        let height = blend(ground.map(|p| p.y), on_land) + lift;
                        let normal = blend(vertices.map(|v| Vec3::from_array(v.normal)), weights);
                        let index = mesh.positions.len() as u32;
                        mesh.positions.push([point.x, height, point.y]);
                        rim.add_on(index, height, feet, on_land);
                        mesh.normals
                            .push(normal.try_normalize().unwrap_or(Vec3::Y).to_array());
                        mesh.uvs.push(uv.to_array());
                        index
                    })
                };
                let piece: Vec<u32> = common(street, ground)
                    .into_iter()
                    .map(&mut corner)
                    .collect();
                for pair in piece.windows(2).skip(1) {
                    let face = [piece[0], pair[0], pair[1]];
                    let [a, b, c] = face.map(|index| mesh.positions[index as usize]);
                    if twice_area([a, b, c].map(Vec3::from_array)) < 0. {
                        parts[part].extend(face);
                    }
                }
            }
        }
        if parts.iter().all(Vec::is_empty) {
            return Ok(None);
        }
        Ok(Some((with_parts(mesh, parts)?, rim)))
    }
}

fn corners(mesh: &PreparedMesh, first: usize) -> ([&Vertex; 3], Corners) {
    let vertices =
        std::array::from_fn(|corner| &mesh.vertices[mesh.triangles[first + corner] as usize]);
    (vertices, vertices.map(|v| Vec3::from_array(v.position)))
}

fn flat(point: Vec3) -> Vec2 {
    Vec2::new(point.x, point.z)
}

/// Twice the area seen from above, negative for a triangle that faces up.
fn twice_area(corners: Corners) -> f32 {
    let [a, b, c] = corners.map(flat);
    (b - a).perp_dot(c - a)
}

/// The squares that the box around a triangle touches.
fn squares(corners: Corners) -> impl Iterator<Item = [i32; 2]> {
    let [a, b, c] = corners.map(flat);
    let low = (a.min(b).min(c) / CELL).floor().as_ivec2();
    let high = (a.max(b).max(c) / CELL).floor().as_ivec2();
    (low.x..=high.x).flat_map(move |x| (low.y..=high.y).map(move |z| [x, z]))
}

/// Finds the weights of the corners of a triangle at a point of the map.
struct Plane {
    corner: Vec2,
    sides: [Vec2; 2],
    area: f32,
}

impl Plane {
    /// A triangle that stands upright covers nothing of the map.
    fn new(corners: Corners) -> Option<Self> {
        let [a, b, c] = corners.map(flat);
        let area = (b - a).perp_dot(c - a);
        (area.abs() > 1e-6).then_some(Self {
            corner: a,
            sides: [b - a, c - a],
            area,
        })
    }

    fn weights(&self, point: Vec2) -> [f32; 3] {
        let offset = point - self.corner;
        let b = offset.perp_dot(self.sides[1]) / self.area;
        let c = self.sides[0].perp_dot(offset) / self.area;
        [1. - b - c, b, c]
    }
}

fn blend<T>([a, b, c]: [T; 3], weights: [f32; 3]) -> T
where
    T: std::ops::Mul<f32, Output = T> + std::ops::Add<Output = T>,
{
    a * weights[0] + b * weights[1] + c * weights[2]
}

/// The part of the map that both triangles cover, in the turn of the first.
fn common(street: Corners, ground: Corners) -> Vec<Vec2> {
    let turn = twice_area(ground).signum();
    let ground = ground.map(flat);
    let mut piece = street.map(flat).to_vec();
    for side in 0..3 {
        let start = ground[side];
        let along = (ground[(side + 1) % 3] - start) * turn;
        let inside = |point: Vec2| along.perp_dot(point - start);
        let whole = std::mem::take(&mut piece);
        for (index, &to) in whole.iter().enumerate() {
            let from = whole[(index + whole.len() - 1) % whole.len()];
            let (before, after) = (inside(from), inside(to));
            if (before < 0.) != (after < 0.) {
                piece.push(from + (to - from) * (before / (before - after)));
            }
            if after >= 0. {
                piece.push(to);
            }
        }
    }
    piece
}

#[cfg(test)]
mod tests {
    use super::super::super::land_rim::distant_neighbours;
    use super::super::*;
    use super::*;
    use oh_formats::lot;

    fn land(positions: Vec<[f32; 3]>, indices: Vec<u32>) -> Result<PreparedMesh> {
        prepare_mesh(&Mesh {
            normals: vec![[0., 1., 0.]; positions.len()],
            uvs: vec![[0.; 2]; positions.len()],
            positions,
            indices,
            ..Default::default()
        })
    }

    /// Area of a draw range seen from above.
    fn area(mesh: &PreparedMesh, part: usize) -> f64 {
        let range = mesh.parts[part].clone();
        (range.step_by(3))
            .map(|first| f64::from(twice_area(corners(mesh, first as usize).1).abs()) / 2.)
            .sum()
    }

    /// Height of the streets above the land where it is least, which is at a corner
    /// of a piece that a triangle of each shares.
    fn above(streets: &PreparedMesh, land: &PreparedMesh) -> f32 {
        let sorted = Drape::new(streets);
        let mut lowest = f32::MAX;
        for ground in (0..land.triangles.len()).step_by(3) {
            let ground = corners(land, ground).1;
            let Some(on_ground) = Plane::new(ground) else {
                continue;
            };
            let near = squares(ground).filter_map(|cell| sorted.cells.get(&cell));
            for &(_, first) in near.flatten() {
                let street = corners(streets, first).1;
                let Some(on_street) = Plane::new(street) else {
                    continue;
                };
                for point in common(street, ground) {
                    let street = blend(street.map(|p| p.y), on_street.weights(point));
                    let ground = blend(ground.map(|p| p.y), on_ground.weights(point));
                    lowest = lowest.min(street - ground);
                }
            }
        }
        lowest
    }

    #[test]
    fn a_street_follows_the_triangles_of_the_land() -> Result<()> {
        // The land has a ridge of 3 m across the street, the height map is flat.
        let positions = [-10., 7.3, 50.]
            .into_iter()
            .flat_map(|x| [-20., 20.].map(|z| [x, if x == 7.3 { 3. } else { 0. }, z]))
            .collect();
        let land = land(positions, vec![0, 1, 2, 2, 1, 3, 2, 3, 4, 4, 3, 5])?;
        let line = Curve {
            points: [[0., 0.], [10., 0.], [20., 0.], [30., 0.]],
        };
        let roads = Network {
            nodes: Vec::new(),
            roads: vec![(line, 1)],
            sets: Vec::new(),
        };
        let (street, _) =
            build(&roads, &|_| 0., Frame::new([0.; 3], 0.), Vec2::ZERO)?.context("no street")?;
        assert!(above(&street, &land) < -2.9, "the ridge covers the street");
        let laid = Drape::new(&street)
            .over(&land, &Rim::default())?
            .context("no street on the land")?
            .0;
        assert!((above(&laid, &land) - SIDEWALK_LIFT).abs() < 1e-3);
        // Nothing is lost, turned over or drawn with another image.
        assert_eq!(laid.parts.len(), street.parts.len());
        for part in [CARRIAGEWAY, JUNCTION, SIDEWALK] {
            assert!((area(&laid, part) - area(&street, part)).abs() < 0.01);
        }
        for face in (0..laid.triangles.len()).step_by(3) {
            assert!(twice_area(corners(&laid, face).1) < 0.);
        }
        for index in laid.parts[CARRIAGEWAY].clone() {
            let vertex = &laid.vertices[laid.triangles[index as usize] as usize];
            let [x, _, z] = vertex.position;
            let across = (z.abs() / HALF_CARRIAGEWAY - (vertex.uv[0] - 0.5).abs() * 2.).abs();
            assert!(across < 1e-3 && (vertex.uv[1] - x / MARKING_REPEAT).abs() < 1e-3);
        }
        // Other land has no streets.
        let mut away = land;
        away.translate([0., 0., 100.]);
        assert!(Drape::new(&street).over(&away, &Rim::default())?.is_none());
        Ok(())
    }

    /// The asphalt goes on into a rounded corner without a step, and no land shows in the
    /// step from there down to the sidewalk of the streets.
    #[test]
    fn a_street_stays_on_a_border_that_moves() -> Result<()> {
        let positions: Vec<_> = [230., 243., 256.]
            .into_iter()
            .flat_map(|x| [100., 140.].map(|z| [x, 0., z]))
            .collect();
        let mut rim = Rim::default();
        for (index, &[x, y, z]) in positions.iter().enumerate() {
            rim.add(index, y, Vec2::new(x, z), 3.);
        }
        let mut land = land(positions, vec![0, 1, 2, 2, 1, 3, 2, 3, 4, 4, 3, 5])?;
        let line = Curve {
            points: [[228., 120.], [238., 120.], [248., 120.], [258., 120.]],
        };
        let roads = Network {
            nodes: Vec::new(),
            roads: vec![(line, 1)],
            sets: Vec::new(),
        };
        let (street, _) = build(
            &roads,
            &|_| 0.,
            Frame::new([0.; 3], 0.),
            Vec2::new(240., 120.),
        )?
        .context("no street")?;
        let (mut laid, streets) = Drape::new(&street)
            .over(&land, &rim)?
            .context("no street on the land")?;
        for distant in [vec![[256, 0]], vec![]] {
            let distant = distant_neighbours([0, 0], |tile| distant.contains(&tile));
            rim.level(distant, &mut land.vertices);
            streets.level(distant, &mut laid.vertices);
            let highest = (land.vertices.iter()).fold(0f32, |top, v| top.max(v.position[1]));
            assert_eq!(highest, if distant == 0 { 0. } else { 3. });
            assert!((above(&laid, &land) - SIDEWALK_LIFT).abs() < 1e-3);
        }
        Ok(())
    }

    #[test]
    fn a_rounded_corner_is_level_with_the_crossings() -> Result<()> {
        let positions = [-20., 20.]
            .into_iter()
            .flat_map(|x| [-20., 20.].map(|z| [x, 0., z]))
            .collect();
        let land = land(positions, vec![0, 1, 2, 2, 1, 3])?;
        let roads = Network {
            nodes: vec![super::super::Node {
                centre: Vec2::ZERO,
                set: 0,
                angle: 0.,
                linked: [true; 4],
            }],
            roads: Vec::new(),
            sets: Vec::new(),
        };
        let (street, _) =
            build(&roads, &|_| 0., Frame::new([0.; 3], 0.), Vec2::ZERO)?.context("no junction")?;
        let laid = Drape::new(&street)
            .over(&land, &Rim::default())?
            .context("no junction on the land")?
            .0;
        for (part, lift) in [
            (CROSSING, CARRIAGEWAY_LIFT),
            (CORNER, CARRIAGEWAY_LIFT),
            (SIDEWALK, SIDEWALK_LIFT),
        ] {
            assert!(!laid.parts[part].is_empty(), "{part}");
            for index in laid.parts[part].clone() {
                let vertex = &laid.vertices[laid.triangles[index as usize] as usize];
                assert!((vertex.position[1] - lift).abs() < 1e-4, "{part}");
            }
        }
        assert!((area(&laid, SIDEWALK) - area(&laid, CORNER)).abs() < 0.01);
        Ok(())
    }

    /// Two lots of Barnacle Bay whose street had holes.
    #[test]
    #[ignore = "requires OPENHOOD_USER_DIR with Barnacle Bay installed"]
    fn installed_streets_of_barnacle_bay_have_no_holes() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_USER_DIR").context("missing OPENHOOD_USER_DIR")?;
        let world = Path::new(&root).join("InstalledWorlds/Barnacle Bay.world");
        let package = Package::open(&world)?;
        let resource = |type_id, instance| {
            let key = Tgi {
                type_id,
                group: 0,
                instance,
            };
            super::super::super::resource(&package, key)
        };
        let roads = Network::read(&resource(types::WORLD_ROADS, 1)?)?;
        let heights = Heights::read(&package)?;
        for id in [0x7880_0033_3020_F0C0, 0x7880_0035_14D3_B620] {
            let description = resource(types::LDES, id)?;
            let lot = lot::parse_description(&description)?;
            let frame = Frame::new(lot.origin, lot.heading);
            let (streets, _) = build(&roads, &|point| heights.at(point), frame, frame.origin)?
                .context("no streets")?;
            let drape = Drape::new(&streets);
            let crossed = tiles(&streets, frame, heights.size);
            for sparse in [false, true] {
                let mut laid_area = 0.;
                let mut sunk = f32::MAX;
                let (mut bytes, mut triangles) = (0, 0);
                for &tile in &crossed {
                    let place = (lot.origin, [frame.x_axis, frame.z_axis]);
                    let (land, rim) =
                        world_mesh::read_tile(&package, (tile, sparse), heights.scale, place)?;
                    sunk = sunk.min(above(&streets, &land));
                    let Some((laid, _)) = drape.over(&land, &rim)? else {
                        continue;
                    };
                    let lift = above(&laid, &land);
                    assert!(
                        (lift - SIDEWALK_LIFT).abs() < 0.01,
                        "{lift} m over {tile:?}"
                    );
                    laid_area += (0..laid.parts.len())
                        .map(|part| area(&laid, part))
                        .sum::<f64>();
                    bytes += laid.buffer_bytes();
                    triangles += laid.triangles.len() / 3;
                }
                let whole: f64 = (0..streets.parts.len())
                    .map(|part| area(&streets, part))
                    .sum();
                eprintln!(
                    "{id:016X} sparse {sparse}: {whole} m2, {laid_area} m2 laid, {triangles} triangles, {bytes} bytes, by the height map {sunk} m"
                );
                assert!((laid_area - whole).abs() < whole * 1e-3);
            }
        }
        Ok(())
    }
}
