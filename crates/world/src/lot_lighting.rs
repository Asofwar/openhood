//! Lot room lighting readiness as the TS3W `LotLightingManager` schedules it.
//!
//! See `docs/scriptcore/World.md`, section «Освещение комнат участка».

/// Parameters for each level of room lighting detail.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detail {
    /// Lightmap texels per lot cell side.
    pub texels_per_cell: u32,
    /// Doubles the lightmap width.
    pub double_width: bool,
    /// Second per-detail flag, enabling soft wall occlusion.
    pub second_flag: bool,
    /// Additional per-detail value retained from the lighting table.
    pub b8: u32,
    /// Base of the room light threshold.
    pub threshold_base: f32,
}

/// The three detail levels a room is solved at, coarsest first.
pub const DETAILS: [Detail; 3] = [
    Detail {
        texels_per_cell: 1,
        double_width: false,
        second_flag: false,
        b8: 1,
        threshold_base: 2.0,
    },
    Detail {
        texels_per_cell: 2,
        double_width: false,
        second_flag: false,
        b8: 1,
        threshold_base: 2.0,
    },
    Detail {
        texels_per_cell: 4,
        double_width: true,
        second_flag: true,
        b8: 2,
        threshold_base: 1.0,
    },
];

/// Occlusion flags for walls and objects, respectively. Each table
/// uses `detail + 3k` for pass `k`.
const PASS_FLAGS: [[u8; 12]; 2] = [
    [0, 1, 1, 0, 0, 1, 0, 0, 1, 0, 1, 1],
    [0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 1, 1],
];

impl Detail {
    /// The room light threshold is the base times 3/255.
    pub fn light_threshold(self) -> f32 {
        self.threshold_base * f32::from_bits(0x3C40_C0C1)
    }

    /// Lightmap size for a fixed block or a lot of the given cell dimensions.
    pub fn texture_size(self, fixed: bool, width: u32, height: u32) -> [u32; 2] {
        let wide = if self.double_width { 2 } else { 1 } * self.texels_per_cell;
        if fixed {
            [wide * 64, self.texels_per_cell * 64]
        } else {
            [
                texture_extent(wide.saturating_mul(width)),
                texture_extent(self.texels_per_cell.saturating_mul(height)),
            ]
        }
    }
}

/// Occlusion flag of pass `k` for walls (`second == false`) or objects.
pub fn pass_flag(detail: usize, k: usize, second: bool) -> bool {
    PASS_FLAGS[usize::from(second)]
        .get(detail + 3 * k)
        .is_some_and(|flag| *flag != 0)
}

/// Round up to a power of two between 16 and 2048.
pub fn texture_extent(value: u32) -> u32 {
    [16, 32, 64, 128, 256, 512, 1024]
        .into_iter()
        .find(|extent| value <= *extent)
        .unwrap_or(2048)
}

/// Whether the renderer accepts a shown level for a lot whose
/// levels run from `lowest` to `highest`.
pub fn accepts_shown_level(level: i32, lowest: i32, highest: i32) -> bool {
    level >= lowest && level <= highest.saturating_add(1)
}

/// Target lighting detail of a room.
///
/// `sunny` is the room flag `+0x18`: room 0 or a room in `mSunnyRoomIDs`.
/// Only a room of an active solver whose own class is 0 (the shown level,
/// or a sunny room from level 0 up to it) goes past detail 0, up to the
/// global detail; every other room stops at detail 0.
pub fn target_detail(level: i32, shown: i32, sunny: bool, active: bool, global: u32) -> u32 {
    if active && detail_class(level, shown, sunny) == 0 {
        global
    } else {
        0
    }
}

/// Global detail level of the game: 2, as the setting that would lower it
/// to 1 is never written.
pub const GLOBAL_DETAIL: u32 = 2;

/// The class a room falls in by its level: 2 above the shown level (and a
/// sunny room below ground), 1 an ordinary room below the shown level,
/// else 0.
fn detail_class(level: i32, shown: i32, sunny: bool) -> u32 {
    if level > shown || (sunny && level < 0) {
        2
    } else if level < shown && !sunny {
        1
    } else {
        0
    }
}

/// Whether a room lets detail stage `0x14` finish when the native readiness
/// check receives 0.
///
/// `applied` means the room has left its initial state 4 at `+0x104`.
pub fn room_ready(level: i32, shown: i32, sunny: bool, applied: bool) -> bool {
    level > shown || (sunny && level < 0) || (level < shown && !sunny) || applied
}

/// Fields used to check whether one lot level's lighting solver is ready.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Solver {
    /// `+0x81`: the solver created at least one light tile.
    pub has_tiles: bool,
    /// `+0x88`: the solved lot level.
    pub level: i32,
    /// `+0x2A4` and `+0x2FC` are both set.
    pub textures: bool,
}

impl Solver {
    /// Check the solver's tiles, textures and room readiness.
    pub fn ready(self, mut rooms_ready: impl Iterator<Item = bool>) -> bool {
        if !self.has_tiles {
            return true;
        }
        if self.level >= 0 && !self.textures {
            return false;
        }
        rooms_ready.all(|ready| ready)
    }
}

/// Distance attenuation scale in lighting settings (`+0x190`).
pub const ATTENUATION: f32 = 1.0;
/// Light value scale in lighting settings (`+0x198`).
pub const LIGHT_SCALE: f32 = 0.075;
/// Upper bound of a light's scalar value.
pub const LIGHT_LIMIT: f32 = 2.0;
/// Slope at the edge of a shaded lamp's shade.
pub const SHADE_SLOPE: f32 = 5.0;

pub(crate) type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// Dot product in the TS3W lane order `(z + y) + x`.
fn dot(a: V3, b: V3) -> f32 {
    (a[2] * b[2] + a[1] * b[1]) + a[0] * b[0]
}

/// One Newton step after `rsqrtps`. The seed here is the exact value; TS3W
/// seeds with the processor's 12-bit estimate.
fn rsqrt(x: f32, steps: u32) -> f32 {
    let mut r = 1.0 / x.sqrt();
    for _ in 0..steps {
        r += (1.0 - r * r * x) * (0.5 * r);
    }
    r
}

/// One Newton step after `rcpps`, seeded with the exact value.
fn rcp(x: f32) -> f32 {
    let a = 1.0 / x;
    a * (2.0 - x * a)
}

/// Common light fields read by the evaluate methods.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    /// World position `+0x120`.
    pub position: V3,
    /// Intensity `+0x130`.
    pub intensity: f32,
    /// First lane of `+0x10`.
    pub gain: f32,
    /// Colour `+0xE0`.
    pub color: V3,
}

impl Light {
    /// Scalar of the point lights: `intensity × gain × cos × atten × scale`,
    /// at most [`LIGHT_LIMIT`].
    fn scalar(self, cos: f32, distance_squared: f32) -> f32 {
        let atten = rcp(ATTENUATION * distance_squared);
        let value = self.intensity * self.gain * cos * atten * LIGHT_SCALE;
        if value > LIGHT_LIMIT {
            LIGHT_LIMIT
        } else {
            value
        }
    }

    /// Normalised direction from the point to the light, the squared
    /// distance and the wrapped cosine for normal `n` with wrap `wrap`.
    fn toward(self, p: V3, n: V3, wrap: f32) -> (V3, f32, f32) {
        let d = sub(self.position, p);
        let d2 = dot(d, d);
        let unit = scale(d, rsqrt(d2, 1));
        let cos = (dot(n, unit) * (1.0 - wrap) + wrap).max(0.0);
        (unit, d2, cos)
    }

    /// Evaluate a `BareBulb` at the sample.
    pub fn bare_bulb(self, p: V3, n: V3, wrap: f32) -> V3 {
        let (_, d2, cos) = self.toward(p, n, wrap);
        scale(self.color, self.scalar(cos, d2))
    }

    /// Evaluate a `Spot` using its cone term.
    pub fn spot(self, p: V3, n: V3, wrap: f32, cone: SpotCone) -> V3 {
        let (unit, d2, cos) = self.toward(p, n, wrap);
        let t = cone.edge(scale(unit, -1.0));
        scale(self.color, self.scalar(cos, d2) * t)
    }

    /// Evaluate a `ShadedLamp` using its shade term.
    pub fn shaded_lamp(self, p: V3, n: V3, wrap: f32, shade: LampShade) -> V3 {
        let (unit, d2, cos) = self.toward(p, n, wrap);
        let tint = shade.tint(scale(unit, -1.0), 1.0);
        let value = self.scalar(cos, d2);
        [
            self.color[0] * tint[0] * value,
            self.color[1] * tint[1] * value,
            self.color[2] * tint[2] * value,
        ]
    }
}

impl Light {
    /// Scalar of the tube and area lights: no cosine term.
    fn unlit_scalar(self, distance: f32) -> f32 {
        self.scalar(1.0, distance * distance)
    }

    /// Evaluate a `Tube` using the vector to the closest point on its axis.
    pub fn tube(self, p: V3, n: V3, wrap: f32, tube: TubeAxis) -> V3 {
        let (unit, value) = self.tube_nearest(p, tube);
        let cos = (dot(unit, n) * (1.0 - wrap) + wrap).max(0.0);
        scale(self.color, value * cos)
    }

    /// The tube's unit vector from its nearest point towards `p`, negated,
    /// and its scalar without a cosine term.
    fn tube_nearest(self, p: V3, tube: TubeAxis) -> (V3, f32) {
        let a = self.position;
        let e = sub(tube.end, a);
        let w = sub(p, a);
        let t = dot(e, w);
        let u = if t < 0.0 {
            w
        } else if t > tube.length * tube.length {
            sub(p, tube.end)
        } else {
            sub(w, scale(e, t / dot(e, e)))
        };
        let u2 = dot(u, u);
        let r = rsqrt(u2, 2);
        let distance = if u2 == 0.0 { 0.0 } else { r * u2 };
        (scale(u, -r), self.unlit_scalar(distance))
    }

    /// Evaluate a `RectArea` or `DiscArea` light at the sample.
    pub fn area(self, p: V3, area: AreaShape) -> V3 {
        let diff = self.area_offset(p, area);
        let d2 = dot(diff, diff);
        let value = self.unlit_scalar(d2.sqrt());
        let facing = (diff[2] * rsqrt(d2, 2)).clamp(0.0, 1.0);
        scale(self.color, value * facing)
    }

    /// Offset from the nearest point of the light's surface to `p`, in the
    /// light's axes.
    fn area_offset(self, p: V3, area: AreaShape) -> V3 {
        let v = sub(self.position, p);
        let q = [dot(area.x, v), dot(area.y, v), dot(area.normal, v)];
        let c = match area.extent {
            AreaExtent::Rect { half } => [
                q[0].max(-half[0]).min(half[0]),
                q[1].max(-half[1]).min(half[1]),
                0.0,
            ],
            AreaExtent::Disc {
                radius_squared,
                radius,
            } => {
                let c = [q[0], q[1], 0.0];
                let s = dot(c, c);
                if s > radius_squared {
                    scale(c, rcp(s.sqrt()) * radius)
                } else {
                    c
                }
            }
        };
        sub(q, c)
    }
}

/// `Tube` segment fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TubeAxis {
    /// Second end `+0x170`; the first is the light position.
    pub end: V3,
    /// `+0x1A0`, the length the projection is compared with.
    pub length: f32,
}

/// Area light frame `+0x170`, `+0x190`, `+0x180`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AreaShape {
    /// First in-plane axis `+0x170`.
    pub x: V3,
    /// Second in-plane axis `+0x190`.
    pub y: V3,
    /// Facing axis `+0x180`.
    pub normal: V3,
    /// Rectangle or disc extent.
    pub extent: AreaExtent,
}

/// Area light extent from `+0x1A0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AreaExtent {
    /// Half sizes `+0x1A0`, `+0x1A4`.
    Rect {
        /// Half width and half height.
        half: [f32; 2],
    },
    /// Squared radius `+0x1A0` and radius `+0x1A4`.
    Disc {
        /// Squared radius.
        radius_squared: f32,
        /// Radius.
        radius: f32,
    },
}

/// Window depth softening in lighting settings (`+0x1B0`).
pub const WINDOW_SOFTEN: f32 = 1.0;
/// Window sky light scale in lighting settings (`+0x1B8`).
pub const WINDOW_SKY_SCALE: f32 = 5.0;
/// Window sky light range in lighting settings (`+0x1C0`).
pub const WINDOW_RANGE: f32 = 15.0;
/// Sky factor with the sun hidden in lighting settings (`+0x1D0`).
pub const WINDOW_SKY_HIDDEN_SUN: f32 = 1.5;
/// Sky factor with the sun visible in lighting settings (`+0x1D8`).
pub const WINDOW_SKY_VISIBLE_SUN: f32 = 1.0;
/// Sun shaft scale in lighting settings (`+0x1E0`).
pub const SUN_SHAFT_SCALE: f32 = 64.0;
/// Ground colour under a window in lighting settings (`+0x1F0`).
pub const WINDOW_GROUND: V3 = [0.2, 0.25, 0.2];
/// Sky colour saturation in lighting settings (`+0x218`).
pub const WINDOW_SATURATION: f32 = 0.5;

/// Two Newton steps after `rcpps`, seeded with the exact value.
fn rcp2(x: f32) -> f32 {
    let a = rcp(x);
    a * (2.0 - x * a)
}

/// A rectangle window light (`RectWindow`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// World position `+0x120`.
    pub position: V3,
    /// Window axes `+0x190`, `+0x1B0` and the normal `+0x1A0`.
    pub axes: [V3; 3],
    /// Half sizes `+0x210`.
    pub half: [f32; 2],
    /// Area `+0x208`.
    pub area: f32,
    /// Sun shaft brightness `+0x220`.
    pub shaft: f32,
    /// Colour taken from the neighbouring room, `+0x150`.
    pub color: V3,
    /// First lane of `+0x10`.
    pub gain: f32,
    /// `+0x100 & 0x20`: the window emits light.
    pub enabled: bool,
    /// `CircleWindow` instead of `RectWindow`.
    pub circle: bool,
    /// Sun state computed for this window.
    pub sun: WindowSun,
}

/// Sunlight and sky inputs prepared for a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowSun {
    /// Window transmission before multiplication by the current sky and sun.
    pub tint: V3,
    /// `+0x180`: sun direction in window axes, negated and scaled by 8.
    pub frame: V3,
    /// `+0x1D0`: world sun direction.
    pub direction: V3,
    /// `+0x1F0`: sun colour times the window tint.
    pub color: V3,
    /// `+0x1E0`: sky colour times the window tint.
    pub sky: V3,
    /// `+0x200`: the sun is above the window plane.
    pub visible: bool,
}

impl WindowSun {
    /// Compute the sun state for a rectangular or circular (`circle`) window
    /// from the sun direction and colour, the window axes, tint `+0x1C0`
    /// and sky colours for keys 3 and 2 (`None` without `WorldManager`).
    pub fn new(
        axes: [V3; 3],
        direction: V3,
        color: V3,
        tint: V3,
        sky: Option<[V3; 2]>,
        circle: bool,
    ) -> Self {
        let frame = [
            dot(axes[0], direction),
            dot(axes[1], direction),
            dot(axes[2], direction),
        ];
        let above = frame[2] >= 0.0;
        let mul = |a: V3, b: V3| [a[0] * b[0], a[1] * b[1], a[2] * b[2]];
        let sky = match sky {
            Some([day, night]) => {
                if above {
                    day
                } else {
                    night
                }
            }
            None => [0.1, 0.3, 1.0],
        };
        let frame = scale(frame, if circle { -64.0 } else { -8.0 });
        let mut sun = Self {
            tint,
            frame,
            direction,
            color: mul(color, tint),
            sky: mul(sky, tint),
            visible: above,
        };
        if !circle && frame[1] > 0.0 {
            sun.visible = false;
            sun.color = [0.0; 3];
        }
        sun
    }
}

impl Window {
    fn frame(self, p: V3) -> (V3, V3) {
        let v = sub(self.position, p);
        let q = [
            dot(self.axes[0], v),
            dot(self.axes[1], v),
            dot(self.axes[2], v),
        ];
        (v, q)
    }

    /// Light contributed by the neighbouring room.
    pub fn room_term(self, q: V3) -> V3 {
        if q[2] <= 0.0 {
            return [0.0; 3];
        }
        let a = rcp(dot(q, q) + 1.0);
        let factor = if WINDOW_SOFTEN > q[2] {
            a * q[2] * rcp(WINDOW_SOFTEN)
        } else {
            a
        };
        scale(self.color, factor)
    }

    /// Light contributed by the sky.
    pub fn sky_term(self, q: V3) -> V3 {
        if q[2] <= 0.0 {
            return [0.0; 3];
        }
        let u = scale(q, rsqrt(dot(q, q), 2));
        let up = (u[1] + 1.0) * 0.5;
        let mut f = (WINDOW_RANGE - dot(q, q).sqrt()) * rcp(WINDOW_RANGE);
        if f <= 0.0 {
            return [0.0; 3];
        }
        if f > 1.0 {
            f = 1.0;
        }
        if WINDOW_SOFTEN > q[2] {
            f = f * q[2] * rcp(WINDOW_SOFTEN);
        }
        let c = self.sun.sky;
        let l = (0.12 * c[2] + 0.67 * c[1]) + 0.21 * c[0];
        let sun = if self.sun.visible {
            WINDOW_SKY_VISIBLE_SUN
        } else {
            WINDOW_SKY_HIDDEN_SUN
        };
        let k = self.area * WINDOW_SKY_SCALE * f;
        let mut out = [0.0; 3];
        for i in 0..3 {
            let soft = (c[i] - l) * WINDOW_SATURATION + l;
            out[i] = (soft * up + (1.0 - up) * WINDOW_GROUND[i]) * sun * k;
        }
        out
    }

    /// Colour and coverage of the sun shaft.
    pub fn sun_shaft(self, q: V3) -> (V3, f32) {
        let none = ([0.0; 3], 0.0);
        if (!self.circle && self.shaft < 0.0001) || q[2] <= 0.0 || !self.sun.visible {
            return none;
        }
        let z = self.sun.frame[2];
        if z.abs() < 1e-6 {
            return none;
        }
        let t = -q[2] * rcp2(z);
        if !(0.0..=1.0).contains(&t) {
            return none;
        }
        let h = [self.sun.frame[0] * t + q[0], self.sun.frame[1] * t + q[1]];
        let (bias, slope) = if self.circle {
            (0.25, 2.0)
        } else {
            (1.0, 0.66)
        };
        let edge = |i: usize| (1.0 - (h[i].abs() - self.half[i] + bias) * slope).clamp(0.0, 1.0);
        let coverage = if self.circle {
            edge(1) * edge(0)
        } else {
            let tilt = (3.0 * dot(self.axes[2], self.sun.direction).abs() - 1.0).clamp(0.0, 1.0);
            tilt * (edge(1) * edge(0))
        };
        if coverage <= 0.0 {
            return none;
        }
        (scale(self.sun.color, SUN_SHAFT_SCALE * coverage), coverage)
    }

    /// Evaluate a `RectWindow` or `CircleWindow` at the sample.
    /// `open` is the result of virtual method `+0x1C(1)`.
    pub fn evaluate(self, p: V3, n: V3, wrap: f32, open: bool) -> V3 {
        if !self.enabled || (self.circle && open) {
            return [0.0; 3];
        }
        let (v, q) = self.frame(p);
        let cos = |u: V3| (dot(n, u) * (1.0 - wrap) + wrap).max(0.0);
        if open {
            let u = scale(v, rsqrt(dot(v, v), 2));
            return scale(self.room_term(q), 1.2 * cos(u));
        }
        let (sun, _) = self.sun_shaft(q);
        let sun = scale(sun, cos(self.sun.direction));
        let u = scale(v, rsqrt(dot(v, v), 2));
        let sky = scale(self.sky_term(q), cos(u));
        [
            (sun[0] + sky[0]) * self.gain,
            (sun[1] + sky[1]) * self.gain,
            (sun[2] + sky[2]) * self.gain,
        ]
    }
}

/// Height term weight in lighting settings (`+0x2C8`).
pub const HEIGHT_WEIGHT: f32 = 0.16;
/// Brightness to alpha scale in lighting settings (`+0x2D0`).
pub const ALPHA_SCALE: f32 = 1.0;

/// Pass data the texel shader reads: floor height (first field) and the
/// ambient colour at `+0x10` when the pass flag is set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PassAmbient {
    /// First field of the pass.
    pub height: f32,
    /// `+0x10`, added when present.
    pub color: Option<V3>,
}

/// Compress brightness after summing light contributions.
pub fn compress(s: V3) -> V3 {
    let third = 1.0 / 3.0_f32;
    let l = (s[2] * third + s[1] * third) + s[0] * third;
    if l < 0.01 {
        return s;
    }
    let e = (f64::from(-l)).exp();
    let k = ((2.0 / (1.0 + e) - 1.0) / f64::from(l)) as f32;
    scale(s, k)
}

