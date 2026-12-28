use super::*;
use crate::saved_scene::hud::Source;
use std::cell::RefCell;

thread_local! {
    static PACKETS:RefCell<Vec<UiMouseV1>>=const{ RefCell::new(Vec::new()) };
}
extern "C" fn record(packet: UiMouseV1) -> i32 {
    PACKETS.with(|packets| packets.borrow_mut().push(packet));
    if packet.kind == UiMouseV1::DOWN && packet.position[0] < 0.5 {
        2
    } else {
        1
    }
}

fn layer(interactive: bool) -> Layer {
    Layer::for_window(
        Source {
            queue_mouse: Some(record),
            ..Source::empty_fixture()
        },
        interactive,
    )
}

fn submit(layer: &mut Layer, events: Vec<egui::Event>) -> Result<bool> {
    let mut result = None;
    let rect = Rect::from_min_size(egui::pos2(50., 20.), egui::vec2(200., 100.));
    let mut output = egui::Context::default().run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| {
            result = Some(layer.begin_frame(ui, rect, crate::saved_scene::hud::resize_directly));
        },
    );
    output.textures_delta.clear();
    result.unwrap()
}

fn press(button: egui::PointerButton, pressed: bool, x: f32) -> egui::Event {
    egui::Event::PointerButton {
        pos: egui::pos2(x, 90.),
        button,
        pressed,
        modifiers: egui::Modifiers::CTRL,
    }
}

#[test]
fn command_keys_follow_modifiers_and_repeat_is_ignored() -> Result<()> {
    thread_local! {
        static KEYS: RefCell<Vec<(i32, i32, u8)>> = const { RefCell::new(Vec::new()) };
    }
    extern "C" fn send(key: i32, modifiers: i32, pressed: u8) -> i32 {
        KEYS.with(|keys| keys.borrow_mut().push((key, modifiers, pressed)));
        1
    }
    let mut layer = layer(true);
    layer.source.queue_key = Some(send);
    let edge = |pressed, repeat| egui::Event::Key {
        key: egui::Key::A,
        physical_key: Some(egui::Key::Q),
        pressed,
        repeat,
        modifiers: egui::Modifiers::SHIFT,
    };
    submit(
        &mut layer,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            edge(true, false),
            edge(true, true),
            edge(false, false),
            egui::Event::WindowFocused(false),
        ],
    )?;
    assert_eq!(
        KEYS.with(|keys| keys.take()),
        [(16, 1, 1), (81, 1, 1), (81, 1, 0), (0, 0, 0)]
    );
    PACKETS.with(|packets| packets.take());
    Ok(())
}

#[test]
fn a_reserved_command_does_not_reach_manual_camera_controls() -> Result<()> {
    extern "C" fn reserve(_: i32, _: i32, _: u8) -> i32 {
        2
    }
    let mut layer = layer(true);
    layer.source.queue_key = Some(reserve);
    let key = egui::Key::PageUp;
    let mut result = None;
    let mut output = egui::Context::default().run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| {
            result = Some(layer.begin_frame(
                ui,
                ui.max_rect(),
                crate::saved_scene::hud::resize_directly,
            ));
            assert!(!ui.input(|i| i.key_pressed(key)));
        },
    );
    output.textures_delta.clear();
    result.unwrap()?;
    Ok(())
}

#[test]
fn cursor_request_targets_only_the_active_client_and_is_consumed_once() -> Result<()> {
    thread_local! {
        static TARGET: std::cell::Cell<Option<[i32; 2]>> = const { std::cell::Cell::new(None) };
    }
    unsafe extern "C" fn take(out: *mut [i32; 2]) -> i32 {
        let Some(target) = TARGET.take() else {
            return 0;
        };
        // SAFETY: the HUD supplies a writable coordinate pair.
        unsafe { out.write(target) };
        1
    }
    let source = || Source {
        take_cursor: Some(take),
        ..Source::empty_fixture()
    };
    assert!(Layer::for_window(source(), false)
        .source
        .take_cursor
        .is_none());
    let mut hud = Layer::for_window(source(), true);
    let rect = Rect::from_min_size(egui::pos2(50., 20.), egui::vec2(200., 100.));
    let mut render = |focused| -> Result<Vec<egui::Pos2>> {
        let mut input = egui::RawInput {
            focused,
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(1.25);
        let mut result = None;
        let mut output = egui::Context::default().run_ui(input, |ui| {
            result = Some(hud.paint(ui, rect));
        });
        output.textures_delta.clear();
        result.unwrap()?;
        Ok(output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                egui::ViewportCommand::CursorPosition(pos) => Some(*pos),
                _ => None,
            })
            .collect())
    };
    TARGET.set(Some([125, 75]));
    assert_eq!(render(true)?, [egui::pos2(150., 80.)]);
    assert!(render(true)?.is_empty());
    TARGET.set(Some([100, 100]));
    assert!(render(false)?.is_empty());
    assert!(render(true)?.is_empty());
    for outside in [[-1, 20], [0, -1], [250, 60], [60, 125]] {
        TARGET.set(Some(outside));
        assert!(render(true)?.is_empty());
    }
    Ok(())
}

