//! Exercise the same routing as the host, without a display or a managed VM.
use super::*;
use std::cell::RefCell;

fn child(registry: &mut WindowRegistry, parent: u32, class: u32, area: [f32; 4]) -> u32 {
    let (handle, _) = registry.create(class).unwrap();
    registry.insert_child(parent, handle).unwrap();
    let window = registry.windows.get_mut(&handle).unwrap();
    window.attached = true;
    window.actual = Some(area);
    handle
}

fn panel() -> (Mutex<WindowRegistry>, u32, u32) {
    let mut r = WindowRegistry::new();
    r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 100., 100.]);
    let parent = child(&mut r, MAIN_WINDOW, WINDOW_CLASS, [0., 0., 100., 100.]);
    let b = child(&mut r, parent, BUTTON_CLASS, [20., 30., 60., 70.]);
    let button = r.windows.get_mut(&b).unwrap();
    button.id = 321;
    button
        .properties
        .insert(BUTTON_TYPE, PropertyValue::Unsigned(3));
    button.events.extend([DOWN, UP, CLICK]);
    (Mutex::new(r), parent, b)
}

fn mouse(kind: u32, x: f32) -> UiMouseV1 {
    UiMouseV1 {
        kind,
        position: [x, 0.5],
        key: if matches!(kind, DOWN | UP) { 1000 } else { 0 },
        modifiers: if kind == DOWN { 9 } else { 1 },
    }
}

