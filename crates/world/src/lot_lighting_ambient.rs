//! Room ambient colour, the room brightness scale and the directional
//! light maps of an active lot solver.
//!
//! See `docs/scriptcore/World.md`, «Окружающий свет комнаты» and
//! «Направленные карты освещения».

use crate::lot_lighting::{
    pack_argb, sum_lights, FloorTile, LightShape, RoomLight, Sample, WallPart, V3,
};

/// Ambient base colour of an ordinary lot ("BradyBunchBlue").
pub const AMBIENT_BASE: V3 = [0.15, 0.15, 0.3];
/// Ambient base colour of a lot with dark lot rendering switched on.
pub const DARK_LOT_BASE: V3 = [0.01, 0.01, 0.01];
/// Share of the base colour a lit room keeps at least ("Minimum Brightness").
pub const MINIMUM_BRIGHTNESS: f32 = 0.35;
/// Scale of the summed brightness before compression ("Summation Scale").
pub const SUMMATION_SCALE: f32 = 0.1;
/// Exponent of the brightness compression ("Variation Tolerance").
pub const VARIATION_TOLERANCE: f32 = 0.75;
/// Weight of the brightest sample in the room scale ("Multi-Light Rescale Strength").
pub const RESCALE_STRENGTH: f32 = 0.2;
/// Brightness factor of rooms under fog of exploration.
pub const FOG_BRIGHTNESS: f32 = 0.015;
/// Below this channel sum the ambient is the bare minimum colour.
pub const AMBIENT_DARK: f32 = 0.0005;
/// Upper bound of each channel of the shaded ambient colour.
pub const AMBIENT_LIMIT: f32 = 0.35;
/// Upper bound of each channel of the second (probe) ambient colour.
pub const PROBE_AMBIENT_LIMIT: f32 = 0.5;
/// Weight of one cell of wall length in the room average.
pub const WALL_WEIGHT: f32 = 3.0;
/// Height of the upper ambient sample above the floor.
pub const AMBIENT_UPPER: f32 = 4.0;
/// Sun colour scale of window lights ("Sun Scale").
pub const SUN_SCALE: f32 = 64.0;
/// Scale of a window's nominal intensity ("Window Rescale Cheat").
pub const WINDOW_RESCALE: f32 = 0.1;
/// Nominal intensity of a rectangle window without a sun shaft.
pub const SHAFTLESS_WINDOW: f32 = 3.0;
/// Smallest sun shaft that counts as one.
pub const SHAFT_MIN: f32 = 0.0001;
/// Height of the floor solver base before any tile is seen.
pub const BASE_HEIGHT_START: f32 = 100_000.0;

/// Light terms the ambient and the directional maps need beyond the
/// sample colour.
///
/// The impl for [`RoomLight`] below is the only place that reads light
/// internals here; it is meant to be replaced by methods of the light
/// model itself.
pub trait RoomLightTerms {
    /// Nominal intensity of the light, used by the room brightness scale.
    fn nominal(&self) -> f32;
    /// Colour of the light at `q` without a surface normal, as the
    /// directional maps take it (four lanes; `w` is unused).
    fn basis_color(&self, q: V3) -> [f32; 4];
}

// ---- placeholder light terms: replace with the light model's methods ----
impl RoomLightTerms for RoomLight {
    fn nominal(&self) -> f32 {
        let third = 1.0 / 3.0_f32;
        let hsum = |c: V3| (c[2] + c[1]) + c[0];
        let window = |sun: V3| {
            let c = [sun[0] * SUN_SCALE, sun[1] * SUN_SCALE, sun[2] * SUN_SCALE];
            hsum(c) * third * WINDOW_RESCALE
        };
        match self.shape {
            LightShape::Tube(_) | LightShape::Area(_) => 1.0,
            LightShape::Window(w, _) if w.circle => window(w.sun.color),
            LightShape::Window(w, _) => {
                if w.shaft > SHAFT_MIN {
                    window(w.sun.color)
                } else {
                    SHAFTLESS_WINDOW
                }
            }
            LightShape::BareBulb | LightShape::Spot(_) | LightShape::ShadedLamp(_) => {
                let l = self.light;
                let s = crate::lot_lighting::LIGHT_SCALE * (l.intensity * l.gain);
                let s = s.min(crate::lot_lighting::LIGHT_LIMIT);
                hsum(l.color) * third * s
            }
        }
    }

