//! Synthetic UI frame snapshots. No installed save is needed.

use super::*;
use std::cell::RefCell;

fn screen() -> WindowRegistry {
    let mut registry = WindowRegistry::new();
    registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0.0, 0.0, 200.0, 120.0]);
    registry
}

fn child(registry: &mut WindowRegistry, parent: u32, area: [f32; 4]) -> u32 {
    let (handle, _) = registry.create(WINDOW_CLASS).unwrap();
    registry.insert_child(parent, handle).unwrap();
    let window = registry.windows.get_mut(&handle).unwrap();
    window.actual = Some(area);
    window.attached = true;
    window
        .properties
        .insert(FILL_COLOR, PropertyValue::Unsigned(0xff00_00ff));
    handle
}

fn handles(registry: &WindowRegistry) -> Vec<u32> {
    snapshot(registry)
        .unwrap()
        .iter()
        .map(|item| item.window.handle)
        .collect()
}

#[test]
fn closed_combo_paints_the_selected_label_with_layout_colors_and_insets() {
    let mut r = screen();
    let (handle, _) = r.create(COMBO_BOX_CLASS).unwrap();
    r.insert_child(MAIN_WINDOW, handle).unwrap();
    let w = r.attach_instance(handle).unwrap();
    w.actual = Some([0., 0., 125., 26.]);
    w.properties.extend([
        (combo::FLAGS, PropertyValue::Unsigned(6)),
        (
            combo::COLORS,
            PropertyValue::ControlColors([0xff12_3456; 8]),
        ),
        (0xaf58_f7dc, PropertyValue::Rect([3., 1., 8., 4.])),
        (0xaf58_f7dd, PropertyValue::Unsigned(0xff94_6541)),
        (
            COMBO_VALUE_LIST_PROPERTY,
            PropertyValue::TextList(vec!["первый".into(), "второй".into()]),
        ),
    ]);
    let windows = Mutex::new(r);
    combo::select(&windows, &|_| 0, handle, 1);
    let mut r = lock(&windows);
    let item = snapshot(&r).unwrap().pop().unwrap();
    assert_eq!(item.caption, "второй");
    assert_eq!(item.window.text_border, [5., 2., 10., 5.]);
    assert_eq!(item.window.text_color, 0xff12_3456);
    assert_eq!(item.window.overflow, 2);
    r.windows.get_mut(&handle).unwrap().flags &= !2;
    assert_eq!(
        snapshot(&r).unwrap().pop().unwrap().window.text_color,
        0xff94_6541
    );
}

#[test]
fn client_resize_moves_a_nested_control_and_the_pointer_target_together() {
    let mut registry = WindowRegistry::new();
    let base = [0., 0., 1024., 768.];
    registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some(base);
    let layer = registry.add_native(0, UI_HIERARCHY[0].1, false).unwrap();
    let panel = child(&mut registry, layer, base);
    let control = child(&mut registry, panel, [960., 8., 1016., 64.]);
    for (handle, anchor) in [(panel, 15), (control, 9)] {
        let window = registry.windows.get_mut(&handle).unwrap();
        window.set_requested_area(window.actual.unwrap());
        window.procedures = true;
        window.layouts.push(LayoutProc::Hud {
            anchor,
            dimensions: [1024., 768.],
        });
    }
    let windows = Mutex::new(registry);
    let mut previous = None;
    for (width, height) in [(1024, 768), (1600, 900), (1280, 720), (1024, 768)] {
        resolution::resize_with(&windows, &|_| {}, width, height);
        let mut registry = lock(&windows);
        let [_, _, w, h] = display_area(&registry).unwrap();
        let centre = [w - 36., 36.];
        let (items, _) = pointer_snapshot(&mut registry, [centre[0] / w, centre[1] / h]).unwrap();
        assert_eq!(registry.cursor.pointer.unwrap().handle, control);
        assert_eq!(items[0].window.size, [w, h]);
        let painted = items[1].window;
        assert_eq!(painted.root_size, [w, h]);
        assert_eq!(painted.size, [56., 56.]);
        assert_eq!(painted.corners[0], [w - 64., 8.]);
        assert_eq!(painted.corners[2], [w - 8., 64.]);
        if let Some(previous) = previous {
            assert_ne!(window_at(&registry, previous), Some(control));
        }
        previous = Some(centre);
    }
}

