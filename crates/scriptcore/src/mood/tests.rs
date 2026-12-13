use super::*;

#[derive(Default)]
pub(super) struct Receiver {
    pub(super) reports: std::sync::Arc<std::sync::Mutex<Vec<[u8; 5]>>>,
    offline: bool,
    arrived: bool,
}

impl Devices for Receiver {
    fn refresh(&mut self) -> bool {
        if std::mem::take(&mut self.arrived) {
            self.offline = false;
            true
        } else {
            false
        }
    }
    fn send(&mut self, report: [u8; 5]) {
        if !self.offline {
            self.reports.lock().unwrap().push(report);
        }
    }
}

#[test]
fn channel_dominance_is_strict_and_blue_has_priority() {
    let report = |rgb| Lamp::from_mood(rgb, 0).report();
    let mixed = [0x91, 128, 3, 0xb8, 0];
    let bright_green = [0x91, 255, 2, 0xb8, 0];
    assert_eq!(report([0., 0., 0.]), mixed);
    assert_eq!(report([0.5, 1., 0.]), mixed);
    assert_eq!(report([1., 0.5, 0.]), mixed);
    assert_eq!(report([1., 1., 0.9]), mixed);
    assert_eq!(report([1., 1., 0.900_001]), bright_green);
    assert_eq!(report([1., 0., 0.46]), bright_green);
    assert_eq!(report([1., 0., 0.45]), [0x91, 128, 1, 0xb8, 0]);
    assert_eq!(report([0., 0., 1.]), bright_green);
    assert_eq!(report([f32::NAN, 1., 0.]), mixed);
}

#[test]
fn both_ramps_use_truncation_and_clamp_before_integer_arithmetic() {
    let red = [1., 0., 0.];
    let green = [0., 1., 0.];
    for (rgb, mode, points) in [
        (
            red,
            Mode::Red,
            [
                (i32::MIN, 255),
                (-100, 255),
                (-99, 250),
                (-85, 191),
                (-71, 131),
                (-70, 128),
                (i32::MAX, 128),
            ],
        ),
        (
            green,
            Mode::Green,
            [
                (i32::MIN, 128),
                (-30, 128),
                (-29, 128),
                (0, 156),
                (99, 254),
                (100, 255),
                (i32::MAX, 255),
            ],
        ),
    ] {
        for (mood, brightness) in points {
            assert_eq!(
                Lamp::from_mood(rgb, mood),
                Lamp { mode, brightness },
                "mood {mood}"
            );
        }
    }
}

#[test]
fn hide_with_a_negative_red_keeps_the_mode_and_does_not_resurrect_brightness() {
    let mut output = Output::new();
    let receiver = Receiver::default();
    let reports = receiver.reports.clone();
    output.attach(receiver);
    // The same hide message can arrive before the first mood evaluation.
    output.update(false, [-1.; 3], 0);
    assert_eq!(reports.lock().unwrap().len(), 1);
    output.update(true, [1., 0., 0.], -85);
    output.update(true, [-1., 1., 1.], 99);
    output.update(false, [-1.; 3], 0);
    output.update(false, [-1.; 3], 0);
    output.update(true, [-1.; 3], 0);
    output.update(false, [0., 1., 0.], 80);
    output.update(true, [0., 1., 0.], -30);
    output.update(true, [0., 1., 0.], -29);
    output.detach();
    assert_eq!(
        *reports.lock().unwrap(),
        [
            [0x91, 0, 2, 0xb8, 0],
            [0x91, 191, 1, 0xb8, 0],
            [0x91, 0, 1, 0xb8, 0],
            [0x91, 0, 2, 0xb8, 0],
            [0x91, 128, 2, 0xb8, 0],
            [0x91, 128, 0, 0xb8, 0],
        ]
    );
}

#[test]
fn late_device_gets_the_cached_report_once_and_detach_ends_delivery() {
    let mut output = Output::new();
    let receiver = Receiver {
        offline: true,
        ..Default::default()
    };
    let reports = receiver.reports.clone();
    output.attach(receiver);
    output.update(true, [0., 1., 0.], 100);
    output.refresh();
    assert!(reports.lock().unwrap().is_empty());
    output.devices.as_mut().unwrap().arrived = true;
    output.refresh();
    output.refresh();
    assert_eq!(*reports.lock().unwrap(), [[0x91, 255, 2, 0xb8, 0]]);
    output.devices.as_mut().unwrap().offline = true;
    output.refresh();
    output.update(false, [-1.; 3], 0);
    assert_eq!(reports.lock().unwrap().len(), 1);
    output.devices.as_mut().unwrap().arrived = true;
    output.refresh();
    output.detach();
    output.update(true, [1., 0., 0.], -100);
    output.refresh();
    assert_eq!(
        *reports.lock().unwrap(),
        [
            [0x91, 255, 2, 0xb8, 0],
            [0x91, 0, 2, 0xb8, 0],
            [0x91, 128, 0, 0xb8, 0]
        ]
    );
    assert_eq!(output.lamp.mode, Mode::Red);
    assert_eq!(output.lamp.brightness, 255);
}
