//! Room light lists (`+0xC8`) and object occluder clusters built from the
//! `LITE` resources of a lot's objects.
//!
//! See `docs/scriptcore/World.md`, «Источники комнат из LITE».

use std::collections::{BTreeMap, BTreeSet};

use oh_formats::lights::{LightRecord, Occluder};

use crate::lot_lighting::{
    room_takes_light, rotate, LampShade, Light, LightShape, LightState, LightingCell,
    ObjectOccluder, OccluderCluster, RoomLight, SpotCone, TubeAxis, Window, WindowSun, V3,
};
use crate::lot_lighting_job::LevelInput;

/// Three axes and a translation: `((x·r0 + t) + y·r1) + z·r2`.
pub type Frame = [V3; 4];

/// `√2` as the pose matrix scales the quaternion with it.
const SQRT_2: f32 = std::f32::consts::SQRT_2;
/// Degrees to radians as the light records are read.
const DEGREES: f32 = 0.017_459;
/// Soft edge of a spot cone, in degrees.
const SPOT_EDGE_DEGREES: f32 = 12.0;
/// Offset of a window's inner copy along the record's z axis.
const WINDOW_INSIDE_OFFSET: f32 = 0.1;
/// Colour a window takes from the neighbouring room until one is known.
const WINDOW_COLOR: f32 = 0.7;
/// π as a circle window's area uses it (a little below `f32::consts::PI`).
#[allow(clippy::approx_constant)]
const WINDOW_PI: f32 = 3.141_59;
/// Smallest change of the dimmer the lights take.
const DIMMER_STEP: f32 = 0.01;
/// Hours of the day in which windows light the rooms behind them.
const DAY_HOURS: std::ops::RangeInclusive<f32> = 6.0..=18.0;

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn transform(m: Frame, p: V3) -> V3 {
    add(
        add(add(scale(m[0], p[0]), m[3]), scale(m[1], p[1])),
        scale(m[2], p[2]),
    )
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Unit vector with two Newton steps after the reciprocal square root.
fn normalize(v: V3) -> V3 {
    let x = (v[2] * v[2] + v[1] * v[1]) + v[0] * v[0];
    let mut r = 1.0 / x.sqrt();
    for _ in 0..2 {
        r += (1.0 - r * r * x) * (0.5 * r);
    }
    scale(v, r)
}

/// The frame of an object pose: rotation `q` as `(x, y, z, w)` and
/// translation `t`, without scale. The quaternion is scaled by `√2` and
/// the diagonal is summed from halves, as the transform message builds it.
pub fn pose_frame(q: [f32; 4], t: V3) -> Frame {
    let s = q.map(|c| c * SQRT_2);
    let d = s.map(|c| (0.0 - c) * c + 0.5);
    let [x, y, z, w] = s;
    let (xy, yz, zx) = (y * x, z * y, x * z);
    let (wz, wx, wy) = (w * z, w * x, w * y);
    [
        [d[1] + d[2], xy + wz, zx - wy],
        [xy - wz, d[0] + d[2], yz + wx],
        [zx + wy, yz - wx, d[0] + d[1]],
        t,
    ]
}

/// `outer` after `inner`.
pub fn compose(outer: Frame, inner: Frame) -> Frame {
    [
        rotate(outer, inner[0]),
        rotate(outer, inner[1]),
        rotate(outer, inner[2]),
        transform(outer, inner[3]),
    ]
}

/// Sun and sky the windows see, in the solver frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightingSun {
    /// Direction towards the sun.
    pub direction: V3,
    /// Sun colour.
    pub color: V3,
    /// Sky colours for the sun above and below the window plane; `None`
    /// takes the default sky.
    pub sky: Option<[V3; 2]>,
    /// Hour of the day.
    pub hour: f32,
}

impl LightingSun {
    /// Night outside 6:00–18:00, when the window rule changes sides.
    pub fn night(&self) -> bool {
        !DAY_HOURS.contains(&self.hour)
    }
}

/// Decides when the rooms take the light of their windows anew, which costs a
/// solve of each: by day once it has visibly changed, in the night not at all.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowSteps {
    /// Whether it was night, and the direction and color the rooms have.
    taken: Option<(bool, V3, V3)>,
    frames: u8,
}