/// Convert the light sum `sum` at sample height `y` to a texel colour.
/// Each RGB channel and alpha are at most 1.
pub fn shade_texel(sum: V3, y: f32, sunny: bool, room_scale: f32, pass: PassAmbient) -> [f32; 4] {
    if sunny {
        return [sum[0].min(1.0), sum[1].min(1.0), sum[2].min(1.0), 0.0];
    }
    let mut r = compress(scale(sum, room_scale));
    let t = (((r[2] + r[1]) + r[0]) * ALPHA_SCALE).clamp(0.0, 1.0);
    let third = 1.0 / 3.0_f32;
    let f = HEIGHT_WEIGHT * ((y - pass.height) * third) * 2.0 + (1.0 - HEIGHT_WEIGHT);
    let alpha = f * (1.0 - t);
    if let Some(c) = pass.color {
        for i in 0..3 {
            r[i] += alpha * c[i];
        }
    }
    [r[0].min(1.0), r[1].min(1.0), r[2].min(1.0), alpha.min(1.0)]
}

/// Pack `(r, g, b, a)` into `0xAARRGGBB`, rounding `v · 255`
/// to the nearest even integer.
pub fn pack_argb(c: [f32; 4]) -> u32 {
    let byte = |v: f32| -> u32 {
        let x = v * 255.0 + 12_582_912.0;
        x.to_bits().wrapping_sub(0x4B40_0000)
    };
    let edx = (byte(c[3]) << 8 | byte(c[0])) << 8;
    let edx = (edx | byte(c[1])) << 8;
    edx | byte(c[2])
}

/// Sum light colours at the sample. Skip a light if its channel sum is below
/// the room threshold `+0x63C`. Scale the rest by the visibility returned by
/// the room's occluder tests (`None` hides the light).
pub fn sum_lights(
    colors: impl IntoIterator<Item = V3>,
    threshold: f32,
    mut visibility: impl FnMut(usize) -> Option<f32>,
) -> V3 {
    let mut sum = [0.0; 3];
    for (index, c) in colors.into_iter().enumerate() {
        if threshold > (c[2] + c[1]) + c[0] {
            continue;
        }
        let Some(k) = visibility(index) else {
            continue;
        };
        for i in 0..3 {
            sum[i] += k * c[i];
        }
    }
    sum
}

/// The kind-specific part of a room light, which picks its evaluate
/// method (virtual `+0x4C`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightShape {
    /// `BareBulb`.
    BareBulb,
    /// `Spot`.
    Spot(SpotCone),
    /// `ShadedLamp`.
    ShadedLamp(LampShade),
    /// `Tube`.
    Tube(TubeAxis),
    /// Area light.
    Area(AreaShape),
    /// `RectWindow` or `CircleWindow`, with its virtual `+0x1C(1)`.
    Window(Window, bool),
}

/// A light of a room's list `+0xC8`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoomLight {
    /// Common fields.
    pub light: Light,
    /// Kind-specific fields.
    pub shape: LightShape,
    /// Fields besides the evaluate ones.
    pub state: LightState,
}

/// The parts of a light's state that the room list, the room scale and the
/// directional maps read besides the room evaluate fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightState {
    /// Native id of the object that supplied this light, when known.
    pub owner: Option<u64>,
    /// Kind of the `LITE` record, 3 to 11.
    pub kind: u32,
    /// Colour before the dimmer (`+0xF0`). Windows keep white here and
    /// their record colour as the transmission tint.
    pub raw_color: V3,
    /// `+0x20`, 1 unless something rescales the light.
    pub extra: f32,
    /// `+0x100 & 0x20`: the light emits.
    pub on: bool,
}

impl LightState {
    /// The state of a light that emits `raw_color` with no rescale.
    pub fn new(kind: u32, raw_color: V3, on: bool) -> Self {
        Self {
            owner: None,
            kind,
            raw_color,
            extra: 1.0,
            on,
        }
    }

    /// `+0xE0`: the raw colour times the dimmer while the light emits,
    /// zero otherwise.
    pub fn color(&self, dimmer: f32) -> V3 {
        if self.on {
            scale(self.raw_color, dimmer)
        } else {
            [0.0; 3]
        }
    }
}

/// Lighting settings `+0x150`, third lane: `1.2 · 3.5`, the light scale of
/// the directional maps.
pub const BASIS_LIGHT_SCALE: f32 = 4.200_000_3;
/// Lighting settings `+0x2E0`: the output scale of the directional maps.
pub const BASIS_OUTPUT_SCALE: f32 = 0.05;
/// Window sun weight in the directional maps.
pub const BASIS_WINDOW_SUN: f32 = 0.1;
/// Window sky weight in the directional maps.
pub const BASIS_WINDOW_SKY: f32 = 0.25;
/// Lighting settings `+0x1A8`: the window term of the room scale.
pub const WINDOW_RESCALE: f32 = 0.1;
/// Nominal intensity of a rectangle window without a sun shaft.
pub const WINDOW_NOMINAL: f32 = 3.0;
/// One third as the solver stores it.
const THIRD: f32 = 0.333_333_34;

/// `(c.z + c.y) + c.x`.
fn channel_sum(c: V3) -> f32 {
    (c[2] + c[1]) + c[0]
}

impl RoomLight {
    /// Virtual method `+0x24` returns the ray origin at `+0x120`.
    pub fn origin(&self) -> V3 {
        match self.shape {
            LightShape::Window(window, _) => window.position,
            _ => self.light.position,
        }
    }

    /// Virtual `+0x4C`: the light's colour at a sample.
    pub fn color(&self, s: &Sample) -> V3 {
        let p = s.position;
        let n = [s.normal[0], s.normal[1], s.normal[2]];
        let wrap = s.normal[3];
        let l = self.light;
        match self.shape {
            LightShape::BareBulb => l.bare_bulb(p, n, wrap),
            LightShape::Spot(cone) => l.spot(p, n, wrap, cone),
            LightShape::ShadedLamp(shade) => l.shaded_lamp(p, n, wrap, shade),
            LightShape::Tube(tube) => l.tube(p, n, wrap, tube),
            LightShape::Area(area) => l.area(p, area),
            LightShape::Window(window, open) => window.evaluate(p, n, wrap, open),
        }
    }

    /// The light's nominal intensity, which bounds the room scale: point
    /// lights at unit distance and full facing times their mean colour,
    /// tube and area lights 1, windows their sun colour.
    pub fn nominal_intensity(&self) -> f32 {
        let l = self.light;
        match self.shape {
            LightShape::BareBulb | LightShape::Spot(_) | LightShape::ShadedLamp(_) => {
                let a = rcp(ATTENUATION * 1.0);
                let s = LIGHT_SCALE * ((l.intensity * l.gain) * a);
                let s = if s > LIGHT_LIMIT { LIGHT_LIMIT } else { s };
                let mean = channel_sum(scale(l.color, 1.0)) * THIRD;
                mean * s
            }
            LightShape::Tube(_) | LightShape::Area(_) => 1.0,
            LightShape::Window(window, _) => {
                if window.circle || window.shaft > 0.0001 {
                    let sun = scale(scale(window.sun.color, SUN_SHAFT_SCALE), 1.0);
                    channel_sum(sun) * THIRD * WINDOW_RESCALE
                } else {
                    WINDOW_NOMINAL
                }
            }
        }
    }

    /// The light's colour at `q` for the directional maps and object rig: no surface
    /// normal, no light threshold and no occluders. Point and area lights
    /// take the extra scale and the map light scale and skip the
    /// [`LIGHT_LIMIT`] bound; a bare bulb uses its colour before the
    /// dimmer. Everything ends scaled by both map scales.
    pub fn basis_color(&self, q: V3) -> V3 {
        let l = self.light;
        let out = BASIS_LIGHT_SCALE * BASIS_OUTPUT_SCALE;
        let finish = |c: V3| scale(c, out);
        let point = |d2: f32| {
            let a = rcp(ATTENUATION * d2);
            let s = BASIS_LIGHT_SCALE * (LIGHT_SCALE * ((l.intensity * l.gain) * a));
            s * self.state.extra
        };
        match self.shape {
            LightShape::BareBulb | LightShape::Spot(_) | LightShape::ShadedLamp(_) => {
                if !self.state.on {
                    return [0.0; 3];
                }
                let d = sub(l.position, q);
                let d2 = dot(d, d);
                let v = scale(scale(d, rsqrt(d2, 1)), -1.0);
                let color = match self.shape {
                    LightShape::Spot(cone) => scale(l.color, cone.edge(v)),
                    LightShape::ShadedLamp(shade) => {
                        let t = shade.tint(v, shade.strength);
                        [l.color[0] * t[0], l.color[1] * t[1], l.color[2] * t[2]]
                    }
                    _ => self.state.raw_color,
                };
                finish(scale(color, point(d2)))
            }
            LightShape::Tube(tube) => {
                if !self.state.on {
                    return [0.0; 3];
                }
                let (_, value) = l.tube_nearest(q, tube);
                let t = scale(l.color, value);
                finish(scale(t, l.gain))
            }
            LightShape::Area(area) => {
                if !self.state.on {
                    return [0.0; 3];
                }
                let diff = l.area_offset(q, area);
                let d2 = dot(diff, diff);
                let facing = (diff[2] * rsqrt(d2, 2)).clamp(0.0, 1.0);
                finish(scale(scale(l.color, facing), point(d2)))
            }
            LightShape::Window(window, open) => {
                if !window.enabled || (window.circle && open) {
                    return [0.0; 3];
                }
                let (_, f) = window.frame(q);
                if open {
                    let w = scale(window.room_term(f), self.state.extra);
                    return finish(scale(w, window.gain));
                }
                let (sun, k) = window.sun_shaft(f);
                let sky = window.sky_term(f);
                let (sun, sky) = if window.circle {
                    (sun, sky)
                } else {
                    (scale(sun, BASIS_WINDOW_SUN), scale(sky, BASIS_WINDOW_SKY))
                };
                let mix = [
                    (sun[0] - sky[0]) * k + sky[0],
                    (sun[1] - sky[1]) * k + sky[1],
                    (sun[2] - sky[2]) * k + sky[2],
                ];
                finish(scale(mix, window.gain))
            }
        }
    }
}

/// Case-insensitive wide FNV-1 over UTF-16 units. The C locale folds
/// only the basic Latin range. Surrogates are independent input units.
pub fn light_rig_id(name: impl IntoIterator<Item = u16>) -> u32 {
    name.into_iter().fold(0x811c_9dc5u32, |hash, unit| {
        let lower = match unit {
            65..=90 => unit + 32,
            _ => unit,
        };
        hash.wrapping_mul(0x0100_0193) ^ u32::from(lower)
    })
}

/// A directional component of an installed light rig.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RigLight {
    /// Unit vector pointing toward the light.
    pub direction: V3,
    /// Colour after applying the authored intensity.
    pub color: V3,
}

/// Minimum-level Phong vertex inputs for an indoor object.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InteriorObjectLight {
    pub direction: V3,
    pub direct: V3,
    pub ambient: V3,
}

/// Select the sources seen from a model's bounds centre, then reduce them to
/// one direction and two colours. This differs from the ambient of wall texels.
pub(crate) fn object_lighting(
    lights: &[RoomLight],
    walls: &[WallOccluder],
    center: V3,
    owner: Option<u64>,
    no_light: &[RigLight],
) -> InteriorObjectLight {
    const MIN_BRIGHTNESS: f32 = 0.1;
    const FILL_THRESHOLD: f32 = 0.6;
    const DIRECT_SCALE: f32 = 0.2;
    const AMBIENT_SCALE: f32 = 0.125;
    const DIRECT_AMBIENT_SCALE: f32 = 0.3;
    let mut own = [0.; 3];
    let mut samples = Vec::new();
    let mut brightness = 0.;
    for light in lights {
        if owner.is_some() && light.state.owner == owner && !matches!(light.state.kind, 7 | 8) {
            own = add(own, scale(light.state.raw_color, light.light.gain));
            continue;
        }
        if !light.state.on || light.state.kind == 11 {
            continue;
        }
        let origin = light.origin();
        let d = sub(origin, center);
        let d2 = dot(d, d);
        if d2 <= 0. {
            continue;
        }
        let color = light.basis_color(center);
        let weight = dot(color, [0.21, 0.67, 0.12]);
        if !weight.is_finite()
            || weight < MIN_BRIGHTNESS
            || walls
                .iter()
                .any(|wall| !wall.skippable && wall.intersect(0, center, origin).is_some())
        {
            continue;
        }
        brightness += weight;
        samples.push(RigLight {
            direction: scale(d, rsqrt(d2, 2)),
            color,
        });
    }
    let own = own.map(|v| v.clamp(0., 1.));
    if brightness < FILL_THRESHOLD && channel_sum(own) <= VISIBLE_MIN {
        let fill =
            (1. - brightness / FILL_THRESHOLD).sqrt() * BASIS_LIGHT_SCALE * BASIS_OUTPUT_SCALE;
        samples.extend(no_light.iter().map(|light| RigLight {
            direction: light.direction,
            color: scale(light.color, fill),
        }));
    }
    if samples.is_empty() {
        return InteriorObjectLight {
            ambient: own,
            ..Default::default()
        };
    }
    let sum = samples.iter().fold([0.; 3], |sum, light| {
        add(sum, scale(light.direction, channel_sum(light.color)))
    });
    let length = dot(sum, sum);
    let direction = if length > 0. {
        scale(sum, rsqrt(length, 2))
    } else {
        [0.; 3]
    };
    let mut direct = [0.; 3];
    let mut ambient = [0.1; 3];
    for light in samples {
        let facing = dot(light.direction, direction).max(0.);
        direct = add(direct, scale(light.color, facing * DIRECT_SCALE));
        ambient = add(ambient, scale(scale(light.color, AMBIENT_SCALE), facing));
        ambient = add(ambient, scale(light.color, facing * DIRECT_AMBIENT_SCALE));
    }
    let cap = |[r, g, b]: V3, limit: f32| scale([r, g, b], limit / limit.max(r).max(g).max(b));
    InteriorObjectLight {
        direction,
        direct: cap(direct, 0.3),
        ambient: add(own, cap(ambient, 0.4)),
    }
}

/// The most lamps that light one object outdoors.
pub const OUTDOOR_LAMPS: usize = 7;

/// The lamps that light an object outdoors, brightest first. No wall stands in
/// the way of their light. Lamps farther than a grid cell of 32 m are too weak
/// to count. A character takes light from above at a lower angle.
pub fn outdoor_lamps<'a>(
    lights: impl IntoIterator<Item = &'a RoomLight>,
    center: V3,
    character: bool,
) -> Vec<RigLight> {
    const MIN_BRIGHTNESS: f32 = 0.1;
    const MAX_BRIGHTNESS: f32 = 1.5;
    const LOWER: f32 = 0.5;
    let mut found: Vec<(f32, RigLight)> = (lights.into_iter())
        .filter(|light| light.state.on)
        .filter_map(|light| {
            let toward = sub(light.origin(), center);
            let squared = dot(toward, toward);
            let color = light.basis_color(center);
            let weight = dot(color, [0.21, 0.67, 0.12]);
            let seen = squared > 0. && weight.is_finite() && weight >= MIN_BRIGHTNESS;
            let direction = scale(toward, rsqrt(squared, 2));
            seen.then_some((weight, RigLight { direction, color }))
        })
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.truncate(OUTDOOR_LAMPS);
    // The brightest of the six sides of the object sets the scale of all lamps.
    let mut peak = 0f32;
    for (axis, side) in (0..3).flat_map(|axis| [(axis, 1.), (axis, -1.)]) {
        let sum = found.iter().fold([0.; 3], |sum, (_, light)| {
            let facing = (light.direction[axis] * side).max(0.);
            add(sum, scale(light.color, facing))
        });
        peak = sum.into_iter().fold(peak, f32::max);
    }
    let dim = MAX_BRIGHTNESS / peak.max(MAX_BRIGHTNESS);
    (found.into_iter())
        .map(|(_, mut light)| {
            light.color = scale(light.color, dim);
            if character && light.direction[1] > 0.01 {
                light.direction[1] *= LOWER;
                light.direction = normalize(light.direction);
            }
            light
        })
        .collect()
}

/// Shade and pack each sample's light sum, then store its texel at
/// `atlas[v·stride + u]` (`+0x20`, `+0x22`). The last flag, `ambient`,
/// adds the pass colour.
#[allow(clippy::too_many_arguments)]
pub fn write_chunk(
    atlas: &mut [u32],
    stride: usize,
    samples: &[Sample],
    sums: &[V3],
    sunny: bool,
    room_scale: f32,
    pass: PassAmbient,
    ambient: bool,
) {
    let pass = PassAmbient {
        color: pass.color.filter(|_| ambient),
        ..pass
    };
    for (s, &sum) in samples.iter().zip(sums) {
        let texel = usize::from(s.texel[1]) * stride + usize::from(s.texel[0]);
        if let Some(slot) = atlas.get_mut(texel) {
            *slot = pack_argb(shade_texel(sum, s.position[1], sunny, room_scale, pass));
        }
    }
}

/// A room as its lighting passes read it.
#[derive(Clone, Copy, Debug)]
pub struct RoomPass<'a> {
    /// Lights `+0xC8`.
    pub lights: &'a [RoomLight],
    /// Occluders of the tracer `+0x30`.
    pub occluders: RoomOccluders<'a>,
    /// Light threshold `+0x63C`.
    pub threshold: f32,
    /// Flag `+0x18`.
    pub sunny: bool,
    /// Brightness scale `+0x160`.
    pub scale: f32,
    /// Detail being solved, `+0xF4`.
    pub detail: usize,
}

/// Step 2 processes every chunk of every part (`+0xD8`) in order. Use
/// `pass_flag(d, 3, false)` for walls and `pass_flag(d, 3, true)` for
/// objects. Shade with wall pass `+0x640` and no ambient contribution,
/// then smooth the parts' blocks.
pub fn light_walls(
    parts: &[WallPart],
    room: RoomPass,
    pass: PassAmbient,
    atlas: &mut [u32],
    stride: usize,
) {
    let d = room.detail;
    let passes = [pass_flag(d, 3, false), pass_flag(d, 3, true)];
    let origins: Vec<V3> = room.lights.iter().map(RoomLight::origin).collect();
    for part in parts {
        for chunk in 0..part.chunks() {
            let samples = part.chunk_samples(chunk, d);
            let sums = light_chunk(
                &samples,
                &origins,
                passes,
                room.occluders,
                room.threshold,
                |i, s| room.lights[i].color(s),
            );
            write_chunk(
                atlas, stride, &samples, &sums, room.sunny, room.scale, pass, false,
            );
        }
    }
    if d == 2 {
        let regions: Vec<[u32; 4]> = parts.iter().map(|p| p.details[d].rect).collect();
        smooth_lightmap(atlas, stride, &regions);
    }
}

/// One wall detail descriptor at `+0x28 + 16·d` and its atlas block origin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WallDetail {
    /// Wall width and height in texels.
    pub size: [u32; 2],
    /// Chunk width and height in texels.
    pub chunk: [u32; 2],
    /// Atlas block origin, the 16-bit fields `+0` and `+4` of `+0x58 + 32·d`.
    pub origin: [u16; 2],
    /// The whole block `[x0, y0, x1, y1]` (`+0x58 + 32·d`), empty until
    /// the part is placed.
    pub rect: [u32; 4],
}

/// A lighting wall (`Lighting/LightingWall`) as step 2 walks it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallPart {
    /// Wall start `+0x110`.
    pub start: V3,
    /// Wall direction and length `+0xF0`.
    pub direction: V3,
    /// Wall normal `+0x150`, with the cosine wrap in `w`.
    pub normal: [f32; 4],
    /// `+0x24`: chunk rows, the wall length in cells.
    pub rows: u32,
    /// Detail descriptors.
    pub details: [WallDetail; 3],
    /// Wall kind `+8` (as [`WallOccluder`] kinds).
    pub kind: u32,
    /// Lot cell `+0x14`, `+0x18`.
    pub cell: [u32; 2],
    /// Floor height, `y` of `+0x100`.
    pub height: f32,
    /// Wall layer flags `+0xC..+0x12`.
    pub layers: [bool; 7],
}

/// A lightmap sample point: position, normal and atlas texel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// World position.
    pub position: V3,
    /// Normal with the wrap in `w`.
    pub normal: [f32; 4],
    /// Atlas texel `+0x20`, `+0x22`.
    pub texel: [u16; 2],
}

impl WallPart {
    /// Number of sample chunks covering this part.
    pub fn chunks(self) -> u32 {
        self.rows * 3
    }

    /// Sample for wall texel `(x, y)` at detail `d`.
    pub fn sample(self, d: usize, x: u32, y: u32) -> Sample {
        let detail = self.details[d];
        let up = 3.0 * y as f32 / detail.size[1] as f32;
        let fx = x as f32 + 0.5;
        let width = detail.size[0] as f32;
        let along = |i: usize| fx * self.direction[i] / width + self.start[i];
        let position = [0.0 + along(0), up + along(1), 0.0 + along(2)];
        let v = (detail.size[1] as i64 - i64::from(y) - 1) as u16;
        Sample {
            position,
            normal: self.normal,
            texel: [
                detail.origin[0].wrapping_add(x as u16),
                detail.origin[1].wrapping_add(v),
            ],
        }
    }

    /// Samples of chunk `i` at detail `d`, row by row.
    pub fn chunk_samples(self, i: u32, d: usize) -> Vec<Sample> {
        let detail = self.details[d];
        let (col, row) = (i % 3, i / 3);
        let [w, h] = detail.chunk;
        let width = w + u32::from(col == 2);
        let height = h + u32::from(row + 1 == self.rows);
        let mut out = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                out.push(self.sample(d, h * row + y, w * col + x));
            }
        }
        out
    }
}

