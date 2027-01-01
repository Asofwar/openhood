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

fn list(flags: u32, visible: u32) -> (Mutex<WindowRegistry>, u32) {
    let mut r = WindowRegistry::new();
    r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 400., 300.]);
    let handle = child(&mut r, MAIN_WINDOW, COMBO_BOX_CLASS, [10., 20., 170., 44.]);
    let w = r.windows.get_mut(&handle).unwrap();
    w.id = 124;
    w.events
        .extend([combo::OPENED, combo::CHANGE, combo::TOOLTIP]);
    w.properties.extend([
        (combo::FONT, PropertyValue::Unsigned(0)),
        (combo::FLAGS, PropertyValue::Unsigned(flags)),
        (combo::VISIBLE_COUNT, PropertyValue::Unsigned(visible)),
        (combo::OFFSET, PropertyValue::Float(-3.)),
        (
            combo::LIST_DRAWABLE,
            PropertyValue::Drawable(Box::new(DrawableObject::new(123))),
        ),
        (
            COMBO_VALUE_LIST_PROPERTY,
            PropertyValue::TextList(vec!["раз".into(), "два".into(), "два".into()]),
        ),
    ]);
    (Mutex::new(r), handle)
}

fn pointer_at(kind: u32, x: f32, y: f32) -> UiMouseV1 {
    UiMouseV1 {
        position: [x / 400., y / 300.],
        ..mouse(kind, 0.)
    }
}