#[test]
fn pointer_follows_frontmost_eligible_window_and_clipping_ancestors() {
    let mut registry = screen();
    let back = child(&mut registry, MAIN_WINDOW, [0., 0., 200., 120.]);
    let front = child(&mut registry, MAIN_WINDOW, [20., 10., 100., 100.]);
    let control = child(&mut registry, front, [0., 0., 130., 90.]);
    registry.windows.get_mut(&front).unwrap().flags |= CLIP;
    for (handle, id) in [(back, 0x1004), (front, 0x1005), (control, 0x1006)] {
        registry
            .windows
            .get_mut(&handle)
            .unwrap()
            .properties
            .insert(CURSOR_PROPERTY, PropertyValue::Unsigned(id));
    }
    assert_eq!(
        pointer_snapshot(&mut registry, [0.25, 0.5]).unwrap().1.id,
        0x1006
    );
    registry.windows.get_mut(&control).unwrap().flags |= 0x10;
    assert_eq!(
        pointer_snapshot(&mut registry, [0.25, 0.5]).unwrap().1.id,
        0x1005
    );
    registry.windows.get_mut(&control).unwrap().flags &= !0x10;
    assert_eq!(
        pointer_snapshot(&mut registry, [0.6, 0.5]).unwrap().1.id,
        0x1004
    );
}

#[test]
fn scene_pointer_reports_root_coordinates_and_hud_interception() {
    let mut registry = screen();
    let scene = child(&mut registry, MAIN_WINDOW, [0., 0., 200., 120.]);
    registry.windows.get_mut(&scene).unwrap().custom = SCENE_CUSTOM_CONTROL;
    let control = child(&mut registry, scene, [20., 20., 70., 80.]);
    pointer_snapshot(&mut registry, [0.25, 0.5]).unwrap();
    assert_eq!(
        registry.cursor.pointer,
        Some(LivePointerV1 {
            handle: control,
            root_size: [200., 120.],
            position: [50., 60.],
            scene: 0,
        })
    );
    assert_eq!(window_at(&registry, [75., 60.]), Some(scene));
    registry.windows.get_mut(&scene).unwrap().flags |= 0x1000;
    pointer_snapshot(&mut registry, [0.25, 0.5]).unwrap();
    let pointer = registry.cursor.pointer.unwrap();
    assert_eq!((pointer.handle, pointer.scene), (scene, 1));
    pointer_snapshot(&mut registry, [-1., -1.]).unwrap();
    assert_eq!(registry.cursor.pointer, None);
}

#[test]
fn cursor_subtree_uses_the_pick_point_and_is_drawn_last_without_reparenting() {
    let mut registry = screen();
    let target = child(&mut registry, MAIN_WINDOW, [0., 0., 200., 120.]);
    let shape = child(&mut registry, MAIN_WINDOW, [7., 9., 27., 29.]);
    let label = child(&mut registry, shape, [1., 2., 9., 5.]);
    for handle in [shape, label] {
        registry.windows.get_mut(&handle).unwrap().attached = false;
    }
    registry.cursors.insert(0x7020, (shape, [3, -2]));
    registry
        .windows
        .get_mut(&target)
        .unwrap()
        .properties
        .insert(CURSOR_PROPERTY, PropertyValue::Unsigned(0x7020));
    let (items, cursor) = pointer_snapshot(&mut registry, [0.5, 0.5]).unwrap();
    assert_eq!(cursor.window, shape);
    assert_eq!(
        items.iter().map(|i| i.window.handle).collect::<Vec<_>>(),
        [target, shape, label]
    );
    assert_eq!(items[1].window.corners[0], [97., 62.]);
    assert_eq!(items[2].window.corners[0], [98., 64.]);
    assert_eq!(handles(&registry), [target]);
    for handle in [shape, label] {
        registry.windows.get_mut(&handle).unwrap().attached = true;
    }
    let (items, _) = pointer_snapshot(&mut registry, [0.5, 0.5]).unwrap();
    assert_eq!(
        items.iter().map(|i| i.window.handle).collect::<Vec<_>>(),
        [target, shape, label]
    );
}

#[test]
fn frame_visits_subtrees_back_to_front_and_rejects_hidden_parents() {
    let mut registry = screen();
    let area = [2.0, 3.0, 42.0, 13.0];
    let bottom = child(&mut registry, MAIN_WINDOW, area);
    let top = child(&mut registry, MAIN_WINDOW, area);
    let label = child(&mut registry, top, area);
    let detached = child(&mut registry, MAIN_WINDOW, area);
    registry.windows.get_mut(&detached).unwrap().attached = false;
    assert_eq!(handles(&registry), [bottom, top, label]);
    registry.move_draw_order(top, false).unwrap();
    assert_eq!(handles(&registry), [top, label, bottom]);
    registry.windows.get_mut(&top).unwrap().flags &= !1;
    assert_eq!(handles(&registry), [bottom]);
}