#[test]
#[ignore = "requires the installed UI package"]
fn installed_time_and_portrait_controls_receive_pointer_events() -> Result<()> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let ui = std::path::Path::new(&game).join("Game/Bin/UI/UI.package");
    let scratch = tempfile::tempdir()?;
    let vfs = oh_vfs::Vfs::with_cache(
        vec![oh_vfs::Source::new(ui, 0)],
        &scratch.path().join("index"),
    )?;
    for (instance, ids) in [
        (0x9a55_9d7f_4b36_1e31u64, 0x47e9_7a01u32..=0x47e9_7a05),
        (0xc689_e184_f892_79cb, 0xf6fd_a501..=0xf6fd_a508),
    ] {
        let entry = vfs
            .iter_type(LAYOUT_TYPE)
            .find(|item| item.tgi().instance == instance)
            .context("HUD layout missing")?;
        let graph = parse_layout(&vfs.read(&entry)?)?;
        let mut r = WindowRegistry::new();
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 1366., 768.]);
        let layer = r
            .add_native(0, UI_HIERARCHY[0].1, false)
            .context("HUD layer")?;
        let windows = Mutex::new(r);
        build_layout(&windows, &|_| {}, &graph, Some(layer)).context("HUD layout rejected")?;
        let events = RefCell::new(Vec::new());
        let callback = |e: UiEvent| {
            events.borrow_mut().push(e);
            0
        };
        let router = Router {
            windows: &windows,
            callback: &callback,
        };
        let mut original_sizes = BTreeMap::new();
        for (width, height) in [
            (1366, 768),
            (1024, 768),
            (1600, 900),
            (1280, 720),
            (1366, 768),
        ] {
            resolution::resize_with(&windows, &|_| {}, width, height);
            let [_, _, width, height] = hud::display_area(&lock(&windows)).unwrap();
            for id in ids.clone() {
                let (handle, point) = {
                    let mut r = lock(&windows);
                    let h = r.child(MAIN_WINDOW, id, true).context("missing control")?;
                    let h = if id > 0xf000_0000 {
                        r.child(h, 3, false).context("portrait button")?
                    } else {
                        h
                    };
                    let w = r.windows.get_mut(&h).unwrap();
                    assert_eq!(w.word_or(BUTTON_TYPE, 1), 3);
                    assert_eq!(w.word_or(BUTTON_FLAGS, 0), 0);
                    w.events.extend([DOWN, UP, CLICK]);
                    let [l, t, right, bottom] = w.actual.context("button area")?;
                    let size = [right - l, bottom - t];
                    let original = original_sizes.entry(id).or_insert(size);
                    assert_eq!(size, *original);
                    let origin = r.window_to_screen(h, [0., 0.]).context("button origin")?;
                    assert!(
                        origin[0] >= 0.
                            && origin[0] + size[0] <= width
                            && origin[1] >= 0.
                            && origin[1] + size[1] <= height,
                        "control {id:x}: {origin:?}, {size:?} on {width}x{height}"
                    );
                    (
                        h,
                        r.window_to_screen(h, [(right - l) * 0.5, (bottom - t) * 0.5])
                            .context("button position")?,
                    )
                };
                let hit = router.hit(point);
                assert_eq!(hit, Some(handle), "control {id:x}, centre {point:?}");
                let mut input = mouse(DOWN, point[0] / width);
                input.position[1] = point[1] / height;
                assert!(lock(&windows).hud_press(input.position));
                router.pointer(input);
                router.pointer(UiMouseV1 { kind: UP, ..input });
                let sequence = events.take();
                assert_eq!(
                    sequence
                        .iter()
                        .map(|e| (e.kind, e.window))
                        .collect::<Vec<_>>(),
                    [(DOWN, handle), (UP, handle), (CLICK, handle)],
                    "control {id:x}, centre {point:?}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn reentrant_capture_change_wins_over_the_interrupted_request() {
    let (windows, parent, b) = panel();
    let replacement = child(
        &mut lock(&windows),
        parent,
        WINDOW_CLASS,
        [70., 0., 100., 100.],
    );
    lock(&windows)
        .windows
        .get_mut(&b)
        .unwrap()
        .events
        .insert(CAPTURE);
    let callback = |e: UiEvent| {
        if e.kind == CAPTURE && e.source == parent {
            let nested = Router {
                windows: &windows,
                callback: &|_| 0,
            };
            nested.capture(MOUSE, Some(replacement), true);
        }
        0
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.capture(MOUSE, Some(b), true);
    router.capture(MOUSE, Some(parent), false);
    assert_eq!(router.slot(MOUSE).capture, Some(replacement));
    assert!(router.slot(MOUSE).buttons_only);
}

#[test]
fn input_propagation_keeps_destination_and_recomputes_local_coordinates() {
    let (windows, _, b) = panel();
    let label = child(&mut lock(&windows), b, WINDOW_CLASS, [4., 4., 20., 24.]);
    let received = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        received.borrow_mut().push(e);
        1
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.pointer(mouse(DOWN, 0.25));
    assert!(received.borrow().is_empty());
    lock(&windows).windows.get_mut(&label).unwrap().flags |= PROPAGATE;
    router.pointer(mouse(DOWN, 0.25));
    let event = received.borrow()[0];
    assert_eq!(
        (event.window, event.destination, event.area),
        (b, label, [5., 20., 0., 0.])
    );
}

#[test]
fn press_mode_and_toggle_respect_command_id_and_disable_state() {
    let (windows, _, b) = panel();
    {
        let mut r = lock(&windows);
        let w = r.windows.get_mut(&b).unwrap();
        for (key, value) in [(BUTTON_TYPE, 2), (BUTTON_FLAGS, 1), (COMMAND, 123)] {
            w.properties.insert(key, PropertyValue::Unsigned(value));
        }
    }
    let clicks = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        if e.kind == CLICK {
            clicks.borrow_mut().push((e.argument, e.second, e.third));
        }
        0
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.pointer(mouse(DOWN, 0.25));
    assert_eq!(*clicks.borrow(), [(123, 123, 1)]);
    router.pointer(mouse(UP, 0.25));
    router.pointer(mouse(DOWN, 0.25));
    router.pointer(mouse(UiMouseV1::CANCEL, 0.25));
    lock(&windows).windows.get_mut(&b).unwrap().flags &= !2;
    router.pointer(mouse(DOWN, 0.25));
    router.pointer(mouse(UP, 0.25));
    assert_eq!(*clicks.borrow(), [(123, 123, 1), (123, 123, 0)]);
}

#[test]
fn scene_messages_read_the_last_displayed_pick_and_capture_across_the_hud() {
    let windows = Mutex::new(WindowRegistry::new());
    lock(&windows).windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 100., 100.]);
    let scene = init_scene_with(&windows, &|_| {}, 100, 100).unwrap();
    let hud = child(
        &mut lock(&windows),
        MAIN_WINDOW,
        BUTTON_CLASS,
        [0., 30., 40., 70.],
    );
    let events = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        let hit = pick::tests::current_hit(&windows, e.window);
        events
            .borrow_mut()
            .push((e.kind, e.area, e.argument, e.third, hit));
        assert_eq!((e.window, e.source, e.destination), (scene, 0, scene));
        let control = Router {
            windows: &windows,
            callback: &|_| 0,
        };
        match e.kind {
            DOWN => control.capture(MOUSE, Some(scene), false),
            UP => control.release(MOUSE, scene),
            _ => (),
        }
        1
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.pointer(mouse(MOVE, 0.75));
    assert!(events.borrow().is_empty());
    lock(&windows)
        .windows
        .get_mut(&scene)
        .unwrap()
        .events
        .extend([MOVE, DOWN, UP]);
    router.pointer(mouse(MOVE, 0.5));
    let object = 0xfedc_ba98_7654_3210;
    pick::tests::publish_sim(&windows, object);
    assert!(!lock(&windows).hud_press([0.75, 0.5]));
    router.pointer(mouse(DOWN, 0.75));
    assert_eq!(router.slot(MOUSE).capture, Some(scene));
    router.pointer(mouse(UP, 0.25));
    assert_eq!(router.slot(MOUSE).capture, None);
    router.pointer(mouse(MOVE, 0.25));
    assert_eq!(router.slot(MOUSE).focus, Some(hud));
    assert_eq!(
        events.take(),
        [
            (MOVE, [50., 50., 0., 0.], 0, 1, ([-1, -1], 0)),
            (DOWN, [75., 50., 0., 0.], 1000, 9, ([50, 50], object)),
            (UP, [25., 50., 0., 0.], 1000, 1, ([50, 50], object)),
        ]
    );
}

#[test]
fn a_scene_wheel_event_carries_the_signed_delta_without_generating_a_click() {
    let windows = Mutex::new(WindowRegistry::new());
    lock(&windows).windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 100., 100.]);
    let scene = init_scene_with(&windows, &|_| {}, 100, 100).unwrap();
    lock(&windows)
        .windows
        .get_mut(&scene)
        .unwrap()
        .events
        .extend([DOWN, UP, UiMouseV1::WHEEL, CLICK]);
    let wheel = |key| UiMouseV1 {
        key,
        ..mouse(UiMouseV1::WHEEL, 0.5)
    };
    for invalid in [0, -32769, 32768] {
        assert_eq!(queue_with(&windows, wheel(invalid)), 0);
    }
    assert_eq!(queue_with(&windows, wheel(-60)), 1);
    let events = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        events
            .borrow_mut()
            .push((e.kind, e.destination, e.argument, e.second, e.third));
        0
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    let packets = std::mem::take(&mut lock(&windows).input.queue);
    for packet in packets {
        router.pointer(packet);
    }
    assert_eq!(events.take(), [(9, scene, -60, -60, 1)]);
    assert_eq!(router.slot(0).focus, None);
    assert_eq!(router.slot(MOUSE).capture, None);
}

