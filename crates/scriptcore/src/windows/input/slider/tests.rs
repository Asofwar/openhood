use super::*;
use anyhow::{Context, Result};
use std::cell::RefCell;

const HORIZONTAL: u32 = 1;
const VERTICAL: u32 = 2;

/// A slider at (100, 50) without images. Its thumb is as long as the slider
/// is broad: 20 units.
fn slider(size: [f32; 2], orientation: u32, limits: [i32; 2]) -> (Mutex<WindowRegistry>, u32) {
    let mut r = WindowRegistry::new();
    r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 400., 300.]);
    let (parent, _) = r.create(WINDOW_CLASS).unwrap();
    r.insert_child(MAIN_WINDOW, parent).unwrap();
    let (handle, _) = r.create(uint32::SLIDER).unwrap();
    r.insert_child(parent, handle).unwrap();
    let panel = r.windows.get_mut(&parent).unwrap();
    panel.attached = true;
    panel.actual = Some([0., 0., 400., 300.]);
    panel.events.insert(CHANGED);
    let w = r.windows.get_mut(&handle).unwrap();
    w.attached = true;
    w.id = 77;
    w.actual = Some([100., 50., 100. + size[0], 50. + size[1]]);
    w.properties.extend([
        (
            DRAWABLE_PROPERTY,
            PropertyValue::Drawable(Box::new(DrawableObject::new(0xef03_4604))),
        ),
        (MIN, PropertyValue::Signed(limits[0])),
        (MAX, PropertyValue::Signed(limits[1])),
        (ORIENTATION, PropertyValue::Unsigned(orientation)),
    ]);
    (Mutex::new(r), handle)
}

fn at(kind: u32, x: f32, y: f32) -> UiMouseV1 {
    UiMouseV1 {
        kind,
        position: [x / 400., y / 300.],
        key: if matches!(kind, DOWN | UP) { 1000 } else { 0 },
        modifiers: 0,
    }
}

fn value(windows: &Mutex<WindowRegistry>, handle: u32) -> i32 {
    lock(windows).windows[&handle].word_or(VALUE, 0) as i32
}

/// Send the input and return (recipient, control id, old, new) per change.
fn play(windows: &Mutex<WindowRegistry>, inputs: &[UiMouseV1]) -> Vec<(u32, i32, i32, i32)> {
    let events = RefCell::new(Vec::new());
    let callback = |e: UiEvent| {
        if e.kind == CHANGED {
            events
                .borrow_mut()
                .push((e.window, e.argument, e.second, e.third));
        }
        0
    };
    let router = Router {
        windows,
        callback: &callback,
    };
    for &input in inputs {
        router.pointer(input);
    }
    events.into_inner()
}

fn parent(windows: &Mutex<WindowRegistry>, handle: u32) -> u32 {
    lock(windows).windows[&handle].parent.unwrap()
}

#[test]
fn a_press_on_the_track_jumps_once_and_does_not_drag() {
    let (windows, handle) = slider([120., 20.], HORIZONTAL, [0, 100]);
    let changes = play(
        &windows,
        &[at(DOWN, 160., 60.), at(MOVE, 200., 60.), at(UP, 200., 60.)],
    );
    assert_eq!(changes, [(parent(&windows, handle), 77, 0, 50)]);
    assert_eq!(value(&windows, handle), 50);
}

#[test]
fn a_dragged_thumb_reports_every_new_value_outside_the_slider_too() {
    let (windows, handle) = slider([120., 20.], HORIZONTAL, [-50, 50]);
    lock(&windows)
        .windows
        .get_mut(&handle)
        .unwrap()
        .properties
        .insert(COMMAND, PropertyValue::Unsigned(9));
    let panel = parent(&windows, handle);
    // The thumb covers 50..70 of the slider at value 0.
    let changes = play(
        &windows,
        &[
            at(DOWN, 155., 60.),
            at(MOVE, 170., 60.),
            at(MOVE, 170.2, 60.),
            at(MOVE, 390., 250.),
            at(UP, 390., 250.),
            at(MOVE, 160., 60.),
        ],
    );
    assert_eq!(changes, [(panel, 9, 0, 10), (panel, 9, 10, 50)]);
    assert_eq!(value(&windows, handle), 50);
}

#[test]
fn a_vertical_slider_has_its_maximum_at_the_top_and_rounds_to_the_nearest_step() {
    let (windows, handle) = slider([20., 120.], VERTICAL, [0, 10]);
    let panel = parent(&windows, handle);
    let changes = play(
        &windows,
        &[
            at(DOWN, 110., 60.),
            at(UP, 110., 60.),
            at(DOWN, 110., 94.),
            at(UP, 110., 94.),
        ],
    );
    // 34 of 100 units is 3.4 steps below the maximum.
    assert_eq!(changes, [(panel, 77, 0, 10), (panel, 77, 10, 7)]);
}

#[test]
fn a_disabled_slider_keeps_its_value() {
    let (windows, handle) = slider([120., 20.], HORIZONTAL, [0, 100]);
    lock(&windows).windows.get_mut(&handle).unwrap().flags &= !2;
    assert_eq!(play(&windows, &[at(DOWN, 160., 60.)]), []);
    assert_eq!(value(&windows, handle), 0);
}