#[test]
fn alpha_uses_the_grandparent_when_the_parent_does_not_pass_its_colour() {
    let mut registry = screen();
    let area = [0.0, 0.0, 25.0, 15.0];
    let panel = child(&mut registry, MAIN_WINDOW, area);
    let overlay = child(&mut registry, panel, area);
    let icon = child(&mut registry, overlay, area);
    for (handle, shade) in [
        (panel, 0x80ff_ffff),
        (overlay, 0x0000_00ff),
        (icon, 0x80ff_ff00),
    ] {
        registry
            .windows
            .get_mut(&handle)
            .unwrap()
            .properties
            .insert(SHADE_COLOR_PROPERTY, PropertyValue::Unsigned(shade));
    }
    assert_eq!(handles(&registry), [panel]);
    registry.windows.get_mut(&overlay).unwrap().flags &= !0x2000;
    let frame = snapshot(&registry).unwrap();
    assert_eq!(frame.len(), 2);
    assert_eq!(frame[1].window.handle, icon);
    assert_eq!(frame[1].window.color, 0x40ff_ff00);
    assert_eq!(shade(0x7f11_0102, 0x8080_8080), 0x3f08_0001);
}

#[test]
fn clipping_is_local_to_the_window_then_mapped_to_the_screen() {
    let mut registry = screen();
    let panel = child(&mut registry, MAIN_WINDOW, [20.0, 10.0, 100.0, 60.0]);
    registry.windows.get_mut(&panel).unwrap().flags |= 0x400;
    let icon = child(&mut registry, panel, [-8.0, 40.0, 22.0, 65.0]);
    registry.windows.get_mut(&icon).unwrap().flags |= 0x400;
    child(&mut registry, panel, [90.0, 90.0, 100.0, 100.0]);
    let frame = snapshot(&registry).unwrap();
    assert_eq!(frame.len(), 2);
    let tile = &frame[1].window;
    assert_eq!(tile.handle, icon);
    assert_eq!(tile.root_size, [200.0, 120.0]);
    assert_eq!(tile.size, [30.0, 25.0]);
    assert_eq!(tile.local_clip, [8.0, 0.0, 30.0, 10.0]);
    assert_eq!(tile.clip, [20.0, 50.0, 42.0, 60.0]);
    assert_eq!(
        tile.corners,
        [[12.0, 50.0], [42.0, 50.0], [42.0, 75.0], [12.0, 75.0]]
    );
}

#[test]
fn zero_size_parents_can_have_visible_children_outside_their_area() {
    let mut registry = screen();
    let group = child(&mut registry, MAIN_WINDOW, [20.0, 10.0, 20.0, 10.0]);
    let icon = child(&mut registry, group, [10.0, 30.0, 22.0, 40.0]);
    assert_eq!(handles(&registry), [icon]);
    registry.windows.get_mut(&group).unwrap().flags |= 0x400;
    assert!(handles(&registry).is_empty());
}

#[test]
fn a_script_callback_can_query_the_registry_and_change_the_next_frame() {
    let mut registry = screen();
    let panel = child(&mut registry, MAIN_WINDOW, [20.0, 10.0, 100.0, 60.0]);
    let label = child(&mut registry, panel, [1.0, 2.0, 41.0, 18.0]);
    let text = registry.windows.get_mut(&label).unwrap();
    text.class = TEXT_CLASS;
    text.properties
        .insert(CAPTION_PROPERTY, PropertyValue::Text("Héllo".to_owned()));
    text.properties
        .insert(TEXT_BORDER, PropertyValue::Rect([1.0, 3.0, 5.0, 7.0]));
    let windows = Mutex::new(registry);
    let delivered = RefCell::new(Vec::new());
    let count = visit_with(&windows, &|_| None, &|packet| {
        let mut registry = windows.try_lock().unwrap();
        registry.windows.get_mut(&label).unwrap().flags &= !1;
        if packet.handle == label {
            assert_eq!(packet.text_len, 6);
            assert_eq!(packet.text_border, [1.0, 3.0, 5.0, 7.0]);
            assert_eq!((packet.horizontal_align, packet.vertical_align), (4, 3));
            assert_eq!(packet.font_id, 1);
        }
        delivered.borrow_mut().push(packet.handle);
    });
    assert_eq!(count, 2);
    assert_eq!(*delivered.borrow(), [panel, label]);
    assert_eq!(handles(&lock(&windows)), [panel]);
    assert_eq!(
        visit_with(&Mutex::new(WindowRegistry::new()), &|_| None, &|_| {}),
        -1
    );
}

