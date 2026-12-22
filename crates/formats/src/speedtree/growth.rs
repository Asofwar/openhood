//! Builds the branches of a plant from its recipe.
//!
//! The shape depends on the order in which random numbers are drawn. A change
//! of that order gives another plant, even with the same recipe.

mod curve;
mod leaves;
mod random;
mod surface;

use std::f32::consts::{PI, TAU};

use self::{
    curve::Curves,
    leaves::Crown,
    random::{FlareRandom, Random, Table},
};
pub use self::{
    leaves::{Foliage, PlantLeaf},
    surface::{PlantSurface, SurfaceVertex},
};
use super::recipe::{Bark, Details, Floor, Growth, Level, Recipe, Snap};
use crate::rcol::Error;

const METRES_PER_FOOT: f32 = 0.3048;
/// Squared lengths up to this value count as no direction.
const NO_DIRECTION: f32 = 1.192_09e-5;
/// Limits against damaged files. The installed plants stay far below.
const MAX_LEVELS: usize = 32;
/// Points of a surface, each counted once more for every flare, and rings that
/// children look at.
const MAX_WORK: usize = 1 << 20;
/// A ring takes as much memory as this many points.
const RING_WORK: usize = 8;

type Vector = [f32; 3];
/// The rows are axes. The first one points along the shoot.
type Frame = [Vector; 3];

/// Branches and fronds of one plant, in metres with Y up, like the bounds of
/// the TREE chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct Plant {
    /// Size that was drawn for this plant.
    pub size: f32,
    /// Round shoots.
    pub branches: Shoots,
    /// Shoots that carry a ribbon. Their rings have no surface.
    pub fronds: Shoots,
    /// Leaves of every level of detail, the nearest first. They also grow on
    /// branches that no level keeps.
    pub leaves: Vec<Foliage>,
}

/// Shoots in the order in which the levels of detail take them.
#[derive(Debug, Clone, PartialEq)]
pub struct Shoots {
    /// All shoots of this kind.
    pub all: Vec<Shoot>,
    /// Number of shoots at each level of detail, nearest first.
    counts: Vec<usize>,
}

impl Shoots {
    /// Shoots that a level of detail draws. 0 is the nearest level.
    #[must_use]
    pub fn at_detail(&self, detail: usize) -> &[Shoot] {
        let count = self.counts.get(detail).copied().unwrap_or_default();
        &self.all[..count]
    }
}

/// One branch or frond.
#[derive(Debug, Clone, PartialEq)]
pub struct Shoot {
    /// Level in the recipe.
    pub level: usize,
    /// Whether it uses the description of the roots instead.
    pub root: bool,
    /// Ribbon of a frond.
    pub ribbon: Option<Ribbon>,
    /// Cross sections from the base to the tip.
    pub rings: Vec<Ring>,
    weight: f32,
}

/// Leaf texture along a shoot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ribbon {
    /// Frond kind. `None` when the recipe has none.
    pub kind: Option<usize>,
    /// Turn around the shoot, in degrees.
    pub roll: f32,
    /// Distance of the edges from the shoot.
    pub half_width: f32,
}

/// Cross section of a shoot.
#[derive(Debug, Clone, PartialEq)]
pub struct Ring {
    /// Middle of the section.
    pub center: Vector,
    /// Direction of the shoot and the two axes of the section.
    pub axes: Frame,
    /// Radius without flares and bumps.
    pub radius: f32,
    /// Distance from the base along the shoot.
    pub distance: f32,
    /// Surface around the section. The first point is not repeated at the end.
    pub surface: Vec<Vector>,
    /// Bark at the first point: place around and along the texture. Fronds keep 0.
    pub bark: [f32; 2],
    /// Width of the bark around the whole section.
    pub bark_width: f32,
}

impl Ring {
    fn is_finite(&self) -> bool {
        let points = self.surface.iter().chain(&self.axes).chain([&self.center]);
        let sizes = [&self.radius, &self.distance, &self.bark_width];
        let mut numbers = points.flatten().chain(sizes).chain(&self.bark);
        numbers.all(|number| number.is_finite())
    }
}

/// Builds the branches and the axes of the fronds of a plant.
///
/// # Errors
///
/// Returns an error for a recipe that asks for far more geometry than any plant
/// of the game has or for dimensions that are not finite.
pub fn grow(recipe: &Recipe) -> Result<Plant, Error> {
    grow_within(recipe, MAX_WORK)
}

