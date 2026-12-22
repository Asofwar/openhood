//! Rain puddles on a lot: quarter-tile parts that are outdoors, open to the
//! sky and level enough hold a puddle where a tiling noise map, scaled by
//! the weather's wetness, is strong enough.

#![cfg_attr(not(native_stubs), allow(dead_code))]

/// Key of the puddle noise map: a 512×512 one-channel texture.
pub(crate) const NOISE_TYPE: u32 = 0x00B2_D882;
pub(crate) const NOISE_GROUP: u32 = 0x7800_0000;
pub(crate) const NOISE_INSTANCE: u64 = 0x9652_E622_F5A6_2598;
/// Metres one repeat of the noise map covers.
const NOISE_PERIOD: f32 = 256.;
/// The lowest wetness, and the lowest noise × wetness share, of a puddle.
pub(crate) const THRESHOLD: f32 = 0.1;
/// Largest floor height difference between the corners of a ground tile
/// that still holds a puddle.
pub(crate) const LEVEL_TOLERANCE: f64 = 0.05;
/// A part centre lies this far from the tile centre towards its edge.
const PART_OFFSET: f32 = 1. / 3.;

/// The puddle noise map, tiling every 256 m.
#[derive(Clone, Debug)]
pub(crate) struct Noise {
    size: usize,
    texels: Vec<u8>,
}

impl Noise {
    /// A square one-channel map; `None` when the size does not match.
    pub(crate) fn new(size: usize, texels: Vec<u8>) -> Option<Self> {
        (size > 0 && texels.len() == size * size).then_some(Self { size, texels })
    }

    /// The map's value 0..255 at a world point: columns follow x, rows z,
    /// filtered bilinearly between texel centres and wrapping at the edges.
    pub(crate) fn sample(&self, x: f32, z: f32) -> f32 {
        let size = self.size as f32;
        let axis = |coordinate: f32| {
            let a = (coordinate / NOISE_PERIOD).rem_euclid(1.) * size - 0.5;
            let base = a.floor();
            let first = (base as i64).rem_euclid(self.size as i64) as usize;
            (first, (first + 1) % self.size, a - base)
        };
        let (c0, c1, fx) = axis(x);
        let (r0, r1, fz) = axis(z);
        let at = |row: usize, column: usize| f32::from(self.texels[row * self.size + column]);
        let top = at(r0, c0) + (at(r0, c1) - at(r0, c0)) * fx;
        let bottom = at(r1, c0) + (at(r1, c1) - at(r1, c0)) * fx;
        top + (bottom - top) * fz
    }
}

/// Quarter of a tile cut by its diagonals: 1 towards -z, 2 towards +x,
/// 4 towards +z, 8 towards -x.
pub(crate) fn sector([fx, fz]: [f32; 2]) -> u8 {
    match (fx > fz, fx + fz < 1.) {
        (true, true) => 1,
        (true, false) => 2,
        (false, false) => 4,
        (false, true) => 8,
    }
}

/// Lot-local centre of a quarter tile.
pub(crate) fn part_centre([x, z]: [i32; 2], sector: u8) -> [f32; 2] {
    let [cx, cz] = [x as f32 + 0.5, z as f32 + 0.5];
    match sector {
        1 => [cx, cz - PART_OFFSET],
        2 => [cx + PART_OFFSET, cz],
        4 => [cx, cz + PART_OFFSET],
        _ => [cx - PART_OFFSET, cz],
    }
}

/// One quarter tile of a lot level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Part {
    pub(crate) level: i32,
    pub(crate) tile: [i32; 2],
    pub(crate) sector: u8,
}

impl Part {
    /// Both ends of the outer edge.
    pub(crate) fn edge(self) -> [[i32; 2]; 2] {
        let [x, z] = self.tile;
        match self.sector {
            1 => [[x, z], [x + 1, z]],
            2 => [[x + 1, z], [x + 1, z + 1]],
            4 => [[x, z + 1], [x + 1, z + 1]],
            _ => [[x, z], [x, z + 1]],
        }
    }