#[test]
fn scene_manager_draws_its_scene_separately_and_keeps_its_children() -> Result<()> {
    let graph = parse_layout(
        br#"<graph class="Layout" type="Layout">
        <object cls="SceneMgrWindow" clsid="0x03961f13" id="1">
            <prop propid="0xeec1b005" type="rectf" value="10,20,110,80" />
            <prop propid="0xeec1b006" type="uint32" value="0xff0000ff" />
            <prop propid="0xeec1b007" type="object">
                <object cls="FrameDrawable" clsid="0x030d54b9" />
            </prop>
            <prop propid="0x03aa2000" type="uint32" value="91" />
        </object>
    </graph>"#,
    )?;
    let windows = Mutex::new(screen());
    let events = RefCell::new(Vec::new());
    let layout = build_layout(
        &windows,
        &|e| events.borrow_mut().push(e),
        &graph,
        Some(MAIN_WINDOW),
    )
    .unwrap();
    let mut registry = lock(&windows);
    let scene = registry.exported_window(layout, 1).unwrap();
    let overlay = child(&mut registry, scene, [0., 0., 5., 5.]);
    let frame = snapshot(&registry).unwrap();
    assert_eq!(frame.len(), 1);
    assert_eq!(frame[0].window.handle, overlay);
    assert_eq!(frame[0].window.corners[0], [10., 20.]);
    assert_eq!(frame[0].window.fill_color, 0xff00_00ff);
    assert_eq!(window_at(&registry, [40., 40.]), Some(scene));
    assert_eq!(registry.windows[&scene].word_or(FILL_COLOR, 0), 0xff00_00ff);
    assert!(registry.windows[&scene]
        .properties
        .contains_key(&DRAWABLE_PROPERTY));
    assert_eq!(class_id_with(&registry, scene), CUSTOM_PROXY_CLASSES[0]);
    assert_eq!(registry.windows[&scene].custom, 91);
    assert!(events.borrow().contains(&load_event(LOAD_EVENT, scene)));
    registry.windows.get_mut(&scene).unwrap().scene = Some(Box::new(scene::Scene {
        objects: vec![0x1_0000_0001, 5],
        view: Default::default(),
    }));
    assert!(head_windows(&registry).is_empty());
    registry
        .windows
        .get_mut(&scene)
        .unwrap()
        .scene
        .as_mut()
        .unwrap()
        .view
        .mode = crate::sim_frame::UI_FRAME_MENU;
    let frame = snapshot(&registry).unwrap();
    assert_eq!(frame.len(), 2);
    assert_eq!(frame[0].window.handle, scene);
    assert_eq!(frame[0].window.fill_color, 0);
    assert_eq!(frame[1].window.handle, overlay);
    let heads = head_windows(&registry);
    assert_eq!(heads.len(), 1);
    assert_eq!(heads[0].handle, scene);
    assert_eq!(heads[0].objects, [0x1_0000_0001, 5]);
    assert_eq!(heads[0].size, [100., 60.]);
    assert_eq!(heads[0].extent, [100, 60]);
    registry.windows.get_mut(&scene).unwrap().flags &= !1;
    assert!(head_windows(&registry).is_empty());
    Ok(())
}

#[test]
fn a_script_factory_takes_precedence_over_the_scene_manager_class() {
    let mut registry = screen();
    registry.factories.insert(SCENE_MANAGER_CLASS);
    let (handle, factory) = registry.create(SCENE_MANAGER_CLASS).unwrap();
    assert!(factory);
    assert_eq!(class_id_with(&registry, handle), SCENE_MANAGER_CLASS);
    assert!(!registry.windows[&handle].scene_manager);
}

