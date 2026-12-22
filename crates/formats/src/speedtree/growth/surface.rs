//! Turns a grown plant into triangles.

use std::ops::Range;

use super::{
    add,
    curve::Sampled,
    dot,
    leaves::{difference, normalized},
    spend, Foliage, Plant, PlantLeaf, Random, Ribbon, Ring, Shoot, Vector, MAX_WORK,
    METRES_PER_FOOT,
};
use crate::{
    rcol::Error,
    speedtree::recipe::{FrondShape, Leaf, Recipe, Rectangle},
};

/// Part of a frond texture that is used along the ribbon.
const FROND_LENGTH: f32 = 0.999;

/// Triangles of one plant with all its levels of detail.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlantSurface {
    /// Corners of all triangles.
    pub vertices: Vec<SurfaceVertex>,
    /// Corners of the triangles, seen from both sides.
    pub indices: Vec<u32>,
    /// Indices of the branches of each level. They use the bark texture.
    pub branches: Vec<Range<u32>>,
    /// Indices of the fronds of each level. They and the leaves use the atlas.
    pub fronds: Vec<Range<u32>>,
    /// Indices of the leaves of each level.
    pub leaves: Vec<Range<u32>>,
}

/// Corner of a [`PlantSurface`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceVertex {
    /// Position in metres. For a leaf card the point where the leaf hangs.
    pub position: [f32; 3],
    /// Offset in metres to the right and up as the camera sees it.
    pub corner: [f32; 2],
    /// Direction of the surface for the light.
    pub normal: [f32; 3],
    /// Place on the texture in DDS coordinates.
    pub uv: [f32; 2],
    /// Color multiplier.
    pub color: [f32; 3],
}

impl SurfaceVertex {
    pub(super) fn is_finite(&self) -> bool {
        let numbers = [&self.position, &self.normal, &self.color];
        let mut numbers = numbers
            .into_iter()
            .flatten()
            .chain(&self.corner)
            .chain(&self.uv);
        numbers.all(|number| number.is_finite())
    }
}

impl Plant {
    /// Builds the triangles of the plant.
    ///
    /// # Errors
    ///
    /// Returns an error for a leaf or a frond without a place on the texture, for
    /// far more triangles than any plant of the game has and for dimensions that
    /// are not finite.
    pub fn surface(&self, recipe: &Recipe) -> Result<PlantSurface, Error> {
        let mut builder = Builder {
            surface: PlantSurface::default(),
            budget: MAX_WORK,
        };
        let ends = builder.shoots(&self.branches.all, Builder::branch)?;
        builder.surface.branches = levels(&ends, &self.branches.counts);
        let mut shape = CrossSection::new(recipe);
        let ends = builder.shoots(&self.fronds.all, |builder, shoot| {
            builder.frond(shoot, recipe, &mut shape)
        })?;
        builder.surface.fronds = levels(&ends, &self.fronds.counts);
        for foliage in &self.leaves {
            let start = builder.end();
            for leaf in &foliage.leaves {
                builder.leaf(leaf, foliage, recipe)?;
            }
            let end = builder.end();
            builder.surface.leaves.push(start..end);
        }
        if !builder
            .surface
            .vertices
            .iter()
            .all(SurfaceVertex::is_finite)
        {
            return Err(Error::Invalid("SPT plant dimensions"));
        }
        Ok(builder.surface)
    }
}

/// Index ranges of levels that each take the first shoots. `ends` starts with the
/// place before the first one.
fn levels(ends: &[u32], counts: &[usize]) -> Vec<Range<u32>> {
    counts.iter().map(|&count| ends[0]..ends[count]).collect()
}

struct Builder {
    surface: PlantSurface,
    budget: usize,
}

impl Builder {
    fn end(&self) -> u32 {
        self.surface.indices.len() as u32
    }

    fn shoots(
        &mut self,
        shoots: &[Shoot],
        mut build: impl FnMut(&mut Self, &Shoot) -> Result<(), Error>,
    ) -> Result<Vec<u32>, Error> {
        let mut ends = vec![self.end()];
        for shoot in shoots {
            build(self, shoot)?;
            ends.push(self.end());
        }
        Ok(ends)
    }