#[test]
fn fullscreen_uses_game_resolution_for_layout_and_scales_cursor_to_monitor() -> Result<()> {
    use oh_scriptcore::ui_frame::UiControlV1;
    thread_local! {
        static SIZE:std::cell::Cell<[u32;2]>=const{std::cell::Cell::new([0;2])};
    }
    extern "system" fn resize(width: u32, height: u32) {
        SIZE.set([width, height]);
    }
    extern "system" fn take() -> UiControlV1 {
        UiControlV1 {
            width: 800,
            height: 600,
            fullscreen: 1,
            ..Default::default()
        }
    }
    unsafe extern "C" fn cursor(point: *mut [i32; 2]) -> i32 {
        // SAFETY: the HUD lends writable storage for one request.
        unsafe { point.write([400, 300]) };
        1
    }
    let mut hud = Layer::for_window(
        Source {
            resize,
            control: Some(take),
            take_cursor: Some(cursor),
            ..Source::empty_fixture()
        },
        true,
    );
    let mut input = egui::RawInput {
        focused: true,
        ..Default::default()
    };
    let view = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    view.fullscreen = Some(true);
    view.native_pixels_per_point = Some(2.);
    let rect = Rect::from_min_size(egui::pos2(30., 20.), egui::vec2(960., 540.));
    let mut frame = None;
    let mut output = egui::Context::default().run_ui(input, |ui| {
        assert!(!hud.apply_control(ui));
        frame = Some(hud.begin_frame(ui, rect, crate::saved_scene::hud::resize_directly));
        hud.apply_cursor_request(ui, rect);
    });
    output.textures_delta.clear();
    frame.unwrap()?;
    assert_eq!(SIZE.get(), [800, 600]);
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|cmd| matches!(cmd, egui::ViewportCommand::CursorPosition(point) if *point == egui::pos2(510., 290.))),
        "commands: {:?}",
        output.viewport_output[&egui::ViewportId::ROOT].commands
    );
    Ok(())
}

#[test]
fn resize_precedes_hit_testing_in_the_same_pixels_as_the_painted_control() -> Result<()> {
    thread_local! {
        static CLIENT: std::cell::Cell<[u32; 2]> = const { std::cell::Cell::new([0; 2]) };
        static CONTACT: std::cell::Cell<[f32; 2]> = const { std::cell::Cell::new([0.; 2]) };
    }
    extern "system" fn resize(width: u32, height: u32) {
        CLIENT.set([width, height]);
    }
    extern "C" fn mouse(packet: UiMouseV1) -> i32 {
        let size = CLIENT.get();
        CONTACT.set(std::array::from_fn(|i| size[i] as f32 * packet.position[i]));
        2
    }
    let mut hud = Layer::new(Source {
        resize,
        queue_mouse: Some(mouse),
        ..Source::empty_fixture()
    });
    for (width, height, dpi) in [(1024., 768., 1.), (1600., 900., 1.25), (1280., 720., 2.)] {
        let rect = Rect::from_min_size(egui::pos2(50., 20.), egui::vec2(width, height) / dpi);
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(dpi);
        input
            .events
            .push(press(egui::PointerButton::Primary, true, 100.));
        let mut result = None;
        let mut output = egui::Context::default().run_ui(input, |ui| {
            result = Some(hud.begin_frame(ui, rect, crate::saved_scene::hud::resize_directly));
        });
        output.textures_delta.clear();
        assert!(result.unwrap()?);
        let root = CLIENT.get().map(|d| d as f32);
        assert_eq!(root, [width, height]);
        let [x, y] = CONTACT.get();
        let plane = crate::saved_scene::hud::Plane::new(
            rect,
            root,
            [
                [x - 28., y - 28.],
                [x + 28., y - 28.],
                [x + 28., y + 28.],
                [x - 28., y + 28.],
            ],
            [56., 56.],
            [0., 0., width, height],
            [0., 0., 56., 56.],
        )?
        .unwrap();
        let bounds = Rect::from_min_max(
            plane.point(plane.bounds().min),
            plane.point(plane.bounds().max),
        );
        assert!((bounds.center() - egui::pos2(100., 90.)).length() < 0.001);
        assert!((bounds.size() * dpi - egui::vec2(56., 56.)).length() < 0.001);
    }
    Ok(())
}

