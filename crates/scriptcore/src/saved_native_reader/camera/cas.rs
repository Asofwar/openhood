//! The room camera has two named end poses and its own zoom controller.
//! Orientation, position and horizontal projection width all interpolate.
use glam::{Mat3, Quat, Vec3};
use oh_assets::camera_profile::WORLD_FOV;

use super::{apply_pose, controller, map, photo, Reader, SavedCameraView, READERS};

mod defaults;
mod profile;
use profile::{Profile, Tuning};

pub(super) const CONTROLLER: u32 = 4;

#[derive(Clone, Copy, Debug)]
struct Shot {
    eye: Vec3,
    rotation: Quat,
    // Width of the projection at unit depth. FOV is nonlinear in this value.
    span: f32,
}

impl Shot {
    fn facing(eye: Vec3, target: Vec3) -> Option<Quat> {
        let back = (eye - target).try_normalize()?;
        let x = Vec3::Y
            .cross(back)
            .try_normalize()
            .or_else(|| Vec3::Z.cross(back).try_normalize())?;
        Some(Quat::from_mat3(&Mat3::from_cols(x, back.cross(x), back)).normalize())
    }

    fn from_view(view: SavedCameraView, radians: f32) -> Option<Self> {
        let eye = Vec3::from_array(view.eye);
        Some(Self {
            eye,
            rotation: Self::facing(eye, Vec3::from_array(view.target))?,
            span: Profile::span(radians)?,
        })
    }

    fn blend(self, other: Self, t: f32) -> Self {
        Self {
            eye: self.eye.lerp(other.eye, t),
            rotation: self.rotation.slerp(other.rotation, t).normalize(),
            span: self.span + (other.span - self.span) * t,
        }
    }

    fn lens(self) -> f32 {
        2. * (self.span * 0.5).atan()
    }
}

#[derive(Clone, Copy)]
struct Target {
    names: [u32; 2],
    wide: bool,
    shots: [Shot; 2],
    settings: Tuning,
    depths: Option<[f32; 2]>,
}

impl Target {
    fn new(names: [u32; 2], wide: bool, table: &Profile) -> Option<Self> {
        Some(Self {
            names,
            wide,
            shots: table.ends(names)?,
            settings: table.tuning,
            depths: table.depths,
        })
    }

    fn shot(self, zoom: f32, offset: Vec3) -> Shot {
        let mut shot = self.shots[0].blend(self.shots[1], zoom);
        shot.eye += offset;
        shot
    }
}

#[derive(Clone, Copy)]
enum Motion {
    Auto { from: Shot, to: Shot },
    Momentum { start: f32, end: f32, initial: bool },
}

#[derive(Default)]
pub(super) struct Camera {
    previous: Option<u32>,
    offset: Vec3,
    focus_distance: Option<f32>,
    zoom: f32,
    elapsed: f32,
    target: Option<Target>,
    current: Option<Shot>,
    motion: Option<Motion>,
}

impl Camera {
    pub(super) fn lens(&self) -> Option<f32> {
        self.current.map(Shot::lens)
    }

    pub(super) fn projection(&self) -> Option<([f32; 3], [f32; 2])> {
        Some((
            (self.current?.rotation * Vec3::Y).into(),
            self.target?.depths?,
        ))
    }

    fn request(&mut self, target: Target, value: f32, delta: f32, kind: u32) -> Option<f32> {
        let settings = target.settings;
        let clamp = |n: f32| n.clamp(settings.low, settings.high);
        let (zoom, end, motion) = match kind {
            0 | 1 if value.is_finite() => {
                let zoom = clamp(value);
                let motion = self.current.filter(|_| kind == 1).map(|from| Motion::Auto {
                    from,
                    to: target.shot(zoom, self.offset),
                });
                (zoom, zoom, motion)
            }
            2 if delta.is_finite() => {
                let start = clamp(self.zoom + delta);
                let end = clamp(start + settings.fraction * delta);
                (
                    start,
                    end,
                    Some(Motion::Momentum {
                        start,
                        end,
                        initial: delta.abs() > f32::EPSILON,
                    }),
                )
            }
            _ => return None,
        };
        self.target = Some(target);
        self.zoom = zoom;
        self.elapsed = 0.;
        self.motion = motion;
        if !matches!(motion, Some(Motion::Auto { .. })) {
            self.current = Some(target.shot(zoom, self.offset));
        }
        Some(end)
    }