    fn branch(&mut self, shoot: &Shoot) -> Result<(), Error> {
        let mut last = None;
        for ring in &shoot.rings {
            // A branch below the first drawn level only carries its children.
            if ring.surface.is_empty() {
                return Ok(());
            }
            spend(&mut self.budget, ring.surface.len() + 1)?;
            let start = self.surface.vertices.len() as u32;
            self.surface.vertices.extend(section(ring));
            let row = start..self.surface.vertices.len() as u32;
            if let Some(last) = last.replace(row.clone()) {
                self.join(last, row);
            }
        }
        Ok(())
    }

    /// Connects two rows of corners, also when one has more of them.
    fn join(&mut self, lower: Range<u32>, upper: Range<u32>) {
        let steps = lower.len().max(upper.len());
        let corner = |row: &Range<u32>, step: usize| {
            let share = step as f32 / (steps - 1) as f32;
            row.start + (share * (row.len() - 1) as f32).round() as u32
        };
        let pairs = (0..steps).map(|step| (corner(&lower, step), corner(&upper, step)));
        let mut last = None;
        for (low, high) in pairs {
            if let Some((low_before, high_before)) = last.replace((low, high)) {
                let sides = [[low_before, high_before, low], [low, high_before, high]];
                let triangles = sides
                    .into_iter()
                    .filter(|[a, b, c]| a != b && b != c && a != c);
                self.surface.indices.extend(triangles.flatten());
            }
        }
    }

    fn frond(
        &mut self,
        shoot: &Shoot,
        recipe: &Recipe,
        shape: &mut CrossSection,
    ) -> Result<(), Error> {
        let Some(ribbon) = &shoot.ribbon else {
            return Ok(());
        };
        let place = ribbon.kind.and_then(|kind| recipe.atlas.fronds.get(kind));
        let place = place.ok_or(Error::Reference("SPT frond texture"))?;
        match shape {
            CrossSection::Blades(count) => {
                spend(
                    &mut self.budget,
                    shoot.rings.len().saturating_mul(2 * *count as usize),
                )?;
                for blade in 0..*count {
                    let turn = blade as f32 * 180. / *count as f32 + ribbon.roll;
                    self.ribbon(blade_rows(&shoot.rings, turn, ribbon.half_width), place);
                }
            }
            CrossSection::Profile { points, .. } => {
                spend(
                    &mut self.budget,
                    shoot.rings.len().saturating_mul(2 * *points as usize),
                )?;
                let line = shape.line(ribbon);
                self.ribbon(profile_rows(&shoot.rings, ribbon.roll, &line), place);
            }
        }
        Ok(())
    }

    /// Adds a ribbon. Every row goes from the left to the right edge. The texture
    /// follows the length of each line of points.
    fn ribbon(&mut self, rows: Vec<Vec<(Vector, Vector)>>, place: &Rectangle) {
        let columns = rows[0].len();
        let mut lengths = vec![vec![0.; columns]];
        for pair in rows.windows(2) {
            let last = &lengths[lengths.len() - 1];
            let next = (0..columns).map(|at| {
                let step = difference(pair[1][at].0, pair[0][at].0);
                last[at] + dot(step, step).sqrt()
            });
            lengths.push(next.collect());
        }
        let total = lengths[lengths.len() - 1].clone();
        let mut last = None;
        for (row, lengths) in rows.iter().zip(&lengths) {
            let start = self.surface.vertices.len() as u32;
            for (column, (position, normal)) in row.iter().enumerate() {
                let along = super::ratio(lengths[column], total[column], 0.) * FROND_LENGTH;
                let across = column as f32 / (columns - 1) as f32;
                self.surface.vertices.push(SurfaceVertex {
                    position: *position,
                    corner: [0.; 2],
                    normal: *normal,
                    uv: inside(place, [across, along]),
                    color: [1.; 3],
                });
            }
            let row = start..self.surface.vertices.len() as u32;
            if let Some(last) = last.replace(row.clone()) {
                self.join(last, row);
            }
        }
    }

