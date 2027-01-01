//! Screen queries and the separate visibility test used to select a steering body.

use std::{env, fs, path::PathBuf};

use oh_assets::camera_profile::{DrawDistance, InstalledCameraProfile, WORLD_FOV};
use oh_world::native_objects::NativeObjectState;

use super::{Reader, SavedCameraView, ScreenCameraPlanes};
use crate::{
    route_plan::Unsupported,
    saved_camera::CameraRaise,
    saved_native_reader::{sight, y_rotation},
};

#[cfg(native_stubs)]
mod picking;
#[cfg(test)]
mod tests;

mod screen;
pub(crate) use screen::position;

type Point = [f32; 3];

#[derive(Clone, Copy)]
struct Projection {
    aspect: f32,
    pixels: [f32; 2],
    profile: InstalledCameraProfile,
}

impl Projection {
    fn load() -> Option<Self> {
        let root = PathBuf::from(env::var_os("OPENHOOD_USER_DIR").filter(|dir| !dir.is_empty())?);
        let options = crate::device_config::read_profile()?;
        let defaults = fs::read(root.join("DeviceConfig.log")).unwrap_or_default();
        Self::parse(
            &options,
            &String::from_utf8_lossy(&defaults),
            crate::device_config::rules()?,
        )
    }

    #[allow(clippy::cast_precision_loss)]
    fn parse(options: &str, defaults: &str, rules: &str) -> Option<Self> {
        let (width, height) = crate::windows::display_size(options)?;
        if width <= 0 || height <= 0 {
            return None;
        }
        let quality = DrawDistance::from_settings(options, defaults)?;
        Some(Self {
            aspect: width as f32 / height as f32,
            pixels: [width as f32, height as f32],
            profile: InstalledCameraProfile::parse(rules, quality).ok()?,
        })
    }

    #[cfg(test)]
    fn frustum(
        self,
        camera: SavedCameraView,
        map: bool,
        [x, y]: [f32; 2],
    ) -> Option<ScreenCameraPlanes> {
        self.frustum_lens(camera, map, [x, y], WORLD_FOV, None)
    }
    fn frustum_lens(
        self,
        camera: SavedCameraView,
        map: bool,
        [x, y]: [f32; 2],
        fov: f32,
        cas: Option<(Point, [f32; 2])>,
    ) -> Option<ScreenCameraPlanes> {
        let direction = difference(camera.target, camera.eye);
        let focus = length(direction);
        let [near, far] = if let Some((_, depths)) = cas {
            depths
        } else if map {
            self.profile.map_clipping_planes()?
        } else {
            self.profile.clipping_planes(focus)
        };
        let forward = direction.map(|x| x / focus);
        let vertical = if let Some((up, _)) = cas {
            up
        } else if forward[1].abs() > 0.999 {
            [0., 0., 1.]
        } else {
            [0., 1., 0.]
        };
        let right = unit(cross(forward, vertical));
        let up = cross(right, forward);
        let horizontal = (fov * 0.5).tan();
        let vertical = horizontal / self.aspect;
        let plane =
            |[x, y, z]: Point, distance: f32| [x, y, z, -(dot([x, y, z], camera.eye) + distance)];
        let side = |axis: Point, slope: f32, sign: f32| {
            let normal = std::array::from_fn(|i| forward[i] * slope + sign * axis[i]);
            plane(unit(normal), 0.)
        };
        let planes = ScreenCameraPlanes {
            planes: [
                plane(forward, near),
                plane(forward.map(|v| -v), -far),
                side(right, horizontal - x, 1.),
                side(right, horizontal + x, -1.),
                side(up, vertical - y, 1.),
                side(up, vertical + y, -1.),
            ],
        };
        valid(planes).then_some(planes)
    }
}

fn valid(view: ScreenCameraPlanes) -> bool {
    view.planes
        .into_iter()
        .all(|[x, y, z, d]| d.is_finite() && (x * x + y * y + z * z - 1.).abs() <= 1e-5)
}

pub(in crate::saved_native_reader) struct Visibility {
    projection: Option<Projection>,
    manual: Option<ScreenCameraPlanes>,
    manual_pose: Option<SavedCameraView>,
    /// The view the player moved, until a command to the camera takes it over.
    player: Option<PlayerView>,
}