impl WindowSteps {
    /// The daylight is looked at in every tenth frame.
    const FRAMES: u8 = 10;
    /// Change of all color channels together that shows.
    const COLOR: f32 = 0.3;
    /// Cosine of the turn that shows.
    const TURN: f32 = 0.939;

    /// Whether the rooms ever took a daylight.
    pub fn started(&self) -> bool {
        self.taken.is_some()
    }

    /// Counts a frame. Returns whether the rooms take this light now.
    pub fn take(&mut self, sun: &LightingSun) -> bool {
        let night = sun.night();
        self.frames = (self.frames + 1) % Self::FRAMES;
        let take = match self.taken {
            Some((was_night, direction, color)) if was_night == night => {
                let change: f32 = color
                    .iter()
                    .zip(sun.color)
                    .map(|(a, b)| (a - b).abs())
                    .sum();
                let turn: f32 = (direction.iter().zip(sun.direction))
                    .map(|(a, b)| a * b)
                    .sum();
                !night && self.frames == 0 && (change > Self::COLOR || turn < Self::TURN)
            }
            _ => true,
        };
        if take {
            self.taken = Some((night, sun.direction, sun.color));
        }
        take
    }
}

/// An object with a Lighting component as the room lists read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightObject {
    /// Object pose: object space to world.
    pub pose: Frame,
    /// The dimmer as [`applied_dimmer`] keeps it.
    pub dimmer: f32,
    /// Saved colour override, used when every channel is at least zero.
    pub color: Option<V3>,
    /// Visual state bit 0: the object is shown.
    pub visible: bool,
}

/// One light of an object, in the solver frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectLight {
    /// The light as rooms list it.
    pub light: RoomLight,
    /// A rectangle window's inner copy (flag bit 3).
    pub inside: bool,
}

/// The lights and occluders of one object in the solver frame.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedLights {
    /// Native id of the object, when known.
    pub owner: Option<u64>,
    /// Object level, the solver its lights belong to.
    pub level: i32,
    /// Object origin `(x, z)` in solver cells; its occluders belong to the
    /// room under it.
    pub origin: [f32; 2],
    /// The object is shown.
    pub visible: bool,
    /// Lights in record order, a window's outer copy first.
    pub lights: Vec<ObjectLight>,
    /// Occluders in record order.
    pub occluders: Vec<ObjectOccluder>,
}

/// Records [`object_lights`] could not build.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BuildReport {
    /// Area lights (kinds 9 and 10): their record layout is not known.
    pub area: usize,
    /// Circle windows, whose sun shaft half size the game never sets.
    pub circle_windows: usize,
    /// Kinds outside 3–11, which the game skips too.
    pub other: usize,
}

/// The dimmer a light keeps: a step of at most [`DIMMER_STEP`] away from the
/// `applied` one is ignored. A light starts at 1.
pub fn applied_dimmer(applied: f32, dimmer: f32) -> f32 {
    if (applied - dimmer).abs() <= DIMMER_STEP {
        applied
    } else {
        dimmer
    }
}