/// Builds a plant with a limited amount of work.
fn grow_within(recipe: &Recipe, budget: usize) -> Result<Plant, Error> {
    if recipe.levels.is_empty() || recipe.levels.len() > MAX_LEVELS {
        return Err(Error::Invalid("SPT branch level count"));
    }
    let levels: Vec<_> = recipe.levels.iter().map(Curves::new).collect();
    let root = Curves::new(&recipe.roots.level);
    let mut random = Random::new(recipe.seed);
    let table = std::array::from_fn(|_| random.between(0., 1.));
    random.restart(recipe.seed);
    let [size, deviation] = recipe.size;
    let size = random.between(size - deviation, size + deviation);
    if !size.is_finite() {
        return Err(Error::Invalid("SPT plant dimensions"));
    }
    random.restart(recipe.seed);
    let mut grower = Grower {
        recipe,
        levels: &levels,
        root: &root,
        size,
        random,
        flares: FlareRandom::new(recipe.flare_seed),
        noise: Table::new(table),
        chances: Table::new(table),
        budget,
        branches: Vec::new(),
        fronds: Vec::new(),
        crown: Crown::new(recipe),
    };
    grower.shoot(&Start {
        level: 0,
        root: false,
        seed: recipe.seed,
        position: [0.; 3],
        path: vec![0.],
        origins: vec![[0.; 3]],
        frame: turn(recipe.turn),
        axis: [0., 0., 1.],
        parent_radius: None,
    })?;
    let Grower {
        mut random,
        branches,
        fronds,
        crown,
        mut budget,
        ..
    } = grower;
    Ok(Plant {
        size: size * METRES_PER_FOOT,
        branches: order(
            branches,
            &recipe.branch_details,
            Growth::Branch,
            &mut random,
        ),
        fronds: order(fronds, &recipe.frond_details, Growth::Frond, &mut random),
        leaves: crown.finish(recipe, &mut budget)?,
    })
}

/// Sorts shoots by the order in which the levels of detail take them and counts
/// how many each level keeps.
///
/// `single` is the share of a plant with one level of detail. `power` is the
/// power of the largest weight that scales the random part.
fn order(shoots: Vec<Shoot>, details: &Details, growth: Growth, random: &mut Random) -> Shoots {
    let (single, power) = if growth == Growth::Frond {
        (details.shares[0], 2)
    } else {
        (1., 1)
    };
    // Only branches count a negative weight as none.
    let floor = if growth == Growth::Frond {
        f32::MIN
    } else {
        0.
    };
    let largest = shoots
        .iter()
        .fold(0f32, |most, shoot| most.max(shoot.weight));
    let total: f32 = shoots.iter().map(|shoot| shoot.weight.max(floor)).sum();
    let (mut large, mut rest) = (Vec::new(), Vec::new());
    for shoot in shoots {
        if shoot.weight > (1. - details.large) * largest {
            large.push(shoot);
        } else {
            let part = random.between(0., details.random);
            let key = (1. - part) * shoot.weight + part * largest.powi(power);
            rest.push((key.max(floor), shoot));
        }
    }
    // The large shoots start with the lightest, so the heaviest goes first when
    // the share does not reach all of them. Of equal ones the later comes first.
    large.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    large.reverse();
    rest.sort_by(|(a, _), (b, _)| b.total_cmp(a));
    let all: Vec<_> = large
        .into_iter()
        .chain(rest.into_iter().map(|(_, shoot)| shoot))
        .collect();
    let [nearest, farthest] = details.shares;
    let count = details.count.min(MAX_LEVELS as u32);
    let counts = (0..count)
        .map(|detail| {
            let share = if count == 1 {
                single
            } else {
                nearest + (farthest - nearest) * detail as f32 / (count - 1) as f32
            };
            let wanted = share * total;
            let mut kept = 0.;
            all.iter()
                .take_while(|shoot| {
                    // A level that has its exact share takes one more frond, but
                    // no branch.
                    let more = kept < wanted || (growth == Growth::Frond && kept == wanted);
                    let taken = wanted > 0. && more;
                    kept += shoot.weight;
                    taken
                })
                .count()
        })
        .collect();
    Shoots { all, counts }
}

