//! Synthetic script/registry scenarios for UI effects.

use super::*;
use std::cell::RefCell;

#[test]
fn an_effect_list_counts_listed_effects_and_hands_them_out_once() {
    let mut registry = WindowRegistry::new();
    let (window, _) = registry.create(WINDOW_CLASS).unwrap();
    let inflate = LayoutProc::new(Some(INFLATE));
    registry.set_procedures(
        window,
        &[
            LayoutProc::Simple(5),
            inflate,
            LayoutProc::new(Some(STATIC_ROTATE)),
            inflate,
        ],
    );
    assert_eq!(effect_list_with(&mut registry, window, 5, 0, 0), Some(2));
    let second = effect_list_with(&mut registry, window, 3, 1, 0).unwrap();
    assert_ne!(second, 0);
    assert_eq!(
        effect_list_with(&mut registry, window, 3, 1, 0),
        Some(second)
    );
    let first = effect_list_with(&mut registry, window, 3, 0, 0).unwrap();
    assert!(first != 0 && first != second);
    assert_eq!(effect_list_with(&mut registry, window, 3, 2, 0), Some(0));
    assert_eq!(effect_list_with(&mut registry, window, 3, -1, 0), Some(0));
    assert_eq!(effect_list_with(&mut registry, window, 6, 0, 0), Some(0));
    assert_eq!(effect_list_with(&mut registry, window, 0, 0, 0), Some(1));
    assert_eq!(
        effect_list_with(&mut registry, 0x3000_9999, 5, 0, 0),
        Some(0)
    );
    registry
        .windows
        .get_mut(&window)
        .unwrap()
        .layouts
        .push(LayoutProc::Other);
    assert_eq!(effect_list_with(&mut registry, window, 5, 0, 0), None);
    assert_eq!(
        effect_list_with(&mut registry, window, 3, 1, 0),
        Some(second)
    );
    assert_eq!(effect_list_with(&mut registry, window, 3, 2, 0), None);
    assert_eq!(effect_list_with(&mut registry, window, 3, -1, 0), Some(0));
    assert_eq!(effect_list_with(&mut registry, window, 2, 0, 0), None);
    assert_eq!(
        effect_list_with(&mut registry, window, 4, 0, first as u32),
        Some(1)
    );
}

#[test]
fn known_procedures_without_an_effect_interface_leave_geometry_unknown() {
    let mut registry = WindowRegistry::new();
    let (window, _) = registry.create(WINDOW_CLASS).unwrap();
    let mut procs = [0x0f90_a5ae, 0xcf2b_2ad6, 0x0486_5278, 0xaf02_3d64]
        .map(|class| LayoutProc::new(Some(class)))
        .to_vec();
    procs.push(LayoutProc::new(Some(FADE)));
    registry.set_procedures(window, &procs);
    assert_eq!(effect_list_with(&mut registry, window, 5, 0, 0), Some(1));
    let fade = effect_list_with(&mut registry, window, 3, 0, 0).unwrap() as u32;
    assert_eq!(registry.effects.class_id(fade), Some(FADE));
    assert_eq!(effect_list_with(&mut registry, window, 2, 0, 0), Some(1));
    assert_eq!(effect_list_with(&mut registry, window, 5, 0, 0), Some(0));
    assert_eq!(registry.windows[&window].layouts.len(), 4);
    assert!(registry.windows[&window].has_unknown_layout());
    assert_eq!(
        registry.windows[&window].layouts[0].apply(None, &mut [0.; 4]),
        None
    );
}

