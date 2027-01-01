//! Changes to the live window tree and the manager's modal stack.

use super::*;

const TOOL_HELPER: u32 = 0x0397_b562;

pub(crate) fn init_user_tool_helper() {
    init_tool_with(&WINDOWS, &send_to_script);
}

pub(super) fn init_tool_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
) -> Option<u32> {
    let handle = {
        let mut r = lock(windows);
        let area = r.windows.get(&MAIN_WINDOW)?.actual;
        let handle = r.allocate()?;
        let mut w = Window::new(CUSTOM_PROXY_CLASSES[0]);
        w.id = TOOL_HELPER;
        w.custom = TOOL_HELPER;
        w.native = true;
        w.flags |= 0x10 | 0x80;
        w.properties
            .insert(hud::FILL_COLOR, PropertyValue::Unsigned(0));
        if let Some(area) = area {
            w.set_requested_area(area);
        }
        r.windows.insert(handle, w);
        handle
    };
    events(load_event(LOAD_EVENT, handle));
    add_child(windows, events, MAIN_WINDOW, handle);
    let mut r = lock(windows);
    r.move_draw_order(handle, false);
    r.windows.get_mut(&handle)?.trigger_dispatch = true;
    Some(handle)
}

pub(crate) fn is_custom_proxy(handle: u32) -> bool {
    lock(&WINDOWS)
        .windows
        .get(&handle)
        .is_some_and(|w| w.factory)
}

pub(crate) fn top_window(child: u32, layer: u32, add: bool) {
    let parent = lock(&WINDOWS).child(MAIN_WINDOW, layer, true);
    let Some(parent) = parent else { return };
    if add {
        if child != MAIN_WINDOW && child != parent {
            add_child_window(parent, child);
        }
    } else {
        remove_child(parent, child);
    }
}

pub(crate) fn remove_child(parent: u32, child: u32) {
    remove_child_with(&WINDOWS, &send_to_script, parent, child);
}

pub(super) fn accepts_child(r: &WindowRegistry, parent: u32, child: u32) -> bool {
    if child == MAIN_WINDOW || !r.windows.contains_key(&child) {
        return false;
    }
    let mut cursor = Some(parent);
    // Apart from a cycle through this child, refuse a pre-existing broken
    // ancestor chain. Walking a cyclic parent list must always terminate.
    for _ in 0..r.windows.len() {
        let Some(h) = cursor else { return true };
        if h == child {
            return false;
        }
        let Some(window) = r.windows.get(&h) else {
            return false;
        };
        cursor = window.parent;
    }
    cursor.is_none()
}

/// AddChild is void. Missing windows, a root as child, and cycles cannot
/// form a link. A child has one parent and appears in its list exactly once.
pub(super) fn link_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    parent: u32,
    child: u32,
) {
    let previous = {
        let mut r = lock(windows);
        if !accepts_child(&r, parent, child) {
            return;
        }
        let previous = r.windows[&child].parent;
        if previous == Some(parent) {
            // Relink at the normal insertion position without a second
            // attachment or another reference from the same parent.
            if let Some(w) = r.windows.get_mut(&parent) {
                w.children.retain(|&h| h != child);
            }
            let _ = r.insert_child(parent, child);
            return;
        }
        if let Some(old) = previous {
            if !linked(&r, old, child) {
                return;
            }
            r.unlink_grid_child(old, child);
        }
        previous
    };
    if let Some(old) = previous {
        // Transfer the parent reference directly. During the detach event a
        // script can remove the destination or otherwise change the tree.
        grid::remove_child(windows, events, old, child);
        let mut r = lock(windows);
        if !accepts_child(&r, parent, child) || r.windows[&child].parent.is_some() {
            r.release_windows(vec![child]);
            return;
        }
    }
    add_child(windows, events, parent, child);
}

/// The detach message may reenter RemoveChild. The list is unlinked before
/// the message, while the child's parent is still visible during delivery.
fn linked(r: &WindowRegistry, parent: u32, child: u32) -> bool {
    r.windows
        .get(&parent)
        .is_some_and(|p| p.children.contains(&child))
        && r.windows
            .get(&child)
            .is_some_and(|c| c.parent == Some(parent))
}

pub(super) fn remove_child_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    parent: u32,
    child: u32,
) {
    if !linked(&lock(windows), parent, child) {
        return;
    }
    lock(windows).unlink_grid_child(parent, child);
    grid::remove_child(windows, events, parent, child);
    lock(windows).release_windows(vec![child]);
}

