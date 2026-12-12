use oh_audio::{
    ambience::{Ambience, AmbienceHost, Emitter, Layer, Placement, Switch, Target},
    ResponseCurve,
};

#[derive(Default)]
struct Host {
    next: u32,
    started: Vec<(u64, Option<[f32; 3]>, u32)>,
    stopped: Vec<u32>,
}

impl AmbienceHost for Host {
    fn start(&mut self, event: u64, position: Option<[f32; 3]>) -> Option<u32> {
        self.next += 1;
        self.started.push((event, position, self.next));
        Some(self.next)
    }

    fn stop(&mut self, handle: u32) {
        self.stopped.push(handle);
    }
}

fn global(delay: f32, polyphony: u32, switches: Vec<Switch>) -> Layer {
    Layer {
        placement: Placement::Global,
        event: 0xA1,
        delay,
        polyphony,
        stop_when_disabled: true,
        switches,
    }
}

#[test]
fn a_global_layer_starts_one_sound_per_delay_up_to_its_polyphony() {
    let mut ambience = Ambience::new(vec![global(2., 2, Vec::new())], 1);
    let mut host = Host::default();
    let tick = |ambience: &mut Ambience, host: &mut Host| {
        ambience.update(1., [0.; 3], &[], host);
    };
    tick(&mut ambience, &mut host);
    assert!(host.started.is_empty());
    tick(&mut ambience, &mut host);
    assert_eq!(host.started, [(0xA1, None, 1)]);
    for _ in 0..2 {
        tick(&mut ambience, &mut host);
    }
    assert_eq!(ambience.voices(0), [1, 2]);
    // Full: the timer keeps running, so a freed voice is replaced at once.
    for _ in 0..5 {
        tick(&mut ambience, &mut host);
    }
    assert_eq!(host.started.len(), 2);
    assert!(ambience.complete(1));
    assert!(!ambience.complete(1));
    tick(&mut ambience, &mut host);
    assert_eq!(ambience.voices(0), [2, 3]);
}

#[test]
fn switches_turn_a_layer_off_and_stop_its_voices() {
    let morning = ResponseCurve::new(&[0., 0., 5.5, 0., 9., 1., 12., 0.]);
    let dry = ResponseCurve::new(&[0., 1., 1., 0.]);
    let layer = global(
        0.,
        4,
        vec![
            Switch {
                target: Target::Enabled,
                input: "timeofday".into(),
                curve: morning,
            },
            Switch {
                target: Target::Enabled,
                input: "israin".into(),
                curve: dry,
            },
        ],
    );
    let mut ambience = Ambience::new(vec![layer], 1);
    let mut host = Host::default();
    // Without inputs the time of day reads 0: night, off.
    ambience.update(1., [0.; 3], &[], &mut host);
    assert!(!ambience.enabled(0));
    ambience.set_input("TimeOfDay", 9.);
    ambience.update(1., [0.; 3], &[], &mut host);
    assert!(ambience.enabled(0));
    assert_eq!(host.started.len(), 1);
    // Every switch must allow it.
    ambience.set_input("israin", 1.);
    ambience.update(1., [0.; 3], &[], &mut host);
    assert!(!ambience.enabled(0));
    assert_eq!(host.stopped, [1]);
    assert!(ambience.complete(1));
    ambience.set_input("israin", 0.);
    ambience.update(1., [0.; 3], &[], &mut host);
    assert_eq!(host.started.len(), 2);
}

#[test]
fn a_polyphony_switch_sets_the_voice_limit() {
    let layer = global(
        0.,
        8,
        vec![Switch {
            target: Target::Polyphony,
            input: "density".into(),
            curve: None,
        }],
    );
    let mut ambience = Ambience::new(vec![layer], 1);
    let mut host = Host::default();
    ambience.set_input("density", -1.7);
    for _ in 0..4 {
        ambience.update(1., [0.; 3], &[], &mut host);
    }
    assert_eq!(ambience.voices(0).len(), 1);
    ambience.set_input("density", 100.);
    for _ in 0..40 {
        ambience.update(1., [0.; 3], &[], &mut host);
    }
    assert_eq!(ambience.voices(0).len(), 32);
}

#[test]
fn a_distributed_layer_plays_at_nearby_emitters_of_its_type() {
    let tree = 0xC602_CD31;
    let layer = Layer {
        placement: Placement::Distributed {
            emitter: tree,
            radius: 10.,
        },
        event: 0xB2,
        delay: 0.,
        polyphony: 8,
        stop_when_disabled: true,
        switches: Vec::new(),
    };
    let emitters = [
        Emitter {
            kind: tree,
            position: [3., 0., 0.],
            hidden: false,
        },
        Emitter {
            kind: tree,
            position: [0., 0., 4.],
            hidden: false,
        },
        Emitter {
            kind: tree,
            position: [10., 0., 0.],
            hidden: false,
        },
        Emitter {
            kind: tree,
            position: [1., 0., 0.],
            hidden: true,
        },
        Emitter {
            kind: 0x1234,
            position: [0., 1., 0.],
            hidden: false,
        },
    ];
    let mut ambience = Ambience::new(vec![layer], 7);
    let mut host = Host::default();
    // Nothing in range: the layer waits without running its timer.
    ambience.update(1., [100.; 3], &emitters, &mut host);
    assert!(host.started.is_empty());
    for _ in 0..200 {
        ambience.update(0.1, [0.; 3], &emitters, &mut host);
    }
    // Two emitters allow three voices (one and a half per emitter).
    assert_eq!(ambience.voices(0).len(), 3);
    for (event, position, _) in &host.started {
        assert_eq!(*event, 0xB2);
        let position = position.expect("a distributed sound has a position");
        assert!(position == [3., 0., 0.] || position == [0., 0., 4.]);
    }
    let mut stopping = Host::default();
    ambience.stop_all(&mut stopping);
    assert_eq!(stopping.stopped.len(), 3);
    assert!(ambience.voices(0).is_empty());
}

#[test]
fn finished_sounds_free_their_layer_slots() {
    let mut ambience = Ambience::new(vec![global(1., 3, Vec::new())], 1);
    let mut host = Host::default();
    for _ in 0..3 {
        ambience.update(1., [0.; 3], &[], &mut host);
    }
    assert_eq!(ambience.voices(0), [1, 2, 3]);
    ambience.release_finished(|handle| handle != 2);
    assert_eq!(ambience.voices(0), [1, 3]);
}

#[test]
fn layers_arrive_with_the_world_init_and_leave_with_its_shutdown() {
    // Mounted before `Audio_InitWorldImpl`: no layer runs.
    let mut ambience = Ambience::new(Vec::new(), 1);
    let mut host = Host::default();
    ambience.update(5., [0.; 3], &[], &mut host);
    assert!(host.started.is_empty() && !ambience.enabled(0));

    ambience.add_layers(vec![global(0., 1, Vec::new())]);
    ambience.update(1., [0.; 3], &[], &mut host);
    assert_eq!(ambience.voices(0), [1]);

    // `Audio_ShutdownWorldImpl` stops the voices and removes the layers.
    ambience.remove_layers(&mut host);
    assert_eq!(host.stopped, [1]);
    assert!(!ambience.enabled(0));
    ambience.update(1., [0.; 3], &[], &mut host);
    assert_eq!(host.started.len(), 1);
}
