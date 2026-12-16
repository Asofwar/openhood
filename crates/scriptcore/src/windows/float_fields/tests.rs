use super::*;
use std::sync::Arc;

#[test]
fn requested_area_and_partially_overridden_borders_use_their_own_storage() {
    let graph = parse_layout(
        br#"
        <graph class="Layout" type="Layout">
          <object clsid="0x6f1f1aa6" id="1">
            <prop propid="0xeec1b005" type="rectf" value="1,2,3,4"/>
            <prop propid="0xeec2b001" type="struct"><struct cls="Borders">
              <prop propid="2" type="float" value="9"/>
            </struct></prop>
          </object>
        </graph>"#,
    )
    .unwrap();
    let windows = Mutex::new(WindowRegistry::new());
    let layout = build_layout(&windows, &|_| {}, &graph, None).unwrap();
    let mut r = lock(&windows);
    let grid = r.exported_window(layout, 1).unwrap();
    r.windows.get_mut(&grid).unwrap().actual = Some([7.; 4]);
    assert_eq!(
        rectangle(&r, grid, AREA_PROPERTY),
        Some(Some([1., 2., 3., 4.]))
    );
    assert_eq!(point(&r, grid, AREA_PROPERTY), Some(Some([1., 2.])));
    assert_eq!(scalar(&r, grid, AREA_PROPERTY), Some(1.));
    assert_eq!(
        rectangle(&r, grid, GRID_GUTTERS_PROPERTY),
        Some(Some([5., 9., 5., 5.]))
    );
    assert_eq!(
        rectangle(&r, grid, GRID_CELL_GUTTER_PROPERTY),
        Some(Some([1.; 4]))
    );
    assert_eq!(
        rectangle(&r, grid, GRID_CLIP_GUTTER_PROPERTY),
        Some(Some([0.; 4]))
    );
    assert_eq!(
        rectangle(&r, grid, grid::GRID_DEFAULT_ROW_HEIGHT_PROPERTY),
        None
    );
    assert_eq!(rectangle(&r, grid, 0x1234), Some(None));
    assert_eq!(point(&r, 0, 0), Some(None));
    assert_eq!(scalar(&r, u32::MAX, 0), Some(0.));
    assert_eq!(rectangle(&r, u32::MAX, AREA_PROPERTY), Some(None));
    assert_eq!(rectangle(&r, MAIN_WINDOW, AREA_PROPERTY), None);
    r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 40., 50.]);
    assert_eq!(
        rectangle(&r, MAIN_WINDOW, AREA_PROPERTY),
        Some(Some([0., 0., 40., 50.]))
    );
}

#[test]
fn scalar_and_point_setters_use_the_owning_window_and_preserve_float_bits() {
    let mut r = WindowRegistry::new();
    let (dialog, _) = r.create(DIALOG_CLASS).unwrap();
    let (message, _) = r.create(MESSAGE_DIALOG).unwrap();
    let (button, _) = r.create(BUTTON_CLASS).unwrap();
    let (text, _) = r.create(TEXT_CLASS).unwrap();
    let (edit, _) = r.create(TEXT_EDIT_CLASS).unwrap();
    let (combo, _) = r.create(COMBO_BOX_CLASS).unwrap();
    assert_eq!(rectangle(&r, text, TEXT_BORDER), Some(Some([0.; 4])));
    assert_eq!(rectangle(&r, edit, EDIT_BORDER), Some(Some([4.; 4])));
    assert_eq!(scalar(&r, edit, EDIT_INTERVAL), Some(0.25));
    assert_eq!(rectangle(&r, combo, combo::GUTTERS), Some(Some([2.; 4])));
    assert_eq!(scalar(&r, dialog, 0xeec2_a009), Some(0.));
    assert_eq!(scalar(&r, dialog, 0xeec2_a00c), Some(10_000.));
    assert_eq!(scalar(&r, message, 0xeec2_a00b), Some(10_000.));
    assert_eq!(scalar(&r, message, 0xeec2_c00d), Some(30.));
    assert_eq!(rectangle(&r, message, 0xeec2_c003), Some(Some([5.; 4])));
    assert_eq!(rectangle(&r, message, AREA_PROPERTY), Some(Some([0.; 4])));
    assert_eq!(point(&r, button, PRESSED_OFFSET), Some(Some([1.; 2])));
    assert_eq!(
        rectangle(&r, edit, uint32::EDIT_COLORS)
            .unwrap()
            .unwrap()
            .map(f32::to_bits),
        uint32::DEFAULT_EDIT_COLORS[..4]
    );
    assert_eq!(
        point(&r, combo, combo::COLORS)
            .unwrap()
            .unwrap()
            .map(f32::to_bits),
        r.windows[&combo].combo_colors()[..2]
    );
    assert_eq!(point(&r, button, hud::BUTTON_COLORS), Some(Some([0.; 2])));
    let mut sent = Vec::new();
    let payload = 0x7fc0_0001;
    assert!(write_word(&mut r, dialog, 0xeec2_a009, payload, &mut sent));
    assert_eq!(read_word(&r, dialog, 0xeec2_a009), Some(payload));
    assert!(store(&mut r, dialog, 0xeec2_a00c, Float(-0.), &mut sent));
    assert_eq!(read_word(&r, dialog, 0xeec2_a00c), Some((-0f32).to_bits()));
    assert!(!store(&mut r, button, PRESSED_OFFSET, Float(4.), &mut sent));
    assert!(store(
        &mut r,
        button,
        PRESSED_OFFSET,
        Point([-1., 3.]),
        &mut sent
    ));
    assert_eq!(point(&r, button, PRESSED_OFFSET), Some(Some([-1., 3.])));
    assert_eq!(rectangle(&r, button, PRESSED_OFFSET), None);
    assert_eq!(
        scalar(&r, button, FLAGS_PROPERTY).unwrap().to_bits(),
        r.windows[&button].flags
    );
    assert!(sent.is_empty());
}