    fn leaf(&mut self, leaf: &PlantLeaf, foliage: &Foliage, recipe: &Recipe) -> Result<(), Error> {
        let kind = &recipe.leaves[leaf.kind];
        let place = recipe.atlas.leaves.get(leaf.kind);
        let mut place = *place.ok_or(Error::Reference("SPT leaf texture"))?;
        if leaf.mirrored {
            let [right_top, left_top, left_bottom, right_bottom] = place;
            place = [left_top, right_top, right_bottom, left_bottom];
        }
        let size = [0, 1].map(|side| kind.size[side] * recipe.size[0] * METRES_PER_FOOT);
        let start = self.surface.vertices.len() as u32;
        let vertex = |position, corner, normal, uv| SurfaceVertex {
            position,
            corner,
            normal,
            uv,
            color: leaf.color,
        };
        if let Some(mesh) = kind.mesh {
            let mesh = &recipe.leaf_meshes[mesh];
            spend(&mut self.budget, mesh.vertices.len() + mesh.indices.len())?;
            let turned = |[x, y, z]: Vector| {
                let [side, height, direction] = leaf.axes;
                add(add(add([0.; 3], side, -x), height, y), direction, z)
            };
            let longer = size[0].max(size[1]);
            let corners = mesh.vertices.iter().map(|corner| {
                vertex(
                    add(leaf.position, turned(corner.position), longer),
                    [0.; 2],
                    normalized(turned(corner.normal)),
                    inside(&place, corner.uv),
                )
            });
            self.surface.vertices.extend(corners);
            let indices = mesh.indices.iter().map(|index| start + index);
            self.surface.indices.extend(indices);
            return Ok(());
        }
        spend(&mut self.budget, 4)?;
        let [width, height] = size.map(|side| side * foliage.scale);
        let (x, y) = (origin(kind, leaf.mirrored), kind.origin[1]);
        let (right, left) = ((1. - x) * width, -x * width);
        let (top, bottom) = ((1. - y) * height, -y * height);
        let corners = [[right, top], [left, top], [left, bottom], [right, bottom]];
        let normals = card_normals(leaf, recipe.leaf_rule.bend);
        for ((corner, normal), uv) in corners.into_iter().zip(normals).zip(place) {
            let corner = vertex(leaf.position, corner, normal, uv);
            self.surface.vertices.push(corner);
        }
        let square = [0, 1, 2, 0, 2, 3].map(|index| start + index);
        self.surface.indices.extend(square);
        Ok(())
    }
}

/// Corners of a branch ring. The first one is repeated for the end of the texture.
fn section(ring: &Ring) -> impl Iterator<Item = SurfaceVertex> + '_ {
    let sides = ring.surface.len();
    (0..=sides).map(move |side| {
        let share = side as f32 / sides as f32;
        let (sin, cos) = (share * std::f32::consts::TAU).sin_cos();
        let normal = add([0.; 3], ring.axes[1], cos);
        SurfaceVertex {
            position: ring.surface[side % sides],
            corner: [0.; 2],
            normal: add(normal, ring.axes[2], sin),
            uv: [ring.bark[0] + ring.bark_width * share, ring.bark[1]],
            color: [1.; 3],
        }
    })
}

/// Place inside a rectangle, counted from its left and bottom edge.
fn inside(place: &Rectangle, [across, up]: [f32; 2]) -> [f32; 2] {
    let [[right, top], _, [left, bottom], _] = *place;
    [left + (right - left) * across, bottom + (top - bottom) * up]
}

/// Horizontal origin of a card.
fn origin(kind: &Leaf, mirrored: bool) -> f32 {
    if mirrored {
        1. - kind.origin[0]
    } else {
        kind.origin[0]
    }
}

/// Light directions at the right-top, left-top, left-bottom and right-bottom
/// corner of a card. They spread to the sides, up and down, so that a flat card
/// looks like a round tuft.
fn card_normals(leaf: &PlantLeaf, bend: Option<f32>) -> [Vector; 4] {
    let [side, _, direction] = leaf.axes;
    let Some(bend) = bend else {
        return [direction; 4];
    };
    let (sin, cos) = bend.to_radians().sin_cos();
    [(-sin, 1.), (sin, 1.), (sin, -1.), (-sin, -1.)].map(|(aside, up)| {
        let turned = add(direction.map(|part| part * cos), side, aside);
        normalized(add(turned, difference([0., up, 0.], turned), bend / 100.))
    })
}

