use super::*;
use crate::windows::{
    build_layout, drawable_property_with, parse_layout, BUTTON_CLASS, DRAWABLE_PROPERTY,
};
use std::sync::Mutex;

fn window_with(child: &str) -> (WindowRegistry, u32) {
    let xml = format!(
        r#"<graph class="Layout" type="Layout">
        <object clsid="0x4ec1b8d8">
          <prop propid="0xeec1b007" type="object">{child}</prop>
        </object>
    </graph>"#
    );
    let graph = parse_layout(xml.as_bytes()).unwrap();
    let windows = Mutex::new(WindowRegistry::new());
    let layout = build_layout(&windows, &|_| {}, &graph, None).unwrap();
    let registry = windows.into_inner().unwrap();
    let owner = registry.layouts[&layout].top[0];
    (registry, owner)
}

#[test]
fn toggle_and_push_button_states_select_distinct_atlas_regions() {
    let mut window = Window::new(BUTTON_CLASS);
    for (kind, flags, buttons, expected, column) in [
        (1, 2, 0, 0, 1),
        (1, 0, 2, 1, 0),
        (1, 2, 8, 2, 2),
        (1, 2, 10, 3, 3),
        (2, 0, 4, 9, 0),
        (2, 2, 6, 8, 3),
        (3, 2, 12, 10, 2),
    ] {
        window.flags = flags;
        window
            .properties
            .insert(0xeec1_d003, PropertyValue::Unsigned(kind));
        window
            .properties
            .insert(BUTTON_STATE_PROPERTY, PropertyValue::Unsigned(buttons));
        let state = window.raw_draw_state();
        assert_eq!(state, expected);
        let x = column as f32 / 4.;
        assert_eq!(button_uv(0xaf3a_9e26, state), [x, 0., x + 0.25, 1.]);
    }
    window.properties.remove(&BUTTON_STATE_PROPERTY);
    window
        .properties
        .insert(0xeec1_b003, PropertyValue::Signed(4));
    assert_eq!(window.raw_draw_state(), 8);
    assert_eq!(button_uv(0x2f3a_dc5d, 10), [4. / 6., 0., 5. / 6., 1.]);
}

#[test]
fn standard_drawables_choose_image_and_mask_independently_without_allocating_script_handles() {
    let (mut registry, window) = window_with(
        r#"
      <object clsid="0xb03c196f">
       <prop propid="0x0f3ac75e" type="image" count="8">
         <value key="2f7d0004:0:11"/><value/><value key="2f7d0004:0:12"/><value/>
         <value key="2f7d0004:0:14"/><value/><value key="2f7d0004:0:16"/><value/>
       </prop>
       <prop propid="0x0f3c000f" type="image" count="3">
         <value key="2f7d0004:0:21"/><value/><value key="2f7d0004:0:22"/>
       </prop>
       <prop propid="0x0f3c000d" type="hitmask" key="2f7d0004:0:31"/>
       <prop propid="0xef3c000a" type="uint32" value="2"/>
       <prop propid="0xef3c000b" type="pointf" value="2, 3"/>
       <prop propid="0xef3c000c" type="struct"><struct cls="Borders">
         <prop propid="1" type="float" value="0.1"/><prop propid="2" type="float" value="0.2"/>
         <prop propid="3" type="float" value="0.3"/><prop propid="4" type="float" value="0.4"/>
       </struct></prop>
       <prop propid="0x0f3c0010" type="uint32" value="3"/>
       <prop propid="0x0f3c0011" type="image" key="2f7d0004:0:41"/>
       <prop propid="0x0f3c0012" type="pointf" value="1.25, 1.5"/>
       <prop propid="0x0f3c0013" type="uint32" value="0x71ffffef"/>
      </object>"#,
    );
    registry.windows.get_mut(&window).unwrap().draw_state = 10;
    let before = registry.next;
    let layers = registry
        .snapshot(window, &|key| key.instance != 0x16)
        .unwrap()
        .position();
    assert_eq!(layers.len(), 1);
    let layer = layers[0];
    assert_eq!(layer.key.instance, 0x14);
    assert_eq!(layer.index, 4);
    assert_eq!(layer.mask.instance, 0x22);
    assert_eq!(layer.hit_mask.instance, 0x31);
    assert_eq!(layer.scale_type, 2);
    assert_eq!(layer.scale, [2., 3.]);
    assert_eq!(layer.scale_area, [0.1, 0.2, 0.3, 0.4]);
    assert_eq!(layer.glow_mask.instance, 0x41);
    assert_eq!(layer.glow_scale, [1.25, 1.5]);
    assert_eq!(layer.glow_color, 0x71ff_ffef);
    assert_eq!(registry.next, before);
    assert!(registry.images.is_empty());
    let handle = drawable_property_with(&mut registry, window, DRAWABLE_PROPERTY, 0).unwrap();
    registry.windows.get_mut(&window).unwrap().draw_state = 2;
    let layer = registry.snapshot(handle, &|_| true).unwrap().position()[0];
    assert_eq!(layer.key.instance, 0x12);
    assert_eq!(layer.glow_mask, UiImageKeyV1::default());
}