#[test]
fn root_lists_keep_non_effect_procedures_and_independent_registrations() {
    let mut registry = WindowRegistry::new();
    let control = registry.new_effect(6).unwrap();
    let rotation = registry
        .effects
        .create(EffectFields::new(STATIC_ROTATE).unwrap(), 0);
    let rotation = registry.register_effect(rotation).unwrap();
    let effect = registry.new_effect(0).unwrap();
    for handle in [rotation, control, effect] {
        assert_eq!(
            effect_list_with(&mut registry, MAIN_WINDOW, 0, 0, handle),
            Some(1)
        );
    }
    assert_eq!(
        effect_list_with(&mut registry, MAIN_WINDOW, 5, 0, 0),
        Some(2)
    );
    assert_eq!(
        effect_list_with(&mut registry, MAIN_WINDOW, 3, 0, 0),
        Some(effect as i32)
    );
    assert_eq!(
        effect_list_with(&mut registry, MAIN_WINDOW, 3, 1, 0),
        Some(control as i32)
    );
    assert_eq!(
        effect_list_with(&mut registry, MAIN_WINDOW, 4, 0, rotation),
        Some(0)
    );
    assert_eq!(
        effect_list_with(&mut registry, MAIN_WINDOW, 2, 0, 0),
        Some(1)
    );
    assert_eq!(
        effect_list_with(&mut registry, MAIN_WINDOW, 5, 0, 0),
        Some(0)
    );
    assert_eq!(registry.windows[&MAIN_WINDOW].layouts.len(), 1);
    assert_eq!(registry.effects.class_id(control), Some(CONTROLLER));
    assert_eq!(
        effect_list_with(&mut registry, MAIN_WINDOW, 1, 0, rotation),
        Some(1)
    );
    assert!(registry.windows[&MAIN_WINDOW].layouts.is_empty());
    for handle in [effect, effect, control, control, rotation] {
        registry.destroy_effect(handle);
    }
    assert!(registry.effects.objects.is_empty());
}

#[test]
fn handed_out_effects_answer_their_class_and_time() {
    let mut registry = WindowRegistry::new();
    let (window, _) = registry.create(WINDOW_CLASS).unwrap();
    let fade = LayoutProc::new(Some(0x6f2b_6d2c));
    let inflate = LayoutProc::new(Some(0x4f3d_af02)).with_property(EFFECT_TIME_PROPERTY, "0.2");
    assert_eq!(
        LayoutProc::new(Some(0x4f3d_af02)).with_property(EFFECT_TIME_PROPERTY, "x"),
        LayoutProc::Other
    );
    registry.set_procedures(window, &[fade, inflate]);
    let first = effect_list_with(&mut registry, window, 3, 0, 0).unwrap() as u32;
    let second = effect_list_with(&mut registry, window, 3, 1, 0).unwrap() as u32;
    assert_eq!(class_id_with(&registry, first), 0x6f2b_6d2c);
    assert_eq!(class_id_with(&registry, second), 0x4f3d_af02);
    assert_eq!(
        float_property_with(&registry, first, EFFECT_TIME_PROPERTY),
        Some(0.0)
    );
    assert_eq!(
        float_property_with(&registry, second, EFFECT_TIME_PROPERTY),
        Some(0.2)
    );
    assert_eq!(
        float_property_with(&registry, second, 0x4f2b_0008),
        Some(0.0)
    );
    assert_eq!(
        float_property_with(&registry, second, 0x4f2b_0005),
        Some(0.1)
    );
    assert_eq!(
        float_property_with(&registry, first, 0x2a6d_0000),
        Some(1.0)
    );
    assert_eq!(
        float_property_with(&registry, second, 0x4f2c_0000),
        Some(1.0)
    );
    assert_eq!(uint32_field(&registry, second, 0x4f2b_0001), Some(1));
    assert_eq!(uint32_field(&registry, first, 0x4f2b_0002), Some(0));
    assert_eq!(class_id_with(&registry, 0x3000_9999), 0);
    assert_eq!(class_id_with(&registry, window), WINDOW_CLASS);
}

