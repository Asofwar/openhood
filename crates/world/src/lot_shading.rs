//! Shading maps of the outside of a building: how much light the shape of the
//! roofs leaves on their own slopes, and how much eaves, ground and opposite
//! walls leave on the outer walls.
//!
//! See `docs/formats/lot.md`, section «Карты затенения снаружи».

use oh_dbpf::Tgi;

use crate::lot_lighting::{wall_runs, RoomCells, WallOccluder, WallPart, DETAILS, V3};
use crate::lot_lighting_job::LevelInput;
use crate::lot_roof::{catalog_key, Piece, Profiles};

/// Texels of a roof map per metre.
const ROOF_TEXELS: f32 = 2.;
/// Largest side of a roof map.
const ROOF_SIDE: usize = 128;
/// Height step above which two roof texels belong to different roofs.
const ROOF_STEP: f32 = 1.5;
/// Width of a wall map.
const WALL_WIDTH: usize = 1024;
/// Largest height of a wall map.
const WALL_HEIGHT: usize = 512;
/// Texel rows of a wall: four to a metre and the closing one.
const WALL_ROWS: usize = 13;
/// Height of a storey: the span that an opposite wall hides and that the
/// ground darkens.
const STOREY: f32 = 3.;
/// Roofs count this much lower for the walls beneath them.
const EAVE_DEPTH: f32 = 0.1;
/// Roofs that are looked at over one point of a wall.
const ROOFS_ABOVE: usize = 10;
/// The darkest texel of a wall.
const DARKEST: f32 = 32.;
/// How far a wall looks for an opposite one, in metres.
const REACH: f32 = 100.;
/// Corners of a lot, without a transform.
const LOT_SPACE: [V3; 4] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.; 3]];

/// The numbers of the shading maps, from the resource `AO.ini`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadingRules {
    /// Number of detail levels; the last one is used.
    pub detail_levels: u32,
    /// Distance in height at which a roof stops to darken a wall.
    pub roof_distance: f32,
    /// Darkness right under a roof, of 255.
    pub roof_occlusion: f32,
    /// Height above the ground at which it stops to darken a wall.
    pub ground_distance: f32,
    /// Darkness at the ground, of 255.
    pub ground_occlusion: f32,
    /// Heights of a wall that look for opposite walls.
    pub height_bands: u32,
    pub minimum_blur: u32,
    pub texels_per_sample: u32,
    pub blur: u32,
    pub rays_per_quadrant: u32,
    /// Width of the roof around a texel that is compared with it, in metres.
    pub roof_sample_width: f32,
    pub roof_sample_step: u32,
    pub roof_blur_width: f32,
    pub roof_blur_step: u32,
    /// Darkness of a crease and of the lowest eaves, of 255.
    pub roof_most: f32,
    /// Darkness for each metre below the neighbourhood.
    pub roof_crease: f32,
    /// Darkness of the lowest point against the highest one.
    pub roof_height: f32,
}

impl Default for ShadingRules {
    fn default() -> Self {
        Self {
            detail_levels: 10,
            roof_distance: 1.,
            roof_occlusion: 64.,
            ground_distance: 2.,
            ground_occlusion: 64.,
            height_bands: 4,
            minimum_blur: 7,
            texels_per_sample: 8,
            blur: 19,
            rays_per_quadrant: 5,
            roof_sample_width: 5.,
            roof_sample_step: 4,
            roof_blur_width: 4.,
            roof_blur_step: 1,
            roof_most: 100.,
            roof_crease: 800.,
            roof_height: 100.,
        }
    }
}

impl ShadingRules {
    /// The resource of the rules in the installation.
    pub fn key() -> Tgi {
        catalog_key("AO", 0x1f88_6ead)
    }

