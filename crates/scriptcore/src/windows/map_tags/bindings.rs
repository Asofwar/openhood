//! A window can have one simulation procedure and one render procedure.
//! They are independently replaced and can even follow different targets.

use super::*;
use crate::saved_native_reader::{object_is_valid, queried_pose, record_unimplemented};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    World(Vector),
    Object(u64, Vector),
}

pub(super) enum ObjectPose {
    Missing,
    NoTransform,
    At(Vector),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Binding {
    pub(super) target: Target,
    pub(super) offset: Point,
    pub(super) map_tag: bool,
    pub(super) sticky: bool,
    pub(super) round: bool,
}

#[derive(Default)]
pub(in crate::windows) struct Anchors {
    pub(super) simulation: Option<Binding>,
    pub(super) renderer: Option<Binding>,
    /// Translation relative to the window area in the parent's coordinates.
    pub(in crate::windows) shift: Point,
    /// Absolute paint origin, recalculated from the render camera.
    pub(in crate::windows) origin: Option<Point>,
    displacement: Point,
}

impl Anchors {
    pub(in crate::windows) fn waiting_for_origin(&self) -> bool {
        self.renderer.is_some() && self.origin.is_none()
    }

    fn binding(&self, simulation: bool) -> Option<Binding> {
        if simulation {
            self.simulation
        } else {
            self.renderer
        }
    }
}

fn pixel(position: Point) -> Point {
    position.map(|v| (v + 0.5).floor())
}

impl Tag {
    fn aim(&mut self, goal: Point) {
        if self.initialized {
            self.start = self.end;
        } else {
            self.initialized = true;
            self.start = goal;
            self.position = goal;
        }
        self.end = goal;
    }
}

impl Binding {
    fn ordinary_origin(self, base: Point, screen: Rect, area: Rect) -> Point {
        let mut goal = std::array::from_fn(|i| base[i] + self.offset[i]);
        if self.sticky {
            for i in 0..2 {
                let high = screen[2 + i] - (area[2 + i] - area[i]);
                goal[i] = if goal[i] < 0. { 0. } else { goal[i].min(high) };
            }
        }
        if self.round {
            pixel(goal)
        } else {
            goal
        }
    }
}

impl Frame {
    fn coordinates(&self, point: Vector) -> Vector {
        let [x, y, z] = std::array::from_fn(|i| point[i] - self.eye[i]);
        [self.right, self.up, self.forward].map(|[a, b, c]| (z * c + y * b) + x * a)
    }

    pub(super) fn project(
        &self,
        point: Vector,
        [left, top, right, bottom]: Rect,
        scene_aspect: Option<f32>,
    ) -> Point {
        let [x, y, depth] = self.coordinates(point);
        let width = right - left;
        let height = bottom - top;
        let half_width = (WORLD_FOV * 0.5).tan();
        // Project in the scene camera first. The HUD maps its own coordinates
        // onto the viewport after applying offsets, collisions and clipping.
        let half_height = half_width / scene_aspect.unwrap_or(width / height);
        let depth = depth.max(1e-5);
        [
            (1. + x / half_width / depth) * width * 0.5,
            (1. - y / half_height / depth) * height * 0.5,
        ]
    }
}

impl WindowRegistry {
    pub(super) fn tag_visible(&self, point: Vector, clip: Option<Point>) -> Option<bool> {
        let Some(camera) = self.map_tags.as_ref().map(|manager| manager.camera) else {
            return Some(false);
        };
        let Some(frame) = camera.frame else {
            return Some(false);
        };
        let [near, far] = clip?;
        let [x, y, depth] = frame.coordinates(point);
        let width = depth * camera.half_width;
        Some((near..=far).contains(&depth) && x.abs() <= width && y.abs() <= width * 0.75)
    }

    pub(super) fn shutdown_tags(&mut self) {
        self.map_tags = None;
        for anchor in self.anchors.values_mut() {
            anchor.displacement = [0.; 2];
        }
    }

    fn remove_tag(&mut self, handle: u32) {
        if let Some(manager) = &mut self.map_tags {
            manager.tags.retain(|tag| tag.handle != handle);
        }
    }

    pub(in crate::windows) fn release_anchor(&mut self, handle: u32) {
        if self.anchors.remove(&handle).is_some() {
            self.remove_tag(handle);
        }
    }