/// Where and how a shoot starts.
struct Start {
    level: usize,
    root: bool,
    seed: u32,
    position: Vector,
    /// Relative positions on the parents, from the trunk to this shoot.
    path: Vec<f32>,
    /// Where the same shoots start.
    origins: Vec<Vector>,
    frame: Frame,
    /// Axis of the turn around the parent, in `frame`.
    axis: Vector,
    /// Radius of the parent at this place, unless this is the trunk.
    parent_radius: Option<f32>,
}

impl Start {
    /// Axes of a shoot that leaves its parent here, in degrees.
    fn turned(&self, azimuth: f32, up: f32, side: f32) -> Frame {
        let around = transform(self.axis, &self.frame);
        let frame = product(&rotation(azimuth, around), &self.frame);
        product(&bend(up, side), &frame)
    }
}

/// Ring in plant space: feet with Z up.
struct Section {
    frame: Frame,
    position: Vector,
    radius: f32,
    distance: f32,
    children: i32,
}

struct Flare {
    angle: f32,
    width: f32,
    length: f32,
    distance: f32,
}

struct Grower<'a> {
    recipe: &'a Recipe,
    levels: &'a [Curves],
    root: &'a Curves,
    size: f32,
    random: Random,
    flares: FlareRandom,
    noise: Table,
    chances: Table,
    budget: usize,
    branches: Vec<Shoot>,
    fronds: Vec<Shoot>,
    crown: Crown,
}

