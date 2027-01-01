//! Camera and screen-space motion shared by the UI map markers.
//! See docs/scriptcore/UIMapTags.md.

use super::{lock, WindowRegistry, MAIN_WINDOW, SCENE_WINDOW_ID, WINDOWS};
use crate::{saved_camera::SavedCameraView, saved_native_reader::camera};
use oh_assets::camera_profile::WORLD_FOV;
use std::sync::Mutex;

mod bindings;
pub(super) use bindings::Anchors;
pub(crate) use bindings::{
    advance_render, advance_simulation, attach_object, attach_point, detach, force_tick,
    set_sticky, shutdown, visible,
};

#[cfg(test)]
mod tests;

type Point = [f32; 2];
type Vector = [f32; 3];
type Rect = [f32; 4];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Settings {
    offset: Point,
    margin: f32,
    radius: f32,
    push: f32,
    collision_damping: f32,
    mass: f32,
    pull_damping: f32,
    pull: f32,
    step: f32,
    separation: f32,
    border: Rect,
    fade: Point,
    alpha: u32,
}

fn components<const N: usize>(bytes: &[u8]) -> [f32; N] {
    std::array::from_fn(|i| {
        let start = i * 4;
        f32::from_le_bytes(bytes[start..start + 4].try_into().expect("float component"))
    })
}

impl Settings {
    fn decode(
        offset: [u8; 8],
        motion: [f32; 9],
        border: [u8; 16],
        fade: Point,
        alpha: u32,
    ) -> Self {
        let [margin, radius, push, collision_damping, mass, pull_damping, pull, step, separation] =
            motion;
        Self {
            offset: components(&offset),
            margin,
            radius,
            push,
            collision_damping,
            mass,
            pull_damping,
            pull,
            step,
            separation,
            border: components(&border),
            fade,
            alpha,
        }
    }

    /// Project along a ray from the centre of the usable rectangle. Clipping
    /// each axis separately would send many off-screen points to a corner.
    fn constrain(&self, point: Point, screen: Rect) -> Point {
        let [left, top, right, bottom] = self.border;
        let high = [
            screen[2] - right - 2. * self.radius,
            screen[3] - bottom - 2. * self.radius,
        ];
        let low = [left, top];
        let centre: Point = std::array::from_fn(|i| (low[i] + high[i]) * 0.5);
        let mut delta: Point = std::array::from_fn(|i| point[i] - centre[i]);
        for i in 0..2 {
            let min = low[i] - centre[i];
            let max = high[i] - centre[i];
            let edge = if delta[i] < min {
                min
            } else if delta[i] > max {
                max
            } else {
                continue;
            };
            delta[1 - i] *= edge / delta[i];
            delta[i] = edge;
        }
        std::array::from_fn(|i| centre[i] + delta[i])
    }

    /// Exact overlaps have no separation axis. In this case the four
    /// border values are compared to the interpolated goal directly.
    fn overlap(&self, [x, y]: Point) -> Point {
        let [left, top, right, bottom] = self.border;
        let distance = self.separation;
        let mut nearest = 100_000.;
        let mut impulse = [0.; 2];
        for (gap, direction) in [
            (x - left, [distance, 0.]),
            (right - x, [-distance, 0.]),
            (y - top, [0., distance]),
            (bottom - y, [0., -distance]),
        ] {
            if gap < nearest {
                nearest = gap;
                impulse = direction;
            }
        }
        impulse.map(|v| v * self.push)
    }