    pub(super) fn bind(&mut self, handle: u32, simulation: bool, binding: Option<Binding>) {
        if !self.windows.contains_key(&handle) {
            return;
        }
        if binding.is_none() && !self.anchors.contains_key(&handle) {
            return;
        }
        if simulation {
            self.remove_tag(handle);
            if let (Some(manager), Some(binding)) = (&mut self.map_tags, binding) {
                manager.tags.push(Tag {
                    handle,
                    initialized: false,
                    start: [0.; 2],
                    end: [0.; 2],
                    position: [0.; 2],
                    velocity: [0.; 2],
                    displacement: [0.; 2],
                    sticky: binding.sticky,
                });
            }
        }
        let anchor = self.anchors.entry(handle).or_default();
        if simulation {
            anchor.simulation = binding;
            anchor.shift = [0.; 2];
        } else {
            anchor.renderer = binding;
            anchor.origin = None;
            anchor.displacement = [0.; 2];
        }
        if anchor.simulation.is_none() && anchor.renderer.is_none() {
            self.anchors.remove(&handle);
        }
        self.invalidate(handle);
    }

    pub(super) fn change_sticky(&mut self, handle: u32, sticky: bool) -> bool {
        let Some(anchor) = self.anchors.get_mut(&handle) else {
            return false;
        };
        if let Some(renderer) = &mut anchor.renderer {
            renderer.sticky = sticky;
        }
        let Some(simulation) = &mut anchor.simulation else {
            return false;
        };
        let tick = sticky && !simulation.sticky;
        simulation.sticky = sticky;
        if let Some(tag) = self
            .map_tags
            .as_mut()
            .and_then(|m| m.tags.iter_mut().find(|tag| tag.handle == handle))
        {
            tag.sticky = sticky;
        }
        tick
    }

