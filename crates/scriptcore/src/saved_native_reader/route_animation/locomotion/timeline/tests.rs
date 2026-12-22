use super::*;
use crate::saved_native_reader::route_animation::{
    clip_speed::{interval, Motion},
    locomotion::clip_key,
};
use oh_formats::clip::{Channel, Clip, Key, Values};

fn load(key: Tgi, _: bool) -> Result<GaitClip, Unsupported> {
    Ok(GaitClip {
        clip: resource(key)?,
        events: clip_speed::test_events(),
    })
}

fn resource(key: Tgi) -> Result<Clip<'static>, Unsupported> {
    let end = if key == clip_key("x_step", 1)? {
        0.25
    } else {
        1.
    };
    let keys = [0, 1, 2, 3, 4]
        .into_iter()
        .map(|frame| Key {
            frame,
            flags: 0,
            value: [0., 0., end * f32::from(frame) * 0.25],
        })
        .collect();
    Ok(Clip {
        name: "",
        frame_count: 5,
        seconds_per_frame: 0.125,
        channels: vec![Channel {
            joint: 0x2af0_a8ae,
            values: Values::Translation(keys),
        }],
    })
}

fn measure(key: Tgi, mirror: bool) -> Result<Motion, Unsupported> {
    interval(&resource(key)?, mirror, 0., 0.5)?.measure()
}

fn timeline(flags: u32) -> Timeline {
    let xml=br#"<LocomotionConfig><Defaults><Variant start="x_start" cycle="x_cycle" stop="x_stop" turn="x_turn" step="x_step"/></Defaults></LocomotionConfig>"#;
    let table = Arc::new(Table::read(xml, 1, |_| true).unwrap());
    let body = table
        .animated([0, 32, 4096, 0x100], flags, 0., None, measure)
        .unwrap();
    Timeline::build(table, body, measure, load).unwrap()
}

fn request(remaining: f32) -> Request {
    Request {
        remaining,
        step: remaining,
        ..Default::default()
    }
}

impl Timeline {
    pub(in crate::saved_native_reader) fn synthetic(flags: u32) -> Self {
        timeline(flags)
    }

    pub(in crate::saved_native_reader) fn set_species(&mut self, species: u32) {
        let program = Arc::make_mut(&mut self.program);
        program.base.profile.species = species;
        program.profile.variant.profile.species = species;
    }
}

#[test]
fn retargeting_finishes_the_current_clip_and_preserves_its_clock() {
    let mut line = timeline(3);
    let first = line.frame(request(5.), 0.25).unwrap().unwrap();
    assert_eq!(first.phase, Phase::Start);
    let next = timeline(0);
    let expected = Arc::clone(&next.program);
    let old = Arc::clone(&line.program);
    line.retarget(next);
    assert!(Arc::ptr_eq(&old, &line.program));
    let last = line.frame(request(4.5), 0.25).unwrap().unwrap();
    assert_eq!(last.phase, Phase::Start);
    assert_eq!(last.samples[0].seconds, 0.5);
    let _ = line.frame(request(4.), 0.1).unwrap();
    assert!(Arc::ptr_eq(&expected, &line.program));
    assert!(line.pending.is_none());
}

#[test]
fn start_repeat_stop_and_the_terminal_sample_are_distinct_frames() {
    let mut line = timeline(3);
    for (i, phase) in [Phase::Start, Phase::Cycle, Phase::Stop]
        .into_iter()
        .enumerate()
    {
        let result = line.frame(request(3. - i as f32), 0.5).unwrap().unwrap();
        assert_eq!(result.phase, phase);
        assert_eq!(result.samples[0].seconds, 0.5);
        assert!((result.delta.position[2] - 1.).abs() < 1e-6);
    }
    assert!(line.frame(request(0.), 0.1).unwrap().is_none());
}

#[test]
fn no_start_or_stop_at_the_ends_of_a_continuous_route() {
    let mut line = timeline(0);
    assert_eq!(
        line.frame(request(1.), 0.5).unwrap().unwrap().phase,
        Phase::Cycle
    );
    assert!(line.frame(request(0.), 0.1).unwrap().is_none());
}

