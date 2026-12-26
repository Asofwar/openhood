//! The managed scene window reads its last pick without polling the mouse.
use super::{lock, Mutex, WindowRegistry, WINDOWS};
use crate::{
    pond_water::WaterWorld,
    road_network::Roads,
    saved_native_reader::ponds::with_water,
    scene_pick::{kind, ScenePickV1},
};
use core::ffi::c_void;

#[cfg(test)]
pub(super) mod tests;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Snapshot {
    point: [i32; 2],
    object: u64,
    kind: u32,
    world: [f32; 3],
    /// A zero selection mask leaves the caller's display coordinates untouched.
    display: Option<[f32; 3]>,
    cas_id: i32,
}

impl Snapshot {
    /// Whether the renderer took this sample at a point of the window.
    pub(super) fn at(&self, point: [f32; 2]) -> bool {
        self.point == point.map(|p| p.floor() as i32)
    }
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            point: [-1; 2],
            object: 0,
            kind: 0,
            world: [0.; 3],
            display: None,
            cas_id: -1,
        }
    }
}

/// Bind a forwarded tool event to the matching live view. A delayed sample
/// from another window or position cannot be used to edit an object.
pub(crate) fn tool_hit(point: [i32; 2]) -> Option<(u32, u64, [f32; 3])> {
    tool_hit_in(&WINDOWS, point)
}

pub(super) fn tool_hit_in(
    registry: &Mutex<WindowRegistry>,
    point: [i32; 2],
) -> Option<(u32, u64, [f32; 3])> {
    let registry = lock(registry);
    let pointer = registry.cursor.pointer?;
    if pointer.scene != 1 || pointer.position.map(|p| p.floor() as i32) != point {
        return None;
    }
    let window = registry
        .windows
        .get(&pointer.handle)
        .filter(|window| window.attached)?;
    let sample = window.scene_pick.as_deref()?;
    (sample.kind != kind::NONE && sample.point == point).then_some((
        sample.kind,
        sample.object,
        sample.world,
    ))
}

/// Takes away what [`point_at`] made, for the tests of the headless window.
#[cfg(test)]
pub(crate) fn leave_scene() {
    let scene = {
        let mut registry = lock(&WINDOWS);
        registry.cursor.pointer = None;
        let mut windows = registry.windows.iter();
        windows.find_map(|(&handle, w)| w.scene_pick.is_some().then_some(handle))
    };
    if let Some(handle) = scene {
        super::management::remove_child(super::MAIN_WINDOW, handle);
        super::destroy_window(handle);
    }
}

/// Puts the pointer over the scene as if a frame had been drawn there.
#[cfg(test)]
pub(crate) fn point_at(kind: u32, object: u64, world: [f32; 3]) -> [f32; 2] {
    let scene = {
        let registry = lock(&WINDOWS);
        let mut windows = registry.windows.iter();
        windows.find_map(|(&handle, w)| w.scene_pick.is_some().then_some(handle))
    };
    let handle =
        scene.unwrap_or_else(|| super::init_scene_with(&WINDOWS, &|_| {}, 640, 480).unwrap());
    // Each place of the world gets its own pixel.
    let position = [world[0], world[2]].map(|v| (v * 4.).rem_euclid(480.).floor());
    let pointer = crate::ui_frame::LivePointerV1 {
        handle,
        position,
        root_size: [640., 480.],
        scene: 1,
    };
    lock(&WINDOWS).cursor.pointer = Some(pointer);
    let sample = ScenePickV1 {
        pointer,
        kind,
        object,
        world,
        cas_id: -1,
    };
    assert_eq!(publish(&WINDOWS, sample), 1);
    position
}

fn road_kind(
    surface: u32,
    point: [f32; 2],
    roads: &Roads,
    under_bridge: impl FnOnce() -> bool,
) -> u32 {
    match surface {
        kind::OBJECT if under_bridge() => kind::STREET,
        kind::TERRAIN if roads.on_road(point) => kind::STREET,
        kind::TERRAIN if roads.on_sidewalk(point, true) => kind::SIDEWALK,
        _ => surface,
    }
}

pub(super) fn publish(registry: &Mutex<WindowRegistry>, mut sample: ScenePickV1) -> i32 {
    let pointer = sample.pointer;
    if pointer.scene != 1
        || !sample.world.into_iter().all(f32::is_finite)
        || !pointer
            .position
            .into_iter()
            .zip(pointer.root_size)
            .all(|(p, size)| size.is_finite() && (0.0..size).contains(&p))
    {
        return -1;
    }
    if sample.kind == kind::OBJECT {
        if let Some((target, is_sim)) =
            crate::saved_native_reader::swarm::pick_override(sample.object)
        {
            sample.object = target;
            if is_sim {
                sample.kind = kind::SIM;
            }
        }
    }
    let [x, _, z] = sample.world;
    // Finish spatial queries before locking the window tree. No road
    // network means that the renderer's original surface type survives.
    let kind = match sample.kind {
        kind::TERRAIN | kind::OBJECT => with_water(|world| {
            world.routing.roads.as_ref().map_or(sample.kind, |roads| {
                road_kind(sample.kind, [x, z], roads, || world.under_bridge([x, z]))
            })
        })
        .unwrap_or(sample.kind),
        kind::NONE
        | kind::OTHER
        | kind::SIM
        | kind::WALL
        | kind::FLOOR
        | kind::STREET
        | kind::SIDEWALK
        | kind::SEA => sample.kind,
        _ => return -1,
    };
    let mut registry = lock(registry);
    if registry.cursor.pointer != Some(pointer) {
        return 0;
    }
    let Some(pick) = registry
        .windows
        .get_mut(&pointer.handle)
        .filter(|window| window.attached)
        .and_then(|window| window.scene_pick.as_deref_mut())
    else {
        return 0;
    };
    *pick = Snapshot {
        point: pointer.position.map(|p| p as i32),
        object: sample.object,
        kind,
        world: sample.world,
        display: (kind != kind::NONE).then_some(sample.world),
        cas_id: sample.cas_id,
    };
    1
}

/// # Safety
///
/// A non-null pointer must be readable for one complete sample.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn oh_set_scene_pick_v1(value: *const ScenePickV1) -> i32 {
    if value.is_null() {
        return -1;
    }
    // SAFETY: the host owns the input until this function returns.
    publish(&WINDOWS, unsafe { value.read_unaligned() })
}

/// # Safety
///
/// Non-null outputs must be writable for x and y (i32), the object id (u64),
/// pick kind (u32), two three-float vectors, and the CAS id (i32), in order.
#[allow(unsafe_code)]
pub(crate) unsafe fn get(handle: u32, outputs: [*mut c_void; 7]) {
    unsafe { get_with(&WINDOWS, handle, outputs) };
}

#[allow(unsafe_code)]
unsafe fn get_with(registry: &Mutex<WindowRegistry>, handle: u32, outputs: [*mut c_void; 7]) {
    let Some(pick) = lock(registry)
        .windows
        .get(&handle)
        .and_then(|window| window.scene_pick.as_deref().copied())
    else {
        return;
    };
    let [x, y, object, kind, world, display, cas_id] = outputs;
    unsafe {
        write(x, pick.point[0]);
        write(y, pick.point[1]);
        write(object, pick.object);
        write(kind, pick.kind);
        write(cas_id, pick.cas_id);
        write(world, pick.world);
        if let Some(position) = pick.display {
            write(display, position);
        }
    }
}

#[allow(unsafe_code)]
unsafe fn write<T: Copy>(out: *mut c_void, value: T) {
    if !out.is_null() {
        unsafe { out.cast::<T>().write_unaligned(value) };
    }
}