    fn tick(&mut self, seconds: f32) -> Option<Shot> {
        let target = self.target?;
        // The first frame consumes the wheel impulse. Later frames spend
        // elapsed time coasting from the new zoom to its predicted endpoint.
        if let Some(Motion::Momentum { initial, .. }) = self.motion.as_mut() {
            if std::mem::take(initial) {
                let shot = target.shot(self.zoom, self.offset);
                self.current = Some(shot);
                return Some(shot);
            }
        }
        let motion = self.motion?;
        let settings = target.settings;
        let speed = match motion {
            Motion::Auto { .. } => 1.,
            Motion::Momentum { .. } => settings.rate,
        };
        self.elapsed = (self.elapsed + seconds * speed).min(1.);
        let t = self.elapsed;
        let mut shot = match motion {
            Motion::Auto { from, to } => from.blend(to, t),
            Motion::Momentum { start, end, .. } => {
                let fraction = if settings.ease {
                    1. - (1. - t).powf(settings.exponent)
                } else {
                    t
                };
                self.zoom = start + (end - start) * fraction;
                target.shot(self.zoom, self.offset)
            }
        };
        if t >= 1. {
            self.motion = None;
            shot = target.shot(self.zoom, self.offset);
        }
        self.current = Some(shot);
        Some(shot)
    }
}

pub(super) fn enter(reader: &mut Reader) {
    let lens = photo::lens(reader).unwrap_or(WORLD_FOV);
    reader.camera_controls.cas = Camera {
        previous: Some(reader.camera_controller_type),
        current: reader
            .applied_camera
            .and_then(|view| Shot::from_view(view, lens)),
        focus_distance: reader
            .applied_camera
            .map(|view| super::transition::separation(view.eye, view.target))
            .filter(|n| n.is_finite() && *n > 0.),
        ..Camera::default()
    };
}

pub(crate) fn mode(enabled: bool) {
    let kind = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        let kind = if enabled {
            CONTROLLER
        } else {
            reader
                .camera_controls
                .cas
                .previous
                .unwrap_or(super::MAIN_CONTROLLER)
        };
        controller::select_in(reader, kind);
        kind
    };
    // Controller callbacks may synchronously query the newly selected pose.
    map::controller_event(2, kind);
}

pub(crate) fn offset(value: [f32; 3]) {
    if !value.into_iter().all(f32::is_finite) {
        return;
    }
    if let Some(reader) = READERS
        .lock()
        .ok()
        .as_mut()
        .and_then(|r| r.active.as_mut())
        .filter(|r| r.camera_controller_type == CONTROLLER)
    {
        reader.camera_controls.cas.offset = Vec3::from_array(value);
    }
}

fn apply(reader: &mut Reader, shot: Shot) {
    let distance = reader.camera_controls.cas.focus_distance.unwrap_or(1.);
    let target = shot.eye - shot.rotation * Vec3::Z * distance;
    apply_pose(reader, shot.eye.into(), target.into());
}

pub(crate) fn pose(names: [u32; 2], zoom: f32, delta: f32, kind: u32) -> f32 {
    if kind > 2 || super::controller_type() != CONTROLLER {
        return -1.;
    }
    let wide = profile::wide();
    let Some(target) = profile::installed(wide).and_then(|table| Target::new(names, wide, table))
    else {
        super::super::record_unimplemented("CASUtils_SetCameraPoseImpl");
        return -1.;
    };
    let Ok(mut readers) = READERS.lock() else {
        return -1.;
    };
    let Some(reader) = readers
        .active
        .as_mut()
        .filter(|r| r.camera_controller_type == CONTROLLER)
    else {
        return -1.;
    };
    let camera = &mut reader.camera_controls.cas;
    let Some(end) = camera.request(target, zoom, delta, kind) else {
        return -1.;
    };
    if !matches!(camera.motion, Some(Motion::Auto { .. })) {
        if let Some(shot) = camera.current {
            apply(reader, shot);
        }
    }
    end
}

