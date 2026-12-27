use super::*;
use std::cell::{Cell, RefCell};

fn fixture() -> (Mutex<WindowRegistry>, u32, u32) {
    let mut registry = WindowRegistry::new();
    let first = registry.add_native(0, 10, false).unwrap();
    let second = registry.add_native(0, 20, false).unwrap();
    (Mutex::new(registry), first, second)
}

fn subscribe(windows: &Mutex<WindowRegistry>, handle: u32, enabled: bool) {
    lock(windows).set_registration(handle, TICK, enabled);
}

/// One pass with a script behind the sender of events.
fn listen(windows: &Mutex<WindowRegistry>, script: impl Fn(UiEvent)) {
    dispatch(windows, &|event| post(windows, event, &script));
}

fn delivered(windows: &Mutex<WindowRegistry>) -> Vec<u32> {
    let handles = RefCell::new(Vec::new());
    listen(windows, |event| {
        let mut registry = windows.try_lock().expect("callbacks are reentrant");
        handles.borrow_mut().push(event.window);
        registry.release_result(event.destination);
        registry.release_result(event.window);
    });
    handles.into_inner()
}

#[test]
fn a_tick_owns_the_handler_and_destination_until_the_script_releases_them() {
    let (windows, handle, other) = fixture();
    {
        let mut registry = lock(&windows);
        registry.set_registration(other, VISIBLE_MESSAGE, true);
        registry.windows.get_mut(&handle).unwrap().flags &= !3;
        registry.retain_result(Some(handle));
    }
    subscribe(&windows, handle, true);
    subscribe(&windows, handle, true);
    let calls = Cell::new(0);
    listen(&windows, |event| {
        calls.set(calls.get() + 1);
        assert_eq!(
            event,
            UiEvent {
                window: handle,
                kind: 12,
                source: 0,
                destination: handle,
                argument: 0,
                second: 0,
                third: 0,
                area: [0.; 4],
            }
        );
        let mut registry = windows.try_lock().unwrap();
        assert_eq!(registry.windows[&handle].script_refs, 3);
        registry.release_result(event.destination);
        registry.release_result(event.window);
    });
    assert_eq!(calls.get(), 1);
    assert_eq!(lock(&windows).windows[&handle].script_refs, 1);
}

#[test]
fn registration_order_survives_reordering_and_changes_on_detach_and_reattach() {
    let (windows, first, second) = fixture();
    subscribe(&windows, second, true);
    subscribe(&windows, first, true);
    lock(&windows).move_draw_order(first, true).unwrap();
    assert_eq!(delivered(&windows), [second, first]);
    grid::remove_child(&windows, &|_| unreachable!(), MAIN_WINDOW, second);
    assert_eq!(delivered(&windows), [first]);
    add_child(&windows, &|_| unreachable!(), MAIN_WINDOW, second);
    assert_eq!(delivered(&windows), [first, second]);
    subscribe(&windows, first, false);
    assert_eq!(delivered(&windows), [second]);
    subscribe(&windows, first, true);
    assert_eq!(delivered(&windows), [second, first]);
}

#[test]
fn a_window_already_in_the_native_tick_list_keeps_its_position() {
    let (windows, first, second) = fixture();
    let flags = lock(&windows).windows[&first].flags;
    assert!(set_uint32_with(
        &windows,
        &|_| unreachable!(),
        first,
        FLAGS_PROPERTY,
        flags | 8
    ));
    subscribe(&windows, second, true);
    assert_eq!(delivered(&windows), [second]);
    subscribe(&windows, first, true);
    assert_eq!(delivered(&windows), [first, second]);
    subscribe(&windows, first, false);
    subscribe(&windows, first, true);
    assert_eq!(delivered(&windows), [first, second]);
    subscribe(&windows, first, false);
    assert!(set_uint32_with(
        &windows,
        &|_| unreachable!(),
        first,
        FLAGS_PROPERTY,
        flags
    ));
    subscribe(&windows, first, true);
    assert_eq!(delivered(&windows), [second, first]);
}