/// Builds an object's lights from its `LITE` records. `to_solver` maps
/// world positions into the solver frame. Window copies start without
/// emitting; [`fill_level`] switches them by the window rule.
pub fn object_lights(
    records: &[LightRecord],
    object: &LightObject,
    to_solver: Frame,
    sun: &LightingSun,
    report: &mut BuildReport,
) -> Vec<ObjectLight> {
    let frame = compose(to_solver, object.pose);
    let point = |p: V3| transform(to_solver, transform(object.pose, p));
    let direction = |v: V3| rotate(to_solver, rotate(object.pose, v));
    let dimmer = object.dimmer;
    let color = object.color.filter(|c| c.iter().all(|&v| v >= 0.0));
    let mut out = Vec::new();
    for record in records {
        let f = |offset: usize| f32::from_bits(record.words[offset / 4 - 1]);
        let v = |offset: usize| [f(offset), f(offset + 4), f(offset + 8)];
        let position = v(0x04);
        let raw = color.unwrap_or(v(0x10));
        let light = |position: V3, raw: V3, on: bool| {
            let state = LightState::new(record.kind, raw, on);
            (
                Light {
                    position: point(position),
                    intensity: f(0x1C),
                    gain: dimmer,
                    color: state.color(dimmer),
                },
                state,
            )
        };
        let mut push = |shape: LightShape, (light, state): (Light, LightState), inside| {
            out.push(ObjectLight {
                light: RoomLight {
                    light,
                    shape,
                    state,
                },
                inside,
            });
        };
        match record.kind {
            3 | 11 => push(
                LightShape::BareBulb,
                light(position, raw, object.visible),
                false,
            ),
            4 => {
                let axis = direction(normalize(scale(v(0x20), -1.0)));
                let angle = f(0x2C) * DEGREES;
                let inner = f64::from(angle).cos() as f32;
                let outer = f64::from(angle + SPOT_EDGE_DEGREES * DEGREES).cos() as f32;
                let cone = SpotCone {
                    axis,
                    outer_cos: outer,
                    inverse_width: 1.0 / (inner - outer),
                };
                push(
                    LightShape::Spot(cone),
                    light(position, raw, object.visible),
                    false,
                );
            }
            5 => {
                let cos = |offset| f64::from(f(offset) * DEGREES).cos() as f32;
                let shade = LampShade {
                    up: direction(normalize(v(0x20))),
                    up_cos: cos(0x34),
                    down_cos: cos(0x2C),
                    color: v(0x38),
                    strength: f(0x30),
                };
                push(
                    LightShape::ShadedLamp(shade),
                    light(position, raw, object.visible),
                    false,
                );
            }
            6 => {
                let length = f(0x2C);
                let end = add(position, scale(normalize(v(0x20)), length));
                let tube = TubeAxis {
                    end: point(end),
                    length,
                };
                push(
                    LightShape::Tube(tube),
                    light(position, raw, object.visible),
                    false,
                );
            }
            7 | 8 => {
                let circle = record.kind == 8;
                if circle {
                    report.circle_windows += 1;
                }
                let mut normal = v(0x20);
                if !circle && normal[2] > 0.0 {
                    normal = scale(normal, -1.0);
                }
                let axis = v(0x2C);
                let (half, area, shaft) = if circle {
                    let r = f(0x38);
                    let r2 = r * r;
                    // The game leaves a circle window's half size unset;
                    // its radius stands in.
                    ([r, r], r2 * WINDOW_PI, r2)
                } else {
                    let half = [f(0x38) * 0.5, f(0x3C) * 0.5];
                    (half, 4.0 * half[0] * half[1], f(0x44))
                };
                let tint = v(0x10);
                let white = color.unwrap_or([1.0; 3]);
                for inside in [false, true] {
                    let (normal, axis, position) = if inside {
                        let p = [position[0], position[1], position[2] - WINDOW_INSIDE_OFFSET];
                        (scale(normal, -1.0), scale(axis, -1.0), p)
                    } else {
                        (normal, axis, position)
                    };
                    let n = rotate(frame, normal);
                    let a = rotate(frame, axis);
                    let axes = [a, cross(a, n), n];
                    let (light, state) = light(position, white, false);
                    let window = Window {
                        position: light.position,
                        axes,
                        half,
                        area,
                        shaft,
                        color: [WINDOW_COLOR; 3],
                        gain: dimmer,
                        enabled: false,
                        circle,
                        sun: WindowSun::new(axes, sun.direction, sun.color, tint, sun.sky, circle),
                    };
                    // Only a rectangle window marks its inner copy.
                    push(
                        LightShape::Window(window, false),
                        (light, state),
                        inside && !circle,
                    );
                }
            }
            9 | 10 => report.area += 1,
            _ => report.other += 1,
        }
    }
    out
}

/// Builds an object's occluders in the solver frame.
pub fn object_occluders(
    occluders: &[Occluder],
    pose: Frame,
    to_solver: Frame,
) -> Vec<ObjectOccluder> {
    let m = compose(to_solver, pose);
    occluders
        .iter()
        .filter_map(|occluder| match *occluder {
            Occluder::Rect {
                corner,
                normal,
                u,
                v,
                thickness,
            } => Some(ObjectOccluder::rect(corner, normal, u, v, thickness, m)),
            Occluder::Disc {
                center,
                normal,
                radius_squared,
                thickness,
            } => Some(ObjectOccluder::disc(
                center,
                normal,
                radius_squared,
                thickness,
                m,
            )),
            Occluder::Skipped(_) => None,
        })
        .collect()
}