    /// Both ends of the outer edge and the centre of the tile.
    fn nodes(self) -> [Node; 3] {
        let [a, b] = self.edge();
        let [x, z] = self.tile;
        [a.map(|v| 2 * v), b.map(|v| 2 * v), [2 * x + 1, 2 * z + 1]]
    }

    /// Floor queries cross the lot boundary with signed byte coordinates.
    pub(crate) fn at(xz: [f32; 2], level: i32) -> Self {
        Self {
            level,
            tile: xz.map(|v| i32::from(v.floor() as i32 as i8)),
            sector: crate::route_search::height::foundation::sector_mask(xz.map(|v| v - v.floor())),
        }
    }
}

/// The lot as the puddles read it.
pub(crate) trait PuddleLot {
    /// Tiles along x and z.
    fn dimensions(&self) -> [u32; 2];
    /// Highest level with floors.
    fn top_level(&self) -> i32;
    /// Floor height (lot-local) of a level at a lot-local point.
    fn floor(&self, level: i32, point: [f32; 2]) -> Option<f64>;
    /// World position of a lot-local point at a lot-local height.
    fn world(&self, point: [f32; 2], height: f64) -> [f32; 3];
    /// The part is open to the sky.
    fn open_to_sky(&self, part: Part) -> bool;
    /// A roof or a floor above keeps the part's own floor dry.
    fn sheltered(&self, part: Part) -> bool;
    /// A floor covers the part (levels above the ground).
    fn has_floor(&self, part: Part) -> bool;
    /// Room number of the part in the outdoor room definition.
    fn room(&self, part: Part) -> Option<i16>;
    /// Positions where the sea rises above them hold no puddle.
    fn cut_by_sea(&self) -> bool;
    fn sea_level(&self) -> Option<f32>;
}

/// A lattice node in half tiles: a tile corner is even, a centre is odd.
type Node = [i32; 2];

pub(crate) fn sheltered_parts(lot: &impl PuddleLot) -> impl Iterator<Item = Part> + '_ {
    let [width, depth] = lot.dimensions().map(|n| n as i32);
    (0..=lot.top_level())
        .flat_map(move |level| (0..width).map(move |x| (level, x)))
        .flat_map(move |(level, x)| (0..depth).map(move |z| (level, [x, z])))
        .flat_map(|(level, tile)| {
            [1, 2, 4, 8].map(|sector| Part {
                level,
                tile,
                sector,
            })
        })
        .filter(|&part| lot.sheltered(part))
}

/// The puddles that touch a shelter. At full wetness a puddle spreads over
/// the neighbouring corners and centres of tiles, and one sheltered quarter
/// at any of them dries up the whole of it.
#[derive(Debug, Default)]
pub(crate) struct Drained(std::collections::HashSet<(i32, Node)>);

impl Drained {
    pub(crate) fn new(lot: &impl PuddleLot, noise: &Noise) -> Self {
        let [width, depth] = lot.dimensions().map(|n| n as i32);
        let mut seen = std::collections::HashSet::new();
        let mut drained = std::collections::HashSet::new();
        let mut open: Vec<(i32, Node)> = sheltered_parts(lot)
            .flat_map(|part| part.nodes().map(|node| (part.level, node)))
            .collect();
        while let Some((level, node)) = open.pop() {
            let [x, z] = node;
            if !(0..=2 * width).contains(&x)
                || !(0..=2 * depth).contains(&z)
                || !seen.insert((level, node))
                || !wet_node(lot, noise, level, node)
            {
                continue;
            }
            drained.insert((level, node));
            for [dx, dz] in [[2, 0], [0, 2], [1, 1], [1, -1]] {
                open.extend([[x + dx, z + dz], [x - dx, z - dz]].map(|node| (level, node)));
            }
        }
        Self(drained)
    }

    #[cfg(test)]
    pub(crate) fn nodes(&self) -> usize {
        self.0.len()
    }

    fn holds(&self, part: Part) -> bool {
        part.nodes()
            .into_iter()
            .any(|node| self.0.contains(&(part.level, node)))
    }
}