/// Where the player put the window's camera, and the orbit centre of the
/// game's camera at that moment.
#[derive(Clone, Copy)]
pub(super) struct PlayerView {
    pub(super) pose: SavedCameraView,
    pub(super) beside: Option<[f32; 3]>,
    /// What the pose contains for a roof.
    pub(super) raised: CameraRaise,
}

/// The map-tag controller reads the distant pair from the world's graphics profile.
pub(crate) fn distant_clip_planes() -> Option<[f32; 2]> {
    let readers = super::READERS.lock().ok()?;
    let camera = &readers.active.as_ref()?.camera_visibility;
    Some(camera.projection?.profile.distant_clipping_planes())
}

impl Visibility {
    pub(in crate::saved_native_reader) fn reload_profile(&mut self) {
        self.projection = Projection::load();
    }
    pub(in crate::saved_native_reader) fn load() -> Self {
        Self {
            projection: Projection::load(),
            manual: None,
            manual_pose: None,
            player: None,
        }
    }

    pub(super) fn player(&self) -> Option<PlayerView> {
        self.player
    }

    /// The camera has a newer pose than the one the player chose.
    pub(super) fn forget_player(&mut self) {
        self.player = None;
    }

    pub(super) fn manual_pose(&self) -> Option<SavedCameraView> {
        self.manual_pose
    }

    pub(super) fn set_manual(
        &mut self,
        manual: Option<ScreenCameraPlanes>,
        pose: Option<SavedCameraView>,
        (beside, raised): (Option<[f32; 3]>, CameraRaise),
    ) -> bool {
        if manual.is_some_and(|view| !valid(view)) {
            return false;
        }
        if let Some(view) = pose {
            let distance = super::transition::separation(view.eye, view.target);
            if manual.is_none() || !distance.is_finite() || distance <= 0. {
                return false;
            }
        }
        self.manual = manual;
        self.manual_pose = pose;
        self.player = pose.map(|pose| PlayerView {
            pose,
            beside,
            raised,
        });
        true
    }

