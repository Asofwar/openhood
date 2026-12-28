use super::super::mouse::Pointer;
use super::*;

const WRAP: u32 = 0x0ff1_1734;
const STATE: u32 = 0x0ff1_1730;

/// Six rows of `ab` and a line break, each 10 high and 20 wide, in a field
/// that shows `size`.
fn field(size: [f32; 2], properties: &[(u32, u32)]) -> (Mutex<WindowRegistry>, u32) {
    let mut r = WindowRegistry::new();
    r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 200., 200.]);
    let (handle, _) = r.create(TEXT_EDIT_CLASS).unwrap();
    r.insert_child(MAIN_WINDOW, handle).unwrap();
    let window = r.windows.get_mut(&handle).unwrap();
    window.attached = true;
    window.actual = Some([0., 0., size[0], size[1]]);
    window.properties.extend([
        (float_fields::EDIT_BORDER, PropertyValue::Rect([0.; 4])),
        (CAPTION_PROPERTY, PropertyValue::Text("ab\n".repeat(6))),
        (WRAP, PropertyValue::Unsigned(2)),
    ]);
    let words = properties.iter().copied();
    window
        .properties
        .extend(words.map(|(property, value)| (property, PropertyValue::Unsigned(value))));
    let places = (0..19)
        .map(|at| UiEditPlaceV1 {
            left: (at % 3) as f32 * 10.,
            top: (at / 3) as f32 * 10.,
            bottom: (at / 3 + 1) as f32 * 10.,
        })
        .collect();
    let mut pointer = Pointer::drawn(places);
    pointer.view.caret_width = 1.;
    r.input.pointers.insert(handle, pointer);
    (Mutex::new(r), handle)
}

fn offset(windows: &Mutex<WindowRegistry>, field: u32) -> [f32; 2] {
    lock(windows).input.pointers[&field].view.offset
}

fn frame(windows: &Mutex<WindowRegistry>) {
    advance(windows, &|_| {
        assert!(windows.try_lock().is_ok());
    });
}

#[test]
fn the_text_moves_no_further_than_the_caret_needs() {
    let (windows, field) = field([15., 30.], &[]);
    frame(&windows);
    assert_eq!(offset(&windows, field), [0., 0.]);
    // The fourth row, behind its second character.
    lock(&windows).select(field, 11, 11);
    frame(&windows);
    assert_eq!(offset(&windows, field), [6., 10.]);
    // It is already in sight in the third row.
    lock(&windows).select(field, 7, 7);
    frame(&windows);
    assert_eq!(offset(&windows, field), [5., 10.]);
    lock(&windows).select(field, 0, 0);
    frame(&windows);
    assert_eq!(offset(&windows, field), [0., 0.]);
}

#[test]
fn a_changed_text_waits_for_its_lines() {
    let (windows, field) = field([15., 30.], &[]);
    {
        let mut r = lock(&windows);
        let text = PropertyValue::Text("ab\n".repeat(7));
        let window = r.windows.get_mut(&field).unwrap();
        window.properties.insert(CAPTION_PROPERTY, text);
        r.select(field, 21, 21);
    }
    frame(&windows);
    assert_eq!(offset(&windows, field), [0., 0.]);
}

#[test]
fn the_wheel_moves_the_text_and_leaves_the_caret() {
    let (windows, field) = field([40., 30.], &[]);
    frame(&windows);
    wheel(&mut lock(&windows), field, -60);
    frame(&windows);
    assert_eq!(offset(&windows, field), [0., 15.]);
    wheel(&mut lock(&windows), field, -1200);
    // Seven rows of ten in thirty units, and the margin.
    assert_eq!(offset(&windows, field), [0., 43.]);
    wheel(&mut lock(&windows), field, 1200);
    assert_eq!(offset(&windows, field), [0., 0.]);
    assert_eq!(lock(&windows).windows[&field].word_or(CURSOR, 0), 0);
}

#[test]
fn a_press_finds_the_character_under_a_moved_text() {
    let (windows, field) = field([40., 30.], &[]);
    frame(&windows);
    wheel(&mut lock(&windows), field, -80);
    let mut r = lock(&windows);
    mouse::press(&mut r, field, [9., 5.], false, std::time::Instant::now());
    // The first row in sight is the third.
    assert_eq!(r.windows[&field].word_or(CURSOR, 0), 7);
}

#[test]
fn the_bar_shows_for_a_high_text_and_moves_it() {
    let words = [(VERTICAL_BAR, AS_NEEDED), (STATE, 0x154)];
    let (windows, field) = field([40., 30.], &words);
    frame(&windows);
    let bar = lock(&windows).text_bar(field).unwrap().handle;
    {
        let r = lock(&windows);
        let window = &r.windows[&bar];
        assert_ne!(window.flags & VISIBLE, 0);
        assert_eq!(r.requested(bar), Some([20., 0., 40., 30.]));
        assert_eq!(r.text_bar_room(field), 20.);
        let range = [SCROLLBAR_TOP, SCROLLBAR_VISIBLE, SCROLLBAR_ARROW];
        assert_eq!(
            range.map(|word| scrollbar_field(window, word)),
            [70, 30, 16]
        );
    }
    wheel(&mut lock(&windows), field, -40);
    frame(&windows);
    let value = scrollbar_field(&lock(&windows).windows[&bar], SCROLLBAR_VALUE);
    assert_eq!(value, 10);
    let moved = UiEvent {
        window: field,
        second: 10,
        third: 25,
        ..window_event(bar, scroll_window::CHANGED, 0)
    };
    assert!(command(&mut lock(&windows), moved));
    assert_eq!(offset(&windows, field), [0., 25.]);
    // A field that is high enough hides it.
    lock(&windows).windows.get_mut(&field).unwrap().actual = Some([0., 0., 40., 90.]);
    frame(&windows);
    assert_eq!(lock(&windows).windows[&bar].flags & VISIBLE, 0);
    assert_eq!(lock(&windows).text_bar_room(field), 0.);
}

#[test]
fn a_field_without_a_bar_mode_gets_none() {
    let (windows, field) = field([40., 30.], &[]);
    frame(&windows);
    assert!(lock(&windows).text_bar(field).is_none());
    let foreign = window_event(field, scroll_window::CHANGED, 0);
    assert!(!command(&mut lock(&windows), foreign));
}