impl Grower<'_> {
    fn growth(&self, start: &Start) -> Growth {
        let rule = &self.recipe.frond_rule;
        if !rule.enabled || (start.level as i32) < rule.first_level {
            return Growth::Branch;
        }
        let position = ancestor(&start.path, rule.ancestor);
        let beyond = if rule.threshold < 0. {
            position < -rule.threshold
        } else {
            position >= rule.threshold
        };
        match rule.outcomes[usize::from(!beyond)] {
            Growth::Frond if start.root => Growth::Branch,
            growth => growth,
        }
    }

    fn shoot(&mut self, start: &Start) -> Result<(), Error> {
        let growth = self.growth(start);
        if growth == Growth::None {
            return Ok(());
        }
        let (recipe, size) = (self.recipe, self.size);
        let (level, curves) = if start.root {
            (&recipe.roots.level, self.root)
        } else {
            (&recipe.levels[start.level], &self.levels[start.level])
        };
        let flares = if growth == Growth::Branch {
            self.draw_flares(level)?
        } else {
            Vec::new()
        };
        let at = ancestor(&start.path, 0);
        let random = &mut self.random;
        let length = curves.length.varied_part(at, size, random);
        let azimuth = random.between(-180., 180.);
        let start_angle = curves.start_angle.varied(at, random);
        let gravity = curves.gravity.varied(at, random);
        let radius = curves.radius.varied_part(at, size, random).abs();
        curves.flexibility.varied(at, random);
        let radii = curves.radius.range.map(|share| share * size);
        let limit = match start.parent_radius {
            Some(parent) if parent > 0. && start.level as i32 > recipe.first_drawn_level => {
                radii[1].min(0.85 * parent)
            }
            _ => radii[1],
        };
        let radius = radius.min(limit);
        let base_radius = curves.radius_profile.varied(0., random) * radius;

        let mut sections = level.segments.saturating_add(1);
        let mut sides = level.sides & 0xffff;
        match recipe.frond_rule.segments {
            Some(segments) if growth == Growth::Frond => sections = segments.saturating_add(1),
            _ => {
                let [least_segments, least_sides] = level.least_detail;
                let lengths = curves.length.range.map(|share| share * size);
                sections = reduced(sections, least_segments, length, lengths, 2);
                sides = reduced(sides, least_sides, radius, radii, 3) & 0xffff;
            }
        }
        if sections < 2 {
            return Ok(());
        }
        self.reserve((sections as usize).saturating_mul(RING_WORK))?;

        let drawn = growth == Growth::Branch && start.level as i32 >= recipe.first_drawn_level;
        let surface = drawn.then_some(Surface {
            level,
            curves,
            sides,
            limit,
            flares,
            size,
        });
        let twist_back = !level.same_twist && azimuth as i32 % 2 == 0;
        let twist = |along: f32| {
            let angle = curves.twist.at(along) * level.twist.0;
            turn(if twist_back { -angle } else { angle })
        };
        let random = &mut self.random;
        let side = curves.disturbance.disturbed(0., random);
        let up = curves.disturbance.disturbed(0., random);
        let mut frame = start.turned(azimuth, up + start_angle, side);
        let mut width = curves.radius_profile.scaled(0., random) * radius;
        curves.flexibility_profile.varied(0., random);
        frame = pulled(&frame, curves, 0., gravity, random);
        frame = product(&frame, &twist(0.));

        let mut position = start.position;
        let mut distance = 0.;
        let mut above_floor = recipe
            .floor
            .is_some_and(|floor| position[2] >= floor.height);
        let mut trail = Vec::new();
        let mut rings = Vec::new();
        for index in 0..sections {
            // A child that snaps to a ring stands exactly between two segments,
            // and the last bit of these distances chooses the one it follows.
            let share = f64::from(index) / f64::from(sections - 1);
            let place = share.powf(level.flares.segment_exponent.into());
            let (share, along) = (share as f32, place as f32);
            if index > 0 {
                let random = &mut self.random;
                let step = (place * f64::from(length) - f64::from(distance)) as f32;
                width = curves.radius_profile.scaled(along, random) * radius;
                curves.flexibility_profile.varied(along, random);
                let direction = frame[0];
                frame = pulled(&frame, curves, along, gravity, random);
                let side = curves.disturbance.disturbed(along, random);
                let up = curves.disturbance.disturbed(along, random);
                frame = product(&bend(up, side), &frame);
                frame = product(&frame, &twist(along));
                let previous = position[2];
                position = add(position, direction, step);
                distance += step;
                if let Some(floor) = &recipe.floor {
                    if above_floor && start.level as i32 >= floor.first_level {
                        position[2] = held(floor, previous, position[2], share);
                    }
                    above_floor |= position[2] >= floor.height;
                }
            }
            let surface = match &surface {
                Some(surface) => {
                    let sides = surface.sides_at(along);
                    self.reserve((sides as usize).saturating_mul(1 + surface.flares.len()))?;
                    surface.ring(sides, &frame, position, width, along, &mut self.noise)
                }
                None => Vec::new(),
            };
            let (bark, bark_width) = if drawn {
                let shift = (azimuth + 180.) / 360. + at;
                level
                    .bark
                    .place(along, width, length / size, shift, twist_back)
            } else {
                ([0.; 2], 0.)
            };
            let ring = Ring {
                bark,
                bark_width,
                center: to_model(position),
                axes: frame.map(model_axes),
                radius: width * METRES_PER_FOOT,
                distance: distance * METRES_PER_FOOT,
                surface,
            };
            if !ring.is_finite() {
                return Err(Error::Invalid("SPT plant dimensions"));
            }
            rings.push(ring);
            trail.push(Section {
                frame,
                position,
                radius: width,
                distance,
                children: 0,
            });
        }
        let parts = trail.windows(2).map(|pair| {
            let radii = pair[0].radius + pair[1].radius;
            (rough_distance(pair[0].position, pair[1].position), radii)
        });
        let (weight, ribbon) = if growth == Growth::Frond {
            let length: f32 = parts.map(|(length, _)| length).sum();
            // The texture and the roll use up numbers before the children.
            let ribbon = if recipe.fronds.is_empty() {
                Ribbon {
                    kind: None,
                    roll: 0.,
                    half_width: length * 0.5 * METRES_PER_FOOT,
                }
            } else {
                let kind = self.random.choice(100_000., recipe.fronds.len());
                let frond = &recipe.fronds[kind];
                let roll = self.random.between(frond.roll[0], frond.roll[1]);
                let [width, scale] = frond.width;
                Ribbon {
                    kind: Some(kind),
                    // Every other frond rolls the other way, the first one too.
                    roll: if self.fronds.len() % 2 == 0 {
                        -roll
                    } else {
                        roll
                    },
                    half_width: width * length * 0.5 * scale * METRES_PER_FOOT,
                }
            };
            (length * base_radius, Some(ribbon))
        } else {
            (parts.map(|(length, radii)| length * radii).sum(), None)
        };
        let shoots = if ribbon.is_some() {
            &mut self.fronds
        } else {
            &mut self.branches
        };
        shoots.push(Shoot {
            ribbon,
            level: start.level,
            root: start.root,
            rings,
            weight,
        });
        if start.root {
            return Ok(());
        }
        self.children(start, level, &mut trail, length)
    }

    fn children(
        &mut self,
        parent: &Start,
        level: &Level,
        trail: &mut [Section],
        length: f32,
    ) -> Result<(), Error> {
        let recipe = self.recipe;
        let roots = &recipe.roots;
        let child_level = parent.level + 1;
        // The rounding matters: many counts are whole numbers before it.
        let per_foot = 1. / self.size;
        let regular = (level.frequency * per_foot * length) as i32;
        let mut total = regular;
        if child_level as u32 == roots.parent_level {
            total = total.saturating_add((roots.frequency * per_foot * length) as i32);
        }
        // Every child looks for its place among the rings.
        self.reserve((total.max(0) as usize).saturating_mul(trail.len()))?;
        // The last level describes how leaves are placed.
        let leaves = child_level + 1 >= recipe.levels.len();
        let upright = child_level as i32 == recipe.first_drawn_level;
        let continued = child_level as i32 > recipe.first_drawn_level;
        let density = &self.levels[parent.level].density;
        let mut seed = parent.seed;
        self.crown.start_branch();
        for index in 0..total {
            let root = index >= regular;
            if index == regular {
                self.random.restart(parent.seed);
            } else if !leaves && !root {
                seed = seed.wrapping_add(3);
                self.random.restart(seed);
            }
            let [low, high] = if root { roots.range } else { level.children };
            let mut place = if index == 0 && !root && !leaves && continued {
                // The first child continues its parent.
                let width = high - low;
                self.random.between(low + width * 0.85, low + width * 0.95)
            } else {
                self.random.between(low, high)
            };
            if !root {
                let chance = density.at(share(place, low, high));
                if chance != 1. && self.chances.next() > chance {
                    continue;
                }
                if let Some(snap) = level.snap.filter(|_| !leaves) {
                    if self.random.between(0., 1.) <= snap.chance {
                        let Some(distance) = snapped(trail, place * length, &snap) else {
                            continue;
                        };
                        place = distance / length;
                        if !(low..=high).contains(&place) {
                            continue;
                        }
                    }
                }
            }
            let position = match level.prune_ancestor {
                0 => place,
                steps => ancestor(&parent.path, steps - 1),
            };
            let pruned = if level.prune < 0. {
                position > -level.prune
            } else {
                position < level.prune
            };
            if pruned || child_level >= recipe.levels.len() {
                continue;
            }
            if !root && !leaves {
                self.random.restart(seed);
                self.random.between(0., 100.);
            }
            let distance = place * length;
            let lower = section(trail, distance);
            let (from, to) = (&trail[lower], &trail[lower + 1]);
            let between = ratio(distance - from.distance, to.distance - from.distance, 0.);
            let mut path = parent.path.clone();
            let share = ratio(place - low, high - low, 1.);
            path.push(share);
            let position = std::array::from_fn(|axis| {
                from.position[axis] + (to.position[axis] - from.position[axis]) * between
            });
            let mut origins = parent.origins.clone();
            origins.push(position);
            let (frame, axis) = if upright {
                (turn(0.), [0., 0., 1.])
            } else {
                (from.frame, from.frame[0])
            };
            let start = Start {
                level: child_level,
                root: root && !upright,
                seed,
                position,
                path,
                origins,
                frame,
                axis,
                parent_radius: Some(from.radius + (to.radius - from.radius) * between),
            };
            if leaves {
                self.leaf(parent, trail, &start, share)?;
            } else {
                self.shoot(&start)?;
            }
        }
        Ok(())
    }

    fn draw_flares(&mut self, level: &Level) -> Result<Vec<Flare>, Error> {
        let flares = &level.flares;
        if flares.count == 0 {
            return Ok(Vec::new());
        }
        self.reserve(flares.count as usize)?;
        let random = &mut self.flares;
        let turn = random.next() * TAU;
        let spacing = TAU / flares.count as f32;
        let even = spacing * flares.balance;
        Ok((0..flares.count)
            .map(|index| {
                let mut angle = (even + random.next() * (spacing - even)) * index as f32 + turn;
                if angle > TAU {
                    angle -= TAU;
                }
                Flare {
                    angle,
                    width: random.around(flares.angle).to_radians(),
                    length: random.around(flares.length),
                    distance: random.around(flares.distance),
                }
            })
            .collect())
    }

    fn reserve(&mut self, work: usize) -> Result<(), Error> {
        spend(&mut self.budget, work)
    }
}