#[test]
fn a_scene_click_is_not_an_hud_drag_but_capture_owns_the_next_press() {
    let (windows, scene, b) = panel();
    lock(&windows).windows.get_mut(&scene).unwrap().custom = SCENE_CUSTOM_CONTROL;
    let router = Router {
        windows: &windows,
        callback: &|_| 0,
    };
    assert!(!lock(&windows).hud_press([0.8, 0.5]));
    assert!(lock(&windows).hud_press([0.25, 0.5]));
    router.pointer(mouse(DOWN, 0.25));
    assert_eq!(router.slot(MOUSE).capture, Some(b));
    assert!(lock(&windows).hud_press([0.8, 0.5]));
    router.pointer(mouse(UiMouseV1::CANCEL, 0.25));
    assert!(!lock(&windows).hud_press([0.8, 0.5]));
    assert_eq!(router.slot(MOUSE).focus, None);
    assert_eq!(router.slot(MOUSE).capture, None);
}

#[test]
fn detaching_a_pressed_button_releases_it_and_returns_focus_to_the_parent() {
    let (windows, parent, b) = panel();
    lock(&windows)
        .windows
        .get_mut(&b)
        .unwrap()
        .events
        .insert(CAPTURE);
    let router = Router {
        windows: &windows,
        callback: &|_| 0,
    };
    router.pointer(mouse(DOWN, 0.25));
    let received = RefCell::new(Vec::new());
    lock(&windows)
        .windows
        .get_mut(&b)
        .unwrap()
        .events
        .insert(LOST);
    lock(&windows)
        .windows
        .get_mut(&parent)
        .unwrap()
        .events
        .insert(LOST);
    detach(
        &windows,
        &|e| {
            received.borrow_mut().push((e.window, e.kind, e.source));
            i32::from(e.kind == LOST)
        },
        b,
    );
    assert_eq!(
        *received.borrow(),
        [(b, LOST, b), (b, CAPTURE, 0), (b, LOST, b)]
    );
    assert_eq!(router.slot(MOUSE).capture, None);
    assert_eq!(router.slot(MOUSE).focus, Some(parent));
    assert_eq!(router.slot(0).focus, Some(parent));
    assert_eq!(
        lock(&windows).windows[&b].state_word().unwrap() & (2 | 8 | 16),
        0
    );
}

#[test]
fn sortable_input_moves_to_the_front_below_leading_siblings() {
    let (windows, parent, b) = panel();
    let mut r = lock(&windows);
    r.windows.get_mut(&b).unwrap().flags |= 4;
    let sibling = child(&mut r, parent, WINDOW_CLASS, [50., 0., 100., 100.]);
    let leading = child(&mut r, parent, WINDOW_CLASS, [80., 0., 100., 100.]);
    r.windows.get_mut(&leading).unwrap().flags |= LEADING_CHILD;
    drop(r);
    let router = Router {
        windows: &windows,
        callback: &|_| 0,
    };
    router.pointer(mouse(DOWN, 0.25));
    assert_eq!(
        lock(&windows).windows[&parent].children,
        [leading, b, sibling]
    );
}

