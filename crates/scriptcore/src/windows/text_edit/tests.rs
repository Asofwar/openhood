use super::*;
use std::cell::RefCell;

type Seen = (u32, [i32; 3], String);

fn edit(kinds: &[u32], properties: &[(u32, u32)]) -> (Mutex<WindowRegistry>, u32) {
    let mut registry = WindowRegistry::new();
    let handle = registry.add_native(0, 7, false).unwrap();
    let window = registry.windows.get_mut(&handle).unwrap();
    window.class = TEXT_EDIT_CLASS;
    window.attached = true;
    window.events.extend(kinds);
    for &(property, value) in properties {
        window
            .properties
            .insert(property, PropertyValue::Unsigned(value));
    }
    (Mutex::new(registry), handle)
}

/// Every reply releases the references that the managed callback releases.
fn set(windows: &Mutex<WindowRegistry>, handle: u32, text: &str, accept: bool) -> Vec<Seen> {
    let seen = RefCell::new(Vec::new());
    let events = |event: UiEvent, text: &[u16]| {
        let mut registry = windows.try_lock().expect("callbacks are reentrant");
        assert_eq!(registry.windows[&handle].script_refs, 3);
        for owner in [event.window, event.source, event.destination] {
            registry.release_result(owner);
        }
        seen.borrow_mut().push((
            event.kind,
            [event.argument, event.second, event.third],
            String::from_utf16(text).unwrap(),
        ));
        accept
    };
    set_caption_with(windows, &events, handle, text);
    seen.into_inner()
}

fn state(windows: &Mutex<WindowRegistry>, handle: u32) -> (String, u32, u32) {
    let registry = lock(windows);
    let window = &registry.windows[&handle];
    (
        window.string_field(CAPTION_PROPERTY).unwrap().to_owned(),
        window.word_or(CURSOR, 0),
        window.word_or(ANCHOR, 0),
    )
}

#[test]
fn a_caption_replaces_the_text_and_reports_it_in_order() {
    let kinds = [TEXT_VALIDATE, TEXT_CHANGE, VALUE_CHANGE];
    let (windows, handle) = edit(&kinds, &[(ID_PROPERTY, 7), (MAX_LENGTH, 3)]);
    assert_eq!(
        set(&windows, handle, "2555", true),
        [
            (TEXT_VALIDATE, [3, 0, 0], "255".to_owned()),
            (TEXT_CHANGE, [7, 3, 0], "255".to_owned()),
            (VALUE_CHANGE, [0, 7, 3], "255".to_owned()),
        ]
    );
    assert_eq!(state(&windows, handle), ("255".to_owned(), 3, 3));
    // An equal text is reported again; the command id wins over the id.
    lock(&windows)
        .windows
        .get_mut(&handle)
        .unwrap()
        .properties
        .insert(COMMAND, PropertyValue::Unsigned(9));
    let sent = set(&windows, handle, "255", true);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[1].1, [9, 3, 0]);
}

#[test]
fn a_rejected_caption_restores_the_old_text_and_selection() {
    let (windows, handle) = edit(&[TEXT_VALIDATE, TEXT_CHANGE], &[]);
    set(&windows, handle, "12", true);
    assert_eq!(set(&windows, handle, "x", false).len(), 1);
    assert_eq!(state(&windows, handle), ("12".to_owned(), 2, 2));
}

#[test]
fn detached_unheard_and_empty_replacements_stay_silent() {
    let (windows, handle) = edit(&[], &[]);
    assert!(set(&windows, handle, "1", false).is_empty());
    assert_eq!(state(&windows, handle).0, "1");

    let (windows, handle) = edit(&[TEXT_VALIDATE, TEXT_CHANGE], &[]);
    assert!(set(&windows, handle, "", true).is_empty());
    lock(&windows).windows.get_mut(&handle).unwrap().attached = false;
    assert!(set(&windows, handle, "1", false).is_empty());
    assert_eq!(state(&windows, handle).0, "1");
}

#[test]
fn the_caption_native_accepts_a_text_edit() {
    let handle = {
        let mut registry = lock(&WINDOWS);
        let handle = registry.add_native(0, 0x7e51_0001, false).unwrap();
        registry.windows.get_mut(&handle).unwrap().class = TEXT_EDIT_CLASS;
        handle
    };
    assert!(set_string_property(handle, CAPTION_PROPERTY, "128".into()));
    let mut registry = lock(&WINDOWS);
    assert_eq!(
        registry.windows[&handle].string_field(CAPTION_PROPERTY),
        Some("128")
    );
    let window = registry.windows.get_mut(&handle).unwrap();
    window.parent = None;
    registry.release_windows(vec![handle]);
}
