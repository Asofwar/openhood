//! Leaves of the plant builder.

use super::{
    add, ancestor, dot, model_axes, product, rough_distance, spend, to_model, turn, Frame, Grower,
    Random, Section, Start, Vector, NO_DIRECTION, RING_WORK,
};
use crate::{
    rcol::Error,
    speedtree::recipe::{Crowding, Leaf, LeafRule, Recipe},
};

/// Checks against other leaves that take as long as one point of a surface.
const CHECKS_PER_WORK: usize = 8;

/// One leaf, in metres with Y up.
#[derive(Debug, Clone, PartialEq)]
pub struct PlantLeaf {
    /// Leaf kind in the recipe.
    pub kind: usize,
    /// Whether the card is mirrored from left to right.
    pub mirrored: bool,
    /// Point where the leaf hangs.
    pub position: Vector,
    /// Side, height and direction of the leaf.
    pub axes: Frame,
    /// Color multiplier.
    pub color: [f32; 3],
}

/// Leaves of one level of detail.
#[derive(Debug, Clone, PartialEq)]
pub struct Foliage {
    /// Size of the cards compared with the nearest level.
    pub scale: f32,
    /// All leaves of the level.
    pub leaves: Vec<PlantLeaf>,
}

/// Leaves grown so far, in plant space.
pub(super) struct Crown {
    /// Indices of the kinds that grow anywhere and of the flowers.
    ordinary: Vec<usize>,
    flowers: Vec<usize>,
    leaves: Vec<PlantLeaf>,
    /// First leaf of the current branch.
    branch: usize,
}

impl Crown {
    pub(super) fn new(recipe: &Recipe) -> Self {
        let (flowers, ordinary) =
            (0..recipe.leaves.len()).partition(|&at| recipe.leaves[at].flower);
        Self {
            ordinary,
            flowers,
            leaves: Vec::new(),
            branch: 0,
        }
    }

    /// Starts the leaves of another branch.
    pub(super) fn start_branch(&mut self) {
        self.branch = self.leaves.len();
    }

    /// Leaves that a new one must not touch.
    fn neighbors(&self, rule: &LeafRule) -> &[PlantLeaf] {
        match rule.crowding {
            Crowding::Free => &[],
            Crowding::Branch => &self.leaves[self.branch..],
            Crowding::Plant => &self.leaves,
        }
    }

    /// Builds the farther levels and moves all leaves into model space. The
    /// original takes the random numbers of the levels from a generator that all
    /// plants share, so its choice depends on the plants loaded before. Here the
    /// seed of the plant decides.
    pub(super) fn finish(self, recipe: &Recipe, budget: &mut usize) -> Result<Vec<Foliage>, Error> {
        let details = &recipe.leaf_details;
        let mut random = Random::new(recipe.seed);
        let mut levels = vec![Foliage {
            scale: 1.,
            leaves: self.leaves,
        }];
        for level in 1..details.count {
            let from = &levels[levels.len() - 1].leaves;
            if from.is_empty() {
                break;
            }
            let scale = 1. + level as f32 * details.growth;
            let leaves = merged(recipe, from, scale, &mut random, budget)?;
            levels.push(Foliage { scale, leaves });
        }
        for leaf in levels.iter_mut().flat_map(|level| &mut level.leaves) {
            leaf.position = to_model(leaf.position);
            leaf.axes = leaf.axes.map(model_axes);
        }
        Ok(levels)
    }
}

/// Replaces neighbors by one leaf between them. A leaf without a free neighbor
/// after it disappears. A leaf that is part of a pair can still look for a
/// neighbor of its own.
fn merged(
    recipe: &Recipe,
    leaves: &[PlantLeaf],
    scale: f32,
    random: &mut Random,
    budget: &mut usize,
) -> Result<Vec<PlantLeaf>, Error> {
    let sides = recipe.leaves.iter().map(|kind| longer_side(recipe, kind));
    let reach = 10. * recipe.leaf_rule.spacing * sides.fold(0., f32::max);
    let mut taken = vec![false; leaves.len()];
    let mut pairs = Vec::new();
    for (index, leaf) in leaves.iter().enumerate() {
        spend(budget, (leaves.len() - index) / CHECKS_PER_WORK + RING_WORK)?;
        let mut nearest = (reach, None);
        for (other, neighbor) in leaves.iter().enumerate().skip(index + 1) {
            let distance = rough_distance(leaf.position, neighbor.position);
            if !taken[other] && distance < nearest.0 {
                nearest = (distance, Some(other));
            }
        }
        if let Some(other) = nearest.1 {
            taken[other] = true;
            pairs.push((leaf, &leaves[other]));
        }
    }
    pairs.retain(|_| random.between(0., 1.) > recipe.leaf_details.dropped);
    let middle = |a: Vector, b: Vector| std::array::from_fn(|side| (a[side] + b[side]) / 2.);
    let join = |(leaf, neighbor): (&PlantLeaf, &PlantLeaf)| {
        let kind = &recipe.leaves[leaf.kind];
        let mut position: Vector = middle(leaf.position, neighbor.position);
        // The card hangs at its origin, so its middle has to stay in place.
        position[2] += kind.size[1] * recipe.size[0] * scale / 2. * (kind.origin[1] - 0.5);
        PlantLeaf {
            position,
            color: middle(leaf.color, neighbor.color),
            ..leaf.clone()
        }
    };
    let leaves: Vec<_> = pairs.into_iter().map(join).collect();
    if leaves.iter().all(PlantLeaf::is_finite) {
        Ok(leaves)
    } else {
        Err(Error::Invalid("SPT leaf dimensions"))
    }
}