    /// Reads `AO.ini`. What is missing or is not a number keeps its default.
    pub fn parse(ini: &[u8]) -> Self {
        let mut rules = Self::default();
        let text = String::from_utf8_lossy(ini);
        for line in text.lines() {
            let line = line.split(';').next().unwrap_or_default();
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Some(value) = (value.trim().parse::<f32>().ok()).filter(|v| v.is_finite()) else {
                continue;
            };
            // The limits only bound the work that a damaged file could ask for.
            let count = |low: u32, high: u32| (value as u32).clamp(low, high);
            let width = value.clamp(0., 32.);
            match key.trim() {
                "MaximumDetailLevel" => rules.detail_levels = count(1, 64),
                "MaxRoofDistance" => rules.roof_distance = value,
                "MaxRoofOcclusion" => rules.roof_occlusion = value,
                "MaxGroundDistanceInMeters" => rules.ground_distance = value,
                "MaxGroundOcclusion" => rules.ground_occlusion = value,
                "NumHeightBands" => rules.height_bands = count(2, 64),
                "MinimumBlurWidth" => rules.minimum_blur = count(1, 1024),
                "DetailZeroTexelsPerSample" => rules.texels_per_sample = count(1, 1024),
                "DetailZeroBlurWidth" => rules.blur = count(1, 1024),
                "DetailZeroRaysPerQuadrant" => rules.rays_per_quadrant = count(2, 64),
                "SampleFilterWidthMeters" => rules.roof_sample_width = width,
                "SampleFilterSkip" => rules.roof_sample_step = count(1, 64),
                "BlurFilterWidthMeters" => rules.roof_blur_width = width,
                "BlurFilterSkip" => rules.roof_blur_step = count(1, 64),
                "MaxAO" => rules.roof_most = value.max(0.),
                "NeighborhoodAOMultiplier" => rules.roof_crease = value,
                "HeightAOMultiplier" => rules.roof_height = value,
                _ => {}
            }
        }
        rules
    }

    /// Texels to a sample, rays to a quadrant and blur in texels at the
    /// highest detail.
    fn wall_detail(&self) -> (u32, u32, u32) {
        let detail = self.detail_levels.max(1) - 1;
        let blur = (detail as f32 * 1.5).round_ties_even() as u32;
        (
            self.texels_per_sample.saturating_sub(detail).max(1),
            self.rays_per_quadrant + detail,
            self.blur.saturating_sub(blur).max(self.minimum_blur),
        )
    }
}

/// The light that the roofs of one level leave on their slopes, seen from
/// above: `side × side` texels from the corner of the lot, `x` fastest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoofShade {
    pub level: i32,
    pub side: usize,
    /// 255 is the full light.
    pub texels: Vec<u8>,
}

impl RoofShade {
    /// Side of the ground square that the map covers, in metres.
    pub fn extent(&self) -> f32 {
        self.side as f32 / ROOF_TEXELS
    }
}

fn roof_side(size: [u32; 2]) -> usize {
    let longest = size[0].max(size[1]) as usize;
    let mut side = ROOF_SIDE;
    while side > 2 && longest <= side / 4 {
        side /= 2;
    }
    side
}

/// Offsets and weights of a square filter of `width` metres.
fn kernel(width: f32, step: u32) -> Vec<(i32, i32, f32)> {
    let half = (width * ROOF_TEXELS) as i32 / 2;
    let sigma = half as f32 / 3.;
    let steps = || (-half..=half).step_by(step.max(1) as usize);
    let weight = |x: i32, z: i32| {
        if half == 0 {
            return 1.;
        }
        let spread = sigma * sigma;
        (-((x * x + z * z) as f32) / (2. * spread)).exp() / (2. * std::f32::consts::PI * spread)
    };
    steps()
        .flat_map(|z| steps().map(move |x| (x, z, weight(x, z))))
        .collect()
}

/// Rows of a square map; what lies outside of it is `None`.
#[derive(Clone, Copy)]
struct Square<'a, T>(usize, &'a [T]);

impl<T: Copy> Square<'_, T> {
    fn at(self, x: i32, z: i32) -> Option<T> {
        let (x, z) = (usize::try_from(x).ok()?, usize::try_from(z).ok()?);
        (x < self.0 && z < self.0).then(|| self.1[z * self.0 + x])
    }
}