    fn script_view(
        &self,
        camera: SavedCameraView,
        reader: &Reader,
    ) -> Result<ScreenCameraPlanes, Unsupported> {
        self.projection
            .and_then(|mut projection| {
                let cas = reader.cas_scene.camera();
                if cas {
                    if let Some([width, height]) = crate::device_config::render_size() {
                        projection.aspect = width as f32 / height as f32;
                    }
                }
                projection.frustum_lens(
                    camera,
                    !cas && reader.camera_map,
                    if cas {
                        [0.; 2]
                    } else {
                        reader.camera_shake.offset
                    },
                    super::photo::lens(reader).unwrap_or(WORLD_FOV),
                    if cas {
                        reader.camera_controls.cas.projection()
                    } else {
                        None
                    },
                )
            })
            .ok_or(Unsupported)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sphere {
    center: Point,
    radius: f32,
}

impl Sphere {
    fn from_bounds(position: Point, [min, max]: [Point; 2]) -> Self {
        let center = std::array::from_fn(|i| position[i] + (max[i] + min[i]) * 0.5);
        let extent = std::array::from_fn(|i| ((max[i] - min[i]) * 0.5).max(0.));
        Self {
            center,
            radius: length(extent),
        }
    }

    fn intersects(self, view: ScreenCameraPlanes) -> bool {
        view.planes
            .into_iter()
            .all(|[x, y, z, w]| dot([x, y, z], self.center) + self.radius >= -w)
    }

    fn in_steering_range(self, eye: Point) -> bool {
        self.radius >= 0.01 && length(difference(self.center, eye)) / self.radius <= 100.
    }
}

/// The lot-local Location flag is consulted only for the steering query.
fn steering_position(
    reader: &Reader,
    object: &NativeObjectState,
    position: Point,
) -> Result<Point, Unsupported> {
    if !object
        .location
        .is_some_and(|location| location.flags & 0x1000 != 0)
    {
        return Ok(position);
    }
    let Some(placement) = reader.locations.get(&object.guid) else {
        return Ok(position);
    };
    if placement.lot == 0 || placement.lot == reader.global_object_group {
        return Ok(position);
    }
    if let Some(lot) = reader
        .routing
        .as_ref()
        .and_then(|world| world.lots.iter().find(|lot| lot.id() == placement.lot))
    {
        return Ok(lot.local_to_world(position));
    }
    let frame = object
        .destination_frame
        .filter(|_| object.group == placement.lot)
        .ok_or(Unsupported)?;
    let [_, y, _, w] = y_rotation(frame.heading);
    let (sin, cos) = (2. * y * w, 1. - 2. * y * y);
    let [x, y, z] = position;
    Ok([
        frame.origin[0] + cos * x + sin * z,
        frame.origin[1] + y,
        frame.origin[2] - sin * x + cos * z,
    ])
}

fn sphere(reader: &Reader, guid: u64, steering: bool) -> Result<Option<Sphere>, Unsupported> {
    sphere_at(reader, guid, steering, None)
}

fn sphere_at(
    reader: &Reader,
    guid: u64,
    steering: bool,
    point: Option<Point>,
) -> Result<Option<Sphere>, Unsupported> {
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
    else {
        return Ok(None);
    };
    if object.transform.is_none() {
        return Ok(None);
    }
    let mut position = match point {
        Some(p) => p,
        None => reader.world.world_pose(guid).ok_or(Unsupported)?.position,
    };
    if steering {
        position = steering_position(reader, object, position)?;
    }
    let sphere = if object.spatial.model {
        let bounds =
            sight::bridge::object_bounds(reader, object)?.unwrap_or(sight::INITIAL_MODEL_BOUNDS);
        Sphere::from_bounds(position, bounds)
    } else {
        Sphere {
            center: position,
            radius: 1.,
        }
    };
    if !sphere.center.into_iter().all(f32::is_finite) || !sphere.radius.is_finite() {
        return Err(Unsupported);
    }
    Ok(Some(sphere))
}

pub(super) fn on_screen(reader: &Reader, guid: u64) -> Result<bool, Unsupported> {
    if !reader.cas_scene.world(guid) {
        return Ok(false);
    }
    let visibility = &reader.camera_visibility;
    if visibility.manual.is_none() && reader.applied_camera.is_none() {
        return Ok(false);
    }
    let Some(sphere) = sphere(reader, guid, false)? else {
        return Ok(false);
    };
    sphere_on_screen(reader, sphere.center, sphere.radius)
}

/// World-space candidates without a Transform use the same screen planes as
/// objects. An infinite radius, from the body of a model without geometry,
/// passes every plane.
pub(in crate::saved_native_reader) fn sphere_on_screen(
    reader: &Reader,
    center: [f32; 3],
    radius: f32,
) -> Result<bool, Unsupported> {
    let visibility = &reader.camera_visibility;
    let view = match (
        visibility.manual.filter(|_| !reader.cas_scene.camera()),
        reader.applied_camera,
    ) {
        (Some(manual), _) => manual,
        (None, Some(camera)) => visibility.script_view(camera, reader)?,
        (None, None) => return Ok(false),
    };
    if !center.into_iter().all(f32::is_finite) || radius.is_nan() || radius < 0. {
        return Err(Unsupported);
    }
    Ok(Sphere { center, radius }.intersects(view))
}

pub(super) fn steering_visible(reader: &Reader, guid: u64) -> Result<bool, Unsupported> {
    steering_at(reader, guid, None)
}

pub(super) fn steering_at(
    reader: &Reader,
    guid: u64,
    point: Option<Point>,
) -> Result<bool, Unsupported> {
    let Some(camera) = reader.applied_camera else {
        return Ok(false);
    };
    let Some(mut sphere) = sphere_at(reader, guid, true, point)? else {
        return Ok(false);
    };
    sphere.radius *= 3.;
    if !sphere.in_steering_range(camera.eye) {
        return Ok(false);
    }
    let view = reader.camera_visibility.script_view(camera, reader)?;
    Ok(sphere.intersects(view))
}

fn difference(left: Point, right: Point) -> Point {
    std::array::from_fn(|i| left[i] - right[i])
}

fn length([x, y, z]: Point) -> f32 {
    (z * z + y * y + x * x).sqrt()
}

fn unit(point: Point) -> Point {
    let scale = length(point);
    point.map(|value| value / scale)
}

fn dot([a, b, c]: Point, [x, y, z]: Point) -> f32 {
    b * y + a * x + c * z
}

fn cross([a, b, c]: Point, [x, y, z]: Point) -> Point {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}