#[test]
fn entry_and_exit_turns_have_different_angular_boundaries() {
    for (angle, expected) in [(2., Phase::Start), (2.1, Phase::Turn)] {
        let mut line = timeline(3);
        let program = Arc::get_mut(&mut line.program).unwrap();
        program.base.profile.species = 0x300;
        program.profile.variant.profile.species = 0x300;
        let mut input = request(3.);
        input.initial_turn = f32::to_radians(angle);
        assert_eq!(line.frame(input, 0.05).unwrap().unwrap().phase, expected);
    }
    for (angle, expected) in [
        (15., Phase::Start),
        (15.1, Phase::Turn),
        (-90., Phase::Turn),
    ] {
        let mut line = timeline(3);
        let mut input = request(3.);
        input.initial_turn = f32::to_radians(angle);
        assert_eq!(line.frame(input, 0.05).unwrap().unwrap().phase, expected);
    }
    for sign in [-1., 1.] {
        let mut input = request(0.);
        input.final_turn = sign * 2f32.to_radians();
        let mut line = timeline(3);
        assert_eq!(line.frame(input, 0.05).unwrap().unwrap().phase, Phase::Turn);
        input.final_turn = sign * 1.99f32.to_radians();
        let mut line = timeline(3);
        assert!(line.frame(input, 0.05).unwrap().is_none());
    }
}

#[test]
fn hidden_time_can_finish_the_current_clip_without_restarting_it() {
    let mut line = timeline(3);
    let opening = line.frame(request(6.), 0.125).unwrap().unwrap();
    assert_eq!(opening.phase, Phase::Start);
    assert_eq!(line.hidden(0.125).unwrap().unwrap()[0].seconds, 0.25);
    line.restore();
    let resumed = line.frame(request(4.75), 0.125).unwrap().unwrap();
    assert_eq!(resumed.phase, Phase::Start);
    assert_eq!(resumed.samples[0].seconds, 0.375);
    line.hidden(0.25).unwrap();
    line.restore();
    assert_eq!(
        line.frame(request(2.), 0.125).unwrap().unwrap().phase,
        Phase::Cycle
    );
}

#[test]
fn tiny_remainders_are_handled_without_a_zero_length_cycle() {
    let mut line = timeline(3);
    assert!(line.frame(request(0.03809), 0.1).unwrap().is_none());
    let mut line = timeline(3);
    assert_eq!(
        line.frame(request(0.0381), 0.1).unwrap().unwrap().phase,
        Phase::Step
    );
}

impl Timeline {
    pub(in crate::saved_native_reader) fn test_animation(
        flags: u32,
    ) -> crate::saved_native_reader::route_animation::Animation {
        crate::saved_native_reader::route_animation::Animation {
            animated: Some(timeline(flags).program.profile.clone()),
            speed: 2.,
            ..Default::default()
        }
    }
}

#[test]
fn tracing_reports_mirrored_root_movement_only_on_an_active_track() {
    let xml=br#"<LocomotionConfig><MoveController name="matched" classifiers="d" rig="x"><Clip name="x_cycle" mirror="true"/></MoveController><Defaults><Variant cycle="matched"/></Defaults></LocomotionConfig>"#;
    let table = Arc::new(Table::read(xml, 1, |_| true).unwrap());
    let body = table
        .animated([0, 32, 4096, 0x100], 0, 0., None, measure)
        .unwrap();
    let mut line = Timeline::build(table, body, measure, load).unwrap();
    assert!(line.trace().is_none());
    let frame = line.frame(request(1.), 0.125).unwrap().unwrap();
    assert!(frame.samples.iter().all(|sample| sample.mirror == 1));
    let trace = line.trace().unwrap();
    assert!(trace.mirror);
    assert_eq!(trace.constituents, [true]);
    assert_eq!(trace.clock, 0.125);
    assert_eq!(trace.duration, 0.5);
    assert_eq!(trace.phase, "Cycle");
}