/// The shade of every level that has a roof.
pub fn roof_shades<'a>(
    rules: &ShadingRules,
    size: [u32; 2],
    pieces: impl IntoIterator<Item = &'a Piece>,
    profiles: Option<&Profiles>,
) -> Vec<RoofShade> {
    let mut levels = std::collections::BTreeMap::<i32, Vec<&Piece>>::new();
    for piece in pieces {
        levels.entry(piece.level).or_default().push(piece);
    }
    let shade = |(level, pieces): (i32, Vec<&Piece>)| {
        let side = roof_side(size);
        let mut heights = vec![None::<f32>; side * side];
        // The height of a roof ends with its bounds, so every texel can ask.
        for (index, highest) in heights.iter_mut().enumerate() {
            let point = [index % side, index / side].map(|i| (i as f32 + 0.5) / ROOF_TEXELS);
            for piece in &pieces {
                let height = piece.height(point, profiles);
                *highest = match (*highest, height) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
            }
        }
        RoofShade {
            level,
            side,
            texels: shade_roofs(rules, Square(side, &heights)),
        }
    };
    levels.into_iter().map(shade).collect()
}

fn shade_roofs(rules: &ShadingRules, heights: Square<Option<f32>>) -> Vec<u8> {
    let known = || heights.1.iter().flatten().copied();
    let (low, high) = known().fold((f32::MAX, f32::MIN), |(low, high), h| {
        (low.min(h), high.max(h))
    });
    let around = kernel(rules.roof_sample_width, rules.roof_sample_step);
    let side = heights.0 as i32;
    let texels = || (0..side).flat_map(|z| (0..side).map(move |x| (x, z)));
    let shaded: Vec<u8> = texels()
        .map(|(x, z)| {
            let Some(own) = heights.at(x, z).flatten() else {
                return 255;
            };
            let (mut weight, mut height, mut at) = (0f32, 0., [0.; 2]);
            for &(dx, dz, w) in &around {
                let near = heights.at(x + dx, z + dz).flatten();
                let Some(near) = near.filter(|&near| own - near < ROOF_STEP) else {
                    continue;
                };
                weight += w;
                height += near * w;
                at[0] += (x + dx) as f32 * w;
                at[1] += (z + dz) as f32 * w;
            }
            // The slope is compared with the mean in the middle of what was
            // looked at, which near an edge is not the texel itself.
            let middle = at.map(|v| (v / weight + 0.5).floor() as i32);
            let crease = match heights.at(middle[0], middle[1]).flatten() {
                Some(middle) if weight > 0. => {
                    ((height / weight - middle) * rules.roof_crease).clamp(0., rules.roof_most)
                }
                _ => rules.roof_most,
            };
            let below = if high > low {
                (1. - (own - low) / (high - low)) * rules.roof_height
            } else {
                0.
            };
            (255. - (crease + below)).max(0.) as u8
        })
        .collect();
    let around = kernel(rules.roof_blur_width, rules.roof_blur_step);
    let shaded = Square(heights.0, &shaded);
    texels()
        .map(|(x, z)| {
            let own = heights.at(x, z).flatten();
            let (mut sum, mut weight) = (0.255, 0.001);
            for &(dx, dz, w) in &around {
                let Some(near) = heights.at(x + dx, z + dz).flatten() else {
                    continue;
                };
                if own.map_or(true, |own| (near - own).abs() < ROOF_STEP) {
                    sum += f32::from(shaded.at(x + dx, z + dz).unwrap_or(255)) * w;
                    weight += w;
                }
            }
            (sum / weight).min(255.) as u8
        })
        .collect()
}

/// One outer wall in the map of its level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallShadeBlock {
    /// First texel and size.
    pub origin: [u32; 2],
    pub size: [u32; 2],
    /// Ends of the wall in lot cells and the side it faces.
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub normal: [f32; 2],
    /// Height of the lowest row and of the span up to the highest one.
    pub bottom: f32,
    pub height: f32,
}

/// The light that reaches the outer walls of one level.
#[derive(Clone, Debug, PartialEq)]
pub struct WallShade {
    pub level: i32,
    pub size: [u32; 2],
    /// 255 is the full light. Rows from the top of a wall downwards.
    pub texels: Vec<u8>,
    pub blocks: Vec<WallShadeBlock>,
}

/// The outer walls of a level: the parts with texels and all that hide light.
fn outer_walls(input: &LevelInput) -> (Vec<WallPart>, Vec<WallOccluder>) {
    let cells = RoomCells {
        cells: &input.cells,
        stride: input.size[0],
        room: 0,
        corner: [0, 0],
        size: input.size,
    };
    let texels = DETAILS.map(|detail| detail.texels_per_cell);
    let runs = wall_runs(cells).into_iter().map(|run| {
        let index = (run.cell[1] * input.size[0] + run.cell[0]) as usize;
        let height = input.cells[index].map_or(0., |cell| cell.height);
        WallPart::new(
            run.kind, run.cell, run.n, height, run.layers, texels, LOT_SPACE,
        )
    });
    let parts: Vec<_> = runs.collect();
    let walls = (parts.iter())
        .filter(|part| part.layers[0])
        .map(|part| part.occluder(false, LOT_SPACE))
        .collect();
    let lit = parts.into_iter().filter(|part| part.takes_texels(true));
    (lit.collect(), walls)
}