/// Wall part offsets from the cell corner by kind. Each entry gives
/// `(x, z)` added to the cell and whether to flip the normal.
const PART_OFFSETS: [(f32, f32, bool); 8] = [
    (0.0, 0.05, false),
    (0.0, 0.95, true),
    (0.95, 0.0, false),
    (0.05, 0.0, true),
    (0.0, 0.9647, true),
    (0.0353, 1.0, false),
    (0.0353, 0.0, true),
    (0.0, 0.0353, false),
];

/// Cell steps along a wall of each kind.
pub const PART_STEPS: [(i32, i32); 8] = [
    (1, 0),
    (1, 0),
    (0, 1),
    (0, 1),
    (1, -1),
    (1, -1),
    (1, 1),
    (1, 1),
];

/// Compute the wall normal lane by lane from the cross product
/// of wall direction `v` and the up vector.
fn part_normal(v: V3, flip: bool) -> V3 {
    let n = normalize(v);
    let u = [0.0, 1.0, 0.0];
    if flip {
        [
            n[2] * u[1] - n[1] * u[2],
            n[0] * u[2] - n[2] * u[0],
            n[1] * u[0] - n[0] * u[1],
        ]
    } else {
        [
            n[1] * u[2] - n[2] * u[1],
            n[2] * u[0] - n[0] * u[2],
            n[0] * u[1] - n[1] * u[0],
        ]
    }
}

impl WallPart {
    /// Build a wall of `n` cells of `kind` from lot cell `cell` at floor
    /// `height`, using `texels` per cell at each detail and the lot matrix
    /// `m` (`+0xF8` of the solver). Atlas origins start at 0.
    pub fn new(
        kind: u32,
        cell: [u32; 2],
        n: u32,
        height: f32,
        layers: [bool; 7],
        texels: [u32; 3],
        m: [V3; 4],
    ) -> Self {
        let (ox, oz, flip) = PART_OFFSETS[kind as usize];
        let at = |c: u32, o: f32| (f64::from(c) + f64::from(o)) as f32;
        let origin = [at(cell[0], ox), height, at(cell[1], oz)];
        let m_f = n as f32;
        let local = match kind {
            0 | 1 => [m_f, 0.0, 0.0],
            2 | 3 => [0.0, 0.0, m_f],
            4 | 5 => [m_f, 0.0, -0.0 - m_f],
            _ => [m_f, 0.0, m_f],
        };
        let direction = rotate(m, local);
        let n3 = part_normal(direction, flip);
        let wrap = if layers[6] { 1.0 } else { 0.0 };
        let cell_length = dot(local, local).sqrt() / m_f;
        let details = texels.map(|t| {
            let along = if cell_length > 1.0 { t + 1 } else { t };
            WallDetail {
                size: [n * along + 1, 3 * t + 1],
                chunk: [t, along],
                origin: [0, 0],
                rect: [0; 4],
            }
        });
        WallPart {
            start: transform(m, origin),
            direction,
            normal: [n3[0], n3[1], n3[2], wrap],
            rows: n,
            details,
            kind,
            cell,
            height,
            layers,
        }
    }

    /// Build the wall occluder for this part.
    pub fn occluder(&self, skippable: bool, m: [V3; 4]) -> WallOccluder {
        let normal = [self.normal[0], self.normal[1], self.normal[2]];
        WallOccluder::new(
            self.kind,
            self.cell,
            self.rows,
            self.height,
            m,
            normal,
            skippable,
            self.layers[5],
        )
    }
}

/// The edge key of a wall of `kind` between room-local cells
/// `a` and `b`. Both sides of one wall get the same key: kind 1 moves the
/// edge one cell along `z`, kind 2 along `x`. Bytes from low: least `x`,
/// least `z`, greatest `x`, greatest `z`.
pub fn wall_edge_key(kind: u32, a: [i32; 2], b: [i32; 2]) -> u32 {
    let (mut x0, mut x1) = (a[0].min(b[0]) as u32, a[0].max(b[0]) as u32);
    let (mut z0, mut z1) = (a[1].min(b[1]) as u32, a[1].max(b[1]) as u32);
    match kind {
        1 => (z0, z1) = (z0.wrapping_add(1), z1.wrapping_add(1)),
        2 => (x0, x1) = (x0.wrapping_add(1), x1.wrapping_add(1)),
        _ => {}
    }
    (z1 & 0xFF) << 24 | (x1 & 0xFF) << 16 | (z0 & 0xFF) << 8 | (x0 & 0xFF)
}

/// Strip sizes of `Lighting/WallTexelPool` by detail.
pub const POOL_SIZES: [[u32; 2]; 3] = [[256, 128], [512, 256], [1024, 512]];

/// `Lighting/WallTexelPool` holds wall texels for one detail across all
/// rooms of a level. Each strip is one wall high (`3t + 1` texels, with
/// `t` the number of texels per cell side).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WallTexelPool {
    width: u32,
    strip: u32,
    free: Vec<u32>,
}

impl WallTexelPool {
    /// An empty pool for `detail`.
    pub fn new(detail: usize) -> Self {
        let [width, height] = POOL_SIZES[detail];
        let strip = 3 * DETAILS[detail].texels_per_cell + 1;
        Self {
            width,
            strip,
            free: vec![width; (height / strip) as usize],
        }
    }

    fn try_place(&mut self, width: u32) -> Option<[u32; 4]> {
        let i = self.free.iter().position(|&free| free >= width)?;
        let x = self.width - self.free[i];
        let y = self.strip * i as u32;
        self.free[i] -= width;
        Some([
            x,
            y,
            x.wrapping_add(width).wrapping_sub(1),
            y + self.strip - 1,
        ])
    }

    /// Choose the first strip with `width` texels left. If none fits, start
    /// the pool over and try once more. A wall wider than a strip gets the
    /// empty rectangle. Returns the first and last texel, `x` then `y`.
    pub fn place(&mut self, width: u32) -> [u32; 4] {
        if let Some(rect) = self.try_place(width) {
            return rect;
        }
        self.free.fill(self.width);
        self.try_place(width).unwrap_or([0; 4])
    }
}

impl WallPart {
    /// Whether the part needs pool texels. Test layer 2 in rooms with
    /// flag `+0x18` and layer 1 in other rooms.
    pub fn takes_texels(&self, room_flag: bool) -> bool {
        self.layers[if room_flag { 2 } else { 1 }]
    }

    /// Place each detail in its own wall texel pool.
    pub fn place(&mut self, pools: &mut [WallTexelPool; 3]) {
        for (detail, pool) in self.details.iter_mut().zip(pools) {
            detail.rect = pool.place(detail.size[0]);
            detail.origin = [detail.rect[0] as u16, detail.rect[1] as u16];
        }
    }

    /// Whether to skip this part's occluder (`+0xEC & 1`). Each room solve
    /// clears `seen` before inserting edge keys. A duplicate key means the
    /// other side of this wall came first. Otherwise the part is skippable
    /// if both ends lie outside the room's inner cells `1..size − 1`.
    /// The room stores `corner` at `+0x1C`, `+0x24` and `size` at
    /// `+0xC0`, `+0xC4`.
    pub fn skippable(
        &self,
        seen: &mut std::collections::HashSet<u32>,
        corner: [u32; 2],
        size: [u32; 2],
    ) -> bool {
        let (dx, dz) = PART_STEPS[self.kind as usize];
        let n = self.rows as i32;
        let a = [
            self.cell[0].wrapping_sub(corner[0]) as i32,
            self.cell[1].wrapping_sub(corner[1]) as i32,
        ];
        let b = [a[0] + dx * n, a[1] + dz * n];
        if !seen.insert(wall_edge_key(self.kind, a, b)) {
            return true;
        }
        let [w, h] = size.map(|s| s as i32 - 1);
        let off = |[x, z]: [i32; 2]| !(x >= 1 && z >= 1 && x <= w && z <= h);
        off(a) && off(b)
    }
}

/// A cell of the solver grid (`+0x260`) as room walls read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightingCell {
    /// Room of each triangle: `+0x7C`, `+0x90`, `+0xA4`, `+0xB8`.
    pub rooms: [u32; 4],
    /// Wall bits by layer (`+0x48`), bit `k` for wall kind `k`.
    pub masks: [u16; 7],
    /// Floor height `+0x78`.
    pub height: f32,
}

impl LightingCell {
    /// Whether any triangle belongs to `room`.
    pub fn in_room(&self, room: u32) -> bool {
        self.rooms.contains(&room)
    }

    /// Whether the triangles facing a wall of `kind` belong to `room`.
    pub fn faces_room(&self, kind: u32, room: u32) -> bool {
        let [a, b, c, d] = self.rooms.map(|r| r == room);
        match kind {
            0 => a,
            1 => c,
            2 => b,
            3 => d,
            4 => a && d,
            5 => c && b,
            6 => a && b,
            7 => c && d,
            _ => false,
        }
    }
}

impl LightingCell {
    /// Set or clear the bit of wall `kind` in every layer, then copy the
    /// masks into the cell (`+0x48`).
    pub fn set_wall(&mut self, kind: u32, layers: [bool; 7]) {
        let bit = 1u16 << kind;
        for (mask, on) in self.masks.iter_mut().zip(layers) {
            if on {
                *mask |= bit;
            } else {
                *mask &= !bit;
            }
        }
    }
}

/// Wall kind for a cell side type, or 0 for unknown types.
pub fn wall_kind(side: u32) -> u32 {
    match side {
        1 => 3,
        2 => 0,
        4 => 2,
        8 => 1,
        0x12 => 4,
        0x14 => 5,
        0x21 => 7,
        0x23 => 6,
        _ => 0,
    }
}

/// One cell side a wall covers: lot cell (signed bytes), level and side
/// type (`+4` plus `+8` of the TS3W record).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellSide {
    /// Cell `(x, z)`.
    pub cell: [i8; 2],
    /// Level.
    pub level: i8,
    /// Side type, see [`wall_kind`].
    pub side: u32,
}

/// Both sides covered by a wall between lot corners `a` and `b` in
/// `(x, z)` coordinates, one side as seen from each adjacent cell.
pub fn wall_sides(a: [i32; 2], b: [i32; 2], level: i8) -> [CellSide; 2] {
    let [xa, za] = a;
    let [xb, zb] = b;
    let ((x, z), base, sub) = if zb > za {
        if xb > xa {
            ((xa, za), 0x20, 1)
        } else if xa > xb {
            ((xb, za), 0x10, 2)
        } else {
            ((xa - 1, za), 4, 0)
        }
    } else if za > zb {
        if xa > xb {
            ((xb, zb), 0x20, 3)
        } else if xb > xa {
            ((xa, zb), 0x10, 4)
        } else {
            ((xb, zb), 1, 0)
        }
    } else if xb > xa {
        ((xa, za), 2, 0)
    } else {
        ((xb, zb - 1), 8, 0)
    };
    let cell = [x as i8, z as i8];
    let (step, opposite) = match base {
        1 => ([-1, 0], 4),
        2 => ([0, -1], 8),
        4 => ([1, 0], 1),
        8 => ([0, 1], 2),
        other => ([0, 0], other),
    };
    let mirrored_sub = match sub {
        1 => 3,
        2 => 4,
        3 => 1,
        4 => 2,
        _ => 0,
    };
    [
        CellSide {
            cell,
            level,
            side: base + sub,
        },
        CellSide {
            cell: [cell[0].wrapping_add(step[0]), cell[1].wrapping_add(step[1])],
            level,
            side: opposite + mirrored_sub,
        },
    ]
}

/// The catalog wall fields the lighting layers read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CatalogWall {
    /// `+0x88` wall type.
    pub kind: u32,
    /// `+0x90` flags.
    pub flags: u32,
    /// `+0x94`.
    pub shape: u32,
    /// The wall is `Platform`.
    pub platform: bool,
    /// The wall is `Pool` or `Fountain` under the native test with argument 1.
    pub pool_or_fountain: bool,
}

impl CatalogWall {
    /// `Platform` has category 4. Other walls use the category of their type.
    pub fn category(self) -> u32 {
        if self.platform {
            return 4;
        }
        match self.kind {
            2 => 2,
            4 => 1,
            7 => 6,
            9 => 4,
            10 => 3,
            11 => 5,
            _ => 0,
        }
    }

    /// Build the cell's lighting layers from flag bits `0x400`, `0x2000`,
    /// `0x4000` and `0x8000`. Disable layer 0 when an end of a category 2
    /// (`Attic`) wall is outside the roof on its level (`outside`). Set layer
    /// 4 for category 2, layer 5 for `+0x94 == 7` and layer 6 for pool and
    /// fountain walls.
    pub fn layers(self, outside: bool) -> [bool; 7] {
        let mut layers = [false; 7];
        for (i, bit) in [0x400, 0x2000, 0x4000, 0x8000].into_iter().enumerate() {
            layers[i] = self.flags & bit != 0;
        }
        if outside {
            layers[0] = false;
        }
        layers[5] = self.shape == 7;
        layers[6] = self.pool_or_fountain;
        layers[4] = self.category() == 2;
        layers
    }
}

/// Layer flag bits of a catalog wall; a wall with none of them leaves the
/// cells it borders untouched.
pub const WALL_LAYER_FLAGS: u32 = 0x400 | 0x2000 | 0x4000 | 0x8000;
/// Catalog wall flag that puts a wall graph edge in the lighting queue.
pub const WALL_LIGHTING_QUEUE: u32 = 0x800;

impl CatalogWall {
    /// The edge enters the lighting wall queue.
    pub fn queued(self) -> bool {
        self.flags & WALL_LIGHTING_QUEUE != 0
    }

    /// Writing the wall changes cell masks at all: with no layer flag set
    /// the cells keep whatever earlier walls wrote.
    pub fn writes_cells(self) -> bool {
        self.flags & WALL_LAYER_FLAGS != 0
    }
}

/// A wall graph edge that reached the lighting queue, with the catalog
/// wall its key resolved to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LitWallEdge {
    /// Lot corners `(x, z)` of the first and second vertex.
    pub ends: [[i32; 2]; 2],
    /// Levels of the first and second vertex; the first picks the solver.
    pub levels: [i32; 2],
    /// Catalog wall fields.
    pub wall: CatalogWall,
}

/// Writes one queued edge into the cells of its level (`cells[x + z·w]`,
/// `size = [w, d]`): both cell sides get the wall's layers, replacing
/// whatever an earlier edge wrote there. Sides off the grid are dropped.
/// Returns whether the wall wrote anything (it does not when it has no
/// layer flag).
pub fn write_wall_edge(
    cells: &mut [Option<LightingCell>],
    size: [u32; 2],
    edge: &LitWallEdge,
    outside: bool,
) -> bool {
    if !edge.wall.writes_cells() {
        return false;
    }
    let layers = edge.wall.layers(outside);
    let [a, b] = edge.ends;
    for side in wall_sides(a, b, edge.levels[0] as i8) {
        // Negative coordinates wrap to large values and fail the bound.
        let [x, z] = side.cell.map(|c| i32::from(c) as u32);
        if x >= size[0] || z >= size[1] {
            continue;
        }
        let index = z as usize * size[0] as usize + x as usize;
        if let Some(Some(cell)) = cells.get_mut(index) {
            cell.set_wall(wall_kind(side.side), layers);
        }
    }
    true
}

/// A roof as the `Attic` wall check reads it: its two corner points, the
/// level of the first, and its roof style type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightingRoof {
    /// Roof style type; `u32::MAX` when the style could not be read.
    pub kind: u32,
    /// First corner `(x, z)`.
    pub start: [f32; 2],
    /// Second corner `(x, z)`.
    pub end: [f32; 2],
    /// Level of the first corner.
    pub level: i32,
}

/// Whether a roof type has a diagonal outline; `None` for types that have
/// no outline class (14, 15) or are unknown.
pub fn roof_is_diagonal(kind: u32) -> Option<bool> {
    match kind {
        0..=7 | 17..=21 => Some(false),
        8..=13 | 16 | 22..=25 => Some(true),
        _ => None,
    }
}

impl LightingRoof {
    fn bounds(&self) -> ([f32; 2], [f32; 2]) {
        let [ax, az] = self.start;
        let [bx, bz] = self.end;
        ([ax.min(bx), az.min(bz)], [ax.max(bx), az.max(bz)])
    }

    /// The ridge runs along `x`: the roof is longer in `x` than in `z`.
    /// `None` when both spans agree within a millimetre: the game then
    /// reads a lot setting that is not known yet.
    pub fn ridge_along_x(&self) -> Option<bool> {
        let dx = (self.end[0] - self.start[0]).abs();
        let dz = (self.end[1] - self.start[1]).abs();
        if (dx - dz).abs() < 0.001 {
            None
        } else {
            Some(dx > dz)
        }
    }

    /// The second corner is not before the first in `x`.
    pub fn runs_up_x(&self) -> bool {
        self.end[0] - self.start[0] >= 0.0
    }

    /// The second corner is not before the first in `z`.
    pub fn runs_up_z(&self) -> bool {
        self.end[1] - self.start[1] >= 0.0
    }

    /// Bounding test of the rectangular roof types 0–5 and 17–20; `None`
    /// for the types whose outline test is not known (circles, the
    /// octagon, diagonal outlines and 14, 15).
    ///
    /// The game also bounds the half-cell offsets from the minimum corner
    /// by a roof grid size; for any grid covering the roof that bound is
    /// implied by the box, so it is not checked separately.
    pub fn coarse(&self, point: [f32; 2]) -> Option<bool> {
        if !matches!(self.kind, 0..=5 | 17..=20) {
            return None;
        }
        let (min, max) = self.bounds();
        Some((min[0]..=max[0]).contains(&point[0]) && (min[1]..=max[1]).contains(&point[1]))
    }

    /// Exact test of a wall end against a roof edge, with exact float
    /// comparison. `None` where the roof type or its ridge direction is
    /// not known.
    pub fn exact(&self, point: [f32; 2]) -> Option<bool> {
        if !self.coarse(point)? {
            return Some(false);
        }
        let (min, max) = self.bounds();
        let [x, z] = point;
        let z_edge = |up: bool| if up { z == max[1] } else { z == min[1] };
        let gabled = matches!(self.kind, 3 | 20);
        if !matches!(self.kind, 1 | 2 | 3 | 18 | 19 | 20) {
            return Some(false);
        }
        if self.ridge_along_x()? {
            if x == min[0] || x == max[0] {
                return Some(true);
            }
            Some(gabled && z_edge(self.runs_up_z()))
        } else {
            if z == min[1] || z == max[1].floor() {
                return Some(true);
            }
            if !gabled {
                return Some(false);
            }
            Some(if self.runs_up_x() {
                x == max[0]
            } else {
                x == min[0]
            })
        }
    }
}

/// Whether a wall end at `point` on `level` lies on a roof of that level.
/// `None` when no supported roof of the level covers it but a roof whose
/// tests are not known could.
pub fn roof_covers(roofs: &[LightingRoof], point: [f32; 2], level: i32) -> Option<bool> {
    if level < 0 {
        return Some(false);
    }
    let mut unknown = false;
    for roof in roofs.iter().filter(|roof| roof.level == level) {
        match roof.exact(point) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => unknown = true,
        }
    }
    if unknown {
        None
    } else {
        Some(false)
    }
}

/// The `outside` input of an `Attic` wall's layers: the first end is not
/// covered, or it is and the second is not.
pub fn attic_outside(roofs: &[LightingRoof], edge: &LitWallEdge) -> Option<bool> {
    let point = |i: usize| edge.ends[i].map(|c| c as f32);
    if !roof_covers(roofs, point(0), edge.levels[0])? {
        return Some(true);
    }
    Some(!roof_covers(roofs, point(1), edge.levels[1])?)
}

/// Orders the corners of a diagonal roof along its main axis (`z` when it
/// spans further in `z`, else `x`): the corner with the smaller main
/// coordinate comes first; on a tie the second corner does.
pub fn roof_order(a: [f32; 2], b: [f32; 2]) -> ([f32; 2], [f32; 2]) {
    let axis = usize::from((a[1] - b[1]).abs() > (a[0] - b[0]).abs());
    if b[axis] > a[axis] {
        (a, b)
    } else {
        (b, a)
    }
}

/// One of the four diagonal edge lines of a diagonal roof between ordered
/// corners `p` and `q`, tested against `point` with exact float equality.
/// Lines 0 and 3 rise with `x` (`z = c + x`), lines 1 and 2 fall
/// (`z = c − x`); lines 1 and 2 pass through `q` and `p`, lines 0 and 3
/// through one of them depending on whether the roof is steeper in `z`.
pub fn roof_diagonal(p: [f32; 2], q: [f32; 2], point: [f32; 2], line: u8) -> bool {
    let floor = |v: f32| v.floor() as i64;
    let [px, pz, qx, qz] = [floor(p[0]), floor(p[1]), floor(q[0]), floor(q[1])];
    let steep = (qx - px).abs() < (qz - pz).abs();
    let (c, rising) = match line {
        0 => (if steep { qz - qx } else { pz - px }, true),
        3 => (if steep { pz - px } else { qz - qx }, true),
        1 => (qz + qx, false),
        2 => (pz + px, false),
        _ => return false,
    };
    let c = c as f32;
    if rising {
        point[1] == c + point[0]
    } else {
        point[1] == c - point[0]
    }
}

/// Sign-extend the cell's four room-grid labels to get the triangle room
/// ids used by the level solver.
pub fn cell_rooms(labels: [u16; 4]) -> [u32; 4] {
    labels.map(|l| l as i16 as i32 as u32)
}