#[test]
fn hover_list_routes_duplicate_labels_by_cell_and_releases_the_borrowed_frame() {
    let (windows, handle) = list(6, u32::MAX);
    let events = RefCell::new(Vec::new());
    let callback = |event: UiEvent| {
        let open = combo::invoke(&windows, &|_| 0, handle, 10, 0, None);
        events.borrow_mut().push((event.kind, event.second, open));
        1
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.pointer(pointer_at(MOVE, 20., 30.));
    assert_eq!(events.take(), [(combo::OPENED, 1, 1)]);
    assert_eq!(router.slot(0).focus, None);
    let grid = router.slot(MOUSE).capture.unwrap();
    assert!(router.slot(MOUSE).buttons_only);
    let frame = {
        let r = lock(&windows);
        let grid = &r.windows[&grid];
        assert_eq!(grid.class, GRID_CLASS);
        assert_eq!(grid.grid.cells.len(), 3);
        let frame = grid.parent.unwrap();
        assert_eq!(r.windows[&frame].actual, Some([10., 41., 170., 117.]));
        assert!(r.popup_drawable(frame).is_some());
        frame
    };
    assert_eq!(router.hit([20., 99.]), Some(grid));
    let published = RefCell::new(Vec::new());
    hud::visit_pointer_with(&windows, [0.05, 0.33], &|_| None, |_| {}, &|packet| {
        if packet.class == TEXT_CLASS {
            assert_ne!(packet.color >> 24, 0);
            assert_ne!(packet.text_color >> 24, 0);
            published.borrow_mut().push(packet.text_len);
        }
    });
    assert_eq!(published.into_inner(), ["раз", "два", "два"].map(str::len));
    router.pointer(pointer_at(MOVE, 20., 99.));
    router.pointer(pointer_at(MOVE, 21., 99.));
    assert_eq!(events.take(), [(combo::TOOLTIP, 2, 1)]);
    router.pointer(pointer_at(DOWN, 20., 99.));
    router.pointer(pointer_at(UP, 20., 99.));
    assert_eq!(
        events.take(),
        [
            (combo::CHANGE, 2, 0),
            (combo::TOOLTIP, 2, 0),
            (combo::OPENED, 0, 0)
        ]
    );
    assert_eq!(combo::invoke(&windows, &|_| 0, handle, 7, 0, None), 2);
    assert_eq!(router.slot(MOUSE).capture, None);
    let r = lock(&windows);
    assert!(!r.windows.contains_key(&frame));
    assert_eq!(r.windows.len(), 2);
    assert!(r.windows[&handle]
        .properties
        .contains_key(&combo::LIST_DRAWABLE));
}

#[test]
fn list_of_a_modal_dialog_marks_and_chooses_a_row_below_the_dialog() {
    let (windows, handle) = list(1, u32::MAX);
    let (dialog, under) = {
        let mut r = lock(&windows);
        let dialog = child(&mut r, MAIN_WINDOW, WINDOW_CLASS, [0., 0., 400., 60.]);
        // A control below the dialog, covered by the list while it is open.
        let under = child(&mut r, MAIN_WINDOW, BUTTON_CLASS, [0., 80., 200., 130.]);
        r.windows.get_mut(&under).unwrap().events.extend([DOWN, UP]);
        r.windows
            .get_mut(&MAIN_WINDOW)
            .unwrap()
            .children
            .retain(|&h| h != handle);
        r.windows.get_mut(&dialog).unwrap().children.push(handle);
        r.windows.get_mut(&handle).unwrap().parent = Some(dialog);
        r.modals.push(dialog);
        (dialog, under)
    };
    let events = RefCell::new(Vec::new());
    let disable = std::cell::Cell::new(false);
    let callback = |event: UiEvent| {
        assert_ne!(event.window, under);
        events.borrow_mut().push((event.kind, event.second));
        if disable.get() && event.kind == combo::CHANGE {
            lock(&windows).windows.get_mut(&handle).unwrap().flags &= !2;
        }
        1
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    let click = |x, y| {
        router.pointer(pointer_at(DOWN, x, y));
        let pressed = events.take();
        router.pointer(pointer_at(UP, x, y));
        assert!(events.take().is_empty());
        pressed
    };
    let value = || combo::invoke(&windows, &|_| 0, handle, 7, 0, None);
    let closed = || {
        assert_eq!(lock(&windows).input.open_combo(), None);
        assert_eq!(router.slot(MOUSE).capture, None);
    };

    assert_eq!(click(20., 30.), [(combo::OPENED, 1)]);
    let grid = router.slot(MOUSE).capture.unwrap();
    let fills = || {
        let r = lock(&windows);
        let inner = r.windows[&grid].grid.inner.unwrap();
        let mut rows: Vec<_> = r.windows[&inner]
            .children
            .iter()
            .map(|h| &r.windows[h])
            .collect();
        rows.sort_by(|a, b| a.actual.unwrap()[1].total_cmp(&b.actual.unwrap()[1]));
        rows.iter()
            .map(|w| w.word_or(hud::FILL_COLOR, 0))
            .collect::<Vec<_>>()
    };
    let plain = fills();
    assert_eq!(plain.len(), 3);
    assert_eq!(plain[1], plain[2]);
    router.pointer(pointer_at(MOVE, 20., 99.));
    let marked = fills();
    assert_eq!(marked[..2], plain[..2]);
    assert!(!plain.contains(&marked[2]));
    {
        let r = lock(&windows);
        assert_eq!(r.modal_target(Some(grid)), Some(grid));
        assert_eq!(r.modal_target(Some(under)), Some(dialog));
    }
    let chosen = [(combo::CHANGE, 2), (combo::TOOLTIP, 2), (combo::OPENED, 0)];
    assert_eq!(click(20., 99.), chosen);
    assert_eq!(value(), 2);
    closed();

    // A press outside closes the list and changes nothing.
    assert_eq!(click(20., 30.), [(combo::OPENED, 1)]);
    let kept = [(combo::TOOLTIP, 2), (combo::OPENED, 0)];
    assert_eq!(click(300., 250.), kept);
    assert_eq!(value(), 2);
    closed();

    // A newer dialog takes the input from the list of the one below it.
    assert_eq!(click(20., 30.), [(combo::OPENED, 1)]);
    let grid = router.slot(MOUSE).capture.unwrap();
    {
        let mut r = lock(&windows);
        let newer = child(&mut r, MAIN_WINDOW, WINDOW_CLASS, [300., 200., 400., 300.]);
        r.modals.push(newer);
        assert_eq!(r.modal_target(Some(grid)), Some(newer));
        r.modals.pop();
    }

    assert_eq!(click(300., 250.), kept);

    // Pressing the combo box and letting go over a row chooses nothing.
    router.pointer(pointer_at(DOWN, 20., 30.));
    router.pointer(pointer_at(UP, 20., 50.));
    assert_eq!(events.take(), [(combo::OPENED, 1)]);

    // The script may disable the combo box that has just changed.
    disable.set(true);
    router.pointer(pointer_at(MOVE, 20., 55.));
    let first = [(combo::CHANGE, 0), (combo::TOOLTIP, 0), (combo::OPENED, 0)];
    assert_eq!(click(20., 50.), first);
    closed();
}

#[test]
fn list_focus_loss_detach_and_disabled_or_empty_controls_leave_no_grid() {
    let (windows, handle) = list(6, u32::MAX);
    let events = RefCell::new(Vec::new());
    let callback = |event: UiEvent| {
        events.borrow_mut().push((event.kind, event.second));
        1
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.pointer(pointer_at(MOVE, 20., 30.));
    router.pointer(pointer_at(MOVE, 300., 250.));
    assert_eq!(
        events.take(),
        [(combo::OPENED, 1), (combo::TOOLTIP, 0), (combo::OPENED, 0)]
    );
    assert_eq!(lock(&windows).windows.len(), 2);
    lock(&windows).windows.get_mut(&handle).unwrap().flags &= !2;
    router.pointer(pointer_at(MOVE, 20., 30.));
    router.pointer(pointer_at(MOVE, 300., 250.));
    assert!(events.take().is_empty());
    lock(&windows).windows.get_mut(&handle).unwrap().flags |= 2;
    router.pointer(pointer_at(MOVE, 20., 30.));
    detach(&windows, &callback, handle);
    assert_eq!(lock(&windows).windows.len(), 2);
    assert_eq!(router.slot(MOUSE).capture, None);
    combo::invoke(&windows, &callback, handle, 3, 0, None);
    router.pointer(pointer_at(MOVE, 20., 30.));
    assert_eq!(lock(&windows).input.open_combo(), None);
}

#[test]
fn dragging_a_combo_thumb_tracks_the_grab_offset_and_returns_capture_to_the_list() {
    let (windows, handle) = list(6, 3);
    let router = Router {
        windows: &windows,
        callback: &|_| 1,
    };
    for i in 3..12 {
        combo::invoke(&windows, &|_| 1, handle, 0, 0, Some(i.to_string()));
    }
    router.pointer(pointer_at(MOVE, 25., 30.));
    let grid = router.slot(MOUSE).capture.unwrap();
    let bar = router.hit([160., 64.]).unwrap();
    assert_ne!(bar, grid);
    let position = || {
        let r = lock(&windows);
        assert_eq!(r.windows[&bar].class, SCROLLBAR_CLASS);
        let row = r.windows[&grid].grid.first[1];
        assert_eq!(scrollbar_field(&r.windows[&bar], SCROLLBAR_VALUE), row);
        assert_eq!(scrollbar_field(&r.windows[&bar], SCROLLBAR_TARGET), row);
        row
    };
    assert_eq!(position(), 0);
    router.pointer(pointer_at(DOWN, 160., 64.));
    assert_eq!(router.slot(MOUSE).capture, Some(bar));
    assert!(!router.slot(MOUSE).buttons_only);
    router.pointer(pointer_at(MOVE, 160., 64.));
    assert_eq!(position(), 0);
    // The thumb stays under the grab point even outside the narrow bar.
    router.pointer(pointer_at(MOVE, 210., 81.));
    assert_eq!(position(), 5);
    router.pointer(pointer_at(MOVE, 220., 140.));
    assert_eq!(position(), 9);
    router.pointer(pointer_at(MOVE, 160., 35.));
    assert_eq!(position(), 0);
    router.pointer(pointer_at(MOVE, 160., 81.));
    router.pointer(pointer_at(UP, 160., 81.));
    assert_eq!(position(), 5);
    assert_eq!(router.slot(MOUSE).capture, Some(grid));
    assert!(router.slot(MOUSE).buttons_only);
    assert_eq!(combo::invoke(&windows, &|_| 1, handle, 7, 0, None), 0);
    router.pointer(pointer_at(DOWN, 25., 55.));
    router.pointer(pointer_at(UP, 25., 55.));
    assert_eq!(combo::invoke(&windows, &|_| 1, handle, 7, 0, None), 5);
    assert_eq!(router.slot(MOUSE).capture, None);
    assert_eq!(lock(&windows).windows.len(), 2);
}

#[test]
fn combo_bar_arrows_page_by_overlap_and_cancel_releases_the_drag() {
    let (windows, handle) = list(6, 3);
    let router = Router {
        windows: &windows,
        callback: &|_| 1,
    };
    for i in 3..12 {
        combo::invoke(&windows, &|_| 1, handle, 0, 0, Some(i.to_string()));
    }
    router.pointer(pointer_at(MOVE, 25., 30.));
    let grid = router.slot(MOUSE).capture.unwrap();
    for (y, row) in [(108., 1), (89., 3), (50., 2), (61., 0)] {
        router.pointer(pointer_at(DOWN, 160., y));
        router.pointer(pointer_at(UP, 160., y));
        assert_eq!(lock(&windows).windows[&grid].grid.first[1], row);
        assert_eq!(router.slot(MOUSE).capture, Some(grid));
    }
    router.pointer(pointer_at(DOWN, 160., 64.));
    router.pointer(pointer_at(UiMouseV1::CANCEL, 160., 64.));
    assert_eq!(router.slot(MOUSE).capture, None);
    assert_eq!(lock(&windows).windows.len(), 2);
}

#[test]
fn click_list_scrolls_reveals_the_selection_and_dismisses_on_cancel() {
    let (windows, handle) = list(1, 2);
    let router = Router {
        windows: &windows,
        callback: &|_| 1,
    };
    combo::invoke(&windows, &|_| 1, handle, 8, 2, None);
    router.pointer(pointer_at(MOVE, 25., 30.));
    assert_eq!(lock(&windows).input.open_combo(), None);
    router.pointer(pointer_at(DOWN, 25., 30.));
    router.pointer(pointer_at(UP, 25., 30.));
    let grid = router.slot(MOUSE).capture.unwrap();
    assert_eq!(router.slot(0).focus, Some(grid));
    assert_eq!(lock(&windows).windows[&grid].grid.first, [0, 1]);
    router.pointer(UiMouseV1 {
        key: 120,
        ..pointer_at(UiMouseV1::WHEEL, 25., 55.)
    });
    assert_eq!(lock(&windows).windows[&grid].grid.first, [0, 0]);
    router.pointer(pointer_at(UiMouseV1::CANCEL, 25., 55.));
    assert_eq!(lock(&windows).windows.len(), 2);
    assert_eq!(combo::invoke(&windows, &|_| 1, handle, 7, 0, None), 2);
}

#[test]
#[ignore = "requires the installed UI package"]
fn installed_interaction_queue_builds_the_tone_picker() -> Result<()> {
    use combo::{invoke, FLAGS, LIST_DRAWABLE};
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let ui = std::path::Path::new(&game).join("Game/Bin/UI/UI.package");
    let scratch = tempfile::tempdir()?;
    let vfs = oh_vfs::Vfs::with_cache(
        vec![oh_vfs::Source::new(ui, 0)],
        &scratch.path().join("index"),
    )?;
    let id = 83_262_722;
    for entry in vfs.iter_type(LAYOUT_TYPE) {
        let graph = parse_layout(&vfs.read(&entry)?)?;
        if !graph.steps.iter().any(|step| matches!(step, LayoutStep::Property { property: ID_PROPERTY, value, .. } if *value == id)) {
            continue;
        }
        let mut r = WindowRegistry::new();
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 1280., 720.]);
        let layer = r
            .add_native(0, UI_HIERARCHY[0].1, false)
            .context("HUD layer")?;
        let windows = Mutex::new(r);
        build_layout(&windows, &|_| {}, &graph, Some(layer)).context("HUD layout rejected")?;
        let handle = lock(&windows)
            .child(MAIN_WINDOW, id, true)
            .context("tone picker")?;
        {
            let r = lock(&windows);
            let w = &r.windows[&handle];
            assert_eq!(w.class, COMBO_BOX_CLASS);
            assert_eq!(w.word_or(FLAGS, 1) & 6, 6);
            assert!(matches!(
                w.properties.get(&LIST_DRAWABLE),
                Some(PropertyValue::Drawable(_))
            ));
        }
        let call =
            |op, label: &str| invoke(&windows, &|_| 0, handle, op, 0, Some(label.to_owned()));
        assert!(call(6, "") > 0);
        assert_eq!(call(3, ""), 1);
        for (i, label) in ["a", "bb", "ccc"].into_iter().enumerate() {
            assert_eq!(call(0, label), i as i32);
        }
        assert_eq!(call(8, ""), 1);
        assert_eq!(call(6, ""), 3);
        assert_eq!(lock(&windows).windows[&handle].combo_current(), Some("a"));
        // The queue script makes the combo and its parents visible after
        // replacing the initial layout strings. No saved game is needed.
        {
            let mut r = lock(&windows);
            let mut h = Some(handle);
            while let Some(w) = h.and_then(|h| r.windows.get_mut(&h)) {
                w.flags |= 3;
                h = w.parent;
            }
        }
        let router = Router {
            windows: &windows,
            callback: &|_| 0,
        };
        router.focus(MOUSE, Some(handle));
        let grid = router.slot(MOUSE).capture.context("combo did not open")?;
        let sheet = text::Sheet::load("ru-ru", |key| {
            Some(vfs.read(&vfs.get(&key)?).ok()?.into_owned())
        })?;
        let rows: Vec<_> = lock(&windows).windows[&grid]
            .grid
            .cells
            .values()
            .filter_map(|c| c.window)
            .collect();
        assert_eq!(rows.len(), 3);
        let sent = RefCell::new(Vec::new());
        let count = hud::visit_pointer_with(
            &windows,
            [0., 0.],
            &|id| sheet.metrics(id),
            |_| {},
            &|packet| {
                if rows.contains(&packet.handle) {
                    assert_ne!(packet.color >> 24, 0);
                    assert_ne!(packet.text_color >> 24, 0);
                    assert_eq!(packet.class, TEXT_CLASS);
                    assert!(packet.size[0] > packet.text_border[0] + packet.text_border[2]);
                    assert!(packet.font_pixels > 0. && packet.line_spacing > 0.);
                    assert!(packet.clip[0] < packet.clip[2] && packet.clip[1] < packet.clip[3]);
                    sent.borrow_mut().push(packet.text_len);
                }
            },
        );
        assert!(count > 0);
        assert_eq!(sent.into_inner(), [1, 2, 3]);
        return Ok(());
    }
    anyhow::bail!("No interaction queue layout in the UI package")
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
        router.dispatch(packet);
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
    // The wheel turns either a HUD list or the camera, never both.
    for (x, status) in [(0.8, 1), (0.25, 2)] {
        let wheel = UiMouseV1 {
            key: 120,
            ..mouse(UiMouseV1::WHEEL, x)
        };
        assert_eq!(queue_with(&windows, wheel), status);
    }
    router.pointer(mouse(DOWN, 0.25));
    assert_eq!(router.slot(MOUSE).capture, Some(b));
    assert!(lock(&windows).hud_press([0.8, 0.5]));
    router.pointer(mouse(UiMouseV1::CANCEL, 0.25));
    assert!(!lock(&windows).hud_press([0.8, 0.5]));
    assert_eq!(router.slot(MOUSE).focus, None);
    assert_eq!(router.slot(MOUSE).capture, None);
}

/// `MapviewHoverButton` puts its bottom edge at the pointer. The mask of its
/// drawable ends before that edge, so the wheel and a click stay on the scene.
#[test]
fn a_button_that_appears_above_the_pointer_leaves_the_wheel_to_the_scene() {
    for (x, y) in [(0.5, 0.5), (0.3337, 0.6171), (0.7213, 0.9049)] {
        let mut r = WindowRegistry::new();
        let size = [1366., 768.];
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., size[0], size[1]]);
        let scene = child(
            &mut r,
            MAIN_WINDOW,
            WINDOW_CLASS,
            [0., 0., size[0], size[1]],
        );
        r.windows.get_mut(&scene).unwrap().custom = SCENE_CUSTOM_CONTROL;
        let [l, t] = [x * size[0] - 25., y * size[1] - 50.];
        let button = child(&mut r, MAIN_WINDOW, BUTTON_CLASS, [l, t, l + 50., t + 50.]);
        r.move_draw_order(button, true);
        let windows = Mutex::new(r);
        let wheel = |y| {
            queue_with(
                &windows,
                UiMouseV1 {
                    position: [x, y],
                    key: 120,
                    ..mouse(UiMouseV1::WHEEL, x)
                },
            )
        };
        let hit = |y: f32| {
            let router = Router {
                windows: &windows,
                callback: &|_| 0,
            };
            router.hit([x * size[0], y * size[1]])
        };
        // Without a mask the edge belongs to the button.
        assert_eq!((wheel(y), hit(y)), (2, Some(button)));
        let mut drawable = DrawableObject::new(image_frame::STANDARD);
        let mask = Tgi {
            type_id: 0x2f7d_0004,
            group: 0,
            instance: 1,
        };
        drawable
            .images
            .insert(images::HIT_MASK, vec![ImageSlot::Key(mask)]);
        lock(&windows)
            .windows
            .get_mut(&button)
            .unwrap()
            .properties
            .insert(
                DRAWABLE_PROPERTY,
                PropertyValue::Drawable(Box::new(drawable)),
            );
        assert_eq!((wheel(y), hit(y)), (1, Some(scene)));
        let inside = y - 20. / size[1];
        assert_eq!((wheel(inside), hit(inside)), (2, Some(button)));
    }
}

