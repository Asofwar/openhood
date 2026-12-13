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
            result = Some(layer.begin_frame(ui, rect));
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
            result = Some(hud.begin_frame(ui, rect));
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