/// What one level hides from the walls of all.
#[derive(Debug)]
struct Storey {
    level: i32,
    walls: Vec<WallOccluder>,
    floor: f32,
}

/// One outer wall with its place in the map.
#[derive(Debug)]
struct OuterWall {
    part: WallPart,
    block: WallShadeBlock,
    /// What [`opposite`] says about it.
    hidden: Vec<f32>,
}

/// The outer walls of one level and the height of their map.
#[derive(Debug)]
struct WalledLevel {
    level: i32,
    rows: usize,
    walls: Vec<OuterWall>,
}

/// The outer walls of a building with what they hide from each other. To find
/// that takes most of the time, and other roofs do not change it.
#[derive(Debug, Default)]
pub struct OuterWalls {
    rules: ShadingRules,
    storeys: Vec<Storey>,
    levels: Vec<WalledLevel>,
}

impl OuterWalls {
    /// The heights of `levels` are those of the lot, whose own ground lies at zero.
    pub fn new(rules: &ShadingRules, levels: &[&LevelInput]) -> Self {
        let (parts, storeys): (Vec<_>, Vec<_>) = (levels.iter())
            .map(|input| {
                let (parts, walls) = outer_walls(input);
                let heights = input.cells.iter().flatten().map(|cell| cell.height);
                let floor = heights.min_by(f32::total_cmp).unwrap_or(0.);
                let level = input.level;
                (
                    parts,
                    Storey {
                        level,
                        walls,
                        floor,
                    },
                )
            })
            .unzip();
        let levels = (levels.iter().zip(parts))
            .filter(|(_, parts)| !parts.is_empty())
            .map(|(input, parts)| {
                let above = levels.iter().find(|other| other.level == input.level + 1);
                walled_level(rules, &storeys, (input, above.copied()), parts)
            })
            .collect();
        Self {
            rules: *rules,
            storeys,
            levels,
        }
    }

    /// The shade of every level with outer walls under `pieces`, whose heights
    /// are those of the lot as well.
    pub fn shades(&self, pieces: &[Piece], profiles: Option<&Profiles>) -> Vec<WallShade> {
        let light = Shading {
            rules: &self.rules,
            storeys: &self.storeys,
            pieces,
            profiles,
        };
        self.levels.iter().map(|level| light.level(level)).collect()
    }
}

/// Places the walls of the level `input` in its map. A wall that finds no place
/// is left out.
fn walled_level(
    rules: &ShadingRules,
    storeys: &[Storey],
    (input, above): (&LevelInput, Option<&LevelInput>),
    parts: Vec<WallPart>,
) -> WalledLevel {
    let (origins, rows) = place(parts.iter().map(|part| part.details[2].size[0] as usize));
    let walls = (parts.into_iter().zip(origins))
        .filter_map(|(part, origin)| {
            let origin = origin?;
            let end = end(&part);
            let centre = between(part.start, end, 0.5);
            let bottom = floor_height(input, centre).unwrap_or(part.height);
            let top = match above {
                Some(above) => floor_height(above, centre).unwrap_or(0.),
                None => bottom + STOREY,
            };
            let block = WallShadeBlock {
                origin: origin.map(|v| v as u32),
                size: [part.details[2].size[0], WALL_ROWS as u32],
                start: [part.start[0], part.start[2]],
                end: [end[0], end[2]],
                normal: [part.normal[0], part.normal[2]],
                bottom,
                height: top - bottom,
            };
            let hidden = opposite(rules, storeys, &part, (bottom, top));
            Some(OuterWall {
                part,
                block,
                hidden,
            })
        })
        .collect();
    WalledLevel {
        level: input.level,
        rows,
        walls,
    }
}

fn end(part: &WallPart) -> V3 {
    std::array::from_fn(|i| part.start[i] + part.direction[i])
}