/// The quarter tiles that may hold a puddle: those with an end of the outer
/// edge on a lattice vertex whose noise, taken at the ground floor, could
/// reach the threshold at full wetness; then on every level the parts
/// that are open to the sky, outside the drained puddles, floored above the
/// ground, in room 0, and on the ground over a level tile.
pub(crate) fn admissible_parts(
    lot: &impl PuddleLot,
    noise: &Noise,
    drained: &Drained,
) -> Vec<Part> {
    let [width, depth] = lot.dimensions();
    let mut candidates = std::collections::BTreeSet::new();
    for x in 0..=width as i32 {
        for z in 0..=depth as i32 {
            if !wet_vertex(lot, noise, [x, z]) {
                continue;
            }
            for (dx, dz, sector) in AROUND_VERTEX {
                candidates.insert((x + dx, z + dz, sector));
            }
        }
    }
    let mut parts = Vec::new();
    for level in 0..=lot.top_level() {
        for &(x, z, sector) in &candidates {
            let part = Part {
                level,
                tile: [x, z],
                sector,
            };
            if admissible(lot, drained, part) {
                parts.push(part);
            }
        }
    }
    parts
}

/// The quarters that touch a vertex with an end of their outer edge.
const AROUND_VERTEX: [(i32, i32, u8); 8] = [
    (0, 0, 1),
    (0, 0, 8),
    (-1, 0, 1),
    (-1, 0, 2),
    (-1, -1, 2),
    (-1, -1, 4),
    (0, -1, 4),
    (0, -1, 8),
];

fn wet_vertex(lot: &impl PuddleLot, noise: &Noise, vertex: [i32; 2]) -> bool {
    wet_node(lot, noise, 0, vertex.map(|v| 2 * v))
}

/// The noise at the node could reach the threshold at full wetness.
fn wet_node(lot: &impl PuddleLot, noise: &Noise, level: i32, node: Node) -> bool {
    let point = node.map(|v| v as f32 * 0.5);
    let Some(floor) = lot.floor(level, point) else {
        return false;
    };
    let world = lot.world(point, floor);
    noise.sample(world[0], world[2]) >= 255. * THRESHOLD && !below_sea(lot, world)
}

/// Test membership without building the complete set for a point query.
pub(crate) fn admits(lot: &impl PuddleLot, noise: &Noise, drained: &Drained, part: Part) -> bool {
    (0..=lot.top_level()).contains(&part.level)
        && part
            .edge()
            .into_iter()
            .any(|vertex| wet_vertex(lot, noise, vertex))
        && admissible(lot, drained, part)
}

fn below_sea(lot: &impl PuddleLot, world: [f32; 3]) -> bool {
    lot.cut_by_sea() && lot.sea_level().is_some_and(|sea| sea > world[1])
}

fn admissible(lot: &impl PuddleLot, drained: &Drained, part: Part) -> bool {
    let [width, depth] = lot.dimensions();
    let [x, z] = part.tile;
    if x < 0 || z < 0 || x >= width as i32 || z >= depth as i32 {
        return false;
    }
    if !lot.open_to_sky(part) || (part.level > 0 && !lot.has_floor(part)) {
        return false;
    }
    if lot.room(part) != Some(0) || drained.holds(part) {
        return false;
    }
    if part.level == 0 {
        let corner = |dx: i32, dz: i32| lot.floor(0, [(x + dx) as f32, (z + dz) as f32]);
        let Some(base) = corner(0, 0) else {
            return false;
        };
        let level = [(1, 0), (0, 1), (1, 1)]
            .into_iter()
            .all(|(dx, dz)| corner(dx, dz).is_some_and(|h| (h - base).abs() < LEVEL_TOLERANCE));
        if !level {
            return false;
        }
    }
    true
}