    fn basis_color(&self, _q: V3) -> [f32; 4] {
        // The normal-free colour of each light kind is not modelled yet.
        [0.0; 4]
    }
}
// ---- end of placeholder light terms ----

fn hsum(c: V3) -> f32 {
    (c[2] + c[1]) + c[0]
}

fn mul(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// `max(v, 0)` that turns NaN into 0, then `min(·, hi)`.
fn clamp_channel(v: f32, hi: f32) -> f32 {
    let v = if v > 0.0 { v } else { 0.0 };
    if v < hi {
        v
    } else {
        hi
    }
}

/// `((x·r0 + r3) + y·r1) + z·r2`.
fn transform(m: [V3; 4], p: V3) -> V3 {
    let add = |a: V3, b: V3| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
    add(
        add(add(mul(m[0], p[0]), m[3]), mul(m[1], p[1])),
        mul(m[2], p[2]),
    )
}

/// Ambient result of one room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoomAmbient {
    /// Ambient colour of the lightmaps and the interior object constant.
    pub color: V3,
    /// Second ambient colour, read by object and Sim probes.
    pub probe: V3,
    /// Brightness scale of the room's light sums.
    pub scale: f32,
}

/// What the ambient of a room depends on besides its lights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AmbientRoom {
    /// The room is under fog of exploration.
    pub foggy: bool,
    /// The lot renders dark.
    pub dark_lot: bool,
    /// Light threshold of the detail being solved.
    pub threshold: f32,
}

impl AmbientRoom {
    fn base(self) -> V3 {
        if self.dark_lot {
            DARK_LOT_BASE
        } else {
            AMBIENT_BASE
        }
    }
}

/// Raises `v` to at least the minimum brightness, optionally after the
/// brightness compression. A nearly black `v` becomes the minimum colour.
pub fn lift_ambient(v: V3, base: V3, compress: bool) -> V3 {
    let floor = mul(base, MINIMUM_BRIGHTNESS);
    let l = hsum(v);
    if AMBIENT_DARK > l {
        return floor;
    }
    let mut v = v;
    if compress {
        let k = SUMMATION_SCALE * l;
        let s = (f64::from(k).powf(f64::from(VARIATION_TOLERANCE)) / f64::from(l)) as f32;
        v = mul(v, s);
    }
    let (lv, lb) = (hsum(v), hsum(floor));
    if lb > lv {
        let d = lb - lv;
        v = [
            d * floor[0] + v[0],
            d * floor[1] + v[1],
            d * floor[2] + v[2],
        ];
    }
    v
}

/// The room brightness scale from the lights' nominal intensities and the
/// per-channel maximum of the ambient samples.
pub fn room_scale(nominal: impl IntoIterator<Item = f32>, brightest: V3, foggy: bool) -> f32 {
    let mut m = 0.0_f32;
    let mut any = false;
    for i in nominal {
        any = true;
        if (m - i).is_sign_negative() {
            m = i;
        }
    }
    if !any {
        return 1.0;
    }
    let s = hsum(mul(brightest, RESCALE_STRENGTH));
    let m = if (m - s).is_sign_negative() { s } else { m };
    let scale = if 1.0 > m {
        1.0 / m
    } else if m > 3.0 {
        3.0 / m
    } else {
        1.0
    };
    if foggy {
        FOG_BRIGHTNESS * scale
    } else {
        scale
    }
}

/// A solver cell as the ambient samples read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AmbientCell {
    /// Lot cell.
    pub at: [u32; 2],
    /// Floor height.
    pub height: f32,
    /// Triangles of the cell that belong to the room, 1 to 4.
    pub triangles: u32,
}