pub(crate) fn destroy_children(parent: u32) {
    destroy_children_with(&WINDOWS, &send_to_script, parent);
}

fn destroy_children_with(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), parent: u32) {
    loop {
        let child = lock(windows).child_at(parent, 0);
        let Some(child) = child else { break };
        if !linked(&lock(windows), parent, child) {
            break;
        }
        lock(windows).unlink_grid_child(parent, child);
        grid::remove_child(windows, events, parent, child);
        // Destruction tears down descendants even when a script still owns
        // the detached root. A simple RemoveChild preserves that subtree.
        destroy_children_with(windows, events, child);
        let mut r = lock(windows);
        if let Some(mut w) = r.windows.remove(&child) {
            r.release_window_effects(child, &w);
            let (drawables, fields) = std::mem::take(&mut w.properties)
                .into_iter()
                .partition(|(_, value)| matches!(value, PropertyValue::Drawable(_)));
            w.properties = drawables;
            r.release_window_drawables(&mut w);
            w.properties = fields;
            r.modals.retain(|&h| h != child);
            r.grid_text.remove(&child);
            w.layouts.clear();
            w.procedures = false;
            w.camera_flash = false;
            w.trigger_dispatch = false;
            r.triggers.forget(child);
            w.cycle = None;
            w.events.clear();
            w.grid = GridState::default();
            r.windows.insert(child, w);
        }
        r.release_windows(vec![child]);
    }
}

impl WindowRegistry {
    /// Geometric hit testing stays independent of modal input routing.
    /// An open list hangs at the main window, but belongs to its combo box.
    pub(super) fn modal_target(&self, hit: Option<u32>) -> Option<u32> {
        let Some(&active) = self.modals.last() else {
            return hit;
        };
        let mut ancestor = hit;
        while let Some(node) = ancestor {
            if node == active {
                return hit;
            }
            ancestor = self
                .input
                .list_owner(node)
                .or_else(|| self.windows.get(&node).and_then(|w| w.parent));
        }
        Some(active)
    }
}

pub(crate) fn is_modal(handle: u32) -> bool {
    lock(&WINDOWS).modals.contains(&handle)
}

pub(crate) fn modal_window() -> u32 {
    let mut r = lock(&WINDOWS);
    let active = r.modals.last().copied();
    r.retain_result(active)
}

pub(crate) fn set_modal(handle: u32, begin: bool) -> bool {
    modal_with(
        &WINDOWS,
        &send_to_script,
        &|h| input::set_focus(0, h),
        handle,
        begin,
    )
}