/// Counts the work, so a damaged file cannot use up time and memory.
fn spend(budget: &mut usize, work: usize) -> Result<(), Error> {
    *budget = budget
        .checked_sub(work)
        .ok_or(Error::Invalid("SPT plant size"))?;
    Ok(())
}

/// What all rings of one branch share.
struct Surface<'a> {
    level: &'a Level,
    curves: &'a Curves,
    sides: u32,
    limit: f32,
    flares: Vec<Flare>,
    size: f32,
}

impl Surface<'_> {
    fn sides_at(&self, along: f32) -> u32 {
        let share = self.curves.sides_profile.at(along).clamp(0., 1.);
        ((self.sides as f32 - 3.) * share + 3.) as u32
    }

    fn ring(
        &self,
        sides: u32,
        frame: &Frame,
        center: Vector,
        radius: f32,
        along: f32,
        noise: &mut Table,
    ) -> Vec<Vector> {
        let bumps = &self.level.bumps;
        let strength = if self.limit > 0. {
            radius / self.limit * self.curves.bumps.at(along) * self.size
        } else {
            0.
        };
        let wave = (bumps.around * along).sin() * (bumps.along * along).sin();
        let points = (0..sides)
            .map(|side| {
                let angle = TAU * side as f32 / sides as f32;
                let mut width =
                    radius + wave * (bumps.around * angle).cos() * bumps.height * strength;
                width = width.min(self.limit);
                width += (noise.next() - 0.5) * 2. * bumps.noise * strength;
                let flares = self.flares.iter();
                width *= 1.
                    + flares
                        .map(|flare| flare.at(angle, along, self.level))
                        .sum::<f32>();
                let (sin, cos) = angle.sin_cos();
                let point = add(center, frame[1], cos * width);
                to_model(add(point, frame[2], sin * width))
            })
            .collect();
        // The closing point uses up a number as well.
        noise.next();
        points
    }
}