#[test]
fn composite_drawables_keep_paint_order_and_use_the_selected_icon_tint() {
    let (mut registry, window) = window_with(
        r#"
      <object clsid="0xb03c197f">
       <prop propid="0x0f3ac75f" type="object" count="3">
        <object clsid="0xaf3a9e26">
          <prop propid="0x0f3ac75e" type="image" key="2f7d0004:0:21"/>
          <prop propid="0xef3c000a" type="bool" value="True"/>
        </object>
        <value type="object"/>
        <object clsid="0xbf7bfe30">
          <prop propid="0x4f3c4a26" type="image" key="2f7d0004:0:41"/>
          <prop propid="0x4f3c4a27" type="uint32" value="3"/>
          <prop propid="0x4f3c4a28" type="uint32" value="1"/>
          <prop propid="0x4f3c4a29" type="uint32" value="2"/>
          <prop propid="0x4f3c4a2a" type="float" value="0.75"/>
          <prop propid="0x4f3c4a2b" type="uint32" count="8">
            <value>0xffffffff</value><value/><value/><value/>
            <value>0x01ab0203</value><value/><value/><value/>
          </prop>
        </object>
       </prop>
      </object>"#,
    );
    let button = registry.windows.get_mut(&window).unwrap();
    button.draw_state = 8;
    button.icon_button = true;
    let layers = registry.snapshot(window, &|_| true).unwrap().position();
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[0].key.instance, 0x21);
    assert_eq!(layers[0].tiling, 1);
    assert_eq!(layers[0].uv, [0.75, 0., 1., 1.]);
    assert_eq!(layers[1].key.instance, 0x41);
    assert_eq!(layers[1].alignment, [2, 1]);
    assert_eq!(layers[1].flags, 3);
    assert_eq!(layers[1].color, 0x01ab_0203);
    assert_eq!(layers[1].scale, [0.75; 2]);
}

#[test]
fn a_vertical_scrollbar_sizes_the_arrows_track_and_thumb_in_paint_order() {
    let mut window = Window::new(crate::windows::SCROLLBAR_CLASS);
    window.actual = Some([25., 40., 45., 160.]);
    for (id, value) in [(0xeec1_c001, 40), (0xeec1_c003, 100), (0xeec1_c004, 20)] {
        window.properties.insert(id, PropertyValue::Signed(value));
    }
    let control = Control::read(&window);
    assert_eq!(control.order(), &[0, 4, 3, 1, 6, 2, 5]);
    let mut sizes = [[20., 20.]; 7];
    sizes[1] = [12., 10.];
    sizes[6] = [16., 10.];
    sizes[3] = [8., 8.];
    let regions = control.regions(sizes);
    assert_eq!(regions[1], [4., 0., 16., 10.]);
    assert_eq!(regions[6], [2., 110., 18., 120.]);
    assert_eq!(regions[4], [0., 10., 20., 110.]);
    assert_eq!(regions[3], [6., 50.5, 14., 70.5]);
    assert_eq!(regions[2], [0., 10., 20., 50.5]);
    assert_eq!(regions[5], [0., 70.5, 20., 110.]);
}

#[test]
fn a_slider_draws_the_thumb_last_and_reverses_vertical_travel() {
    let mut window = Window::new(0x2f00_bdb3);
    window.actual = Some([0., 0., 20., 100.]);
    for (id, value) in [
        (0xeec1_e001, 25),
        (0xeec1_e002, 0),
        (0xeec1_e003, 100),
        (0xeec1_e004, 2),
    ] {
        window.properties.insert(id, PropertyValue::Signed(value));
    }
    let control = Control::read(&window);
    assert_eq!(control.order(), &[0, 2, 1]);
    let mut sizes = [[10., 20.]; 7];
    sizes[2] = [4., 4.];
    let regions = control.regions(sizes);
    assert_eq!(regions[1], [5., 60., 15., 80.]);
    assert_eq!(regions[2], [8., 0., 12., 100.]);
}