/// Ambient colour and scale of a room that is not sunny. `cells` are the
/// room's cells at every second column and row of its frame, columns
/// outer; `parts` its wall parts; `m` the solver matrix.
pub fn room_ambient<L: RoomLightTerms>(
    room: AmbientRoom,
    lights: &[L],
    color: impl Fn(&L, &Sample) -> V3,
    cells: impl IntoIterator<Item = AmbientCell>,
    parts: &[WallPart],
    m: [V3; 4],
) -> RoomAmbient {
    let base = room.base();
    if lights.is_empty() {
        let k = if room.foggy { FOG_BRIGHTNESS } else { 1.0 };
        let c = mul(base, k);
        return RoomAmbient {
            color: c,
            probe: c,
            scale: 1.0,
        };
    }
    let mut sum = [0.0_f32; 3];
    let mut brightest = [0.0_f32; 3];
    let mut weight = 0.0_f32;
    for cell in cells {
        if cell.triangles == 0 {
            continue;
        }
        weight += cell.triangles as f32 * 0.25;
        let [tx, tz] = cell.at.map(|v| v as f32);
        for (lift, ny) in [(0.0, 1.0), (AMBIENT_UPPER, -1.0)] {
            let y = if lift == 0.0 {
                cell.height
            } else {
                cell.height + lift
            };
            let sample = Sample {
                position: transform(m, [tx, y, tz]),
                normal: [0.0, ny, 0.0, 0.0],
                texel: [0, 0],
            };
            let r = sum_lights(
                lights.iter().map(|l| color(l, &sample)),
                room.threshold,
                |_| Some(1.0),
            );
            for i in 0..3 {
                sum[i] += r[i];
                brightest[i] = if brightest[i] > r[i] {
                    brightest[i]
                } else {
                    r[i]
                };
            }
        }
    }
    // The wall weights are whole and quarter numbers: a wider sum gives
    // the same total.
    let mut total = f64::from(weight);
    for part in parts {
        total += f64::from(part.rows as f32) * f64::from(WALL_WEIGHT);
    }
    let total = total as f32;
    let scale = room_scale(lights.iter().map(L::nominal), brightest, room.foggy);
    let avg = [
        (sum[0] / total) * scale,
        (sum[1] / total) * scale,
        (sum[2] / total) * scale,
    ];
    let shaded = lift_ambient(avg, base, true).map(|v| clamp_channel(v, AMBIENT_LIMIT));
    let probe = lift_ambient(avg, base, false).map(|v| clamp_channel(v, PROBE_AMBIENT_LIMIT));
    let k = if room.foggy { FOG_BRIGHTNESS } else { 1.0 };
    RoomAmbient {
        color: mul(shaded, k),
        probe: mul(probe, k),
        scale,
    }
}

/// Side of a directional light map in texels, one texel per lot cell.
pub const BASIS_SIZE: usize = 64;
/// Height of the directional map samples above the floor.
pub const BASIS_LIFT: f32 = 0.5;
/// Weight sums at most this far from zero drop the light.
pub const BASIS_EPSILON: f32 = 1.192_092_9e-7;
const BASIS_SIDE: f32 = 0.894_427_2;
const BASIS_UP: f32 = 0.447_213_6;
/// The four world axes of the directional maps: towards +X, −X, +Z and
/// −Z, each tilted up.
pub const BASIS_AXES: [V3; 4] = [
    [BASIS_SIDE, BASIS_UP, 0.0],
    [-BASIS_SIDE, BASIS_UP, 0.0],
    [0.0, BASIS_UP, BASIS_SIDE],
    [0.0, BASIS_UP, -BASIS_SIDE],
];

/// Four directional light maps of a solver.
pub type BasisMaps = [Vec<u32>; 4];

/// New, cleared maps.
pub fn basis_maps() -> BasisMaps {
    std::array::from_fn(|_| vec![0; BASIS_SIZE * BASIS_SIZE])
}

/// Two Newton steps on an inverse square root.
fn rsqrt2(x: f32) -> f32 {
    let mut r = 1.0 / x.sqrt();
    for _ in 0..2 {
        r += (1.0 - r * r * x) * (0.5 * r);
    }
    r
}

/// Weights of a unit direction on the four axes, each clamped to `[0, 1]`,
/// and their sum.
pub fn basis_weights(dir: V3) -> ([f32; 4], f32) {
    let mut w = [0.0; 4];
    let mut sum = 0.0_f32;
    for (k, axis) in BASIS_AXES.iter().enumerate() {
        let t = (axis[2] * dir[2] + axis[1] * dir[1]) + axis[0] * dir[0];
        let t = if (-0.0 - t).is_sign_negative() {
            t
        } else {
            0.0
        };
        let t = if (1.0 - t).is_sign_negative() { 1.0 } else { t };
        w[k] = t;
        sum += t;
    }
    (w, sum)
}