fn window_with(classes: &[u32]) -> (WindowRegistry, u32, Vec<u32>) {
    let mut registry = WindowRegistry::new();
    let (window, _) = registry.create(WINDOW_CLASS).unwrap();
    let procs: Vec<_> = classes
        .iter()
        .map(|&class| LayoutProc::new(Some(class)))
        .collect();
    registry.set_procedures(window, &procs);
    let handles = (0..classes.len())
        .map(|index| effect_list_with(&mut registry, window, 3, index as i32, 0).unwrap() as u32)
        .collect();
    (registry, window, handles)
}

#[test]
fn fields_follow_the_object_across_hook_insertion_and_handle_expiry() {
    let (mut registry, window, handles) = window_with(&[GLIDE, FADE]);
    let glide = handles[0];
    let fade = handles[1];
    assert_eq!(
        effect_list_with(&mut registry, window, 3, 0, 0),
        Some(glide as i32)
    );
    registry
        .windows
        .get_mut(&window)
        .unwrap()
        .layouts
        .insert(0, LayoutProc::Hook { keys: false });
    registry.destroy_effect(glide);
    assert_eq!(class_id_with(&registry, glide), GLIDE);
    assert!(registry.set_vector2_float(glide, 0x4f2c_0000, [5.0, -7.0]));
    registry.destroy_effect(glide);
    registry.destroy_effect(glide);
    assert_eq!(class_id_with(&registry, glide), 0);
    let next = effect_list_with(&mut registry, window, 3, 0, 0).unwrap() as u32;
    assert_ne!(glide, next);
    assert_eq!(
        registry.vector2_float(next, 0x4f2c_0000),
        Some(Some([5.0, -7.0]))
    );
    assert_eq!(class_id_with(&registry, fade), FADE);
    let layout = registry
        .add_layout(Layout {
            top: vec![window],
            ..Layout::default()
        })
        .unwrap();
    assert_eq!(registry.retain_result(Some(window)), window);
    assert!(registry.destroy_layout(layout));
    assert_eq!(registry.windows[&window].effect_ids().count(), 2);
    registry.release_result(window);
    assert!(!registry.windows.contains_key(&window));
    assert_eq!(class_id_with(&registry, next), GLIDE);
    assert_eq!(class_id_with(&registry, fade), FADE);
    registry.destroy_effect(next);
    registry.destroy_effect(fade);
    assert!(registry.effects.objects.is_empty());
}

#[test]
fn factory_and_list_maintain_independent_owners() {
    let (mut registry, window, _) = window_with(&[]);
    let kinds = [FADE, GLIDE, INFLATE, MODULATE, ROTATE, GROW, CONTROLLER];
    for (kind, class) in kinds.into_iter().enumerate() {
        let handle = registry.new_effect(kind as u32).unwrap();
        assert_eq!(class_id_with(&registry, handle), class);
        for _ in 0..2 {
            assert_eq!(
                effect_list_with(&mut registry, window, 0, 0, handle),
                Some(1)
            );
        }
        assert_eq!(effect_list_with(&mut registry, window, 5, 0, 0), Some(1));
        assert_eq!(
            effect_list_with(&mut registry, window, 4, 0, handle),
            Some(1)
        );
        assert_eq!(
            effect_list_with(&mut registry, window, 1, 0, handle),
            Some(1)
        );
        assert_eq!(
            effect_list_with(&mut registry, window, 4, 0, handle),
            Some(0)
        );
        assert_eq!(class_id_with(&registry, handle), class);
        registry.destroy_effect(handle);
        assert_eq!(class_id_with(&registry, handle), 0);
    }
    assert_eq!(registry.new_effect(7), Some(0));
    assert_eq!(registry.new_effect(u32::MAX), Some(0));
}