#[test]
fn a_value_stored_by_a_script_outside_the_limits_is_reported_limited() {
    let (windows, handle) = slider([120., 20.], HORIZONTAL, [0, 100]);
    lock(&windows)
        .windows
        .get_mut(&handle)
        .unwrap()
        .properties
        .insert(VALUE, PropertyValue::Signed(900));
    let changes = play(&windows, &[at(DOWN, 160., 60.)]);
    assert_eq!(changes, [(parent(&windows, handle), 77, 100, 50)]);
}

#[test]
fn only_the_component_under_the_pointer_is_highlighted() {
    let (windows, handle) = slider([120., 20.], HORIZONTAL, [0, 100]);
    let parts = |input: &[UiMouseV1]| {
        play(&windows, input);
        let parts = lock(&windows).windows[&handle].slider;
        [parts.state(0), parts.state(THUMB), parts.state(TRACK)]
    };
    assert_eq!(parts(&[at(MOVE, 105., 60.)]), [0, 2, 0]);
    assert_eq!(parts(&[at(DOWN, 105., 60.)]), [0, 3, 0]);
    assert_eq!(parts(&[at(UP, 105., 60.)]), [0, 2, 0]);
    assert_eq!(parts(&[at(MOVE, 180., 60.)]), [0, 0, 2]);
    assert_eq!(parts(&[at(MOVE, 300., 200.)]), [0, 0, 0]);
}

#[test]
fn a_script_that_moves_the_slider_during_the_change_keeps_its_value() {
    let (windows, handle) = slider([120., 20.], HORIZONTAL, [0, 100]);
    let callback = |e: UiEvent| {
        if e.kind == CHANGED {
            lock(&windows)
                .windows
                .get_mut(&handle)
                .unwrap()
                .properties
                .insert(VALUE, PropertyValue::Signed(25));
        }
        0
    };
    let router = Router {
        windows: &windows,
        callback: &callback,
    };
    router.pointer(at(DOWN, 160., 60.));
    assert_eq!(value(&windows, handle), 25);
}

#[test]
fn a_script_can_move_a_slider_by_its_area() {
    let (windows, handle) = slider([120., 20.], HORIZONTAL, [0, 100]);
    let area = [10., 20., 130., 40.];
    assert!(store_area(&windows, &|_| {}, handle, area));
    assert_eq!(lock(&windows).windows[&handle].actual, Some(area));
}

/// The layouts of Create a Sim that hold a slider, with their slider count.
const CREATE_A_SIM: &[(&str, usize)] = &[
    ("CABBasicsSheet", 1),
    ("CAPCCMAdvanced", 6),
    ("CAPCharacter", 1),
    ("CAPFBDAdvanced", 1),
    ("CAPFurBlendItem", 1),
    ("CAPSnout", 1),
    ("CASBasics", 5),
    ("CASBodySlider", 1),
    ("CASCharacter", 1),
    ("CASClickOnSim", 3),
    ("CASEyebrows", 1),
    ("CASMakeup", 1),
    ("CASPlasticSurgeryBody", 4),
    ("CASTattoo", 2),
];

#[test]
#[ignore = "requires the installed UI package"]
fn installed_create_a_sim_sliders_answer_the_pointer() -> Result<()> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let ui = std::path::Path::new(&game).join("Game/Bin/UI/UI.package");
    let package = oh_dbpf::Package::open(ui)?;
    for &(name, count) in CREATE_A_SIM {
        let instance = crate::clip_ids::name_hash(name.as_bytes());
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi.type_id == LAYOUT_TYPE && e.tgi.instance == instance)
            .context(name)?;
        let graph = parse_layout(&package.read(entry)?)?;
        let windows = Mutex::new(WindowRegistry::new());
        build_layout(&windows, &|_| {}, &graph, Some(MAIN_WINDOW)).context(name)?;
        let sliders: Vec<u32> = {
            let r = lock(&windows);
            r.windows
                .iter()
                .filter(|(_, w)| family(w) == Family::Slider)
                .map(|(&handle, _)| handle)
                .collect()
        };
        assert_eq!(sliders.len(), count, "{name}");
        for handle in sliders {
            let vertical = {
                let mut r = lock(&windows);
                let w = r.windows.get_mut(&handle).unwrap();
                w.actual = Some([0., 0., 200., 200.]);
                w.flags |= 2;
                w.events.insert(CHANGED);
                assert!(w.properties.contains_key(&DRAWABLE_PROPERTY), "{name}");
                w.properties.extend([
                    (MIN, PropertyValue::Signed(-256)),
                    (MAX, PropertyValue::Signed(256)),
                    (VALUE, PropertyValue::Signed(-256)),
                ]);
                w.word_or(ORIENTATION, 2) != 1
            };
            let events = RefCell::new(Vec::new());
            let callback = |e: UiEvent| {
                events.borrow_mut().push((e.kind, e.second, e.third));
                0
            };
            let router = Router {
                windows: &windows,
                callback: &callback,
            };
            let far = if vertical { [100., 1.] } else { [199., 100.] };
            assert!(router.slider_control(UiEvent {
                area: [far[0], far[1], 0., 0.],
                ..window_event(handle, DOWN, 1000)
            }));
            assert_eq!(events.take(), [(CHANGED, -256, 256)], "{name}");
        }
    }
    Ok(())
}
