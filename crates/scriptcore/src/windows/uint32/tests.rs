use super::*;
use std::cell::RefCell;

#[test]
fn a_word_assignment_updates_the_window_identity_seen_by_the_tree() {
    let mut registry = WindowRegistry::new();
    let (child, _) = registry.create(CUSTOM_PROXY_CLASSES[1]).unwrap();
    registry.set_layout_property(child, ID_PROPERTY, 17);
    let windows = Mutex::new(registry);
    add_child(&windows, &|_| {}, MAIN_WINDOW, child);
    assert_eq!(lock(&windows).child(MAIN_WINDOW, 17, false), Some(child));
    for (handle, property, value) in [
        (child, ID_PROPERTY, 31),
        (child, CUSTOM_CONTROL_ID_PROPERTY, 42),
        (MAIN_WINDOW, SHADE_COLOR_PROPERTY, 0xff00_4255),
    ] {
        assert!(set_uint32_with(&windows, &|_| {}, handle, property, value));
        assert_eq!(uint32_field(&lock(&windows), handle, property), Some(value));
    }
    let r = lock(&windows);
    assert_eq!(r.child(MAIN_WINDOW, 17, false), None);
    assert_eq!(r.child(MAIN_WINDOW, 31, false), Some(child));
    assert_eq!(r.windows[&child].custom, 42);
}

#[test]
fn defaults_are_typed_and_a_layout_zero_wins() {
    let mut r = WindowRegistry::new();
    for (class, id, expected) in [
        (WINDOW_CLASS, combo::FONT, 1),
        (SLIDER, FLAGS_PROPERTY, NEW_WINDOW_FLAGS | 8),
        (SPINNER, FLAGS_PROPERTY, NEW_WINDOW_FLAGS | 8),
        (MESSAGE_DIALOG, FLAGS_PROPERTY, NEW_WINDOW_FLAGS | 8 | 4),
        (ICON_BUTTON_CLASS, 0xeec1_d003, 1),
        (BUTTON_CLASS, 0xeec1_d00c, 4),
        (TEXT_CLASS, 0x6f43_fcd1, 5),
        (TEXT_EDIT_CLASS, 0x0ff1_1735, u32::MAX),
        (
            GRID_CLASS,
            grid::GRID_FLAGS_PROPERTY,
            grid::GRID_DEFAULT_FLAGS,
        ),
        (GRID_CLASS, grid::GRID_ROW_COUNT_PROPERTY, u32::MAX),
        (COMBO_BOX_CLASS, combo::VISIBLE_COUNT, u32::MAX),
        (DIALOG_CLASS, 0xeec2_a002, 0x3f),
        (0x6f38_282b, 0xeec2_c012, 1),
        (0x2f00_bdb3, 0xeec1_e003, 256),
        (0x4f06_3bb3, 0xeec1_f003, 100),
    ] {
        let (h, _) = r.create(class).unwrap();
        assert_eq!(read(&r, h, id), Some(expected));
        let w = r.windows.get_mut(&h).unwrap();
        if id == FLAGS_PROPERTY {
            w.flags = 0;
        } else {
            custom::read_field(w, id, &PropertyValue::Unsigned(0));
        }
        assert_eq!(read(&r, h, id), Some(0));
        assert!(write(&mut r, h, id, expected, &mut Vec::new()));
        assert_eq!(read(&r, h, id), Some(expected));
    }
    let (slider, _) = r.create(0x2f00_bdb3).unwrap();
    assert!(write(
        &mut r,
        slider,
        0xeec1_e002,
        (-3i32) as u32,
        &mut Vec::new()
    ));
    assert_eq!(
        r.windows[&slider].properties[&0xeec1_e002],
        PropertyValue::Signed(-3)
    );
}

#[test]
fn a_missing_descriptor_differs_from_a_bad_value_or_unknown_class() {
    let mut r = WindowRegistry::new();
    let (grid, _) = r.create(GRID_CLASS).unwrap();
    let (unknown, _) = r.create(0xa0b1_c2d3).unwrap();
    assert!(absent(&r, 0, FLAGS_PROPERTY));
    assert!(absent(&r, grid, 0x1234));
    assert!(absent(&r, grid, BUTTON_STATE_PROPERTY));
    assert!(!absent(&r, unknown, 0x1234));
    assert!(!absent(&r, grid, AREA_PROPERTY));
    let id = grid::GRID_ROW_COUNT_PROPERTY;
    r.windows
        .get_mut(&grid)
        .unwrap()
        .properties
        .insert(id, PropertyValue::Text(String::new()));
    assert_eq!(uint32_field(&r, grid, id), None);
    assert!(!absent(&r, grid, id));
}

#[test]
fn a_scalar_cannot_replace_an_array_but_still_refreshes_its_owner() {
    let mut r = WindowRegistry::new();
    let (h, _) = r.create(BUTTON_CLASS).unwrap();
    let w = r.windows.get_mut(&h).unwrap();
    w.attached = true;
    let colors = PropertyValue::ControlColors([23, 2, 3, 4, 5, 6, 7, 8]);
    w.properties.insert(hud::BUTTON_COLORS, colors.clone());
    let mut sent = Vec::new();
    assert_eq!(read(&r, h, hud::BUTTON_COLORS), Some(23));
    assert!(write(&mut r, h, hud::BUTTON_COLORS, 33, &mut sent));
    assert_eq!(r.windows[&h].properties[&hud::BUTTON_COLORS], colors);
    assert_eq!(sent, [window_event(h, ATTACHED_FOLLOW_UP_MESSAGE, -1)]);
}