    fn repulsion(&self, tag: Tag, neighbour: Tag, goal: Point) -> Point {
        let delta: Point = std::array::from_fn(|i| tag.position[i] - neighbour.position[i]);
        let [x, y] = delta;
        let distance = (x * x + y * y).sqrt();
        if distance == 0. {
            return self.overlap(goal);
        }
        if distance >= self.separation {
            return [0.; 2];
        }
        let [vx, vy] = std::array::from_fn(|i| tag.velocity[i] - neighbour.velocity[i]);
        let damping = (vx * x + vy * y) * self.collision_damping * distance.recip();
        let force = ((self.separation - distance) * self.push - damping).clamp(0., f32::MAX);
        delta.map(|v| v / distance * force)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    eye: Vector,
    forward: Vector,
    right: Vector,
    up: Vector,
}

fn cross([x, y, z]: Vector, [a, b, c]: Vector) -> Vector {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}

fn unit(v: Vector) -> Option<Vector> {
    let [x, y, z] = v;
    let length = ((z * z + y * y) + x * x).sqrt();
    (length.is_finite() && length > 0.).then(|| v.map(|value| value / length))
}

impl Frame {
    fn from_view(SavedCameraView { eye, target }: SavedCameraView) -> Option<Self> {
        let forward = unit(std::array::from_fn(|i| target[i] - eye[i]))?;
        let vertical = if forward[1].abs() > 0.999 {
            [0., 0., 1.]
        } else {
            [0., 1., 0.]
        };
        let right = unit(cross(forward, vertical))?;
        let up = cross(right, forward);
        Some(Self {
            eye,
            forward,
            right,
            up,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MapCamera {
    frame: Option<Frame>,
    /// Half the horizontal span at unit distance from the eye.
    half_width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Tag {
    handle: u32,
    initialized: bool,
    start: Point,
    end: Point,
    position: Point,
    velocity: Point,
    displacement: Point,
    sticky: bool,
}

pub(super) struct Manager {
    settings: Settings,
    camera: MapCamera,
    /// Order is significant. Later tags see earlier ones after integration.
    tags: Vec<Tag>,
}

impl Manager {
    fn step(&mut self, screen: Option<Rect>) -> bool {
        if self.tags.is_empty() {
            return true;
        }
        let cfg = &self.settings;
        // A malformed step that cannot advance a float at 0.5 would hang
        // the host. Report it instead of substituting a different cadence.
        if !cfg.step.is_finite() || 0.5 + cfg.step <= 0.5 {
            return false;
        }
        if screen.is_none() && self.tags.iter().any(|tag| tag.sticky) {
            return false;
        }
        let mut time = 0.;
        while time <= 1. {
            for i in 0..self.tags.len() {
                let mut tag = self.tags[i];
                let goal =
                    std::array::from_fn(|k| tag.start[k] + (tag.end[k] - tag.start[k]) * time);
                let mut force: Point = std::array::from_fn(|k| {
                    -tag.displacement[k] * cfg.pull - tag.velocity[k] * cfg.pull_damping
                });
                for (j, other) in self.tags.iter().enumerate() {
                    if i != j {
                        let push = cfg.repulsion(tag, *other, goal);
                        force[0] += push[0];
                        force[1] += push[1];
                    }
                }
                for axis in 0..2 {
                    tag.velocity[axis] += force[axis] * cfg.step / cfg.mass;
                    tag.position[axis] = goal[axis] + tag.velocity[axis] * cfg.step;
                }
                if tag.sticky {
                    if let Some(screen) = screen {
                        tag.position = cfg.constrain(tag.position, screen);
                    }
                }
                tag.displacement = std::array::from_fn(|k| tag.position[k] - goal[k]);
                self.tags[i] = tag;
            }
            time += cfg.step;
        }
        true
    }
}

impl WindowRegistry {
    fn screen(&self) -> Option<Rect> {
        self.windows.get(&MAIN_WINDOW)?.actual
    }

    /// The scene's draw list must be rebuilt when the manager first appears.
    fn configure_tags(&mut self, settings: Settings, view: Option<SavedCameraView>) -> Option<u32> {
        let first = self.map_tags.is_none();
        let screen = self.screen();
        let manager = self.map_tags.get_or_insert_with(|| Manager {
            settings: Settings {
                margin: 0.,
                ..settings
            },
            camera: MapCamera {
                frame: None,
                half_width: 1.,
            },
            tags: Vec::new(),
        });
        if settings.margin != manager.settings.margin {
            if let (Some([left, _, right, _]), Some(frame)) =
                (screen, view.and_then(Frame::from_view))
            {
                let width = right - left;
                manager.camera.half_width =
                    (WORLD_FOV * 0.5).tan() * ((width + 2. * settings.margin) / width);
                manager.camera.frame = Some(frame);
            }
        }
        manager.settings = settings;
        if first {
            self.child(MAIN_WINDOW, SCENE_WINDOW_ID, true)
        } else {
            None
        }
    }

    fn set_tag_camera(&mut self, view: Option<SavedCameraView>) {
        if let (Some(manager), Some(frame)) = (&mut self.map_tags, view.and_then(Frame::from_view))
        {
            manager.camera.frame = Some(frame);
        }
    }

    fn step_tags(&mut self) -> bool {
        let screen = self.screen();
        self.map_tags
            .as_mut()
            .map_or(true, |manager| manager.step(screen))
    }
}

pub(crate) fn init(offset: [u8; 8], motion: [f32; 9], border: [u8; 16], fade: Point, alpha: u32) {
    let settings = Settings::decode(offset, motion, border, fade, alpha);
    let view = camera::seen();
    let mut registry = lock(&WINDOWS);
    if let Some(scene) = registry.configure_tags(settings, view) {
        registry.invalidate(scene);
    }
}

pub(crate) fn update_camera() {
    update_camera_of(&WINDOWS);
}

fn update_camera_of(windows: &Mutex<WindowRegistry>) {
    let view = camera::seen();
    lock(windows).set_tag_camera(view);
}

pub(crate) fn update_tags() {
    if !lock(&WINDOWS).step_tags() {
        crate::saved_native_reader::record_unimplemented("UIManager_UpdateMapTagsImpl");
    }
}
