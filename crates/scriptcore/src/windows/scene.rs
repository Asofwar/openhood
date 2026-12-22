//! Scene-manager windows own a separate 3D scene. A script must finish
//! initializing a window before it can attach a model to that scene.

use std::{ffi::c_void, sync::OnceLock};

use super::{lock, WindowRegistry, WINDOWS};
use crate::{
    saved_native_reader,
    sim_frame::{UiSimViewV2, UI_FRAME_MENU},
};

type Ready = extern "system" fn(*mut c_void, u64, i32) -> i32;
static READY: OnceLock<Ready> = OnceLock::new();

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_cas_enable_scene(sink: Option<Ready>) -> i32 {
    i32::from(sink.is_some_and(|sink| READY.set(sink).is_ok()))
}

#[derive(Default)]
pub(super) struct Scene {
    pub(super) objects: Vec<u64>,
    pub(super) view: UiSimViewV2,
}

impl Scene {
    pub(super) fn draws_model(&self) -> bool {
        self.view.mode != 0 && !self.objects.is_empty()
    }
}

/// Visible viewport and its attached objects in scene order.
pub(crate) struct HeadWindow {
    pub handle: u32,
    pub objects: Vec<u64>,
    pub size: [f32; 2],
    pub extent: [u32; 2],
    pub view: UiSimViewV2,
}

/// Take a local snapshot before calling the actor visitor.
pub(crate) fn head_windows() -> Vec<HeadWindow> {
    super::hud::head_windows(&lock(&WINDOWS))
}

/// An object can be owned by only one scene, even if the window is hidden.
pub(crate) fn attached_objects() -> Vec<u64> {
    lock(&WINDOWS)
        .windows
        .values()
        .filter_map(|window| window.scene.as_ref())
        .flat_map(|scene| scene.objects.iter().copied())
        .collect()
}

impl WindowRegistry {
    fn init_cas_scene(&mut self, handle: u32) -> bool {
        let Some(window) = self.windows.get_mut(&handle).filter(|w| w.scene_manager) else {
            return false;
        };
        window.scene.get_or_insert_with(Box::default);
        true
    }

    fn attach_cas_object(&mut self, handle: u32, guid: u64) {
        if self.windows.get(&handle).is_some_and(|w| w.scene.is_some()) {
            self.detach_cas_object(guid);
            if let Some(scene) = self.windows.get_mut(&handle).and_then(|w| w.scene.as_mut()) {
                scene.objects.push(guid);
            }
        }
    }

    fn detach_cas_object(&mut self, guid: u64) {
        for scene in self.windows.values_mut().filter_map(|w| w.scene.as_mut()) {
            scene.objects.retain(|id| *id != guid);
        }
    }
}

pub(crate) fn init(handle: u32, callback: *mut c_void) {
    let caller = crate::tasks::oh_task_current();
    let initialize = || lock(&WINDOWS).init_cas_scene(handle);
    let valid = lock(&WINDOWS)
        .windows
        .get(&handle)
        .is_some_and(|w| w.scene_manager);
    let ready = if valid && caller != 0 {
        let Some(ready) = crate::tasks::external(initialize) else {
            return;
        };
        ready
    } else {
        valid && initialize()
    };
    deliver_result(callback, caller, ready, "CASUtils_InitSceneImpl");
}

/// A null variant wakes a yielding call without assigning a Boolean result.
pub(crate) fn deliver_void(callback: *mut c_void, caller: u64, entry: &'static str) {
    send_result(callback, caller, -1, entry);
}

pub(crate) fn deliver_result(callback: *mut c_void, caller: u64, ready: bool, entry: &'static str) {
    send_result(callback, caller, i32::from(ready), entry);
}

fn send_result(callback: *mut c_void, caller: u64, value: i32, entry: &'static str) {
    // Borrow the COM wrapper only during the resumed P/Invoke. The script
    // may access the window again while handling the boxed result.
    if !callback.is_null()
        && !READY
            .get()
            .is_some_and(|send| crate::callback::ran(send(callback, caller, value)))
    {
        saved_native_reader::record_unimplemented(entry);
    }
}