#[test]
fn a_collapsed_combo_omits_the_button_and_uses_the_whole_caption() {
    let mut window = Window::new(crate::windows::COMBO_BOX_CLASS);
    window.actual = Some([0., 0., 90., 22.]);
    window
        .properties
        .insert(0xaf58_f7d6, PropertyValue::Unsigned(2));
    let control = Control::read(&window);
    assert_eq!(control.order(), &[0, 1]);
    assert_eq!(control.regions([[0.; 2]; 7])[1], [0., 0., 90., 22.]);
}

#[test]
fn a_dialog_close_button_is_separate_from_the_dialog_image() {
    let xml = br#"<graph class="Layout" type="Layout">
        <object clsid="0x0f0b8b73">
            <prop propid="0xeec2a001" type="object">
                <object clsid="0xaf3a9e26">
                    <prop propid="0x0f3ac75e" type="image" key="2f7d0004:0:23"/>
                </object>
            </prop>
        </object>
    </graph>"#;
    let windows = Mutex::new(WindowRegistry::new());
    let layout = build_layout(&windows, &|_| {}, &parse_layout(xml).unwrap(), None).unwrap();
    let mut registry = windows.into_inner().unwrap();
    let dialog = registry.layouts[&layout].top[0];
    assert!(registry
        .snapshot(dialog, &|_| true)
        .unwrap()
        .position()
        .is_empty());
    let close = drawable_property_with(&mut registry, dialog, 0xeec2_a001, 0).unwrap();
    let layers = registry.snapshot(close, &|_| true).unwrap().position();
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].drawable, close);
    assert_eq!(layers[0].class_id, BUTTON);
    assert_eq!(layers[0].key.instance, 0x23);
}

#[test]
fn dialog_regions_follow_the_frame_and_title_flags() {
    let mut window = Window::new(crate::windows::DIALOG_CLASS);
    window.actual = Some([0., 0., 300., 200.]);
    window
        .properties
        .insert(0xeec2_a002, PropertyValue::Unsigned(0x28));
    let control = Control::read(&window);
    let mut sizes = [[0.; 2]; 7];
    sizes[1] = [40., 22.];
    let regions = control.regions(sizes);
    assert_eq!(regions[1], [3., 3., 297., 25.]);
    assert_eq!(regions[0], [3., 25., 297., 197.]);
}

#[test]
fn single_image_banks_use_only_the_thumb_or_arrow_as_a_button_atlas() {
    for (window_class, drawable, bank, part) in [
        (0x2f00_bdb3, SLIDER, 0x6f42_d5cd, 1),
        (crate::windows::COMBO_BOX_CLASS, COMBO, 0x2f59_1e33, 2),
    ] {
        let (mut registry, owner) = window_with(&format!(
            r#"<object clsid="0x{drawable:08x}">
                <prop propid="0x{bank:08x}" type="image" count="3">
                    <value key="2f7d0004:0:11"/><value key="2f7d0004:0:12"/>
                    <value key="2f7d0004:0:13"/>
                </prop>
            </object>"#,
        ));
        let control = registry.windows.get_mut(&owner).unwrap();
        control.class = window_class;
        control.flags |= 2;
        // A slider without an orientation is vertical.
        control
            .properties
            .insert(0xeec1_e004, PropertyValue::Unsigned(1));
        let layers = registry.snapshot(owner, &|_| true).unwrap().position();
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[1].index, part);
        assert_eq!(layers[1].uv, [0.25, 0., 0.5, 1.]);
        assert_eq!(layers[0].uv, [0., 0., 1., 1.]);
        if drawable == SLIDER {
            assert_eq!(layers[0].scale_type, 2);
            assert_eq!(layers[0].scale_area, [0.25, 0., 0.25, 0.]);
            registry
                .windows
                .get_mut(&owner)
                .unwrap()
                .properties
                .remove(&0xeec1_e004);
            let vertical = registry.snapshot(owner, &|_| true).unwrap().position();
            assert_eq!(vertical[0].scale_area, [0., 0.25, 0., 0.25]);
        } else {
            assert_eq!(layers[0].flags, 3);
            assert_eq!(layers[0].alignment, [1, 1]);
        }
    }
}
