//! Procedural plant definition of the legacy SPT.
//!
//! The resource is a flat stream of `u32` tags. Every tag has one fixed kind of
//! payload, so the whole stream is checked before any value is used.

use std::collections::BTreeMap;

use crate::rcol::{reader::Reader, Error};

/// Curve of a level that lacks one of the later sections: always 1.
const FLAT_CURVE: &str = "BezierSpline 0 1 0 { 2 0 1 1 0 0.1 1 1 1 0 0.1 }";
const HEADER: &[u8] = b"\xe8\x03\x00\x00\x0c\x00\x00\x00__IdvSpt_02_";
/// First section of a newer writer. The original stops reading here.
const NEWER_SECTIONS: u32 = 75_000;
/// Texture layers that the later bark section describes for every level.
const BARK_LAYERS: usize = 7;
const ROOTS: u32 = 40_000;
const ROOTS_END: u32 = 40_001;

/// Values that shape one plant. Lengths are in feet, angles in degrees.
#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    /// Start of the random sequence for everything except flares.
    pub seed: u32,
    /// Start of the separate random sequence for flares.
    pub flare_seed: u32,
    /// Mean size of the plant and the largest deviation from it.
    pub size: [f32; 2],
    /// Bark texture path as written by the authoring tool.
    pub bark: String,
    /// Branch levels from the trunk outwards.
    pub levels: Vec<Level>,
    /// Roots, which use their own level description.
    pub roots: Roots,
    /// Leaf kinds.
    pub leaves: Vec<Leaf>,
    /// Shapes of the kinds that are not flat cards.
    pub leaf_meshes: Vec<LeafMesh>,
    /// How leaves are placed and lit.
    pub leaf_rule: LeafRule,
    /// Levels of detail of the leaves.
    pub leaf_details: LeafDetails,
    /// Half of the [`closeness`](super::closeness) over which one level or the
    /// far picture replaces another.
    pub fade_radius: f32,
    /// Power of the fade.
    pub fade_power: f32,
    /// Frond kinds.
    pub fronds: Vec<Frond>,
    /// Which shoots become fronds.
    pub frond_rule: FrondRule,
    /// First level that gets a surface. Lower ones only carry their children.
    pub first_drawn_level: i32,
    /// Turn of the whole plant around the vertical.
    pub turn: f32,
    /// Keeps shoots above the ground, if the plant asks for it.
    pub floor: Option<Floor>,
    /// How many branches each level of detail draws.
    pub branch_details: Details,
    /// How many fronds each level of detail draws.
    pub frond_details: Details,
    /// Shape of the fronds across their shoot.
    pub frond_shape: FrondShape,
    /// Common texture of leaves and fronds.
    pub atlas: Atlas,
}

/// Texture that holds all leaf and frond kinds of a plant.
#[derive(Debug, Clone, PartialEq)]
pub struct Atlas {
    /// Path as written by the authoring tool. Empty when there is no such texture.
    pub texture: String,
    /// Place of every leaf kind.
    pub leaves: Vec<Rectangle>,
    /// Place of every frond kind.
    pub fronds: Vec<Rectangle>,
}

/// Right-top, left-top, left-bottom and right-bottom in DDS coordinates.
pub type Rectangle = [[f32; 2]; 4];

/// Cross section of all fronds of a plant.
#[derive(Debug, Clone, PartialEq)]
pub enum FrondShape {
    /// This many flat ribbons, turned evenly around the shoot.
    Blades(u32),
    /// One ribbon with a profile.
    Profile {
        /// Height over the middle, from the middle to the edge. 1 is half the width.
        height: Curve,
        /// Points from the middle to the edge, both included.
        points: u32,
    },
}

/// Decides for a new shoot whether it is a branch, a frond or nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrondRule {
    /// Whether the plant has fronds at all.
    pub enabled: bool,
    /// First level that the rule applies to.
    pub first_level: i32,
    /// Position on the parent that separates the two outcomes. A negative value
    /// exchanges them.
    pub threshold: f32,
    /// How many shoots up the position is taken from: 0 is the shoot itself.
    pub ancestor: u32,
    /// Outcomes beyond and before the threshold.
    pub outcomes: [Growth; 2],
    /// Segments of every frond, if it does not follow its level.
    pub segments: Option<u32>,
}

/// What grows at one place of a parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Growth {
    /// A ribbon with a leaf texture.
    Frond,
    /// A round branch.
    Branch,
    /// Nothing.
    None,
}

/// Bends shoots that come back down to the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Floor {
    /// Height of the floor.
    pub height: f32,
    /// First level that the floor stops.
    pub first_level: i32,
    /// Growth of the remaining depth along the shoot.
    pub exponent: f32,
    /// Share of the depth that remains at the tip.
    pub depth: f32,
}

/// Selection of shoots for the levels of detail.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Details {
    /// Number of levels of detail.
    pub count: u32,
    /// Share of the total weight that the nearest and the farthest level keep.
    pub shares: [f32; 2],
    /// Largest random part in the order of the shoots.
    pub random: f32,
    /// How far below the heaviest shoot a shoot still counts as large.
    pub large: f32,
}

/// One branch level.
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    /// Random bend along the branch.
    pub disturbance: Curve,
    /// Pull towards or away from the ground.
    pub gravity: Curve,
    /// Bend in the wind over the parent position.
    pub flexibility: Curve,
    /// Bend in the wind along the branch.
    pub flexibility_profile: Curve,
    /// Length as a share of the plant size over the parent position.
    pub length: Curve,
    /// Radius as a share of the plant size over the parent position.
    pub radius: Curve,
    /// Radius along the branch.
    pub radius_profile: Curve,
    /// Angle to the parent over the parent position.
    pub start_angle: Curve,
    /// Gravity along the branch.
    pub gravity_profile: Curve,
    /// Sides of a cross section.
    pub sides: u32,
    /// Segments along the branch.
    pub segments: u32,
    /// Part of this branch that carries children, from 0 at its base to 1.
    pub children: [f32; 2],
    /// Number of children on a branch as long as the plant size.
    pub frequency: f32,
    /// Turn around the branch axis and its course along the branch.
    pub twist: (f32, Curve),
    /// Whether all branches turn the same way.
    pub same_twist: bool,
    /// Share of segments and of sides that the smallest branch keeps.
    pub least_detail: [f32; 2],
    /// Flares at the base of the branch.
    pub flares: Flares,
    /// Share of the sides along the branch.
    pub sides_profile: Curve,
    /// Unevenness of the bark.
    pub bumps: Bumps,
    /// Chance that a child grows, over its place in the range of children.
    pub density: Curve,
    /// Position below which a child is dropped. A negative value drops the
    /// children above it.
    pub prune: f32,
    /// How many shoots up the position for `prune` is taken from. 0 is the
    /// child, `u32::MAX` the trunk.
    pub prune_ancestor: u32,
    /// Moves children to the bends of the branch.
    pub snap: Option<Snap>,
    /// How the bark texture lies on the branch.
    pub bark: Bark,
}