    pub(super) fn project_binding(
        &mut self,
        handle: u32,
        simulation: bool,
        mut goal: Point,
    ) -> Option<()> {
        let binding = self.anchors.get(&handle)?.binding(simulation)?;
        let window = self.windows.get(&handle)?;
        // A window that was never attached keeps its zero constructor area.
        let area = window.physical_area()?;
        let screen = self.screen()?;
        if simulation {
            if let Some(parent) = window.parent {
                goal = self.screen_to_window(parent, goal)?.1;
            }
        }
        let anchor = self.anchors.get_mut(&handle)?;
        if !binding.map_tag {
            goal = binding.ordinary_origin(goal, screen, area);
        } else if let Some(manager) = &mut self.map_tags {
            let cfg = manager.settings;
            goal = std::array::from_fn(|i| goal[i] + cfg.offset[i]);
            if binding.sticky {
                goal = cfg.constrain(goal, screen);
            }
            if simulation {
                if binding.round {
                    goal = pixel(goal);
                }
                if let Some(tag) = manager.tags.iter_mut().find(|tag| tag.handle == handle) {
                    tag.aim(goal);
                    if anchor.renderer.is_some() {
                        anchor.displacement = tag.displacement;
                    }
                    goal = std::array::from_fn(|i| goal[i] + tag.displacement[i]);
                }
            } else {
                goal = pixel(std::array::from_fn(|i| goal[i] + anchor.displacement[i]));
            }
        }
        if simulation {
            let shift = [goal[0] - area[0], goal[1] - area[1]];
            if shift != anchor.shift {
                anchor.shift = shift;
                self.invalidate(handle);
            }
        } else {
            anchor.origin = Some(goal);
        }
        Some(())
    }
}

/// Snapshot the procedures under the UI lock. Camera and object queries
/// take the world lock and may call back into the window service.
pub(super) fn refresh_with(
    windows: &Mutex<WindowRegistry>,
    simulation: bool,
    only: Option<u32>,
    view: impl FnOnce() -> Option<SavedCameraView>,
    mut lookup: impl FnMut(u64) -> Result<ObjectPose, ()>,
) -> bool {
    let (screen, pending) = {
        let registry = lock(windows);
        let Some(screen) = registry.screen() else {
            return true;
        };
        let pending: Vec<_> = registry
            .anchors
            .iter()
            .filter_map(|(&handle, anchor)| {
                let eligible = match only {
                    Some(requested) => handle == requested,
                    None => registry.windows.get(&handle)?.attached,
                };
                eligible.then_some((handle, anchor.binding(simulation)?))
            })
            .collect();
        (screen, pending)
    };
    if pending.is_empty() {
        return true;
    }
    let Some(frame) = view().and_then(Frame::from_view) else {
        return true;
    };
    let scene_aspect = crate::device_config::render_size().map(|[w, h]| w as f32 / h as f32);
    let mut supported = true;
    for (handle, binding) in pending {
        let projected = match binding.target {
            Target::World(position) => Some(frame.project(position, screen, scene_aspect)),
            Target::Object(guid, offset) => match lookup(guid) {
                Ok(ObjectPose::At(point)) => {
                    let position = std::array::from_fn(|i| point[i] + offset[i]);
                    Some(frame.project(position, screen, scene_aspect))
                }
                Ok(ObjectPose::Missing) if simulation => None,
                Ok(_) if simulation || binding.map_tag => Some([0.; 2]),
                Ok(_) => None,
                Err(()) => {
                    supported = false;
                    continue;
                }
            },
        };
        let mut registry = lock(windows);
        if registry
            .anchors
            .get(&handle)
            .and_then(|a| a.binding(simulation))
            != Some(binding)
        {
            continue;
        }
        if let Some(projected) = projected {
            supported &= registry
                .project_binding(handle, simulation, projected)
                .is_some();
        } else if simulation {
            registry.bind(handle, true, None);
        } else if let Some(anchor) = registry.anchors.get_mut(&handle) {
            anchor.origin = None;
        }
    }
    supported
}

/// Place the bound windows for the view on the screen.
pub(super) fn refresh_of(
    windows: &Mutex<WindowRegistry>,
    simulation: bool,
    only: Option<u32>,
) -> bool {
    refresh_with(windows, simulation, only, camera::seen, |guid| {
        Ok(match queried_pose(guid)? {
            Some(pose) => ObjectPose::At(pose.position),
            None if object_is_valid(guid) != 0 => ObjectPose::NoTransform,
            None => ObjectPose::Missing,
        })
    })
}

fn refresh(simulation: bool, only: Option<u32>, operation: &'static str) {
    if !refresh_of(&WINDOWS, simulation, only) {
        record_unimplemented(operation);
    }
}

pub(crate) fn advance_simulation() {
    refresh(true, None, "World_ForceMaptagTickImpl");
}

pub(crate) fn advance_render() {
    refresh(false, None, "World_ForceMaptagTickImpl");
}

pub(crate) fn force_tick(handle: u32) {
    refresh(true, Some(handle), "World_ForceMaptagTickImpl");
}

pub(crate) fn set_sticky(handle: u32, sticky: bool) {
    if lock(&WINDOWS).change_sticky(handle, sticky) {
        force_tick(handle);
    }
}

pub(crate) fn visible(point: Vector) -> i8 {
    let clip = camera::distant_clip_planes();
    let visible = lock(&WINDOWS).tag_visible(point, clip);
    match visible {
        Some(result) => i8::from(result),
        None => {
            record_unimplemented("UIManager_CullMapTagByPositionImpl");
            0
        }
    }
}

pub(crate) fn shutdown() {
    lock(&WINDOWS).shutdown_tags();
}

fn attach(handle: u32, simulation: bool, binding: Binding, operation: &'static str) {
    lock(&WINDOWS).bind(handle, simulation, Some(binding));
    if simulation {
        refresh(true, Some(handle), operation);
    }
}

pub(crate) fn attach_object(
    handle: u32,
    guid: u64,
    world_offset: [u8; 12],
    screen_offset: [u8; 8],
    map_tag: bool,
    simulation: bool,
    sticky: bool,
) {
    let binding = Binding {
        target: Target::Object(guid, crate::native::read_vector3(world_offset)),
        offset: components(&screen_offset),
        map_tag,
        sticky,
        round: false,
    };
    attach(handle, simulation, binding, "World_WinAttachToObjImpl");
}

pub(crate) fn attach_point(
    handle: u32,
    position: [u8; 12],
    screen_offset: [u8; 8],
    map_tag: bool,
    simulation: bool,
    sticky: bool,
    round: bool,
) {
    let binding = Binding {
        target: Target::World(crate::native::read_vector3(position)),
        offset: components(&screen_offset),
        map_tag,
        sticky,
        round,
    };
    attach(
        handle,
        simulation,
        binding,
        "World_WinAttachToWorldPositionImpl",
    );
}

pub(crate) fn detach(handle: u32, simulation: bool) {
    lock(&WINDOWS).bind(handle, simulation, None);
}
