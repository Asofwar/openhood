//! ScrollWindow owns a pair of child controls. It leaves the requested
//! content rectangles in place until a bar actually reports a change.
use super::*;

pub(super) const CHANGED: u32 = 0x8ef0_c8dd;

pub(super) fn modes(registry: &WindowRegistry, handle: u32) -> Option<[u32; 2]> {
    registry
        .windows
        .get(&handle)?
        .layouts
        .iter()
        .find_map(|layout| {
            if let LayoutProc::Scroll(modes) = layout {
                Some(*modes)
            } else {
                None
            }
        })
}

fn bar(registry: &WindowRegistry, handle: u32, id: u32) -> Option<u32> {
    registry
        .windows
        .get(&handle)?
        .children
        .iter()
        .copied()
        .find(|child| {
            registry
                .windows
                .get(child)
                .is_some_and(|w| w.id == id && family(w) == Family::Scrollbar)
        })
}

/// Automatic controls belong to the window tree alone. The constructor for
/// this path uses an empty ScrollbarDrawable, with a zero range and page.
pub(super) fn ensure_pair(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
) -> Option<[u32; 2]> {
    for (axis, id) in SCROLLBAR_IDS.into_iter().enumerate() {
        let mut registry = lock(windows);
        registry.windows.get(&handle)?;
        if bar(&registry, handle, id).is_some() {
            continue;
        }
        let child = registry.allocate()?;
        let mut control = Window::new(SCROLLBAR_CLASS);
        control.id = id;
        control.properties.extend([
            (
                SCROLLBAR_ORIENTATION,
                PropertyValue::Unsigned(axis as u32 + 1),
            ),
            (SCROLLBAR_TOP, PropertyValue::Signed(0)),
            (SCROLLBAR_VISIBLE, PropertyValue::Signed(0)),
            (
                DRAWABLE_PROPERTY,
                PropertyValue::Drawable(Box::new(DrawableObject::new(0x0f03_4637))),
            ),
        ]);
        registry.windows.insert(child, control);
        drop(registry);
        add_child(windows, events, handle, child);
    }
    // Attach may run managed code. Re-read both links before measuring.
    let registry = lock(windows);
    Some([
        bar(&registry, handle, SCROLLBAR_IDS[0])?,
        bar(&registry, handle, SCROLLBAR_IDS[1])?,
    ])
}

/// The procedure accepts refresh and control commands. Attach has a
/// different message mask, but the refresh immediately following it matches.
pub(super) fn refresh(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
) -> bool {
    let Some(modes) = modes(&lock(windows), handle) else {
        return false;
    };
    if !lay_out_scroll_bars(windows, events, handle, modes) {
        crate::saved_native_reader::record_initialization_stub("UIManager_SetupScrollbarsImpl");
    }
    true
}

/// A live script may consume the message before it reaches the parent.
/// The isolated registry used by callers with an event collector has no
/// managed reply channel.
pub(super) fn dispatch(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), event: UiEvent) {
    if std::ptr::eq(windows, &*WINDOWS) {
        input::command(windows, &script_reply, event);
    } else {
        input::command(
            windows,
            &|e| {
                events(e);
                0
            },
            event,
        );
    }
}