/// The four map colours at `q`: each light's colour split over the axes
/// by the share of its direction.
pub fn basis_sample<L: RoomLightTerms>(
    lights: &[L],
    origin: impl Fn(&L) -> V3,
    q: V3,
) -> [[f32; 4]; 4] {
    let mut acc = [[0.0_f32; 4]; 4];
    for light in lights {
        let c = light.basis_color(q);
        let p = origin(light);
        let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
        let d2 = (d[2] * d[2] + d[1] * d[1]) + d[0] * d[0];
        let dir = mul(d, rsqrt2(d2));
        let (w, sum) = basis_weights(dir);
        if (-BASIS_EPSILON..=BASIS_EPSILON).contains(&sum) {
            continue;
        }
        for k in 0..4 {
            for ch in 0..4 {
                acc[k][ch] += (w[k] * c[ch]) / sum;
            }
        }
    }
    acc
}

/// Writes the directional texels of one room cell `[x, z]` at floor
/// height `height`. Cells outside the 64 × 64 maps are skipped.
pub fn write_basis_cell<L: RoomLightTerms>(
    maps: &mut BasisMaps,
    lights: &[L],
    origin: impl Fn(&L) -> V3,
    [x, z]: [u32; 2],
    height: f32,
    m: [V3; 4],
) {
    if x as usize >= BASIS_SIZE || z as usize >= BASIS_SIZE {
        return;
    }
    let tile = FloorTile {
        origin: [x as i32, z as i32],
        nudge_main: [0.0; 2],
        nudge_anti: [0.0; 2],
        texels: 1,
        normal: [0.0, 1.0, 0.0],
        matrix: [m[0], m[1], m[2]],
        translation: m[3],
        start: [x as f32, height, z as f32],
    };
    let Some(sample) = tile.samples().into_iter().next() else {
        return;
    };
    let p = sample.position;
    let q = [p[0], p[1] + BASIS_LIFT, p[2]];
    let acc = basis_sample(lights, origin, q);
    let texel = z as usize * BASIS_SIZE + x as usize;
    for (map, c) in maps.iter_mut().zip(acc) {
        let c = [
            clamp_channel(c[0], 1.0),
            clamp_channel(c[1], 1.0),
            clamp_channel(c[2], 1.0),
            1.0,
        ];
        map[texel] = pack_argb(c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed {
        nominal: f32,
        color: [f32; 4],
        at: V3,
    }

    impl RoomLightTerms for Fixed {
        fn nominal(&self) -> f32 {
            self.nominal
        }
        fn basis_color(&self, _q: V3) -> [f32; 4] {
            self.color
        }
    }

    fn identity() -> [V3; 4] {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]]
    }

    fn room() -> AmbientRoom {
        AmbientRoom {
            foggy: false,
            dark_lot: false,
            threshold: 0.0,
        }
    }

    #[test]
    fn rooms_without_lights_take_the_base_colour() {
        let none: [Fixed; 0] = [];
        let a = room_ambient(room(), &none, |_, _| [0.0; 3], [], &[], identity());
        assert_eq!(a.color, AMBIENT_BASE);
        assert_eq!(a.probe, AMBIENT_BASE);
        assert_eq!(a.scale, 1.0);
        let foggy = AmbientRoom {
            foggy: true,
            ..room()
        };
        let a = room_ambient(foggy, &none, |_, _| [0.0; 3], [], &[], identity());
        assert_eq!(a.color, mul(AMBIENT_BASE, FOG_BRIGHTNESS));
        assert_eq!(a.scale, 1.0);
        let dark = AmbientRoom {
            dark_lot: true,
            ..room()
        };
        let a = room_ambient(dark, &none, |_, _| [0.0; 3], [], &[], identity());
        assert_eq!(a.color, DARK_LOT_BASE);
    }

    #[test]
    fn dark_sums_become_the_minimum_and_bright_ones_are_compressed() {
        let floor = mul(AMBIENT_BASE, MINIMUM_BRIGHTNESS);
        assert_eq!(lift_ambient([0.0001; 3], AMBIENT_BASE, true), floor);
        // A dim colour is raised to the minimum brightness.
        let dim = lift_ambient([0.01, 0.0, 0.0], AMBIENT_BASE, false);
        let d = hsum(floor) - 0.01;
        assert_eq!(dim, [d * floor[0] + 0.01, d * floor[1], d * floor[2]]);
        // A bright colour is compressed: l → (0.1·l)^0.75.
        let v = lift_ambient([3.0; 3], AMBIENT_BASE, true);
        let expected = (0.9_f64.powf(0.75) / 9.0) as f32 * 3.0;
        assert!((v[0] - expected).abs() < 1e-6);
        assert!(v[0] < 3.0);
    }

    #[test]
    fn lit_rooms_clamp_their_ambient() {
        let lights = [Fixed {
            nominal: 1.0,
            color: [0.0; 4],
            at: [0.0; 3],
        }];
        let cells = [AmbientCell {
            at: [0, 0],
            height: 0.0,
            triangles: 4,
        }];
        let a = room_ambient(room(), &lights, |_, _| [40.0; 3], cells, &[], identity());
        // Sum 80 per channel over weight 1; the brightest sample 40 makes
        // the scale 3 / 24.
        assert_eq!(a.scale, 3.0 / 24.0);
        assert!(a.color.iter().all(|&c| c <= AMBIENT_LIMIT && c > 0.0));
        assert!(a.probe.iter().all(|&c| c == PROBE_AMBIENT_LIMIT));
    }

    #[test]
    fn the_room_scale_keeps_the_strongest_light_between_one_and_three() {
        assert_eq!(room_scale([], [9.0; 3], false), 1.0);
        assert_eq!(room_scale([0.5], [0.0; 3], false), 2.0);
        assert_eq!(room_scale([0.5, 2.0], [0.0; 3], false), 1.0);
        assert_eq!(room_scale([6.0], [0.0; 3], false), 0.5);
        assert_eq!(room_scale([0.5], [10.0, 0.0, 0.0], false), 1.0);
        assert_eq!(room_scale([0.5], [20.0, 0.0, 0.0], false), 0.75);
        assert_eq!(room_scale([0.5], [0.0; 3], true), FOG_BRIGHTNESS * 2.0);
    }

    #[test]
    fn basis_weights_share_a_light_between_the_tilted_axes() {
        let (w, sum) = basis_weights([1.0, 0.0, 0.0]);
        assert_eq!(w[1], 0.0);
        assert_eq!(w[0], BASIS_SIDE);
        assert_eq!(sum, w[0]);
        let (w, sum) = basis_weights([0.0, 1.0, 0.0]);
        assert!(w.iter().all(|&v| v == BASIS_UP));
        assert_eq!(sum, ((BASIS_UP + BASIS_UP) + BASIS_UP) + BASIS_UP);
        let (_, sum) = basis_weights([0.0, -1.0, 0.0]);
        assert_eq!(sum, 0.0);
    }

    #[test]
    fn basis_cells_split_each_light_and_lights_below_drop_out() {
        let lights = [
            Fixed {
                nominal: 1.0,
                color: [0.4, 0.2, 0.0, 0.0],
                at: [10.0, 0.5, 0.5],
            },
            Fixed {
                nominal: 1.0,
                color: [1.0; 4],
                at: [0.5, -10.0, 0.5],
            },
        ];
        let mut maps = basis_maps();
        write_basis_cell(&mut maps, &lights, |l| l.at, [0, 0], 0.0, identity());
        assert_eq!(maps[0][0], pack_argb([0.4, 0.2, 0.0, 1.0]));
        assert_eq!(maps[1][0], 0xFF00_0000);
        let none: [Fixed; 0] = [];
        write_basis_cell(&mut maps, &none, |l| l.at, [3, 2], 0.0, identity());
        assert_eq!(maps[2][2 * BASIS_SIZE + 3], 0xFF00_0000);
        write_basis_cell(&mut maps, &none, |l| l.at, [64, 0], 0.0, identity());
    }
}