struct Shading<'a> {
    rules: &'a ShadingRules,
    storeys: &'a [Storey],
    pieces: &'a [Piece],
    profiles: Option<&'a Profiles>,
}

/// Floor height of the cell of `input` under `point`.
fn floor_height(input: &LevelInput, point: V3) -> Option<f32> {
    let [x, z] = [point[0], point[2]].map(|v| v.floor());
    let [width, depth] = input.size;
    if x < 0. || z < 0. || x >= width as f32 || z >= depth as f32 {
        return None;
    }
    let cell = input.cells[z as usize * width as usize + x as usize];
    cell.map(|cell| cell.height)
}

fn between(a: V3, b: V3, t: f32) -> V3 {
    std::array::from_fn(|i| t * (b[i] - a[i]) + a[i])
}

impl Shading<'_> {
    fn level(&self, level: &WalledLevel) -> WallShade {
        let mut texels = vec![255; WALL_WIDTH * level.rows];
        for wall in &level.walls {
            let [x, y] = wall.block.origin.map(|v| v as usize);
            let columns = wall.block.size[0] as usize;
            for (row, shade) in self.wall(wall).chunks_exact(columns).enumerate() {
                let first = (y + row) * WALL_WIDTH + x;
                texels[first..first + columns].copy_from_slice(shade);
            }
        }
        WallShade {
            level: level.level,
            size: [WALL_WIDTH as u32, level.rows as u32],
            texels,
            blocks: level.walls.iter().map(|wall| wall.block).collect(),
        }
    }

    /// The highest points of the roofs over `point`.
    fn roofs(&self, point: V3) -> Vec<f32> {
        (self.pieces.iter())
            .filter_map(|piece| {
                let height = piece.height([point[0], point[2]], self.profiles)?;
                let storey = self.storeys.iter().find(|s| s.level == piece.level);
                // Eaves below the floor of their own level do not count.
                (height > storey.map_or(0., |storey| storey.floor)).then_some(height)
            })
            .map(|height| height - EAVE_DEPTH)
            .take(ROOFS_ABOVE)
            .collect()
    }

    /// Texels of one wall, the top row first.
    fn wall(&self, wall: &OuterWall) -> Vec<u8> {
        let OuterWall {
            part,
            block,
            hidden,
        } = wall;
        let rules = self.rules;
        let (bottom, height) = (block.bottom, block.height);
        let top = bottom + height;
        let end = end(part);
        let columns = block.size[0] as usize;
        // An attic wall far below its roof is open under the slope.
        let open = if part.layers[4] {
            let roofs = self.roofs(between(part.start, end, 0.5));
            let highest = roofs.into_iter().fold(top, f32::max);
            (1. - (highest - bottom - STOREY).max(0.) * 0.5).max(0.)
        } else {
            1.
        };
        let (ground, span) = if height > STOREY {
            (top - STOREY, STOREY)
        } else {
            (bottom, height)
        };
        let bands = hidden.len() / columns;
        let last = (WALL_ROWS - 1) as f32;
        let mut out = vec![0; columns * WALL_ROWS];
        for column in 0..columns {
            let point = between(part.start, end, (column + 1) as f32 / (columns + 1) as f32);
            let roofs = self.roofs(point);
            for row in 0..WALL_ROWS {
                let y = bottom + height - row as f32 * height / last;
                let over = (WALL_ROWS - row) as f32 / WALL_ROWS as f32 * span + ground;
                let ground = if over > rules.ground_distance {
                    0.
                } else {
                    (rules.ground_distance - over) / rules.ground_distance * rules.ground_occlusion
                };
                let roof = roofs.iter().fold(0f32, |most, roof| {
                    let away = roof - y;
                    let away = if away < 0. { away * -2. } else { away };
                    if away < rules.roof_distance {
                        most.max((1. - away / rules.roof_distance) * rules.roof_occlusion)
                    } else {
                        most
                    }
                });
                let roof = if row == WALL_ROWS - 1 {
                    roof
                } else {
                    roof * open
                };
                let up = WALL_ROWS - 1 - row;
                let band = up * (bands - 1) / WALL_ROWS;
                let next = (band + 1).min(bands - 1);
                let part = up as f32 / last * (bands - 1) as f32 - band as f32;
                let [low, high] = [band, next].map(|band| hidden[band * columns + column]);
                let opposite = low + (high - low) * part;
                out[row * columns + column] =
                    (255. - (roof + ground + opposite)).clamp(DARKEST, 255.) as u8;
            }
        }
        out
    }
}