#[test]
fn grid_dimensions_notify_attached_windows_after_storing_the_float() {
    let windows = Mutex::new(WindowRegistry::new());
    let (grid, _) = lock(&windows).create(GRID_CLASS).unwrap();
    let width = grid::GRID_DEFAULT_COLUMN_WIDTH_PROPERTY;
    let height = grid::GRID_DEFAULT_ROW_HEIGHT_PROPERTY;
    assert_eq!(
        float_property_with(&lock(&windows), grid, width),
        Some(100.0)
    );
    assert_eq!(
        float_property_with(&lock(&windows), grid, height),
        Some(20.0)
    );
    let sent = RefCell::new(Vec::new());
    {
        let mut registry = lock(&windows);
        let window = registry.windows.get_mut(&grid).unwrap();
        window.attached = true;
        window.events.insert(ATTACHED_FOLLOW_UP_MESSAGE);
    }
    assert!(set_float_with(
        &windows,
        &|event| {
            assert_eq!(
                float_property_with(&lock(&windows), grid, height),
                Some(27.5)
            );
            sent.borrow_mut().push(event);
        },
        grid,
        height,
        27.5
    ));
    assert_eq!(
        *sent.borrow(),
        [window_event(grid, ATTACHED_FOLLOW_UP_MESSAGE, -1)]
    );
    // An unrelated key is a native no-op. An actual rectangle descriptor
    // exists but cannot be initialized by this four-byte input.
    assert!(set_float_with(
        &windows,
        &|_| panic!("missing field notified"),
        grid,
        0x1234,
        1.0
    ));
    assert!(!lock(&windows).windows[&grid]
        .properties
        .contains_key(&0x1234));
    assert!(!set_float_with(
        &windows,
        &|_| {},
        grid,
        GRID_CLIP_GUTTER_PROPERTY,
        1.0
    ));
}

#[test]
fn invalidate_coalesces_attached_windows_and_skips_other_handles() {
    let (mut registry, window, effects) = window_with(&[FADE]);
    registry.invalidate(window);
    assert!(registry.effects.dirty.is_empty());
    registry.windows.get_mut(&window).unwrap().attached = true;
    for handle in [window, window, effects[0], u32::MAX] {
        registry.invalidate(handle);
    }
    assert_eq!(registry.effects.dirty, BTreeSet::from([window]));
    let windows = Mutex::new(registry);
    advance_with(
        &windows,
        &|_| panic!("redraw does not send script events"),
        Instant::now(),
    );
    assert!(lock(&windows).effects.dirty.is_empty());
}

#[test]
fn timing_keeps_both_delays_and_reverses_from_current_progress() {
    let mut fields = EffectFields::new(FADE).unwrap();
    fields.duration = 2.0;
    fields.delay = 0.5;
    fields.end_delay = 0.25;
    let mut run = Timeline::default();
    run.attach(&fields, false);
    assert!(run.trigger(&fields, true));
    assert_eq!(run.advance(&mut fields, 0.25), (None, false));
    assert_eq!(run.advance(&mut fields, 0.75), (Some(0.25), false));
    assert!(run.trigger(&fields, false));
    assert_eq!(run.advance(&mut fields, 0.5), (Some(0.0), false));
    assert_eq!(run.advance(&mut fields, 0.5), (None, true));
    assert!(run.trigger(&fields, true));
    assert_eq!(run.advance(&mut fields, 2.5), (Some(1.0), false));
    assert_eq!(run.advance(&mut fields, 0.25), (None, true));
}

#[test]
fn ease_and_repeat_are_evaluated_on_the_motion_interval() {
    let mut fields = EffectFields::new(FADE).unwrap();
    fields.duration = 1.0;
    fields.ease_in = 0.5;
    fields.ease_out = 0.5;
    fields.interpolation = 1;
    fields.repeat = true;
    let mut run = Timeline::default();
    run.attach(&fields, false);
    assert!(run.trigger(&fields, true));
    assert_eq!(run.advance(&mut fields, 0.25), (Some(0.125), false));
    assert_eq!(run.advance(&mut fields, 0.5), (Some(0.875), false));
    assert_eq!(run.advance(&mut fields, 0.25), (Some(1.0), false));
    assert_eq!(run.advance(&mut fields, 0.25), (Some(0.875), false));
    assert!(run.trigger(&fields, false));
    assert_eq!(run.advance(&mut fields, 1.0), (Some(0.0), true));
}