#[test]
fn tree_view_palette_preserves_nine_entries_and_only_exposes_the_requested_prefix() {
    let graph = parse_layout(
        br#"
      <graph class="Layout" type="Layout">
        <object clsid="0xf02aff4b" id="1">
          <prop propid="0x302a0001" type="struct"><struct cls="Borders">
            <prop propid="4" type="float" value="5.5"/>
          </struct></prop>
          <prop propid="0x302a0002" type="uint32" count="9">
            <value>1</value><value>2</value><value>3</value><value>4</value>
            <value>5</value><value>6</value><value>7</value><value>8</value><value>9</value>
          </prop>
        </object>
      </graph>"#,
    )
    .unwrap();
    let windows = Mutex::new(WindowRegistry::new());
    let layout = build_layout(&windows, &|_| {}, &graph, None).unwrap();
    let mut r = lock(&windows);
    let tree = r.exported_window(layout, 1).unwrap();
    assert_eq!(
        rectangle(&r, tree, TREE_BORDER),
        Some(Some([4., 4., 4., 5.5]))
    );
    assert_eq!(
        rectangle(&r, tree, TREE_COLORS)
            .unwrap()
            .unwrap()
            .map(f32::to_bits),
        [1, 2, 3, 4]
    );
    assert_eq!(
        point(&r, tree, TREE_COLORS)
            .unwrap()
            .unwrap()
            .map(f32::to_bits),
        [1, 2]
    );
    assert_eq!(read_word(&r, tree, TREE_COLORS), Some(1));
    assert!(store(&mut r, tree, TREE_COLORS, Float(7.), &mut Vec::new()));
    assert_eq!(
        r.windows[&tree].properties[&TREE_COLORS],
        PropertyValue::TreeColors([1, 2, 3, 4, 5, 6, 7, 8, 9])
    );
    assert_eq!(point(&r, tree, 0x302a_0005), None);
    assert_eq!(point(&r, tree, 0x1234), Some(None));
}

