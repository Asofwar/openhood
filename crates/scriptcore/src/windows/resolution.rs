//! Client-pixel bounds for the host window, the UI layers and the scene.

use super::*;

impl Window {
    /// Physical bounds in parent coordinates, before screen transforms. A
    /// newly constructed window starts with a zero rectangle until placed.
    pub(super) fn physical_area(&self) -> Option<[f32; 4]> {
        self.actual
            .or_else(|| (!self.attached && self.instance == 0).then_some([0.; 4]))
    }

    pub(super) fn set_requested_area(&mut self, area: [f32; 4]) -> bool {
        let rect = PropertyValue::Rect(area);
        if self.properties.get(&AREA_PROPERTY) == Some(&rect) {
            return false;
        }
        self.properties.insert(AREA_PROPERTY, rect);
        true
    }
}

/// UIManager_GetPhysicalAreaImpl leaves the output untouched for a handle
/// that does not refer to a live window. An unknown placement is unsupported.
///
/// # Safety
///
/// A non-null output must be writable for four floats.
#[allow(unsafe_code)]
pub(crate) unsafe fn physical_area_into(handle: u32, out: *mut core::ffi::c_void) -> bool {
    if out.is_null() {
        return true;
    }
    let area = {
        let registry = lock(&WINDOWS);
        let Some(window) = registry.windows.get(&handle) else {
            return true;
        };
        window.physical_area()
    };
    let Some(area) = area else {
        return false;
    };
    // SAFETY: the output has the same rectangle ABI as the Area property.
    unsafe { write_rect(out, area) };
    true
}

/// The host and UI layers receive a direct area assignment. Only the
/// children reached by a resize need a new placement. Scripts can detach
/// or replace other layers in the area-change handler.
fn set_bounds(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    area: [f32; 4],
) {
    let changed = lock(windows)
        .windows
        .get_mut(&handle)
        .is_some_and(|window| window.set_requested_area(area));
    if changed {
        move_window(
            windows,
            &|event| {
                if event.kind == AREA_CHANGE_MESSAGE {
                    lock(windows).retain_event(event);
                }
                events(event);
            },
            handle,
        );
    }
}

