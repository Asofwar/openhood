use super::*;
use std::cell::RefCell;

fn fixture() -> (Mutex<WindowRegistry>, u32) {
    let mut r = WindowRegistry::new();
    r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 400., 300.]);
    let (handle, _) = r.create(COMBO_BOX_CLASS).unwrap();
    r.insert_child(MAIN_WINDOW, handle).unwrap();
    let control = r.windows.get_mut(&handle).unwrap();
    control.id = 123;
    control.attached = true;
    control.actual = Some([10., 20., 200., 42.]);
    control.events.extend([OPENED, CHANGE, TOOLTIP]);
    (Mutex::new(r), handle)
}

#[test]
fn queue_replaces_the_rows_before_selecting_and_tags_stay_in_the_script() {
    let (windows, handle) = fixture();
    let events = RefCell::new(Vec::new());
    let callback = |event| {
        events.borrow_mut().push(event);
        0
    };
    let call =
        |op, index, s: &str| invoke(&windows, &callback, handle, op, index, Some(s.to_owned()));
    assert_eq!(call(6, 0, ""), 0);
    assert_eq!(call(3, 0, ""), 1);
    for (i, s) in ["Самостоятельно", "Медленно", "Быстрее"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(call(0, 0, s), i as i32);
    }
    assert_eq!(call(8, 0, ""), 1);
    assert!(events.borrow().is_empty());
    assert_eq!(call(10, 0, ""), 0);
    assert_eq!(call(5, 0, "Медленно"), 1);
    assert_eq!(call(5, 0, "медленно"), -1);
    assert_eq!(call(8, 2, ""), 1);
    assert_eq!(call(7, 0, ""), 2);
    let r = lock(&windows);
    assert_eq!(r.windows[&handle].combo_current(), Some("Быстрее"));
    assert_eq!(value(&r, handle, 1), Some("Медленно"));
    assert_eq!(
        events.into_inner(),
        [CHANGE, TOOLTIP].map(|kind| UiEvent {
            destination: MAIN_WINDOW,
            second: 2,
            ..window_event(handle, kind, 123)
        })
    );
}

#[test]
fn indexed_edits_preserve_the_selection_and_invalid_requests_are_unsigned() {
    let (windows, handle) = fixture();
    let events = RefCell::new(Vec::new());
    let call = |op, index, s: &str| {
        invoke(
            &windows,
            &|e| {
                events.borrow_mut().push((e.kind, e.second));
                1
            },
            handle,
            op,
            index,
            Some(s.into()),
        )
    };
    for s in ["a", "b", "a"] {
        call(0, 0, s);
    }
    assert_eq!(call(5, 0, "a"), 0);
    assert_eq!(call(8, -1, ""), 1);
    assert_eq!(call(7, 0, ""), 2);
    assert_eq!(call(8, 3, ""), 1);
    assert_eq!(
        events.take(),
        [(CHANGE, 2), (TOOLTIP, 2), (CHANGE, 2), (TOOLTIP, 2)]
    );
    for (op, index, label) in [
        (1, 3, "c"),
        (1, 0, "z"),
        (4, 1, "k"),
        (2, 0, ""),
        (1, -1, "q"),
        (4, 4, "q"),
        (2, 5, ""),
    ] {
        assert_eq!(call(op, index, label), 1);
    }
    assert_eq!(
        lock(&windows).windows[&handle].combo_values(),
        ["k", "b", "a", "c"]
    );
    assert_eq!(call(7, 0, ""), 2);
    assert_eq!(call(3, 0, ""), 1);
    assert_eq!(call(7, 0, ""), 2);
    assert_eq!(call(8, 0, ""), 1);
    assert_eq!(call(7, 0, ""), -1);
    assert!(value(&lock(&windows), handle, -1).is_none());
    assert_eq!(call(11, 0, ""), 0);
}

#[test]
fn nested_selection_is_visible_to_the_outer_tooltip_notification() {
    let (windows, handle) = fixture();
    lock(&windows)
        .windows
        .get_mut(&handle)
        .unwrap()
        .properties
        .insert(COMMAND, PropertyValue::Unsigned(456));
    for label in ["x", "y", "z"] {
        invoke(&windows, &|_| 0, handle, 0, 0, Some(label.into()));
    }
    let received = RefCell::new(Vec::new());
    select(
        &windows,
        &|e| {
            assert!(windows.try_lock().is_ok());
            assert_eq!(e.argument, 456);
            received.borrow_mut().push((e.kind, e.second));
            if e.kind == CHANGE {
                select(&windows, &|_| 0, handle, 2);
            }
            0
        },
        handle,
        1,
    );
    assert_eq!(received.into_inner(), [(CHANGE, 1), (TOOLTIP, 2)]);
}

#[test]
fn width_uses_the_widest_label_and_greatest_height_before_truncating() {
    let (windows, handle) = fixture();
    assert_eq!(invoke(&windows, &|_| 0, handle, 9, 0, None), 54);
    let lines = ["wide".to_string(), "tall".to_string()];
    assert_eq!(
        width(&lines, |s| Some(if s == "wide" {
            [89.75, 11.]
        } else {
            [40., 17.]
        })),
        118
    );
    assert_eq!(width(&lines, |_| Some([10., 20.])), 84);
}