/// A room's cells in the solver grid: `cells[y·stride + x]` over the lot,
/// the room's corner `+0x1C`, `+0x24` and size `+0xC0`, `+0xC4`.
#[derive(Clone, Copy, Debug)]
pub struct RoomCells<'a> {
    /// Grid cells, `None` where the grid holds none.
    pub cells: &'a [Option<LightingCell>],
    /// Grid row length `+0x264`.
    pub stride: u32,
    /// Room number `+0xC`.
    pub room: u32,
    /// Room corner in lot cells.
    pub corner: [u32; 2],
    /// Room size in cells.
    pub size: [u32; 2],
}

impl RoomCells<'_> {
    /// Room cell at local `(x, y)`, if it lies in the room.
    pub fn local(&self, x: i64, y: i64) -> Option<LightingCell> {
        if x < 0 || y < 0 || x >= i64::from(self.size[0]) || y >= i64::from(self.size[1]) {
            return None;
        }
        let gx = i64::from(self.corner[0]) + x;
        let gy = i64::from(self.corner[1]) + y;
        let cell = (*self
            .cells
            .get((gy * i64::from(self.stride) + gx) as usize)?)?;
        cell.in_room(self.room).then_some(cell)
    }
}

/// A contiguous wall part with its first local cell, length and layers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallRun {
    /// Wall kind.
    pub kind: u32,
    /// Room-local start cell.
    pub cell: [u32; 2],
    /// Length in cells.
    pub n: u32,
    /// Layers that carry this wall's bit.
    pub layers: [bool; 7],
}

/// Collect the room's wall parts in kind order 0, 1, 3, 2, 6, 7, 4, 5.
/// For each kind, rows run from the top when the kind steps
/// `y` up and from the bottom otherwise; a run starts at each cell with
/// the kind's bit and not yet covered, and grows while the cells stay in
/// the room, face it and carry the same bit in every layer.
pub fn wall_runs(room: RoomCells) -> Vec<WallRun> {
    let [w, h] = room.size.map(i64::from);
    let mut covered = std::collections::HashSet::new();
    let mut runs = Vec::new();
    for kind in [0u32, 1, 3, 2, 6, 7, 4, 5] {
        let (dx, dy) = PART_STEPS[kind as usize];
        let (dx, dy) = (i64::from(dx), i64::from(dy));
        let bit = 1u16 << kind;
        let step = if dy > 0 { 1 } else { -1 };
        let mut y = if dy > 0 { 0 } else { h - 1 };
        while (0..h).contains(&y) {
            for x in 0..w {
                let Some(start) = room.local(x, y) else {
                    continue;
                };
                if start.masks.iter().all(|m| m & bit == 0) {
                    continue;
                }
                let (mut cx, mut cy, mut n) = (x, y, 0u32);
                while cx < w {
                    let Some(cur) = room.local(cx, cy) else {
                        break;
                    };
                    if covered.contains(&(x, y, kind))
                        || (0..7).any(|i| cur.masks[i] & bit != start.masks[i] & bit)
                        || !cur.faces_room(kind, room.room)
                    {
                        break;
                    }
                    cx += dx;
                    cy += dy;
                    n += 1;
                }
                if n == 0 {
                    continue;
                }
                for i in 0..i64::from(n) {
                    covered.insert((x + dx * i, y + dy * i, kind));
                }
                runs.push(WallRun {
                    kind,
                    cell: [x as u32, y as u32],
                    n,
                    layers: start.masks.map(|m| m & bit != 0),
                });
            }
            y += step;
        }
    }
    runs
}

/// A floor tile with an `N × N` grid of sample points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloorTile {
    /// Atlas texel origin `(u, v)`.
    pub origin: [i32; 2],
    /// Diagonal nudge on `j == i`, `(x, z)` in tile space.
    pub nudge_main: [f32; 2],
    /// Diagonal nudge on `j == N − 1 − i`, `(x, z)` in tile space.
    pub nudge_anti: [f32; 2],
    /// Texels per cell side `N` (tile descriptor `+8`).
    pub texels: u32,
    /// Tile normal (descriptor `+0x10`); samples carry wrap 0.
    pub normal: V3,
    /// Tile matrix rows and translation.
    pub matrix: [V3; 3],
    /// Translation of the tile matrix (`+0x30`).
    pub translation: V3,
    /// Start offset in tile space.
    pub start: V3,
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

impl FloorTile {
    /// Evaluate `M · (x, y, z)` by adding the x and y terms before z.
    fn apply(self, x: f32, y: f32, z: f32) -> V3 {
        let [r0, r1, r2] = self.matrix;
        add(add(scale(r0, x), scale(r1, y)), scale(r2, z))
    }

    /// Diagonal nudge `(0·r1 + x·r0) + z·r2`.
    fn nudge(self, n: [f32; 2]) -> V3 {
        let [r0, r1, r2] = self.matrix;
        add(add(scale(r1, 0.0), scale(r0, n[0])), scale(r2, n[1]))
    }

    /// Sample points row by row (`i` outer, `j` inner).
    pub fn samples(self) -> Vec<Sample> {
        let n = self.texels;
        let inv = 1.0 / n as f32;
        let half = inv * 0.5;
        let step_row = self.apply(0.0, 0.0, inv);
        let step_col = self.apply(inv, 0.0, 0.0);
        let p0 = [half + self.start[0], self.start[1], half + self.start[2]];
        let [r0, r1, r2] = self.matrix;
        let mut row = add(
            add(add(scale(r0, p0[0]), self.translation), scale(r1, p0[1])),
            scale(r2, p0[2]),
        );
        let mut out = Vec::with_capacity((n * n) as usize);
        for i in 0..n {
            let mut current = row;
            for j in 0..n {
                let mut adjust = [0.0; 3];
                if j == i {
                    adjust = add(self.nudge(self.nudge_main), adjust);
                }
                if j == n - i - 1 {
                    adjust = add(self.nudge(self.nudge_anti), adjust);
                }
                out.push(Sample {
                    position: add(adjust, current),
                    normal: [self.normal[0], self.normal[1], self.normal[2], 0.0],
                    texel: [
                        (self.origin[0] + j as i32) as u16,
                        (self.origin[1] + i as i32) as u16,
                    ],
                });
                current = add(step_col, current);
            }
            row = add(row, step_row);
        }
        out
    }
}

/// Floor pass record built in step 0 for the cell traversal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloorPass {
    /// `+0`: 9 for floors, 10 for ceilings; the cell mask bit it needs.
    pub kind: u32,
    /// `+4`: 1 needs the near-light mark, 2 walks only the border.
    pub mode: u32,
    /// `+8`: texels per cell side.
    pub texels: u32,
    /// `+0x10`: the pass vector, the samples' normal.
    pub normal: V3,
    /// `+0x20`: added to the cell height (3.0 for the ceiling pass).
    pub lift: f32,
    /// `+0x24`, `+0x28`: subtracted from texel origins of cells
    /// without a tile.
    pub shift: [i32; 2],
    /// `+0x34..+0x40`: cells `x0, z0, x1, z1`, all inclusive.
    pub rect: [i32; 4],
    /// `+0x30`, `+0x31`: wall and object pass flags.
    pub flags: [bool; 2],
    /// `+0xE4`: ambient record.
    pub ambient: PassAmbient,
    /// `+0xE8`: adds the ambient colour.
    pub add_ambient: bool,
}

/// A solver tile as the floor passes read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloorCell {
    /// Rooms, wall masks and height.
    pub cell: LightingCell,
    /// `+0x8E` of each triangle: its room has flag `+0x18`.
    pub sunny: [bool; 4],
    /// `+0x8A`, `+0x8C` of each triangle.
    pub texels: [[u16; 2]; 4],
    /// `+0xCC`, set for cells near the room's lights.
    pub near_light: bool,
}

/// The floor triangle texel cursor at `+0x20` in a detail record visits
/// `(t + 2)`-texel blocks row by row in the right half of a double-width
/// lightmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FloorCursor {
    col: u32,
    row: u32,
    x0: u32,
    x_end: u32,
    z0: u32,
    z_end: u32,
    step: u32,
}

impl FloorCursor {
    /// Create a floor cursor for a lot of `width` by `height` cells.
    pub fn new(detail: usize, width: u32, height: u32) -> Self {
        let d = DETAILS[detail];
        let t = d.texels_per_cell;
        let wide = if d.double_width { 2 } else { 1 };
        let x_end = texture_extent(width.saturating_mul(wide * t));
        Self {
            col: 0,
            row: 0,
            x0: x_end - texture_extent(width.saturating_mul(t)),
            x_end,
            z0: 0,
            z_end: texture_extent(height.saturating_mul(t)),
            step: t + 2,
        }
    }

    /// Return the next block corner, wrapping to the first block when full.
    pub fn alloc(&mut self) -> [u32; 2] {
        if (self.col + 1) * self.step + self.x0 > self.x_end {
            self.row += 1;
            self.col = 0;
        }
        if (self.row + 1) * self.step + self.z0 > self.z_end {
            self.row = 0;
            self.col = 0;
        }
        let at = [
            self.col * self.step + self.x0,
            self.step * self.row + self.z0,
        ];
        self.col += 1;
        at
    }
}

/// Floor texels of cell `(x, z)` start apart when a
/// neighbour's first mask has a diagonal bit: `(x−1, z)` or `(x, z−1)` bit 4,
/// `(x+1, z)` or `(x, z−1)` bit 6.
pub fn diagonal_neighbour(mask: impl Fn(i32, i32) -> Option<u16>, [x, z]: [i32; 2]) -> bool {
    let bit = |at: (i32, i32), b: u16| mask(at.0, at.1).is_some_and(|m| m & b != 0);
    bit((x - 1, z), 0x10) || bit((x, z - 1), 0x10) || bit((x + 1, z), 0x40) || bit((x, z - 1), 0x40)
}

/// Rebuild triangle texels `+0x8A` and `+0x8C` for tile `(x, z)` from its
/// first mask and `apart` flag with 4 texels per cell. Group 0 lies on the
/// cell grid. Each other group starts one texel inside its own cursor block.
pub fn triangle_texels(
    mask0: u16,
    apart: bool,
    [x, z]: [i32; 2],
    cursor: &mut FloorCursor,
) -> [[u16; 2]; 4] {
    const T: i32 = 4;
    let f = u32::from(apart);
    let mut group = [f; 4];
    let mut next = 1;
    if mask0 & 0x10 != 0 {
        group[1] = f + 1;
        group[2] = f + 1;
        next = 2;
    }
    if mask0 & 0x40 != 0 {
        group[2] += next;
        group[3] = f + next;
    }
    // Use five slots to reproduce the four-slot layout in TS3W. Group 4
    // takes its column from the low word of the saved return address and
    // its row from the unused column of group 0.
    let mut cols = [0u32, 0, 0, 0, 0x7E73];
    let mut rows = [0u32; 5];
    let mut out = [[0u16; 2]; 4];
    for q in 0..4 {
        let g = group[q] as usize;
        out[q] = if g == 0 {
            [(x * T) as u16, (z * T) as u16]
        } else {
            if cols[g] == 0 {
                [cols[g], rows[g]] = cursor.alloc();
            }
            [
                (cols[g] as u16).wrapping_add(1),
                (rows[g] as u16).wrapping_add(1),
            ]
        };
    }
    out
}

/// Group a tile's triangles by texel for `room`. Each descriptor holds
/// the texel origin and both diagonal nudges.
pub fn triangle_groups(tile: &FloorCell, room: u32) -> Vec<([i32; 2], [f32; 2], [f32; 2])> {
    const A: [i32; 4] = [0, 1, 0, -1];
    const B: [i32; 4] = [-1, 0, 1, 0];
    let step = f32::from_bits(0x3D4C_CCCD);
    let mut taken = [false; 4];
    let mut out = Vec::new();
    for q in 0..4 {
        if taken[q] || tile.cell.rooms[q] != room {
            continue;
        }
        let (mut main, mut anti) = ([0.0f32; 2], [0.0f32; 2]);
        for r in q..4 {
            if tile.texels[r] != tile.texels[q] || taken[r] {
                continue;
            }
            taken[r] = true;
            let (a, b) = (A[r], B[r]);
            let m = [if a != 0 { a } else { -b }, if b != 0 { b } else { -a }];
            let n = [if a != 0 { a } else { b }, if b != 0 { b } else { a }];
            for i in 0..2 {
                main[i] += m[i] as f32 * step;
                anti[i] += n[i] as f32 * step;
            }
        }
        let [u, v] = tile.texels[q];
        out.push(([i32::from(u), i32::from(v)], main, anti));
    }
    out
}

/// Build floor tiles for cell `(x, z)` of `room` using the pass and room
/// matrix `m`.
pub fn pass_cell_tiles(
    pass: &FloorPass,
    room: u32,
    sunny: bool,
    detail: usize,
    [x, z]: [i32; 2],
    tile: Option<&FloorCell>,
    m: [V3; 4],
) -> Vec<FloorTile> {
    let t = pass.texels as i32;
    let make = |origin: [i32; 2], main: [f32; 2], anti: [f32; 2], start: V3| FloorTile {
        origin,
        nudge_main: main,
        nudge_anti: anti,
        texels: pass.texels,
        normal: pass.normal,
        matrix: [m[0], m[1], m[2]],
        translation: m[3],
        start,
    };
    let bare = || {
        let origin = [t * x - pass.shift[0], t * z - pass.shift[1]];
        vec![make(origin, [0.0; 2], [0.0; 2], [x as f32, 0.0, z as f32])]
    };
    let bit = |tile: &FloorCell| tile.cell.masks.iter().any(|m| m >> pass.kind & 1 != 0);
    if sunny && pass.mode == 2 {
        let [x0, z0, x1, z1] = pass.rect;
        if x > x0 && x < x1 && z > z0 && z < z1 {
            return Vec::new();
        }
        return bare();
    }
    if sunny {
        if tile.is_some_and(|tile| !tile.sunny.iter().any(|&s| s)) {
            return Vec::new();
        }
        if pass.kind == 10 && !tile.is_some_and(bit) {
            return Vec::new();
        }
        if tile.is_none() {
            return bare();
        }
    }
    let Some(tile) = tile else {
        return Vec::new();
    };
    if !sunny && (!bit(tile) || (pass.mode == 1 && !tile.near_light)) {
        return Vec::new();
    }
    let start = [x as f32, tile.cell.height + pass.lift, z as f32];
    if DETAILS[detail].double_width && (sunny || pass.mode != 1) {
        triangle_groups(tile, room)
            .into_iter()
            .map(|(origin, main, anti)| make(origin, main, anti, start))
            .collect()
    } else if tile.cell.in_room(room) {
        vec![make([x * t, z * t], [0.0; 2], [0.0; 2], start)]
    } else {
        Vec::new()
    }
}

/// Traverse one floor pass rectangle with `x` outermost and `z` innermost.
/// Light and write each tile like a wall chunk.
pub fn light_pass(
    pass: &FloorPass,
    room: RoomPass,
    room_id: u32,
    tile: impl Fn(i32, i32) -> Option<FloorCell>,
    m: [V3; 4],
    atlas: &mut [u32],
    stride: usize,
) {
    let origins: Vec<V3> = room.lights.iter().map(RoomLight::origin).collect();
    let [x0, z0, x1, z1] = pass.rect;
    for x in x0..=x1 {
        for z in z0..=z1 {
            let cell = tile(x, z);
            let tiles = pass_cell_tiles(
                pass,
                room_id,
                room.sunny,
                room.detail,
                [x, z],
                cell.as_ref(),
                m,
            );
            for floor in tiles {
                let samples = floor.samples();
                let sums = light_chunk(
                    &samples,
                    &origins,
                    pass.flags,
                    room.occluders,
                    room.threshold,
                    |i, s| room.lights[i].color(s),
                );
                write_chunk(
                    atlas,
                    stride,
                    &samples,
                    &sums,
                    room.sunny,
                    room.scale,
                    pass.ambient,
                    pass.add_ambient,
                );
            }
        }
    }
}

/// Smallest light factor a sample still receives.
pub const VISIBLE_MIN: f32 = 0.01;
/// Height used in place of the ray offset in the wall height test.
pub const OCCLUDER_BASE: f32 = 1.0;
/// Tolerance for joining wall endpoints.
pub const JUNCTION_TOLERANCE: f32 = 0.1;

/// `((x·r0 + r3) + y·r1) + z·r2`.
fn transform(m: [V3; 4], p: V3) -> V3 {
    add(
        add(add(scale(m[0], p[0]), m[3]), scale(m[1], p[1])),
        scale(m[2], p[2]),
    )
}

/// Wall occluder built from a wall part's endpoints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallOccluder {
    /// Segments `(start, end, start − end)`: the wall `+0x40`, the wall
    /// extended by 0.5 `+0x70` and by 0.7072 `+0xA0`.
    pub segments: [[V3; 3]; 3],
    /// Wall length `+0xE0`.
    pub length: f32,
    /// Plane normal of the height test `+0xD0`.
    pub normal: V3,
    /// `+0xEC & 1`: the trace may skip this wall.
    pub skippable: bool,
    /// `+0xEC & 2`: soft hits also pass the height test.
    pub height_test: bool,
    /// Walls meeting the start and the end, `+0xE4` and `+0xE8`.
    pub junctions: [u32; 2],
}

impl WallOccluder {
    /// Builds the occluder of a wall of `kind` (`+0x10`, 0..7) at cell
    /// `(x, z)` spanning `span` cells, at height `height`, in lot space `m`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        kind: u32,
        cell: [u32; 2],
        span: u32,
        height: f32,
        m: [V3; 4],
        normal: V3,
        skippable: bool,
        height_test: bool,
    ) -> Self {
        let (x, z, w) = (f64::from(cell[0]), f64::from(cell[1]), f64::from(span));
        let f = |v: f64| v as f32;
        let (p, q) = match kind {
            0 => ([f(x), f(z)], [f(x + w), f(z)]),
            1 => ([f(x), f(z + 1.0)], [f(x + w), f(z + 1.0)]),
            2 => ([f(x + 1.0), f(z)], [f(x + 1.0), f(z + w)]),
            3 => ([f(x), f(z)], [f(x), f(z + w)]),
            4 | 5 => {
                let z1 = f64::from(cell[1].wrapping_add(1));
                ([f(x), f(z + 1.0)], [f(x + w), f(z1 - w)])
            }
            6 | 7 => ([f(x), f(z)], [f(x + w), f(z + w)]),
            _ => ([0.0; 2], [0.0; 2]),
        };
        let a = transform(m, [p[0], height, p[1]]);
        let b = transform(m, [q[0], height, q[1]]);
        let d = sub(a, b);
        let length = dot(d, d).sqrt();
        let unit = [d[0] / length, d[1] / length, d[2] / length];
        let segment = |k: f32| {
            let start = add(scale(unit, k), a);
            let end = sub(b, scale(unit, k));
            [start, end, sub(start, end)]
        };
        Self {
            segments: [[a, b, d], segment(0.5), segment(0.7072)],
            length,
            normal,
            skippable,
            height_test,
            junctions: [0; 2],
        }
    }

    /// Find the parameter along `segment` where the ray `p0 → p1` crosses it
    /// in the XZ plane. Segment 0 is the wall, 1 and 2 are its extensions.
    pub fn intersect(&self, segment: usize, p0: V3, p1: V3) -> Option<f32> {
        let (_, u) = self.meet(segment, p0, p1)?;
        let a = self.segments[segment][0];
        let d = sub(p1, p0);
        let o = sub(p0, a);
        if segment != 0 && self.height_test {
            let raised = [o[0], OCCLUDER_BASE, o[2]];
            let t = rcp(dot(self.normal, d)) * (0.0 - dot(self.normal, raised));
            let y = (t * d[1] + p0[1]) - a[1];
            return (1.0 > y).then_some(u);
        }
        Some(u)
    }

    /// Where the ray `p0 → p1` crosses `segment` in the XZ plane: the share of
    /// the ray and the share of the segment.
    fn meet(&self, segment: usize, p0: V3, p1: V3) -> Option<(f32, f32)> {
        let [a, _, e] = self.segments[segment];
        let d = sub(p1, p0);
        let o = sub(p0, a);
        let det = e[0] * d[2] - e[2] * d[0];
        if det == 0.0 {
            return None;
        }
        let r = rcp(det);
        let n1 = e[2] * o[0] - e[0] * o[2];
        let n2 = o[2] * d[0] - o[0] * d[2];
        let u = r * n2;
        let outside = (r * n1 + 0.0).is_sign_negative()
            || (u + 0.0).is_sign_negative()
            || (r * -n1 + 1.0).is_sign_negative()
            || (r * -n2 + 1.0).is_sign_negative();
        if outside {
            return None;
        }
        Some((r * n1, u))
    }

    /// Share of the ray `p0 → p1` before it crosses the wall in the XZ plane.
    pub(crate) fn crossing(&self, p0: V3, p1: V3) -> Option<f32> {
        self.meet(0, p0, p1).map(|(share, _)| share)
    }

    /// Fraction of light passing a soft wall hit near an endpoint.
    pub fn transmission(&self, u: f32) -> f32 {
        let x = (0.5 - (u - 0.5).abs()) * self.length / 0.5;
        1.0 - if (x - 1.0).is_sign_negative() { x } else { 1.0 }
    }

    /// Whether `p` lies within the tolerance of an endpoint in the XZ plane.
    fn touches_end(&self, p: V3) -> bool {
        self.segments[0][..2].iter().any(|&end| {
            let v = sub(p, end);
            JUNCTION_TOLERANCE > dot([v[0], 0.0, v[2]], [v[0], 0.0, v[2]])
        })
    }

    /// Whether `p` lies on the wall.
    fn contains(&self, p: V3) -> bool {
        let [a, b, _] = self.segments[0];
        let (pa, pb) = (sub(p, a), sub(p, b));
        self.length + JUNCTION_TOLERANCE > dot(pa, pa).sqrt() + dot(pb, pb).sqrt()
    }
}