#[test]
fn a_nested_drawable_uses_the_same_channels_before_and_after_layout_release() {
    let graph = parse_layout(
        br#"
        <graph class="Layout" type="Layout"><object clsid="0x4ec1b8d8" id="1">
          <prop propid="0xeec1b007" type="object">
            <object clsid="0xb03c197f">
              <prop propid="0x0f3ac75f" type="object" count="3">
                <object clsid="0xb03c196f">
                  <prop propid="0x0f3c000e" type="float" value="1.25"/>
                  <prop propid="0xef3c000c" type="struct"><struct cls="Borders">
                    <prop propid="1" type="float" value="0.2"/>
                  </struct></prop>
                </object>
                <object clsid="0xcf3c4eae"/>
                <object clsid="0xbf7bfe30"/>
              </prop>
            </object>
          </prop>
        </object></graph>"#,
    )
    .unwrap();
    let windows = Mutex::new(WindowRegistry::new());
    let layout = build_layout(&windows, &|_| {}, &graph, None).unwrap();
    let mut r = lock(&windows);
    let win = r.exported_window(layout, 1).unwrap();
    let root = drawable_property_with(&mut r, win, DRAWABLE_PROPERTY, 0).unwrap();
    let [std, image, icon] = [0, 1, 2]
        .map(|index| drawable_property_with(&mut r, root, images::DRAWABLES, index).unwrap());
    assert_eq!(scalar(&r, std, 0x0f3c_000e), Some(1.25));
    assert_eq!(
        rectangle(&r, std, image_frame::SCALE_AREA),
        Some(Some([0.2, 1. / 3., 1. / 3., 1. / 3.]))
    );
    let mut sent = Vec::new();
    for (id, key, ratio) in [(image, 0x4f3c_4a2b, 2.5), (icon, 0x4f3c_4a2a, 0.5)] {
        assert!(store(&mut r, id, key, Float(ratio), &mut sent));
        assert_eq!(scalar(&r, id, key), Some(ratio));
    }
    assert!(store(&mut r, std, 0xef3c_000b, Point([3., 4.]), &mut sent));
    assert!(store(&mut r, std, 0x0f3c_0012, Point([5., 6.]), &mut sent));
    assert!(store(&mut r, std, 0x0f3c_000e, Float(4.5), &mut sent));
    r.destroy_layout(layout);
    assert_eq!(point(&r, std, 0xef3c_000b), Some(Some([3., 4.])));
    assert_eq!(point(&r, std, 0x0f3c_0012), Some(Some([5., 6.])));
    assert_eq!(scalar(&r, std, 0x0f3c_000e), Some(4.5));
    assert_eq!(scalar(&r, image, 0x4f3c_4a2b), Some(2.5));
    assert_eq!(scalar(&r, icon, 0x4f3c_4a2a), Some(0.5));
}

#[test]
fn custom_setter_can_reenter_and_a_mismatched_channel_is_not_dispatched() {
    let windows = Arc::new(Mutex::new(WindowRegistry::new()));
    let weak = Arc::downgrade(&windows);
    let mut r = lock(&windows);
    r.factories.insert(0xbb0011);
    let (handle, _) = r.create(0xbb0011).unwrap();
    r.register_delegates(
        handle,
        222,
        CustomProperty {
            kind: 17,
            getter: None,
            setter: Some(Arc::new(move |win, key, value| {
                let strong = weak.upgrade().unwrap();
                let r = strong.try_lock().unwrap();
                r.windows.contains_key(&win) && key == 222 && *value == Point([1., 2.])
            })),
        },
    );
    drop(r);
    assert!(!set(&windows, &|_| {}, handle, 222, Float(1.)));
    assert!(set(&windows, &|_| {}, handle, 222, Point([1., 2.])));
    assert_eq!(lock(&windows).windows[&handle].pending_properties.len(), 1);
    custom::finish_load(&windows, handle);
    assert!(set(&windows, &|_| {}, handle, 222, Point([1., 2.])));
    assert_eq!(point(&lock(&windows), handle, 222), None);
}

#[test]
fn custom_getter_runs_outside_the_lock_without_publishing_a_temporary_value() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let windows = Arc::new(Mutex::new(WindowRegistry::new()));
    let weak = Arc::downgrade(&windows);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let mut r = lock(&windows);
    r.factories.insert(0xbb0011);
    let (handle, _) = r.create(0xbb0011).unwrap();
    r.register_delegates(
        handle,
        300,
        CustomProperty {
            kind: 11,
            getter: Some(Arc::new(move |win, property| {
                let strong = weak.upgrade().unwrap();
                let r = strong.try_lock().unwrap();
                observed.fetch_add(1, Ordering::Relaxed);
                r.windows.contains_key(&win) && property == 300
            })),
            setter: None,
        },
    );
    r.register_delegates(
        handle,
        301,
        CustomProperty {
            kind: 16,
            getter: Some(Arc::new(|_, _| false)),
            setter: None,
        },
    );
    drop(r);
    assert_eq!(custom::get_word(&windows, handle, 300), Some(Some(0)));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(custom::get_word(&windows, handle, 301), Some(None));
    assert_eq!(custom::get_word(&windows, handle, 302), None);
}
