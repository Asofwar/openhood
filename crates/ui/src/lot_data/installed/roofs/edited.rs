//! Catalog surfaces for an edited lot. There is no baked distance mesh
//! for new slopes, and an old atlas cannot represent a new roof pattern.
//! The gable walls below stand under the roofs of any lot.

use super::{
    ensure, AssetKey, BTreeMap, BTreeSet, Context, GableWall, Gables, LotSpec, MaterialSpec, Piece,
    Profiles, Result, RoofDetails, RoofNoise, RoofSurface, RoofWallFace, Tgi, UpperEdge, Vec2,
    Vec3,
};

type Point = [f32; 3];
type Uv = [f32; 2];
const DEPTH: f32 = 0.25;

pub(super) fn append(
    lot: &mut LotSpec,
    details: &mut RoofDetails,
    id: u32,
    level: u32,
    piece: Piece,
    (texture, noise): (Tgi, Option<RoofNoise>),
    atlas: bool,
) -> Result<()> {
    ensure!(!details.pieces.contains_key(&id), "duplicate edited roof");
    let profiles = details.profiles.as_ref();
    let peak = oh_world::lot_roof::height(
        piece.shape,
        piece.base,
        lot.size.map(|v| v as f32),
        profiles,
    )
    .context("missing roof profile")?;
    let mut shell = Shell {
        faces: Vec::new(),
        atlas,
        peak,
    };
    shell.build(&piece, profiles)?;
    ensure!(!shell.faces.is_empty(), "empty edited roof");
    let color = [128, 128, 128, 255];
    let texture = Some(AssetKey(texture));
    let material = if let Some(found) = lot.materials.iter().find(|m| {
        m.color == color && m.texture == texture && details.noise.get(&m.id) == noise.as_ref()
    }) {
        found.id
    } else {
        let id = match lot.materials.iter().map(|m| m.id).max() {
            Some(last) => last.checked_add(1).context("too many roof materials")?,
            None => 0,
        };
        lot.materials.push(MaterialSpec { id, color, texture });
        details.noise.extend(noise.map(|noise| (id, noise)));
        id
    };
    details.pieces.insert(id, piece);
    details.surfaces.push(RoofSurface {
        id,
        level,
        material,
        faces: shell.faces,
    });
    Ok(())
}

struct Shell {
    faces: Vec<RoofWallFace>,
    atlas: bool,
    peak: f32,
}

impl Shell {
    fn build(&mut self, piece: &Piece, profiles: Option<&Profiles>) -> Result<()> {
        if let Some(grid) = piece.grid() {
            let [width, depth] = grid.cells;
            let row = |z| {
                (0..=width)
                    .map(|x| {
                        piece
                            .vertex([x, z], profiles)
                            .context("missing edited roof vertex")
                    })
                    .collect::<Result<Vec<_>>>()
            };
            let mut previous = row(0)?;
            for z in 0..depth {
                let next = row(z + 1)?;
                for x in 0..width as usize {
                    let [a, b, c, d] = [previous[x], previous[x + 1], next[x], next[x + 1]];
                    let odd = (x + z as usize).is_multiple_of(2) != grid.even;
                    self.cell([a, b, c, d], odd);
                    if x == 0 {
                        self.fascia(a, c);
                    }
                    if x + 1 == width as usize {
                        self.fascia(d, b);
                    }
                    if z == 0 {
                        self.fascia(b, a);
                    }
                    if z + 1 == depth {
                        self.fascia(c, d);
                    }
                }
                previous = next;
            }
        } else {
            let radial = piece
                .radial_mesh(profiles)
                .context("missing curved roof surface")?;
            for corners in radial.cells() {
                self.cell(corners, false);
            }
            let rim = radial.rim();
            for i in 0..rim.len() {
                self.fascia(rim[i], rim[(i + 1) % rim.len()]);
            }
        }
        Ok(())
    }

    fn add(&mut self, points: [Point; 3], uv: [Uv; 3]) {
        // A fan has only one nondegenerate triangle at the centre.
        let [a, b, c] = points.map(Vec3::from_array);
        if (b - a).cross(c - a).length_squared() > 0. {
            self.faces.push((points, uv));
        }
    }