#[test]
fn fade_writes_alpha_and_delivers_completion_after_the_last_script_release() {
    use std::time::Duration;
    let (mut registry, window, handles) = window_with(&[FADE]);
    let handle = handles[0];
    let entry = registry.windows.get_mut(&window).unwrap();
    entry.attached = true;
    entry.events.insert(EFFECT_END);
    entry
        .properties
        .insert(SHADE_COLOR_PROPERTY, PropertyValue::Unsigned(0xff55_99bb));
    registry
        .effects
        .write(handle, EFFECT_TIME_PROPERTY, PropertyValue::Float(2.0));
    registry
        .effects
        .write(handle, 0x4f2b_0001, PropertyValue::Unsigned(12));
    let id = registry.effects.handles[&handle];
    registry.attach_effect(id, window);
    let begin = Instant::now();
    registry.command(id, Command::Trigger(true), begin);
    registry.destroy_effect(handle);
    let windows = Mutex::new(registry);
    let sent = RefCell::new(Vec::new());
    let sink = |event| {
        assert_eq!(
            uint32_field(&lock(&windows), window, SHADE_COLOR_PROPERTY),
            Some(0x0055_99bb)
        );
        sent.borrow_mut().push(event);
    };
    advance_with(&windows, &sink, begin + Duration::from_secs(1));
    assert_eq!(
        uint32_field(&lock(&windows), window, SHADE_COLOR_PROPERTY),
        Some(0x7f55_99bb)
    );
    assert!(sent.borrow().is_empty());
    advance_with(&windows, &sink, begin + Duration::from_secs(2));
    advance_with(&windows, &sink, begin + Duration::from_secs(3));
    assert_eq!(*sent.borrow(), [window_event(window, EFFECT_END, 0)]);
}

#[test]
fn a_controller_targets_only_matching_descendants_and_finishes_once() {
    use std::time::Duration;
    let (mut registry, root, handles) = window_with(&[CONTROLLER, GLIDE]);
    let (child, _) = registry.create(WINDOW_CLASS).unwrap();
    registry.insert_child(root, child).unwrap();
    registry.set_procedures(
        child,
        &[LayoutProc::new(Some(FADE)), LayoutProc::new(Some(INFLATE))],
    );
    let fade = effect_list_with(&mut registry, child, 3, 0, 0).unwrap() as u32;
    for handle in [handles[0], handles[1], fade] {
        registry
            .effects
            .write(handle, 0x4f2b_000a, PropertyValue::Unsigned(47));
        registry
            .effects
            .write(handle, 0x4f2b_0001, PropertyValue::Unsigned(12));
    }
    registry
        .windows
        .get_mut(&root)
        .unwrap()
        .events
        .insert(EFFECT_END);
    let controller = registry.effects.handles[&handles[0]];
    let windows = Mutex::new(registry);
    attach(&windows, &|_| {}, root);
    let now = Instant::now();
    lock(&windows).command(controller, Command::Trigger(true), now);
    assert_eq!(lock(&windows).effects.active.len(), 2);
    let sent = RefCell::new(Vec::new());
    advance_with(
        &windows,
        &|event| sent.borrow_mut().push(event),
        now + Duration::from_millis(16),
    );
    assert_eq!(*sent.borrow(), [window_event(root, EFFECT_END, 0)]);
    assert_eq!(
        uint32_field(&lock(&windows), child, SHADE_COLOR_PROPERTY),
        Some(0x00ff_ffff)
    );
}