pub(super) fn modal_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    focus: &dyn Fn(u32),
    handle: u32,
    begin: bool,
) -> bool {
    let active = {
        let mut r = lock(windows);
        if !r.windows.contains_key(&handle) {
            return false;
        }
        match (begin, r.modals.iter().position(|&h| h == handle)) {
            (true, None) => r.modals.push(handle),
            (false, Some(index)) => {
                r.modals.remove(index);
                if index != r.modals.len() {
                    return true;
                }
            }
            _ => return false,
        }
        r.modals
            .last()
            .copied()
            .filter(|h| r.windows[h].parent.is_some())
    };
    if let Some(active) = active {
        grid::change_flag(windows, events, active, LEADING_CHILD, true);
        let raised = {
            let mut r = lock(windows);
            r.modals.last() == Some(&active) && r.move_draw_order(active, true).is_some()
        };
        if raised {
            focus(active);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn adding_a_child_preserves_a_single_link_and_rejects_cycles() {
        let mut r = WindowRegistry::new();
        let first = r.add_native(0, 11, false).unwrap();
        let second = r.add_native(0, 12, false).unwrap();
        let child = r.add_native(11, 13, false).unwrap();
        r.windows.get_mut(&child).unwrap().events.insert(0x11);
        let windows = Mutex::new(r);
        let detached = RefCell::new(Vec::new());
        let events = |e: UiEvent| {
            if e.kind == 0x11 {
                detached
                    .borrow_mut()
                    .push(lock(&windows).windows[&e.window].parent);
            }
        };
        for (parent, target) in [
            (0, child),
            (first, 0),
            (child, child),
            (child, MAIN_WINDOW),
            (child, first),
            (first, child),
        ] {
            link_with(&windows, &events, parent, target);
        }
        assert_eq!(lock(&windows).windows[&first].children, [child]);
        assert!(detached.borrow().is_empty());
        link_with(&windows, &events, second, child);
        let r = lock(&windows);
        assert_eq!(*detached.borrow(), [Some(first)]);
        assert!(r.windows[&first].children.is_empty());
        assert_eq!(r.windows[&second].children, [child]);
        assert_eq!(r.windows[&child].parent, Some(second));
        assert!(r.windows[&child].attached);
    }

    #[test]
    fn modal_stack_restores_the_previous_window_and_routes_outside_clicks() {
        let mut r = WindowRegistry::new();
        let a = r.add_native(0, 10, false).unwrap();
        let child = r.add_native(10, 11, false).unwrap();
        let b = r.add_native(0, 20, false).unwrap();
        let c = r.add_native(0, 30, false).unwrap();
        let windows = Mutex::new(r);
        let focused = RefCell::new(Vec::new());
        let set = |h, begin| {
            modal_with(
                &windows,
                &|_| {},
                &|h| focused.borrow_mut().push(h),
                h,
                begin,
            )
        };
        assert!(!set(0, true));
        assert!(set(a, true));
        assert_eq!(lock(&windows).modal_target(Some(child)), Some(child));
        assert_eq!(lock(&windows).modal_target(Some(c)), Some(a));
        assert!(set(b, true));
        assert!(!set(a, true));
        assert!(set(c, true));
        assert!(set(b, false));
        assert!(!set(b, false));
        assert!(set(c, false));
        assert_eq!(lock(&windows).child_at(MAIN_WINDOW, 0), Some(a));
        assert_eq!(*focused.borrow(), [a, b, c, a]);
        assert!(set(a, false));
        assert_eq!(lock(&windows).modal_target(None), None);
        assert_ne!(lock(&windows).windows[&a].flags & LEADING_CHILD, 0);
    }

    #[test]
    fn unlink_preserves_owned_subtrees_while_destruction_empties_them() {
        let mut r = WindowRegistry::new();
        let a = r.add_native(0, 10, false).unwrap();
        let child = r.add_native(10, 11, false).unwrap();
        r.retain_result(Some(a));
        let windows = Mutex::new(r);
        remove_child_with(&windows, &|_| {}, child, a);
        assert!(lock(&windows).windows[&a].attached);
        remove_child_with(&windows, &|_| {}, MAIN_WINDOW, a);
        assert!(!lock(&windows).windows[&child].attached);
        assert_eq!(lock(&windows).child_at(a, 0), Some(child));
        add_child(&windows, &|_| {}, MAIN_WINDOW, a);
        destroy_children_with(&windows, &|_| {}, MAIN_WINDOW);
        let r = lock(&windows);
        assert!(r.windows.contains_key(&a));
        assert!(!r.windows.contains_key(&child));
        assert!(r.windows[&a].children.is_empty());
    }

    #[test]
    fn destroying_grid_children_drops_the_internal_window_link() {
        let mut r = WindowRegistry::new();
        let (grid, _) = r.create(GRID_CLASS).unwrap();
        let inner = r.windows[&grid].grid.inner.unwrap();
        let windows = Mutex::new(r);
        destroy_children_with(&windows, &|_| {}, grid);
        let r = lock(&windows);
        assert!(!r.windows.contains_key(&inner));
        assert_eq!(r.windows[&grid].grid.inner, None);
    }

    #[test]
    fn tool_helper_is_a_background_custom_layer() {
        let mut r = WindowRegistry::new();
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 300., 100.]);
        let other = r.add_native(0, 10, false).unwrap();
        let windows = Mutex::new(r);
        let helper = init_tool_with(&windows, &|_| {}).unwrap();
        let r = lock(&windows);
        assert_eq!(r.child_at(MAIN_WINDOW, 0), Some(other));
        assert_eq!(r.child(MAIN_WINDOW, TOOL_HELPER, true), Some(helper));
        let w = &r.windows[&helper];
        assert_eq!(w.actual, r.windows[&MAIN_WINDOW].actual);
        assert_eq!(w.custom, TOOL_HELPER);
        assert_eq!(w.flags & 0x90, 0x90);
        assert!(w.trigger_dispatch);
        assert!(!w.factory);
    }
}