pub(super) fn advance(reader: &mut Reader, seconds: f32) {
    if !seconds.is_finite() || seconds < 0. {
        return;
    }
    let camera = &mut reader.camera_controls.cas;
    let Some(old) = camera.target else { return };
    let wide = profile::wide();
    let mut next = None;
    if wide != old.wide {
        if let Some(target) =
            profile::installed(wide).and_then(|table| Target::new(old.names, wide, table))
        {
            camera.target = Some(target);
            let shot = target.shot(camera.zoom, camera.offset);
            if let Some(Motion::Auto { to, .. }) = camera.motion.as_mut() {
                *to = shot;
            }
            camera.current = Some(shot);
            next = Some(shot);
        }
    }
    if let Some(shot) = camera.tick(seconds).or(next) {
        apply(reader, shot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::audio_tuning::name_hash;

    fn target() -> Target {
        Target::new(
            [name_hash("Body"), name_hash("Face")],
            false,
            &profile::fixture(),
        )
        .unwrap()
    }

    #[test]
    fn absolute_zoom_blends_projection_width_and_rotates_toward_look_at() {
        let target = target();
        let mut camera = Camera {
            offset: Vec3::new(3., 0., 2.),
            ..Camera::default()
        };
        assert_eq!(camera.request(target, -5., 0., 0), Some(0.1));
        assert_eq!(camera.request(target, 0.5, 0., 0), Some(0.5));
        let middle = camera.current.unwrap();
        assert_eq!(middle.eye, Vec3::new(3.5, 2.5, 8.));
        let [base, close] = target.shots;
        assert!((middle.span - 0.5 * (base.span + close.span)).abs() < 1e-6);
        assert!(
            (close.rotation * Vec3::NEG_Z).abs_diff_eq(Vec3::new(-1., -1., -4.).normalize(), 1e-5)
        );
        assert_eq!(camera.request(target, 3., 0., 0), Some(0.8));
    }

    #[test]
    fn auto_and_momentum_have_distinct_time_and_zoom_contracts() {
        let target = target();
        let mut camera = Camera::default();
        camera.request(target, 0.2, 0., 0).unwrap();
        let old = camera.current.unwrap();
        assert_eq!(camera.request(target, 0.4, 0., 1), Some(0.4));
        assert_eq!(camera.current.unwrap().eye, old.eye);
        let half = camera.tick(0.5).unwrap();
        assert!(half.eye.abs_diff_eq(target.shot(0.3, Vec3::ZERO).eye, 1e-5));
        camera.tick(0.5).unwrap();
        assert!(camera.tick(0.1).is_none());
        let predicted = camera.request(target, 0., 0.1, 2).unwrap();
        assert!((predicted - 0.65).abs() < 1e-6);
        camera.tick(0.01).unwrap();
        assert!((camera.zoom - 0.5).abs() < 1e-6);
        camera.tick(0.25).unwrap();
        assert!((camera.zoom - 0.6125).abs() < 1e-6);
        camera.tick(0.25).unwrap();
        assert!((camera.zoom - predicted).abs() < 1e-6);
        assert_eq!(camera.request(target, 1., 1., 9), None);
    }

    #[test]
    fn repeated_entry_restores_the_suspended_view_and_rejects_inactive_commands(
    ) -> anyhow::Result<()> {
        use crate::saved_native_reader::{SavedNativeReader, TEST_WORLD};
        use oh_world::native_objects::NativeObjects;
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = NativeObjects::from_saved([])?;
        let _mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        let view = SavedCameraView {
            eye: [1., 9., 3.],
            target: [2., 1., 5.],
        };
        super::super::set_position_and_target(view.eye, view.target);
        assert_eq!(pose([1, 2], 0., 0., 0), -1.);
        mode(true);
        offset([8., 1., 4.]);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let camera = &mut reader.camera_controls.cas;
            camera.request(target(), 0.3, 0., 0).unwrap();
            let shot = camera.current.unwrap();
            apply(reader, shot);
        }
        let chosen = super::super::projection().unwrap();
        assert_eq!(chosen.cas, 1);
        assert!(chosen.optics.horizontal_fov > 0.);
        assert_ne!(chosen.optics.pose, view);
        mode(true);
        assert_eq!(super::super::projection(), Some(chosen));
        mode(false);
        let restored = super::super::projection().unwrap();
        assert_eq!(restored.cas, 0);
        assert_eq!(restored.optics.pose, view);
        Ok(())
    }
}