/// Shape of the fronds, ready for many of them.
enum CrossSection {
    Blades(u32),
    Profile {
        height: Sampled,
        points: u32,
        /// The original takes these numbers from a generator that all plants share.
        /// Here the seed of the plant decides.
        random: Box<Random>,
    },
}

impl CrossSection {
    fn new(recipe: &Recipe) -> Self {
        match &recipe.frond_shape {
            FrondShape::Blades(count) => Self::Blades(*count),
            FrondShape::Profile { height, points } => Self::Profile {
                height: Sampled::new(height),
                points: *points,
                random: Box::new(Random::new(recipe.seed)),
            },
        }
    }

    /// Points and normals across the shoot, from the left to the right edge.
    fn line(&mut self, ribbon: &Ribbon) -> Vec<[[f32; 2]; 2]> {
        let Self::Profile {
            height,
            points,
            random,
        } = self
        else {
            return Vec::new();
        };
        let half = ribbon.half_width;
        let last = points.saturating_sub(1).max(1);
        let middle = height.varied(0., random) * half;
        let mut line: Vec<_> = (0..=last)
            .map(|at| {
                let share = 1. - at as f32 / last as f32;
                [-half * share, height.varied(share, random) * half - middle]
            })
            .collect();
        let mirrored = line.iter().rev().skip(1).map(|[across, up]| [-across, *up]);
        line.extend(mirrored.collect::<Vec<_>>());
        let slope = |from: [f32; 2], to: [f32; 2]| (to[1] - from[1]).atan2(to[0] - from[0]);
        (0..line.len())
            .map(|at| {
                let before = at
                    .checked_sub(1)
                    .map(|before| slope(line[before], line[at]));
                let after = line.get(at + 1).map(|after| slope(line[at], *after));
                let angle = match (before, after) {
                    // The fold in the middle always looks straight up.
                    _ if at == last as usize => 0.,
                    (Some(before), Some(after)) => (before + after) / 2.,
                    (one, other) => one.or(other).unwrap_or_default(),
                };
                [line[at], [-angle.sin(), angle.cos()]]
            })
            .collect()
    }
}

/// The two axes across a shoot, turned around it.
fn turned_axes(ring: &Ring, angle: f32) -> [Vector; 2] {
    let (sin, cos) = angle.to_radians().sin_cos();
    let [_, side, up] = ring.axes;
    let mix = |a: f32, b: f32| add(add([0.; 3], side, a), up, b);
    [mix(cos, sin), mix(-sin, cos)]
}

/// Left and right edge of a flat blade. Its light comes along the shoot, so
/// neither side of the blade is darker.
fn blade_rows(rings: &[Ring], turn: f32, half: f32) -> Vec<Vec<(Vector, Vector)>> {
    // The last section has the direction of the one before it.
    let last = rings.len().saturating_sub(2);
    let across = |at: usize| turned_axes(&rings[at.min(last)], turn)[0];
    (0..rings.len())
        .map(|at| {
            let across = middle(across(at.saturating_sub(1)), across(at));
            let center = rings[at].center;
            let normal = normalized(difference(rings[at.max(1)].center, rings[0].center));
            vec![
                (add(center, across, -half), normal),
                (add(center, across, half), normal),
            ]
        })
        .collect()
}

fn profile_rows(rings: &[Ring], turn: f32, line: &[[[f32; 2]; 2]]) -> Vec<Vec<(Vector, Vector)>> {
    (0..rings.len())
        .map(|at| {
            let before = turned_axes(&rings[at.saturating_sub(1)], turn);
            let here = turned_axes(&rings[at], turn);
            let [side, up] = [0, 1].map(|axis| middle(before[axis], here[axis]));
            let place = |from, [across, height]: [f32; 2]| add(add(from, side, across), up, height);
            line.iter()
                .map(|[point, normal]| {
                    (
                        place(rings[at].center, *point),
                        normalized(place([0.; 3], *normal)),
                    )
                })
                .collect()
        })
        .collect()
}

fn middle(a: Vector, b: Vector) -> Vector {
    std::array::from_fn(|axis| (a[axis] + b[axis]) / 2.)
}