/// Placement of the bark texture. The first of the seven layers of a level, the
/// others hold detail and shadow textures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bark {
    /// Repetitions around and along the branch.
    pub repeat: [f32; 2],
    /// Whether they count for the whole branch. Otherwise they count for one foot
    /// around the branch and for the size of the plant along it.
    pub absolute: [bool; 2],
    /// Turns of the texture around the branch from base to tip.
    pub twist: f32,
    /// Whether every branch starts at another place of the texture.
    pub shifted: bool,
    /// Start of the texture around and along the branch.
    pub offset: [f32; 2],
    /// Range along the texture that the branch must not leave.
    pub limit: Option<[f32; 2]>,
}

/// Waves and noise on the surface of a branch.
#[derive(Debug, Clone, PartialEq)]
pub struct Bumps {
    /// Height of the waves as a share of the plant size.
    pub height: f32,
    /// Waves along the branch.
    pub along: f32,
    /// Waves around the branch.
    pub around: f32,
    /// Height of the noise as a share of the plant size.
    pub noise: f32,
    /// Strength of both along the branch.
    pub profile: Curve,
}

/// Children grow from the nearest ring of their parent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snap {
    /// Chance that a child is moved.
    pub chance: f32,
    /// Smallest bend at the ring, in degrees.
    pub angle: f32,
    /// Children that one ring takes.
    pub limit: i32,
}

/// Bulges around the base of a branch. Pairs hold a mean and its deviation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flares {
    /// Number of flares.
    pub count: u32,
    /// Spacing around the branch: 1 is even, 0 is random.
    pub balance: f32,
    /// Exponent that moves segments towards the base.
    pub segment_exponent: f32,
    /// Angle that one flare covers.
    pub angle: [f32; 2],
    /// Falloff around the branch.
    pub angle_exponent: f32,
    /// Outward distance.
    pub distance: [f32; 2],
    /// Share of the branch length.
    pub length: [f32; 2],
    /// Falloff along the branch.
    pub length_exponent: f32,
}

/// Roots grow from one branch level.
#[derive(Debug, Clone, PartialEq)]
pub struct Roots {
    /// Level whose branches carry roots.
    pub parent_level: u32,
    /// Part of the parent that carries roots.
    pub range: [f32; 2],
    /// Number of roots on a branch as long as the plant size.
    pub frequency: f32,
    /// Shape of the roots.
    pub level: Level,
}

/// One leaf kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Leaf {
    /// Texture path as written by the authoring tool.
    pub texture: String,
    /// Attachment point on the leaf card.
    pub origin: [f32; 3],
    /// Width and height as a share of the plant size.
    pub size: [f32; 3],
    /// Color multiplier.
    pub color: [f32; 3],
    /// Whether [`LeafRule::flowers`] decides where this kind grows.
    pub flower: bool,
    /// Largest random deviation of the color. The same number mixes the
    /// direction of the leaf into the direction of the light.
    pub variance: f32,
    /// Index of the shape in [`Recipe::leaf_meshes`]. Without it the kind is a
    /// card that faces the camera.
    pub mesh: Option<usize>,
    /// How far a shape turns upwards, from 0 to 1.
    pub upright: f32,
    /// Largest random turn of a shape around its own direction, in degrees.
    pub twist: f32,
}

/// Shape of a leaf, a size of 1 is the longer side of its kind.
#[derive(Debug, Clone, PartialEq)]
pub struct LeafMesh {
    /// Corners.
    pub vertices: Vec<LeafVertex>,
    /// Corners of the triangles.
    pub indices: Vec<u32>,
}

/// Corner of a [`LeafMesh`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeafVertex {
    /// Position.
    pub position: [f32; 3],
    /// Direction of the surface.
    pub normal: [f32; 3],
    /// Place on the texture.
    pub uv: [f32; 2],
}

/// Rules for all leaves of a plant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeafRule {
    /// Where flowers grow and with which chance. A negative place exchanges the
    /// two sides.
    pub flowers: (f32, f32),
    /// How many shoots up that place is taken from. 0 is the leaf itself.
    pub flower_ancestor: u32,
    /// Smallest distance to other leaves as a share of the longer side.
    pub spacing: f32,
    /// Leaves that keep the distance.
    pub crowding: Crowding,
    /// How much darker the leaves near the base are.
    pub dimming: Option<f32>,
    /// Shoot whose start the light comes from, 0 stands for the direction of
    /// the branch itself.
    pub light_ancestor: u32,
    /// Bend of the light over a card, in degrees.
    pub bend: Option<f32>,
}

/// Leaves that must not grow into each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crowding {
    /// None.
    Free,
    /// Those of one branch.
    Branch,
    /// Those of the whole plant.
    Plant,
}

/// Levels of detail of the leaves. Each one joins pairs of the one before it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeafDetails {
    /// Number of levels of detail.
    pub count: u32,
    /// Share of the pairs that disappears.
    pub dropped: f32,
    /// Growth of the cards at each further level.
    pub growth: f32,
    /// How one level turns into the next.
    pub fade: LeafFade,
}

/// How the leaves change between their levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafFade {
    /// The levels change at once.
    Sudden,
    /// Two levels dissolve into each other.
    Smooth,
    /// The nearest level stays until the picture replaces the plant.
    Never,
}

/// One frond kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Frond {
    /// Texture path as written by the authoring tool.
    pub texture: String,
    /// Width as a share of the length, in two factors.
    pub width: [f32; 2],
    /// Smallest and largest roll around the shoot, in degrees.
    pub roll: [f32; 2],
}

/// Bezier spline with an output range.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// Values at spline heights 0 and 1.
    pub range: [f32; 2],
    /// Largest random deviation.
    pub variance: f32,
    /// Control points from left to right.
    pub points: Vec<ControlPoint>,
}

/// Control point of a [`Curve`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlPoint {
    /// Position.
    pub at: [f32; 2],
    /// Direction of the tangent.
    pub tangent: [f32; 2],
    /// Length of the tangent.
    pub reach: f32,
}