#[test]
fn pressing_a_radio_button_delivers_pointer_then_click_to_the_original_listeners() {
    let (windows, parent, b) = panel();
    let received = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        assert!(windows.try_lock().is_ok());
        received.borrow_mut().push(e);
        0
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.pointer(mouse(DOWN, 0.25));
    assert_eq!(router.slot(MOUSE).capture, Some(b));
    assert_eq!(lock(&windows).windows[&b].state_word(), Some(2 | 8 | 16));
    router.pointer(mouse(UP, 0.25));
    assert_eq!(router.slot(MOUSE).capture, None);
    assert_eq!(lock(&windows).windows[&b].state_word(), Some(4 | 8 | 16));
    let events = received.into_inner();
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [DOWN, UP, CLICK]
    );
    assert_eq!(
        (events[0].window, events[0].source, events[0].destination),
        (b, 0, b)
    );
    assert_eq!(
        (events[0].argument, events[0].second, events[0].third),
        (1000, 1000, 9)
    );
    assert_eq!(events[0].area, [5., 20., 0., 0.]);
    assert_eq!(
        (events[2].window, events[2].source, events[2].destination),
        (b, b, parent)
    );
    assert_eq!(
        (events[2].argument, events[2].second, events[2].third),
        (321, 0, 1)
    );
}

#[test]
fn a_handled_mouse_down_stops_before_the_native_button_and_parent() {
    let (windows, _, b) = panel();
    let mut down = mouse(DOWN, 0.25);
    down.key = 1002;
    down.modifiers = 32;
    let received = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        received.borrow_mut().push((e.window, e.kind, e.argument));
        1
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.pointer(down);
    assert_eq!(router.slot(MOUSE).capture, None);
    assert_eq!(*received.borrow(), [(b, DOWN, 1002)]);
}

#[test]
fn full_capture_defers_focus_and_release_outside_cancels_the_click() {
    let (windows, parent, b) = panel();
    let received = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        received.borrow_mut().push(e);
        0
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.pointer(mouse(DOWN, 0.25));
    router.pointer(mouse(MOVE, 0.75));
    assert_eq!(router.slot(MOUSE).focus, Some(b));
    assert_eq!(router.slot(MOUSE).pending, Some(parent));
    assert_eq!(lock(&windows).input.cursor_owner(parent), b);
    router.pointer(mouse(UP, 0.75));
    assert_eq!(router.slot(MOUSE).capture, None);
    assert_eq!(router.slot(MOUSE).focus, Some(parent));
    assert_eq!(lock(&windows).input.cursor_owner(parent), parent);
    let events = received.into_inner();
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [DOWN, UP]
    );
    assert_eq!(events[1].area, [55., 20., 0., 0.]);
    assert_eq!(lock(&windows).windows[&b].state_word().unwrap() & 10, 0);
}

#[test]
fn hit_rejection_keeps_the_lower_window_eligible_and_honours_clipping() {
    let (windows, parent, b) = panel();
    let top = child(
        &mut lock(&windows),
        parent,
        WINDOW_CLASS,
        [10., 10., 35., 60.],
    );
    {
        let mut r = lock(&windows);
        let w = r.windows.get_mut(&top).unwrap();
        w.flags |= 0x20 | 0x400;
        w.events.insert(HIT);
        child(&mut r, top, WINDOW_CLASS, [0., 0., 30., 60.]);
    }
    let callback = |e: UiEvent| {
        assert!(windows.try_lock().is_ok());
        assert_eq!(
            (e.window, e.kind, e.source, e.destination),
            (top, HIT, top, top)
        );
        assert_eq!(e.area, [15., 40., 0., 0.]);
        1
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    assert_eq!(router.hit([25., 50.]), Some(b));
    assert_eq!(router.hit([40., 50.]), Some(b));
}

#[test]
fn button_only_capture_keeps_hover_free_and_notifies_the_previous_owner() {
    let (windows, parent, b) = panel();
    for h in [parent, b] {
        lock(&windows)
            .windows
            .get_mut(&h)
            .unwrap()
            .events
            .insert(CAPTURE);
    }
    let received = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        received
            .borrow_mut()
            .push((e.window, e.source, e.destination, e.argument));
        0
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.focus(MOUSE, Some(parent));
    router.capture(MOUSE, Some(b), true);
    assert_eq!(router.slot(MOUSE).focus, Some(parent));
    router.capture(MOUSE, Some(parent), false);
    router.release(MOUSE, b);
    assert_eq!(router.slot(MOUSE).capture, Some(parent));
    router.release(MOUSE, parent);
    assert_eq!(
        *received.borrow(),
        [
            (b, b, b, 1),
            (b, parent, b, 1),
            (parent, parent, parent, 1),
            (parent, 0, parent, 1)
        ]
    );
}