#[test]
fn combo_selection_notifies_unlocked_and_reads_back_the_clamped_index() {
    let mut r = WindowRegistry::new();
    let (h, _) = r.create(COMBO_BOX_CLASS).unwrap();
    let w = r.windows.get_mut(&h).unwrap();
    w.attached = true;
    w.id = 19;
    w.events.extend([combo::CHANGE, combo::TOOLTIP]);
    w.properties.insert(
        COMBO_VALUE_LIST_PROPERTY,
        PropertyValue::TextList(vec!["a".into(), "b".into()]),
    );
    let windows = Mutex::new(r);
    let posted = RefCell::new(Vec::new());
    let callback = |message: UiEvent| {
        let r = windows.try_lock().unwrap();
        let selection = uint32_field(&r, h, SELECTION);
        posted
            .borrow_mut()
            .push((message.kind, message.argument, message.second, selection));
    };
    assert!(set_uint32_with(&windows, &callback, h, SELECTION, 55));
    assert_eq!(
        posted.take(),
        [
            (combo::CHANGE, 19, 1, Some(1)),
            (combo::TOOLTIP, 19, 1, Some(1)),
        ]
    );
    assert!(set_uint32_with(&windows, &callback, h, SELECTION, 1));
    assert!(posted.take().is_empty());
    lock(&windows)
        .windows
        .get_mut(&h)
        .unwrap()
        .properties
        .remove(&COMBO_VALUE_LIST_PROPERTY);
    assert!(set_uint32_with(&windows, &callback, h, SELECTION, 0));
    assert_eq!(uint32_field(&lock(&windows), h, SELECTION), Some(u32::MAX));
}

#[test]
fn the_layout_initializes_the_edit_palette_and_selection_before_attachment() {
    let graph = parse_layout(
        br#"<graph class="Layout" type="Layout">
            <object clsid="0x6f42b4f0" id="0x1">
                <prop propid="0x0ff11731" type="uint32" count="2">
                    <value>0xff112233</value>
                    <value>0xff334455</value>
                </prop>
            </object>
            <object clsid="0xaf552c4b" id="0x2">
                <prop propid="0xaf58f7d1" type="string" count="2">
                    <value>a</value><value>b</value>
                </prop>
                <prop propid="0xaf58f7d8" type="uint32" value="1"/>
            </object>
        </graph>"#,
    )
    .unwrap();
    let windows = Mutex::new(WindowRegistry::new());
    let layout = build_layout(&windows, &|_| {}, &graph, None).unwrap();
    let r = lock(&windows);
    let edit = r.layouts[&layout].exports[&1];
    let combo = r.layouts[&layout].exports[&2];
    assert_eq!(read(&r, edit, EDIT_COLORS), Some(0xff11_2233));
    let mut expected = DEFAULT_EDIT_COLORS;
    expected[..2].copy_from_slice(&[0xff11_2233, 0xff33_4455]);
    assert_eq!(
        r.windows[&edit].properties[&EDIT_COLORS],
        PropertyValue::ControlColors(expected)
    );
    assert_eq!(read(&r, combo, SELECTION), Some(1));
    assert_eq!(r.windows[&combo].combo_current(), Some("b"));
}

#[test]
fn a_word_write_reaches_the_drawable_and_float_uses_the_same_bits() {
    let mut r = WindowRegistry::new();
    let (h, _) = r.create(WINDOW_CLASS).unwrap();
    let image = DrawableObject::new(0xcf3c_4eae);
    r.windows
        .get_mut(&h)
        .unwrap()
        .properties
        .insert(DRAWABLE_PROPERTY, PropertyValue::Drawable(Box::new(image)));
    let drawable = drawable_property_with(&mut r, h, DRAWABLE_PROPERTY, 0).unwrap();
    assert!(write(&mut r, drawable, 0x4f3c_4a28, 5, &mut Vec::new()));
    assert_eq!(
        r.drawable_ref(drawable).unwrap().uint_field(0x4f3c_4a28),
        Some(5)
    );
    assert_eq!(read(&r, drawable, 0x4f3c_4a29), Some(3));
    assert!(!absent(&r, drawable, 0x4f3c_4a2b));
    assert!(absent(&r, drawable, 0x5555));
    let (grid, _) = r.create(GRID_CLASS).unwrap();
    let windows = Mutex::new(r);
    let height = grid::GRID_DEFAULT_ROW_HEIGHT_PROPERTY;
    assert!(set_uint32_with(
        &windows,
        &|_| {},
        grid,
        height,
        22.5f32.to_bits()
    ));
    let r = lock(&windows);
    assert_eq!(uint32_field(&r, grid, height), Some(22.5f32.to_bits()));
    assert_eq!(float_property_with(&r, grid, height), Some(22.5));
}