/// Count walls meeting each end, including the wall itself. Add 1 per shared
/// end and 100 per wall passing through that end.
pub fn count_junctions(walls: &mut [WallOccluder]) {
    for i in 0..walls.len() {
        for end in 0..2 {
            let p = walls[i].segments[0][end];
            let mut count = 0u32;
            for other in walls.iter() {
                if other.touches_end(p) {
                    count += 1;
                } else if other.contains(p) {
                    count += 100;
                }
            }
            walls[i].junctions[end] = count;
        }
    }
}

/// Light factor left by walls in `list` on the ray from the light `p0` to
/// the sample `p1`, or `None` if the ray hits no wall.
pub fn trace_walls(
    walls: &[WallOccluder],
    list: &[usize],
    p0: V3,
    p1: V3,
    soft: bool,
    skip: bool,
) -> Option<f32> {
    let mut visible = 1.0f32;
    let mut hit = false;
    let (mut crossed, mut junction) = (0u32, 0u32);
    for &index in list {
        let wall = &walls[index];
        if skip && wall.skippable {
            continue;
        }
        let Some(u) = wall.intersect(usize::from(soft), p0, p1) else {
            continue;
        };
        let k = if soft { wall.transmission(u) } else { 0.0 };
        hit = true;
        if k > VISIBLE_MIN {
            crossed += 1;
            junction = junction.max(wall.junctions[if 0.5 > u { 0 } else { 1 }]);
        }
        visible = if k > visible { visible } else { k };
        if VISIBLE_MIN > k {
            return Some(visible);
        }
    }
    if junction > crossed {
        visible = 0.0;
    }
    hit.then_some(visible)
}

/// A group of object occluders inside a bounding sphere (64 bytes at `+0x10`).
#[derive(Clone, Debug, PartialEq)]
pub struct OccluderCluster {
    /// Native id of the object the occluders belong to, when known.
    pub owner: Option<u64>,
    /// Sphere centre.
    pub center: V3,
    /// Squared radius (`+0x10`).
    pub radius_squared: f32,
    /// Squared radius plus 0.8 (`+0x20`), used to pick clusters per chunk.
    pub reach_squared: f32,
    /// Member occluders (`+0x30`..`+0x34`).
    pub members: Vec<usize>,
}

impl OccluderCluster {
    /// Group one object's occluders around the bounding box of their points.
    pub fn new(occluders: &[ObjectOccluder], members: Vec<usize>) -> Self {
        let (mut low, mut high) = ([16_777_216.0f32; 3], [-16_777_216.0f32; 3]);
        for &m in &members {
            for p in occluders[m].bound_points() {
                for i in 0..3 {
                    low[i] = minps(p[i], low[i]);
                    high[i] = maxps(p[i], high[i]);
                }
            }
        }
        let span = sub(high, low);
        let diagonal = dot(span, span).sqrt();
        let sum = add(high, low);
        let radius = diagonal * 0.5;
        let reach = radius + 0.8;
        Self {
            owner: None,
            center: scale(sum, 0.5),
            radius_squared: radius * radius,
            reach_squared: reach * reach,
            members,
        }
    }
}

/// Mean position of a chunk's samples.
pub fn sample_centroid(samples: &[Sample]) -> V3 {
    let mut sum = [0.0; 3];
    for s in samples {
        sum = add(s.position, sum);
    }
    let n = samples.len() as u32 as f32;
    [sum[0] / n, sum[1] / n, sum[2] / n]
}

/// Build one list per light of walls between the chunk centre and the light.
/// Test each wall with an extension of 0.7072.
pub fn chunk_walls(walls: &[WallOccluder], center: V3, light: V3) -> Vec<usize> {
    (0..walls.len())
        .filter(|&j| walls[j].intersect(2, center, light).is_some())
        .collect()
}

/// Build one list per light of clusters intersected by the line from the
/// chunk centre to the light. Keep a cluster if it contains the light or
/// lies on the chunk's side of the light.
pub fn chunk_clusters(clusters: &[OccluderCluster], center: V3, light: V3) -> Vec<usize> {
    let d = sub(light, center);
    let dd = dot(d, d);
    let inv = [d[0] / dd, d[1] / dd, d[2] / dd];
    (0..clusters.len())
        .filter(|&k| {
            let cluster = &clusters[k];
            let w = sub(cluster.center, center);
            let off = sub(scale(inv, dot(w, d)), w);
            if !(dot(off, off) - cluster.reach_squared).is_sign_negative() {
                return false;
            }
            let to = sub(light, cluster.center);
            if cluster.reach_squared > dot(to, to) {
                return true;
            }
            dot(sub(cluster.center, light), d).is_sign_negative()
        })
        .collect()
}

/// Multiply the transmissions of object occluders in clusters crossed by
/// the line `p0 → p1`. Stop when the product is at most [`VISIBLE_MIN`].
pub fn trace_objects(
    clusters: &[OccluderCluster],
    list: &[usize],
    p0: V3,
    p1: V3,
    mut transmission: impl FnMut(usize) -> f32,
) -> f32 {
    let d = sub(p1, p0);
    let dd = dot(d, d);
    let inv = [d[0] / dd, d[1] / dd, d[2] / dd];
    let mut visible = 1.0f32;
    for &index in list {
        let cluster = &clusters[index];
        let w = sub(cluster.center, p0);
        let along = dot(w, d);
        let off = sub(scale(inv, along), w);
        if !(dot(off, off) - cluster.radius_squared).is_sign_negative() {
            continue;
        }
        for &member in &cluster.members {
            visible *= transmission(member);
            if VISIBLE_MIN >= visible {
                return visible;
            }
        }
    }
    visible
}

/// Smallest `|N·d|` a ray needs to cross an occluder plane.
pub const PLANE_PARALLEL: f32 = 0.0001;

/// `maxps a, b`.
fn maxps(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}

/// `minps a, b`.
fn minps(a: f32, b: f32) -> f32 {
    if a < b {
        a
    } else {
        b
    }
}

/// Intersect `p0 → p1` (`d = p1 − p0`, `r = 1/(N·d)`) with
/// the plane through `point`. Writes the hit relative to `point` whenever
/// the hit is not behind `p0`, even when it lies past `p1`.
fn cross_plane(normal: V3, point: V3, p0: V3, p1: V3, d: V3, r: f32, out: &mut V3) -> bool {
    let t = (0.0 - dot(sub(p0, point), normal)) * r;
    if 0.0 > t {
        return false;
    }
    let hit = add(scale(d, t), p0);
    *out = sub(hit, point);
    let far = dot(sub(p1, hit), d);
    far.partial_cmp(&0.0) != Some(std::cmp::Ordering::Less)
}

/// Intersect a segment with one plane or two parallel planes.
fn cross_planes(normal: V3, points: &[V3], p0: V3, p1: V3, outs: &mut [V3]) -> bool {
    let d = sub(p1, p0);
    let dn = dot(normal, d);
    if PLANE_PARALLEL > maxps(-dn, dn) {
        return false;
    }
    let r = rcp(dn);
    let mut any = false;
    for (point, out) in points.iter().zip(outs.iter_mut()) {
        any |= cross_plane(normal, *point, p0, p1, d, r, out);
    }
    any
}

/// An object occluder shape: the member type of [`OccluderCluster`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ObjectOccluder {
    /// `Lighting/Lighting3DOccluderRect`.
    Rect {
        /// `+0x10 != 0`: a slab between two planes.
        slab: bool,
        /// Plane points `+0x70`, `+0x80`.
        points: [V3; 2],
        /// Plane normal `+0x90`.
        normal: V3,
        /// Rectangle axes `+0xA0`, `+0xB0`.
        axes: [V3; 2],
        /// Half sizes `+0xD0`: the first plane in lanes 0–1, the second in 2–3.
        half: [f32; 4],
        /// Hit offsets kept when a plane is missed, `+0xE0`, `+0xF0`.
        missed: [V3; 2],
        /// Corner in lot space `+0x60`.
        corner: V3,
        /// Sizes `+0xC0`, `+0xC4`.
        sizes: [f32; 2],
        /// Slab thickness `+0x10`.
        thickness: f32,
    },
    /// `Lighting/3DDiscOccluder`.
    Disc {
        /// `+0x10 != 0`: a slab between two planes.
        slab: bool,
        /// Plane points `+0x20`, `+0x30`.
        points: [V3; 2],
        /// Plane normal `+0x40`.
        normal: V3,
        /// Squared radius `+0x70`.
        radius_squared: f32,
        /// Hit offsets kept when a plane is missed, `+0x80`, `+0x90`.
        missed: [V3; 2],
        /// Normal as the record gives it, normalised (`+0x60`).
        local_normal: V3,
        /// Slab thickness `+0x10`.
        thickness: f32,
    },
}

impl ObjectOccluder {
    /// Virtual method `+0x14` gives the light passing a rectangle or disc
    /// between `p0` and `p1`.
    pub fn transmission(&self, p0: V3, p1: V3) -> f32 {
        match *self {
            Self::Rect {
                slab,
                points,
                normal,
                axes,
                half,
                missed,
                ..
            } => {
                let mut hits = missed;
                let planes = if slab { 2 } else { 1 };
                if !cross_planes(normal, &points[..planes], p0, p1, &mut hits[..planes]) {
                    return 1.0;
                }
                let q = [
                    dot(axes[0], hits[0]),
                    dot(axes[1], hits[0]),
                    dot(axes[0], hits[1]),
                    dot(axes[1], hits[1]),
                ];
                let f: Vec<f32> = (0..2 * planes)
                    .map(|i| {
                        let m = maxps(-q[i], q[i]);
                        let v = 1.0 - ((m - half[i]) + 0.15) * 2.0;
                        minps(maxps(v, 0.0), 1.0)
                    })
                    .collect();
                let first = 1.0 - f[1] * f[0];
                if slab {
                    (1.0 - f[3] * f[2]) * first
                } else {
                    first
                }
            }
            Self::Disc {
                slab,
                points,
                normal,
                radius_squared,
                missed,
                ..
            } => {
                let mut hits = missed;
                let planes = if slab { 2 } else { 1 };
                if !cross_planes(normal, &points[..planes], p0, p1, &mut hits[..planes]) {
                    return 1.0;
                }
                let g = |h: V3| ((dot(h, h) - radius_squared) + 0.0625) * 4.0;
                if slab {
                    let a = minps(maxps(g(hits[0]), 0.0), 1.0);
                    let b = minps(maxps(g(hits[1]), 0.0), 1.0);
                    b * a
                } else {
                    let v = maxps(0.0, g(hits[0]));
                    if 1.0 < v {
                        1.0
                    } else {
                        v
                    }
                }
            }
        }
    }
}

/// `(x·r0 + y·r1) + z·r2`: a direction in lot space.
pub(crate) fn rotate(m: [V3; 4], v: V3) -> V3 {
    add(add(scale(m[0], v[0]), scale(m[1], v[1])), scale(m[2], v[2]))
}

/// Unit vector with the two-step `rsqrtps` of the occluder setters.
fn normalize(v: V3) -> V3 {
    scale(v, rsqrt(dot(v, v), 2))
}

impl ObjectOccluder {
    /// Convert a `LITE` rectangle to lot space `m`. The record stores
    /// `corner` (words 1–3), normal (4–6), axes `u` (7–9) and `v` (10–12)
    /// and slab thickness (13). Axis lengths are the reciprocal sizes.
    pub fn rect(corner: V3, normal: V3, u: V3, v: V3, thickness: f32, m: [V3; 4]) -> Self {
        let normal = rotate(m, normalize(normal));
        let size = |a: V3| rcp2(dot(a, a).sqrt());
        let (su, sv) = (size(u), size(v));
        let (nu, nv) = (normalize(u), normalize(v));
        let axes = [rotate(m, nu), rotate(m, nv)];
        let center = add(add(scale(nu, su * 0.5), corner), scale(nv, sv * 0.5));
        let p1 = transform(m, center);
        let normal = normalize(normal);
        let p2 = add(scale(normal, thickness), p1);
        let missed = |p: V3| {
            let a = sub(p, scale(scale(axes[0], su), 2.0));
            sub(a, scale(scale(axes[1], sv), 2.0))
        };
        let (hu, hv) = (su * 0.5, sv * 0.5);
        Self::Rect {
            slab: thickness != 0.0,
            points: [p1, p2],
            normal,
            axes,
            half: [hu, hv, hu, hv],
            missed: [missed(p1), missed(p2)],
            corner: transform(m, corner),
            sizes: [su, sv],
            thickness,
        }
    }

    /// A `LITE` disc record in lot space `m` with centre (words
    /// 1–3), normal (4–6), squared radius (7), slab thickness (13).
    pub fn disc(center: V3, normal: V3, radius_squared: f32, thickness: f32, m: [V3; 4]) -> Self {
        let c = transform(m, center);
        let local_normal = normalize(normal);
        let n = normalize(rotate(m, local_normal));
        let p2 = add(scale(n, thickness), c);
        let axis = if n[1] > n[0] && n[2] > n[0] {
            [1.0, 0.0, 0.0]
        } else if n[0] > n[1] && n[2] > n[1] {
            [0.0, 1.0, 0.0]
        } else if n[0] > n[2] && n[1] > n[2] {
            [0.0, 0.0, 1.0]
        } else {
            [0.0; 3]
        };
        let cross = [
            axis[2] * n[1] - axis[1] * n[2],
            axis[0] * n[2] - axis[2] * n[0],
            axis[1] * n[0] - axis[0] * n[1],
        ];
        let edge = scale(cross, radius_squared * 5.0);
        Self::Disc {
            slab: thickness != 0.0,
            points: [c, p2],
            normal: n,
            radius_squared,
            missed: [add(c, edge), add(edge, p2)],
            local_normal,
            thickness,
        }
    }
}

impl ObjectOccluder {
    /// Points that virtual method `+0x20` adds to the bounding box of a
    /// rectangle or disc.
    pub fn bound_points(&self) -> Vec<V3> {
        match *self {
            Self::Rect {
                corner,
                sizes,
                axes,
                ..
            } => {
                let a = scale(axes[0], sizes[0]);
                let b = scale(axes[1], sizes[1]);
                vec![
                    corner,
                    add(a, corner),
                    add(b, corner),
                    add(add(a, corner), b),
                ]
            }
            Self::Disc {
                points,
                radius_squared,
                local_normal: n,
                ..
            } => {
                let c = points[0];
                let r = radius_squared.sqrt();
                let a = [n[1], n[0], n[2]];
                let u = normalize([
                    n[2] * a[1] - n[1] * a[2],
                    n[0] * a[2] - n[2] * a[0],
                    n[1] * a[0] - n[0] * a[1],
                ]);
                let v = scale(
                    [
                        n[2] * u[1] - n[1] * u[2],
                        n[0] * u[2] - n[2] * u[0],
                        n[1] * u[0] - n[0] * u[1],
                    ],
                    r,
                );
                let ru = scale(u, r);
                vec![add(ru, c), sub(c, ru), add(v, c), sub(c, v)]
            }
        }
    }
}

impl ObjectOccluder {
    /// Points whose cells the occluder marks for the near-light pass, in
    /// the frame of the occluder, and whether a disc's helper axis was not
    /// determined (its normal is equally far along x and z; the game then
    /// reads undefined values, here the x axis is used).
    ///
    /// A rectangle gives its corner and the corner moved along one and both
    /// unit axes, so the marks cover one square metre from the corner
    /// whatever the size; a slab adds the same points moved across its
    /// thickness. A disc gives four points on its rim along two directions
    /// built from its normal.
    pub fn marker_points(&self) -> (Vec<V3>, bool) {
        match *self {
            Self::Rect {
                corner,
                axes,
                normal,
                thickness,
                ..
            } => {
                let base = [
                    corner,
                    add(corner, axes[0]),
                    add(corner, axes[1]),
                    add(add(corner, axes[0]), axes[1]),
                ];
                let mut points = base.to_vec();
                if thickness != 0.0 {
                    let lift = scale(normal, thickness);
                    points.extend(base.map(|p| add(p, lift)));
                }
                (points, false)
            }
            Self::Disc {
                points,
                normal: n,
                radius_squared,
                ..
            } => {
                let c = points[0];
                let r = radius_squared.sqrt();
                let (a, z) = (n[0].abs(), n[2].abs());
                // The fourth lane of the normal is zero in lot space.
                let (helper, undetermined) = if z > a && z > 0.0 {
                    ([1.0, 0.0, 0.0], false)
                } else if a > 0.0 && a > z {
                    ([0.0, 1.0, 0.0], false)
                } else {
                    ([1.0, 0.0, 0.0], true)
                };
                let cross = |p: V3, q: V3| {
                    [
                        p[1] * q[2] - p[2] * q[1],
                        p[2] * q[0] - p[0] * q[2],
                        p[0] * q[1] - p[1] * q[0],
                    ]
                };
                let w1 = cross(helper, n);
                let w2 = cross(w1, n);
                let (e1, e2) = (scale(w1, r), scale(w2, r));
                (
                    vec![add(c, e1), sub(c, e1), add(c, e2), sub(c, e2)],
                    undetermined,
                )
            }
        }
    }
}

/// Cell rectangle `[x0, z0, x1, z1]` of marker points already in solver
/// cells: each coordinate truncates towards zero, and the bounds compare as
/// unsigned values starting from `[80, 80, 0, 0]`, so a negative
/// coordinate leaves the low bound alone and pushes the high bound past
/// any lot.
pub fn marker_rect(points: &[V3]) -> [u32; 4] {
    let mut r = [80u32, 80, 0, 0];
    for p in points {
        let x = p[0] as i64 as u32;
        let z = p[2] as i64 as u32;
        r = [r[0].min(x), r[1].min(z), r[2].max(x), r[3].max(z)];
    }
    r
}

/// Smoothing passes over a finished level-2 lightmap.
pub const LIGHTMAP_SMOOTH_PASSES: u32 = 2;

/// Per-byte average rounding up: `(a | b) − ((a ^ b) >> 1 & 0x7F7F7F7F)`.
fn average_up(a: u32, b: u32) -> u32 {
    (a | b).wrapping_sub((a ^ b) >> 1 & 0x7f7f_7f7f)
}

/// Smooth a single part using the default filter mode 0. Apply the
/// `[1, 2, 1]` filter in place along rows and then down columns over the
/// inclusive texel rectangle `[x0, y0, x1, y1]` of an atlas `stride` texels
/// wide.
pub fn smooth_region(atlas: &mut [u32], stride: usize, region: [u32; 4]) {
    let [x0, y0, x1, y1] = region.map(|v| v as usize);
    let at = |x: usize, y: usize| y * stride + x;
    for y in y0..=y1 {
        let mut prev = atlas[at(x0, y)];
        for x in x0..x1 {
            let m = average_up(atlas[at(x + 1, y)], prev);
            let cur = atlas[at(x, y)];
            atlas[at(x, y)] = average_up(cur, m);
            prev = cur;
        }
        let cur = atlas[at(x1, y)];
        atlas[at(x1, y)] = average_up(average_up(cur, prev), cur);
    }
    let row = |atlas: &[u32], y: usize| atlas[at(x0, y)..=at(x1, y)].to_vec();
    let mut above = row(atlas, y0);
    for y in y0..y1 {
        let original = row(atlas, y);
        for (i, x) in (x0..=x1).enumerate() {
            let m = average_up(above[i], atlas[at(x, y + 1)]);
            atlas[at(x, y)] = average_up(m, atlas[at(x, y)]);
        }
        above = original;
    }
    for (i, x) in (x0..=x1).enumerate() {
        let cur = atlas[at(x, y1)];
        atlas[at(x, y1)] = average_up(average_up(above[i], cur), cur);
    }
}

/// Apply [`LIGHTMAP_SMOOTH_PASSES`] passes over every part's region.
pub fn smooth_lightmap(atlas: &mut [u32], stride: usize, regions: &[[u32; 4]]) {
    for _ in 0..LIGHTMAP_SMOOTH_PASSES {
        for &region in regions {
            smooth_region(atlas, stride, region);
        }
    }
}

/// Least colour sum a light needs to join a room.
pub const LIGHT_MIN_COLOR: f32 = 0.003;

/// A registered light joins the room when its entry belongs to that room
/// (`+0x1C`), its owner has flag `+0x90 & 2`, the light emits (`+0x100 & 0x20`),
/// its colour `+0xE0` sums to at least [`LIGHT_MIN_COLOR`] and its kind
/// `+0xB0` is at least 3. Owners with `+0x90 & 4` only supply bare bulbs
/// (kind 11).
pub fn room_takes_light(
    entry_room: u32,
    room: u32,
    owner_flags: u32,
    light_flags: u32,
    color: V3,
    kind: i32,
) -> bool {
    entry_room == room
        && owner_flags & 2 != 0
        && light_flags & 0x20 != 0
        && dot([1.0; 3], color) >= LIGHT_MIN_COLOR
        && kind >= 3
        && (owner_flags & 4 == 0 || kind == 11)
}