impl Bark {
    /// Place of the first point of a ring on the texture and the width of the
    /// texture around the ring. `length` is a share of the plant size and `shift`
    /// belongs to the branch.
    fn place(
        &self,
        along: f32,
        radius: f32,
        length: f32,
        shift: f32,
        twist_back: bool,
    ) -> ([f32; 2], f32) {
        let [around, up] = self.repeat;
        let width = around * if self.absolute[0] { 1. } else { TAU * radius };
        let twist = if twist_back { -self.twist } else { self.twist };
        let shift = if self.shifted { shift } else { 0. };
        let height = up * if self.absolute[1] { 1. } else { length };
        let mut v = (shift + along) * height - self.offset[1];
        if let Some([low, high]) = self.limit {
            v = low + (high - low) * v.clamp(0., 1.);
        }
        ([twist * along + self.offset[0], v], width)
    }
}

impl Flare {
    /// Additional share of the radius at one point of the surface.
    fn at(&self, angle: f32, along: f32, level: &Level) -> f32 {
        let mut apart = (angle - self.angle).abs();
        if apart > PI {
            // A flare can lie more than one turn away.
            apart = (TAU - apart).abs();
        }
        if apart >= self.width || along >= self.length {
            return 0.;
        }
        (1. - apart / self.width).powf(level.flares.angle_exponent)
            * (1. - along / self.length).powf(level.flares.length_exponent)
            * self.distance
    }
}

/// Position of a shoot some steps up, at most that of the trunk.
fn ancestor(path: &[f32], steps: u32) -> f32 {
    path[(path.len() - 1).saturating_sub(steps as usize)]
}

/// Number of segments or sides of a shoot. A shoot smaller than the largest one
/// of its level gets fewer.
fn reduced(count: u32, least: f32, size: f32, [low, high]: [f32; 2], minimum: u32) -> u32 {
    if least == 1. || low >= high {
        return count;
    }
    let least = count as f32 * least;
    ((least + (count as f32 - least) * share(size, low, high)) as u32).max(minimum)
}

/// Place of a value in a range, limited to 0 and 1.
fn share(value: f32, low: f32, high: f32) -> f32 {
    ratio(value - low, high - low, 0.).clamp(0., 1.)
}

fn ratio(value: f32, whole: f32, fallback: f32) -> f32 {
    if whole == 0. {
        fallback
    } else {
        value / whole
    }
}

/// Keeps a part of the depth below the floor, more of it towards the tip.
fn held(floor: &Floor, previous: f32, height: f32, share: f32) -> f32 {
    if previous < height || height >= floor.height {
        return height;
    }
    floor.height + (height - floor.height) * share.powf(floor.exponent) * floor.depth
}