#[test]
fn button_caption_respects_state_colours_and_the_pressed_text_offset() -> Result<()> {
    let graph = parse_layout(
        br#"<graph class="Layout" type="Layout">
        <object cls="Button" clsid="0xeeefe2c3" id="1">
            <prop propid="0xeec1b005" type="rectf" value="4,2,36,22" />
            <prop propid="0xeec1b006" type="uint32" value="0xff123456" />
            <prop propid="0xeec1b007" type="object">
                <object cls="ImageDrawable" clsid="0xcf3c4eae" />
            </prop>
            <prop propid="0xeec1b00a" type="string" value="View" />
            <prop propid="0xeec1d001" type="int32" value="6" />
            <prop propid="0xeec1d003" type="uint32" value="2" />
            <prop propid="0xeec1d00a" type="pointf" value="1, 1.5" />
            <prop propid="0xeec1d00b" type="uint32" count="8">
                <value>0xff112233</value><value>0xff999999</value>
                <value>0xffaabbcc</value><value>0xff333333</value>
                <value>0xff887766</value><value>0xff881100</value>
                <value>0xffccee55</value><value>0xff909090</value>
            </prop>
        </object>
    </graph>"#,
    )?;
    let windows = Mutex::new(screen());
    build_layout(&windows, &|_| {}, &graph, Some(MAIN_WINDOW)).unwrap();
    let mut registry = lock(&windows);
    let frame = snapshot(&registry).unwrap();
    let button = &frame[0].window;
    assert_eq!(button.state, 8);
    assert_eq!(button.text_color, 0xffcc_ee55);
    assert_eq!(button.fill_color, 0);
    assert_eq!(button.text_border, [1.0, 1.5, -1.0, -1.5]);
    let entry = registry.windows.get_mut(&button.handle).unwrap();
    entry.flags &= !2;
    let frame = snapshot(&registry).unwrap();
    assert_eq!(frame[0].window.state, 9);
    assert_eq!(frame[0].window.text_color, 0xff99_9999);
    assert_eq!(frame[0].window.text_border, [0.0; 4]);
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR containing the installed UI package"]
fn installed_ui_frame_uses_actual_areas_in_the_player_layouts() -> Result<()> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let file = std::path::Path::new(&game).join("Game/Bin/UI/UI.package");
    let scratch = tempfile::tempdir()?;
    let vfs = oh_vfs::Vfs::with_cache(
        vec![oh_vfs::Source::new(file, 0)],
        &scratch.path().join("index"),
    )?;
    let (mut layouts, mut drawn, mut captions, mut images) = (0, 0, 0, 0);
    for resource in vfs.iter_type(LAYOUT_TYPE) {
        let bytes = vfs.read(&resource)?;
        let graph = parse_layout(&bytes).with_context(|| format!("layout {:?}", resource.tgi()))?;
        let mut registry = WindowRegistry::new();
        registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0.0, 0.0, 1366.0, 768.0]);
        let windows = Mutex::new(registry);
        build_layout(&windows, &|_| {}, &graph, Some(MAIN_WINDOW)).context("layout rejected")?;
        layouts += 1;
        let registry = lock(&windows);
        let frame = snapshot(&registry).context("frame unavailable")?;
        drawn += frame.len();
        for item in frame {
            let packet = &item.window;
            let entry = &registry.windows[&packet.handle];
            assert!(entry.attached);
            assert!(!entry.scene_manager);
            assert_eq!(packet.root_size, [1366.0, 768.0]);
            assert!(packet.clip[0] < packet.clip[2] && packet.clip[1] < packet.clip[3]);
            let [width, height] = packet.size;
            for (local, point) in [[0., 0.], [width, 0.], [width, height], [0., height]]
                .into_iter()
                .zip(packet.corners)
            {
                let expected = registry.window_to_screen(packet.handle, local).unwrap();
                for i in 0..2 {
                    assert!(
                        (point[i] - expected[i]).abs() < 0.01,
                        "{point:?} outside {expected:?}"
                    );
                }
            }
            captions += usize::from(!item.caption.is_empty());
            images += usize::from(entry.properties.contains_key(&DRAWABLE_PROPERTY));
        }
    }
    eprintln!(
        "{layouts} layouts, {drawn} visible records, {captions} captions, {images} drawables"
    );
    assert!(drawn > 0 && captions > 0 && images > 0);
    Ok(())
}

#[test]
fn generic_and_button_state_fields_name_one_draw_state() {
    let windows = Mutex::new(screen());
    let (button, _) = lock(&windows).create(BUTTON_CLASS).unwrap();
    let ignore = |_: UiEvent| {};
    assert!(set_uint32_with(
        &windows,
        &ignore,
        button,
        DRAW_STATE_PROPERTY,
        2
    ));
    assert_eq!(
        uint32_field(&lock(&windows), button, BUTTON_STATE_PROPERTY),
        Some(2)
    );
    assert_eq!(lock(&windows).windows[&button].raw_draw_state(), 3);
    assert!(set_uint32_with(
        &windows,
        &ignore,
        button,
        BUTTON_STATE_PROPERTY,
        8
    ));
    assert_eq!(
        uint32_field(&lock(&windows), button, DRAW_STATE_PROPERTY),
        Some(8)
    );
    assert_eq!(lock(&windows).windows[&button].raw_draw_state(), 2);
}