/// A ScrollWindow consumes a bar notification, including an unrelated
/// command ID. Only its two reserved IDs move the non-bar children.
pub(super) fn command(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    event: UiEvent,
) -> bool {
    let children = {
        let registry = lock(windows);
        if modes(&registry, event.window).is_none() {
            return false;
        }
        registry.windows[&event.window].children.clone()
    };
    let Some(axis) = SCROLLBAR_IDS
        .iter()
        .position(|&id| id == event.argument as u32)
    else {
        return true;
    };
    let delta = event.second.wrapping_sub(event.third) as f32;
    for child in children {
        let area = {
            let registry = lock(windows);
            let Some(parent) = registry.windows.get(&event.window) else {
                break;
            };
            if !parent.children.contains(&child) {
                continue;
            }
            if registry
                .windows
                .get(&child)
                .is_some_and(|w| SCROLLBAR_IDS.contains(&w.id))
            {
                continue;
            }
            registry.requested(child)
        };
        let placed = area.is_some_and(|mut area| {
            area[axis] += delta;
            area[axis + 2] += delta;
            store_area(windows, events, child, area)
        });
        if !placed {
            crate::saved_native_reader::record_initialization_stub("UIManager_SetupScrollbarsImpl");
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn panel() -> (Mutex<WindowRegistry>, u32, u32) {
        let mut r = WindowRegistry::new();
        let (panel, _) = r.create(WINDOW_CLASS).unwrap();
        let (item, _) = r.create(WINDOW_CLASS).unwrap();
        r.windows
            .get_mut(&panel)
            .unwrap()
            .set_requested_area([0., 0., 100., 80.]);
        r.windows
            .get_mut(&item)
            .unwrap()
            .set_requested_area([0., 0., 240., 160.]);
        r.insert_child(panel, item).unwrap();
        (Mutex::new(r), panel, item)
    }

    #[test]
    fn attach_refresh_builds_the_pair_once_and_further_refreshes_reuse_it() {
        let (windows, panel, item) = panel();
        let events = |_| {};
        assert!(setup_scrollbars_with(&windows, &events, panel, [2, 2]));
        assert_eq!(lock(&windows).windows[&panel].children, [item]);
        add_child(&windows, &events, MAIN_WINDOW, panel);
        let (x, y) = {
            let r = lock(&windows);
            let x = bar(&r, panel, SCROLLBAR_IDS[0]).unwrap();
            let y = bar(&r, panel, SCROLLBAR_IDS[1]).unwrap();
            assert_eq!(r.requested(x), Some([0., 62., 82., 80.]));
            assert_eq!(r.requested(y), Some([82., 0., 100., 62.]));
            for h in [x, y] {
                let w = &r.windows[&h];
                assert!(w.attached);
                assert_eq!(w.parent, Some(panel));
                assert_eq!(w.script_refs, 0);
                assert!(matches!(
                    w.properties.get(&DRAWABLE_PROPERTY),
                    Some(PropertyValue::Drawable(_))
                ));
            }
            (x, y)
        };
        assert!(setup_scrollbars_with(&windows, &events, panel, [1, 3]));
        assert_eq!(lock(&windows).requested(y), Some([82., 0., 100., 80.]));
        lock(&windows)
            .windows
            .get_mut(&item)
            .unwrap()
            .set_requested_area([0., 0., 240., 320.]);
        grid::change_flag(&windows, &events, panel, 0x400, true);
        let r = lock(&windows);
        assert_eq!(r.windows[&panel].children, [y, x, item]);
        assert_eq!(r.windows[&x].flags & 1, 0);
        assert_eq!(scrollbar_field(&r.windows[&y], SCROLLBAR_TOP), 320);
    }

    #[test]
    fn a_command_moves_only_the_content_and_reports_the_clamped_values() {
        let (windows, panel, item) = panel();
        let sent = RefCell::new(Vec::new());
        let events = |e| sent.borrow_mut().push(e);
        add_child(&windows, &events, MAIN_WINDOW, panel);
        assert!(setup_scrollbars_with(&windows, &events, panel, [2, 2]));
        assert_eq!(lock(&windows).windows[&panel].children, [item]);
        assert!(setup_scrollbars_with(&windows, &events, panel, [2, 2]));
        let mut r = lock(&windows);
        let x = bar(&r, panel, SCROLLBAR_IDS[0]).unwrap();
        let y = bar(&r, panel, SCROLLBAR_IDS[1]).unwrap();
        let control = r.windows.get_mut(&x).unwrap();
        control.events.insert(CHANGED);
        let mut out = Vec::new();
        bar_set_value(control, x, 250, true, &mut out).unwrap();
        deliver(&windows, r, &events, x, out);
        let messages = sent.take();
        assert_eq!(messages.len(), 1);
        let e = messages[0];
        assert_eq!((e.window, e.source, e.destination), (x, x, panel));
        assert_eq!((e.kind, e.second, e.third), (CHANGED, 0, 140));
        let r = lock(&windows);
        assert_eq!(r.requested(item), Some([-140., 0., 100., 160.]));
        assert_eq!(r.requested(y), Some([82., 0., 100., 62.]));
        assert_eq!(r.requested(x), Some([0., 62., 82., 80.]));
    }

    #[test]
    fn root_and_missing_handles_are_distinct_from_missing_geometry() {
        let windows = Mutex::new(WindowRegistry::new());
        let setup = |handle| setup_scrollbars_with(&windows, &|_| {}, handle, [1, 1]);
        assert!(setup(0));
        assert!(setup(u32::MAX));
        assert!(setup(MAIN_WINDOW));
        assert!(!setup(MAIN_WINDOW));
        let mut r = lock(&windows);
        r.windows
            .get_mut(&MAIN_WINDOW)
            .unwrap()
            .set_requested_area([0., 0., 640., 480.]);
        drop(r);
        assert!(setup(MAIN_WINDOW));
        let r = lock(&windows);
        assert_eq!(r.windows[&MAIN_WINDOW].children.len(), 2);
        for &h in &r.windows[&MAIN_WINDOW].children {
            assert_eq!(r.windows[&h].flags & 1, 0);
        }
    }
}