fn chain(high: Option<&str>, low: bool) -> Timeline {
    let alternate = high
        .map(|name| format!(r#"emergency_stop="{name}""#))
        .unwrap_or_default();
    let base = if low {
        r#"emergency_stop="x_low_stop""#
    } else {
        ""
    };
    let xml = format!(
        r#"<LocomotionConfig>
      <WalkstyleProgressions><Progression>
        <Style name="low"/><Style name="high"/>
      </Progression></WalkstyleProgressions>
      <MoveController name="empty" classifiers="d" rig="x"></MoveController>
      <Defaults><Variant cycle="x_base" step="x_step"/></Defaults>
      <Style name="low"><Variant start="x_start" stop="x_stop" turn="x_open" {base}/></Style>
      <Style name="high"><Variant cycle="x_cycle" speedinto="x_fast" slowoutof="x_slow" turn="x_arrive" stop="x_high_stop" {alternate}/></Style>
    </LocomotionConfig>"#
    );
    let table = Arc::new(Table::read(xml.as_bytes(), 1, |_| true).unwrap());
    let style = super::super::name_hash("high");
    let body = table
        .animated([style, 32, 4096, 0x100], 3, 0., None, measure)
        .unwrap();
    Timeline::build(table, body, measure, load).unwrap()
}

fn expect_clip(frame: Frame, name: &str) {
    assert_eq!(
        frame.samples[0].clip_instance,
        clip_key(name, 1).unwrap().instance
    );
}

#[test]
fn immediate_stops_overlay_the_current_style_on_the_base_before_selecting_a_phase() {
    for (high, low, mode, expected) in [
        (Some("x_rapid"), true, 0, "x_rapid"),
        (None, true, 0, "x_low_stop"),
        (Some("empty"), true, 0, "x_high_stop"),
        (None, false, 0, "x_high_stop"),
        (Some("x_rapid"), true, 1, "x_high_stop"),
    ] {
        let mut line = chain(high, low);
        expect_clip(line.frame(request(5.), 0.5).unwrap().unwrap(), "x_start");
        expect_clip(line.frame(request(4.), 0.5).unwrap().unwrap(), "x_fast");
        expect_clip(line.frame(request(3.), 0.125).unwrap().unwrap(), "x_cycle");
        let input = Request {
            stop: Some(mode),
            ..request(2.75)
        };
        expect_clip(line.frame(input, 0.5).unwrap().unwrap(), expected);
        assert!(line.frame(input, 0.125).unwrap().is_none());
    }
}

#[test]
fn normal_stop_returns_to_the_base_style_before_finishing() {
    let mut line = chain(Some("x_rapid"), true);
    for remaining in [5., 4., 3.] {
        line.frame(request(remaining), 0.5).unwrap().unwrap();
    }
    let input = Request {
        stop: Some(2),
        ..request(2.)
    };
    expect_clip(line.frame(input, 0.5).unwrap().unwrap(), "x_slow");
    expect_clip(line.frame(input, 0.5).unwrap().unwrap(), "x_stop");
    assert!(line.frame(input, 0.125).unwrap().is_none());
}

/// Two styles of which the higher one is entered with a clip and has none to
/// leave it with, as after a stumble on the ice.
fn stumbled() -> Timeline {
    let xml = br#"<LocomotionConfig>
      <WalkstyleProgressions><Progression>
        <Style name="low"/><Style name="high"/>
      </Progression></WalkstyleProgressions>
      <Style name="low"><Variant start="x_start" cycle="x_cycle" stop="x_stop"/></Style>
      <Style name="high"><Variant cycle="x_cycle" speedinto="x_fast"/></Style>
    </LocomotionConfig>"#;
    let table = Arc::new(Table::read(xml, 1, |_| true).unwrap());
    let style = super::super::name_hash("high");
    let body = table
        .animated([style, 32, 4096, 0x100], 3, 0., None, measure)
        .unwrap();
    Timeline::build(table, body, measure, |key, _| {
        resource(key).map(GaitClip::from)
    })
    .unwrap()
}

#[test]
fn a_style_without_a_clip_to_leave_it_sets_out_anew() {
    // The path ends in the higher style: the rest is a new short walk.
    let mut line = stumbled();
    for (remaining, name) in [(4., "x_start"), (3., "x_fast"), (2., "x_cycle")] {
        let frame = line.frame(request(remaining), 0.5).unwrap().unwrap();
        expect_clip(frame, name);
    }
    let mut stopping = line.clone();
    let mut lower = line.clone();
    assert!(line.frame(request(0.5), 0.5).unwrap().is_none());
    assert!(!line.refused());

    // The scripts ask for the lower style again, as they do after a stumble.
    let table = Arc::clone(&lower.program.table);
    let style = super::super::name_hash("low");
    let old = &lower.program.profile;
    let body = table
        .animated([style, 32, 4096, 0x100], 3, 0., Some(old), measure)
        .unwrap();
    lower.retarget(
        Timeline::build(table, body, measure, |key, _| {
            resource(key).map(GaitClip::from)
        })
        .unwrap(),
    );
    lower.restore();
    for (remaining, name) in [(3., "x_start"), (2., "x_cycle"), (1., "x_stop")] {
        let frame = lower.frame(request(remaining), 0.5).unwrap().unwrap();
        expect_clip(frame, name);
    }
    assert!(lower.frame(request(0.), 0.1).unwrap().is_none());

    let stop = Request {
        stop: Some(2),
        ..request(2.)
    };
    assert!(stopping.frame(stop, 0.5).unwrap().is_none());
}

#[test]
fn a_sim_that_cannot_set_out_has_finished_its_route() {
    let xml = br#"<LocomotionConfig><Defaults><Variant start="x_start" cycle="null" stop="x_stop"/></Defaults></LocomotionConfig>"#;
    let table = Arc::new(Table::read(xml, 1, |_| true).unwrap());
    let spec = [0, 32, 4096, 0x100];
    for (flags, clip) in [(0, None), (3, Some("x_start"))] {
        let mut body = table.animated(spec, flags, 0., None, measure).unwrap();
        body.cycle_length = 1.;
        let mut line = Timeline::build(Arc::clone(&table), body, measure, |key, _| {
            resource(key).map(GaitClip::from)
        })
        .unwrap();
        for remaining in [9., 8.] {
            let frame = line.frame(request(remaining), 0.5).unwrap();
            assert_eq!(frame.is_some(), clip.is_some());
            if let Some((frame, name)) = frame.zip(clip) {
                expect_clip(frame, name);
            }
        }
        assert!(!line.refused());
    }
}

#[test]
fn excess_after_a_stop_starts_another_pass_using_the_base_cycle() {
    let mut line = chain(Some("x_rapid"), true);
    for remaining in [8., 7., 6., 5., 4., 3., 2., 1.] {
        line.frame(request(remaining), 0.5).unwrap().unwrap();
    }
    let threshold = line.program.profile.step_length * line.program.profile.max_scale;
    assert!((threshold - 0.25).abs() < f32::EPSILON);
    // A new pass decides as at the start of a route: a rest too short for a
    // start and a stop is left to the last step.
    for (remaining, name) in [
        (threshold, "x_step"),
        (f32::from_bits(threshold.to_bits() + 1), "x_step"),
        (0.99, "x_step"),
        (1., "x_start"),
    ] {
        let frame = line.clone().frame(request(remaining), 0.125);
        expect_clip(frame.unwrap().unwrap(), name);
    }
    // A rest that did not shrink is walked once more, and reported once.
    for pass in 0..3 {
        expect_clip(line.frame(request(3.), 0.5).unwrap().unwrap(), "x_start");
        assert_eq!(line.shortfall, [Some(3.), None, None][pass]);
        expect_clip(line.frame(request(2.), 0.5).unwrap().unwrap(), "x_base");
        expect_clip(line.frame(request(1.), 0.5).unwrap().unwrap(), "x_stop");
    }
    // The scripts can end such a walk, whether it is about to set out again or
    // already on its way.
    let stop = Request {
        stop: Some(2),
        ..request(3.)
    };
    assert!(line.clone().frame(stop, 0.5).unwrap().is_none());
    expect_clip(line.frame(request(3.), 0.5).unwrap().unwrap(), "x_start");
    expect_clip(line.frame(stop, 0.5).unwrap().unwrap(), "x_stop");
    assert!(line.frame(stop, 0.5).unwrap().is_none());
}

#[test]
fn opening_turn_uses_the_first_style_and_arrival_uses_the_requested_style() {
    let mut line = chain(Some("x_rapid"), true);
    let start = Request {
        initial_turn: 1.,
        ..request(5.)
    };
    expect_clip(line.frame(start, 0.5).unwrap().unwrap(), "x_open");
    for remaining in [5., 4., 3., 2., 1.] {
        line.frame(request(remaining), 0.5).unwrap().unwrap();
    }
    let arrival = Request {
        final_turn: -1.,
        ..request(0.)
    };
    expect_clip(line.frame(arrival, 0.5).unwrap().unwrap(), "x_arrive");
}

/// The path is shorter than any movement, the goal lies `step` metres away.
fn away(step: f32) -> Request {
    Request {
        step,
        replans: true,
        ..request(0.5)
    }
}

#[test]
fn a_goal_out_of_reach_of_one_step_is_handed_to_the_scripts() {
    let kept = timeline(3);
    let profile = &kept.program.profile;
    let limit = (profile.start_length + profile.stop_length) * 0.5;
    assert!(limit > 0.5);
    let mut line = kept.clone();
    let step = line.frame(away(limit), 0.05).unwrap().unwrap();
    assert_eq!((step.phase, line.question()), (Phase::Step, None));

    let far = away(f32::from_bits(limit.to_bits() + 1));
    let mut line = kept.clone();
    assert!(line.frame(far, 0.05).unwrap().is_none());
    assert_eq!(line.question(), Some(Ask::OffPath));
    // The repeated frame ends the run without a step and asks no more.
    let mut line = kept;
    line.reply(Ask::OffPath, true);
    assert!(line.frame(far, 0.05).unwrap().is_none());
    assert_eq!(line.question(), None);
    assert!(line.frame(far, 0.05).unwrap().is_none());
    assert_eq!(line.question(), None);
}

#[test]
fn the_scripts_are_not_asked_to_replan_when_they_cannot_or_the_route_stops() {
    let far = away(2.);
    let deaf = Request {
        replans: false,
        ..far
    };
    let mut line = timeline(3);
    assert_eq!(line.frame(deaf, 0.05).unwrap().unwrap().phase, Phase::Step);
    // The original tries another alignment first when only the rear offset
    // makes the path too short.
    let rear = Request { rear: 0.6, ..far };
    let mut line = timeline(3);
    assert_eq!(line.frame(rear, 0.05).unwrap().unwrap().phase, Phase::Step);
    let stopped = Request {
        stop: Some(0),
        ..far
    };
    let mut line = timeline(3);
    assert!(line.frame(stopped, 0.05).unwrap().is_none());
    assert_eq!(line.question(), None);
}

fn quadruped(species: u32, age: u32) -> Timeline {
    let mut line = timeline(3);
    let program = Arc::get_mut(&mut line.program).unwrap();
    for row in [&mut program.base, &mut program.profile.variant] {
        row.profile.species = species;
        row.profile.age = age;
    }
    line
}

fn guarded(step: f32, final_turn: f32) -> Request {
    Request {
        step,
        final_turn,
        guarded: true,
        last: true,
        oriented: final_turn != 0.,
        ..request(0.5)
    }
}

/// Repeat the frame with the same answer to every question.
fn settle(kept: &Timeline, input: Request, allowed: bool) -> (Vec<Ask>, Option<Phase>, Timeline) {
    let mut kept = kept.clone();
    let mut asked = Vec::new();
    loop {
        let mut line = kept.clone();
        let frame = line.frame(input, 0.05).unwrap();
        let Some(ask) = line.question() else {
            return (asked, frame.map(|f| f.phase), line);
        };
        assert!(frame.is_none());
        asked.push(ask);
        kept.reply(ask, allowed);
    }
}

#[test]
fn only_horses_deer_and_grown_dogs_ask_before_the_final_turn() {
    for (species, age, asks) in [
        (0x200, 5, true),
        (0x200, 2, true),
        (0x600, 5, true),
        (0x400, 5, true),
        (0x400, 2, false),
        (0x300, 5, false),
        (0x100, 5, false),
    ] {
        let line = quadruped(species, age);
        let (asked, phase, _) = settle(&line, guarded(0.5, 1.), true);
        assert_eq!(asked == [Ask::Turn], asks, "{species:X} {age}: {asked:?}");
        assert_eq!(phase, Some(Phase::Turn));
    }
    let horse = quadruped(0x200, 5);
    for input in [
        Request {
            guarded: false,
            ..guarded(0.5, 1.)
        },
        Request {
            last: false,
            ..guarded(0.5, 1.)
        },
        Request {
            stop: Some(0),
            ..guarded(0.5, 1.)
        },
    ] {
        assert!(settle(&horse, input, false).0.is_empty());
    }
}

#[test]
fn a_refused_turn_ends_the_route_without_a_turn_or_a_step() {
    let horse = quadruped(0x200, 5);
    let (asked, phase, line) = settle(&horse, guarded(0.5, 1.), false);
    assert_eq!((asked, phase), (vec![Ask::Turn], None));
    assert!(line.refused());
    let (asked, phase, line) = settle(&horse, guarded(0.5, 0.), false);
    assert_eq!((asked, phase), (vec![Ask::Step], None));
    assert!(line.refused());
}

#[test]
fn the_step_is_tested_only_when_no_final_turn_was_possible() {
    let horse = quadruped(0x200, 5);
    // A short path tests its step even if the Sim already faces the right way.
    let faced = Request {
        oriented: true,
        ..guarded(0.5, 0.)
    };
    assert_eq!(settle(&horse, faced, true).0, [Ask::Step]);
    // The step that follows a permitted turn was covered by its test.
    let (_, _, mut line) = settle(&horse, guarded(0.5, 1.), true);
    while line.playing() {
        line.frame(guarded(0.5, 0.), 0.05).unwrap();
    }
    let (asked, phase, line) = settle(&line, faced, false);
    assert_eq!((asked, phase), (vec![], Some(Phase::Step)));
    assert!(!line.refused());
}

/// The last event lies behind the end of the clip.
fn use_events() -> impl Drop {
    clip_speed::use_test_events(&[(1, 0.), (2, 0.25), (3, 0.75)])
}

/// Who sent what: 0 stands for the change to the next clip.
fn sent(line: &mut Timeline) -> Vec<(Option<u64>, u32)> {
    let events = line.take_events().into_iter();
    events
        .map(|(member, action)| match action {
            ClipAction::NextGait => (member, 0),
            ClipAction::Script { id, .. } => (member, id),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn every_clip_of_a_gait_sends_its_events_once() {
    let _events = use_events();
    let own = |ids: &[u32]| ids.iter().map(|&id| (None, id)).collect::<Vec<_>>();
    let mut line = timeline(3);
    line.frame(request(3.), 0.125).unwrap().unwrap();
    assert_eq!(sent(&mut line), own(&[0, 1]));
    line.frame(request(3.), 0.0625).unwrap().unwrap();
    assert_eq!(sent(&mut line), []);
    // An event fires when its time is reached, not only when it is passed.
    line.frame(request(3.), 0.0625).unwrap().unwrap();
    assert_eq!(sent(&mut line), own(&[2]));
    // Several steps can go by before anybody asks.
    line.frame(request(3.), 0.25).unwrap().unwrap();
    line.frame(request(2.), 0.5).unwrap().unwrap();
    line.frame(request(1.), 0.125).unwrap().unwrap();
    assert_eq!(sent(&mut line), own(&[3, 0, 1, 2, 3, 0, 1]));
}

#[test]
fn a_stop_that_cuts_a_loop_sends_the_rest_of_its_script_events() {
    let _events = use_events();
    for mode in [0, 1] {
        let mut line = timeline(3);
        line.frame(request(3.), 0.5).unwrap().unwrap();
        let cycle = line.frame(request(2.), 0.125).unwrap().unwrap();
        assert_eq!(cycle.phase, Phase::Cycle);
        sent(&mut line);
        let stop = Request {
            stop: Some(mode),
            ..request(1.75)
        };
        let frame = line.frame(stop, 0.125).unwrap().unwrap();
        assert_eq!(frame.phase, Phase::Stop);
        let events = [(None, 2), (None, 3), (None, 0), (None, 1)];
        assert_eq!(sent(&mut line), events);
    }
}

#[test]
fn a_stop_leaves_a_clip_that_already_stops_or_changes_the_style() {
    let _events = use_events();
    let stopped = |remaining| Request {
        stop: Some(0),
        ..request(remaining)
    };
    let mut line = timeline(3);
    while line.frame(request(3.), 0.125).unwrap().unwrap().phase != Phase::Stop {}
    sent(&mut line);
    for ids in [&[2][..], &[], &[3]] {
        let frame = line.frame(stopped(0.5), 0.125).unwrap().unwrap();
        assert_eq!(frame.phase, Phase::Stop);
        let events: Vec<_> = ids.iter().map(|&id| (None, id)).collect();
        assert_eq!(sent(&mut line), events);
    }
    assert!(line.frame(stopped(0.), 0.125).unwrap().is_none());

    let mut line = chain(Some("x_rapid"), true);
    line.frame(request(5.), 0.5).unwrap().unwrap();
    expect_clip(line.frame(request(4.), 0.25).unwrap().unwrap(), "x_fast");
    expect_clip(line.frame(stopped(3.5), 0.25).unwrap().unwrap(), "x_fast");
    expect_clip(line.frame(stopped(3.), 0.25).unwrap().unwrap(), "x_rapid");
}

#[test]
fn a_stop_during_the_first_turn_ends_the_route() {
    let mut line = timeline(3);
    let turning = Request {
        initial_turn: 1.,
        ..request(3.)
    };
    let frame = line.frame(turning, 0.125).unwrap().unwrap();
    assert_eq!(frame.phase, Phase::Turn);
    let stop = Request {
        stop: Some(1),
        ..turning
    };
    assert!(line.frame(stop, 0.125).unwrap().is_none());
}

/// Such a route has neither a start nor a loop, so a stop finds no movement
/// to bring to an end.
#[test]
fn a_stop_during_the_only_step_ends_the_route() {
    for (turn, phase) in [(0., Phase::Step), (1., Phase::Turn)] {
        let mut line = timeline(3);
        let short = Request {
            step: 0.25,
            final_turn: turn,
            ..request(0.25)
        };
        let frame = line.frame(short, 0.05).unwrap().unwrap();
        assert_eq!(frame.phase, phase);
        let stop = Request {
            stop: Some(1),
            ..short
        };
        assert!(line.frame(stop, 0.05).unwrap().is_none(), "{phase:?}");
    }
}

#[test]
fn a_repeated_step_does_not_send_its_events_twice() {
    let _events = use_events();
    let mut line = timeline(3);
    let mut dropped = line.clone();
    dropped.frame(request(3.), 0.25).unwrap().unwrap();
    line.frame(request(3.), 0.25).unwrap().unwrap();
    assert_eq!(sent(&mut line), [(None, 0), (None, 1), (None, 2)]);
}

#[test]
fn a_hidden_follower_goes_on_sending() {
    let _events = use_events();
    let mut line = timeline(3);
    line.frame(request(3.), 0.125).unwrap().unwrap();
    sent(&mut line);
    line.hidden(1.).unwrap().unwrap();
    assert_eq!(sent(&mut line), [(None, 2), (None, 3)]);
    assert!(line.hidden(1.).unwrap().is_none());
    assert_eq!(sent(&mut line), []);
}

#[test]
fn a_group_member_sends_the_events_of_its_own_clip() {
    let _events = use_events();
    let mut line = timeline(3);
    line.attach(&[oh_world::native_objects::vehicle::RouteMember {
        guid: 42,
        spec: [0, 32, 4096, 0x100],
    }])
    .unwrap();
    line.frame(request(3.), 0.25).unwrap().unwrap();
    let mut events = sent(&mut line);
    events.sort();
    let member = Some(42);
    let own = [(None, 0), (None, 1), (None, 2)];
    assert_eq!(events[..3], own);
    assert_eq!(events[3..], [(member, 0), (member, 1), (member, 2)]);
}