/// A room's occluders as its tracer (`+0x30`) holds them.
#[derive(Clone, Copy, Debug)]
pub struct RoomOccluders<'a> {
    /// Wall occluders (`+0`).
    pub walls: &'a [WallOccluder],
    /// Soft walls (`+0x639`).
    pub soft: bool,
    /// Object clusters (`+0x10`).
    pub clusters: &'a [OccluderCluster],
    /// The shapes cluster members index.
    pub objects: &'a [ObjectOccluder],
}

/// Sum contributions at each chunk sample from room lights (`+0xC8`) at
/// positions `lights`. `color(light, sample)` corresponds to virtual method
/// `+0x4C`. The two `passes` flags control wall and object occlusion in that
/// order. With a pass enabled and at least 4 samples, choose occluders per
/// light from the chunk centre. Otherwise test every wall and cluster.
pub fn light_chunk(
    samples: &[Sample],
    lights: &[V3],
    passes: [bool; 2],
    room: RoomOccluders,
    threshold: f32,
    mut color: impl FnMut(usize, &Sample) -> V3,
) -> Vec<V3> {
    let all_walls: Vec<usize> = (0..room.walls.len()).collect();
    let all_clusters: Vec<usize> = (0..room.clusters.len()).collect();
    let mut wall_lists = vec![all_walls; lights.len()];
    let mut cluster_lists = vec![all_clusters; lights.len()];
    if (passes[0] || passes[1]) && samples.len() >= 4 {
        let center = sample_centroid(samples);
        for (i, &light) in lights.iter().enumerate() {
            if passes[0] {
                wall_lists[i] = chunk_walls(room.walls, center, light);
            }
            if passes[1] {
                cluster_lists[i] = chunk_clusters(room.clusters, center, light);
            }
        }
    }
    samples
        .iter()
        .map(|sample| {
            let p1 = sample.position;
            let colors: Vec<V3> = (0..lights.len()).map(|i| color(i, sample)).collect();
            sum_lights(colors, threshold, |i| {
                let p0 = lights[i];
                let walls = if passes[0] {
                    trace_walls(room.walls, &wall_lists[i], p0, p1, room.soft, true)
                } else {
                    None
                };
                let objects = passes[1].then(|| {
                    trace_objects(room.clusters, &cluster_lists[i], p0, p1, |m| {
                        room.objects[m].transmission(p0, p1)
                    })
                });
                light_visibility(walls, objects)
            })
        })
        .collect()
}

/// Light factor after the wall and object passes, or `None` if the light
/// is hidden.
pub fn light_visibility(walls: Option<f32>, objects: Option<f32>) -> Option<f32> {
    let mut k = 1.0f32;
    for v in [walls, objects].into_iter().flatten() {
        k *= v;
        if VISIBLE_MIN > k {
            return None;
        }
    }
    Some(k)
}

/// `Spot` cone fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpotCone {
    /// World axis `+0x170`.
    pub axis: V3,
    /// `+0x158`: cosine of the cone angle plus 12 degrees.
    pub outer_cos: f32,
    /// `+0x154`: inverse of the soft edge width in cosine.
    pub inverse_width: f32,
}

/// `ShadedLamp` shade fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LampShade {
    /// World axis `+0x1A0`; `+0x190` is its negation.
    pub up: V3,
    /// `+0x174`, compared along [`LampShade::up`].
    pub up_cos: f32,
    /// `+0x170`, compared along the negated axis.
    pub down_cos: f32,
    /// Shade colour `+0x150`.
    pub color: V3,
    /// `+0x178`, the record's word at byte 0x30: the shade colour scale
    /// the directional maps use (the room evaluate uses 1).
    pub strength: f32,
}

impl LampShade {
    /// Tint for the direction `v` from the lamp to the point, with the
    /// shade colour scaled by `s`.
    fn tint(self, v: V3, s: f32) -> V3 {
        let down = scale(self.up, -1.0);
        let a = (dot(self.up, v) - self.up_cos) * SHADE_SLOPE;
        let b = (dot(down, v) - self.down_cos) * SHADE_SLOPE;
        let shade = scale(self.color, s);
        if a >= 1.0 || b >= 1.0 {
            [1.0; 3]
        } else if a <= 0.0 && b <= 0.0 {
            shade
        } else {
            let m = if a > 0.0 { a } else { b };
            [
                shade[0] * (1.0 - m) + m,
                shade[1] * (1.0 - m) + m,
                shade[2] * (1.0 - m) + m,
            ]
        }
    }
}

impl SpotCone {
    /// Soft cone edge for the direction `v` from the spot to the point.
    fn edge(self, v: V3) -> f32 {
        ((dot(self.axis, v) - self.outer_cos) * self.inverse_width).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rig_ids_fold_wide_names_without_converting_to_utf8() {
        assert_eq!(light_rig_id("CAS".encode_utf16()), 0x3a97_a3bc);
        assert_eq!(light_rig_id("PieMenu".encode_utf16()), 0x8ed0_d624);
        assert_eq!(light_rig_id([]), 0x811c_9dc5);
        assert_eq!(light_rig_id([0xd801]), 0x050c_5d1f ^ 0xd801);
    }

    #[test]
    fn rooms_above_the_shown_level_and_lower_ordinary_rooms_need_no_solve() {
        assert!(room_ready(1, 0, false, false));
        assert!(room_ready(-1, 0, false, false));
        assert!(room_ready(-1, 0, true, false));
        assert!(!room_ready(0, 0, false, false));
        assert!(!room_ready(0, 0, true, false));
        assert!(!room_ready(0, 1, true, false));
        assert!(room_ready(0, 0, false, true));
    }

    #[test]
    fn only_shown_rooms_of_an_active_solver_go_past_detail_0() {
        assert_eq!(target_detail(1, 0, false, false, 2), 0);
        assert_eq!(target_detail(-1, 0, true, false, 2), 0);
        assert_eq!(target_detail(-1, 0, false, false, 2), 0);
        assert_eq!(target_detail(0, 0, false, false, 2), 0);
        assert_eq!(target_detail(0, 0, false, true, GLOBAL_DETAIL), 2);
        assert_eq!(target_detail(0, 1, true, true, GLOBAL_DETAIL), 2);
        assert_eq!(target_detail(1, 0, false, true, GLOBAL_DETAIL), 0);
        assert_eq!(target_detail(-1, 0, false, true, GLOBAL_DETAIL), 0);
        assert_eq!(target_detail(-1, 0, true, true, GLOBAL_DETAIL), 0);
        assert_eq!(detail_class(1, 0, false), 2);
        assert_eq!(detail_class(-1, 0, true), 2);
        assert_eq!(detail_class(-1, 0, false), 1);
        assert_eq!(detail_class(0, 1, true), 0);
    }

    #[test]
    fn solvers_without_tiles_are_ready_and_level_solvers_need_textures() {
        let solver = Solver {
            has_tiles: false,
            level: 0,
            textures: false,
        };
        assert!(solver.ready([false].into_iter()));
        let solver = Solver {
            has_tiles: true,
            ..solver
        };
        assert!(!solver.ready([true].into_iter()));
        let basement = Solver {
            level: -1,
            ..solver
        };
        assert!(basement.ready([true].into_iter()));
        assert!(!basement.ready([true, false].into_iter()));
    }

    #[test]
    fn lightmap_sizes_round_to_powers_of_two() {
        assert_eq!(texture_extent(0), 16);
        assert_eq!(texture_extent(17), 32);
        assert_eq!(texture_extent(1024), 1024);
        assert_eq!(texture_extent(1025), 2048);
        assert_eq!(texture_extent(9000), 2048);
        assert_eq!(DETAILS[2].texture_size(true, 0, 0), [512, 256]);
        assert_eq!(DETAILS[1].texture_size(false, 40, 30), [128, 64]);
        assert_eq!(DETAILS[2].texture_size(false, 64, 64), [512, 256]);
        assert_eq!(DETAILS[0].light_threshold(), 2.0 * (3.0 / 255.0));
    }

    #[test]
    fn shown_levels_and_pass_flags() {
        assert!(accepts_shown_level(-1, -1, 2));
        assert!(accepts_shown_level(3, -1, 2));
        assert!(!accepts_shown_level(4, -1, 2));
        assert!(!accepts_shown_level(-2, -1, 2));
        assert!(!pass_flag(0, 0, false));
        assert!(pass_flag(1, 0, false));
        assert!(pass_flag(2, 2, false));
        assert!(!pass_flag(2, 2, true));
        assert!(!pass_flag(0, 4, false));
    }
    #[test]
    fn point_lights_follow_the_bare_bulb_formula() {
        let light = Light {
            position: [0.0, 2.0, 0.0],
            intensity: 4.0,
            gain: 1.0,
            color: [1.0, 0.5, 0.25],
        };
        let up = [0.0, 1.0, 0.0];
        let lit = light.bare_bulb([0.0; 3], up, 0.0);
        let value = 4.0 * (1.0 / 4.0) * LIGHT_SCALE;
        assert!((lit[0] - value).abs() < 1e-6);
        assert!((lit[1] - value * 0.5).abs() < 1e-6);
        assert_eq!(light.bare_bulb([0.0; 3], [0.0, -1.0, 0.0], 0.0), [0.0; 3]);
        let half = light.bare_bulb([0.0; 3], [0.0, -1.0, 0.0], 0.5);
        assert_eq!(half, [0.0; 3]);
        let near = Light {
            intensity: 1000.0,
            ..light
        };
        assert_eq!(near.bare_bulb([0.0; 3], up, 0.0)[0], LIGHT_LIMIT);
    }

    #[test]
    fn objects_outdoors_take_the_brightest_lamps_near_them() {
        let bulb = |position, intensity, on| RoomLight {
            light: Light {
                position,
                intensity,
                gain: 1.,
                color: [1.; 3],
            },
            shape: LightShape::BareBulb,
            state: LightState::new(11, [1.; 3], on),
        };
        let above = bulb([0., 2., 0.], 20., true);
        let aside = bulb([2., 0., 0.], 40., true);
        let off = bulb([0., 1., 0.], 20., false);
        let far = bulb([0., 0., 40.], 20., true);
        let lamps = outdoor_lamps(&[above, aside, off, far], [0.; 3], false);
        assert_eq!(lamps.len(), 2);
        let near = |a: V3, b: V3| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-3);
        assert!(near(lamps[0].direction, [1., 0., 0.]), "{lamps:?}");
        assert!(near(lamps[1].direction, [0., 1., 0.]), "{lamps:?}");
        assert!(near(lamps[0].color, aside.basis_color([0.; 3])));

        // A character keeps the angle of light from the side only.
        let slanted = bulb([2., 2., 0.], 40., true);
        let lamps = outdoor_lamps(&[slanted], [0.; 3], true);
        let expected = normalize([1., 0.5, 0.]);
        assert!(near(lamps[0].direction, expected), "{lamps:?}");

        // Nine lamps on one side light it no more than the brightest seven may.
        let lamps = outdoor_lamps(&[aside; 9], [0.; 3], false);
        assert_eq!(lamps.len(), OUTDOOR_LAMPS);
        let sum: f32 = lamps.iter().map(|lamp| lamp.color[0]).sum();
        assert!((sum - 1.5).abs() < 1e-3, "{sum}");
    }