#[test]
fn wheel_steps_round_trip_the_full_signed_input_range() {
    for raw in i16::MIN..=i16::MAX {
        let lines = f32::from(raw) / 120.;
        assert_eq!(wheel_delta(lines), (raw != 0).then_some(i32::from(raw)));
    }
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 300., -300.] {
        assert!(wheel_delta(invalid).is_none());
    }
}

#[test]
fn wheel_uses_the_position_at_the_event_and_preserves_signed_partial_steps() -> Result<()> {
    use egui::MouseWheelUnit::{Line, Point};
    let wheel = |unit, x, y| egui::Event::MouseWheel {
        unit,
        delta: egui::vec2(x, y),
        modifiers: egui::Modifiers::SHIFT,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    let mut hud = layer(true);
    let _ = PACKETS.take();
    assert!(!submit(
        &mut hud,
        vec![
            wheel(Line, 0., 1.),
            press(egui::PointerButton::Secondary, true, 200.),
        ]
    )?);
    assert!(!submit(
        &mut hud,
        vec![
            wheel(Line, 0., -0.5),
            wheel(Line, 1., 0.),
            wheel(Point, 0., 12.),
            egui::Event::PointerMoved(egui::pos2(100., 90.)),
            wheel(Line, 0., 2.),
            egui::Event::PointerGone,
            wheel(Line, 0., 1.),
        ]
    )?);
    let events = PACKETS.take();
    assert_eq!(
        events.iter().map(|e| (e.kind, e.key)).collect::<Vec<_>>(),
        [(6, 1002), (9, -60), (8, 0), (9, 240), (0, 0)]
    );
    assert_eq!(events[1].position, [0.75, 0.7]);
    assert_eq!(events[1].modifiers, 33);
    assert_eq!(events[3].position, [0.25, 0.7]);
    Ok(())
}

#[test]
fn raw_edges_keep_order_modifiers_and_capture_outside_the_viewport() -> Result<()> {
    use egui::PointerButton::{Primary, Secondary};
    let mut layer = layer(true);
    let _ = PACKETS.take();
    assert!(submit(
        &mut layer,
        vec![press(Primary, true, 100.), press(Secondary, true, 100.)]
    )?);
    assert!(submit(
        &mut layer,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            egui::Event::PointerMoved(egui::pos2(350., 100.)),
            press(Secondary, false, 350.),
            press(Primary, false, 350.)
        ]
    )?);
    assert!(!submit(&mut layer, Vec::new())?);
    let events = PACKETS.take();
    assert_eq!(
        events
            .iter()
            .map(|e| (e.kind, e.key, e.modifiers))
            .collect::<Vec<_>>(),
        [
            (6, 1000, 10),
            (6, 1002, 42),
            (8, 0, 41),
            (7, 1002, 10),
            (7, 1000, 2)
        ]
    );
    assert_eq!(events[0].position, [0.25, 0.7]);
    assert_eq!(events[4].position, [1.5, 0.7]);
    Ok(())
}

#[test]
fn focus_loss_cancels_without_inventing_a_release_and_profiles_never_submit() -> Result<()> {
    let mut hud = layer(true);
    let down = press(egui::PointerButton::Middle, true, 100.);
    let _ = PACKETS.take();
    assert!(submit(
        &mut hud,
        vec![down.clone(), egui::Event::WindowFocused(false)]
    )?);
    assert!(!submit(&mut hud, Vec::new())?);
    assert!(!submit(&mut layer(false), vec![down])?);
    assert_eq!(
        PACKETS
            .take()
            .iter()
            .map(|e| (e.kind, e.key))
            .collect::<Vec<_>>(),
        [(6, 1001), (0, 0)]
    );
    Ok(())
}

#[test]
fn a_scene_drag_does_not_turn_into_a_hud_drag_at_the_edge() -> Result<()> {
    let mut hud = layer(true);
    let _ = PACKETS.take();
    assert!(!submit(
        &mut hud,
        vec![press(egui::PointerButton::Secondary, true, 200.)]
    )?);
    assert!(!submit(
        &mut hud,
        vec![egui::Event::PointerMoved(egui::pos2(100., 90.))]
    )?);
    assert!(!submit(
        &mut hud,
        vec![press(egui::PointerButton::Secondary, false, 100.)]
    )?);
    assert_eq!(PACKETS.take().len(), 3);
    Ok(())
}