/// World positions of the puddles at wetness `wet` (clamped to 0..1):
/// the admissible parts whose centre noise × wetness reaches the
/// threshold. Empty below the wetness threshold.
pub(crate) fn puddles(
    lot: &impl PuddleLot,
    noise: &Noise,
    parts: &[Part],
    wet: f32,
) -> Vec<[f32; 3]> {
    let wet = wet.clamp(0., 1.);
    if wet < THRESHOLD {
        return Vec::new();
    }
    parts
        .iter()
        .filter_map(|part| {
            let centre = part_centre(part.tile, part.sector);
            let height = lot.floor(part.level, centre)?;
            let world = lot.world(centre, height);
            let strength = noise.sample(world[0], world[2]) * wet / 255.;
            (strength >= THRESHOLD && !below_sea(lot, world)).then_some(world)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_noise_filters_between_texel_centres_and_wraps() {
        let mut texels = vec![0; 4];
        texels[1] = 200; // row 0, column 1
        let noise = Noise::new(2, texels).unwrap();
        // Texel centres of a 2-texel map over 256 m sit at 64 m and 192 m.
        assert_eq!(noise.sample(64., 64.), 0.);
        assert_eq!(noise.sample(192., 64.), 200.);
        assert_eq!(noise.sample(128., 64.), 100.);
        // Past 192 m the filter wraps back towards column 0.
        assert_eq!(noise.sample(256. + 192., 64.), 200.);
        assert!((noise.sample(224., 64.) - 150.).abs() < 1e-3);
        assert!((noise.sample(192., 128.) - 100.).abs() < 1e-3);
        assert!(Noise::new(2, vec![0; 3]).is_none());
    }

    #[test]
    fn sectors_split_a_tile_by_its_diagonals() {
        assert_eq!(sector([0.5, 0.1]), 1);
        assert_eq!(sector([0.9, 0.5]), 2);
        assert_eq!(sector([0.5, 0.9]), 4);
        assert_eq!(sector([0.1, 0.5]), 8);
        assert_eq!(part_centre([2, 3], 1), [2.5, 3.5 - 1. / 3.]);
        assert_eq!(part_centre([2, 3], 8), [2.5 - 1. / 3., 3.5]);
    }

    struct Flat {
        size: [u32; 2],
        top: i32,
        shelter: Option<Part>,
        open: bool,
        room: i16,
        tilt: f64,
        sea: Option<f32>,
    }

    impl PuddleLot for Flat {
        fn dimensions(&self) -> [u32; 2] {
            self.size
        }
        fn top_level(&self) -> i32 {
            self.top
        }
        fn floor(&self, _: i32, [x, _]: [f32; 2]) -> Option<f64> {
            Some(f64::from(x) * self.tilt)
        }
        fn world(&self, [x, z]: [f32; 2], height: f64) -> [f32; 3] {
            [x + 10., height as f32, z + 20.]
        }
        fn open_to_sky(&self, part: Part) -> bool {
            self.open && !self.sheltered(part)
        }
        fn sheltered(&self, part: Part) -> bool {
            self.shelter == Some(part)
        }
        fn has_floor(&self, _: Part) -> bool {
            true
        }
        fn room(&self, _: Part) -> Option<i16> {
            Some(self.room)
        }
        fn cut_by_sea(&self) -> bool {
            true
        }
        fn sea_level(&self) -> Option<f32> {
            self.sea
        }
    }

    fn flat() -> Flat {
        Flat {
            size: [2, 1],
            top: 0,
            shelter: None,
            open: true,
            room: 0,
            tilt: 0.,
            sea: None,
        }
    }

    fn ground(tile: [i32; 2], sector: u8) -> Part {
        Part {
            level: 0,
            tile,
            sector,
        }
    }

    /// Noise of `value` on single corners of the lot. The centres of the
    /// tiles around a corner receive a quarter of it.
    fn spots(corners: &[[usize; 2]], value: u8) -> Noise {
        let mut texels = vec![0; 512 * 512];
        // The lot stands at (10, 20). A corner lies between four texels.
        for &[x, z] in corners {
            for [dx, dz] in [[0, 0], [1, 0], [0, 1], [1, 1]] {
                texels[(2 * (z + 20) - 1 + dz) * 512 + 2 * (x + 10) - 1 + dx] = value;
            }
        }
        Noise::new(512, texels).unwrap()
    }

    fn admissible_parts(lot: &Flat, noise: &Noise) -> Vec<Part> {
        super::admissible_parts(lot, noise, &Drained::new(lot, noise))
    }

    #[test]
    fn a_wet_corner_offers_the_eight_quarters_around_it() {
        let lot = Flat {
            size: [8, 8],
            ..flat()
        };
        let mut parts = admissible_parts(&lot, &spots(&[[4, 4]], 100));
        parts.sort();
        let mut around: Vec<_> = [
            ([4, 4], 1),
            ([4, 4], 8),
            ([3, 4], 1),
            ([3, 4], 2),
            ([3, 3], 2),
            ([3, 3], 4),
            ([4, 3], 4),
            ([4, 3], 8),
        ]
        .map(|(tile, sector)| ground(tile, sector))
        .into();
        around.sort();
        assert_eq!(parts, around);
    }

    #[test]
    fn a_puddle_that_touches_a_shelter_dries_up_whole() {
        let lot = |shelter| Flat {
            size: [12, 8],
            shelter,
            ..flat()
        };
        // Two puddles, four dry metres apart.
        let noise = spots(&[[2, 3], [3, 3], [4, 3], [9, 3]], 255);
        let all = admissible_parts(&lot(None), &noise);
        let near = |part: &Part| part.tile[0] <= 5;
        assert!(all.iter().any(near) && !all.iter().all(near));

        // The shelter meets the far end of the first puddle only.
        let left = admissible_parts(&lot(Some(ground([1, 3], 8))), &noise);
        let far: Vec<_> = all.iter().copied().filter(|p| !near(p)).collect();
        assert_eq!(left, far);

        // Beside both puddles it dries neither.
        let clear = admissible_parts(&lot(Some(ground([6, 6], 1))), &noise);
        assert_eq!(clear, all);
    }

    #[test]
    fn a_shelter_dries_the_puddles_of_its_own_level_only() {
        let noise = Noise::new(1, vec![255]).unwrap();
        let lot = Flat {
            top: 1,
            shelter: Some(Part {
                level: 1,
                ..ground([0, 0], 1)
            }),
            ..flat()
        };
        let parts = admissible_parts(&lot, &noise);
        assert_eq!(parts.len(), 8);
        assert!(parts.iter().all(|part| part.level == 0));
    }

    #[test]
    fn single_part_queries_match_the_precomputed_set() {
        for lot in [
            flat(),
            Flat {
                sea: Some(1.),
                ..flat()
            },
            Flat {
                tilt: 0.1,
                ..flat()
            },
            Flat {
                shelter: Some(ground([0, 0], 8)),
                ..flat()
            },
        ] {
            for noise in [
                Noise::new(1, vec![25]).unwrap(),
                Noise::new(1, vec![26]).unwrap(),
            ] {
                let parts = admissible_parts(&lot, &noise);
                let drained = Drained::new(&lot, &noise);
                for level in -1..=1 {
                    for x in -1..=2 {
                        for sector in [1, 2, 4, 8] {
                            let part = Part {
                                level,
                                tile: [x, 0],
                                sector,
                            };
                            assert_eq!(admits(&lot, &noise, &drained, part), parts.contains(&part));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn outdoor_level_open_tiles_hold_puddles_where_the_noise_is_strong() {
        let noise = Noise::new(1, vec![128]).unwrap();
        let parts = admissible_parts(&flat(), &noise);
        // Two tiles of four parts each.
        assert_eq!(parts.len(), 8);
        let wet = puddles(&flat(), &noise, &parts, 1.);
        assert_eq!(wet.len(), 8);
        assert!(wet.contains(&[10.5, 0., 20.5 - 1. / 3.]));
        // 128 / 255 × 0.15 is under the threshold.
        assert!(puddles(&flat(), &noise, &parts, 0.15).is_empty());
        assert!(puddles(&flat(), &noise, &parts, 0.05).is_empty());
    }

    #[test]
    fn covered_indoor_tilted_or_flooded_tiles_stay_dry() {
        let noise = Noise::new(1, vec![255]).unwrap();
        for lot in [
            Flat {
                open: false,
                ..flat()
            },
            Flat { room: 3, ..flat() },
            Flat {
                tilt: 0.1,
                ..flat()
            },
            Flat {
                sea: Some(1.),
                ..flat()
            },
        ] {
            assert!(admissible_parts(&lot, &noise).is_empty());
        }
        let faint = Noise::new(1, vec![20]).unwrap();
        assert!(admissible_parts(&flat(), &faint).is_empty());
    }
}