/// Index of the ring below a distance along the shoot. A distance beyond the
/// tip counts as the first part.
fn section(trail: &[Section], distance: f32) -> usize {
    trail
        .iter()
        .skip(1)
        .position(|ring| ring.distance > distance)
        .unwrap_or_default()
}

/// Moves a child to the nearest ring if that ring bends enough and has room.
fn snapped(trail: &mut [Section], distance: f32, snap: &Snap) -> Option<f32> {
    let mut index = section(trail, distance);
    if distance - trail[index].distance > trail[index + 1].distance - distance {
        index += 1;
    }
    if index + 1 >= trail.len() || trail[index].children >= snap.limit {
        return None;
    }
    trail[index].children += 1;
    let angle = if index == 0 {
        180.
    } else {
        let turn = dot(trail[index - 1].frame[0], trail[index].frame[0]);
        turn.clamp(-1., 1.).acos().to_degrees()
    };
    (angle >= snap.angle).then_some(trail[index].distance)
}

/// Turns a shoot towards the ground or away from it. The pull is strongest for
/// a level shoot and vanishes for an upright one.
fn pulled(frame: &Frame, curves: &Curves, along: f32, gravity: f32, random: &mut Random) -> Frame {
    let [x, y, z] = frame[0];
    let down = (-z).clamp(-1., 1.).acos().to_degrees();
    let strength = 1. - (90. - down).abs() / 90.;
    let squared = x * x + y * y;
    let length = if squared > NO_DIRECTION {
        squared.sqrt()
    } else {
        0.01
    };
    let course = (curves.gravity_profile.varied(along, random) - 0.5) * 2.;
    let angle = -course * strength * down * gravity;
    product(frame, &rotation(angle, [-y / length, x / length, 0.]))
}

/// Length estimate of the original, which halves the exponent of the square.
/// The order of the shoots and the pairs of leaves depend on it.
fn rough_distance(from: Vector, to: Vector) -> f32 {
    let offset: Vector = std::array::from_fn(|axis| to[axis] - from[axis]);
    f32::from_bits((dot(offset, offset).to_bits() >> 1) + 0x1fc0_0000)
}

fn to_model(point: Vector) -> Vector {
    model_axes(point).map(|coordinate| coordinate * METRES_PER_FOOT)
}

/// Plant space has Z up, model space Y up.
fn model_axes([x, y, z]: Vector) -> Vector {
    [-x, z, y]
}

fn dot(a: Vector, b: Vector) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn add(point: Vector, direction: Vector, distance: f32) -> Vector {
    std::array::from_fn(|axis| point[axis] + direction[axis] * distance)
}

fn transform(vector: Vector, frame: &Frame) -> Vector {
    frame.map(|row| dot(row, vector))
}

fn product(a: &Frame, b: &Frame) -> Frame {
    a.map(|row| {
        std::array::from_fn(|column| {
            row[0] * b[0][column] + row[1] * b[1][column] + row[2] * b[2][column]
        })
    })
}

/// Turn around the vertical, in degrees.
fn turn(angle: f32) -> Frame {
    let (sin, cos) = angle.to_radians().sin_cos();
    [[cos, sin, 0.], [-sin, cos, 0.], [0., 0., 1.]]
}

/// Bend of a shoot up or down and to the side, in its own axes.
fn bend(up: f32, side: f32) -> Frame {
    let (up_sin, up_cos) = up.to_radians().sin_cos();
    let (side_sin, side_cos) = side.to_radians().sin_cos();
    [
        [side_cos * up_cos, side_sin * up_cos, -up_sin],
        [-side_sin, side_cos, 0.],
        [side_cos * up_sin, side_sin * up_sin, up_cos],
    ]
}

/// Turn around an axis of length 1, in degrees.
fn rotation(angle: f32, [x, y, z]: Vector) -> Frame {
    let (sin, cos) = angle.to_radians().sin_cos();
    let rest = 1. - cos;
    let (xy, xz, yz) = (x * y * rest, x * z * rest, y * z * rest);
    [
        [x * x * rest + cos, xy + z * sin, xz - y * sin],
        [xy - z * sin, y * y * rest + cos, yz + x * sin],
        [xz + y * sin, yz - x * sin, z * z * rest + cos],
    ]
}

#[cfg(test)]
mod tests;
