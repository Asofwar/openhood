use super::*;

fn field(text: &str, places: &[[f32; 3]]) -> (WindowRegistry, u32) {
    let mut registry = WindowRegistry::new();
    let handle = registry.add_native(0, 7, false).unwrap();
    let window = registry.windows.get_mut(&handle).unwrap();
    window.class = TEXT_EDIT_CLASS;
    window.attached = true;
    let caption = PropertyValue::Text(text.to_owned());
    window.properties.insert(CAPTION_PROPERTY, caption);
    let pointer = registry.input.pointers.entry(handle).or_default();
    pointer.places = places
        .iter()
        .map(|&[left, top, bottom]| UiEditPlaceV1 { left, top, bottom })
        .collect();
    (registry, handle)
}

/// Ten units a character on one line.
fn line(text: &str) -> (WindowRegistry, u32) {
    let places: Vec<_> = (0..=text.chars().count())
        .map(|at| [at as f32 * 10., 0., 12.])
        .collect();
    field(text, &places)
}

fn marks(registry: &WindowRegistry, handle: u32) -> [usize; 2] {
    let content = Content::read(&registry.windows[&handle]);
    [content.caret, content.anchor]
}

#[test]
fn a_press_puts_the_caret_at_the_nearest_boundary_and_a_drag_selects() {
    let (mut registry, handle) = line("Goths");
    let now = Instant::now();
    assert!(press(&mut registry, handle, [14., 90.], false, now));
    assert_eq!(marks(&registry, handle), [1, 1]);
    drag(&mut registry, handle, [36., -5.]);
    assert_eq!(marks(&registry, handle), [4, 1]);
    assert_eq!(registry.selected_text(handle).as_deref(), Some("oth"));
    let later = now + Duration::from_secs(1);
    assert!(press(&mut registry, handle, [900., 0.], true, later));
    assert_eq!(marks(&registry, handle), [5, 1]);
}

#[test]
fn a_second_press_on_the_same_place_takes_the_word_and_its_space() {
    let (mut registry, handle) = line("Don  Lothario x");
    let now = Instant::now();
    assert!(press(&mut registry, handle, [70., 0.], false, now));
    let soon = now + double_press() / 2;
    assert!(!press(&mut registry, handle, [70., 0.], false, soon));
    assert_eq!(marks(&registry, handle), [5, 14]);
    // Too late, and on another place.
    assert!(press(
        &mut registry,
        handle,
        [50., 0.],
        false,
        now + Duration::from_secs(2)
    ));
    assert!(press(
        &mut registry,
        handle,
        [10., 0.],
        false,
        now + Duration::from_secs(2)
    ));
    assert_eq!(marks(&registry, handle), [1, 1]);
}

#[test]
fn words_end_where_the_spaces_begin() {
    let text: Vec<u16> = "Don  Lothario".encode_utf16().collect();
    assert_eq!(word(&text, 1), 0..4);
    assert_eq!(word(&text, 3), 0..4);
    assert_eq!(word(&text, 4), 3..5);
    assert_eq!(word(&text, 13), 5..13);
    assert_eq!(word(&[], 0), 0..0);
}

#[test]
fn a_text_of_several_lines_takes_the_line_of_the_pointer() {
    let places = [
        [0., 0., 10.],
        [10., 0., 10.],
        [0., 10., 20.],
        [10., 10., 20.],
    ];
    let places = places.map(|[left, top, bottom]| UiEditPlaceV1 { left, top, bottom });
    assert_eq!(nearest(&places, [9., 15.], true), Some(3));
    assert_eq!(nearest(&places, [9., -1.], true), Some(0));
    assert_eq!(nearest(&places, [0., 40.], true), Some(3));
    assert_eq!(nearest(&[], [0., 0.], true), None);
}

#[test]
fn only_a_field_without_a_wrap_mode_has_one_line() {
    let places = [
        [0., 0., 10.],
        [10., 0., 10.],
        [0., 10., 20.],
        [10., 10., 20.],
    ];
    for (mode, caret) in [(0, 2), (1, 0), (2, 0)] {
        let (mut registry, handle) = field("a\nb", &places);
        let window = registry.windows.get_mut(&handle).unwrap();
        let mode = PropertyValue::Unsigned(mode);
        window.properties.insert(typing::WRAP, mode);
        press(&mut registry, handle, [1., 5.], false, Instant::now());
        assert_eq!(marks(&registry, handle), [caret, caret]);
    }
}

#[test]
fn positions_count_units_and_not_characters() {
    let (mut registry, handle) = line("\u{1f600}ab");
    press(&mut registry, handle, [10., 0.], false, Instant::now());
    assert_eq!(marks(&registry, handle), [2, 2]);
}

#[test]
fn a_hidden_text_or_one_without_a_clipboard_stays_inside() {
    for state in [HIDDEN | CLIPBOARD, 0] {
        let (mut registry, handle) = line("secret");
        registry.select(handle, 0, 6);
        let window = registry.windows.get_mut(&handle).unwrap();
        let state = PropertyValue::Unsigned(state);
        window.properties.insert(0x0ff1_1730, state);
        assert_eq!(registry.selected_text(handle), None);
    }
}