    fn cell(&mut self, points: [Point; 4], odd: bool) {
        let [a, b, c, d] = points.map(|p| p[1]);
        let along = b - a + d - c;
        let across = c - a + d - b;
        let ridge = points.iter().any(|p| (p[1] - self.peak).abs() < 0.001);
        let origin = if ridge { [204.5, 0.5] } else { [0.5, 306.5] };
        let uv = [[0., 0.], [1., 0.], [0., 1.], [1., 1.]].map(|[x, z]| {
            // Texture rows follow the downhill direction of each face.
            let local = if along.abs() > across.abs() {
                if along >= 0. {
                    [z, 1. - x]
                } else {
                    [1. - z, x]
                }
            } else if across >= 0. {
                [1. - x, 1. - z]
            } else {
                [x, z]
            };
            if self.atlas {
                [0, 1].map(|k| (origin[k] + 100. * local[k]) / 512.)
            } else {
                local
            }
        });
        let top = if odd {
            [[0, 2, 1], [1, 2, 3]]
        } else {
            [[0, 2, 3], [0, 3, 1]]
        };
        for indices in top {
            self.add(indices.map(|i| points[i]), indices.map(|i| uv[i]));
        }
        let (lo, hi) = if self.atlas {
            (0.5 / 512., 508.5 / 512.)
        } else {
            (0., 1.)
        };
        let sheet = [[lo, lo], [hi, lo], [lo, hi], [hi, hi]];
        let (bottom, texels) = if odd {
            ([[0, 1, 2], [1, 3, 2]], [[0, 3, 2], [0, 1, 3]])
        } else {
            ([[1, 3, 0], [3, 2, 0]], [[0, 1, 2], [1, 3, 2]])
        };
        for (indices, coords) in bottom.into_iter().zip(texels) {
            self.add(
                indices.map(|i| underside(points[i])),
                coords.map(|i| sheet[i]),
            );
        }
    }

    fn fascia(&mut self, a: Point, b: Point) {
        let (lo, hi) = if self.atlas {
            (408.5 / 512., 508.5 / 512.)
        } else {
            (0., 1.)
        };
        self.add(
            [a, underside(a), underside(b)],
            [[lo, lo], [lo, hi], [hi, hi]],
        );
        self.add([a, underside(b), b], [[lo, lo], [hi, hi], [hi, lo]]);
    }
}

fn underside([x, y, z]: Point) -> Point {
    [x, y - DEPTH, z]
}