#[test]
fn the_wheel_passes_only_windows_that_let_it_through_and_cannot_use_it() {
    let (windows, parent, b) = panel();
    let wheel = || {
        queue_with(
            &windows,
            UiMouseV1 {
                key: 120,
                ..mouse(UiMouseV1::WHEEL, 0.25)
            },
        )
    };
    let edit = |handle, change: &dyn Fn(&mut Window)| {
        change(lock(&windows).windows.get_mut(&handle).unwrap());
    };
    assert_eq!(wheel(), 2);
    edit(b, &|w| w.flags |= PROPAGATE);
    assert_eq!(wheel(), 2, "the panel keeps it");
    edit(parent, &|w| w.flags |= PROPAGATE);
    assert_eq!(wheel(), 1);
    // A press stays with the HUD.
    assert!(lock(&windows).hud_press([0.25, 0.5]));
    edit(parent, &|w| {
        w.events.insert(UiMouseV1::WHEEL);
    });
    assert_eq!(wheel(), 2, "a list listens, also at its end");
    edit(parent, &|w| {
        w.events.remove(&UiMouseV1::WHEEL);
    });
    for class in [GRID_CLASS, TEXT_EDIT_CLASS, COMBO_BOX_CLASS] {
        edit(parent, &|w| w.class = class);
        assert_eq!(wheel(), 2);
    }
    edit(parent, &|w| w.class = WINDOW_CLASS);
    lock(&windows).modals.push(parent);
    assert_eq!(wheel(), 2, "a modal dialog");
    lock(&windows).modals.clear();
    lock(&windows).input.slots[MOUSE].capture = Some(b);
    assert_eq!(wheel(), 2, "a drag");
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

/// The down arrow of an `ItemGrid` lies in the lower margin of its grid and
/// behind it.
#[test]
fn a_clipped_grid_leaves_the_pointer_in_its_margins_to_the_window_behind() {
    let (windows, parent, arrow) = panel();
    let grid = {
        let mut r = lock(&windows);
        let grid = child(&mut r, parent, GRID_CLASS, [0., 0., 100., 100.]);
        r.windows.get_mut(&grid).unwrap().properties.insert(
            GRID_GUTTERS_PROPERTY,
            PropertyValue::Rect([0., 10., 0., 60.]),
        );
        grid
    };
    let callback = |_| 0;
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    let hits = |point| {
        let shown = hud::window_at(&lock(&windows), point);
        (router.hit(point), shown)
    };
    // The arrow covers y 30 to 70, the cells end at 40.
    let both = |handle| (Some(handle), Some(handle));
    assert_eq!(hits([40., 50.]), both(grid));
    lock(&windows).windows.get_mut(&parent).unwrap().flags |= 0x400;
    assert_eq!(hits([40., 50.]), both(arrow));
    assert_eq!(hits([40., 35.]), both(grid));
    assert_eq!(hits([5., 5.]), both(parent));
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

#[test]
fn a_frame_without_a_lot_hands_over_the_queued_input() {
    assert_eq!(oh_queue_ui_mouse_v1(pointer_at(MOVE, 0.5, 0.5)), 1);
    crate::windows::oh_ui_menu_frame_v1();
    assert!(lock(&WINDOWS).input.queue.is_empty());
}

/// The state of four buttons and the group each belongs to.
fn radio_panel(groups: [u32; 4], kinds: [u32; 4]) -> (Mutex<WindowRegistry>, Vec<u32>) {
    let mut r = WindowRegistry::new();
    r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 100., 100.]);
    let parent = child(&mut r, MAIN_WINDOW, WINDOW_CLASS, [0., 0., 100., 100.]);
    let buttons = (0..4)
        .map(|at| {
            let left = at as f32 * 25.;
            let b = child(&mut r, parent, BUTTON_CLASS, [left, 0., left + 25., 100.]);
            let window = r.windows.get_mut(&b).unwrap();
            window.properties.extend([
                (BUTTON_TYPE, PropertyValue::Unsigned(kinds[at])),
                (0xeec1_d005, PropertyValue::Unsigned(groups[at])),
            ]);
            b
        })
        .collect();
    (Mutex::new(r), buttons)
}

