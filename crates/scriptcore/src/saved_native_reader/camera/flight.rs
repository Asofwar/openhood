//! Per-world entrance paths. Input stays in the installed or saved package.
//! Each destination chooses the interpolation for the interval leading to it.
use super::{apply_pose, controller, map, transition, Reader, READERS};
use std::collections::BTreeMap;

type Vector = [f32; 3];
type Paths = BTreeMap<u32, Vec<Key>>;

#[derive(Clone, Copy, Default)]
struct Key {
    position: Vector,
    angles: Vector,
    fov: f32,
    at: f32,
    kind: i32,
}

#[derive(Default)]
struct Section {
    time: Option<(u32, f32)>,
    eye: Option<Vector>,
    rotation: Option<Vector>,
    fov: Option<f32>,
    kind: i32,
}

impl Section {
    fn finish(self, paths: &mut Paths) {
        if let (Some((index, at)), Some(position), Some(angles), Some(fov)) =
            (self.time, self.eye, self.rotation, self.fov)
        {
            paths.entry(index).or_default().push(Key {
                position,
                angles: angles.map(f32::to_radians),
                at,
                fov,
                kind: self.kind,
            });
        }
    }
}

fn number(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().filter(|x| x.is_finite())
}

fn vector(value: &str) -> Option<Vector> {
    let mut parts = value.strip_prefix('(')?.strip_suffix(')')?.split(',');
    Some([
        number(parts.next()?)?,
        number(parts.next()?)?,
        number(parts.next()?)?,
    ])
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = &str> {
    std::str::from_utf8(bytes)
        .unwrap_or_default()
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.split(';').next().unwrap_or_default().trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

fn custom(bytes: &[u8]) -> Option<u32> {
    let mut active = false;
    for line in lines(bytes) {
        if line.starts_with('[') {
            active = line.eq_ignore_ascii_case("[WorldSpecificParams]");
        } else if active {
            if let Some((key, val)) = line.split_once('=') {
                if key.trim().eq_ignore_ascii_case("GameEntryFlyThrough") {
                    return val.trim().parse().ok();
                }
            }
        }
    }
    None
}

fn parse(bytes: &[u8]) -> Paths {
    let mut paths = Paths::new();
    let mut row = Section::default();
    for line in lines(bytes) {
        if let Some(section) = line.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            row.finish(&mut paths);
            row = Section {
                time: section
                    .split_once('_')
                    .and_then(|(i, t)| Some((i.trim().parse().ok()?, number(t)?))),
                ..Section::default()
            };
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "position" => row.eye = vector(v.trim()),
            "rotation" => row.rotation = vector(v.trim()),
            "fov" => row.fov = number(v),
            "type" => row.kind = v.trim().parse().unwrap_or_default(),
            _ => {}
        }
    }
    row.finish(&mut paths);
    for path in paths.values_mut() {
        path.sort_by(|a, b| a.at.total_cmp(&b.at));
        if let Some(&end) = path.last() {
            path.push(Key {
                at: end.at + 1.,
                ..end
            })
        }
    }
    paths
}

#[derive(Default)]
pub(in crate::saved_native_reader) struct Flight {
    paths: Paths,
    custom: u32,
    active: Option<Path>,
    pub(super) fov: Option<f32>,
    pub(in crate::saved_native_reader) finished: Option<u32>,
}

struct Path {
    index: u32,
    time: f32,
    keys: Vec<Key>,
}

/// `base` is the installed world of a save.
pub(crate) fn load(handle: u32, world: &oh_dbpf::Package, base: Option<&oh_dbpf::Package>) {
    let load_ini = |instance| {
        let key = oh_dbpf::Tgi {
            type_id: 0x1f88_6ead,
            group: 0,
            instance,
        };
        let read = |p: &oh_dbpf::Package| {
            let e = p.entries().iter().find(|e| e.tgi == key)?;
            Some(p.read(e).ok()?.into_owned())
        };
        read(world).or_else(|| read(base?)).or_else(|| {
            crate::resources::find_installed_resource(key)
                .ok()
                .flatten()
                .map(|v| v.into_owned())
        })
    };
    let paths = load_ini(0x7886_a7f5_9355_762f)
        .as_deref()
        .map(parse)
        .unwrap_or_default();
    let custom = load_ini(0x3ec0_cf0c_c4a6_540f)
        .as_deref()
        .and_then(custom)
        .unwrap_or_default();
    if let Ok(mut readers) = READERS.lock() {
        if let Some(r) = readers.active.as_mut().filter(|r| r.handle == handle) {
            r.camera_controls.flight = Flight {
                paths,
                custom,
                ..Default::default()
            };
        }
    }
}

pub(crate) fn index() -> u32 {
    READERS
        .lock()
        .ok()
        .and_then(|r| Some(r.active.as_ref()?.camera_controls.flight.custom))
        .unwrap_or_default()
}

impl Flight {
    #[cfg(test)]
    pub(super) fn of(paths: &[u8]) -> Self {
        Self {
            paths: parse(paths),
            ..Self::default()
        }
    }

    fn begin(&self, requested: u32, current: Option<Key>) -> Option<Path> {
        let index = if self.paths.contains_key(&requested) {
            requested
        } else {
            0
        };
        let mut keys = self.paths.get(&index)?.clone();
        let time = if let Some(current) = current {
            keys.insert(0, Key { at: -1., ..current });
            keys.insert(0, Key { at: -2., ..current });
            -1.
        } else {
            keys.insert(
                0,
                Key {
                    at: -1.,
                    ..*keys.first()?
                },
            );
            0.
        };
        (keys.len() >= 4).then_some(Path { index, time, keys })
    }
}

pub(crate) fn start(index: u32, from_view: bool) {
    {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(r) = readers.active.as_mut() else {
            return;
        };
        let current = r.applied_camera.filter(|_| from_view).and_then(|view| {
            let [pitch, yaw] = transition::orientation(view, view.target)?;
            Some(Key {
                position: view.eye,
                angles: [pitch.to_radians(), yaw.to_radians(), 0.],
                fov: super::photo::lens(r)
                    .unwrap_or(oh_assets::camera_profile::WORLD_FOV)
                    .to_degrees(),
                ..Key::default()
            })
        });
        let flight = &mut r.camera_controls.flight;
        flight.active = flight.begin(index, current);
        flight.finished = None;
        flight.fov = None;
    }
    controller::select(6);
    if !from_view {
        let completed = READERS.lock().ok().and_then(|mut readers| {
            let r = readers
                .active
                .as_mut()
                .filter(|r| r.camera_controller_type == 6)?;
            advance(r, 0.01);
            r.camera_controls.flight.finished.take()
        });
        if let Some(id) = completed {
            complete(id)
        }
    }
}

pub(in crate::saved_native_reader) fn complete(id: u32) {
    controller::select(super::MAIN_CONTROLLER);
    map::controller_event(1, id);
}

fn interpolate(keys: &[Key], u: f32) -> Key {
    let [a, b, c, d] = [keys[0], keys[1], keys[2], keys[3]];
    if c.kind == 2 {
        return c;
    }
    let s = u * u;
    let h = s * u;
    let c_kind = c.kind;
    let blend = |a: f32, b: f32, c: f32, d: f32| {
        if c_kind == 1 {
            (c - b) * u + b
        } else {
            0.5 * ((h - s) * d
                + (2. * s - h - u) * a
                + (4. * s - 3. * h + u) * c
                + (3. * h - 5. * s + 2.) * b)
        }
    };
    Key {
        position: std::array::from_fn(|i| {
            blend(a.position[i], b.position[i], c.position[i], d.position[i])
        }),
        angles: std::array::from_fn(|i| blend(a.angles[i], b.angles[i], c.angles[i], d.angles[i])),
        fov: blend(a.fov, b.fov, c.fov, d.fov),
        ..c
    }
}

impl Path {
    fn advance(&mut self, dt: f32) -> (Key, bool) {
        self.time += dt;
        let last = self.keys.len() - 2;
        let end = self.keys[2..=last]
            .iter()
            .position(|k| self.time <= k.at)
            .map_or(last, |i| i + 2);
        let [a, b] = [self.keys[end - 1].at, self.keys[end].at];
        let u = if b > a {
            ((self.time - a) / (b - a)).min(1.)
        } else {
            1.
        };
        (
            interpolate(&self.keys[end - 2..=end + 1], u),
            self.time >= self.keys[last].at,
        )
    }
}

fn sight([pitch, yaw, roll]: Vector) -> Vector {
    let (sp, cp) = pitch.sin_cos();
    let (sy, cy) = yaw.sin_cos();
    let (sr, cr) = roll.sin_cos();
    [sy * cp - sr * cy * sp, cr * sp, -cy * cp - sr * sy * sp]
}

fn target(eye: Vector, dir: Vector, height: impl Fn(f32, f32) -> Option<f32>) -> Vector {
    let at = |t: f32| std::array::from_fn::<_, 3, _>(|i| eye[i] + dir[i] * t);
    let weight = (-0.21094696 - 2.4218938 * dir[1]).clamp(0., 1.);
    if weight > 0. {
        let below = |t| {
            let [x, y, z] = at(t);
            height(x, z).is_some_and(|h| y <= h)
        };
        for i in 1..=1000 {
            let mut hi = i as f32;
            if !below(hi) {
                continue;
            }
            if hi <= 30. {
                break;
            }
            let mut lo = hi - 1.;
            for _ in 0..16 {
                let m = (lo + hi) * 0.5;
                if below(m) {
                    hi = m
                } else {
                    lo = m
                }
            }
            return at(30. + (hi - 30.) * weight);
        }
    }
    at(30.)
}

pub(super) fn advance(r: &mut Reader, seconds: f32) {
    if !seconds.is_finite() || seconds < 0. {
        return;
    }
    let flight = &mut r.camera_controls.flight;
    let Some(path) = flight.active.as_mut() else {
        return;
    };
    let (key, done) = path.advance(seconds);
    flight.fov = Some(key.fov);
    if done {
        flight.finished = Some(path.index);
        flight.active = None
    }
    let mut eye = key.position;
    let height = |x, z| {
        let w = r.routing.as_ref()?;
        let ground = w.heightmap.sample_height(x, z)?;
        Some(w.sea_level.map_or(ground, |s| s.max(ground)))
    };
    if let Some(h) = height(eye[0], eye[2]) {
        eye[1] = eye[1].max(h + 1.5)
    }
    let aim = target(eye, sight(key.angles), height);
    apply_pose(r, eye, aim);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reversed_sections_are_sorted_before_the_start_and_end_keys_are_padded() {
        let data=b"[I_T]\nPosition=(x, y, z)\n[0_2]\nPosition=(4,6,8)\nRotation=(0,90,0)\nType=1\nFOV=60\n[0_0]\nPosition=(0,0,0)\nRotation=(0,0,0)\nFOV=40";
        let flight = Flight {
            paths: parse(data),
            ..Default::default()
        };
        let mut path = flight.begin(8, None).unwrap();
        let (k, done) = path.advance(1.);
        assert!(!done);
        assert_eq!(k.position, [2., 3., 4.]);
        assert_eq!(k.fov, 50.);
        assert_eq!(path.index, 0);
        assert!(path.advance(1.).1);
        let mut path = flight
            .begin(
                0,
                Some(Key {
                    position: [8., 2., 4.],
                    ..Default::default()
                }),
            )
            .unwrap();
        assert_eq!(path.advance(0.).0.position, [8., 2., 4.]);
        assert_eq!(path.advance(1.).0.position, [0.; 3]);
        assert_eq!(
            custom(b"[WorldSpecificParams]\nGameEntryFlyThrough = 11 ; id"),
            Some(11)
        );
    }

    #[test]
    fn cut_uses_destination_and_downward_view_reaches_the_ground() {
        let mut keys = [Key::default(); 4];
        keys[2].kind = 2;
        keys[2].position = [12., 34., 56.];
        assert_eq!(interpolate(&keys, 0.1).position, keys[2].position);
        assert_eq!(
            target([0., 90., 0.], [0., -1., 0.], |_, _| Some(10.)),
            [0., 10., 0.]
        );
    }
}