/// Reads the procedural definition of a plant.
///
/// # Errors
///
/// Returns an error for another header, an unknown tag, a payload of the wrong
/// size and a missing or non-finite value. Sections that older writers do not
/// know may be missing and keep the defaults of the original.
pub fn recipe(spt: &[u8]) -> Result<Recipe, Error> {
    let (plant, roots) = read_values(spt)?;
    let levels = plant.count(1014)?;
    if levels == 0 {
        return Err(Error::Invalid("SPT branch level count"));
    }
    let leaves = plant.count(1006)?;
    let leaf_meshes = plant.leaf_meshes()?;
    let number = |tag, default| plant.later(tag, default, |values, tag| values.number(tag, 0));
    let word = |tag, default| plant.later(tag, default, |values, tag| values.word(tag, 0));
    let flag = |tag| plant.later(tag, false, |values, tag| values.flag(tag, 0));
    let growth = |tag| plant.later(tag, Growth::Frond, Values::growth);
    Ok(Recipe {
        seed: plant.word(2005, 0)?,
        flare_seed: plant.word(16_013, 0)?,
        size: [plant.number(2006, 0)?, plant.number(2007, 0)?],
        bark: plant.text(2000, 0)?.to_owned(),
        levels: (0..levels)
            .map(|index| read_level(&plant, index, (&plant, index)))
            .collect::<Result<_, _>>()?,
        roots: Roots {
            parent_level: roots.word(40_002, 0)?,
            range: [roots.number(40_003, 0)?, roots.number(40_004, 0)?],
            frequency: roots.number(40_005, 0)?,
            // The later bark section lists the roots after all levels.
            level: read_level(&roots, 0, (&plant, levels))?,
        },
        leaves: (0..leaves)
            .map(|index| {
                Ok(Leaf {
                    texture: plant.text(4003, index)?.to_owned(),
                    origin: plant.vector(4004, index)?,
                    size: plant.vector(4005, index)?,
                    color: plant.vector(4001, index)?,
                    flower: plant.flag(4000, index)?,
                    variance: plant.number(4002, index)?,
                    mesh: plant
                        .later(72_001, false, |values, tag| values.flag(tag, index))?
                        .then(|| {
                            let mesh = plant.word(72_003, index)? as usize;
                            (mesh < leaf_meshes.len())
                                .then_some(mesh)
                                .ok_or(Error::Reference("SPT leaf mesh"))
                        })
                        .transpose()?,
                    upright: plant.later(72_005, 0., |values, tag| values.number(tag, index))?,
                    twist: plant.later(72_006, 0., |values, tag| values.number(tag, index))?,
                })
            })
            .collect::<Result<_, Error>>()?,
        leaf_meshes,
        leaf_rule: LeafRule {
            flowers: (plant.number(3000, 0)?, plant.number(3002, 0)?),
            flower_ancestor: plant.word(3001, 0)?,
            spacing: plant.number(3007, 0)?,
            crowding: match plant.word(3008, 0)? {
                1 => Crowding::Branch,
                2 => Crowding::Plant,
                _ => Crowding::Free,
            },
            dimming: plant
                .flag(3009, 0)?
                .then(|| plant.number(3010, 0))
                .transpose()?,
            light_ancestor: word(28_004, plant.word(3001, 0)?)?,
            bend: flag(28_002)?.then(|| number(28_003, 30.)).transpose()?,
        },
        leaf_details: LeafDetails {
            count: word(9011, 1)?,
            dropped: number(9010, 0.3)?,
            growth: number(9009, 0.5)?,
            fade: match word(9002, 1)? {
                1 => LeafFade::Smooth,
                3 => LeafFade::Never,
                _ => LeafFade::Sudden,
            },
        },
        fade_radius: number(9003, 0.07)?,
        fade_power: number(9004, 0.7)?,
        fronds: (0..plant.len(14_002))
            .map(|index| {
                Ok(Frond {
                    texture: plant.text(14_002, index)?.to_owned(),
                    width: [plant.number(14_003, index)?, plant.number(14_004, index)?],
                    roll: [plant.number(14_005, index)?, plant.number(14_006, index)?],
                })
            })
            .collect::<Result<_, Error>>()?,
        frond_rule: FrondRule {
            enabled: plant.flag(13_007, 0)?,
            first_level: plant.word(13_002, 0)? as i32,
            threshold: number(25_002, 0.)?,
            ancestor: word(25_003, 0)?,
            outcomes: [growth(25_004)?, growth(25_005)?],
            segments: flag(25_007)?.then(|| word(25_006, 1)).transpose()?,
        },
        first_drawn_level: word(29_002, 0)? as i32,
        turn: number(74_002, 0.)?,
        floor: flag(27_002)?
            .then(|| {
                Ok::<_, Error>(Floor {
                    height: number(27_003, 0.)?,
                    first_level: word(27_004, 1)? as i32,
                    exponent: number(27_005, 1.)?,
                    depth: number(27_006, 1.)?,
                })
            })
            .transpose()?,
        branch_details: plant.details([9007, 9012, 9008, 9013, 9014])?,
        frond_details: plant.details([13_009, 13_010, 13_011, 13_012, 13_013])?,
        frond_shape: match plant.word(13_003, 0)? {
            0 => FrondShape::Blades(plant.word(13_004, 0)?),
            1 => FrondShape::Profile {
                height: Curve::parse(plant.text(13_005, 0)?)?,
                points: plant.word(13_006, 0)?,
            },
            _ => return Err(Error::Invalid("SPT frond shape")),
        },
        atlas: Atlas {
            texture: plant
                .later(20_002, "", |values, tag| values.text(tag, 0))?
                .to_owned(),
            leaves: plant.rectangles(10_002)?,
            fronds: plant.rectangles(10_004)?,
        },
    })
}