pub(crate) fn setup_head(handle: u32, x: f32, y: f32) {
    let target = [-x, y];
    {
        let mut registry = lock(&WINDOWS);
        let Some(scene) = registry
            .windows
            .get_mut(&handle)
            .and_then(|w| w.scene.as_mut())
        else {
            return;
        };
        scene.view.mode = UI_FRAME_MENU;
    }
    saved_native_reader::menu::set_target(target);
}

pub(crate) fn frame(handle: u32, mode: u32, bounds: [[f32; 3]; 2]) {
    if !bounds.iter().flatten().all(|x| x.is_finite()) {
        return;
    }
    if let Some(scene) = lock(&WINDOWS)
        .windows
        .get_mut(&handle)
        .and_then(|w| w.scene.as_mut())
    {
        scene.view.mode = mode;
        scene.view.bounds = bounds;
    }
}

pub(crate) fn orient(handle: u32, angles: [f32; 3], zoom: f32) {
    if !zoom.is_finite() || !angles.into_iter().all(f32::is_finite) {
        return;
    }
    if let Some(scene) = lock(&WINDOWS)
        .windows
        .get_mut(&handle)
        .and_then(|w| w.scene.as_mut())
    {
        scene.view.angles = angles;
        scene.view.zoom = zoom;
    }
}

pub(crate) fn loaded(handle: u32) -> i8 {
    let objects = lock(&WINDOWS)
        .windows
        .get(&handle)
        .and_then(|w| w.scene.as_ref())
        .map(|s| s.objects.clone());
    i8::from(!objects.is_some_and(|ids| crate::sim_models::pending_any(&ids)))
}

pub(crate) fn add(handle: u32, guid: u64) {
    if saved_native_reader::has_scene_object(guid) {
        lock(&WINDOWS).attach_cas_object(handle, guid);
    }
}

// Removal is a message to the object, even if its previous window no longer exists.
pub(crate) fn remove(guid: u64) {
    lock(&WINDOWS).detach_cas_object(guid);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::{MAIN_WINDOW, SCENE_MANAGER_CLASS};

    #[test]
    fn only_scene_managers_initialize_and_existing_contents_survive_repeated_init() {
        let mut registry = WindowRegistry::new();
        assert!(!registry.init_cas_scene(0));
        assert!(!registry.init_cas_scene(MAIN_WINDOW));
        let handle = registry.create(SCENE_MANAGER_CLASS).unwrap().0;
        registry.attach_cas_object(handle, 1);
        assert!(registry.init_cas_scene(handle));
        assert!(registry.windows[&handle]
            .scene
            .as_ref()
            .unwrap()
            .objects
            .is_empty());
        registry.attach_cas_object(handle, 2);
        assert!(registry.init_cas_scene(handle));
        assert_eq!(
            registry.windows[&handle].scene.as_ref().unwrap().objects,
            [2]
        );
    }

    #[test]
    fn attachment_moves_between_scenes_and_removal_is_by_full_guid() {
        let mut registry = WindowRegistry::new();
        let a = registry.create(SCENE_MANAGER_CLASS).unwrap().0;
        let b = registry.create(SCENE_MANAGER_CLASS).unwrap().0;
        for handle in [a, b] {
            assert!(registry.init_cas_scene(handle));
        }
        let id = 0x8010_0000_0000_0001;
        registry.attach_cas_object(a, 1);
        registry.attach_cas_object(a, id);
        registry.attach_cas_object(b, id);
        registry.attach_cas_object(b, id);
        registry.attach_cas_object(0, id);
        assert_eq!(registry.windows[&a].scene.as_ref().unwrap().objects, [1]);
        assert_eq!(registry.windows[&b].scene.as_ref().unwrap().objects, [id]);
        registry.detach_cas_object(id);
        assert!(registry.windows[&b]
            .scene
            .as_ref()
            .unwrap()
            .objects
            .is_empty());
        assert_eq!(registry.windows[&a].scene.as_ref().unwrap().objects, [1]);
    }
}