/// Room number of the cell triangle under `(x, z)`: 0 off the grid or
/// where the solver has no tile.
pub fn room_number(cells: &[Option<LightingCell>], size: [u32; 2], x: f32, z: f32) -> u32 {
    let (fx, fz) = (x.floor(), z.floor());
    let (col, row) = (fx as i64 as u32, fz as i64 as u32);
    if col >= size[0] || row >= size[1] {
        return 0;
    }
    let Some(cell) = cells[(row * size[0] + col) as usize] else {
        return 0;
    };
    let (dx, dz) = (x - fx, z - fz);
    let triangle = if (dx - 0.5).abs() > (dz - 0.5).abs() {
        if dx > 0.5 {
            1
        } else {
            3
        }
    } else if dz > 0.5 {
        2
    } else {
        0
    };
    cell.rooms[triangle]
}

/// Room of a light at `(x, z)`: `None` outside the solver's extent, where
/// the light keeps room 0 and stays sunny.
pub fn light_room(cells: &[Option<LightingCell>], size: [u32; 2], x: f32, z: f32) -> Option<u32> {
    let inside = |v: f32, n: u32| (0.0..=n as f32).contains(&v);
    (inside(x, size[0]) && inside(z, size[1])).then(|| room_number(cells, size, x, z))
}

/// Whether a window copy emits. By day a copy lights the room it stands in
/// unless that room is sunny; at night only a copy in a sunny room on
/// level 0 or below emits. Either way the copy's partner must stand in a
/// room of the other kind; a copy without a partner counts its partner as
/// sunny.
pub fn window_emits(sunny: bool, partner_sunny: Option<bool>, night: bool, level: i32) -> bool {
    let partner = partner_sunny.unwrap_or(true);
    let on = if sunny { night && level <= 0 } else { !night };
    partner != sunny && on
}

/// What [`fill_level`] could not place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FillReport {
    /// Lights added to room lists, counting the street's repeat.
    pub listed: usize,
    /// Window copies that emit.
    pub windows_on: usize,
    /// Object occluders added to room clusters.
    pub occluders: usize,
    /// Discs whose marker axis is undetermined.
    pub undetermined_discs: usize,
}

/// The lights of an object on the level of `input`, each with the room it
/// stands in. Windows are switched by the window rule.
fn lights_by_room(
    input: &LevelInput,
    sunny: &BTreeSet<u32>,
    object: &PlacedLights,
    sun: &LightingSun,
) -> Vec<(u32, RoomLight)> {
    let (cells, size) = (&input.cells, input.size);
    let is_sunny = |room: u32| room == 0 || sunny.contains(&room);
    let assign = |p: V3| match light_room(cells, size, p[0], p[2]) {
        Some(room) => (room, is_sunny(room)),
        None => (0, true),
    };
    let windows = object
        .lights
        .iter()
        .any(|l| matches!(l.light.shape, LightShape::Window(..)));
    let inner: Vec<usize> = (0..object.lights.len())
        .filter(|&i| object.lights[i].inside)
        .collect();
    let outer: Vec<usize> = (0..object.lights.len())
        .filter(|&i| !object.lights[i].inside)
        .collect();
    let paired = windows && !inner.is_empty() && !outer.is_empty();
    let partner = |i: usize| {
        paired.then(|| {
            if object.lights[i].inside {
                outer[0]
            } else {
                inner[0]
            }
        })
    };
    let mut out = Vec::new();
    for (i, entry) in object.lights.iter().enumerate() {
        let mut light = entry.light;
        light.state.owner = object.owner;
        let (room, own_sunny) = assign(light.origin());
        if let LightShape::Window(mut window, open) = light.shape {
            let partner_sunny = partner(i).map(|j| assign(object.lights[j].light.origin()).1);
            let on = window_emits(own_sunny, partner_sunny, sun.night(), object.level);
            light.state.on = on;
            light.light.color = light.state.color(light.light.gain);
            window.enabled = on;
            light.shape = LightShape::Window(window, open);
        }
        out.push((room, light));
    }
    out
}