/// Reads one level. `later_bark` tells where the later section describes its bark.
fn read_level(
    values: &Values<'_>,
    index: usize,
    later_bark: (&Values<'_>, usize),
) -> Result<Level, Error> {
    let curve = |tag| Curve::parse(values.text(tag, index)?);
    let number = |tag| values.number(tag, index);
    let word = |tag| values.word(tag, index);
    let later_curve = |tag| {
        let text = values.later(tag, FLAT_CURVE, |values, tag| values.text(tag, index))?;
        Curve::parse(text)
    };
    let later = |tag, default| values.later(tag, default, |values, tag| values.number(tag, index));
    let later_word =
        |tag, default| values.later(tag, default, |values, tag| values.word(tag, index));
    let later_flag = |tag| values.later(tag, false, |values, tag| values.flag(tag, index));
    Ok(Level {
        disturbance: curve(6000)?,
        gravity: curve(6001)?,
        flexibility: curve(6002)?,
        flexibility_profile: curve(6003)?,
        length: curve(6004)?,
        radius: curve(6005)?,
        radius_profile: curve(6006)?,
        start_angle: curve(6007)?,
        gravity_profile: curve(6017)?,
        sides: word(6008)?,
        segments: word(6009)?,
        children: [number(6010)?, number(6011)?],
        frequency: number(6012)?,
        twist: (later(26_021, 0.)?, later_curve(26_022)?),
        same_twist: later_flag(26_023)?,
        least_detail: [later(26_005, 1.)?, later(26_006, 1.)?],
        flares: Flares {
            count: word(16_003)?,
            balance: number(16_004)?,
            segment_exponent: number(16_002)?,
            angle: [number(16_005)?, number(16_006)?],
            angle_exponent: number(16_007)?,
            distance: [number(16_008)?, number(16_009)?],
            length: [number(16_010)?, number(16_011)?],
            length_exponent: number(16_012)?,
        },
        sides_profile: later_curve(26_013)?,
        bumps: Bumps {
            height: later(26_004, 0.)?,
            along: later(26_015, 30.)?,
            around: later(26_016, 5.)?,
            noise: later(26_017, 0.)?,
            profile: later_curve(26_018)?,
        },
        density: later_curve(26_019)?,
        prune: later(26_007, 0.)?,
        prune_ancestor: later_word(26_008, 0)?,
        snap: later_flag(26_009)?
            .then(|| {
                Ok::<_, Error>(Snap {
                    chance: later(26_010, 1.)?,
                    angle: later(26_011, 0.)?,
                    limit: later_word(26_012, 1)? as i32,
                })
            })
            .transpose()?,
        bark: if later_bark.0.len(50_004) == 0 {
            Bark {
                repeat: [number(6013)?, number(6014)?],
                absolute: [values.flag(6015, index)?, values.flag(6016, index)?],
                twist: later(15_003, 0.)?,
                shifted: later_flag(15_002)?,
                offset: [0.; 2],
                limit: None,
            }
        } else {
            read_bark(later_bark.0, later_bark.1 * BARK_LAYERS)?
        },
    })
}

/// Reads one layer of the later bark section.
fn read_bark(values: &Values<'_>, index: usize) -> Result<Bark, Error> {
    let number = |tag| values.number(tag, index);
    let flag = |tag| values.flag(tag, index);
    Ok(Bark {
        repeat: [number(50_004)?, number(50_005)?],
        absolute: [flag(50_006)?, flag(50_007)?],
        twist: number(50_008)?,
        shifted: flag(50_009)?,
        offset: [number(50_017)?, number(50_010)?],
        limit: flag(50_012)?
            .then(|| Ok::<_, Error>([number(50_015)?, number(50_016)?]))
            .transpose()?,
    })
}

impl Curve {
    /// Reads `BezierSpline min max variance { count (x y tx ty reach)* }`.
    fn parse(text: &str) -> Result<Self, Error> {
        let mut words = text.split_ascii_whitespace();
        let mut literal = |expected| {
            (words.next() == Some(expected))
                .then_some(())
                .ok_or(Error::Invalid("SPT curve"))
        };
        literal("BezierSpline")?;
        let mut numbers = [0.; 3];
        for number in &mut numbers {
            *number = curve_number(words.next())?;
        }
        let [from, to, variance] = numbers;
        if words.next() != Some("{") {
            return Err(Error::Invalid("SPT curve"));
        }
        let count: usize = words
            .next()
            .and_then(|word| word.parse().ok())
            .filter(|count| *count > 0)
            .ok_or(Error::Invalid("SPT curve point count"))?;
        let mut points = Vec::new();
        for _ in 0..count {
            let mut point = [0.; 5];
            for number in &mut point {
                *number = curve_number(words.next())?;
            }
            let [x, y, tangent_x, tangent_y, reach] = point;
            points.push(ControlPoint {
                at: [x, y],
                tangent: [tangent_x, tangent_y],
                reach,
            });
        }
        if words.next() != Some("}") || words.next().is_some() {
            return Err(Error::Invalid("SPT curve end"));
        }
        Ok(Self {
            range: [from, to],
            variance,
            points,
        })
    }
}

/// Reads a number of a curve and rounds it after every digit, as the original
/// does. The last bit can differ from the nearest `f32`, and a shoot that stands
/// exactly between two segments of its parent depends on that bit.
fn curve_number(word: Option<&str>) -> Result<f32, Error> {
    let word = word
        .filter(|word| word.parse().is_ok_and(f32::is_finite))
        .ok_or(Error::Invalid("SPT curve number"))?;
    let (digits, exponent) = word.split_once(['e', 'E']).unwrap_or((word, "0"));
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let values = |part: &str| {
        let digits = part.bytes().filter(u8::is_ascii_digit);
        digits
            .map(|digit| f32::from(digit - b'0'))
            .collect::<Vec<_>>()
    };
    let whole = values(whole)
        .into_iter()
        .fold(0., |number, digit| number * 10. + digit);
    let mut place = 0.1;
    let mut number: f32 = values(fraction).into_iter().fold(whole, |number, digit| {
        let sum = number + digit * place;
        place *= 0.1;
        sum
    });
    let exponent: i32 = exponent
        .parse()
        .map_err(|_| Error::Invalid("SPT curve number"))?;
    if exponent != 0 {
        number = (10f64.powi(exponent) * f64::from(number)) as f32;
    }
    Ok(if word.starts_with('-') {
        -number
    } else {
        number
    })
}

/// Payloads by tag, in stored order. A tag that belongs to a branch level or a
/// leaf kind occurs once for each of them.
#[derive(Default)]
struct Values<'a>(BTreeMap<u32, Vec<&'a [u8]>>);

impl<'a> Values<'a> {
    fn len(&self, tag: u32) -> usize {
        self.0.get(&tag).map_or(0, Vec::len)
    }