#[test]
fn a_press_after_a_resize_during_a_step_waits_for_the_resize() -> Result<()> {
    thread_local! {
        static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
    extern "system" fn resize(width: u32, height: u32) {
        LOG.with(|log| log.borrow_mut().push(format!("resize {width}x{height}")));
    }
    extern "C" fn mouse(packet: UiMouseV1) -> i32 {
        LOG.with(|log| log.borrow_mut().push(format!("mouse {}", packet.kind)));
        1
    }
    let mut hud = Layer::new(Source {
        resize,
        queue_mouse: Some(mouse),
        ..Source::empty_fixture()
    });
    let ctx = egui::Context::default();
    let mut frame = |size: f32, events: Vec<egui::Event>, boundary: bool| -> Result<bool> {
        let rect = Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(size, size / 2.));
        let mut result = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                result = Some(if boundary {
                    hud.begin_frame(ui, rect, crate::saved_scene::hud::resize_directly)
                } else {
                    hud.queue_input_during_step(ui, rect)
                });
            },
        );
        output.textures_delta.clear();
        result.unwrap()
    };
    let click = || vec![press(egui::PointerButton::Primary, true, 10.)];
    let take = || LOG.with(|log| log.take());
    frame(400., Vec::new(), true)?;
    assert_eq!(take(), ["resize 400x200"]);
    // Same size during the step: the press is queued at once.
    frame(400., click(), false)?;
    assert_eq!(take(), [format!("mouse {}", UiMouseV1::DOWN)]);
    // The window grew during the step: nothing reaches the old layout.
    frame(600., click(), false)?;
    frame(600., Vec::new(), false)?;
    assert!(take().is_empty());
    frame(600., Vec::new(), true)?;
    assert_eq!(
        take(),
        [
            "resize 600x300".to_owned(),
            format!("mouse {}", UiMouseV1::DOWN)
        ]
    );
    // After the resize, input during a step flows directly again.
    frame(600., click(), false)?;
    assert_eq!(take(), [format!("mouse {}", UiMouseV1::DOWN)]);
    Ok(())
}

/// Typed text follows the key that made it, and only a field that has the
/// keyboard hears a held key again.
#[test]
fn text_and_held_keys_reach_a_field_in_order() -> Result<()> {
    thread_local! {
        static SENT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
    extern "C" fn key(code: i32, _: i32, state: u8) -> i32 {
        SENT.with_borrow_mut(|sent| sent.push(format!("{code}:{state}")));
        2
    }
    unsafe extern "C" fn text(text: *const u8, len: usize, paste: u8) -> i32 {
        // SAFETY: the layer passes the bytes of a live string.
        let bytes = unsafe { std::slice::from_raw_parts(text, len) };
        let text = std::str::from_utf8(bytes).unwrap();
        SENT.with_borrow_mut(|sent| sent.push(format!("{text}:{paste}")));
        2
    }
    let mut layer = layer(true);
    layer.source.queue_key = Some(key);
    layer.source.queue_text = Some(text);
    let press = |repeat| egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: egui::Modifiers::NONE,
    };
    submit(
        &mut layer,
        vec![
            press(false),
            egui::Event::Text("\u{444}".into()),
            press(true),
            egui::Event::Paste("Goth".into()),
        ],
    )?;
    assert_eq!(SENT.take(), ["65:1", "\u{444}:0", "65:2", "Goth:1"]);
    Ok(())
}

/// The host asks for the selected text and holds the clipboard.
#[test]
fn a_copy_and_a_cut_ask_for_the_selected_text() -> Result<()> {
    thread_local! {
        static SENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }
    unsafe extern "C" fn copy(cut: u8, out: *mut u8, len: usize) -> usize {
        SENT.with_borrow_mut(|sent| sent.push(cut));
        assert!(len >= 4);
        // SAFETY: the layer lends `len` bytes.
        unsafe { std::ptr::copy_nonoverlapping(b"Goth".as_ptr(), out, 4) };
        4
    }
    let mut layer = layer(true);
    layer.source.copy_text = Some(copy);
    submit(&mut layer, vec![egui::Event::Copy, egui::Event::Cut])?;
    assert_eq!(SENT.take(), [0, 1]);
    Ok(())
}