    #[test]
    fn spot_cone_and_lamp_shade_tint_the_light() {
        let light = Light {
            position: [0.0, 2.0, 0.0],
            intensity: 4.0,
            gain: 1.0,
            color: [1.0; 3],
        };
        let up = [0.0, 1.0, 0.0];
        let cone = SpotCone {
            axis: [0.0, -1.0, 0.0],
            outer_cos: 0.5,
            inverse_width: 4.0,
        };
        let bulb = light.bare_bulb([0.0; 3], up, 0.0);
        assert_eq!(light.spot([0.0; 3], up, 0.0, cone), bulb);
        let away = SpotCone {
            axis: [0.0, 1.0, 0.0],
            ..cone
        };
        assert_eq!(light.spot([0.0; 3], up, 0.0, away), [0.0; 3]);
        let shade = LampShade {
            up: [0.0, 1.0, 0.0],
            up_cos: 0.9,
            down_cos: 0.7,
            color: [0.5; 3],
            strength: 1.0,
        };
        assert_eq!(light.shaded_lamp([0.0; 3], up, 0.0, shade), bulb);
        let side = light.shaded_lamp([2.0, 2.0, 0.0], [-1.0, 0.0, 0.0], 0.0, shade);
        let side_bulb = light.bare_bulb([2.0, 2.0, 0.0], [-1.0, 0.0, 0.0], 0.0);
        assert!((side[0] - side_bulb[0] * 0.5).abs() < 1e-6);
    }
    #[test]
    fn tube_and_area_lights_use_the_nearest_point() {
        let light = Light {
            position: [0.0, 2.0, 0.0],
            intensity: 4.0,
            gain: 1.0,
            color: [1.0; 3],
        };
        let up = [0.0, 1.0, 0.0];
        let tube = TubeAxis {
            end: [4.0, 2.0, 0.0],
            length: 4.0,
        };
        let below = light.tube([2.0, 0.0, 0.0], up, 0.0, tube);
        assert!((below[0] - 4.0 * 0.25 * LIGHT_SCALE).abs() < 1e-6);
        let past = light.tube([6.0, 0.0, 0.0], up, 0.0, tube);
        let corner = 4.0 * (1.0 / 8.0) * LIGHT_SCALE * std::f32::consts::FRAC_1_SQRT_2;
        assert!((past[0] - corner).abs() < 1e-6);
        let area = AreaShape {
            x: [1.0, 0.0, 0.0],
            y: [0.0, 0.0, 1.0],
            normal: [0.0, 1.0, 0.0],
            extent: AreaExtent::Rect { half: [1.0, 1.0] },
        };
        let under = light.area([0.5, 0.0, 0.0], area);
        assert!((under[0] - 4.0 * 0.25 * LIGHT_SCALE).abs() < 1e-6);
        assert_eq!(light.area([0.0, 4.0, 0.0], area), [0.0; 3]);
        let disc = AreaShape {
            extent: AreaExtent::Disc {
                radius_squared: 1.0,
                radius: 1.0,
            },
            ..area
        };
        let far = light.area([3.0, 0.0, 0.0], disc);
        let d2 = 4.0 + 4.0;
        let expected = 4.0 / d2 * LIGHT_SCALE * (2.0 / d2.sqrt());
        assert!((far[0] - expected).abs() < 1e-6);
    }
    #[test]
    fn rectangle_window_terms() {
        let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let sun = WindowSun::new(axes, [0.0, -0.6, -0.8], [1.0; 3], [1.0; 3], None, false);
        assert!(!sun.visible);
        let overhead = WindowSun::new(axes, [0.0, -0.6, 0.8], [1.0; 3], [0.5; 3], None, false);
        assert!(!overhead.visible);
        assert_eq!(overhead.color, [0.0; 3]);
        let low = WindowSun::new(axes, [0.0, 0.6, 0.8], [1.0; 3], [0.5; 3], None, false);
        assert!(low.visible);
        assert_eq!(low.sky, [0.05, 0.15, 0.5]);
        assert_eq!(low.frame, [0.0, -4.8, -6.4]);
        let window = Window {
            position: [0.0; 3],
            axes,
            half: [1.0, 1.0],
            area: 4.0,
            shaft: 1.0,
            color: [0.7; 3],
            gain: 1.0,
            enabled: true,
            circle: false,
            sun: low,
        };
        assert_eq!(window.room_term([0.0, 0.0, -1.0]), [0.0; 3]);
        let near = window.room_term([0.0, 0.0, 0.5]);
        assert!((near[0] - 0.7 * 0.8 * 0.5).abs() < 1e-6);
        let sky = window.sky_term([0.0, 0.0, 2.0]);
        let l = 0.12 * 0.5 + 0.67 * 0.15 + 0.21 * 0.05;
        let soft = (0.05 - l) * 0.5 + l;
        let expected = (soft * 0.5 + 0.5 * 0.2) * 1.0 * 4.0 * 5.0 * (13.0 / 15.0);
        assert!((sky[0] - expected).abs() < 1e-5);
        assert_eq!(window.sky_term([0.0, 0.0, 20.0]), [0.0; 3]);
        let (shaft, k) = window.sun_shaft([0.0, 0.0, 1.0]);
        assert!((k - 0.505).abs() < 1e-6);
        assert!((shaft[0] - 0.5 * 64.0 * k).abs() < 1e-4);
        let (_, k) = window.sun_shaft([0.0, 0.75, 0.1]);
        assert!(k > 0.0 && k <= 1.0);
        let off = Window {
            enabled: false,
            ..window
        };
        assert_eq!(
            off.evaluate([0.0, 0.0, -1.0], [0.0, 0.0, 1.0], 0.0, false),
            [0.0; 3]
        );
    }
    #[test]
    fn circle_windows_have_no_room_term_and_softer_edges() {
        let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let sun = WindowSun::new(axes, [0.0, 0.6, 0.8], [1.0; 3], [1.0; 3], None, true);
        assert_eq!(sun.frame, [0.0, -38.4, -51.2]);
        let up = WindowSun::new(axes, [0.0, -0.6, 0.8], [1.0; 3], [1.0; 3], None, true);
        assert!(up.visible);
        let window = Window {
            position: [0.0; 3],
            axes,
            half: [1.0, 1.0],
            area: 0.0,
            shaft: 0.0,
            color: [0.7; 3],
            gain: 1.0,
            enabled: true,
            circle: true,
            sun,
        };
        assert_eq!(
            window.evaluate([0.0, 0.0, -1.0], [0.0, 0.0, 1.0], 0.0, true),
            [0.0; 3]
        );
        let (_, k) = window.sun_shaft([0.0, 0.0, 1.0]);
        assert!((k - 1.0).abs() < 1e-5);
        let (_, edge) = window.sun_shaft([0.0, 1.75, 1.0]);
        assert!((edge - 0.5).abs() < 1e-5);
    }
    #[test]
    fn texels_are_compressed_shaded_and_packed() {
        assert_eq!(pack_argb([1.0, 0.0, 0.0, 0.0]), 0x00FF_0000);
        assert_eq!(pack_argb([0.5, 0.25, 0.75, 1.0]), 0xFF80_40BF);
        assert_eq!(compress([0.01, 0.0, 0.0]), [0.01, 0.0, 0.0]);
        let c = compress([3.0, 3.0, 3.0]);
        let expected = 3.0 * ((2.0 / (1.0 + (-3.0f64).exp()) - 1.0) / 3.0) as f32;
        assert!((c[0] - expected).abs() < 1e-6);
        let pass = PassAmbient {
            height: 0.0,
            color: None,
        };
        assert_eq!(
            shade_texel([2.0, 0.5, 0.0], 0.0, true, 1.0, pass),
            [1.0, 0.5, 0.0, 0.0]
        );
        let dark = shade_texel([0.0; 3], 0.75, false, 1.0, pass);
        assert_eq!(dark[..3], [0.0; 3]);
        assert!((dark[3] - 0.92).abs() < 1e-6);
        assert_eq!(shade_texel([0.0; 3], 3.0, false, 1.0, pass)[3], 1.0);
        let lit = shade_texel(
            [0.0; 3],
            0.0,
            false,
            1.0,
            PassAmbient {
                height: 0.0,
                color: Some([0.5, 0.0, 0.0]),
            },
        );
        assert!((lit[0] - 0.84 * 0.5).abs() < 1e-6);
    }
    #[test]
    fn light_sums_skip_dim_and_hidden_lights() {
        let colors = [[0.001, 0.0, 0.0], [0.5, 0.5, 0.5], [1.0, 0.0, 0.0]];
        let threshold = DETAILS[0].light_threshold();
        let sum = sum_lights(colors, threshold, |i| (i != 2).then_some(0.5));
        assert_eq!(sum, [0.25, 0.25, 0.25]);
        let all = sum_lights(colors, 0.0, |_| Some(1.0));
        assert!((all[0] - 1.501).abs() < 1e-6 && all[1] == 0.5);
    }
    #[test]
    fn wall_chunks_add_a_border_texel_and_samples_follow_the_wall() {
        let detail = WallDetail {
            size: [12, 8],
            chunk: [4, 4],
            origin: [100, 200],
            rect: [0; 4],
        };
        let wall = WallPart {
            start: [0.0, 0.0, 0.0],
            direction: [4.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0, 0.0],
            rows: 2,
            details: [detail; 3],
            kind: 0,
            cell: [0, 0],
            height: 0.0,
            layers: [false; 7],
        };
        assert_eq!(wall.chunks(), 6);
        assert_eq!(wall.chunk_samples(0, 0).len(), 16);
        assert_eq!(wall.chunk_samples(2, 0).len(), 20);
        assert_eq!(wall.chunk_samples(5, 0).len(), 25);
        let s = wall.sample(0, 0, 0);
        assert_eq!(s.position, [0.5 * 4.0 / 12.0, 0.0, 0.0]);
        assert_eq!(s.texel, [100, 207]);
        let top = wall.sample(0, 11, 8);
        assert_eq!(top.position[1], 3.0);
        assert_eq!(top.texel, [111, 199]);
        let first = wall.chunk_samples(4, 0)[0];
        assert_eq!(first.texel, [104, 203]);
    }
    #[test]
    fn floor_tiles_sample_texel_centres_with_diagonal_nudges() {
        let tile = FloorTile {
            origin: [10, 20],
            nudge_main: [0.0, 0.0],
            nudge_anti: [0.0, 0.0],
            texels: 2,
            normal: [0.0, 1.0, 0.0],
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            translation: [5.0, 0.0, 7.0],
            start: [0.0; 3],
        };
        let samples = tile.samples();
        assert_eq!(samples.len(), 4);
        assert_eq!(samples[0].position, [5.25, 0.0, 7.25]);
        assert_eq!(samples[1].position, [5.75, 0.0, 7.25]);
        assert_eq!(samples[2].position, [5.25, 0.0, 7.75]);
        assert_eq!(samples[3].texel, [11, 21]);
        assert_eq!(samples[0].normal, [0.0, 1.0, 0.0, 0.0]);
        let nudged = FloorTile {
            nudge_main: [0.1, 0.0],
            nudge_anti: [0.0, -0.1],
            ..tile
        };
        let samples = nudged.samples();
        assert_eq!(samples[0].position, [5.35, 0.0, 7.25]);
        assert_eq!(samples[1].position, [5.75, 0.0, 7.15]);
        let three = FloorTile {
            texels: 3,
            ..nudged
        }
        .samples();
        assert_eq!(three[4].position[0], 5.0 + 0.5 + 0.1);
        assert_eq!(three[4].position[2], 7.0 + 0.5 - 0.1);
    }
    fn identity() -> [V3; 4] {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]]
    }

    fn wall(kind: u32, cell: [u32; 2], span: u32) -> WallOccluder {
        WallOccluder::new(kind, cell, span, 0.0, identity(), [0.0; 3], false, false)
    }

    #[test]
    fn wall_occluders_follow_their_kind() {
        assert_eq!(wall(0, [2, 3], 4).segments[0][1], [6.0, 0.0, 3.0]);
        assert_eq!(wall(1, [2, 3], 4).segments[0][0], [2.0, 0.0, 4.0]);
        assert_eq!(wall(2, [2, 3], 4).segments[0][1], [3.0, 0.0, 7.0]);
        assert_eq!(wall(3, [2, 3], 4).segments[0][1], [2.0, 0.0, 7.0]);
        let anti = wall(4, [2, 3], 1);
        assert_eq!(anti.segments[0][..2], [[2.0, 0.0, 4.0], [3.0, 0.0, 3.0]]);
        let w = wall(0, [0, 0], 2);
        assert_eq!(w.length, 2.0);
        assert_eq!(w.segments[1][0], [-0.5, 0.0, 0.0]);
        assert_eq!(w.segments[1][1], [2.5, 0.0, 0.0]);
    }

    #[test]
    fn rays_cross_walls_in_the_ground_plane() {
        let w = wall(0, [0, 0], 2);
        let u = w.intersect(0, [0.5, 1.0, -1.0], [0.5, 5.0, 1.0]).unwrap();
        assert!((u - 0.25).abs() < 1e-6);
        assert_eq!(w.intersect(0, [3.0, 0.0, -1.0], [3.0, 0.0, 1.0]), None);
        assert!(w
            .intersect(1, [2.25, 0.0, -1.0], [2.25, 0.0, 1.0])
            .is_some());
        assert_eq!(w.intersect(0, [0.0, 0.0, 1.0], [1.0, 0.0, 1.0]), None);
        assert_eq!(w.transmission(0.5), 0.0);
        assert!((w.transmission(0.125) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn wall_traces_take_the_darkest_hit_and_close_junctions() {
        let mut walls = vec![wall(0, [0, 0], 2), wall(3, [2, 0], 2), wall(3, [0, 0], 1)];
        count_junctions(&mut walls);
        assert_eq!(walls[0].junctions, [2, 2]);
        assert_eq!(walls[1].junctions, [2, 1]);
        let all = [0, 1, 2];
        let hard = trace_walls(
            &walls,
            &all,
            [1.0, 0.0, -1.0],
            [1.0, 0.0, 1.0],
            false,
            false,
        );
        assert_eq!(hard, Some(0.0));
        assert_eq!(
            trace_walls(&walls, &all, [5.0, 0.0, 5.0], [6.0, 0.0, 6.0], true, false),
            None
        );
        let soft = trace_walls(
            &walls,
            &[0],
            [1.875, 0.0, -1.0],
            [1.875, 0.0, 1.0],
            true,
            false,
        );
        assert!(soft.unwrap() == 0.0);
        let mut skip = walls.clone();
        skip[0].skippable = true;
        let p = ([1.0, 0.0, -1.0], [1.0, 0.0, 1.0]);
        assert_eq!(trace_walls(&skip, &[0], p.0, p.1, false, true), None);
    }

    #[test]
    fn object_clusters_multiply_member_transmissions() {
        let clusters = vec![
            OccluderCluster {
                owner: None,
                center: [0.0, 0.0, 0.0],
                radius_squared: 1.0,
                reach_squared: 1.0,
                members: vec![0, 1],
            },
            OccluderCluster {
                owner: None,
                center: [0.0, 0.0, 5.0],
                radius_squared: 1.0,
                reach_squared: 1.0,
                members: vec![2],
            },
        ];
        let k = |m: usize| [0.5, 0.5, 0.0][m];
        let v = trace_objects(&clusters, &[0, 1], [-2.0, 0.0, 0.0], [2.0, 0.0, 0.0], k);
        assert_eq!(v, 0.25);
        let v = trace_objects(&clusters, &[0, 1], [-2.0, 0.0, 5.0], [2.0, 0.0, 5.0], k);
        assert_eq!(v, 0.0);
        assert_eq!(light_visibility(Some(0.5), Some(0.5)), Some(0.25));
        assert_eq!(light_visibility(None, Some(0.005)), None);
        assert_eq!(light_visibility(None, None), Some(1.0));
    }
    #[test]
    fn rect_occluders_shade_with_a_soft_border() {
        let rect = ObjectOccluder::Rect {
            slab: false,
            points: [[0.0; 3]; 2],
            normal: [0.0, 1.0, 0.0],
            axes: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            half: [1.0; 4],
            missed: [[100.0; 3]; 2],
            corner: [0.0; 3],
            sizes: [2.0; 2],
            thickness: 0.0,
        };
        let down = |x: f32| rect.transmission([x, 2.0, 0.0], [x, -2.0, 0.0]);
        assert_eq!(down(0.0), 0.0);
        assert_eq!(down(2.0), 1.0);
        assert!((down(1.1) - 0.5).abs() < 1e-6);
        assert_eq!(rect.transmission([0.0, 2.0, 0.0], [0.0, 1.0, 0.0]), 1.0);
        assert_eq!(rect.transmission([0.0, 2.0, 0.0], [5.0, 2.0, 0.0]), 1.0);
        let slab = ObjectOccluder::Rect {
            slab: true,
            points: [[0.0; 3], [0.0, -0.5, 0.0]],
            normal: [0.0, 1.0, 0.0],
            axes: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            half: [1.0; 4],
            missed: [[100.0; 3]; 2],
            corner: [0.0; 3],
            sizes: [2.0; 2],
            thickness: -0.5,
        };
        assert_eq!(slab.transmission([0.0, 2.0, 0.0], [0.0, -2.0, 0.0]), 0.0);
        assert_eq!(slab.transmission([0.0, 2.0, 0.0], [0.0, -0.25, 0.0]), 0.0);
    }

    #[test]
    fn disc_occluders_compare_squared_distances() {
        let disc = ObjectOccluder::Disc {
            slab: false,
            points: [[0.0; 3]; 2],
            normal: [0.0, 1.0, 0.0],
            radius_squared: 1.0,
            missed: [[100.0; 3]; 2],
            local_normal: [0.0, 1.0, 0.0],
            thickness: 0.0,
        };
        let down = |x: f32| disc.transmission([x, 2.0, 0.0], [x, -2.0, 0.0]);
        assert_eq!(down(0.0), 0.0);
        assert_eq!(down(2.0), 1.0);
        assert!((down(1.0) - 0.25).abs() < 1e-6);
        let slab = ObjectOccluder::Disc {
            slab: true,
            points: [[0.0; 3], [0.0, -1.0, 0.0]],
            normal: [0.0, 1.0, 0.0],
            radius_squared: 1.0,
            missed: [[100.0; 3]; 2],
            local_normal: [0.0, 1.0, 0.0],
            thickness: -1.0,
        };
        assert_eq!(slab.transmission([0.0, 2.0, 0.0], [0.0, -2.0, 0.0]), 0.0);
        assert_eq!(slab.transmission([0.0, 2.0, 0.0], [0.0, -0.5, 0.0]), 0.0);
    }
    #[test]
    fn light_constants_keep_their_stored_bits() {
        assert_eq!(BASIS_LIGHT_SCALE.to_bits(), 0x4086_6667);
        assert_eq!(BASIS_OUTPUT_SCALE.to_bits(), 0x3D4C_CCCD);
        assert_eq!(THIRD.to_bits(), 0x3EAA_AAAB);
        assert_eq!(
            (BASIS_LIGHT_SCALE * BASIS_OUTPUT_SCALE).to_bits(),
            0x3E57_0A3F
        );
    }

    fn bulb(color: V3, on: bool) -> RoomLight {
        let state = LightState::new(3, color, on);
        RoomLight {
            light: Light {
                position: [0.0, 2.0, 0.0],
                intensity: 10.0,
                gain: 2.0,
                color: state.color(2.0),
            },
            shape: LightShape::BareBulb,
            state,
        }
    }

    #[test]
    fn nominal_intensities_bound_the_room_scale() {
        let light = bulb([0.3, 0.6, 0.9], true);
        // 10 · 2 · 0.075 = 1.5, below the limit; colour after the dimmer.
        let expected = (((1.8f32 + 1.2) + 0.6) * THIRD) * 1.5;
        assert_eq!(light.nominal_intensity(), expected);
        let mut bright = light;
        bright.light.intensity = 100.0;
        assert_eq!(
            bright.nominal_intensity(),
            ((1.8f32 + 1.2) + 0.6) * THIRD * 2.0
        );
        let mut tube = light;
        tube.shape = LightShape::Tube(TubeAxis {
            end: [1.0, 2.0, 0.0],
            length: 1.0,
        });
        assert_eq!(tube.nominal_intensity(), 1.0);
    }

    #[test]
    fn basis_colours_skip_the_limit_and_use_the_raw_bulb_colour() {
        let light = bulb([0.5, 0.5, 0.5], true);
        let c = light.basis_color([0.0; 3]);
        // d² = 4: 10 · 2 / 4 · 0.075 · 4.2 · 0.21.
        let s = BASIS_LIGHT_SCALE * (LIGHT_SCALE * ((10.0 * 2.0) * rcp(4.0)));
        let expected = 0.5 * s * (BASIS_LIGHT_SCALE * BASIS_OUTPUT_SCALE);
        assert_eq!(c, [expected; 3]);
        assert_eq!(bulb([0.5; 3], false).basis_color([0.0; 3]), [0.0; 3]);
    }

    #[test]
    fn occluders_mark_cells_from_their_corner_or_rim() {
        let m = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];
        let rect = ObjectOccluder::rect(
            [2.5, 1.0, 3.5],
            [0.0, 1.0, 0.0],
            [0.25, 0.0, 0.0],
            [0.0, 0.0, 0.25],
            0.0,
            m,
        );
        let (points, _) = rect.marker_points();
        assert_eq!(points.len(), 4);
        assert_eq!(marker_rect(&points), [2, 3, 3, 4]);
        let tilted = ObjectOccluder::disc([5.0, 1.0, 5.0], [0.0, 0.0, 1.0], 1.0, 0.0, m);
        let (points, undetermined) = tilted.marker_points();
        assert!(!undetermined);
        // Rim points along -y and -x around the centre.
        assert_eq!(marker_rect(&points), [4, 5, 6, 5]);
        let flat = ObjectOccluder::disc([5.0, 1.0, 5.0], [0.0, 1.0, 0.0], 1.0, 0.0, m);
        assert!(flat.marker_points().1);
        assert_eq!(marker_rect(&[[-1.0, 0.0, 2.0]]), [80, 2, u32::MAX, 2]);
    }

    #[test]
    fn lite_occluders_move_into_lot_space() {
        let m = [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [10.0, 0.0, 20.0],
        ];
        let rect = ObjectOccluder::rect(
            [0.0, 1.0, 0.0],
            [0.0, 2.0, 0.0],
            [0.5, 0.0, 0.0],
            [0.0, 0.0, 0.25],
            0.0,
            m,
        );
        let ObjectOccluder::Rect {
            points,
            half,
            axes,
            slab,
            ..
        } = rect
        else {
            unreachable!()
        };
        assert!(!slab);
        assert_eq!(axes, [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
        assert_eq!(half, [1.0, 2.0, 1.0, 2.0]);
        assert_eq!(points[0], [11.0, 1.0, 22.0]);
        assert_eq!(
            rect.transmission([11.0, 3.0, 22.0], [11.0, -1.0, 22.0]),
            0.0
        );
        assert_eq!(
            rect.transmission([14.0, 3.0, 22.0], [14.0, -1.0, 22.0]),
            1.0
        );
        let disc = ObjectOccluder::disc([1.0, 2.0, 3.0], [0.0, 3.0, 0.0], 0.25, 0.5, m);
        let ObjectOccluder::Disc {
            points,
            normal,
            missed,
            ..
        } = disc
        else {
            unreachable!()
        };
        assert_eq!(points, [[11.0, 2.0, 23.0], [11.0, 2.5, 23.0]]);
        assert_eq!(normal, [0.0, 1.0, 0.0]);
        assert_eq!(missed, points);
        let tilted = ObjectOccluder::disc([0.0; 3], [1.0, 2.0, 3.0], 1.0, 0.0, m);
        let ObjectOccluder::Disc { missed, normal, .. } = tilted else {
            unreachable!()
        };
        assert!((dot(sub(missed[0], [10.0, 0.0, 20.0]), normal)).abs() < 1e-5);
    }
    #[test]
    fn chunk_lists_keep_walls_and_clusters_towards_the_light() {
        let walls = vec![wall(0, [0, 0], 2), wall(0, [0, 5], 2)];
        let center = [1.0, 0.0, -1.0];
        assert_eq!(chunk_walls(&walls, center, [1.0, 0.0, 1.0]), vec![0]);
        assert_eq!(chunk_walls(&walls, center, [1.0, 0.0, 6.0]), vec![0, 1]);
        assert_eq!(chunk_walls(&walls, center, [2.6, 0.0, 1.0]), vec![0]);
        let m = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];
        let rect = ObjectOccluder::rect(
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            0.0,
            m,
        );
        let cluster = OccluderCluster::new(&[rect], vec![0]);
        assert_eq!(cluster.center, [0.5, 1.0, 0.5]);
        assert!((cluster.radius_squared - 0.5).abs() < 1e-6);
        let reach = 0.5f32.sqrt() + 0.8;
        assert_eq!(cluster.reach_squared, reach * reach);
        let clusters = vec![cluster];
        let below = [0.5, -1.0, 0.5];
        assert_eq!(chunk_clusters(&clusters, below, [0.5, 3.0, 0.5]), vec![0]);
        assert!(chunk_clusters(&clusters, below, [0.5, -0.9, 0.5]).is_empty());
        assert!(chunk_clusters(&clusters, [5.0, 0.0, 0.0], [5.0, 3.0, 0.0]).is_empty());
        let samples = [[0.0, 0.0, 0.0], [2.0, 0.0, 4.0]].map(|p| Sample {
            position: p,
            normal: [0.0; 4],
            texel: [0; 2],
        });
        assert_eq!(sample_centroid(&samples), [1.0, 0.0, 2.0]);
        let disc = ObjectOccluder::disc([0.0; 3], [0.0, 1.0, 0.0], 4.0, 0.0, m);
        let points = disc.bound_points();
        assert_eq!(points.len(), 4);
        assert!(points
            .iter()
            .all(|p| (dot(*p, *p) - 4.0).abs() < 1e-5 && p[1] == 0.0));
    }
    #[test]
    fn lightmap_smoothing_rounds_bytes_up_and_keeps_flat_areas() {
        assert_eq!(average_up(0x0000_0001, 0x0000_0002), 0x0000_0002);
        assert_eq!(average_up(0xFF00_FF00, 0x0101_0101), 0x8001_8001);
        let mut flat = vec![0x8040_2010u32; 16];
        smooth_lightmap(&mut flat, 4, &[[0, 0, 3, 3]]);
        assert!(flat.iter().all(|&p| p == 0x8040_2010));
        let mut spot = vec![0u32; 9];
        spot[4] = 0x0000_0040;
        smooth_region(&mut spot, 3, [0, 0, 2, 2]);
        assert_eq!(spot[4], 0x0000_0010);
        assert_eq!(spot[1], 0x0000_0008);
        assert_eq!(spot[0], 0x0000_0004);
        let mut outside = vec![7u32; 16];
        outside[5] = 0x0000_0040;
        smooth_region(&mut outside, 4, [1, 1, 2, 2]);
        assert_eq!(outside[0], 7);
        assert_eq!(outside[15], 7);
    }
    #[test]
    fn rooms_take_bright_emitting_lights_of_their_own() {
        let c = [0.001, 0.001, 0.001];
        assert!(room_takes_light(3, 3, 2, 0x20, c, 4));
        assert!(!room_takes_light(2, 3, 2, 0x20, c, 4));
        assert!(!room_takes_light(3, 3, 0, 0x20, c, 4));
        assert!(!room_takes_light(3, 3, 2, 0, c, 4));
        assert!(!room_takes_light(3, 3, 2, 0x20, [0.001, 0.001, 0.0], 4));
        assert!(!room_takes_light(3, 3, 2, 0x20, c, 2));
        assert!(!room_takes_light(3, 3, 6, 0x20, c, 4));
        assert!(room_takes_light(3, 3, 6, 0x20, c, 11));
    }
    #[test]
    fn chunks_sum_the_lights_their_walls_let_through() {
        let walls = [wall(0, [2, 3], 4)];
        let room = RoomOccluders {
            walls: &walls,
            soft: false,
            clusters: &[],
            objects: &[],
        };
        let at = |x: f32, z: f32| Sample {
            position: [x, 0.0, z],
            normal: [0.0, 1.0, 0.0, 0.0],
            texel: [0, 0],
        };
        let near: Vec<Sample> = [3.0, 4.0, 5.0, 5.5].map(|x| at(x, 1.0)).to_vec();
        let far: Vec<Sample> = [3.0, 4.0, 5.0, 5.5].map(|x| at(x, 5.0)).to_vec();
        let lights = [[4.0, 1.0, 0.0]];
        let white = |_: usize, _: &Sample| [0.5, 0.5, 0.5];
        for passes in [[true, false], [true, true]] {
            let lit = light_chunk(&near, &lights, passes, room, 0.0, white);
            assert!(lit.iter().all(|&c| c == [0.5; 3]));
            let dark = light_chunk(&far, &lights, passes, room, 0.0, white);
            assert!(dark.iter().all(|&c| c == [0.0; 3]));
        }
        let open = light_chunk(&far, &lights, [false, false], room, 0.0, white);
        assert!(open.iter().all(|&c| c == [0.5; 3]));
        let dim = light_chunk(&near, &lights, [false, false], room, 2.0, white);
        assert!(dim.iter().all(|&c| c == [0.0; 3]));
    }
    #[test]
    fn wall_chunks_run_columns_up_the_wall_and_rows_along_it() {
        let part = WallPart::new(0, [3, 5], 2, 0.0, [false; 7], [1, 1, 1], identity());
        assert_eq!(part.details[0].size, [3, 4]);
        assert_eq!(part.details[0].chunk, [1, 1]);
        let mut wide = part;
        wide.details[0] = WallDetail {
            size: [5, 4],
            chunk: [1, 2],
            origin: [100, 200],
            rect: [0; 4],
        };
        assert_eq!(wide.chunk_samples(0, 0).len(), 2);
        assert_eq!(wide.chunk_samples(2, 0).len(), 4);
        assert_eq!(wide.chunk_samples(5, 0).len(), 6);
        assert_eq!(wide.chunk_samples(4, 0)[0].texel, [102, 202]);
        assert_eq!(wide.chunk_samples(4, 0)[1].texel, [103, 202]);
    }

    #[test]
    fn floor_triangle_texels_come_from_the_grid_or_the_cursor() {
        let mut cursor = FloorCursor::new(2, 10, 3);
        assert_eq!(cursor.x0, 64);
        let mut c = FloorCursor::new(2, 20, 3);
        assert_eq!((c.x0, c.x_end, c.z_end, c.step), (128, 256, 16, 6));
        assert_eq!(c.alloc(), [128, 0]);
        assert_eq!(c.alloc(), [134, 0]);
        for _ in 2..21 {
            c.alloc();
        }
        assert_eq!(c.alloc(), [128, 6]);
        for _ in 1..21 {
            c.alloc();
        }
        assert_eq!(c.alloc(), [128, 0]);

        assert_eq!(triangle_texels(0, false, [2, 3], &mut cursor), [[8, 12]; 4]);
        let mut c = FloorCursor::new(2, 20, 3);
        let t = triangle_texels(0x10, false, [2, 3], &mut c);
        assert_eq!(t, [[8, 12], [129, 1], [129, 1], [8, 12]]);
        let t = triangle_texels(0x50, false, [2, 3], &mut c);
        assert_eq!(t, [[8, 12], [135, 1], [141, 1], [147, 1]]);
        let t = triangle_texels(0x40, true, [2, 3], &mut c);
        assert_eq!(t, [[153, 1], [153, 1], [159, 1], [159, 1]]);
        let t = triangle_texels(0x50, true, [2, 3], &mut c);
        assert_eq!(t[2], [0x7E74, 1]);

        let mask = |x: i32, z: i32| match (x, z) {
            (1, 3) => Some(0x10),
            (5, 2) => Some(0x40),
            _ => Some(0),
        };
        assert!(diagonal_neighbour(mask, [2, 3]));
        assert!(!diagonal_neighbour(mask, [0, 3]));
        assert!(diagonal_neighbour(mask, [5, 3]));
        assert!(diagonal_neighbour(mask, [4, 2]));
    }

    #[test]
    fn floor_passes_pick_cells_and_descriptors_as_ts3w_does() {
        let mut cell = FloorCell {
            cell: LightingCell {
                rooms: [7, 7, 8, 7],
                masks: [0; 7],
                height: 1.5,
            },
            sunny: [false; 4],
            texels: [[10, 20], [10, 20], [30, 40], [50, 60]],
            near_light: false,
        };
        let groups = triangle_groups(&cell, 7);
        let k = f32::from_bits(0x3D4C_CCCD);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0, [10, 20]);
        assert_eq!(groups[0].1, [2.0 * k, -2.0 * k]);
        assert_eq!(groups[0].2, [0.0, 0.0]);
        assert_eq!(groups[1], ([50, 60], [-k, k], [-k, -k]));

        let pass = FloorPass {
            kind: 9,
            mode: 0,
            texels: 1,
            normal: [0.0, 1.0, 0.0],
            lift: 0.0,
            shift: [0, 0],
            rect: [2, 3, 4, 5],
            flags: [false; 2],
            ambient: PassAmbient {
                height: 0.0,
                color: None,
            },
            add_ambient: false,
        };
        let m = identity();
        let tiles = |p: &FloorPass, sunny, d, at, c: Option<&FloorCell>| {
            pass_cell_tiles(p, 7, sunny, d, at, c, m)
        };
        assert!(tiles(&pass, false, 0, [3, 4], Some(&cell)).is_empty());
        cell.cell.masks[3] = 0x200;
        let one = tiles(&pass, false, 0, [3, 4], Some(&cell));
        assert_eq!(one.len(), 1);
        assert_eq!((one[0].origin, one[0].start), ([3, 4], [3.0, 1.5, 4.0]));
        assert_eq!(tiles(&pass, false, 2, [3, 4], Some(&cell)).len(), 2);
        let near = FloorPass { mode: 1, ..pass };
        assert!(tiles(&near, false, 0, [3, 4], Some(&cell)).is_empty());
        assert!(tiles(&pass, false, 0, [3, 4], None).is_empty());
        let bare = tiles(&pass, true, 0, [3, 4], None);
        assert_eq!((bare[0].origin, bare[0].start), ([3, 4], [3.0, 0.0, 4.0]));
        assert!(tiles(&pass, true, 0, [3, 4], Some(&cell)).is_empty());
        let border = FloorPass { mode: 2, ..pass };
        assert!(tiles(&border, true, 0, [3, 4], None).is_empty());
        assert_eq!(tiles(&border, true, 0, [2, 4], Some(&cell)).len(), 1);

        let lights: [RoomLight; 0] = [];
        let room = RoomPass {
            lights: &lights,
            occluders: RoomOccluders {
                walls: &[],
                soft: false,
                clusters: &[],
                objects: &[],
            },
            threshold: 0.0,
            sunny: false,
            scale: 1.0,
            detail: 0,
        };
        let mut atlas = vec![1u32; 8 * 8];
        light_pass(
            &pass,
            room,
            7,
            |x, z| ((x, z) == (3, 4)).then_some(cell),
            m,
            &mut atlas,
            8,
        );
        assert_eq!(atlas.iter().filter(|&&t| t != 1).count(), 1);
        assert_ne!(atlas[4 * 8 + 3], 1);
    }

    #[test]
    fn the_walls_pass_writes_every_texel_of_each_placed_part() {
        let mut part = WallPart::new(0, [3, 5], 2, 0.0, [false; 7], [1, 2, 4], identity());
        let mut pools = [0, 1, 2].map(WallTexelPool::new);
        pools[0].place(4);
        part.place(&mut pools);
        assert_eq!(part.details[0].rect, [4, 0, 6, 3]);
        let lights = [RoomLight {
            light: Light {
                position: [4.0, 1.5, 6.0],
                intensity: 1.0,
                gain: 1.0,
                color: [1.0, 0.5, 0.25],
            },
            shape: LightShape::BareBulb,
            state: LightState::new(3, [1.0, 0.5, 0.25], true),
        }];
        let room = RoomPass {
            lights: &lights,
            occluders: RoomOccluders {
                walls: &[],
                soft: false,
                clusters: &[],
                objects: &[],
            },
            threshold: 0.0,
            sunny: true,
            scale: 1.0,
            detail: 0,
        };
        let pass = PassAmbient {
            height: 0.0,
            color: Some([1.0; 3]),
        };
        let stride = 16;
        let mut atlas = vec![0xDEAD_BEEF; stride * 8];
        light_walls(&[part], room, pass, &mut atlas, stride);
        for y in 0..8 {
            for x in 0..stride {
                let inside = (4..=6).contains(&x) && y <= 3;
                assert_eq!(atlas[y * stride + x] != 0xDEAD_BEEF, inside, "{x} {y}");
            }
        }
        let sample = part.chunk_samples(0, 0)[0];
        let c = lights[0].color(&sample);
        let texel = usize::from(sample.texel[1]) * stride + usize::from(sample.texel[0]);
        assert_eq!(
            atlas[texel],
            pack_argb([c[0].min(1.0), c[1].min(1.0), c[2].min(1.0), 0.0])
        );
        assert_eq!(lights[0].origin(), [4.0, 1.5, 6.0]);
    }

    #[test]
    fn wall_texel_pools_fill_strips_and_start_over() {
        let mut pool = WallTexelPool::new(0);
        assert_eq!(pool.free.len(), 32);
        assert_eq!(pool.place(200), [0, 0, 199, 3]);
        assert_eq!(pool.place(100), [0, 4, 99, 7]);
        assert_eq!(pool.place(56), [200, 0, 255, 3]);
        assert_eq!(pool.place(300), [0; 4]);
        assert_eq!(WallTexelPool::new(1).free.len(), 36);
        assert_eq!(WallTexelPool::new(2).free.len(), 39);
        let mut full = WallTexelPool::new(2);
        full.free.fill(0);
        assert_eq!(full.place(10), [0, 0, 9, 12]);

        let mut part = WallPart::new(0, [3, 5], 2, 0.0, [false; 7], [1, 2, 4], identity());
        let mut pools = [0, 1, 2].map(WallTexelPool::new);
        pools[1].place(20);
        part.place(&mut pools);
        assert_eq!(part.details.map(|d| d.origin), [[0, 0], [20, 0], [0, 0]]);
        assert!(!part.takes_texels(false));
        part.layers[2] = true;
        assert!(part.takes_texels(true));
    }

    #[test]
    fn both_sides_of_a_wall_share_one_edge_key() {
        assert_eq!(wall_edge_key(0, [2, 4], [5, 4]), 0x0405_0402);
        assert_eq!(
            wall_edge_key(1, [2, 3], [5, 3]),
            wall_edge_key(0, [2, 4], [5, 4])
        );
        assert_eq!(
            wall_edge_key(2, [1, 2], [1, 4]),
            wall_edge_key(3, [2, 2], [2, 4])
        );
        assert_eq!(wall_edge_key(4, [1, 3], [3, 1]), 0x0303_0101);

        let layers = [false; 7];
        let m = identity();
        let inner = WallPart::new(0, [12, 14], 2, 0.0, layers, [1, 1, 1], m);
        let other = WallPart::new(1, [12, 13], 2, 0.0, layers, [1, 1, 1], m);
        let border = WallPart::new(0, [10, 10], 4, 0.0, layers, [1, 1, 1], m);
        let mut seen = std::collections::HashSet::new();
        assert!(!inner.skippable(&mut seen, [10, 10], [5, 6]));
        assert!(other.skippable(&mut seen, [10, 10], [5, 6]));
        assert!(border.skippable(&mut seen, [10, 10], [5, 6]));
    }

    #[test]
    fn wall_parts_sit_off_the_cell_edge_and_face_their_room() {
        let m = identity();
        let layers = [false, false, false, false, false, true, true];
        let a = WallPart::new(0, [3, 5], 2, 1.5, layers, [1, 2, 4], m);
        assert_eq!(a.start, [3.0, 1.5, (5.0f64 + 0.05f64) as f32]);
        assert_eq!(a.direction, [2.0, 0.0, 0.0]);
        assert_eq!(a.normal, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(a.details[2].size, [9, 13]);
        let b = WallPart::new(1, [3, 5], 2, 0.0, [false; 7], [1, 2, 4], m);
        assert_eq!(b.normal, [0.0, 0.0, -1.0, 0.0]);
        let d = WallPart::new(6, [3, 5], 2, 0.0, [false; 7], [1, 2, 4], m);
        assert_eq!(d.direction, [2.0, 0.0, 2.0]);
        assert_eq!(d.details[0].chunk, [1, 2]);
        assert_eq!(d.details[0].size, [5, 4]);
        let e = WallPart::new(4, [3, 5], 1, 0.0, [false; 7], [1, 2, 4], m);
        assert_eq!(e.direction, [1.0, 0.0, -1.0]);
        let occ = a.occluder(true, m);
        assert!(occ.skippable && occ.height_test);
    }

    #[test]
    fn rooms_merge_matching_wall_cells_into_runs() {
        let room = 7;
        let wall = LightingCell {
            rooms: [room; 4],
            masks: [1, 0, 0, 0, 0, 0, 0],
            height: 0.0,
        };
        let bare = LightingCell {
            masks: [0; 7],
            ..wall
        };
        let other = LightingCell {
            rooms: [2; 4],
            ..wall
        };
        let cells = [
            Some(wall),
            Some(wall),
            Some(wall),
            Some(other),
            Some(bare),
            Some(wall),
            None,
            Some(wall),
        ];
        let grid = RoomCells {
            cells: &cells,
            stride: 4,
            room,
            corner: [0, 0],
            size: [4, 2],
        };
        let runs = wall_runs(grid);
        let found: Vec<([u32; 2], u32)> = runs.iter().map(|r| (r.cell, r.n)).collect();
        assert_eq!(found, vec![([1, 1], 1), ([3, 1], 1), ([0, 0], 3)]);
        assert!(runs
            .iter()
            .all(|r| r.kind == 0 && r.layers[0] && !r.layers[1]));
        assert_eq!(grid.local(3, 0), None);
    }
    #[test]
    fn walls_mark_both_cells_they_separate() {
        let sides = |a, b| wall_sides(a, b, 0).map(|s| (s.cell, wall_kind(s.side)));
        assert_eq!(sides([2, 3], [4, 3]), [([2, 3], 0), ([2, 2], 1)]);
        assert_eq!(sides([4, 3], [2, 3]), [([2, 2], 1), ([2, 3], 0)]);
        assert_eq!(sides([2, 3], [2, 5]), [([1, 3], 2), ([2, 3], 3)]);
        assert_eq!(sides([2, 5], [2, 3]), [([2, 3], 3), ([1, 3], 2)]);
        assert_eq!(sides([2, 3], [3, 4]), [([2, 3], 7), ([2, 3], 6)]);
        assert_eq!(sides([3, 4], [2, 3]), [([2, 3], 6), ([2, 3], 7)]);
        assert_eq!(sides([3, 3], [2, 4]), [([2, 3], 4), ([2, 3], 5)]);
        assert_eq!(sides([2, 4], [3, 3]), [([2, 3], 5), ([2, 3], 4)]);
        assert_eq!(sides([0, 0], [0, 1])[0].0, [-1, 0]);
    }

    #[test]
    fn catalog_walls_choose_their_lighting_layers() {
        let wall = CatalogWall {
            kind: 2,
            flags: 0x400 | 0x8000,
            shape: 7,
            platform: false,
            pool_or_fountain: true,
        };
        assert_eq!(wall.category(), 2);
        assert_eq!(
            wall.layers(false),
            [true, false, false, true, true, true, true]
        );
        assert!(!wall.layers(true)[0]);
        let platform = CatalogWall {
            platform: true,
            ..wall
        };
        assert_eq!(platform.category(), 4);
        assert!(!platform.layers(false)[4]);
        let mut cell = LightingCell {
            rooms: cell_rooms([0, 3, 0xFFFF, 3]),
            masks: [0; 7],
            height: 0.0,
        };
        assert_eq!(cell.rooms[2], u32::MAX);
        cell.set_wall(5, [true, false, true, false, false, false, false]);
        cell.set_wall(5, [false, false, true, false, false, false, false]);
        assert_eq!(cell.masks[0], 0);
        assert_eq!(cell.masks[2], 1 << 5);
    }

    fn grid(size: [u32; 2]) -> Vec<Option<LightingCell>> {
        let cell = LightingCell {
            rooms: [0; 4],
            masks: [0; 7],
            height: 0.0,
        };
        vec![Some(cell); (size[0] * size[1]) as usize]
    }

    const NORMAL: CatalogWall = CatalogWall {
        kind: 1,
        flags: 0x1_FFDF,
        shape: 1,
        platform: false,
        pool_or_fountain: false,
    };

    #[test]
    fn walls_without_layer_flags_leave_cells_alone() {
        let mut cells = grid([4, 4]);
        let edge = LitWallEdge {
            ends: [[1, 1], [2, 1]],
            levels: [0, 0],
            wall: NORMAL,
        };
        assert!(write_wall_edge(&mut cells, [4, 4], &edge, false));
        let before = cells.clone();
        assert_ne!(before[5].unwrap().masks[0], 0);
        let bare = LitWallEdge {
            wall: CatalogWall {
                flags: 0x800 | 0x10,
                ..NORMAL
            },
            ..edge
        };
        assert!(bare.wall.queued() && !bare.wall.writes_cells());
        assert!(!write_wall_edge(&mut cells, [4, 4], &bare, false));
        assert_eq!(cells, before);
    }

    #[test]
    fn a_later_platform_edge_wins_the_shared_side() {
        let size = [4, 4];
        let mut cells = grid(size);
        let main = LitWallEdge {
            ends: [[1, 1], [2, 1]],
            levels: [0, 0],
            wall: NORMAL,
        };
        let platform = LitWallEdge {
            ends: [[2, 1], [1, 1]],
            wall: CatalogWall {
                kind: 9,
                flags: 0xE849,
                shape: 6,
                platform: true,
                pool_or_fountain: false,
            },
            ..main
        };
        for edge in [main, platform] {
            write_wall_edge(&mut cells, size, &edge, false);
        }
        // Cell (1, 1) holds the wall on its kind 0 side, cell (1, 0) on kind 1.
        let bit = |index: usize, kind: u32| {
            cells[index]
                .unwrap()
                .masks
                .map(|mask| mask & (1 << kind) != 0)
        };
        let expected = [false, true, true, true, false, false, false];
        assert_eq!(bit(5, 0), expected);
        assert_eq!(bit(1, 1), expected);
        // The other order keeps the main wall's layers.
        let mut cells = grid(size);
        for edge in [platform, main] {
            write_wall_edge(&mut cells, size, &edge, false);
        }
        assert_eq!(cells[5].unwrap().masks[0] & 1, 1);
        // Sides off the grid are dropped, negatives included.
        let mut cells = grid(size);
        let edge = LitWallEdge {
            ends: [[0, 0], [0, 1]],
            ..main
        };
        write_wall_edge(&mut cells, size, &edge, false);
        assert_eq!(cells[0].unwrap().masks[0], 1 << 3);
    }

    fn roof(kind: u32, start: [f32; 2], end: [f32; 2]) -> LightingRoof {
        LightingRoof {
            kind,
            start,
            end,
            level: 1,
        }
    }

    #[test]
    fn rectangular_roofs_cover_wall_ends_on_their_edges() {
        // Ridge along x: both short ends count.
        let long = roof(1, [2.0, 3.0], [8.0, 6.0]);
        assert_eq!(long.ridge_along_x(), Some(true));
        assert_eq!(long.exact([2.0, 4.0]), Some(true));
        assert_eq!(long.exact([8.0, 5.0]), Some(true));
        assert_eq!(long.exact([4.0, 3.0]), Some(false));
        assert_eq!(long.exact([9.0, 4.0]), Some(false));
        // Gabled types also take the far `z` edge in the run direction.
        let gable = LightingRoof { kind: 3, ..long };
        assert_eq!(gable.exact([4.0, 6.0]), Some(true));
        assert_eq!(gable.exact([4.0, 3.0]), Some(false));
        let back = roof(3, [8.0, 6.0], [2.0, 3.0]);
        assert_eq!(back.exact([4.0, 3.0]), Some(true));
        // Ridge along z: the near `z` edge and the floored far one.
        let deep = roof(2, [2.0, 3.0], [4.0, 7.5]);
        assert_eq!(deep.ridge_along_x(), Some(false));
        assert_eq!(deep.exact([3.0, 3.0]), Some(true));
        assert_eq!(deep.exact([3.0, 7.0]), Some(true));
        assert_eq!(deep.exact([2.0, 5.0]), Some(false));
        // The floored edge lies outside the box when it rounds below it.
        let sliver = roof(2, [2.0, 7.25], [3.0, 9.5]);
        assert_eq!(sliver.exact([2.0, 9.0]), Some(true));
        let deep_gable = LightingRoof { kind: 20, ..deep };
        assert_eq!(deep_gable.exact([4.0, 5.0]), Some(true));
        assert_eq!(deep_gable.exact([2.0, 5.0]), Some(false));
        // Flat-ish types never match exactly; square roofs and unproven
        // outlines stay unknown.
        assert_eq!(
            roof(0, [0.0, 0.0], [4.0, 2.0]).exact([0.0, 1.0]),
            Some(false)
        );
        assert_eq!(roof(1, [0.0, 0.0], [4.0, 4.0]).exact([0.0, 1.0]), None);
        assert_eq!(
            roof(1, [0.0, 0.0], [4.0, 4.0]).exact([5.0, 1.0]),
            Some(false)
        );
        assert_eq!(roof(6, [0.0, 0.0], [4.0, 2.0]).exact([0.0, 1.0]), None);
        assert_eq!(roof(10, [0.0, 0.0], [4.0, 2.0]).exact([0.0, 1.0]), None);
    }

    #[test]
    fn attic_walls_are_outside_unless_both_ends_are_covered() {
        let roofs = [roof(1, [2.0, 3.0], [8.0, 6.0])];
        let edge = |a: [i32; 2], b: [i32; 2], level: i32| LitWallEdge {
            ends: [a, b],
            levels: [level; 2],
            wall: NORMAL,
        };
        assert_eq!(attic_outside(&roofs, &edge([2, 3], [2, 6], 1)), Some(false));
        assert_eq!(attic_outside(&roofs, &edge([2, 3], [5, 3], 1)), Some(true));
        assert_eq!(attic_outside(&roofs, &edge([5, 3], [2, 3], 1)), Some(true));
        assert_eq!(attic_outside(&roofs, &edge([2, 3], [2, 6], 2)), Some(true));
        assert_eq!(roof_covers(&roofs, [2.0, 3.0], -1), Some(false));
        // A covering supported roof decides even next to an unknown one.
        let mixed = [roofs[0], roof(6, [0.0, 0.0], [9.0, 9.0])];
        assert_eq!(roof_covers(&mixed, [2.0, 4.0], 1), Some(true));
        assert_eq!(roof_covers(&mixed, [4.0, 4.0], 1), None);
    }

    #[test]
    fn diagonal_roof_helpers() {
        assert_eq!(roof_is_diagonal(3), Some(false));
        assert_eq!(roof_is_diagonal(12), Some(true));
        assert_eq!(roof_is_diagonal(14), None);
        // Main axis x: smaller x first; main axis z: smaller z first.
        assert_eq!(roof_order([5.0, 1.0], [1.0, 2.0]), ([1.0, 2.0], [5.0, 1.0]));
        assert_eq!(roof_order([1.0, 1.0], [2.0, 6.0]), ([1.0, 1.0], [2.0, 6.0]));
        // A tie puts the second corner first.
        assert_eq!(roof_order([3.0, 3.0], [3.0, 3.0]), ([3.0, 3.0], [3.0, 3.0]));
        assert_eq!(roof_order([4.0, 0.0], [0.0, 4.0]), ([0.0, 4.0], [4.0, 0.0]));
        // Shallow roof from (0, 2) to (6, 4): rising lines through p and q.
        let (p, q) = ([0.0, 2.0], [6.0, 4.0]);
        assert!(roof_diagonal(p, q, [1.0, 3.0], 0));
        assert!(!roof_diagonal(p, q, [1.0, 3.0], 3));
        assert!(roof_diagonal(p, q, [5.0, 3.0], 3));
        // Falling lines: 1 through q, 2 through p.
        assert!(roof_diagonal(p, q, [7.0, 3.0], 1));
        assert!(roof_diagonal(p, q, [1.0, 1.0], 2));
        assert!(!roof_diagonal(p, q, [1.0, 1.0], 4));
        // Steep roof swaps the rising lines; corners are floored.
        let (p, q) = ([0.5, 0.0], [2.0, 6.0]);
        assert!(roof_diagonal(p, q, [0.0, 4.0], 0));
        assert!(roof_diagonal(p, q, [1.0, 1.0], 3));
    }
}