    fn bytes(&self, tag: u32, index: usize) -> Result<&'a [u8], Error> {
        self.0
            .get(&tag)
            .and_then(|values| values.get(index))
            .copied()
            .ok_or(Error::Reference("SPT value"))
    }

    fn array<const N: usize>(&self, tag: u32, index: usize) -> Result<[u8; N], Error> {
        self.bytes(tag, index)?
            .try_into()
            .map_err(|_| Error::Invalid("SPT value size"))
    }

    fn word(&self, tag: u32, index: usize) -> Result<u32, Error> {
        self.array(tag, index).map(u32::from_le_bytes)
    }

    /// Value of a later section. Only a tag that is missing completely keeps its
    /// default, since the values of the levels have no other link to them.
    fn later<T>(
        &self,
        tag: u32,
        default: T,
        read: impl FnOnce(&Self, u32) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if self.len(tag) == 0 {
            return Ok(default);
        }
        read(self, tag)
    }

    fn count(&self, tag: u32) -> Result<usize, Error> {
        self.word(tag, 0).map(|count| count as usize)
    }

    fn flag(&self, tag: u32, index: usize) -> Result<bool, Error> {
        self.array(tag, index).map(|[byte]| byte != 0)
    }

    fn number(&self, tag: u32, index: usize) -> Result<f32, Error> {
        let number = f32::from_le_bytes(self.array(tag, index)?);
        number
            .is_finite()
            .then_some(number)
            .ok_or(Error::Invalid("SPT number"))
    }

    fn growth(&self, tag: u32) -> Result<Growth, Error> {
        match self.word(tag, 0)? {
            0 => Ok(Growth::Frond),
            1 => Ok(Growth::Branch),
            2 => Ok(Growth::None),
            _ => Err(Error::Invalid("SPT growth")),
        }
    }

    /// Shapes of the leaves. The corners of all of them follow each other.
    fn leaf_meshes(&self) -> Result<Vec<LeafMesh>, Error> {
        let (mut vertex, mut index) = (0usize, 0usize);
        let mut meshes = Vec::new();
        for mesh in 0..self.len(71_004) {
            let vertices = (vertex..vertex.saturating_add(self.word(71_004, mesh)? as usize))
                .map(|at| {
                    Ok(LeafVertex {
                        position: self.vector(71_006, at)?,
                        normal: self.vector(71_007, at)?,
                        uv: self.vector(71_010, at)?,
                    })
                })
                .collect::<Result<Vec<_>, Error>>()?;
            let indices = (index..index.saturating_add(self.word(71_012, mesh)? as usize))
                .map(|at| self.word(71_013, at))
                .collect::<Result<Vec<_>, Error>>()?;
            if indices.iter().any(|&at| at as usize >= vertices.len()) {
                return Err(Error::Reference("SPT leaf corner"));
            }
            vertex += vertices.len();
            index += indices.len();
            meshes.push(LeafMesh { vertices, indices });
        }
        Ok(meshes)
    }

    /// Rectangles of the texture, turned from bottom-up to DDS coordinates.
    fn rectangles(&self, tag: u32) -> Result<Vec<Rectangle>, Error> {
        if self.len(tag) == 0 {
            return Ok(Vec::new());
        }
        let bytes = self.bytes(tag, 0)?;
        let mut reader = Reader::new(bytes, "SPT rectangles");
        (0..bytes.len() / 32)
            .map(|_| {
                let mut rectangle = [[0.; 2]; 4];
                for [u, v] in &mut rectangle {
                    *u = f32::from_bits(reader.word()?);
                    *v = 1. - f32::from_bits(reader.word()?);
                }
                rectangle
                    .iter()
                    .flatten()
                    .all(|number| number.is_finite())
                    .then_some(rectangle)
                    .ok_or(Error::Invalid("SPT rectangle"))
            })
            .collect()
    }

    /// `tags` hold the count, the nearest and farthest share, the random part
    /// and the width of the large shoots.
    fn details(&self, tags: [u32; 5]) -> Result<Details, Error> {
        let [count, nearest, farthest, random, large] = tags;
        Ok(Details {
            count: self.word(count, 0)?,
            shares: [self.number(nearest, 0)?, self.number(farthest, 0)?],
            random: self.number(random, 0)?,
            large: self.number(large, 0)?,
        })
    }

    fn vector<const N: usize>(&self, tag: u32, index: usize) -> Result<[f32; N], Error> {
        let mut reader = Reader::new(self.bytes(tag, index)?, "SPT vector");
        let mut vector = [0.; N];
        for number in &mut vector {
            *number = f32::from_bits(reader.word()?);
        }
        vector
            .iter()
            .all(|number| number.is_finite())
            .then_some(vector)
            .ok_or(Error::Invalid("SPT vector"))
    }

    fn text(&self, tag: u32, index: usize) -> Result<&'a str, Error> {
        std::str::from_utf8(self.bytes(tag, index)?).map_err(|_| Error::Invalid("SPT text"))
    }
}

/// Splits the stream into the values of the plant and those of its roots.
fn read_values(spt: &[u8]) -> Result<(Values<'_>, Values<'_>), Error> {
    let data = spt
        .strip_prefix(HEADER)
        .ok_or(Error::Invalid("SPT header version"))?;
    let mut reader = Reader::new(data, "SPT values");
    let mut plant = Values::default();
    let mut roots = Values::default();
    let mut in_roots = false;
    while !reader.remaining().is_empty() {
        let tag = reader.word()?;
        match tag {
            NEWER_SECTIONS => break,
            ROOTS => in_roots = true,
            ROOTS_END => in_roots = false,
            _ => {}
        }
        let size = match payload(tag).ok_or(Error::Invalid("SPT tag"))? {
            Payload::Bytes(size) => size,
            Payload::Text => reader.count()?,
            Payload::Rectangles => reader
                .count()?
                .checked_mul(32)
                .ok_or(Error::Invalid("SPT rectangle count"))?,
        };
        let value = reader.take(size)?;
        let values = if in_roots { &mut roots } else { &mut plant };
        values.0.entry(tag).or_default().push(value);
    }
    if in_roots {
        return Err(Error::Truncated("SPT roots"));
    }
    Ok((plant, roots))
}

/// What follows a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Payload {
    /// A fixed number of bytes, 0 for section marks.
    Bytes(usize),
    /// A length and that many bytes.
    Text,
    /// A count and that many groups of 8 floats.
    Rectangles,
}