fn update_layers(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), area: [f32; 4]) {
    // The order here is by control ID, independent of insertion or z-order.
    for id in 0x0372_d500..=0x0372_d512 {
        let layer = lock(windows).child(MAIN_WINDOW, id, true);
        if let Some(layer) = layer {
            set_bounds(windows, events, layer, area);
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn bounds(width: u32, height: u32) -> [f32; 4] {
    [0., 0., width as f32, height as f32]
}

/// The native call receives the UI dimensions. Refresh rate and the
/// fullscreen flag do not participate in layout.
pub(crate) fn update_resolution(width: u32, height: u32) {
    update_layers(&WINDOWS, &send_to_script, bounds(width, height));
}

pub(super) fn resize_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    width: u32,
    height: u32,
) {
    let area = bounds(width, height);
    {
        let mut registry = lock(windows);
        if width == 0 || height == 0 || hud::display_area(&registry) == Some(area) {
            return;
        }
        // A pending scene pick in the preceding coordinate space is stale.
        registry.cursor.pointer = None;
    }
    set_bounds(windows, events, MAIN_WINDOW, area);
    update_layers(windows, events, area);
    let scene = lock(windows).child(MAIN_WINDOW, SCENE_WINDOW_ID, false);
    if let Some(scene) = scene {
        set_bounds(windows, events, scene, area);
    }
}

/// Apply the layout part of a live client resize without changing any
/// display settings. The offscreen renderer has no client area.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_resize_ui_v1(width: u32, height: u32) {
    resize_with(&WINDOWS, &send_to_script, width, height);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    #[allow(unsafe_code)]
    fn invalid_handles_and_null_buffers_do_not_touch_the_callers_geometry() {
        let mut region = [1_f32, 2., 3., 4.];
        let mut local = [5_f32, 6.];
        let out = region.as_mut_ptr().cast();
        let point = local.as_mut_ptr().cast();
        // SAFETY: each non-null pointer refers to a live array of the expected size.
        unsafe {
            assert!(physical_area_into(u32::MAX, out));
            assert!(physical_area_into(MAIN_WINDOW, std::ptr::null_mut()));
            assert!(window_screen_transform_into(u32::MAX, out, point, true));
            assert!(window_screen_transform_into(
                MAIN_WINDOW,
                std::ptr::null(),
                point,
                false
            ));
            assert!(window_screen_transform_into(
                MAIN_WINDOW,
                out,
                std::ptr::null_mut(),
                true
            ));
        }
        assert_eq!(region, [1., 2., 3., 4.]);
        assert_eq!(local, [5., 6.]);
    }

    fn hierarchy() -> Mutex<WindowRegistry> {
        let mut registry = WindowRegistry::new();
        registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some(display_area((1024, 768)));
        for (parent, id, leading) in UI_HIERARCHY {
            registry.add_native(parent, id, leading).unwrap();
        }
        Mutex::new(registry)
    }

    #[test]
    fn a_root_trigger_hook_preserves_the_resized_screen_for_descendant_transforms() {
        let windows = hierarchy();
        let (top, control) = {
            let mut registry = lock(&windows);
            assert!(
                triggers::register(&mut registry, MAIN_WINDOW, 0, 0, false, Some(Vec::new()))
                    .is_some()
            );
            let top = registry
                .child(MAIN_WINDOW, UI_HIERARCHY[0].1, false)
                .unwrap();
            let (control, _) = registry.create(WINDOW_CLASS).unwrap();
            let window = registry.windows.get_mut(&control).unwrap();
            window.set_requested_area([12., 18., 60., 49.]);
            window.layouts.push(LayoutProc::Hud {
                anchor: 10,
                dimensions: [1024., 768.],
            });
            window.procedures = true;
            (top, control)
        };
        add_child(&windows, &|_| {}, top, control);
        resize_with(&windows, &|_| {}, 1280, 720);
        let registry = lock(&windows);
        assert_eq!(
            registry.windows[&top].physical_area(),
            Some([0., 0., 1280., 720.])
        );
        assert_eq!(
            registry.windows[&control].physical_area(),
            Some([268., -30., 316., 1.])
        );
        assert_eq!(registry.requested(control), Some([12., 18., 60., 49.]));
        assert_eq!(
            registry.window_to_screen(MAIN_WINDOW, [7., 9.]),
            Some([7., 9.])
        );
        assert_eq!(
            registry.window_to_screen(control, [7., 9.]),
            Some([275., -21.])
        );
        assert_eq!(
            registry.screen_to_window(control, [275., -21.]),
            Some((true, [7., 9.]))
        );
    }

    #[test]
    fn new_windows_transform_from_the_zero_physical_rectangle_until_placed() {
        let mut r = WindowRegistry::new();
        let (parent, _) = r.create(WINDOW_CLASS).unwrap();
        let (child, _) = r.create(WINDOW_CLASS).unwrap();
        r.insert_child(parent, child).unwrap();
        assert_eq!(r.window_to_screen(child, [2., 3.]), Some([2., 3.]));
        assert_eq!(r.screen_to_window(child, [2., 3.]), Some((true, [2., 3.])));
        r.windows.get_mut(&parent).unwrap().actual = Some([12., -5., 18., 6.]);
        assert_eq!(r.window_to_screen(child, [2., 3.]), Some([14., -2.]));
        assert_eq!(
            r.screen_to_window(child, [14., -2.]),
            Some((true, [2., 3.]))
        );
        r.windows.get_mut(&parent).unwrap().actual = None;
        r.attach_instance(parent).unwrap();
        assert_eq!(r.window_to_screen(child, [2., 3.]), None);
        assert_eq!(r.screen_to_window(child, [2., 3.]), None);
    }

    #[test]
    fn a_missing_parent_is_still_unknown_for_positioning_procedures() {
        let mut registry = WindowRegistry::new();
        let (handle, _) = registry.create(WINDOW_CLASS).unwrap();
        let control = registry.windows.get_mut(&handle).unwrap();
        assert_eq!(control.physical_area(), Some([0.; 4]));
        control.set_requested_area([2., 4., 12., 14.]);
        control.attached = true;
        control.procedures = true;
        control.layouts.push(LayoutProc::Simple(9));
        registry.place(handle);
        assert_eq!(registry.windows[&handle].physical_area(), None);
    }

    #[test]
    fn client_size_reaches_root_then_layers_in_id_order_then_scene_once() {
        let _: crate::ui_frame::ResizeUiV1 = oh_resize_ui_v1;
        let windows = hierarchy();
        let scene = init_scene_with(&windows, &|_| {}, 1024, 768).unwrap();
        let mut order = vec![MAIN_WINDOW];
        {
            let mut registry = lock(&windows);
            let mut layers = UI_HIERARCHY.map(|(_, id, _)| id);
            layers.sort_unstable();
            order.extend(layers.map(|id| registry.child(MAIN_WINDOW, id, true).unwrap()));
            order.push(scene);
            for handle in &order {
                registry
                    .windows
                    .get_mut(handle)
                    .unwrap()
                    .events
                    .insert(AREA_CHANGE_MESSAGE);
            }
        }
        let messages = RefCell::new(Vec::new());
        let callback = |event: UiEvent| {
            assert_eq!(event.kind, AREA_CHANGE_MESSAGE);
            let mut registry = lock(&windows);
            if event.window != MAIN_WINDOW {
                assert_eq!(registry.windows[&event.window].script_refs, 3);
                for handle in [event.window, event.source, event.destination] {
                    registry.release_result(handle);
                }
            }
            // As in the managed handler, read back the area inside the callback.
            assert_eq!(
                registry.rect_field(event.window, AREA_PROPERTY),
                Some(event.area)
            );
            messages.borrow_mut().push(event.window);
        };
        resize_with(&windows, &callback, 1600, 900);
        assert_eq!(messages.take(), order);
        resize_with(&windows, &callback, 1600, 900);
        resize_with(&windows, &callback, 0, 900);
        resize_with(&windows, &callback, 1280, 0);
        assert!(messages.take().is_empty());
        for handle in order {
            assert_eq!(
                lock(&windows).windows[&handle].actual,
                Some([0., 0., 1600., 900.])
            );
        }
    }

    #[test]
    fn updating_the_layers_alone_leaves_the_host_and_scene_unchanged() {
        let windows = hierarchy();
        let scene = init_scene_with(&windows, &|_| {}, 1024, 768).unwrap();
        update_layers(&windows, &|_| {}, bounds(1280, 720));
        let registry = lock(&windows);
        for handle in [MAIN_WINDOW, scene] {
            assert_eq!(
                registry.windows[&handle].actual,
                Some([0., 0., 1024., 768.])
            );
        }
        for (_, id, _) in UI_HIERARCHY {
            let handle = registry.child(MAIN_WINDOW, id, true).unwrap();
            assert_eq!(
                registry.windows[&handle].actual,
                Some([0., 0., 1280., 720.])
            );
        }
    }

    #[test]
    fn a_native_layer_repositions_children_from_their_requested_bounds() {
        let windows = hierarchy();
        let (layer, portrait) = {
            let mut registry = lock(&windows);
            let layer = registry.child(MAIN_WINDOW, 0x0372_d50d, true).unwrap();
            let (portrait, _) = registry.create(BUTTON_CLASS).unwrap();
            let window = registry.windows.get_mut(&portrait).unwrap();
            window
                .properties
                .insert(AREA_PROPERTY, PropertyValue::Rect([8., 704., 64., 760.]));
            window.procedures = true;
            window.layouts.push(LayoutProc::Hud {
                anchor: 6,
                dimensions: [1024., 768.],
            });
            (layer, portrait)
        };
        add_child(&windows, &|_| {}, layer, portrait);
        for (width, height) in [(1600, 900), (1280, 720), (1024, 768)] {
            let area = display_area((width, height));
            assert!(set_rect_float_with(
                &windows,
                &|_| {},
                layer,
                AREA_PROPERTY,
                area
            ));
            let registry = lock(&windows);
            assert_eq!(registry.windows[&layer].actual, Some(area));
            assert_eq!(
                registry.windows[&portrait].actual,
                Some([8., area[3] - 64., 64., area[3] - 8.])
            );
        }
    }
}