/// How much of the sky before the wall other walls hide, of 255: a value
/// for every column of each height band, the lowest band first.
fn opposite(
    rules: &ShadingRules,
    storeys: &[Storey],
    part: &WallPart,
    (bottom, top): (f32, f32),
) -> Vec<f32> {
    let end = end(part);
    let columns = part.details[2].size[0] as usize;
    let (per_sample, rays, blur) = rules.wall_detail();
    let samples = (columns / per_sample as usize).max(1);
    let bands = rules.height_bands as usize;
    let heights: Vec<f32> = (0..bands)
        .map(|band| band as f32 * (top - bottom) / (bands - 1) as f32 + bottom)
        .collect();
    let normal = [part.normal[0], part.normal[1], part.normal[2]];
    let length = part.direction.iter().map(|v| v * v).sum::<f32>().sqrt();
    let along = part.direction.map(|v| v / length);
    let back = along.map(|v| -v);
    let turned = |to: V3, count: u32| {
        (1..count).map(move |ray| between(normal, to, ray as f32 / rays as f32))
    };
    let directions: Vec<V3> = turned(along, rays - 1).chain(turned(back, rays)).collect();
    let mut hidden = vec![0.; samples * bands];
    for sample in 0..samples {
        let point = between(part.start, end, (sample + 1) as f32 / (samples + 1) as f32);
        for direction in &directions {
            let far = std::array::from_fn(|i| point[i] + REACH * direction[i]);
            for storey in storeys {
                let Some(away) = nearest(&storey.walls, point, far) else {
                    continue;
                };
                for (band, &y) in heights.iter().enumerate() {
                    let angle = |to: f32| ((to - y).max(0.) / away).atan();
                    let share = (angle(storey.floor + STOREY) - angle(storey.floor))
                        * std::f32::consts::FRAC_2_PI;
                    hidden[band * samples + sample] += share.clamp(0., 1.);
                }
            }
        }
    }
    let scale = 255. / directions.len() as f32;
    let width = (blur / per_sample).max(1) as usize;
    let mut out = Vec::with_capacity(columns * bands);
    for band in hidden.chunks_exact(samples) {
        let blurred = |sample: usize| {
            let near = (0..width).map(|i| {
                let at = (sample + i).saturating_sub(width / 2).min(samples - 1);
                band[at]
            });
            near.sum::<f32>() / width as f32 * scale
        };
        let blurred: Vec<f32> = (0..samples).map(blurred).collect();
        out.extend((0..columns).map(|column| {
            let at = column as f32 / per_sample as f32;
            let sample = (at as usize).min(samples - 1);
            let next = (sample + 1).min(samples - 1);
            blurred[sample] + (blurred[next] - blurred[sample]) * at.fract()
        }));
    }
    out
}

/// Distance along the ground from `from` to the first wall before `to`.
fn nearest(walls: &[WallOccluder], from: V3, to: V3) -> Option<f32> {
    let reach = (to[0] - from[0]).hypot(to[2] - from[2]);
    (walls.iter())
        .filter_map(|wall| wall.crossing(from, to))
        .map(|share| share * reach)
        .filter(|&away| away > 0.)
        .min_by(f32::total_cmp)
}

/// Puts walls of the given widths into rows of a map and returns their first
/// texels and the height of the map.
fn place(widths: impl Iterator<Item = usize>) -> (Vec<Option<[usize; 2]>>, usize) {
    let mut free = Vec::new();
    let origins = widths
        .map(|width| {
            if width > WALL_WIDTH {
                return None;
            }
            let row = match free.iter().position(|&used| used + width <= WALL_WIDTH) {
                Some(row) => row,
                None if (free.len() + 1) * WALL_ROWS <= WALL_HEIGHT => {
                    free.push(0);
                    free.len() - 1
                }
                None => return None,
            };
            let x = free[row];
            free[row] += width;
            Some([x, row * WALL_ROWS])
        })
        .collect();
    let height = (free.len() * WALL_ROWS).next_power_of_two().max(32);
    (origins, height)
}

#[cfg(test)]
mod tests;