fn payload(tag: u32) -> Option<Payload> {
    use Payload::{Bytes, Rectangles, Text};
    Some(match tag {
        // Section marks.
        1001..=1005
        | 1007..=1012
        | 1015..=1017
        | 7000
        | 7001
        | 8000
        | 8001
        | 9000
        | 9001
        | 9005
        | 9006
        | 10_000
        | 10_001
        | 11_000
        | 11_001
        | 12_000
        | 12_001
        | 13_000
        | 13_001
        | 14_000
        | 14_001
        | 15_000
        | 15_001
        | 16_000
        | 16_001
        | 18_000
        | 18_001
        | 19_000
        | 19_001
        | 20_000
        | 20_001
        | 23_000
        | 23_001
        | 25_000
        | 25_001
        | 26_000..=26_003
        | 27_000
        | 27_001
        | 28_000
        | 28_001
        | 29_000
        | 29_001
        | 30_000
        | 30_001
        | 40_000
        | 40_001
        | 40_006..=40_008
        | 50_000..=50_003
        | 60_000..=60_005
        | 60_009
        | 70_000
        | 70_001
        | 71_000
        | 71_002
        | 71_005
        | 71_011
        | 71_014
        | 71_015
        | 72_000
        | 72_004
        | 73_000..=73_003
        | 74_000
        | 74_001 => Bytes(0),
        // Flags.
        2002 | 3003 | 3006 | 3009 | 4000 | 5006 | 6015 | 6016 | 10_006 | 10_007 | 13_007
        | 15_002 | 20_003 | 20_004 | 22_000 | 25_007 | 26_009 | 26_023 | 27_002 | 28_002
        | 50_006 | 50_007 | 50_009 | 50_011 | 50_012 | 50_018 | 72_001 => Bytes(1),
        // Vectors and records of floats.
        4001 | 4004..=4006 | 5000..=5004 | 18_002..=18_004 | 71_006..=71_009 => Bytes(12),
        71_010 => Bytes(8),
        12_002 => Bytes(16),
        12_003 => Bytes(20),
        12_004 => Bytes(24),
        20_005 => Bytes(32),
        8003 | 8005 | 8009 => Bytes(52),
        // Text, including curves.
        2000
        | 4003
        | 6000..=6007
        | 6017
        | 10_005
        | 13_005
        | 14_002
        | 18_005
        | 19_002
        | 20_002
        | 26_013
        | 26_014
        | 26_018..=26_020
        | 26_022
        | 60_006
        | 70_002..=70_008
        | 71_003 => Text,
        10_002..=10_004 => Rectangles,
        // Numbers.
        1006
        | 1014
        | 2001
        | 2003..=2007
        | 3000..=3002
        | 3004
        | 3005
        | 3007
        | 3008
        | 3010
        | 4002
        | 4007
        | 5005
        | 6008..=6014
        | 8002
        | 8004
        | 8006..=8008
        | 9002..=9004
        | 9007..=9014
        | 11_002
        | 13_002..=13_004
        | 13_006
        | 13_008..=13_013
        | 14_003..=14_008
        | 15_003
        | 16_002..=16_014
        | 21_000
        | 21_001
        | 23_002
        | 23_003
        | 25_002..=25_006
        | 26_004..=26_008
        | 26_010..=26_012
        | 26_015..=26_017
        | 26_021
        | 27_003..=27_006
        | 28_003
        | 28_004
        | 29_002
        | 30_002..=30_009
        | 40_002..=40_005
        | 50_004
        | 50_005
        | 50_008
        | 50_010
        | 50_013..=50_017
        | 60_007
        | 60_008
        | 71_001
        | 71_004
        | 71_012
        | 71_013
        | 72_002
        | 72_003
        | 72_005
        | 72_006
        | 73_004..=73_006
        | 74_002 => Bytes(4),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const CURVE: &str =
        "BezierSpline 0.2 0.8 0.05\n{\n\t2\n\t0 1 0.6 -0.8 0.1\n\t1 0 0.6 0.8 0.3\n\n}\n";

    fn mark(data: &mut Vec<u8>, tag: u32) {
        data.extend(tag.to_le_bytes());
    }

    fn word(data: &mut Vec<u8>, tag: u32, value: u32) {
        mark(data, tag);
        data.extend(value.to_le_bytes());
    }

    fn number(data: &mut Vec<u8>, tag: u32, value: f32) {
        word(data, tag, value.to_bits());
    }

    fn flag(data: &mut Vec<u8>, tag: u32, value: bool) {
        mark(data, tag);
        data.push(value.into());
    }

    fn text(data: &mut Vec<u8>, tag: u32, value: &str) {
        word(data, tag, value.len() as u32);
        data.extend(value.as_bytes());
    }

    fn vector(data: &mut Vec<u8>, tag: u32, value: [f32; 3]) {
        mark(data, tag);
        for number in value {
            data.extend(number.to_le_bytes());
        }
    }

    /// Values of one level. `sides` tells the levels of a sample apart.
    fn level(data: &mut Vec<u8>, sides: u32) {
        mark(data, 1016);
        for tag in (6000..=6007).chain([6017]) {
            text(data, tag, CURVE);
        }
        word(data, 6008, sides);
        word(data, 6009, 5);
        for (tag, value) in [
            (6010, 0.25),
            (6011, 0.75),
            (6012, 40.),
            (6013, 2.),
            (6014, 3.),
        ] {
            number(data, tag, value);
        }
        flag(data, 6015, true);
        flag(data, 6016, false);
        mark(data, 1017);
    }

    /// Later sections of one level.
    fn details(data: &mut Vec<u8>, flares: u32) {
        word(data, 16_003, flares);
        for tag in [16_002].into_iter().chain(16_004..=16_012) {
            number(data, tag, tag as f32 - 16_000.);
        }
        number(data, 26_005, 0.8);
        number(data, 26_006, 0.7);
        number(data, 26_021, 45.);
        text(data, 26_022, CURVE);
        flag(data, 26_023, true);
        for tag in [26_013, 26_018, 26_019] {
            text(data, tag, CURVE);
        }
        for (tag, value) in [(26_004, 0.01), (26_015, 30.), (26_016, 5.), (26_017, 0.02)] {
            number(data, tag, value);
        }
        number(data, 26_007, -0.4);
        word(data, 26_008, u32::MAX);
        flag(data, 26_009, flares > 0);
        number(data, 26_010, 0.5);
        number(data, 26_011, 12.);
        word(data, 26_012, 2);
    }

    fn sample() -> Vec<u8> {
        let mut data = HEADER.to_vec();
        text(&mut data, 2000, "C:\\art\\bark.tga");
        word(&mut data, 2005, 189_553);
        number(&mut data, 2006, 60.);
        number(&mut data, 2007, 10.);
        word(&mut data, 1014, 2);
        level(&mut data, 8);
        level(&mut data, 6);
        mark(&mut data, 1015);
        word(&mut data, 1006, 1);
        vector(&mut data, 4001, [1., 0.5, 1.]);
        text(&mut data, 4003, "leaf.tga");
        vector(&mut data, 4004, [0.5, 0.25, 0.]);
        vector(&mut data, 4005, [0.12, 0.1, 0.]);
        flag(&mut data, 4000, false);
        number(&mut data, 4002, 0.3);
        number(&mut data, 3000, -0.4);
        word(&mut data, 3001, 1);
        number(&mut data, 3002, 0.8);
        number(&mut data, 3007, 0.5);
        word(&mut data, 3008, 2);
        flag(&mut data, 3009, true);
        number(&mut data, 3010, 0.15);
        flag(&mut data, 28_002, true);
        number(&mut data, 28_003, 40.);
        word(&mut data, 28_004, 0);
        for corners in [3, 4] {
            word(&mut data, 71_004, corners);
            for corner in 0..corners {
                vector(&mut data, 71_006, [corner as f32, 0., 1.]);
                vector(&mut data, 71_007, [0., 0., 1.]);
                mark(&mut data, 71_010);
                data.extend([0.5f32, 0.25].into_iter().flat_map(f32::to_le_bytes));
            }
            word(&mut data, 71_012, 3);
            for corner in [0, 1, corners - 1] {
                word(&mut data, 71_013, corner);
            }
        }
        flag(&mut data, 72_001, true);
        word(&mut data, 72_003, 1);
        number(&mut data, 72_005, 0.75);
        number(&mut data, 72_006, -60.);
        word(&mut data, 9011, 2);
        number(&mut data, 9010, 0.2);
        number(&mut data, 9009, 0.4);
        text(&mut data, 14_002, "frond.tga");
        word(&mut data, 13_003, 1);
        word(&mut data, 13_004, 2);
        text(&mut data, 13_005, CURVE);
        word(&mut data, 13_006, 3);
        text(&mut data, 20_002, "composite.tga");
        for tag in [10_002, 10_004] {
            word(&mut data, tag, 1);
            for number in [1f32, 1., 0.5, 1., 0.5, 0.75, 1., 0.75] {
                data.extend(number.to_le_bytes());
            }
        }
        for (tag, value) in [(14_003, 1.), (14_004, 1.2), (14_005, 185.), (14_006, 149.)] {
            number(&mut data, tag, value);
        }
        details(&mut data, 3);
        details(&mut data, 0);
        word(&mut data, 16_013, 77);
        word(&mut data, 13_002, 1);
        flag(&mut data, 13_007, true);
        number(&mut data, 25_002, -0.5);
        for (tag, value) in [(25_003, 1), (25_004, 0), (25_005, 2), (25_006, 4)] {
            word(&mut data, tag, value);
        }
        flag(&mut data, 25_007, true);
        flag(&mut data, 27_002, true);
        word(&mut data, 27_004, u32::MAX);
        for (tag, value) in [(27_003, 0.1), (27_005, 2.), (27_006, 0.6), (74_002, 20.)] {
            number(&mut data, tag, value);
        }
        word(&mut data, 29_002, 0);
        word(&mut data, 9007, 2);
        word(&mut data, 13_009, 3);
        for tag in [9008, 9012, 9013, 9014] {
            number(&mut data, tag, (tag - 9007) as f32);
        }
        for tag in 13_010..=13_013 {
            number(&mut data, tag, (tag - 13_009) as f32);
        }
        mark(&mut data, ROOTS);
        word(&mut data, 40_002, 1);
        for (tag, value) in [(40_003, 0.02), (40_004, 0.05), (40_005, 2.)] {
            number(&mut data, tag, value);
        }
        level(&mut data, 4);
        details(&mut data, 1);
        mark(&mut data, ROOTS_END);
        data
    }

    #[test]
    fn reads_the_place_of_the_textures() {
        let old = recipe(&sample()).unwrap();
        let bark = Bark {
            repeat: [2., 3.],
            absolute: [true, false],
            twist: 0.,
            shifted: false,
            offset: [0.; 2],
            limit: None,
        };
        assert_eq!((old.levels[1].bark, old.roots.level.bark), (bark, bark));
        assert_eq!(old.atlas.texture, "composite.tga");
        let place = [[1., 0.], [0.5, 0.], [0.5, 0.25], [1., 0.25]];
        assert_eq!(
            (&old.atlas.leaves, &old.atlas.fronds),
            (&vec![place], &vec![place])
        );
        assert!(matches!(
            old.frond_shape,
            FrondShape::Profile { points: 3, .. }
        ));

        // The later section names the layers of all levels and then the roots.
        let mut data = sample();
        for layer in 0..3 * BARK_LAYERS {
            for tag in [50_004, 50_005, 50_008, 50_010, 50_015, 50_016, 50_017] {
                number(&mut data, tag, (tag as usize - 50_000 + 100 * layer) as f32);
            }
            for tag in [50_006, 50_007, 50_009, 50_012] {
                flag(&mut data, tag, layer == 2 * BARK_LAYERS);
            }
        }
        let new = recipe(&data).unwrap();
        assert_eq!(new.levels[1].bark.repeat, [704., 705.]);
        assert_eq!(
            new.roots.level.bark,
            Bark {
                repeat: [1404., 1405.],
                absolute: [true; 2],
                twist: 1408.,
                shifted: true,
                offset: [1417., 1410.],
                limit: Some([1415., 1416.]),
            }
        );
    }

    #[test]
    fn keeps_the_values_of_each_level_apart_from_the_roots() {
        let recipe = recipe(&sample()).unwrap();
        let values = |level: &Level| (level.sides, level.flares.count);
        assert_eq!(
            recipe.levels.iter().map(values).collect::<Vec<_>>(),
            [(8, 3), (6, 0)]
        );
        assert_eq!(values(&recipe.roots.level), (4, 1));
        assert_eq!(recipe.roots.parent_level, 1);
        assert_eq!(recipe.roots.range, [0.02, 0.05]);
        assert_eq!(recipe.roots.frequency, 2.);
        assert_eq!((recipe.seed, recipe.flare_seed), (189_553, 77));
        assert_eq!(recipe.size, [60., 10.]);
        assert_eq!(recipe.bark, "C:\\art\\bark.tga");
        assert_eq!(recipe.leaves[0].size, [0.12, 0.1, 0.]);
        assert_eq!(
            (recipe.leaves[0].mesh, recipe.leaves[0].twist),
            (Some(1), -60.)
        );
        let shapes = recipe.leaf_meshes.iter();
        assert_eq!(
            shapes
                .map(|mesh| (mesh.vertices.len(), mesh.indices[2]))
                .collect::<Vec<_>>(),
            [(3, 2), (4, 3)]
        );
        assert_eq!(recipe.leaf_rule.flowers, (-0.4, 0.8));
        assert_eq!(recipe.leaf_rule.crowding, Crowding::Plant);
        assert_eq!(recipe.leaf_details.count, 2);
        assert_eq!(recipe.fronds[0].texture, "frond.tga");
        let trunk = &recipe.levels[0];
        assert_eq!((trunk.children, trunk.frequency), ([0.25, 0.75], 40.));
        assert_eq!((trunk.twist.0, trunk.same_twist), (45., true));
        assert_eq!(trunk.flares.length, [10., 11.]);
        assert_eq!((trunk.prune, trunk.prune_ancestor), (-0.4, u32::MAX));
        assert_eq!(trunk.snap.unwrap().limit, 2);
        assert_eq!(recipe.levels[1].snap, None);
        let rule = recipe.frond_rule;
        assert_eq!(rule.outcomes, [Growth::Frond, Growth::None]);
        assert_eq!((rule.ancestor, rule.segments), (1, Some(4)));
        assert_eq!(recipe.floor.unwrap().first_level, -1);
        let details = |details: Details| (details.shares, details.random, details.large);
        assert_eq!(details(recipe.branch_details), ([5., 1.], 6., 7.));
        assert_eq!(details(recipe.frond_details), ([1., 2.], 3., 4.));
    }

    #[test]
    fn reads_the_range_variance_and_points_of_a_curve() {
        assert_eq!(
            Curve::parse(CURVE).unwrap(),
            Curve {
                range: [0.2, 0.8],
                // Rounded after every digit.
                variance: 0.050_000_004,
                points: vec![
                    ControlPoint {
                        at: [0., 1.],
                        tangent: [0.6, -0.8],
                        reach: 0.1
                    },
                    ControlPoint {
                        at: [1., 0.],
                        tangent: [0.6, 0.8],
                        reach: 0.3
                    },
                ],
            }
        );
        for broken in [
            CURVE.replace("Bezier", "Linear"),
            CURVE.replace("\t2\n", "\t3\n"),
            CURVE.replace("\t2\n", "\t1\n"),
            CURVE.replace("\t2\n", "\t0\n"),
            CURVE.replace("0.05", "NaN"),
            CURVE.replace('}', ""),
        ] {
            assert!(Curve::parse(&broken).is_err(), "{broken}");
        }
    }

    #[test]
    fn a_curve_number_is_rounded_after_every_digit() {
        let number = |word| curve_number(Some(word)).unwrap();
        assert_eq!(
            [number("12"), number("-0.5"), number("+3.25")],
            [12., -0.5, 3.25]
        );
        assert_eq!([number("5e2"), number("-25E-1")], [500., -2.5]);
        // The nearest `f32` is one step away.
        assert_ne!(number("0.941501"), 0.941_501);
        assert!((number("0.941501") - 0.941_501).abs() < 1e-7);
        for broken in ["", ".", "x", "1e", "inf", "NaN", "1e99"] {
            assert!(curve_number(Some(broken)).is_err(), "{broken}");
        }
    }

    #[test]
    fn stops_at_the_sections_of_a_newer_writer() {
        let expected = recipe(&sample()).unwrap();
        let mut newer = sample();
        mark(&mut newer, NEWER_SECTIONS);
        newer.extend([0xff; 7]);
        assert_eq!(recipe(&newer).unwrap(), expected);
        let mut unknown = sample();
        mark(&mut unknown, 75_001);
        assert!(recipe(&unknown).is_err());
    }

    /// Older writers do not know the later sections.
    #[test]
    fn a_missing_later_section_keeps_the_defaults_of_the_original() {
        let mut data = HEADER.to_vec();
        let mut skipped = 0;
        let all = sample();
        let mut reader = Reader::new(&all[HEADER.len()..], "sample");
        while !reader.remaining().is_empty() {
            let start = reader.remaining();
            let tag = reader.word().unwrap();
            let size = match payload(tag).unwrap() {
                Payload::Bytes(size) => size,
                Payload::Text => reader.count().unwrap(),
                Payload::Rectangles => 32 * reader.count().unwrap(),
            };
            reader.take(size).unwrap();
            let length = start.len() - reader.remaining().len();
            if matches!(tag / 1000, 25..=29 | 71 | 72 | 74) {
                skipped += 1;
            } else {
                data.extend(&start[..length]);
            }
        }
        assert!(skipped > 40);
        let old = recipe(&data).unwrap();
        let rule = old.frond_rule;
        assert_eq!(rule.outcomes, [Growth::Frond; 2]);
        assert_eq!(
            (rule.threshold, rule.ancestor, rule.segments),
            (0., 0, None)
        );
        assert_eq!((old.leaves[0].mesh, old.leaf_meshes.len()), (None, 0));
        assert_eq!(
            (old.leaf_rule.bend, old.leaf_rule.light_ancestor),
            (None, 1)
        );
        assert_eq!((old.floor, old.first_drawn_level, old.turn), (None, 0, 0.));
        for level in old.levels.iter().chain([&old.roots.level]) {
            assert_eq!(level.least_detail, [1.; 2]);
            assert_eq!((level.twist.0, level.same_twist), (0., false));
            assert_eq!(
                (level.prune, level.prune_ancestor, level.snap),
                (0., 0, None)
            );
            let bumps = &level.bumps;
            assert_eq!((bumps.height, bumps.noise), (0., 0.));
            assert_eq!((bumps.along, bumps.around), (30., 5.));
            for curve in [
                &level.density,
                &level.sides_profile,
                &bumps.profile,
                &level.twist.1,
            ] {
                assert_eq!(curve.range, [0., 1.]);
                assert!(curve.points.iter().all(|point| point.at[1] == 1.));
            }
        }
        // A section that only some levels have cannot be assigned.
        number(&mut data, 26_005, 0.5);
        assert!(recipe(&data).is_err());
    }

    #[test]
    fn rejects_a_truncated_or_incomplete_definition() {
        let data = sample();
        for end in 0..data.len() {
            assert!(recipe(&data[..end]).is_err(), "{end}");
        }
        let mut infinite = HEADER.to_vec();
        number(&mut infinite, 2006, f32::INFINITY);
        let (values, _) = read_values(&infinite).unwrap();
        assert!(values.number(2006, 0).is_err());
    }

    proptest! {
        #[test]
        fn handles_untrusted_inputs(
            bytes in prop::collection::vec(any::<u8>(), 0..512),
            at in any::<prop::sample::Index>(),
            curve in "BezierSpline [0-9. {}\n-]{0,64}",
        ) {
            let _ = recipe(&bytes);
            let mut data = sample();
            let at = at.index(data.len());
            let end = (at + bytes.len()).min(data.len());
            data[at..end].copy_from_slice(&bytes[..end - at]);
            let _ = recipe(&data);
            let _ = Curve::parse(&curve);
        }
    }
}