#[test]
fn custom_detach_can_remove_all_script_events_while_the_window_is_still_attached() {
    let (windows, first, second) = fixture();
    let layout = {
        let mut registry = lock(&windows);
        for kind in [TICK, 17, VISIBLE_MESSAGE] {
            registry.set_registration(first, kind, true);
        }
        registry.set_registration(second, TICK, true);
        registry.retain_result(Some(first));
        registry
            .add_layout(Layout {
                top: vec![first],
                parent: Some(MAIN_WINDOW),
                ..Layout::default()
            })
            .unwrap()
    };
    let detached = Cell::new(false);
    shutdown_with(
        &windows,
        &|event| {
            assert_eq!(event, window_event(first, 17, 0));
            let mut registry = windows.try_lock().unwrap();
            registry.deregister_all_events(first);
            assert!(registry.windows[&first].attached);
            assert!(registry.windows[&first].events.is_empty());
            assert_eq!(registry.windows[&first].script_refs, 1);
            assert!(registry.windows[&first].tick_slot.is_none());
            detached.set(true);
        },
        layout,
    );
    assert!(detached.get());
    assert_eq!(delivered(&windows), [second]);
    lock(&windows).release_result(first);
    assert!(!lock(&windows).windows.contains_key(&first));
}

#[test]
fn clearing_script_events_preserves_native_tick_order_and_accepts_an_unknown_handle() {
    let (windows, first, second) = fixture();
    let flags = lock(&windows).windows[&first].flags;
    assert!(set_uint32_with(
        &windows,
        &|_| unreachable!(),
        first,
        FLAGS_PROPERTY,
        flags | BUTTON_STATE_FLAG
    ));
    subscribe(&windows, second, true);
    subscribe(&windows, first, true);
    for handle in [0, u32::MAX, first, first] {
        lock(&windows).deregister_all_events(handle);
    }
    assert_eq!(delivered(&windows), [second]);
    subscribe(&windows, first, true);
    assert_eq!(delivered(&windows), [first, second]);
}

#[test]
fn a_callback_can_remove_a_later_listener_and_add_a_new_one_in_the_same_pass() {
    let (windows, first, second) = fixture();
    let third = lock(&windows).add_native(0, 30, false).unwrap();
    subscribe(&windows, first, true);
    subscribe(&windows, second, true);
    let calls = RefCell::new(Vec::new());
    listen(&windows, |event| {
        calls.borrow_mut().push(event.window);
        if event.window == first {
            subscribe(&windows, second, false);
            subscribe(&windows, third, true);
            subscribe(&windows, first, false);
            subscribe(&windows, first, true);
        }
        let mut registry = lock(&windows);
        registry.release_result(event.window);
        registry.release_result(event.destination);
    });
    assert_eq!(calls.into_inner(), [first, third]);
    assert_eq!(delivered(&windows), [third, first]);
}

#[test]
fn five_frames_can_retire_a_layout_without_advancing_simulation_time() {
    let (windows, handle, _) = fixture();
    let layout = lock(&windows)
        .add_layout(Layout {
            top: vec![handle],
            parent: Some(MAIN_WINDOW),
            ..Layout::default()
        })
        .unwrap();
    subscribe(&windows, handle, true);
    let remaining = Cell::new(5);
    for _ in 0..7 {
        listen(&windows, |event| {
            lock(&windows).release_result(event.destination);
            remaining.set(remaining.get() - 1);
            if remaining.get() == 0 {
                subscribe(&windows, handle, false);
                shutdown_with(&windows, &|_| unreachable!(), layout);
                assert_eq!(lock(&windows).windows[&handle].script_refs, 1);
            }
            lock(&windows).release_result(event.window);
        });
    }
    assert_eq!(remaining.get(), 0);
    assert!(!lock(&windows).windows.contains_key(&handle));
    assert!(delivered(&windows).is_empty());
}