/// Keep the wall's own finish on each side. The graph identifies an
/// actual wall; a projected eave alone never creates one. Edges in `built`
/// already have their wall. The ordinary walls of all built edges leave the
/// lot; an edge no roof can cut keeps its ordinary wall and is counted.
pub(super) fn gables(
    lot: &mut LotSpec,
    edges: &[UpperEdge],
    built: &BTreeSet<u32>,
    finishes: &BTreeMap<u32, [u32; 2]>,
    (roofs, profiles): (&[(u32, u32, &Piece)], Option<&Profiles>),
    gables: &mut Gables,
) {
    let size = lot.size.map(|v| v as f32);
    for edge in edges.iter().filter(|edge| !built.contains(&edge.id)) {
        let [a, b] = edge.points.map(|p| Vec2::new(p[0] as f32, p[1] as f32));
        let centre = (a + b) * 0.5;
        let normal = (b - a).perp().normalize_or_zero();
        let candidate = |&(id, level, piece): &(u32, u32, &Piece)| {
            if level != edge.level
                || !matches!(piece.shape.kind, 1..=3 | 6 | 10..=12 | 14 | 18..=20 | 23..=25)
            {
                return None;
            }
            let within = |point: Vec2| {
                oh_world::lot_roof::contains(piece.shape, size, point.to_array(), false)
            };
            let front = within(centre + normal * 0.075);
            let back = within(centre - normal * 0.075);
            if front == back {
                return None;
            }
            let top = |point: Vec2| {
                let y = piece.height(point.to_array(), profiles)?;
                Some((y - DEPTH).max(piece.base) + 0.05)
            };
            let span = [top(a)?, top(b)?];
            Some((id, piece.base, span, back))
        };
        let best = roofs
            .iter()
            .filter_map(candidate)
            .max_by(|a, b| (a.2[0] + a.2[1]).total_cmp(&(b.2[0] + b.2[1])));
        let mut skip = |reason| *gables.skipped.entry(reason).or_insert(0) += 1;
        let Some((roof_id, base, top, front_outside)) = best else {
            skip("no roof ends at them");
            continue;
        };
        if !finishes.contains_key(&edge.id) {
            skip("no finish");
            continue;
        }
        let free = edge.points.map(|point| {
            !edges.iter().any(|other| {
                if other.id == edge.id
                    || other.level != edge.level
                    || !other.points.contains(&point)
                {
                    return false;
                }
                let [p, q] = other.points.map(|v| Vec2::new(v[0] as f32, v[1] as f32));
                (q - p).dot(normal).abs() < 0.001
            })
        });
        gables.near.push(GableWall {
            roof_id,
            id: edge.id,
            level: edge.level,
            from: edge.points[0],
            to: edge.points[1],
            base,
            top,
            height: edge.height,
            front_outside,
            free,
            openings: Vec::new(),
        });
    }
    let cut: BTreeSet<_> = gables.near.iter().map(|wall| wall.id).collect();
    lot.walls
        .retain(|wall| !cut.contains(&wall.id) && !built.contains(&wall.id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_world::lot_roof::RoofShape;

    fn piece(kind: u32) -> Piece {
        Piece::new(
            RoofShape {
                kind,
                start: [6., 8.],
                end: [18., 14.],
                rise: 0.5,
                square_ridge_x: true,
            },
            1,
            3.12,
            [24., 20.],
        )
        .unwrap()
    }

    fn edge(id: u32, points: [[u32; 2]; 2]) -> UpperEdge {
        UpperEdge {
            id,
            level: 2,
            points,
            height: 3.,
            product: Tgi {
                type_id: oh_formats::catalog_wall::TYPE,
                group: 0,
                instance: 1,
            },
        }
    }

    fn plain_wall(edge: &UpperEdge) -> oh_world::lot::WallSpec {
        oh_world::lot::WallSpec {
            id: edge.id,
            level: edge.level,
            room: None,
            from: edge.points[0],
            to: edge.points[1],
            height: 3.,
            material: 0,
            openings: Vec::new(),
        }
    }

    #[test]
    fn a_gable_keeps_the_height_of_its_wall_whatever_the_roof_base() {
        // The roof corner lies 1 mm above the plane of its own floor.
        let mut lot = crate::lot_data::demo::courtyard();
        let mut piece = piece(1);
        piece.base = lot.levels[1].elevation + 0.001;
        let edges = [edge(8, [[6, 9], [6, 10]])];
        let mut walls = Gables::default();
        gables(
            &mut lot,
            &edges,
            &BTreeSet::new(),
            &BTreeMap::from([(8, [3, 4])]),
            (&[(5, 2, &piece)], None),
            &mut walls,
        );
        assert_eq!(walls.near[0].height, 3.);
    }

    #[test]
    fn only_a_wall_that_a_roof_can_cut_becomes_a_gable() {
        let mut lot = crate::lot_data::demo::courtyard();
        let edges = [
            edge(108, [[6, 8], [6, 9]]),
            edge(109, [[6, 9], [6, 10]]),
            edge(110, [[2, 2], [2, 3]]),
        ];
        lot.walls = edges.iter().map(plain_wall).collect();
        let finishes = BTreeMap::from([(108, [3, 4]), (110, [3, 4])]);
        let cut = |lot: &mut LotSpec, roofs: &[(u32, u32, &Piece)]| {
            let mut walls = Gables::default();
            let none = BTreeSet::new();
            gables(lot, &edges, &none, &finishes, (roofs, None), &mut walls);
            walls
        };
        // The style of the roof is unreadable, or its kind has no gable.
        for roofs in [&[][..], &[(5, 2, &piece(8))]] {
            assert!(cut(&mut lot, roofs).near.is_empty());
            assert_eq!(lot.walls.len(), 3);
        }
        let walls = cut(&mut lot, &[(5, 2, &piece(1))]);
        assert_eq!(walls.near.iter().map(|w| w.id).collect::<Vec<_>>(), [108]);
        assert_eq!(
            walls.skipped,
            BTreeMap::from([("no finish", 1), ("no roof ends at them", 1)])
        );
        let plain: Vec<_> = lot.walls.iter().map(|wall| wall.id).collect();
        assert_eq!(plain, [109, 110]);
    }

    #[test]
    fn edited_grid_uses_the_selected_texture_and_keeps_both_finished_gable_edges() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        lot.roofs.clear();
        let mut details = RoofDetails::default();
        let key = Tgi {
            type_id: oh_formats::types::DDS,
            group: 7,
            instance: 91,
        };
        append(&mut lot, &mut details, 5, 2, piece(1), (key, None), true)?;
        let roof = &details.surfaces[0];
        let material = lot
            .materials
            .iter()
            .find(|m| m.id == roof.material)
            .unwrap();
        assert_eq!(material.texture, Some(AssetKey(key)));
        assert_eq!(roof.faces.len(), 26 * 14 * 4 + 2 * (26 + 14) * 2);
        let normals: Vec<_> = roof
            .faces
            .iter()
            .map(|(face, uv)| {
                assert!(uv.iter().flatten().all(|v| (0. ..=1.).contains(v)));
                let [a, b, c] = face.map(Vec3::from_array);
                (b - a).cross(c - a)
            })
            .collect();
        assert!(normals.iter().any(|n| n.y > 0.));
        assert!(normals.iter().any(|n| n.y < 0.));
        assert!(normals.iter().any(|n| n.y == 0.));
        let edges = [
            edge(8, [[6, 8], [6, 9]]),
            edge(9, [[6, 9], [6, 10]]),
            edge(10, [[2, 2], [2, 3]]),
        ];
        let finishes = BTreeMap::from([(8, [3, 4]), (9, [3, 4]), (10, [3, 4])]);
        let mut walls = Gables::default();
        let none = BTreeSet::new();
        let roofs = [(5, 2, &details.pieces[&5])];
        gables(
            &mut lot,
            &edges,
            &none,
            &finishes,
            (&roofs, None),
            &mut walls,
        );
        assert_eq!(walls.skipped, BTreeMap::from([("no roof ends at them", 1)]));
        assert_eq!(walls.near.len(), 2);
        assert_eq!(walls.near[0].free, [true, false]);
        assert_eq!(walls.near[1].free, [false, true]);
        assert_eq!(walls.near[0].roof_id, 5);
        assert!(walls.near[0].front_outside);
        assert_eq!(walls.near[0].top[1], walls.near[1].top[0]);
        assert!((walls.near[0].top[0] - 3.17).abs() < 1e-5);

        // Edges that already have their wall are left out.
        let mut authored = Gables::default();
        let built = BTreeSet::from([8]);
        gables(
            &mut lot,
            &edges,
            &built,
            &finishes,
            (&roofs, None),
            &mut authored,
        );
        assert_eq!(authored.near, walls.near[1..]);
        Ok(())
    }

    #[test]
    fn a_dome_and_diagonal_roof_share_the_material_but_keep_distinct_surfaces() -> Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        let mut details = RoofDetails::default();
        let key = Tgi {
            type_id: oh_formats::types::DDS,
            group: 7,
            instance: 92,
        };
        let count = lot.materials.len();
        for kind in [8, 13] {
            append(
                &mut lot,
                &mut details,
                kind,
                2,
                piece(kind),
                (key, None),
                false,
            )?;
        }
        assert_eq!(lot.materials.len(), count + 1);
        assert_eq!(details.surfaces.len(), 2);
        assert_eq!(details.surfaces[0].material, details.surfaces[1].material);
        // Products of one atlas differ in the map that colors it.
        let noise = RoofNoise {
            texture: Tgi {
                instance: 93,
                ..key
            },
            metres: 20.,
        };
        for id in [20, 21] {
            append(
                &mut lot,
                &mut details,
                id,
                2,
                piece(2),
                (key, Some(noise)),
                false,
            )?;
        }
        assert_eq!(lot.materials.len(), count + 2);
        let colored = details.surfaces[2].material;
        assert_eq!(details.surfaces[3].material, colored);
        assert_eq!(details.noise, BTreeMap::from([(colored, noise)]));
        Ok(())
    }
}