fn selected(windows: &Mutex<WindowRegistry>, buttons: &[u32]) -> Vec<bool> {
    let r = lock(windows);
    let state = |b| r.windows[b].state_word().unwrap_or(0);
    buttons.iter().map(|b| state(b) & 4 != 0).collect()
}

fn select(windows: &Mutex<WindowRegistry>, button: u32) {
    let state = lock(windows).windows[&button].state_word().unwrap_or(0);
    set_uint32_with(windows, &|_| {}, button, BUTTON_STATE_PROPERTY, state | 4);
}

#[test]
fn a_chosen_radio_button_clears_the_others_of_its_group_on_the_next_frame() {
    let (windows, buttons) = radio_panel([0xce, 0xce, 0xce, 0xcf], [3, 3, 1, 3]);
    for &b in &buttons[1..] {
        select(&windows, b);
    }
    // Only a radio button clears, and the buttons were set in this order.
    lock(&windows)
        .windows
        .get_mut(&buttons[1])
        .unwrap()
        .loaded_state = false;
    settle_buttons(&windows, &|_| {});
    assert_eq!(selected(&windows, &buttons), [false, true, true, true]);
    let router = Router {
        windows: &windows,
        callback: &|_| 0,
    };
    router.pointer(mouse(DOWN, 0.1));
    router.pointer(mouse(UP, 0.1));
    assert_eq!(selected(&windows, &buttons), [true, true, true, true]);
    settle_buttons(&windows, &|_| {
        assert!(windows.try_lock().is_ok());
    });
    // A button of another type in the group is cleared too.
    assert_eq!(selected(&windows, &buttons), [true, false, false, true]);
    // The voice panel only sets `Selected` of the new button.
    select(&windows, buttons[1]);
    settle_buttons(&windows, &|_| {});
    assert_eq!(selected(&windows, &buttons), [false, true, false, true]);
}

#[test]
fn radio_buttons_without_a_group_or_with_another_parent_keep_their_state() {
    let (windows, buttons) = radio_panel([0; 4], [3; 4]);
    for &b in &buttons {
        select(&windows, b);
    }
    settle_buttons(&windows, &|_| {});
    assert_eq!(selected(&windows, &buttons), [true; 4]);
    let (windows, buttons) = radio_panel([7; 4], [3; 4]);
    let other = child(
        &mut lock(&windows),
        MAIN_WINDOW,
        BUTTON_CLASS,
        [0., 0., 9., 9.],
    );
    let group = PropertyValue::Unsigned(7);
    lock(&windows)
        .windows
        .get_mut(&other)
        .unwrap()
        .properties
        .insert(0xeec1_d005, group);
    select(&windows, other);
    select(&windows, buttons[2]);
    settle_buttons(&windows, &|_| {});
    assert_eq!(
        selected(&windows, &[other, buttons[2], buttons[0]]),
        [true, true, false]
    );
}