#[test]
fn modulation_truncates_channel_increments_and_glow_reaches_the_last_standard_object() {
    assert_eq!(mixed_color([0xff00_00ff, 0x00ff_0000], 0.5), 0x807f_0080);
    let mut outer = DrawableObject::new(0xb03c_197f);
    outer.children = vec![
        Some(Box::new(DrawableObject::new(0xb03c_196f))),
        None,
        Some(Box::new(DrawableObject::new(0xb03c_196f))),
        Some(Box::new(DrawableObject::new(0xcf3c_4eae))),
    ];
    let glow = glow_object(&mut outer).unwrap();
    glow.glow = Some(0x1020_3040);
    assert_eq!(outer.children[0].as_ref().unwrap().glow, None);
    assert_eq!(outer.children[2].as_ref().unwrap().glow, Some(0x1020_3040));
}

#[test]
fn transforms_compose_in_procedure_order_about_the_actual_centre() {
    let (mut registry, window, handles) = window_with(&[GLIDE, INFLATE, ROTATE]);
    let entry = registry.windows.get_mut(&window).unwrap();
    entry.attached = true;
    entry.actual = Some([5.0, 20.0, 105.0, 60.0]);
    registry.set_vector2_float(handles[0], 0x4f2c_0000, [2.0, 3.0]);
    registry
        .effects
        .write(handles[1], 0x4f2c_0000, PropertyValue::Float(2.0));
    for (p, value) in [(0x4f2c_0101, 0.0), (0x4f2c_0102, 1.0), (0x4f2c_0103, 90.0)] {
        registry
            .effects
            .write(handles[2], p, PropertyValue::Float(value));
    }
    for handle in handles {
        let id = registry.effects.handles[&handle];
        registry.attach_effect(id, window);
        registry.command(id, Command::Reset(true), Instant::now());
    }
    let point = [51.0, 22.0];
    let screen = registry.window_to_screen(window, point).unwrap();
    assert!((screen[0] - 65.0).abs() < 0.0001);
    assert!((screen[1] - 34.0).abs() < 0.0001);
    let (ok, local) = registry.screen_to_window(window, screen).unwrap();
    assert!(ok);
    assert!((local[0] - point[0]).abs() < 0.0001);
    assert!((local[1] - point[1]).abs() < 0.0001);
}

/// Scripts hide and show a rotated window. That starts effects, but this
/// procedure has none to start.
#[test]
fn a_static_rotation_outlasts_a_change_of_visibility() {
    let mut registry = WindowRegistry::new();
    registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0.0, 0.0, 640.0, 480.0]);
    let (window, _) = registry.create(WINDOW_CLASS).unwrap();
    let rotation = [(0x4f2c_0101, "0"), (0x4f2c_0102, "1"), (0x4f2c_0103, "-90")]
        .iter()
        .fold(LayoutProc::new(Some(STATIC_ROTATE)), |rotation, field| {
            rotation.with_property(field.0, field.1)
        });
    registry.set_procedures(window, &[rotation]);
    let entry = registry.windows.get_mut(&window).unwrap();
    entry.properties.insert(
        AREA_PROPERTY,
        PropertyValue::Rect([88.0, -10.0, 115.0, 85.0]),
    );
    let windows = Mutex::new(registry);
    let events = |_: UiEvent| {};
    add_child(&windows, &events, MAIN_WINDOW, window);
    // The column falls to the right: its foot, the first step, is at the left.
    let top = || {
        let [x, y] = lock(&windows)
            .window_to_screen(window, [13.5, 0.0])
            .unwrap();
        (x.round(), y.round())
    };
    assert_eq!(top(), (149.0, 38.0));
    for visible in [false, true] {
        grid::change_flag(&windows, &events, window, 1, visible);
        advance_with(&windows, &events, Instant::now());
        assert_eq!(top(), (149.0, 38.0), "visible {visible}");
    }
}