/// The lights that reach the objects outdoors: those of shown objects in room 0,
/// each once and of any kind. The lists of [`fill_level`] follow the rules of the
/// room solver instead.
pub fn outdoor_lights(
    input: &LevelInput,
    sunny: &BTreeSet<u32>,
    objects: &[PlacedLights],
    sun: &LightingSun,
) -> Vec<RoomLight> {
    (objects.iter())
        .filter(|object| object.level == input.level && object.visible)
        .flat_map(|object| lights_by_room(input, sunny, object, sun))
        .filter(|(room, light)| *room == 0 && light.state.on)
        .map(|(_, light)| light)
        .collect()
}

/// Fills a solver's room light lists and object occluder clusters from the
/// objects on its level, in the given object order. `sunny` are the sunny
/// rooms besides room 0.
pub fn fill_level(
    input: &mut LevelInput,
    sunny: &BTreeSet<u32>,
    objects: &[PlacedLights],
    sun: &LightingSun,
) -> FillReport {
    let mut report = FillReport::default();
    let (cells, size) = (&input.cells, input.size);
    let mut lists: BTreeMap<u32, Vec<RoomLight>> = BTreeMap::new();
    let mut occluders = Vec::new();
    let mut clusters: BTreeMap<u32, Vec<OccluderCluster>> = BTreeMap::new();
    for object in objects.iter().filter(|o| o.level == input.level) {
        let only_bare_11 = object.lights.iter().any(|l| l.light.state.kind == 11);
        let owner = if object.visible { 3 } else { 1 } | if only_bare_11 { 4 } else { 0 };
        for (room, light) in lights_by_room(input, sunny, object, sun) {
            let window = matches!(light.shape, LightShape::Window(..));
            report.windows_on += usize::from(window && light.state.on);
            let flags = if light.state.on { 0x20 } else { 0 };
            if room_takes_light(
                room,
                room,
                owner,
                flags,
                light.light.color,
                light.state.kind as i32,
            ) {
                lists.entry(room).or_default().push(light);
                report.listed += 1;
            }
        }
        if !object.occluders.is_empty() && object.visible {
            let room = room_number(cells, size, object.origin[0], object.origin[1]);
            let start = occluders.len();
            for occluder in &object.occluders {
                report.undetermined_discs += usize::from(occluder.marker_points().1);
            }
            occluders.extend(object.occluders.iter().copied());
            let members = (start..occluders.len()).collect();
            clusters.entry(room).or_default().push(OccluderCluster {
                owner: object.owner,
                ..OccluderCluster::new(&occluders, members)
            });
            report.occluders += object.occluders.len();
        }
    }
    // The street of level 0 collects its lights a second time from the
    // same level, so each one is listed twice.
    if input.level == 0 {
        if let Some(street) = lists.get_mut(&0) {
            report.listed += street.len();
            let again = street.clone();
            street.extend(again);
        }
    }
    input.lights = lists;
    input.occluders = occluders;
    input.clusters = clusters;
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: u32, fields: &[(usize, f32)]) -> LightRecord {
        let mut words = [0u32; 31];
        for &(offset, value) in fields {
            words[offset / 4 - 1] = value.to_bits();
        }
        LightRecord { kind, words }
    }

    const IDENTITY: Frame = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];

    fn noon() -> LightingSun {
        LightingSun {
            direction: [0.0, 1.0, 0.0],
            color: [1.0; 3],
            sky: None,
            hour: 12.0,
        }
    }

    #[test]
    fn windows_light_their_rooms_anew_in_visible_steps_and_not_at_night() {
        let sun = |hour: f32, red: f32, turn: f32| LightingSun {
            direction: [turn.sin(), turn.cos(), 0.],
            color: [red, 0., 0.],
            sky: None,
            hour,
        };
        let mut steps = WindowSteps::default();
        assert!(!steps.started() && steps.take(&sun(12., 1., 0.)) && steps.started());
        // How many of thirty frames solve the rooms.
        let mut solves = |hour, red, turn| {
            let sun = sun(hour, red, turn);
            (0..30).filter(|_| steps.take(&sun)).count()
        };
        assert_eq!(solves(13., 0.75, 0.3), 0);
        assert_eq!(solves(14., 0.65, 0.3), 1);
        assert_eq!(solves(15., 0.65, 0.7), 1);
        assert_eq!(solves(18.1, 0.65, 0.7), 1);
        assert_eq!(solves(2., 0., 3.), 0);
        assert_eq!(solves(6., 0.65, 0.7), 1);
    }

    #[test]
    fn constants_keep_their_stored_bits() {
        assert_eq!(SQRT_2.to_bits(), 0x3FB5_04F3);
        assert_eq!(WINDOW_PI.to_bits(), 0x4049_0FD0);
    }

    #[test]
    fn poses_rotate_without_scale() {
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let m = pose_frame([0.0, half, 0.0, half], [1.0, 2.0, 3.0]);
        let p = transform(m, [1.0, 0.0, 0.0]);
        assert!((p[0] - 1.0).abs() < 1e-6 && (p[2] - 2.0).abs() < 1e-6);
        assert_eq!(p[1], 2.0);
        assert_eq!(pose_frame([0.0, 0.0, 0.0, 1.0], [0.0; 3]), IDENTITY);
    }

    #[test]
    fn records_become_lights_with_the_dimmer_applied_to_the_colour() {
        let object = LightObject {
            pose: pose_frame([0.0, 0.0, 0.0, 1.0], [5.0, 0.0, 5.0]),
            dimmer: 1.5,
            color: None,
            visible: true,
        };
        let records = [
            record(
                3,
                &[
                    (0x04, 1.0),
                    (0x10, 0.5),
                    (0x14, 0.5),
                    (0x18, 0.5),
                    (0x1C, 2.0),
                ],
            ),
            record(9, &[]),
            record(12, &[]),
        ];
        let mut report = BuildReport::default();
        let lights = object_lights(&records, &object, IDENTITY, &noon(), &mut report);
        assert_eq!(lights.len(), 1);
        assert_eq!(report.area, 1);
        assert_eq!(report.other, 1);
        let l = lights[0].light;
        assert_eq!(l.light.position, [6.0, 0.0, 5.0]);
        assert_eq!(l.light.color, [0.75; 3]);
        assert_eq!(l.state.raw_color, [0.5; 3]);
        assert_eq!(l.light.gain, 1.5);
        // A dimmer within 0.01 of one leaves the light alone.
        assert_eq!(applied_dimmer(1.0, 1.005), 1.0);
        assert_eq!(applied_dimmer(1.0, 0.98), 0.98);
        // The step counts from what the light has now, not from full light.
        assert_eq!(applied_dimmer(0.5, 0.505), 0.5);
        assert_eq!(applied_dimmer(0.5, 1.005), 1.005);
    }

    #[test]
    fn windows_give_an_outer_and_an_inner_copy() {
        let object = LightObject {
            pose: IDENTITY,
            dimmer: 1.0,
            color: None,
            visible: true,
        };
        let rect = record(
            7,
            &[
                (0x04, 2.0),
                (0x0C, 1.0),
                (0x10, 0.8),
                (0x14, 0.9),
                (0x18, 1.0),
                (0x20 + 8, -1.0),
                (0x2C, 1.0),
                (0x38, 1.0),
                (0x3C, 2.0),
            ],
        );
        let mut report = BuildReport::default();
        let lights = object_lights(&[rect], &object, IDENTITY, &noon(), &mut report);
        assert_eq!(lights.len(), 2);
        assert!(!lights[0].inside && lights[1].inside);
        let LightShape::Window(outer, _) = lights[0].light.shape else {
            unreachable!()
        };
        let LightShape::Window(inner, _) = lights[1].light.shape else {
            unreachable!()
        };
        assert_eq!(outer.position, [2.0, 0.0, 1.0]);
        assert_eq!(inner.position, [2.0, 0.0, 0.9]);
        assert_eq!(outer.axes[2], [0.0, 0.0, -1.0]);
        assert_eq!(inner.axes[2], [0.0, 0.0, 1.0]);
        assert_eq!(outer.area, 2.0);
        assert_eq!(lights[0].light.state.raw_color, [1.0; 3]);
        assert!(!lights[0].light.state.on);
    }

    #[test]
    fn window_copies_follow_day_night_and_room_sunniness() {
        // By day the copy in a room that is not sunny emits.
        assert!(window_emits(false, Some(true), false, 1));
        assert!(!window_emits(true, Some(false), false, 0));
        // At night the copy in the sunny room emits on level 0 or below.
        assert!(window_emits(true, Some(false), true, 0));
        assert!(!window_emits(true, Some(false), true, 1));
        // Both copies on the same side never emit; no partner counts sunny.
        assert!(!window_emits(false, Some(false), false, 0));
        assert!(window_emits(false, None, false, 0));
        assert!(!window_emits(true, None, true, 0));
    }

    fn cell(rooms: [u32; 4]) -> Option<LightingCell> {
        Some(LightingCell {
            rooms,
            masks: [0; 7],
            height: 0.0,
        })
    }

    #[test]
    fn rooms_come_from_the_triangle_under_the_point() {
        let cells = vec![cell([1, 2, 3, 4]), None];
        let size = [2, 1];
        assert_eq!(room_number(&cells, size, 0.5, 0.1), 1);
        assert_eq!(room_number(&cells, size, 0.9, 0.5), 2);
        assert_eq!(room_number(&cells, size, 0.5, 0.9), 3);
        assert_eq!(room_number(&cells, size, 0.1, 0.5), 4);
        assert_eq!(room_number(&cells, size, 1.5, 0.5), 0);
        assert_eq!(room_number(&cells, size, -0.5, 0.5), 0);
        assert_eq!(light_room(&cells, size, 2.0, 1.0), Some(0));
        assert_eq!(light_room(&cells, size, 2.1, 0.5), None);
    }

    fn level(level: i32) -> LevelInput {
        LevelInput {
            level,
            size: [2, 1],
            cells: vec![cell([5; 4]), cell([0; 4])],
            matrix: IDENTITY,
            origin_y: 0.0,
            lights: BTreeMap::new(),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        }
    }

    fn bulb(x: f32, kind: u32, on: bool) -> ObjectLight {
        let state = LightState::new(kind, [1.0; 3], on);
        ObjectLight {
            light: RoomLight {
                light: Light {
                    position: [x, 1.0, 0.5],
                    intensity: 1.0,
                    gain: 1.0,
                    color: state.color(1.0),
                },
                shape: LightShape::BareBulb,
                state,
            },
            inside: false,
        }
    }

    #[test]
    fn levels_list_shown_lights_by_room_and_repeat_the_street_on_level_0() {
        let objects = vec![
            PlacedLights {
                owner: None,
                level: 0,
                origin: [0.5, 0.5],
                visible: true,
                lights: vec![bulb(0.5, 3, true), bulb(1.5, 3, true), bulb(1.5, 3, false)],
                occluders: vec![ObjectOccluder::disc(
                    [0.5, 1.0, 0.5],
                    [0.0, 1.0, 0.0],
                    0.25,
                    0.0,
                    IDENTITY,
                )],
            },
            PlacedLights {
                owner: None,
                level: 0,
                origin: [0.5, 0.5],
                visible: false,
                lights: vec![bulb(0.5, 3, true)],
                occluders: Vec::new(),
            },
            PlacedLights {
                owner: None,
                level: 0,
                origin: [0.5, 0.5],
                visible: true,
                lights: vec![bulb(0.5, 3, true), bulb(0.6, 11, true)],
                occluders: Vec::new(),
            },
        ];
        let mut input = level(0);
        let report = fill_level(&mut input, &BTreeSet::new(), &objects, &noon());
        assert_eq!(input.lights[&5].len(), 2);
        assert_eq!(input.lights[&5][1].state.kind, 11);
        assert_eq!(input.lights[&0].len(), 2);
        assert_eq!(report.listed, 4);
        assert_eq!(input.clusters[&5].len(), 1);
        assert_eq!(input.occluders.len(), 1);
        assert_eq!(report.undetermined_discs, 1);
        let mut upper = level(1);
        fill_level(&mut upper, &BTreeSet::new(), &objects, &noon());
        assert!(upper.lights.is_empty());
    }
}