/// Longer side of a leaf in feet. Its size is a share of the mean plant size.
fn longer_side(recipe: &Recipe, leaf: &Leaf) -> f32 {
    leaf.size[0].max(leaf.size[1]) * recipe.size[0]
}

impl Grower<'_> {
    /// Grows one leaf on a branch. `place` is its place in the range of leaves
    /// and `start` a shoot at the same place.
    pub(super) fn leaf(
        &mut self,
        parent: &Start,
        trail: &[Section],
        start: &Start,
        place: f32,
    ) -> Result<(), Error> {
        let (recipe, rule) = (self.recipe, &self.recipe.leaf_rule);
        let length = self.levels[start.level]
            .length
            .varied(place, &mut self.random)
            * self.size
            / recipe.levels[start.level].segments as f32;
        let azimuth = self.random.between(-180., 180.);
        let direction = start.turned(azimuth, 60., 0.)[0];
        let position = add(start.position, direction, length);
        let light = if rule.light_ancestor == 0 {
            trail[((trail.len() - 1) as f32 * place) as usize].frame[0]
        } else {
            let steps = rule.light_ancestor as usize - 1;
            let origin = parent.origins.iter().rev().nth(steps);
            difference(position, *origin.unwrap_or(&parent.position))
        };

        let Some(choice) = self.leaf_kind(parent, place) else {
            return Ok(());
        };
        let (index, mirrored) = (choice / 2, choice % 2 == 1);
        let kind = &recipe.leaves[index];
        let room = longer_side(recipe, kind) * rule.spacing;
        let neighbors = self.crown.neighbors(rule);
        let work = neighbors.len() / CHECKS_PER_WORK + RING_WORK;
        let crowded = neighbors.iter().any(|other| {
            let mut sides = position.iter().zip(&other.position);
            sides.all(|(a, b)| b + room > *a && *a > b - room)
        });
        self.reserve(work)?;
        if crowded {
            return Ok(());
        }

        let dimming = rule.dimming.map_or(1., |dimming| {
            let steps = parent.path.iter().rev().take(rule.light_ancestor as usize);
            let share: f32 = steps.product::<f32>() * place;
            (1. - dimming) * (1. - share) + share
        });
        // Group of leaves that the wind moves together.
        self.random.between(0., 10_000.);
        let light = normalized(light);
        let mixed = add(
            light,
            difference(normalized(direction), light),
            kind.variance,
        );
        let mut axes = leaf_axes(normalized(mixed), kind);
        if kind.mesh.is_some() && kind.twist != 0. {
            axes = product(&turn((self.noise.next() * 2. - 1.) * kind.twist), &axes);
        }
        let shade = self.random.between(-kind.variance, kind.variance);
        let leaf = PlantLeaf {
            kind: index,
            mirrored,
            position,
            axes,
            color: kind
                .color
                .map(|part| (part + shade).clamp(0., 1.) * dimming),
        };
        if !leaf.is_finite() {
            return Err(Error::Invalid("SPT leaf dimensions"));
        }
        self.crown.leaves.push(leaf);
        Ok(())
    }

    /// Draws a leaf kind and its mirroring: twice the index and 1 for a mirrored
    /// leaf.
    fn leaf_kind(&mut self, parent: &Start, place: f32) -> Option<usize> {
        let (kinds, numbers) = if self.flowers_here(parent, place) {
            (&self.crown.flowers, 100_000.)
        } else if self.crown.ordinary.is_empty() {
            return None;
        } else {
            (&self.crown.ordinary, 1_000_000.)
        };
        // Every kind is listed twice, so there is always a choice.
        let number = self.random.choice(numbers, 2 * kinds.len());
        Some(2 * kinds[number / 2] + number % 2)
    }

    fn flowers_here(&mut self, parent: &Start, place: f32) -> bool {
        let rule = &self.recipe.leaf_rule;
        if self.crown.flowers.is_empty() {
            return false;
        }
        let place = match rule.flower_ancestor {
            0 => place,
            steps => ancestor(&parent.path, steps - 1),
        };
        let (limit, chance) = rule.flowers;
        let inside = if limit < 0. {
            place < -limit
        } else {
            place > limit
        };
        inside && chance >= self.random.between(0., 1.)
    }
}

/// Side, height and direction of a leaf that looks along `direction`.
fn leaf_axes(direction: Vector, kind: &Leaf) -> Frame {
    let direction = if kind.mesh.is_some() {
        normalized(add(
            direction,
            difference([0., 0., 1.], direction),
            kind.upright,
        ))
    } else {
        direction
    };
    let side = normalized([direction[1], -direction[0], 0.]);
    let height = normalized(cross(side, direction));
    if dot(side, side) >= 0.25 {
        return [side, height, direction];
    }
    let height = normalized([-direction[0], -direction[1], 0.]);
    [normalized(cross(direction, height)), height, direction]
}

pub(super) fn difference(a: Vector, b: Vector) -> Vector {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(super) fn normalized(vector: Vector) -> Vector {
    let squared = dot(vector, vector);
    let length = if squared > NO_DIRECTION {
        squared.sqrt()
    } else {
        0.01
    };
    vector.map(|side| side / length)
}

impl PlantLeaf {
    fn is_finite(&self) -> bool {
        let numbers = self.axes.iter().chain([&self.position, &self.color]);
        numbers.flatten().all(|number| number.is_finite())
    }
}