#[test]
fn rotate_about_y_uses_depth_to_project_the_inverse_onto_the_window() {
    let (mut registry, window, handles) = window_with(&[ROTATE]);
    let entry = registry.windows.get_mut(&window).unwrap();
    entry.attached = true;
    entry.actual = Some([0.0, 0.0, 100.0, 40.0]);
    let id = registry.effects.handles[&handles[0]];
    registry.attach_effect(id, window);
    registry.command(id, Command::Reset(true), Instant::now());
    let screen = registry.window_to_screen(window, [60.0, 30.0]).unwrap();
    assert!((screen[0] - 57.071_068).abs() < 0.0001);
    let (_, point) = registry.screen_to_window(window, screen).unwrap();
    assert!((point[0] - 60.0).abs() < 0.0001);
    assert_eq!(point[1], 30.0);
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR containing the installed UI package"]
fn installed_ui_layouts_preserve_effect_classes() -> Result<()> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let file = std::path::Path::new(&game).join("Game/Bin/UI/UI.package");
    let scratch = tempfile::tempdir()?;
    let vfs = oh_vfs::Vfs::with_cache(
        vec![oh_vfs::Source::new(file, 0)],
        &scratch.path().join("index"),
    )?;
    let mut parsed = BTreeMap::<u32, usize>::new();
    let mut declared = BTreeMap::<u32, usize>::new();
    for resource in vfs.iter_type(LAYOUT_TYPE) {
        let bytes = vfs.read(&resource)?;
        let mut reader = Reader::from_reader(bytes.as_ref());
        loop {
            match reader.read_event()? {
                Event::Start(tag) | Event::Empty(tag) if tag.name().as_ref() == b"object" => {
                    if let Some(class) = attribute(&tag, b"clsid")?.as_deref().and_then(number) {
                        if EffectFields::new(class).is_some() {
                            *declared.entry(class).or_default() += 1;
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        let graph = parse_layout(&bytes).with_context(|| format!("layout {:?}", resource.tgi()))?;
        for step in graph.steps {
            if let LayoutStep::Procedures { procs, .. } = step {
                for proc in procs {
                    if let LayoutProc::Effect(fields) = proc {
                        *parsed.entry(fields.class).or_default() += 1;
                    }
                }
            }
        }
    }
    eprintln!("effects parsed per class {parsed:?}");
    assert!(!declared.is_empty());
    assert_eq!(parsed, declared);
    Ok(())
}

#[test]
#[allow(unsafe_code)]
fn native_vector_access_obeys_the_script_buffer_lifetime() {
    let handle = new_effect(1);
    assert_eq!(class_id(handle), GLIDE);
    assert!(set_float_property(handle, EFFECT_TIME_PROPERTY, 0.5));
    assert_eq!(float_property(handle, EFFECT_TIME_PROPERTY), Some(0.5));
    let property = 0x4f2c_0000;
    let input = [2.0_f32, -7.5];
    let mut output = [0xa5_u8; 10];
    let ptr = output[1..9].as_mut_ptr().cast();
    // Both pointers remain valid for two floats. The output can be unaligned.
    unsafe {
        assert!(set_vector2_float_from(
            handle,
            property,
            input.as_ptr().cast()
        ));
        assert!(set_vector2_float_from(handle, property, std::ptr::null()));
        assert!(vector2_float_into(handle, property, ptr));
        assert_eq!(read_point(ptr), input);
    }
    assert_eq!((output[0], output[9]), (0xa5, 0xa5));
    trigger_effect(handle, false);
    reset_effect(handle, true);
    destroy_effect(handle);
    assert_eq!(class_id(handle), 0);
    output.fill(0xa5);
    unsafe {
        assert!(vector2_float_into(handle, property, ptr));
    }
    assert_eq!(output, [0xa5; 10]);
}

#[test]
fn procedure_fields_accept_the_layout_boolean_spelling() {
    let mut fields = EffectFields::new(FADE).unwrap();
    for (flag, expected) in [
        ("True", true),
        ("False", false),
        ("true", true),
        ("false", false),
    ] {
        fields.parse(0x4f2b_0006, flag).unwrap();
        assert_eq!(fields.repeat, expected);
    }
    assert_eq!(fields.parse(0x4f2b_0006, "non-boolean"), None);
}

#[test]
fn grow_reads_named_sides_and_keeps_the_requested_area() -> Result<()> {
    let graph = parse_layout(
        br#"<graph class="Layout" type="Layout">
        <object cls="Window" clsid="0x4ec1b8d8" id="1">
            <prop propid="0xeec1b00c" type="object" count="1">
                <object cls="Grow" clsid="0x03ec1bf4">
                    <prop propid="0x2a6d0000" type="struct">
                        <struct cls="Borders">
                            <prop propid="3" type="float" value="7" />
                            <prop propid="1" type="float" value="2" />
                            <prop propid="4" type="float" value="13" />
                            <prop propid="2" type="float" value="5" />
                        </struct>
                    </prop>
                </object>
            </prop>
        </object>
    </graph>"#,
    )?;
    let procs = graph
        .steps
        .into_iter()
        .find_map(|step| match step {
            LayoutStep::Procedures { procs, .. } => Some(procs),
            _ => None,
        })
        .unwrap();
    let (mut registry, window, _) = window_with(&[]);
    registry.set_procedures(window, &procs);
    let parent = registry.windows.get_mut(&MAIN_WINDOW).unwrap();
    parent.actual = Some([0.0, 0.0, 600.0, 400.0]);
    registry.insert_child(MAIN_WINDOW, window).unwrap();
    let requested = [10.0, 10.0, 40.0, 40.0];
    let entry = registry.windows.get_mut(&window).unwrap();
    entry.attached = true;
    entry
        .properties
        .insert(AREA_PROPERTY, PropertyValue::Rect(requested));
    let id = entry.effect_ids().next().unwrap();
    registry.attach_effect(id, window);
    assert!(registry.effects.changes.resize.is_empty());
    registry.command(id, Command::Reset(true), Instant::now());
    assert!(registry.effects.changes.resize.remove(&window));
    registry.command(id, Command::Reset(true), Instant::now());
    assert!(registry.effects.changes.resize.is_empty());
    assert_eq!(registry.placed(window), Some([8.0, 5.0, 47.0, 53.0]));
    assert_eq!(registry.requested(window), Some(requested));
    Ok(())
}

#[test]
fn attachment_in_a_hold_keeps_the_windows_existing_shade() {
    let (mut registry, window, handles) = window_with(&[FADE]);
    let id = registry.effects.handles[&handles[0]];
    let fields = &mut registry.effects.objects.get_mut(&id).unwrap().fields;
    fields.duration = 1.0;
    fields.delay = 0.5;
    fields.end_delay = 0.25;
    fields.trigger = 12;
    let entry = registry.windows.get_mut(&window).unwrap();
    entry.attached = true;
    entry
        .properties
        .insert(SHADE_COLOR_PROPERTY, PropertyValue::Unsigned(0x1357_9bdf));
    registry.attach_effect(id, window);
    assert_eq!(
        uint32_field(&registry, window, SHADE_COLOR_PROPERTY),
        Some(0x1357_9bdf)
    );
    assert!(registry.effects.dirty.is_empty());
    registry.command(id, Command::Reset(true), Instant::now());
    assert_eq!(
        uint32_field(&registry, window, SHADE_COLOR_PROPERTY),
        Some(0x0057_9bdf)
    );
}

#[test]
fn an_explicit_reset_retires_the_running_timer_without_an_end_event() {
    let (mut registry, window, handles) = window_with(&[FADE]);
    let id = registry.effects.handles[&handles[0]];
    let fields = &mut registry.effects.objects.get_mut(&id).unwrap().fields;
    fields.duration = 1.0;
    fields.trigger = 12;
    registry.attach_effect(id, window);
    let now = Instant::now();
    registry.command(id, Command::Trigger(true), now);
    registry.command(id, Command::Reset(false), now);
    assert!(registry.effect_notifications().is_empty());
    assert!(registry.effects.active.is_empty());
}
