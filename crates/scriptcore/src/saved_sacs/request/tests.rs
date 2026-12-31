use super::*;
use crate::saved_event_queues::{create, release, retain};

mod group;

#[test]
fn pausing_a_role_only_materializes_it_on_the_mutating_path() {
    let mut d = fixture();
    assert!(d.can_pause(0));
    assert!(!d.can_pause(23));
    assert!(!d.set_paused(777, true));
    assert!(d.set_paused(23, true));
    assert!(d.can_pause(23));
    assert!(d.set_paused(0, false));
    assert!(!d.suspended());
    assert!(d.set_paused(22, true));
    assert_eq!(d.request(22, 3, NORMAL, &mut Frame::default()), 0);
    assert!(!d.needs_update());
    assert!(d.set_paused(22, false));
    assert!(d.needs_update());
    assert!(d.ready());
}

#[test]
fn wildcard_pause_stops_at_the_first_blocked_walker_in_creation_order() {
    let mut d = fixture();
    d.set_actor(23, 123);
    d.actors.insert(
        23,
        Playback {
            control: 4,
            ..Playback::default()
        },
    );
    assert!(d.can_pause(23));
    assert!(!d.set_paused(0, true));
    assert_eq!(d.actors[&22].control, 6);
    assert_eq!(d.actors[&23].control, 4);
    assert!(d.set_paused(0, false));
    assert_eq!(d.actors[&22].control, 0);
    assert_eq!(d.actors[&23].control, 4);
}

fn state(flags: u32, successors: &[u32], nodes: Vec<Action>) -> State {
    State {
        flags,
        successors: successors.to_vec(),
        overlay: 6,
        roots: (0..nodes.len() as u32).collect(),
        nodes: (0..).zip(nodes).collect(),
    }
}

fn fixture() -> SavedDriver {
    let mut driver = super::super::tests::fixture().unwrap();
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    graph.overlay = 2;
    graph.states = [1, 2, 3, 4, 5].into();
    graph.transitions = [
        (1, state(3, &[2], vec![])),
        (2, state(0, &[3, 4], vec![])),
        (3, state(7, &[1, 4, 5], vec![])),
        (4, state(9, &[3], vec![Action::Next(3)])),
        (5, state(0x11, &[3], vec![])),
    ]
    .into();
    driver
}

#[allow(unsafe_code)]
fn subscribe(driver: &mut SavedDriver) {
    let handle = create(std::ptr::null_mut());
    driver.attach_queue(retain(handle));
    release(handle);
    driver.update_event_filter(0, 0, 0, 1);
}

fn events(out: &mut Frame) -> Vec<(u32, u32)> {
    out.events
        .drain(..)
        .map(|event| {
            assert_eq!(event.key[0], 80);
            (event.key[1], event.key[2])
        })
        .collect()
}

#[test]
fn reaching_the_bridge_state_releases_only_the_requested_waiter() {
    let mut waiting = fixture();
    let mut origin = fixture();
    let mut out = Frame::default();
    assert_eq!(waiting.request(22, 3, 0x20, &mut out), 0);
    assert!(!waiting.needs_update());
    out.bridge = Some((123, 22));
    assert_eq!(origin.request(22, 3, 0, &mut out), 0);
    out.bridge = None;
    assert!(origin.advance(&mut out, |_| true, || 0.));
    assert!(out.release.is_empty());
    assert!(origin.advance(&mut out, |_| true, || 0.));
    assert_eq!(out.release, [Bridge::Live(123, 22)]);
    assert!(!waiting.resume_bridge(23));
    assert!(waiting.resume_bridge(22));
    assert!(waiting.needs_update());
    assert!(waiting.advance(&mut out, |_| true, || 0.));
    assert_eq!(waiting.actors[&22].current, 2);
}

#[test]
fn restored_actor_advances_one_edge_at_a_time_and_preserves_its_bindings() {
    let mut driver = fixture();
    let mut out = Frame::default();
    subscribe(&mut driver);
    assert_eq!(driver.request(22, 3, 0x845, &mut out), 0);
    assert_eq!(events(&mut out), [(10, 22), (10, 3)]);
    assert_eq!(driver.actors[&22].current, 1);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 2);
    assert!(events(&mut out).is_empty());
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(
        events(&mut out),
        [(3, 3), (7, 2), (5, 22), (11, 22), (11, 3)]
    );
    assert_eq!(driver.actors[&22].current, 3);
    assert_eq!(driver.bindings[&22], 801);
    assert!(!driver.needs_update());
    assert!(matches!(driver.source, DriverSource::Saved(_)));
}

/// The first step from 1 to 9 where 1 leads to 2 and 3, 2 straight on and 3
/// through 4. The numbers are the flags of 2, 3 and 4.
fn step_past(between: [u32; 3], way: Way) -> Option<u32> {
    let mut driver = fixture();
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    graph.transitions = [
        (1, state(3, &[2, 3], vec![])),
        (2, state(between[0], &[9], vec![])),
        (3, state(between[1], &[4], vec![])),
        (4, state(between[2], &[9], vec![])),
        (9, state(0x101, &[], vec![])),
    ]
    .into();
    next_edge(graph, 1, 9, way)
}

#[test]
fn a_path_passes_through_public_states_but_not_through_explicit_public_ones() {
    let blind = 0x101;
    // The target itself is public and explicit here, and always accepted.
    for (between, step) in [
        ([1, blind, blind], Some(2)),
        ([0x100, blind, blind], Some(2)),
        ([9, blind, blind], Some(2)),
        ([blind, 1, 0], Some(3)),
        ([blind, 1, blind], None),
        ([0x109, blind, 0], None),
        // The shortest path wins, except over one without public states.
        ([0, 0, 0], Some(2)),
        ([1, 1, 0], Some(2)),
        ([1, 0, 0], Some(3)),
        ([1, 0, 0x100], Some(3)),
    ] {
        assert_eq!(step_past(between, Way::ToTarget), step, "{between:x?}");
    }
}

#[test]
fn the_way_back_into_a_loop_avoids_public_and_explicit_states() {
    for (between, step) in [
        ([0, 0, 0], Some(2)),
        ([1, 0, 0], Some(3)),
        ([0x100, 0, 0], Some(3)),
        ([1, 0, 0x100], None),
    ] {
        assert_eq!(step_past(between, Way::ToLoop), step, "{between:x?}");
    }
}

/// Role 22 enters the loop 4 of a graph made of `states`.
fn round(states: Vec<(u32, State)>) -> (SavedDriver, Frame) {
    round_in(fixture().graph.flags, states)
}

/// The same in a graph with these flags.
fn round_in(flags: u32, states: Vec<(u32, State)>) -> (SavedDriver, Frame) {
    let mut driver = fixture();
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    graph.flags = flags;
    graph.states = states.iter().map(|&(name, _)| name).collect();
    graph.transitions = states.into_iter().collect();
    subscribe(&mut driver);
    let mut out = Frame::default();
    let _ = driver.enter(22, 4, &mut out);
    events(&mut out);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 4);
    (driver, out)
}

#[test]
fn a_loop_returns_past_an_explicit_state_by_a_longer_way() {
    let (mut driver, mut out) = round(vec![
        (4, state(9, &[6, 7], vec![])),
        (6, state(0x100, &[4], vec![])),
        (7, state(0, &[8], vec![])),
        (8, state(0, &[4], vec![])),
    ]);
    for current in [7, 8, 4, 7] {
        assert!(driver.advance(&mut out, |_| true, || 0.));
        assert_eq!(driver.actors[&22].current, current);
    }
}

#[test]
fn a_loop_without_a_way_back_enters_itself_again_after_its_clip() {
    // The way back is explicit, public or missing.
    for successors in [vec![6], vec![3], vec![]] {
        let (mut driver, mut out) = round(vec![
            (3, state(1, &[4], vec![])),
            (4, state(9, &successors, vec![playback(Some(11), &[])])),
            (6, state(0x100, &[4], vec![])),
        ]);
        assert_eq!(events(&mut out), [(3, 4)]);
        // A bridge of a request for the loop itself is only remembered.
        out.bridge = Some((123, 22));
        assert_eq!(driver.request(22, 4, NORMAL, &mut out), 0);
        out.bridge = None;
        for _ in 0..2 {
            assert_eq!(out.changes.len(), 1);
            // The clip plays on: nothing but heartbeats.
            assert!(driver.advance(&mut out, |_| true, || 0.));
            assert_eq!(events(&mut out), [(4, 22), (4, 4)]);
            out.changes.clear();
            // Its end completes the state once, and the same state starts
            // the clip once more and reports its arrival once more.
            assert!(driver.advance(&mut out, |_| true, || 0.));
            assert_eq!(events(&mut out), [(7, 2), (5, 22), (3, 4)]);
            assert_eq!(driver.actors[&22].current, 4);
        }
        // The actor has not arrived from elsewhere, so nobody is answered.
        assert!(out.release.is_empty());
        assert_eq!(driver.actors[&22].callbacks.len(), 1);
        assert_eq!(out.changes.len(), 1);
    }
}

#[test]
fn a_public_state_without_a_path_back_becomes_the_one_to_return_to() {
    // From 1 through the public state 3 to the one-shot 5, which leads to 3.
    for (back, returning) in [(vec![5], 3), (vec![5, 1], 1)] {
        let mut driver = fixture();
        let graph = Arc::get_mut(&mut driver.graph).unwrap();
        graph.transitions = [
            (1, state(3, &[3], vec![])),
            (3, state(1, &back, vec![])),
            (5, state(0x11, &[3], vec![])),
        ]
        .into();
        subscribe(&mut driver);
        let mut out = Frame::default();
        let mut role = driver.take_playback(22);
        role.returning = 1;
        driver.actors.insert(22, role);
        assert_eq!(driver.request(22, 5, NORMAL, &mut out), 0);
        assert!(driver.advance(&mut out, |_| true, || 0.));
        assert_eq!(driver.actors[&22].returning, returning);
        events(&mut out);
        assert!(driver.advance(&mut out, |_| true, || 0.));
        assert_eq!(driver.actors[&22].current, 5);
        assert_eq!(events(&mut out)[0], (9, returning));
        while driver.needs_update() {
            assert!(driver.advance(&mut out, |_| true, || 0.));
        }
        assert_eq!(driver.actors[&22].current, returning);
        assert!(driver.actors[&22].destination.is_none());
        assert!(events(&mut out).ends_with(&[(11, 22), (11, returning)]));
    }
}

#[test]
fn a_public_loop_without_a_path_back_leaves_the_state_to_return_to() {
    let mut driver = fixture();
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    graph.transitions.get_mut(&4).unwrap().successors = vec![2];
    graph.transitions.get_mut(&2).unwrap().successors = vec![4];
    let mut out = Frame::default();
    let mut role = driver.take_playback(22);
    (role.current, role.pending, role.returning) = (2, 0, 1);
    driver.actors.insert(22, role);
    assert_eq!(driver.request(22, 4, NORMAL, &mut out), 0);
    driver.actors.get_mut(&22).unwrap().returning = 1;
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 4);
    assert_eq!(driver.actors[&22].returning, 1);
}

#[test]
fn a_request_crosses_a_public_state_and_reports_it_on_the_way() {
    for flags in [NORMAL, NORMAL | 4] {
        let mut driver = fixture();
        let graph = Arc::get_mut(&mut driver.graph).unwrap();
        graph.transitions.insert(3, state(1, &[5], vec![]));
        graph.transitions.insert(5, state(0x101, &[], vec![]));
        let mut out = Frame::default();
        subscribe(&mut driver);
        assert_eq!(driver.request(22, 5, flags, &mut out), 0);
        events(&mut out);
        for (current, seen) in [
            (2, vec![]),
            (3, vec![(3, 3), (7, 2), (5, 22)]),
            (5, vec![(3, 5), (7, 2), (5, 22), (11, 22), (11, 5)]),
        ] {
            assert!(driver.advance(&mut out, |_| true, || 0.));
            assert_eq!(driver.actors[&22].current, current);
            assert_eq!(events(&mut out), seen);
        }
        // Closed to every path once it is explicit too.
        let graph = Arc::get_mut(&mut driver.graph).unwrap();
        graph.transitions.get_mut(&3).unwrap().flags = 0x101;
        assert_eq!(next_edge(graph, 1, 5, Way::ToTarget), None);
    }
}

#[test]
fn a_restored_playing_actor_without_a_live_clip_does_not_wait_for_it() {
    // Saved mid-edge with the playing control word, but no controller of
    // this session runs its clip. A queued request must still be reached.
    let mut driver = fixture();
    let DriverSource::Saved(saved) = &mut driver.source else {
        unreachable!()
    };
    saved.actors[0].states = [2, 2, 0, 3, 3, 3];
    saved.actors[0].flags = NORMAL;
    saved.actors[0].control = 2;
    let mut out = Frame::default();
    subscribe(&mut driver);
    assert_eq!(driver.request(22, 4, 0x1c0, &mut out), 0);
    assert!(events(&mut out).is_empty());
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 3);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 4);
    assert_eq!(
        events(&mut out),
        [(3, 3), (7, 2), (5, 22), (3, 4), (7, 2), (5, 22)]
    );
}

fn restored_playing_in_public_state() -> SavedDriver {
    let mut driver = fixture();
    let DriverSource::Saved(saved) = &mut driver.source else {
        unreachable!()
    };
    saved.actors[0].states = [3, 3, 0, 0, 3, 0];
    saved.actors[0].flags = NORMAL;
    saved.actors[0].control = 2;
    subscribe(&mut driver);
    driver
}

#[test]
fn a_restored_wait_in_a_public_state_completes_it_before_the_next_state() {
    let mut driver = restored_playing_in_public_state();
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 4, 0x1c0, &mut out), 0);
    assert_eq!(events(&mut out), [(10, 22), (10, 4)]);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(events(&mut out), [(7, 2), (5, 22), (3, 4), (7, 2), (5, 22)]);
}

#[test]
fn an_interrupting_request_ends_a_restored_wait_without_completing_it() {
    let mut driver = restored_playing_in_public_state();
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 4, INTERRUPT | NORMAL, &mut out), 0);
    out.events.clear();
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(events(&mut out), [(3, 4), (7, 2), (5, 22)]);
}

#[test]
fn an_active_actor_keeps_its_tracks_without_losing_the_owners_following_actions() {
    let mut driver = fixture();
    driver.set_actor(23, 802);
    let stop = |actor| Action::Animate {
        ik: Default::default(),
        links: Vec::new(),
        actor: Some(actor),
        clip: None,
        mask: None,
        flags: 0,
        priority: 0,
        blend: [0; 2],
        speed: 1f32.to_bits(),
    };
    let mut branch = state(
        3,
        &[],
        vec![
            Action::Mirror {
                actor: 23,
                enabled: true,
                links: vec![1, 2],
            },
            stop(23),
            stop(22),
        ],
    );
    branch.roots = vec![0];
    Arc::get_mut(&mut driver.graph)
        .unwrap()
        .transitions
        .insert(1, branch);
    let mut out = Frame::default();
    assert!(driver.enter(22, 1, &mut out).is_ok());
    assert!(driver.enter(23, 3, &mut out).is_ok());
    assert!(driver.advance(&mut out, |object| object == 801, || 0.));
    assert!(!driver.mirrored.contains(&23));
    assert!(matches!(
        &*out.changes,
        [TrackChange::Stop { object: 801, .. }]
    ));
    assert_eq!(driver.actors[&23].current, 3);
}

#[test]
fn independent_tracks_depend_on_the_machine_and_the_actual_state_of_the_other_actor() {
    let mut driver = fixture();
    assert!(driver.can_control(22, 22));
    assert!(!driver.can_control(23, 22));
    assert!(driver.can_control(22, 23));
    let DriverSource::Saved(saved) = &mut driver.source else {
        unreachable!()
    };
    saved.actors[0].states = [0, 0, 0, 0, 0, 3];
    assert!(!driver.can_control(23, 22));
    driver.actors.insert(
        22,
        Playback {
            pending: 2,
            ..Playback::default()
        },
    );
    assert!(driver.can_control(23, 22));
    driver.actors.get_mut(&22).unwrap().current = 1;
    assert!(!driver.can_control(23, 22));
    Arc::get_mut(&mut driver.graph).unwrap().flags = 0x100;
    assert!(!driver.can_control(23, 22));
    Arc::get_mut(&mut driver.graph).unwrap().flags |= CONTROL_ACTIVE_ACTORS;
    assert!(driver.can_control(23, 22));
}

#[test]
fn synchronized_runtime_entry_allows_group_control_until_an_independent_entry() {
    let mut source = fixture();
    Arc::get_mut(&mut source.graph)
        .unwrap()
        .transitions
        .get_mut(&3)
        .unwrap()
        .flags |= SYNC;
    let mut driver = SavedDriver::new_runtime(source.definition().0, source.graph, 0);
    let mut out = Frame::default();
    assert!(driver.enter(22, 1, &mut out).is_ok());
    assert!(!driver.can_control(23, 22));
    assert!(driver.enter(23, 3, &mut out).is_ok());
    assert!(driver.can_control(23, 22));
    assert!(driver.enter(23, 1, &mut out).is_ok());
    assert!(!driver.can_control(23, 22));
}

#[test]
fn implicit_play_and_stop_follow_each_entering_actor() {
    let mut driver = fixture();
    Arc::get_mut(&mut driver.graph).unwrap().flags = CONTROL_ACTIVE_ACTORS;
    driver.set_actor(23, 802);
    driver.mirrored.insert(23);
    let play = |actor, clip| Action::Animate {
        ik: Default::default(),
        actor,
        clip,
        mask: None,
        flags: 0,
        priority: 0,
        blend: [0; 2],
        speed: 1f32.to_bits(),
        links: vec![],
    };
    let clip = ClipSource::Key(Tgi {
        type_id: oh_formats::types::CLIP,
        group: 0,
        instance: 99,
    });
    let actions = state(
        3,
        &[],
        vec![
            play(None, Some(clip)),
            play(None, None),
            play(Some(22), None),
        ],
    );
    for (owner, bound) in [(22, 801), (23, 802)] {
        let mut changes = Vec::new();
        assert_eq!(
            driver.decide(owner, &actions, &mut changes, &|_| true, &mut || 0.),
            Some(None)
        );
        let [TrackChange::Play { object, ticket, .. }, TrackChange::Stop {
            object: stopped, ..
        }, TrackChange::Stop {
            object: explicit, ..
        }] = changes.as_slice()
        else {
            panic!("expected one play and two stops")
        };
        assert_eq!((*object, *stopped, *explicit), (bound, bound, 801));
        assert_eq!(ticket.mirrored, owner == 23);
    }
    // A deleted object leaves its role declared. Other roles still run.
    let mut changes = Vec::new();
    assert_eq!(
        driver.decide(23, &actions, &mut changes, &|id| id == 801, &mut || 0.),
        Some(None)
    );
    assert!(matches!(
        changes.as_slice(),
        [TrackChange::Stop { object: 801, .. }]
    ));
}

fn playback(instance: Option<u64>, links: &[u32]) -> Action {
    Action::Animate {
        ik: Default::default(),
        actor: None,
        clip: instance.map(|instance| {
            ClipSource::Key(Tgi {
                type_id: oh_formats::types::CLIP,
                group: 0,
                instance,
            })
        }),
        mask: None,
        flags: 4,
        priority: 71,
        blend: [0; 2],
        speed: 1f32.to_bits(),
        links: links.to_vec(),
    }
}

#[test]
fn play_stop_and_replacement_share_the_entry_but_next_waits_for_the_last_track() {
    let mut driver = fixture();
    let mut branch = state(
        3,
        &[3],
        vec![
            playback(Some(11), &[1]),
            playback(None, &[2]),
            playback(Some(12), &[3]),
            Action::Next(3),
        ],
    );
    branch.roots = vec![0];
    Arc::get_mut(&mut driver.graph)
        .unwrap()
        .transitions
        .insert(2, branch);
    let mut frame = Frame::default();
    assert!(driver.enter(22, 2, &mut frame).is_ok());
    assert!(driver.advance(&mut frame, |_| true, || 0.));
    let [TrackChange::Play {
        object: 801,
        priority: 71,
        ticket: first,
        ..
    }, TrackChange::Stop {
        object: 801,
        priority: 71,
        ..
    }, TrackChange::Play {
        object: 801,
        priority: 71,
        ticket: last,
        ..
    }] = frame.changes.as_slice()
    else {
        panic!("the selected actions must run together in link order")
    };
    let actor = &driver.actors[&22];
    assert_eq!((actor.current, actor.pending), (2, 3));
    let track = actor.tracks[&(801, 71)].upgrade().unwrap();
    assert!(Arc::ptr_eq(&track, last));
    assert!(!Arc::ptr_eq(&track, first));
    frame.changes.clear();
    assert!(driver.advance(&mut frame, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 2);
    assert!(frame.changes.is_empty());
    drop(track);
    assert!(driver.advance(&mut frame, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 3);
}

/// Every object is live; `bare` has no Animation component.
struct Unanimated {
    bare: u64,
}

impl props::Scene for Unanimated {
    fn live(&self, _: u64) -> bool {
        true
    }
    fn random(&mut self) -> f64 {
        0.
    }
    fn create_prop(&mut self, _: u64, _: Tgi, _: Option<&str>) -> props::PropOutcome {
        unreachable!("no object factory")
    }
    fn retire_prop(&mut self, _: u64) {
        unreachable!("no owned objects")
    }
    fn lacks_animation(&self, guid: u64) -> bool {
        guid == self.bare
    }
}

/// A scene whose install lacks every prop object; counts the lookups.
struct NoProps(u32);

impl props::Scene for NoProps {
    fn live(&self, _: u64) -> bool {
        true
    }
    fn random(&mut self) -> f64 {
        0.
    }
    fn create_prop(&mut self, _: u64, _: Tgi, _: Option<&str>) -> props::PropOutcome {
        self.0 += 1;
        props::PropOutcome::Absent
    }
    fn retire_prop(&mut self, _: u64) {
        unreachable!("nothing was created")
    }
}

#[test]
fn a_prop_whose_resource_is_not_found_creates_nothing_and_the_pass_goes_on() {
    let mut driver = fixture();
    let resource = Tgi {
        type_id: 0x139f_7591,
        group: 0,
        instance: 5,
    };
    let prop = |actor| Action::Prop {
        actor: Some(actor),
        parameter: None,
        resource,
        links: vec![],
    };
    // Role 22 holds an object the caller bound; role 23 is empty.
    let mut branch = state(0, &[3], vec![prop(23), prop(22), Action::Next(3)]);
    branch.roots = vec![0, 1, 2];
    let mut changes = Vec::new();
    let mut scene = NoProps(0);
    assert_eq!(
        driver
            .decide_in(22, &branch, &mut changes, &mut scene)
            .map(|decision| decision.next),
        Ok(Some(3))
    );
    // Only the empty role asked for an object.
    assert_eq!(scene.0, 1);
    assert!(!driver.bindings.contains_key(&23));
    assert_eq!(driver.bindings[&22], 801);
    // The empty role became the driver's own before the lookup, so the
    // object a caller binds to it afterwards is destroyed when displaced.
    assert_eq!(driver.set_actor(23, 900), None);
    assert_eq!(driver.set_actor(23, 0), Some(900));
    assert_eq!(driver.set_actor(22, 0), None);
    assert_eq!(
        Check::NextState(0x63).to_string(),
        "SNSN.undeclared_state next=00000063"
    );
}

#[test]
fn play_on_an_object_without_animation_is_skipped_and_not_awaited() {
    let mut driver = fixture();
    let mut branch = state(3, &[3], vec![playback(Some(11), &[]), Action::Next(3)]);
    branch.roots = vec![0, 1];
    Arc::get_mut(&mut driver.graph)
        .unwrap()
        .transitions
        .insert(2, branch);
    let mut frame = Frame::default();
    let mut scene = Unanimated { bare: 801 };
    assert!(driver.enter(22, 2, &mut frame).is_ok());
    assert!(driver.advance_in(&mut frame, &mut scene).is_ok());
    assert!(frame.changes.is_empty());
    let actor = &driver.actors[&22];
    assert_eq!((actor.current, actor.pending), (2, 3));
    assert!(!actor.playing && actor.tracks.is_empty());
    assert_eq!(actor.last_played, 0);
    assert!(driver.advance_in(&mut frame, &mut scene).is_ok());
    assert_eq!(driver.actors[&22].current, 3);
}

#[test]
fn pending_links_coalesce_but_visited_nodes_can_be_selected_again() {
    let mut driver = fixture();
    let mut branch = state(
        3,
        &[],
        vec![
            playback(None, &[0, 2, 1, 2]),
            Action::Select {
                parameter: 10,
                cases: vec![(17, vec![2, 3])],
            },
            playback(None, &[3]),
            Action::Next(4),
        ],
    );
    branch.roots = vec![0];
    // A self link and repeated links to pending nodes have no effect.
    // The selection of node 1 can enqueue node 2 again after its first turn.
    assert_eq!(
        driver.select_actions(22, &branch, &mut || 0.).unwrap(),
        [0, 2, 1, 3, 2, 3]
    );
    driver.set_param(10, 13);
    assert_eq!(
        driver.select_actions(22, &branch, &mut || 0.).unwrap(),
        [0, 2, 1, 3]
    );
}

/// Enters a state whose only root is a `Rand` node and names the branch taken.
fn branches(
    driver: &mut SavedDriver,
    role: u32,
    flags: u32,
    weights: &[f32],
    draws: &[f64],
) -> Vec<u32> {
    let mut nodes = vec![Action::Random {
        flags,
        choices: (1..)
            .zip(weights)
            .map(|(link, w)| (w.to_bits(), vec![link]))
            .collect(),
    }];
    nodes.extend(weights.iter().map(|_| playback(None, &[])));
    let mut state = state(3, &[], nodes);
    state.roots = vec![0];
    let mut draws = draws.iter().copied();
    let mut taken = Vec::new();
    while draws.len() != 0 {
        taken.push(
            driver
                .select_actions(role, &state, &mut || draws.next().unwrap())
                .unwrap()[1],
        );
    }
    taken
}

#[test]
fn a_random_node_with_the_repeat_flag_never_takes_a_branch_twice_in_a_row() {
    let mut driver = fixture();
    // Draws run from the last branch down. The first pass has no history;
    // later ones share the weight of the two branches not taken last.
    let taken = branches(&mut driver, 22, 1, &[1., 1., 1.], &[0.; 4]);
    assert_eq!(taken, [3, 2, 3, 2]);
    // A single branch is all there is, flag or not.
    assert_eq!(branches(&mut fixture(), 22, 1, &[1.], &[0.5; 2]), [1, 1]);
}

#[test]
fn a_rare_random_branch_waits_for_other_branches_before_it_returns() {
    // The last branch weighs a tenth, so it stays away for two choices: the
    // third and fourth draws of zero are rejected and drawn again.
    let draws = [0., 0., 0.5, 0., 0.5, 0.];
    let weights = [9., 9., 2.];
    assert_eq!(
        branches(&mut fixture(), 22, 0, &weights, &draws),
        [3, 2, 2, 3]
    );
    // Without the flag a common branch may repeat at once.
    assert_eq!(
        branches(&mut fixture(), 22, 0, &[1., 1.], &[0.; 3]),
        [2, 2, 2]
    );
}

#[test]
fn each_role_remembers_its_own_random_branches() {
    let mut driver = fixture();
    assert_eq!(branches(&mut driver, 22, 1, &[1., 1.], &[0.]), [2]);
    assert_eq!(branches(&mut driver, 23, 1, &[1., 1.], &[0.]), [2]);
    assert_eq!(branches(&mut driver, 22, 1, &[1., 1.], &[0.]), [1]);
}

#[test]
fn the_rarer_a_random_branch_the_longer_it_stays_away() {
    let choices = |weights: [f32; 2]| weights.map(|w| (w.to_bits(), Vec::new()));
    // Percent of the last branch and how many latest choices bar it.
    for (share, depth) in [
        (4., 4),
        (5., 3),
        (9., 3),
        (10., 2),
        (14., 2),
        (15., 1),
        (19., 1),
        (20., 0),
    ] {
        for age in 0..4 {
            let mut recent = NO_BRANCHES;
            recent[age] = 1;
            let mut draws = [0., 0.99].into_iter();
            let branch =
                random_branch(0, &choices([100. - share, share]), &mut recent, &mut || {
                    draws.next().unwrap()
                });
            assert_eq!(branch.unwrap() == 1, age >= depth, "{share} {age}");
        }
    }
    // The flag bars the last branch, so the rare one may not wait for more
    // choices than there are other branches.
    let mut recent = [0, 1, 0, 1];
    let branch = random_branch(1, &choices([97., 3.]), &mut recent, &mut || 0.);
    assert_eq!(branch.ok(), Some(1));
    assert_eq!(recent, [1, 0, 1, 0]);
}

#[test]
fn a_reset_keeps_the_history_of_random_branches() {
    let mut driver = fixture();
    assert_eq!(branches(&mut driver, 22, 1, &[1., 1.], &[0.]), [2]);
    driver.request(22, RESET, 0, &mut Frame::default());
    assert_eq!(branches(&mut driver, 22, 1, &[1., 1.], &[0.]), [1]);
}

#[test]
fn random_exit_can_revisit_playback_without_committing_an_endless_cycle() {
    let mut driver = fixture();
    let mut branch = state(
        3,
        &[],
        vec![
            playback(Some(11), &[1]),
            Action::Random {
                flags: 0,
                choices: vec![(1f32.to_bits(), vec![0]), (1f32.to_bits(), vec![2])],
            },
            playback(None, &[]),
        ],
    );
    branch.roots = vec![0];
    let mut random = [0.8, 0.7, 0.2].into_iter();
    assert_eq!(
        driver
            .select_actions(22, &branch, &mut || random.next().unwrap())
            .unwrap(),
        [0, 1, 0, 1, 0, 1, 2]
    );
    let mut changes = Vec::new();
    assert!(driver
        .decide(22, &branch, &mut changes, &|_| true, &mut || 0.9)
        .is_none());
    assert!(changes.is_empty());
}

#[test]
fn an_unassigned_role_preserves_peer_tracks_and_its_own_continuations() {
    let mut driver = fixture();
    let mut branch = state(
        3,
        &[],
        vec![
            playback(Some(11), &[1]),
            playback(Some(12), &[2]),
            playback(None, &[3]),
            Action::Next(4),
        ],
    );
    branch.roots = vec![0];
    for index in [1, 2] {
        let Action::Animate { actor, .. } = branch.nodes.get_mut(&index).unwrap() else {
            unreachable!()
        };
        *actor = Some(23);
    }
    for binding in [None, Some(0), Some(802)] {
        if let Some(id) = binding {
            driver.set_actor(23, id);
        }
        let mut changes = Vec::new();
        assert_eq!(
            driver.decide(22, &branch, &mut changes, &|id| id == 801, &mut || 0.),
            Some(Some(4))
        );
        assert!(matches!(
            changes.as_slice(),
            [TrackChange::Play { object: 801, .. }]
        ));
    }
}

#[test]
fn an_undeclared_successor_does_not_publish_an_earlier_play_or_mirror() {
    let mut driver = fixture();
    let mut branch = state(
        3,
        &[],
        vec![
            playback(Some(11), &[1]),
            Action::Mirror {
                actor: 22,
                enabled: true,
                links: vec![2],
            },
            playback(None, &[]),
        ],
    );
    branch.roots = vec![0];
    if let Action::Animate { actor, .. } = branch.nodes.get_mut(&2).unwrap() {
        *actor = Some(24);
    }
    let mut changes = vec![TrackChange::StopAll { object: 888 }];
    assert!(driver
        .decide(22, &branch, &mut changes, &|id| id == 801, &mut || 0.)
        .is_none());
    assert_eq!(changes, [TrackChange::StopAll { object: 888 }]);
    assert!(!driver.mirrored.contains(&22));
}

#[test]
fn mirror_is_per_actor_and_saved_before_linked_play_nodes() {
    let source = fixture();
    let DriverSource::Saved(mut saved) = source.source else {
        unreachable!()
    };
    saved.actors[0].version |= 2;
    let mut driver = SavedDriver::new(saved, source.graph).unwrap();
    let mut branch = state(
        3,
        &[],
        vec![
            Action::Mirror {
                actor: 23,
                enabled: true,
                links: vec![1],
            },
            Action::Animate {
                ik: Default::default(),
                actor: Some(22),
                clip: Some(ClipSource::Key(Tgi {
                    type_id: oh_formats::types::CLIP,
                    group: 0,
                    instance: 99,
                })),
                mask: None,
                flags: 0,
                priority: 0,
                blend: [0; 2],
                speed: 1f32.to_bits(),
                links: vec![],
            },
        ],
    );
    branch.roots = vec![0];
    let sample = |driver: &mut SavedDriver, state: &State| {
        let mut changes = Vec::new();
        assert!(driver
            .decide(22, state, &mut changes, &|_| true, &mut || 0.)
            .is_some());
        let [TrackChange::Play { ticket, .. }] = changes.as_slice() else {
            unreachable!()
        };
        Arc::clone(ticket)
    };
    let previous = sample(&mut driver, &branch);
    assert!(previous.mirrored);
    branch.nodes.insert(
        0,
        Action::Mirror {
            actor: 22,
            enabled: false,
            links: vec![1],
        },
    );
    assert!(!sample(&mut driver, &branch).mirrored);
    assert!(previous.mirrored);
    assert!(driver.mirrored.contains(&23));
}

#[test]
fn request_priority_is_inherited_unless_the_node_overrides_it() {
    let mut driver = fixture();
    let stop = |flags| Action::Animate {
        ik: Default::default(),
        actor: Some(22),
        clip: None,
        mask: None,
        flags,
        priority: 999,
        blend: [0; 2],
        speed: 1_f32.to_bits(),
        links: vec![],
    };
    Arc::get_mut(&mut driver.graph)
        .unwrap()
        .transitions
        .insert(2, state(0, &[3], vec![stop(0), stop(4)]));
    let mut out = Frame::default();
    assert_eq!(driver.default_priority(), 0);
    assert_eq!(driver.request(22, 3, 7 << 12, &mut out), 0);
    assert_eq!(driver.request(22, 3, 8 << 12, &mut out), 0);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.default_priority(), 0);
    assert_eq!(
        out.changes,
        [
            TrackChange::Stop {
                object: 801,
                priority: 7,
                turn: Turn::AtOnce,
            },
            TrackChange::Stop {
                object: 801,
                priority: 999,
                turn: Turn::AtOnce,
            }
        ]
    );
}

#[cfg(native_stubs)]
#[test]
#[ignore = "uses installed JAZZ graphs and animation packages"]
fn installed_paired_transition_resolves_both_keys() -> Result<()> {
    let vfs = crate::resources::player_vfs()?;
    let (key, graph) = vfs
        .iter_type(oh_formats::save_native::sacs::GRAPH_TYPE)
        .find_map(|entry| {
            let graph =
                oh_formats::save_native::sacs::parse_graph_definitions(&vfs.read(&entry).ok()?)
                    .ok()?;
            (graph.name == 0xa8f2_cc5e).then_some((entry.tgi(), Arc::new(graph)))
        })
        .context("paired state machine")?;
    let mut driver = SavedDriver::new_runtime(key, Arc::clone(&graph), -2);
    for (actor, object) in [(0x050c_5d67, 701), (0x050c_5d66, 702)] {
        driver.set_actor(actor, object);
    }
    let mut changes = Vec::new();
    for state in [0x4c7c_d393, 0x9a9d_c2f7] {
        driver
            .decide(
                0x050c_5d67,
                &graph.transitions[&state],
                &mut changes,
                &|_| true,
                &mut || 0.,
            )
            .context("paired playback")?;
    }
    assert_eq!(changes.len(), 2);
    for change in changes {
        let TrackChange::Play { clip, .. } = change else {
            anyhow::bail!("expected a clip on each actor")
        };
        let mut originals = graph
            .transitions
            .values()
            .flat_map(|state| state.nodes.values())
            .filter_map(|action| match action {
                Action::Animate {
                    clip: Some(ClipSource::Key(key)),
                    ..
                } => Some(key.instance),
                _ => None,
            });
        assert!(originals.any(|base| (base ^ clip.instance) << 16 == 0));
        let entry = vfs.get(&clip).with_context(|| format!("missing {clip}"))?;
        let bytes = vfs.read(&entry)?;
        assert!(oh_formats::clip::parse(&bytes)?.frame_count > 1);
    }
    Ok(())
}

#[test]
#[ignore = "uses local JAZZ package"]
fn installed_playback_roots_select_their_linked_actions_on_entry() -> Result<()> {
    use oh_formats::save_native::sacs;
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&root).join("Game/Bin/Jazz/JazzData.package"))?;
    let mut plays = 0;
    let mut stops = 0;
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == sacs::GRAPH_TYPE)
    {
        let graph = Arc::new(sacs::parse_graph_definitions(&package.read(entry)?)?);
        // Every declared state of the install has a readable decision graph.
        assert_eq!(graph.transitions.len(), graph.states.len(), "{}", entry.tgi);
        let mut driver = SavedDriver::new_runtime(entry.tgi, Arc::clone(&graph), -2);
        for state in graph.transitions.values() {
            let selected = driver.select_actions(22, state, &mut || 0.5);
            if state.roots.is_empty() {
                assert_eq!(selected, Ok(vec![]));
            }
            for root in &state.roots {
                let Action::Animate { clip, links, .. } = &state.nodes[root] else {
                    continue;
                };
                if links.is_empty() {
                    continue;
                }
                let plan = selected
                    .as_ref()
                    .ok()
                    .context("playback continuation plan")?;
                assert!(links.iter().all(|link| plan.contains(link)));
                if clip.is_some() {
                    plays += 1;
                } else {
                    stops += 1;
                }
            }
        }
    }
    assert!(plays > 0 && stops > 0);
    Ok(())
}

#[test]
#[ignore = "uses local JAZZ package"]
fn installed_stop_node_and_restored_destinations_drive_real_transitions() -> Result<()> {
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&root).join("Game/Bin/Jazz/JazzData.package"))?;
    let graph = |instance| -> Result<(Tgi, Arc<GraphDefinitions>)> {
        let entry = package
            .entries()
            .iter()
            .find(|entry| {
                entry.tgi.type_id == oh_formats::save_native::sacs::GRAPH_TYPE
                    && entry.tgi.group == 0
                    && entry.tgi.instance == instance
            })
            .context("installed graph")?;
        Ok((
            entry.tgi,
            Arc::new(oh_formats::save_native::sacs::parse_graph_definitions(
                &package.read(entry)?,
            )?),
        ))
    };
    let x = 0x050c_5d67;
    let (key, facial) = graph(0xf145_7201_34d0_738e)?;
    let mut out = Frame::default();
    let mut runtime = SavedDriver::new_runtime(key, facial, -2);
    assert_eq!(runtime.default_priority(), 17_500);
    runtime.set_actor(x, 801);
    assert!(runtime.enter(x, 0x8d31_b469, &mut out).is_ok());
    assert!(runtime.advance(&mut out, |_| true, || 0.));
    assert_eq!(runtime.request(x, 0x490f_64f3, 0x46, &mut out), 0);
    assert!(runtime.advance(&mut out, |_| true, || 0.));
    assert!(matches!(
        out.changes.as_slice(),
        [TrackChange::Stop {
            object: 801,
            priority: 17_500,
            ..
        }]
    ));
    assert!(!runtime.needs_update());

    let restored = |key: Tgi, graph, states, control| -> Result<SavedDriver> {
        let DriverSource::Saved(mut saved) = fixture().source else {
            unreachable!()
        };
        saved.graph = key;
        saved.priority = Some(-2);
        saved.actors[0].name = x;
        saved.actors[0].states = states;
        saved.actors[0].control = control;
        saved.actors[0].flags = NORMAL;
        SavedDriver::new(saved, graph)
    };
    let (key, definition) = graph(0xcb18_c9d8_cfdf_5df2)?;
    let exit = 0xa048_2d0d;
    let mut interrupted = restored(
        key,
        definition,
        [
            0x7cde_e9ea,
            0x7cde_e9ea,
            0x2270_6ee3,
            0x2270_6ee3,
            0x2270_6ee3,
            0,
        ],
        1,
    )?;
    subscribe(&mut interrupted);
    assert_eq!(interrupted.request(x, exit, 0x845, &mut out), 0);
    // The only way out leads through the loop state.
    assert!(interrupted.advance(&mut out, |_| true, || 0.));
    assert_eq!(interrupted.actors[&x].current, 0x2270_6ee3);
    assert!(interrupted.advance(&mut out, |_| true, || 0.));
    assert!(!interrupted.needs_update());
    assert_eq!(
        events(&mut out),
        [
            (10, x),
            (10, exit),
            (3, 0x2270_6ee3),
            (7, 0),
            (5, x),
            (3, exit),
            (7, 0),
            (5, x),
            (11, x),
            (11, exit)
        ]
    );

    let (key, definition) = graph(0xe9a2_077e_d456_29ff)?;
    let destination = 0x7c34_5e4e;
    let mut new_actor = SavedDriver::new_runtime(key, Arc::clone(&definition), -2);
    new_actor.set_actor(x, 802);
    assert!(new_actor.enter(x, exit, &mut out).is_ok());
    assert!(new_actor.advance(&mut out, |_| true, || 0.));
    assert_eq!(new_actor.actors[&x].current, exit);
    let mut restored = restored(key, definition, [exit, 0xc7ca_73ea, 0, 0, exit, 0], 0)?;
    subscribe(&mut restored);
    assert_eq!(restored.request(x, destination, 0x1c0, &mut out), 0);
    assert!(restored.advance(&mut out, |_| true, || 0.));
    assert_eq!(
        events(&mut out),
        [(10, x), (10, destination), (3, destination), (7, 2), (5, x)]
    );
    assert_eq!(restored.actors[&x].current, destination);
    assert!(restored.needs_update());
    // Follow the parameter selection into a weighted node, and resolve
    // the selected action against the actual installed clip directory.
    restored.set_param(0x1dc8_5dfc, 0xa413_5ff7);
    out.changes.clear();
    assert!(restored.advance(&mut out, |_| true, || 0.));
    assert!(restored.advance(&mut out, |_| true, || 0.));
    let [TrackChange::Play {
        object,
        clip,
        priority,
        speed,
        ..
    }] = out.changes.as_slice()
    else {
        anyhow::bail!("expected a single live clip")
    };
    assert_eq!((*object, *priority, *speed), (801, 10_000, 1.));
    let catalog = oh_dbpf::Package::open(
        std::path::Path::new(&root).join("GameData/Shared/Packages/FullBuild0.package"),
    )?;
    let entry = catalog
        .entries()
        .iter()
        .find(|entry| entry.tgi == *clip)
        .context("installed clip")?;
    let bytes = catalog.read(entry)?;
    let data = oh_formats::clip::parse(&bytes)?;
    assert!(data.frame_count > 1 && data.seconds_per_frame > 0.);
    assert!(restored.needs_update());
    assert!(!restored.ready());
    out.changes.clear();
    assert!(restored.advance(&mut out, |_| true, || 0.));
    assert_eq!(restored.actors[&x].current, destination);
    Ok(())
}

#[test]
#[ignore = "uses local JAZZ package"]
fn installed_idle_request_after_a_restored_playing_exit_reaches_standing_idle() -> Result<()> {
    // The Aurora Skies save stores this Sim's idle walker leaving
    // standing_idle for standing, with the playing control word.
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&root).join("Game/Bin/Jazz/JazzData.package"))?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| {
            entry.tgi.type_id == oh_formats::save_native::sacs::GRAPH_TYPE
                && entry.tgi.instance == 0xe9a2_077e_d456_29ff
        })
        .context("installed idle graph")?;
    let graph = Arc::new(oh_formats::save_native::sacs::parse_graph_definitions(
        &package.read(entry)?,
    )?);
    let DriverSource::Saved(mut saved) = fixture().source else {
        unreachable!()
    };
    let (x, standing, standing_idle) = (0x050c_5d67, 0xa048_2d0d, 0x7c34_5e4e);
    saved.graph = entry.tgi;
    saved.priority = Some(-2);
    saved.actors[0].name = x;
    saved.actors[0].states = [0xc7ca_73ea, 0xc7ca_73ea, 0, standing, standing, standing];
    saved.actors[0].flags = NORMAL;
    saved.actors[0].control = 2;
    let mut driver = SavedDriver::new(saved, graph)?;
    subscribe(&mut driver);
    let mut out = Frame::default();
    assert_eq!(driver.request(x, standing_idle, 0x1c0, &mut out), 0);
    for _ in 0..10 {
        assert!(driver.advance(&mut out, |_| true, || 0.));
        if !driver.ready() {
            break;
        }
    }
    let events = events(&mut out);
    assert!(events.iter().all(|&(subtype, _)| subtype != 4));
    let arrived = events
        .iter()
        .position(|&event| event == (3, standing_idle))
        .context("standing_idle entered")?;
    assert!(events[arrived..].contains(&(5, x)));
    Ok(())
}

#[test]
#[ignore = "uses local JAZZ package"]
fn installed_idle_stops_a_frame_in_standing_idle_before_its_named_clip() -> Result<()> {
    // A child created during play: `idle` is acquired at run time, the Sim
    // is on screen. `ChooseStandingIdle` names the clip when standing_idle
    // is entered, and dynamic_idle plays `{AnimationName}` two edges later.
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&root).join("Game/Bin/Jazz/JazzData.package"))?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| {
            entry.tgi.type_id == oh_formats::save_native::sacs::GRAPH_TYPE
                && entry.tgi.instance == 0xe9a2_077e_d456_29ff
        })
        .context("installed idle graph")?;
    let graph = Arc::new(oh_formats::save_native::sacs::parse_graph_definitions(
        &package.read(entry)?,
    )?);
    let (x, standing, standing_idle, dynamic_idle) =
        (0x050c_5d67, 0xa048_2d0d, 0x7c34_5e4e, 0xc9fb_4bdd);
    let (age, child, high_lod, yes, name) = (
        0x1dc8_5dfc,
        0xfff7_5a95,
        0xccef_f7c2,
        0x3a61_89a6,
        0x2f78_b51c,
    );
    let mut driver = SavedDriver::new_runtime(entry.tgi, graph, -2);
    let mut out = Frame::default();
    subscribe(&mut driver);
    driver.set_actor(x, 801);
    driver.set_param(age, child);
    driver.set_param(high_lod, yes);
    assert!(driver.enter(x, standing, &mut out).is_ok());
    let scene = &mut (|_| true, || 0.);
    assert_eq!(driver.run_pass(&mut out, scene, false), Ok(()));
    assert_eq!(driver.request(x, standing_idle, 0x1c0, &mut out), 0);
    events(&mut out);
    assert_eq!(driver.run_pass(&mut out, scene, false), Ok(()));
    assert_eq!(driver.actors[&x].current, standing_idle);
    assert!(events(&mut out).contains(&(3, standing_idle)));
    assert!(driver.needs_update());
    // The managed handler runs between the two frame passes.
    let text: Vec<_> = "a_idle_neutral_loop_1".encode_utf16().collect();
    driver.set_param_text(name, Some(&text))?;
    assert_eq!(driver.run_pass(&mut out, scene, false), Ok(()));
    assert_eq!(driver.actors[&x].current, dynamic_idle);
    assert!(out
        .changes
        .iter()
        .any(|change| matches!(change, TrackChange::Play { .. })));
    Ok(())
}

/// Every CLIP key in the packages under the install folder.
fn installed_clips(root: &str) -> Result<std::collections::HashSet<Tgi>> {
    let mut clips = std::collections::HashSet::new();
    let mut folders = vec![std::path::PathBuf::from(root)];
    while let Some(folder) = folders.pop() {
        for file in std::fs::read_dir(folder)? {
            let path = file?.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "package") {
                let Ok(package) = oh_dbpf::Package::open(&path) else {
                    continue;
                };
                let keys = package.entries().iter().map(|entry| entry.tgi);
                clips.extend(keys.filter(|key| key.type_id == oh_formats::types::CLIP));
            }
        }
    }
    Ok(clips)
}

#[test]
#[ignore = "uses local JAZZ and animation packages"]
fn installed_idle_without_a_clip_name_resolves_the_missing_animation_clip() -> Result<()> {
    // `ChooseStandingIdle` returns before it names the clip for a mourning
    // Sim, so dynamic_idle plays `{AnimationName}` with no text at all.
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&root).join("Game/Bin/Jazz/JazzData.package"))?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| {
            entry.tgi.type_id == oh_formats::save_native::sacs::GRAPH_TYPE
                && entry.tgi.instance == 0xe9a2_077e_d456_29ff
        })
        .context("installed idle graph")?;
    let graph = Arc::new(oh_formats::save_native::sacs::parse_graph_definitions(
        &package.read(entry)?,
    )?);
    let clips = installed_clips(&root)?;
    // No installed clip is named by the empty string, whatever its ages.
    let empty = 0x4bf2_9ce4_8422_2325_u64;
    assert!(clips.iter().all(|key| (key.instance ^ empty) << 16 != 0));
    let (x, standing, standing_idle, dynamic_idle) =
        (0x050c_5d67, 0xa048_2d0d, 0x7c34_5e4e, 0xc9fb_4bdd);
    let (age, child, high_lod, yes) = (0x1dc8_5dfc, 0xfff7_5a95, 0xccef_f7c2, 0x3a61_89a6);
    let mut driver = SavedDriver::new_runtime(entry.tgi, graph, -2);
    let mut out = Frame::default();
    subscribe(&mut driver);
    driver.set_actor(x, 801);
    driver.set_param(age, child);
    driver.set_param(high_lod, yes);
    assert!(driver.enter(x, standing, &mut out).is_ok());
    let scene = &mut (|_| true, || 0.);
    assert_eq!(driver.run_pass(&mut out, scene, false), Ok(()));
    assert_eq!(driver.request(x, standing_idle, 0x1c0, &mut out), 0);
    assert_eq!(driver.run_pass(&mut out, scene, false), Ok(()));
    assert_eq!(driver.actors[&x].current, standing_idle);
    // No handler names the clip between the two frame passes. Without a
    // mounted catalog the pass takes the first key of the empty name.
    assert_eq!(driver.run_pass(&mut out, scene, false), Ok(()));
    assert_eq!(driver.actors[&x].current, dynamic_idle);
    assert!(!driver.ready());
    let states = Arc::clone(&driver.graph);
    let (flags, template) = states.transitions[&dynamic_idle]
        .nodes
        .values()
        .find_map(|node| match node {
            Action::Animate {
                clip: Some(clip @ ClipSource::Template(_)),
                flags,
                ..
            } => Some((*flags, clip)),
            _ => None,
        })
        .context("named Play of dynamic_idle")?;
    let mut tried = Vec::new();
    let clip = driver.resolve_clip(x, x, flags, template, |key| {
        tried.push(*key);
        clips.contains(key)
    });
    let name = |name| crate::clip_ids::clip_instance_from_name(name).unwrap();
    assert_eq!(
        tried.iter().map(|key| key.instance).collect::<Vec<_>>(),
        [
            crate::clip_ids::instance_for_ages(empty, child, 0),
            empty,
            name("c_missingAnimation_demo"),
        ]
    );
    assert_eq!(clip, Ok(tried[2]));
    println!("clips {} missing animation clip {}", clips.len(), tried[2]);
    Ok(())
}

#[test]
fn a_play_whose_name_parameter_has_no_text_looks_up_the_rest_of_the_name() {
    let play = |template: &str| Action::Animate {
        ik: Default::default(),
        actor: Some(22),
        clip: Some(ClipSource::Template(template.to_owned())),
        mask: None,
        flags: 0,
        priority: 0,
        blend: [0; 2],
        speed: 1f32.to_bits(),
        links: vec![],
    };
    // Parameter 13 is declared with a number only, 0x7777 is not declared.
    for (template, name) in [("a_{0xd}_x", "a__x"), ("a_x{0x7777}", "a_x"), ("{0xd}", "")] {
        let mut driver = fixture();
        Arc::get_mut(&mut driver.graph)
            .unwrap()
            .transitions
            .insert(2, state(0, &[3], vec![play(template)]));
        let mut out = Frame::default();
        assert_eq!(driver.request(22, 3, NORMAL | REENTER, &mut out), 0);
        assert_eq!(driver.advance_in(&mut out, &mut (|_| true, || 0.)), Ok(()));
        let clips: Vec<_> = out
            .changes
            .iter()
            .filter_map(|change| match change {
                TrackChange::Play { clip, .. } => Some(clip.instance),
                _ => None,
            })
            .collect();
        assert_eq!(
            clips,
            [crate::clip_ids::clip_instance_for_ages(name, 0, 0).unwrap()]
        );
    }
}

#[test]
fn arrival_in_a_looping_state_ends_a_frame_pass_but_not_a_direct_one() {
    let arrivals = |out: &mut Frame| events(out).iter().filter(|&&e| e == (3, 4)).count();
    for direct in [false, true] {
        let mut driver = fixture();
        subscribe(&mut driver);
        driver.actors.insert(
            22,
            Playback {
                current: 3,
                ..Playback::default()
            },
        );
        let mut out = Frame::default();
        assert_eq!(driver.request(22, 4, NORMAL, &mut out), 0);
        let scene = &mut (|_| true, || 0.);
        assert_eq!(driver.run_pass(&mut out, scene, direct), Ok(()));
        if direct {
            // The loop 4 -> 3 -> 4 goes on within the call: of ten updates
            // each arrival takes two.
            assert_eq!(arrivals(&mut out), 4);
            continue;
        }
        // State 4 nominates state 3 itself, yet the pass stops on arrival.
        assert_eq!(driver.actors[&22].current, 4);
        assert_eq!(arrivals(&mut out), 1);
        assert!(driver.needs_update());
        assert_eq!(driver.run_pass(&mut out, scene, false), Ok(()));
        assert_eq!(driver.actors[&22].current, 4);
        assert_eq!(
            events(&mut out),
            [(3, 3), (7, 2), (5, 22), (3, 4), (7, 2), (5, 22)]
        );
    }
}

#[test]
fn runtime_enter_and_request_share_state_and_allow_a_queued_destination() {
    let graph = fixture().graph;
    let mut driver = SavedDriver::new_runtime(super::super::FACIAL_IDLE, graph, -2);
    let mut out = Frame::default();
    subscribe(&mut driver);
    driver.set_actor(22, 801);
    assert_eq!(driver.request(90, 2, 0, &mut out), -5);
    assert_eq!(driver.request(22, 3, 0, &mut out), -1);
    assert!(driver.enter(22, 1, &mut out).is_ok());
    assert_eq!(driver.request(22, 99, 0, &mut out), -3);
    assert_eq!(driver.request(22, 3, 0, &mut out), 0);
    assert_eq!(events(&mut out), [(10, 22), (10, 1)]);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(events(&mut out), [(3, 1), (7, 2), (5, 22)]);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 3);
    assert!(!driver.needs_update());
}

#[test]
fn one_shot_returns_to_the_previous_request_and_wildcard_observes_active_actors_only() {
    let mut driver = fixture();
    let mut out = Frame::default();
    subscribe(&mut driver);
    assert_eq!(driver.request(0, 3, 0, &mut out), 0);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert!(driver.advance(&mut out, |_| true, || 0.));
    out.events.clear();
    assert_eq!(driver.request(22, 5, 0, &mut out), 0);
    assert_eq!(events(&mut out), [(10, 22), (10, 5), (8, 5)]);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(
        events(&mut out),
        [(9, 3), (10, 22), (10, 3), (3, 5), (7, 2), (5, 22)]
    );
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 3);
    assert_eq!(driver.request(22, 0, 0, &mut out), 0);
}

#[test]
fn clear_and_interrupt_replace_the_saved_loop_and_preserve_the_new_destination() {
    let mut driver = fixture();
    let DriverSource::Saved(saved) = &mut driver.source else {
        unreachable!()
    };
    saved.actors[0].states = [2, 2, 4, 4, 4, 0];
    saved.actors[0].control = 1;
    saved.actors[0].queued_states = vec![(1, 0)];
    let mut out = Frame::default();
    subscribe(&mut driver);
    assert_eq!(driver.request(22, 3, 0x845, &mut out), 0);
    assert_eq!(events(&mut out), [(10, 22), (10, 3)]);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 3);
    assert_eq!(
        events(&mut out),
        [(3, 3), (7, 2), (5, 22), (11, 22), (11, 3)]
    );
    assert!(!driver.needs_update());
}

#[test]
fn a_waiting_request_for_the_looping_state_is_reported_as_silent() {
    let mut driver = fixture();
    subscribe(&mut driver);
    driver.actors.insert(
        22,
        Playback {
            current: 3,
            loop_state: 3,
            ..Playback::default()
        },
    );
    // A yielding managed client registers its one-shot filter first.
    driver.update_event_filter(0, 8, 3, 0);
    let mut out = Frame::default();
    let result = driver.request(22, 3, NORMAL, &mut out);
    assert_eq!(result, 0);
    assert!(driver.silent_wait(result, 22, 3, NORMAL, &out));
    // Without a wait, or without a queue, nobody can sleep on it.
    assert!(!driver.silent_wait(result, 22, 3, NORMAL | NO_WAIT, &out));
    let mut other = Frame::default();
    let result = driver.request(22, 5, NORMAL, &mut other);
    assert_eq!(result, 0);
    assert!(!driver.silent_wait(result, 22, 5, NORMAL, &other));
    driver.attach_queue(None);
    assert!(!driver.silent_wait(0, 22, 3, NORMAL, &out));
}

#[test]
fn a_request_from_a_client_that_does_not_yield_is_not_reported_as_silent() {
    let mut driver = fixture();
    subscribe(&mut driver);
    driver.actors.insert(
        22,
        Playback {
            current: 3,
            loop_state: 3,
            ..Playback::default()
        },
    );
    // `RequestState(yield: false, ...)` registers no filters of its own,
    // so the answer without events leaves nobody asleep.
    let mut out = Frame::default();
    let result = driver.request(22, 3, NORMAL, &mut out);
    assert_eq!(result, 0);
    assert!(out.events.is_empty());
    assert!(!driver.needs_update());
    assert!(!driver.silent_wait(result, 22, 3, NORMAL, &out));
    // A one-shot filter for another state belongs to a different wait.
    driver.update_event_filter(0, 8, 5, 0);
    assert!(!driver.silent_wait(result, 22, 3, NORMAL, &out));
    // A persistent key with the same fields is not the yielding marker.
    driver.update_event_filter(0, 8, 3, 1);
    assert!(!driver.silent_wait(result, 22, 3, NORMAL, &out));
    driver.update_event_filter(0, 8, 3, 0);
    assert!(driver.silent_wait(result, 22, 3, NORMAL, &out));
}

#[test]
fn a_repeated_destination_waiting_on_a_bridge_is_not_silent() {
    let mut driver = fixture();
    subscribe(&mut driver);
    driver.actors.insert(
        22,
        Playback {
            current: 1,
            destination: Some(Request {
                state: 3,
                flags: NORMAL | WAIT_BRIDGE,
            }),
            ..Playback::default()
        },
    );
    let mut out = Frame::default();
    let result = driver.request(22, 3, NORMAL, &mut out);
    assert_eq!(result, 0);
    assert!(!driver.needs_update());
    // The arrival follows the bridge callback, so a waiting client is woken.
    assert!(!driver.silent_wait(result, 22, 3, NORMAL, &out));
}

/// Enters state 2 of the fixture with `nodes` as its decision graph and
/// returns what the pass refused.
fn refused(nodes: Vec<Action>, random: f64) -> Vec<Refusal> {
    let mut driver = fixture();
    Arc::get_mut(&mut driver.graph)
        .unwrap()
        .transitions
        .insert(2, state(0, &[3], nodes));
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 3, NORMAL | REENTER, &mut out), 0);
    let refusals = driver
        .advance_in(&mut out, &mut (|_| true, || random))
        .expect_err("the decision must be refused");
    assert!(!driver.needs_update());
    refusals
}

fn refusal(node: Option<u32>, check: Check) -> Vec<Refusal> {
    vec![Refusal {
        actor: 22,
        object: 801,
        current: 1,
        state: 2,
        target: 3,
        flags: NORMAL | REENTER,
        node,
        check,
    }]
}

#[test]
fn a_refused_decision_names_its_node_and_check() {
    let random = |weights: &[f32]| Action::Random {
        flags: 0,
        choices: weights.iter().map(|w| (w.to_bits(), vec![])).collect(),
    };
    let animate = |actor, clip: Option<ClipSource>, speed: f32| Action::Animate {
        ik: Default::default(),
        actor: Some(actor),
        clip,
        mask: None,
        flags: 0,
        priority: 0,
        blend: [0; 2],
        speed: speed.to_bits(),
        links: vec![],
    };
    let key = ClipSource::Key(Tgi {
        type_id: oh_formats::types::CLIP,
        group: 0,
        instance: 1,
    });
    let cases = [
        (vec![Action::Next(99)], Check::NextState(99)),
        (
            vec![Action::Select {
                parameter: 77,
                cases: vec![],
            }],
            Check::SelectParameter(77),
        ),
        (vec![random(&[1., -1.])], Check::RandomWeight),
        (vec![random(&[])], Check::RandomChoice),
        (
            vec![animate(77, None, 1.)],
            Check::Actor {
                play: false,
                actor: 77,
            },
        ),
        (
            vec![animate(22, Some(key), f32::NAN)],
            Check::Speed(f32::NAN.to_bits()),
        ),
        (
            vec![animate(
                22,
                Some(ClipSource::Template("a_{0xd_x".to_owned())),
                1.,
            )],
            Check::Clip {
                actor: 22,
                check: "clip_template_brace",
            },
        ),
    ];
    for (nodes, check) in cases {
        assert_eq!(refused(nodes, 0.), refusal(Some(0), check));
    }
}

#[test]
fn a_refused_decision_names_the_node_reached_through_links() {
    let mut first = playback(None, &[1]);
    if let Action::Animate { actor, .. } = &mut first {
        *actor = Some(22);
    }
    let mut nodes = state(0, &[3], vec![first, Action::Next(99)]);
    nodes.roots = vec![0];
    let mut driver = fixture();
    Arc::get_mut(&mut driver.graph)
        .unwrap()
        .transitions
        .insert(2, nodes);
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 3, NORMAL | REENTER, &mut out), 0);
    assert_eq!(
        driver.advance_in(&mut out, &mut (|_| true, || 0.)),
        Err(refusal(Some(1), Check::NextState(99)))
    );
}

#[test]
fn a_state_without_a_read_decision_graph_is_named_on_entry_and_on_the_way() {
    let mut driver = fixture();
    Arc::get_mut(&mut driver.graph)
        .unwrap()
        .transitions
        .remove(&2);
    let mut out = Frame::default();
    assert_eq!(
        driver.enter(22, 2, &mut out),
        Err(Refusal {
            actor: 22,
            object: 801,
            current: 0,
            state: 2,
            target: 2,
            flags: NORMAL,
            node: None,
            check: Check::StateGraph,
        })
    );
    // A destination behind it has no path, so nothing is entered or refused.
    assert_eq!(driver.request(22, 3, NORMAL | REENTER, &mut out), 0);
    assert_eq!(driver.advance_in(&mut out, &mut (|_| true, || 0.)), Ok(()));
    // Requested itself, the state is reached and its entry refused.
    assert_eq!(driver.request(22, 2, NORMAL | CLEAR, &mut out), 0);
    let refusals = driver
        .advance_in(&mut out, &mut (|_| true, || 0.))
        .unwrap_err();
    assert_eq!(refusals.len(), 1);
    assert_eq!(
        (refusals[0].state, refusals[0].target, refusals[0].check),
        (2, 2, Check::StateGraph)
    );
}

#[test]
fn a_refusal_prints_every_input_in_one_line() {
    let line = Refusal {
        actor: 0x050c_5d67,
        object: 0x8b09_0051_4bb8_3d20,
        current: 0xa048_2d0d,
        state: 0xc7ca_73ea,
        target: 0xd1fe_865e,
        flags: 0x1c0,
        node: Some(0x1000_0005),
        check: Check::Clip {
            actor: 0x050c_5d66,
            check: "clip_template_brace",
        },
    }
    .to_string();
    assert_eq!(
        line,
        "actor=050C5D67 object=8B0900514BB83D20 current=A0482D0D state=C7CA73EA \
         target=D1FE865E flags=000001C0 node=10000005 \
         check=Play.clip_template_brace role=050C5D66"
    );
}

/// The fixture with a clip in state 1, entered by role 22. The clip runs
/// as long as the returned frame keeps its change.
fn playing_in_the_first_state(flags: u32) -> (SavedDriver, Frame) {
    let mut graph = fixture().graph;
    let play = Action::Animate {
        ik: Default::default(),
        actor: None,
        clip: Some(ClipSource::Key(Tgi {
            type_id: oh_formats::types::CLIP,
            group: 0,
            instance: 99,
        })),
        mask: None,
        flags: 0,
        priority: 0,
        blend: [0; 2],
        speed: 1f32.to_bits(),
        links: vec![],
    };
    Arc::get_mut(&mut graph)
        .unwrap()
        .transitions
        .insert(1, state(flags, &[2], vec![play]));
    let mut driver = SavedDriver::new_runtime(super::super::FACIAL_IDLE, graph, -2);
    subscribe(&mut driver);
    driver.set_actor(22, 801);
    let mut out = Frame::default();
    assert!(driver.enter(22, 1, &mut out).is_ok());
    (driver, out)
}

fn step(driver: &mut SavedDriver, out: &mut Frame) -> Vec<(u32, u32)> {
    assert!(driver.advance(out, |_| true, || 0.));
    events(out)
}

/// Plays every clip in `out` to its end.
fn finish(out: &mut Frame) {
    for change in out.changes.drain(..) {
        if let TrackChange::Play { ticket, .. } = change {
            ticket.end.mark();
        }
    }
}

#[test]
fn the_end_of_the_clip_ends_a_bridge_wait_and_is_reported_once() {
    let (mut driver, mut out) = playing_in_the_first_state(3);
    step(&mut driver, &mut out);
    assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
    events(&mut out);
    // The clip still runs: the wait has no heartbeat, but the frame looks.
    assert!(driver.needs_update());
    assert_eq!(step(&mut driver, &mut out), []);
    finish(&mut out);
    let ended = step(&mut driver, &mut out);
    assert_eq!(ended[..2], [(7, 2), (5, 22)]);
    assert!(!ended[2..].contains(&(5, 22)));
    assert_eq!(driver.actors[&22].current, 2);
    // The next completion belongs to the state the role arrives in.
    assert_eq!(step(&mut driver, &mut out)[0], (3, 3));
    assert_eq!(driver.actors[&22].current, 3);
}

#[test]
fn a_bridge_wait_outlives_a_clip_that_is_cut_short_or_that_no_request_waits_for() {
    for (flags, ends) in [(NORMAL, false), (0, true)] {
        let (mut driver, mut out) = playing_in_the_first_state(3);
        step(&mut driver, &mut out);
        assert_eq!(driver.request(22, 3, flags | WAIT_BRIDGE, &mut out), 0);
        events(&mut out);
        if ends {
            finish(&mut out);
        }
        out.changes.clear();
        assert_eq!(step(&mut driver, &mut out), [(7, 2), (5, 22)]);
        assert!(!driver.needs_update());
        assert_eq!(step(&mut driver, &mut out), []);
        assert_eq!(driver.actors[&22].current, 1);
        assert!(driver.resume_bridge(22));
        step(&mut driver, &mut out);
        assert_eq!(driver.actors[&22].current, 2);
    }
}

#[test]
fn a_clip_that_ended_before_the_request_does_not_end_its_bridge_wait() {
    let ticket = ActiveClip::default();
    ticket.end.mark();
    let mut driver = fixture();
    driver.actors.insert(
        22,
        Playback {
            current: 1,
            // The answer to an earlier wait let the role go on before the end.
            tracks: [((801, 0), std::sync::Weak::new())].into(),
            holders: [((801, 0), ticket.end.clone())].into(),
            ..Playback::default()
        },
    );
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 1);
    assert!(driver.resume_bridge(22));
}

/// The last moments of a clip that has let its actor go still play when the
/// next request comes. They must not stand in for the answer.
#[test]
fn a_clip_in_its_last_moments_does_not_end_a_later_bridge_wait() {
    let bridge = NORMAL | WAIT_BRIDGE;
    let begin = |queued| {
        let (mut driver, mut out) = round(vec![
            (4, state(3, &[2], vec![animate(None, 1, 97)])),
            (2, state(3, &[3], vec![])),
            (3, state(3, &[4], vec![])),
        ]);
        let Some(TrackChange::Play { ticket, .. }) = out.changes.pop() else {
            panic!("no clip");
        };
        assert_eq!(driver.request(22, 2, NORMAL, &mut out), 0);
        if queued {
            assert_eq!(driver.request(22, 3, bridge, &mut out), 0);
        }
        ticket.end.draws_near(0.5);
        ticket.end.mark();
        step(&mut driver, &mut out);
        assert_eq!(driver.actors[&22].current, 2);
        if !queued {
            assert_eq!(driver.request(22, 3, bridge, &mut out), 0);
        }
        (driver, out, ticket)
    };
    for queued in [false, true] {
        let (mut driver, mut out, ticket) = begin(queued);
        for _ in 0..2 {
            step(&mut driver, &mut out);
            assert_eq!(driver.actors[&22].current, 2, "{queued}");
        }
        // Nor does the full end.
        drop(ticket);
        for _ in 0..2 {
            step(&mut driver, &mut out);
            assert_eq!(driver.actors[&22].current, 2, "{queued}");
        }
        assert!(driver.resume_bridge(22));
        step(&mut driver, &mut out);
        assert_eq!(driver.actors[&22].current, 3, "{queued}");
    }
}

/// A loop lets go of its clip even earlier, before the clip counts as ended.
#[test]
fn a_clip_that_a_loop_let_go_of_does_not_end_a_later_bridge_wait() {
    let (mut driver, mut out) = round(vec![
        (4, state(9, &[2], vec![animate(None, 1, 11)])),
        (2, state(0, &[4, 3], vec![])),
        (3, state(3, &[4], vec![])),
    ]);
    // The first round still belongs to the request that led here.
    out.changes.clear();
    step(&mut driver, &mut out);
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 4);
    let Some(TrackChange::Play { ticket, .. }) = out.changes.pop() else {
        panic!("no clip");
    };
    ticket.end.draws_near(1.1);
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 2);
    let bridge = NORMAL | WAIT_BRIDGE;
    assert_eq!(driver.request(22, 3, bridge, &mut out), 0);
    ticket.end.draws_near(0.5);
    ticket.end.mark();
    step(&mut driver, &mut out);
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 2);
    assert!(driver.resume_bridge(22));
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 3);
}

/// A clip on the role itself that nobody waited for is no different.
#[test]
fn a_loose_clip_in_its_last_moments_does_not_end_a_later_bridge_wait() {
    for ended in [true, false] {
        let ticket = Arc::new(ActiveClip::default());
        let mut driver = fixture();
        let playback = Playback {
            current: 1,
            tracks: [((801, 0), Arc::downgrade(&ticket))].into(),
            holders: [((801, 0), ticket.end.clone())].into(),
            loose: [(801, 0)].into(),
            ..Playback::default()
        };
        driver.actors.insert(22, playback);
        let near = || {
            ticket.end.draws_near(0.5);
            ticket.end.mark();
        };
        if ended {
            near();
        }
        let mut out = Frame::default();
        assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
        near();
        step(&mut driver, &mut out);
        step(&mut driver, &mut out);
        // An end that comes during the wait still ends it.
        assert_eq!(driver.actors[&22].current == 1, ended);
        assert_eq!(driver.resume_bridge(22), ended);
    }
}

#[test]
#[cfg(native_stubs)]
fn a_pause_ends_a_bridge_wait() {
    let mut driver = fixture();
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
    assert!(!driver.needs_update());
    assert!(driver.set_paused(22, true));
    assert!(!driver.needs_update());
    // A save in between changes nothing.
    let saved = driver.persisted(|_| None).unwrap();
    let mut restored = SavedDriver::new(saved, Arc::clone(&driver.graph)).unwrap();
    for driver in [&mut driver, &mut restored] {
        assert!(driver.set_paused(22, false));
        assert!(driver.needs_update());
        assert!(driver.advance(&mut out, |_| true, || 0.));
        assert_eq!(driver.actors[&22].current, 2);
    }
}

#[test]
fn a_queued_bridge_wait_gives_way_to_the_clip_of_the_state_it_starts_in() {
    let (mut driver, mut out) = playing_in_the_first_state(3);
    assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
    step(&mut driver, &mut out);
    // The role waits for the clip and beats, as without a bridge.
    assert_eq!(step(&mut driver, &mut out), [(4, 22), (4, 1)]);
    out.changes.clear();
    step(&mut driver, &mut out);
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 3);
}

/// Enters state 1 with `nodes` while a request with a bridge is queued and
/// ends every clip. Returns whether role 22 went on without the answer.
fn leaves_without_the_answer(graph_flags: u32, leader: u32, nodes: Vec<Action>) -> bool {
    let mut graph = fixture().graph;
    let definitions = Arc::get_mut(&mut graph).unwrap();
    definitions.flags = graph_flags;
    let sync = if leader == 0 { 0 } else { SYNC };
    definitions
        .transitions
        .insert(1, state(3 | sync, &[2], nodes));
    let mut driver = SavedDriver::new_runtime(super::super::FACIAL_IDLE, graph, -2);
    subscribe(&mut driver);
    driver.set_actor(22, 801);
    driver.set_actor(23, 802);
    let mut out = Frame::default();
    assert!(driver.enter(22, 1, &mut out).is_ok());
    driver.selected_actor = leader;
    assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
    events(&mut out);
    let entered = step(&mut driver, &mut out);
    assert!(!out.changes.is_empty());
    let went_on = !driver.actors[&22]
        .destination
        .is_some_and(|r| r.flags & WAIT_BRIDGE != 0);
    // A clip on the role itself still ends the wait together with itself.
    let own = out
        .changes
        .iter()
        .any(|change| matches!(change, TrackChange::Play { object: 801, .. }));
    // The bridge holds the role, not the clip: the entry is complete at once.
    let id = if leader == 0 { 22 } else { 0 };
    assert_eq!(entered.contains(&(5, id)), !went_on, "{entered:?}");
    finish(&mut out);
    let ended = step(&mut driver, &mut out);
    let id = if leader == 0 { 22 } else { GROUP_ACTOR };
    assert_eq!(ended.contains(&(5, id)), went_on, "{ended:?}");
    assert_eq!(
        driver.actors[&22].current,
        if went_on || own { 2 } else { 1 }
    );
    if !went_on && !own {
        assert!(!driver.needs_update());
        assert!(driver.resume_bridge(22));
        step(&mut driver, &mut out);
        assert_eq!(driver.actors[&22].current, 2);
    }
    went_on
}

#[test]
fn only_the_leading_clip_of_an_entry_takes_the_place_of_a_queued_bridge_wait() {
    let play = |actor, flags| animate(actor, flags, 99);
    let (own, other) = (Some(22), Some(23));
    let one = |graph, leader, actor, flags| {
        leaves_without_the_answer(graph, leader, vec![play(actor, flags)])
    };
    // An ordinary graph: any clip the entry starts.
    assert!(one(0, 0, own, 0));
    assert!(one(0, 0, other, 0));
    assert!(one(0, 0, other, 0x60));
    // A graph that controls active actors: only a clip on the role itself.
    assert!(one(CONTROL_ACTIVE_ACTORS, 0, own, 0));
    assert!(one(CONTROL_ACTIVE_ACTORS, 0, None, 0));
    assert!(!one(CONTROL_ACTIVE_ACTORS, 0, other, 0));
    // The node can claim the lead or refuse it.
    assert!(one(CONTROL_ACTIVE_ACTORS, 0, other, 0x20));
    assert!(!one(CONTROL_ACTIVE_ACTORS, 0, own, 0x40));
    assert!(!one(CONTROL_ACTIVE_ACTORS, 0, own, 0x60));
    // A group: the clip on the role that leads it.
    assert!(one(0, 22, own, 0));
    assert!(one(CONTROL_ACTIVE_ACTORS, 23, other, 0));
    assert!(!one(0, 22, other, 0));
    assert!(!one(0, 23, own, 0));
    // An earlier node, a stop included, has taken the lead already.
    let both = |first| {
        let nodes = vec![first, play(None, 0)];
        leaves_without_the_answer(CONTROL_ACTIVE_ACTORS, 0, nodes)
    };
    assert!(!both(animate(own, 0, 0)));
    assert!(both(animate(own, 0x60, 0)));
}

/// A `Play` node of `clip`, or a `Stop` node when `clip` is zero.
fn animate(actor: Option<u32>, flags: u32, clip: u64) -> Action {
    Action::Animate {
        ik: Default::default(),
        actor,
        clip: (clip != 0).then_some(ClipSource::Key(Tgi {
            type_id: oh_formats::types::CLIP,
            group: 0,
            instance: clip,
        })),
        mask: None,
        flags,
        priority: 0,
        blend: [0; 2],
        speed: 1f32.to_bits(),
        links: vec![],
    }
}

/// Role 22 enters `first` as state 1 of a graph with `graph_flags`; both
/// roles are bound. Returns the events of the entry.
fn entered(graph_flags: u32, first: State) -> (SavedDriver, Frame, Vec<(u32, u32)>) {
    let mut graph = fixture().graph;
    let definitions = Arc::get_mut(&mut graph).unwrap();
    definitions.flags = graph_flags;
    definitions.transitions.insert(1, first);
    let mut driver = SavedDriver::new_runtime(super::super::FACIAL_IDLE, graph, -2);
    subscribe(&mut driver);
    driver.set_actor(22, 801);
    driver.set_actor(23, 802);
    let mut out = Frame::default();
    assert!(driver.enter(22, 1, &mut out).is_ok());
    events(&mut out);
    let entered = step(&mut driver, &mut out);
    (driver, out, entered)
}

#[test]
fn a_clip_on_another_role_does_not_hold_the_entering_one() {
    let foreign = || state(3, &[2], vec![animate(Some(23), 0, 99)]);
    let (mut driver, mut out, got) = entered(CONTROL_ACTIVE_ACTORS, foreign());
    // The entry completes at once and once only.
    assert_eq!(got, [(3, 1), (7, 2), (5, 22), (11, 22), (11, 1)]);
    assert_eq!(out.changes.len(), 1);
    assert_eq!(driver.request(22, 3, NORMAL, &mut out), 0);
    events(&mut out);
    assert_eq!(step(&mut driver, &mut out), []);
    assert_eq!(driver.actors[&22].current, 2);
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 3);
    // The end of the clip is nobody's news.
    out.changes.clear();
    assert!(!driver.needs_update());
    assert_eq!(step(&mut driver, &mut out), []);

    // Any other graph waits for every clip of the entry.
    let (mut driver, mut out, got) = entered(0, foreign());
    assert_eq!(got, [(3, 1)]);
    assert_eq!(step(&mut driver, &mut out), [(4, 22), (4, 1)]);
    out.changes.clear();
    let ended = step(&mut driver, &mut out);
    assert_eq!(ended, [(7, 2), (5, 22), (11, 22), (11, 1)]);
}

#[test]
fn a_role_waits_for_its_own_clip_among_several() {
    let both = || {
        let nodes = vec![animate(Some(23), 0, 98), animate(None, 0, 99)];
        state(3, &[2], nodes)
    };
    let (mut driver, mut out, got) = entered(CONTROL_ACTIVE_ACTORS, both());
    assert_eq!(got, [(3, 1)]);
    // The other clip ends first and moves nobody.
    out.changes.remove(0);
    assert_eq!(step(&mut driver, &mut out), [(4, 22), (4, 1)]);

    let (mut driver, mut out, _) = entered(CONTROL_ACTIVE_ACTORS, both());
    // The own clip ends first and lets the role go.
    out.changes.remove(1);
    let ended = step(&mut driver, &mut out);
    assert_eq!(ended, [(7, 2), (5, 22), (11, 22), (11, 1)]);
    assert!(!driver.needs_update());
}

#[test]
fn a_bridge_wait_ends_with_the_own_clip_while_another_role_still_plays() {
    let nodes = vec![animate(Some(23), 0, 98), animate(None, 0, 99)];
    let (mut driver, mut out, _) = entered(CONTROL_ACTIVE_ACTORS, state(3, &[2], nodes));
    assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
    events(&mut out);
    assert_eq!(step(&mut driver, &mut out), []);
    let other = out.changes.remove(0);
    finish(&mut out);
    assert_eq!(step(&mut driver, &mut out), [(7, 2), (5, 22)]);
    assert_eq!(driver.actors[&22].current, 2);
    drop(other);

    // The end of the other clip alone ends no wait.
    let nodes = vec![animate(Some(23), 0, 98)];
    let (mut driver, mut out, _) = entered(CONTROL_ACTIVE_ACTORS, state(3, &[2], nodes));
    assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
    events(&mut out);
    finish(&mut out);
    assert_eq!(step(&mut driver, &mut out), []);
    assert_eq!(driver.actors[&22].current, 1);
    assert!(driver.resume_bridge(22));
}

#[test]
fn a_bridge_wait_outlives_every_clip_but_the_one_the_word_names() {
    // Two clips on another role, one of them by a higher layer. The word
    // names the leading one, and without a leader the last one started.
    let first = |flags| {
        let mut upper = animate(Some(23), flags, 99);
        let Action::Animate { priority, .. } = &mut upper else {
            unreachable!()
        };
        *priority = 1;
        state(3, &[2], vec![animate(Some(23), 0, 98), upper])
    };
    for (graph_flags, first) in [(CONTROL_ACTIVE_ACTORS, first(LEAD)), (0, first(0))] {
        for named_ends in [true, false] {
            let (mut driver, mut out, _) = entered(graph_flags, first.clone());
            assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
            events(&mut out);
            assert_eq!(out.changes.len(), 2);
            // The other one is cut short.
            out.changes.remove(usize::from(!named_ends));
            finish(&mut out);
            step(&mut driver, &mut out);
            let current = driver.actors[&22].current;
            assert_eq!(current == 1, !named_ends, "{graph_flags} {named_ends}");
            if !named_ends {
                assert!(driver.resume_bridge(22));
                step(&mut driver, &mut out);
                assert_eq!(driver.actors[&22].current, 2);
            }
        }
    }
}

#[test]
fn an_interrupt_stops_a_clip_on_another_role_only_while_it_plays() {
    for playing in [true, false] {
        let first = state(3, &[2], vec![animate(Some(23), 0, 99)]);
        let (mut driver, mut out, _) = entered(CONTROL_ACTIVE_ACTORS, first);
        let clip = out.changes.pop().filter(|_| playing);
        assert_eq!(driver.request(22, 3, NORMAL | INTERRUPT, &mut out), 0);
        step(&mut driver, &mut out);
        // By then the place of an ended clip may belong to somebody else.
        assert_eq!(out.changes.len(), usize::from(clip.is_some()));
    }
}

#[test]
fn a_stop_ends_the_wait_for_the_own_clip_only_if_the_graph_puts_it_first() {
    // Independent nodes: the original has no fixed order, so the clip holds.
    let nodes = vec![animate(None, 0, 0), animate(None, 0, 99)];
    let (.., got) = entered(CONTROL_ACTIVE_ACTORS, state(3, &[2], nodes));
    assert_eq!(got, [(3, 1)]);
    // The clip follows from the stop, which has the lead for certain.
    let mut linked = state(3, &[2], vec![playback(None, &[1]), playback(Some(99), &[])]);
    linked.roots = vec![0];
    let (.., got) = entered(CONTROL_ACTIVE_ACTORS, linked);
    assert_eq!(got, [(3, 1), (7, 2), (5, 22), (11, 22), (11, 1)]);
}

/// The fixture with a loop in state 4 that names 2 next and that no path
/// crosses, and with the exits of 4 and 2 in place of the usual ones.
fn looping(exits: &[u32], between: &[u32]) -> SavedDriver {
    let mut driver = fixture();
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    let round = state(0x109, exits, vec![Action::Next(2)]);
    graph.transitions.insert(4, round);
    graph.transitions.insert(2, state(0, between, vec![]));
    subscribe(&mut driver);
    driver
}

#[test]
fn a_loop_on_the_way_to_a_target_does_not_start_its_round() {
    let mut driver = looping(&[2, 5], &[4]);
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 4, NORMAL, &mut out), 0);
    assert_eq!(driver.request(22, 5, NORMAL, &mut out), 0);
    events(&mut out);
    while driver.actors[&22].current != 4 {
        assert!(driver.needs_update());
        step(&mut driver, &mut out);
    }
    // From 2 no path leads to 5, so its round would strand the actor there.
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 5);
}

#[test]
fn a_loop_without_a_target_starts_its_round_and_a_state_it_cannot_reach_is_no_round() {
    // Without a round and a way back the loop state follows itself.
    for (exits, next) in [(vec![2, 5], 2), (vec![5], 4)] {
        let mut driver = looping(&exits, &[4]);
        let mut out = Frame::default();
        let _ = driver.enter(22, 4, &mut out);
        step(&mut driver, &mut out);
        assert_eq!(driver.actors[&22].current, 4);
        assert_eq!(driver.actors[&22].pending, next);
    }
}

#[test]
fn a_target_without_a_path_gives_way_to_the_next_one() {
    let mut driver = looping(&[2, 5], &[4]);
    let mut out = Frame::default();
    let mut role = driver.take_playback(22);
    role.current = 2;
    role.dirty = true;
    role.destination = Some(Request {
        state: 5,
        flags: NORMAL,
    });
    role.queue.push_back(Request {
        state: 4,
        flags: NORMAL,
    });
    driver.actors.insert(22, role);
    // Only the loop leads from 2 to 5.
    assert_eq!(step(&mut driver, &mut out), []);
    assert_eq!(step(&mut driver, &mut out)[..1], [(3, 4)]);

    let mut role = driver.take_playback(22);
    (role.current, role.pending, role.loop_state) = (2, 0, 0);
    role.dirty = true;
    role.destination = Some(Request {
        state: 5,
        flags: NORMAL,
    });
    driver.actors.insert(22, role);
    // With an empty queue the actor is idle and says so.
    assert_eq!(step(&mut driver, &mut out), [(11, 22), (11, 2)]);
    assert!(driver.actors[&22].destination.is_none() && !driver.needs_update());
}

#[test]
fn an_actor_inside_a_round_returns_to_the_loop_if_only_that_leads_to_the_target() {
    let mut driver = looping(&[2, 5], &[4]);
    let mut out = Frame::default();
    let mut role = driver.take_playback(22);
    (role.current, role.pending, role.loop_state) = (2, 0, 4);
    role.dirty = true;
    role.destination = Some(Request {
        state: 5,
        flags: NORMAL,
    });
    driver.actors.insert(22, role);
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 4);
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 5);
}

#[test]
fn a_target_beyond_the_loop_state_ends_a_round_that_names_its_own_states() {
    // 2 and 6 lead to each other by name; only the loop 4 leads to 5.
    let mut driver = looping(&[2, 5], &[6, 4]);
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    graph.transitions.get_mut(&4).unwrap().flags = 9;
    graph.states.insert(6);
    let between = state(0, &[6, 4], vec![Action::Next(6)]);
    graph.transitions.insert(2, between);
    graph.transitions.insert(6, state(0, &[2], vec![]));
    let mut out = Frame::default();
    let mut role = driver.take_playback(22);
    (role.current, role.pending, role.loop_state) = (6, 2, 4);
    role.dirty = true;
    driver.actors.insert(22, role);
    assert_eq!(driver.request(22, 5, NORMAL, &mut out), 0);
    for current in [2, 4, 5] {
        step(&mut driver, &mut out);
        assert_eq!(driver.actors[&22].current, current);
    }
}

#[test]
fn a_request_without_a_path_changes_nothing_and_answers_nothing() {
    // The actor stands in 5, stands in 2 or already has a target.
    for (current, loop_state, target) in [(5, 0, None), (2, 0, None), (5, 0, Some(3))] {
        let mut driver = looping(&[2, 5], &[4]);
        let graph = Arc::get_mut(&mut driver.graph).unwrap();
        for state in [3, 5] {
            graph
                .transitions
                .get_mut(&state)
                .unwrap()
                .successors
                .clear();
        }
        let mut out = Frame::default();
        let mut role = driver.take_playback(22);
        (role.current, role.pending, role.loop_state) = (current, 0, loop_state);
        role.destination = target.map(|state| Request { state, flags: 0 });
        let before = role.dirty;
        driver.actors.insert(22, role);
        out.bridge = Some((123, 22));
        let state = if current == 2 { 5 } else { 1 };
        assert_eq!(driver.request(22, state, NORMAL | CLEAR, &mut out), 0);
        out.bridge = None;
        let role = &driver.actors[&22];
        assert_eq!(role.destination.map(|r| r.state), target);
        assert_eq!(role.dirty, before);
        assert!(role.queue.is_empty() && role.callbacks.is_empty());
        assert_eq!((role.current, role.pending), (current, 0));
        assert!(events(&mut out).is_empty() && !driver.needs_update());
    }
}

#[test]
fn the_path_of_a_queued_request_begins_where_the_last_one_ends() {
    let mut driver = looping(&[2, 5], &[4]);
    let mut out = Frame::default();
    // 5 leads to 3 only, so 4 is reached from there and not from 5.
    assert_eq!(driver.request(22, 5, NORMAL | REENTER, &mut out), 0);
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    graph.transitions.get_mut(&5).unwrap().successors.clear();
    assert_eq!(driver.request(22, 4, NORMAL, &mut out), 0);
    assert!(driver.actors[&22].queue.is_empty());
}

#[test]
fn a_request_inside_the_round_leaves_at_once_unless_the_loop_is_explicit() {
    for (flags, way) in [(9, vec![4, 5]), (0x109, vec![4, 5])] {
        let mut driver = looping(&[2, 5], &[4]);
        let graph = Arc::get_mut(&mut driver.graph).unwrap();
        graph.transitions.get_mut(&4).unwrap().flags = flags;
        let mut out = Frame::default();
        let mut role = driver.take_playback(22);
        (role.current, role.pending, role.loop_state) = (2, 0, 4);
        driver.actors.insert(22, role);
        assert_eq!(driver.request(22, 5, NORMAL, &mut out), 0);
        let role = &driver.actors[&22];
        let explicit = flags & EXPLICIT != 0;
        assert_eq!((role.pending == 4, role.loop_state), (!explicit, 4));
        for current in way {
            assert!(driver.needs_update());
            step(&mut driver, &mut out);
            assert_eq!(driver.actors[&22].current, current);
        }
    }
}

#[test]
fn a_target_without_a_way_out_of_the_round_gives_way_to_the_next_one() {
    // 2 is in the round of 4 and leads only through the public state 3.
    let mut driver = looping(&[2], &[3]);
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    graph
        .transitions
        .insert(3, state(7 | EXPLICIT, &[4, 5], vec![]));
    let mut out = Frame::default();
    let mut role = driver.take_playback(22);
    (role.current, role.pending, role.loop_state) = (2, 0, 4);
    role.destination = Some(Request {
        state: 5,
        flags: NORMAL,
    });
    role.queue = [Request {
        state: 3,
        flags: NORMAL,
    }]
    .into();
    role.dirty = true;
    driver.actors.insert(22, role);
    // No event tells the script that its target is gone.
    assert_eq!(step(&mut driver, &mut out), []);
    let role = &driver.actors[&22];
    assert_eq!(role.destination.map(|r| r.state), Some(3));
    assert!(driver.needs_update());
    step(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 3);
}

#[test]
fn another_object_in_a_role_keeps_its_transition_and_the_clip_it_waits_for() {
    let (mut driver, mut out) = playing_in_the_first_state(3);
    step(&mut driver, &mut out);
    out.bridge = Some((123, 22));
    assert_eq!(driver.request(22, 3, NORMAL, &mut out), 0);
    out.bridge = None;
    events(&mut out);
    driver.set_actor(22, 900);
    // The clip on the old object still holds the role.
    assert_eq!(step(&mut driver, &mut out), [(4, 22), (4, 1)]);
    out.changes.clear();
    step(&mut driver, &mut out);
    assert_eq!(step(&mut driver, &mut out)[0], (3, 3));
    assert_eq!(driver.actors[&22].current, 3);
    assert_eq!(out.release, [Bridge::Live(123, 22)]);
}

#[test]
fn a_cleared_restored_role_stands_nowhere() {
    let mut driver = fixture();
    let mut out = Frame::default();
    driver.set_actor(22, 0);
    assert_eq!(driver.request(22, 3, NORMAL, &mut out), -1);
}

#[test]
fn clearing_a_role_that_stands_in_a_state_ends_the_group_mode() {
    let (mut driver, mut out) = playing_in_the_first_state(3 | SYNC);
    step(&mut driver, &mut out);
    // A role that stands nowhere does not lead the group.
    driver.set_actor(23, 0);
    assert_ne!(driver.selected_actor, 0);
    driver.set_actor(22, 0);
    assert_eq!(driver.selected_actor, 0);
}

#[test]
fn a_clip_that_only_waits_for_its_end_does_not_hide_a_silent_wait() {
    let mut driver = fixture();
    subscribe(&mut driver);
    driver.update_event_filter(0, 8, 3, 0);
    let ticket = Arc::new(ActiveClip::default());
    driver.actors.insert(
        22,
        Playback {
            current: 3,
            loop_state: 3,
            watched: true,
            tracks: [((801, 0), Arc::downgrade(&ticket))].into(),
            ..Playback::default()
        },
    );
    let mut out = Frame::default();
    let result = driver.request(22, 3, NORMAL, &mut out);
    assert_eq!((result, events(&mut out)), (0, vec![]));
    assert!(driver.needs_update());
    assert!(driver.silent_wait(result, 22, 3, NORMAL, &out));
}

fn restored_with_a_bridge_flag(control: u32) -> SavedDriver {
    let mut driver = fixture();
    let DriverSource::Saved(saved) = &mut driver.source else {
        unreachable!()
    };
    saved.actors[0].states = [1, 1, 0, 3, 3, 2];
    saved.actors[0].flags = NORMAL | WAIT_BRIDGE;
    saved.actors[0].control = control;
    SavedDriver::new(saved.clone(), Arc::clone(&driver.graph)).unwrap()
}

#[test]
fn a_restored_role_waits_for_a_bridge_only_by_its_control_word() {
    // The flag stays behind when the bridge has answered or a clip has
    // replaced the wait. Nobody would answer such a role again.
    for control in [0, 2] {
        let mut driver = restored_with_a_bridge_flag(control);
        let mut out = Frame::default();
        assert_eq!(driver.request(22, 5, NORMAL, &mut out), 0);
        assert!(driver.needs_update(), "control {control}");
        assert!(driver.advance(&mut out, |_| true, || 0.));
        assert_eq!(driver.actors[&22].current, 2, "control {control}");
    }
    let mut driver = restored_with_a_bridge_flag(5);
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 5, NORMAL, &mut out), 0);
    assert!(!driver.needs_update());
    assert!(driver.resume_bridge(22));
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 2);
}

#[test]
fn a_role_that_an_older_build_saved_in_its_bridge_wait_goes_on_by_itself() {
    let mut driver = restored_with_a_bridge_flag(0);
    let mut out = Frame::default();
    assert!(driver.needs_update());
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 2);
    for control in [5, 6] {
        assert!(!restored_with_a_bridge_flag(control).needs_update());
    }
}

#[test]
#[cfg(native_stubs)]
fn a_bridge_wait_survives_a_save_and_its_answer_does_too() {
    let mut driver = fixture();
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 3, NORMAL | WAIT_BRIDGE, &mut out), 0);
    let control = |driver: &SavedDriver| {
        let saved = driver.persisted(|_| None).unwrap();
        saved.actors[0].control
    };
    assert_eq!(control(&driver), 5);
    let saved = driver.persisted(|_| None).unwrap();
    let mut restored = SavedDriver::new(saved, Arc::clone(&driver.graph)).unwrap();
    assert_eq!(restored.request(22, 5, NORMAL, &mut out), 0);
    assert!(!restored.needs_update());
    assert!(restored.resume_bridge(22));
    assert_eq!(control(&restored), 0);
}

/// A Sim breathing on its feet or on a dining chair, on its way back to the
/// loop state with a target beyond it: a script or another driver waits for
/// that target. The loop state names a state of its own round next. A Sim
/// that pokes a fire pit is inside the round, and only the loop state leads
/// out of it.
#[test]
#[ignore = "uses local JAZZ package"]
fn installed_idle_loops_let_go_of_a_sim_that_is_asked_elsewhere() -> Result<()> {
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&root).join("Game/Bin/Jazz/JazzData.package"))?;
    let x = 0x050c_5d67;
    let cheap = 0x983c_509a;
    for (instance, states, target) in [
        // idle: standing_idle to standing
        (
            0xe9a2_077e_d456_29ff,
            [0x5b19_7a4e, 0x7c34_5e4e, 0],
            0xa048_2d0d,
        ),
        // ChairDining: SitIdles to RouteFail
        (
            0x446c_9ce1_af1b_84b7,
            [0x4da1_92aa, 0xeb52_5b1c, 0],
            0xe9a4_4068,
        ),
        // Fireplace: Loop PokeFire to Exit
        (
            0x3764_9ecf_542c_3376,
            [0xf100_ffec, 0x9e26_388d, 0x2f2d_b12e],
            0x0199_4745,
        ),
    ] {
        let entry = package
            .entries()
            .iter()
            .find(|entry| {
                entry.tgi.type_id == oh_formats::save_native::sacs::GRAPH_TYPE
                    && entry.tgi.instance == instance
            })
            .context("installed graph")?;
        let graph = Arc::new(oh_formats::save_native::sacs::parse_graph_definitions(
            &package.read(entry)?,
        )?);
        let mut driver = SavedDriver::new_runtime(entry.tgi, graph, -2);
        let mut out = Frame::default();
        subscribe(&mut driver);
        driver.set_actor(x, 801);
        driver.set_param(cheap, 0x3a61_89a6);
        let mut role = driver.take_playback(x);
        [role.current, role.pending, role.loop_state] = states;
        role.dirty = true;
        driver.actors.insert(x, role);
        out.bridge = Some((123, x));
        assert_eq!(driver.request(x, target, NORMAL, &mut out), 0);
        out.bridge = None;
        let mut seen = Vec::new();
        for _ in 0..200 {
            driver.advance(&mut out, |_| true, || 0.);
            seen.extend(events(&mut out));
            // Every clip plays to its end between two updates.
            out.changes.clear();
            if seen.contains(&(3, target)) {
                break;
            }
        }
        let entered: Vec<_> = seen.iter().filter(|e| e.0 == 3).take(12).collect();
        assert!(
            seen.contains(&(3, target)),
            "{instance:016X} never reaches {target:08X}: {entered:08X?}"
        );
    }
    Ok(())
}

/// Role 22 as a save holds it: current, last played, loop, pending, returning
/// and target state, then the control word and the flags of the target.
fn restored(states: [u32; 6], control: u32, flags: u32) -> SavedDriver {
    let mut driver = fixture();
    subscribe(&mut driver);
    let DriverSource::Saved(saved) = &mut driver.source else {
        unreachable!()
    };
    saved.actors[0].states = states;
    saved.actors[0].control = control;
    saved.actors[0].flags = flags;
    driver
}

#[test]
fn a_load_sets_every_restored_role_in_motion() {
    let resumed = |states, control, flags| {
        let mut driver = restored(states, control, flags);
        assert!(!driver.needs_update());
        driver.resume_restored(&mut |_| None);
        driver
    };
    // On the way to a target, with and without the next edge chosen.
    // An older build wrote the target before that edge.
    for [pending, target] in [[2, 3], [0, 3], [3, 2], [3, 0]] {
        let mut driver = resumed([1, 1, 0, pending, 3, target], 0, NORMAL);
        let mut out = Frame::default();
        assert!(driver.needs_update());
        assert_eq!(step(&mut driver, &mut out), []);
        assert_eq!(driver.actors[&22].current, 2);
        let arrived = step(&mut driver, &mut out);
        assert_eq!(arrived, [(3, 3), (7, 2), (5, 22), (11, 22), (11, 3)]);
        assert!(!driver.needs_update());
    }
    // A loop goes round again: 4 leads back to itself through 2.
    let mut driver = restored([4, 4, 4, 0, 4, 0], 0, NORMAL);
    Arc::get_mut(&mut driver.graph)
        .unwrap()
        .transitions
        .insert(4, state(9, &[2], vec![]));
    driver.resume_restored(&mut |_| None);
    let mut out = Frame::default();
    assert_eq!(step(&mut driver, &mut out), []);
    assert_eq!(driver.actors[&22].current, 2);
    assert_eq!(step(&mut driver, &mut out), [(3, 4), (7, 2), (5, 22)]);
    assert_eq!(driver.actors[&22].current, 4);
    // A role with nothing to do says so once and rests.
    let mut driver = resumed([3, 3, 0, 0, 3, 0], 0, NORMAL);
    let mut out = Frame::default();
    assert_eq!(step(&mut driver, &mut out), [(11, 22), (11, 3)]);
    assert!(!driver.needs_update());
    // A role that waits for a clip nobody plays any more completes it once.
    let mut driver = resumed([3, 3, 0, 0, 3, 0], 1, NORMAL);
    let mut out = Frame::default();
    let completed = step(&mut driver, &mut out);
    assert_eq!(completed, [(7, 2), (5, 22), (11, 22), (11, 3)]);
    assert!(!driver.needs_update());
}

/// State 1 leads to 2 only, and 3 lies behind it.
#[test]
fn a_load_tells_the_word_order_of_older_builds() {
    let queue = [(5, NORMAL)];
    for (words, flags, queue, expected) in [
        // As the game and OpenHood write them.
        ([2, 3], NORMAL, &[][..], [2, 3]),
        ([0, 3], NORMAL, &[], [0, 3]),
        ([0, 2], NORMAL, &[], [0, 2]),
        ([0, 2], 0, &queue, [0, 2]),
        ([2, 0], 0, &[], [2, 0]),
        ([2, 0], NORMAL, &[], [2, 0]),
        ([1, 0], NORMAL, &[], [1, 0]),
        // As older builds wrote them.
        ([3, 2], NORMAL, &[], [2, 3]),
        ([3, 0], NORMAL, &[], [0, 3]),
        ([2, 0], NORMAL, &queue, [0, 2]),
        ([0, 2], 0, &[], [2, 0]),
    ] {
        let mut driver = restored([1, 1, 0, words[0], 1, words[1]], 0, flags);
        let DriverSource::Saved(saved) = &mut driver.source else {
            unreachable!()
        };
        saved.actors[0].queued_states = queue.to_vec();
        let role = driver.playback(22);
        let target = role.destination.map_or(0, |request| request.state);
        assert_eq!(
            [role.pending, target],
            expected,
            "{words:?} {flags} {queue:?}"
        );
    }
}

#[test]
fn a_load_leaves_a_role_that_waits_or_stands_nowhere_alone() {
    let mut out = Frame::default();
    let mut paused = restored([1, 1, 0, 2, 3, 3], 6, NORMAL);
    paused.resume_restored(&mut |_| None);
    assert!(!paused.needs_update());
    assert!(paused.set_paused(22, false));
    assert!(paused.needs_update());
    let mut bridged = restored([1, 1, 0, 2, 3, 3], 5, NORMAL | WAIT_BRIDGE);
    bridged.resume_restored(&mut |_| None);
    // No clip of this session can end the wait: only the answer does.
    assert!(!bridged.needs_update());
    assert_eq!(step(&mut bridged, &mut out), []);
    assert!(bridged.resume_bridge(22));
    let mut absent = restored([0; 6], 0, NORMAL);
    absent.resume_restored(&mut |_| None);
    assert!(!absent.needs_update());
    // Only the load does this, however often it is asked for.
    let mut idle = restored([3, 3, 0, 0, 3, 0], 0, NORMAL);
    idle.resume_restored(&mut |_| None);
    step(&mut idle, &mut out);
    idle.resume_restored(&mut |_| None);
    assert!(!idle.needs_update());
}

/// The Sims of a test world are saved before their first state, with only the
/// state they enter next: no target and no state to return to.
#[test]
fn a_role_saved_before_its_first_state_takes_a_request() {
    let mut driver = restored([0, 0, 0, 1, 0, 0], 0, NORMAL);
    driver.resume_restored(&mut |_| None);
    #[cfg(native_stubs)]
    {
        let saved = driver.persisted(|_| None).unwrap();
        assert_eq!(saved.actors[0].states, [0, 0, 0, 1, 0, 0]);
    }
    let mut out = Frame::default();
    assert_eq!(driver.request(22, 3, NORMAL, &mut out), 0);
    for _ in 0..4 {
        step(&mut driver, &mut out);
    }
    assert_eq!(driver.actors[&22].current, 3);
}

/// Older builds wrote the first entry in the place of the target.
#[test]
fn a_first_entry_of_an_older_build_goes_on_after_a_load() {
    for (states, entered, target) in [
        // Nothing but the entry.
        ([0, 0, 0, 0, 0, 1], 1, 0),
        // The entry and its own target, in either order.
        ([0, 0, 0, 1, 1, 1], 1, 1),
        // A request that replaced this target, as older builds and as the
        // game write it.
        ([0, 0, 0, 3, 3, 1], 1, 3),
        ([0, 0, 0, 1, 3, 3], 1, 3),
        // A target that is played once is no state to return to.
        ([0, 0, 0, 3, 3, 5], 3, 5),
    ] {
        let mut driver = restored(states, 0, NORMAL);
        let role = driver.playback(22);
        let destination = role.destination.map_or(0, |request| request.state);
        assert_eq!((role.pending, destination), (entered, target), "{states:?}");
        driver.resume_restored(&mut |_| None);
        let mut out = Frame::default();
        let last = if target == 5 { 5 } else { 3 };
        assert_eq!(driver.request(22, last, NORMAL, &mut out), 0);
        let mut entered_last = false;
        for _ in 0..4 {
            step(&mut driver, &mut out);
            entered_last |= driver.actors[&22].current == last;
        }
        assert!(entered_last, "{states:?}");
    }
}

/// The save of a role that waits for clip 40 with another clip beside it.
#[cfg(native_stubs)]
fn saved_in_a_clip(counter: u32, flags: [u8; 2]) -> SavedDriver {
    use oh_formats::save_native::sacs::Layer;
    let mut driver = restored([1, 1, 0, 2, 3, 3], 1, NORMAL);
    let DriverSource::Saved(saved) = &mut driver.source else {
        unreachable!()
    };
    let layer = |(id, value, flags)| Layer {
        id,
        value,
        flags: [flags, 0, 0],
        bindings: vec![(7, 22), (22, 22)],
    };
    saved.actors[0].track.layers = [(801, 40, flags[0]), (802, 41, flags[1])].map(layer).into();
    saved.actors[0].track.counter = counter;
    driver
}

#[cfg(native_stubs)]
#[test]
fn a_restored_role_goes_on_when_its_saved_clip_ends() {
    let mut driver = saved_in_a_clip(40, [2, 0]);
    let mut asked = Vec::new();
    let mut playing = Vec::new();
    driver.resume_restored(&mut |clip| {
        asked.push((clip.object, clip.serial, clip.awaited));
        assert!(clip.names.is_assigned(22));
        let ticket = ActiveClip::restored(clip.serial, None, false, true);
        let ticket = Arc::new(ticket.adopted(clip.names));
        playing.push(Arc::clone(&ticket));
        Some((10_000, ticket))
    });
    // The awaited clip comes last and takes the place of another one.
    assert_eq!(asked, [(802, 41, false), (801, 40, true)]);
    let mut out = Frame::default();
    let waits = [(4, 22), (4, 1)];
    assert_eq!(step(&mut driver, &mut out), waits);
    assert_eq!(driver.actors[&22].current, 1);
    // The next save names both again, with their roles.
    playing[0].begin();
    playing[1].begin();
    let saved = driver.persisted(|_| None).unwrap();
    let track = &saved.actors[0].track;
    assert_eq!((saved.actors[0].control, track.counter), (2, 40));
    let layers: Vec<_> = track.layers.iter().map(|l| (l.id, l.value)).collect();
    assert_eq!(layers, [(801, 40), (802, 41)]);
    assert_eq!(track.layers[0].bindings, [(22, 22)]);
    // Only the end of the awaited one moves the role on.
    playing.retain(|clip| clip.serial() == 40);
    assert_eq!(step(&mut driver, &mut out), waits);
    assert_eq!(driver.actors[&22].current, 1);
    playing.clear();
    for _ in 0..3 {
        step(&mut driver, &mut out);
    }
    assert_eq!(driver.actors[&22].current, 3);
}

/// The tracks move before the drivers, so a save can come between the end of
/// a clip and the driver that hears of it. The loaded driver does what the
/// running one does next.
#[cfg(native_stubs)]
#[test]
fn an_end_that_a_save_catches_before_its_driver_is_not_lost() {
    let bridge = NORMAL | WAIT_BRIDGE;
    for (flags, answered) in [(NORMAL, false), (bridge, false), (bridge, true)] {
        let (mut driver, mut out) = playing_in_the_first_state(3);
        step(&mut driver, &mut out);
        assert_eq!(driver.request(22, 3, flags, &mut out), 0);
        if answered {
            assert!(driver.resume_bridge(22));
        }
        events(&mut out);
        finish(&mut out);
        let saved = driver.persisted(|_| None).unwrap();
        assert_eq!(saved.actors[0].control, 2);
        assert!(saved.actors[0].track.layers.is_empty());
        let mut loaded = SavedDriver::new(saved, Arc::clone(&driver.graph)).unwrap();
        subscribe(&mut loaded);
        loaded.resume_restored(&mut |_| None);
        let mut other = Frame::default();
        let expected = step(&mut driver, &mut out);
        assert_eq!(expected[..2], [(7, 2), (5, 22)]);
        assert_eq!(step(&mut loaded, &mut other), expected);
        for _ in 0..3 {
            assert_eq!(step(&mut loaded, &mut other), step(&mut driver, &mut out));
            assert_eq!(loaded.actors[&22].current, driver.actors[&22].current);
        }
        assert_eq!(loaded.actors[&22].current, 3);
    }
}

/// A clip that reported its end before the save does not end the bridge wait
/// after the load. One whose end comes later does, also if the save catches
/// it before its driver.
#[cfg(native_stubs)]
#[test]
fn a_load_tells_a_clip_that_has_answered_from_one_that_ends_a_bridge_wait() {
    let bridge = NORMAL | WAIT_BRIDGE;
    for (answered, goes_on) in [(true, false), (false, true)] {
        let ticket = Arc::new(ActiveClip::default());
        let (mut driver, mut out) = playing_in_the_first_state(3);
        step(&mut driver, &mut out);
        out.changes.clear();
        let playback = driver.actors.get_mut(&22).unwrap();
        playback.playing = false;
        playback.older.clear();
        let key = (801, driver.animation_priority(0, 0));
        let playback = driver.actors.get_mut(&22).unwrap();
        playback.tracks = [(key, Arc::downgrade(&ticket))].into();
        playback.holders = [(key, ticket.end.clone())].into();
        playback.loose = [key].into();
        let near = || {
            ticket.end.draws_near(0.5);
            ticket.end.mark();
        };
        if answered {
            near();
        }
        assert_eq!(driver.request(22, 3, bridge, &mut out), 0);
        near();
        let saved = driver.persisted(|_| None).unwrap();
        assert_eq!(saved.actors[0].track.layers.len(), 1);
        let mut loaded = SavedDriver::new(saved, Arc::clone(&driver.graph)).unwrap();
        loaded.resume_restored(&mut |_| Some((key.1, Arc::clone(&ticket))));
        let mut other = Frame::default();
        for _ in 0..3 {
            step(&mut driver, &mut out);
            step(&mut loaded, &mut other);
        }
        for driver in [&mut driver, &mut loaded] {
            assert_eq!(driver.actors[&22].current != 1, goes_on, "{answered}");
            assert_eq!(driver.resume_bridge(22), !goes_on);
        }
    }
}

/// Only the answer ends a bridge wait whose clip was cut short.
#[cfg(native_stubs)]
#[test]
fn a_save_keeps_the_bridge_wait_of_a_clip_that_was_cut_short() {
    let (mut driver, mut out) = playing_in_the_first_state(3);
    step(&mut driver, &mut out);
    let flags = NORMAL | WAIT_BRIDGE;
    assert_eq!(driver.request(22, 3, flags, &mut out), 0);
    let word = |driver: &SavedDriver| {
        let actor = &driver.persisted(|_| None).unwrap().actors[0];
        (actor.control, actor.flags)
    };
    assert_eq!(word(&driver), (CONTROL_BRIDGE, flags));
    out.changes.clear();
    assert_eq!(word(&driver), (CONTROL_BRIDGE, flags));
}

/// A clip that no track plays any more holds nothing up.
#[cfg(native_stubs)]
#[test]
fn a_restored_role_does_not_wait_for_a_clip_that_is_gone() {
    let mut driver = saved_in_a_clip(40, [2, 0]);
    driver.resume_restored(&mut |_| None);
    let mut out = Frame::default();
    for _ in 0..3 {
        step(&mut driver, &mut out);
    }
    assert_eq!(driver.actors[&22].current, 3);
    // The wait is over for the next save too.
    let actor = &driver.persisted(|_| None).unwrap().actors[0];
    assert!(actor.track.layers.is_empty());
    assert_eq!((actor.control, actor.track.counter), (0, 0));
}

#[test]
fn a_clip_waits_its_turn_except_right_after_an_interrupt() {
    use Turn::{AtOnce, Last, UnlessYielding};
    let turns = |out: &mut Frame| -> Vec<Turn> {
        let changes = out.changes.drain(..);
        let turn = |change| match change {
            TrackChange::Play { turn, .. } => Some(turn),
            _ => None,
        };
        changes.filter_map(turn).collect()
    };
    let waiting = |clip| animate(None, 1, clip);
    let (mut driver, mut out) = round(vec![
        (
            3,
            state(1, &[4], vec![waiting(97), waiting(98), waiting(99)]),
        ),
        (
            4,
            state(9, &[4, 3], vec![waiting(11), animate(None, 0, 12)]),
        ),
    ]);
    // On the way into the loop, then in each further round of it.
    assert_eq!(turns(&mut out), [UnlessYielding, AtOnce]);
    for _ in 0..2 {
        assert!(driver.advance(&mut out, |_| true, || 0.));
        assert_eq!(turns(&mut out), [Last, AtOnce]);
    }
    // Only the first clip after the interrupt takes the track at once.
    for (flags, first) in [(NORMAL, UnlessYielding), (NORMAL | INTERRUPT, AtOnce)] {
        assert_eq!(driver.request(22, 3, flags, &mut out), 0);
        assert!(driver.advance(&mut out, |_| true, || 0.));
        assert_eq!(turns(&mut out), [first, UnlessYielding, UnlessYielding]);
        assert_eq!(driver.request(22, 4, NORMAL, &mut out), 0);
        assert!(driver.advance(&mut out, |_| true, || 0.));
        turns(&mut out);
    }
}

/// An interrupt inside a round that asks for the loop itself starts a clip
/// that waits all the same. The next request has nothing left of it.
#[test]
fn an_interrupt_into_the_own_loop_does_not_reach_past_its_first_clip() {
    let (mut driver, mut out) = round(vec![
        (4, state(9, &[2, 3], vec![animate(None, 1, 11)])),
        (2, state(0, &[4], vec![])),
        (3, state(1, &[4], vec![animate(None, 1, 97)])),
    ]);
    let first = |driver: &mut SavedDriver, out: &mut Frame, target| {
        for _ in 0..4 {
            out.changes
                .retain(|c| matches!(c, TrackChange::Play { .. }));
            if let Some(TrackChange::Play { turn, .. }) = out.changes.pop() {
                assert_eq!(driver.actors[&22].current, target);
                return turn;
            }
            assert!(driver.advance(out, |_| true, || 0.));
        }
        panic!("no clip");
    };
    out.changes.clear();
    assert!(driver.advance(&mut out, |_| true, || 0.));
    assert_eq!(driver.actors[&22].current, 2);
    // Without another target a request for the own loop changes nothing.
    assert_eq!(driver.request(22, 3, NORMAL, &mut out), 0);
    let flags = NORMAL | CLEAR | INTERRUPT;
    assert_eq!(driver.request(22, 4, flags, &mut out), 0);
    assert_eq!(first(&mut driver, &mut out, 4), Turn::Last);
    assert!(driver.interrupted.is_empty());
    assert_eq!(driver.request(22, 3, NORMAL, &mut out), 0);
    assert_eq!(first(&mut driver, &mut out, 3), Turn::UnlessYielding);
}

/// A stop lets the clip before it end, and the save names that clip as well.
#[cfg(native_stubs)]
#[test]
fn a_save_names_the_clip_that_a_later_one_or_a_stop_waits_for() {
    for last in [animate(None, 1, 98), animate(None, 1, 0)] {
        let (mut driver, mut out) = round(vec![
            (4, state(3, &[2], vec![animate(None, 1, 97)])),
            (2, state(3, &[4], vec![last])),
        ]);
        let first = out.changes.pop().unwrap();
        // The first clip lets go of the actor but still plays.
        driver.actors.get_mut(&22).unwrap().playing = false;
        driver.request(22, 2, NORMAL, &mut out);
        step(&mut driver, &mut out);
        let named = 1 + out.changes.len();
        let plays = matches!(out.changes[0], TrackChange::Play { .. });
        assert!(
            plays
                || matches!(
                    out.changes[0],
                    TrackChange::Stop {
                        turn: Turn::Last,
                        ..
                    }
                )
        );
        let mut actor = snapshot::empty_actor(22);
        driver.actors[&22].persist_clips(&mut actor, |_| true);
        assert_eq!(actor.track.layers.len(), if plays { named } else { 1 });
        assert_eq!(actor.track.counter != 0, plays);
        // Without it nothing is left to name.
        drop(first);
        driver.actors[&22].persist_clips(&mut actor, |_| true);
        assert_eq!(actor.track.layers.len(), usize::from(plays));
    }
}

/// The game lets an actor go before the end of its clip, once that and all
/// others of it have sent their events.
#[test]
fn a_clip_lets_its_actor_go_in_its_last_moments() {
    let begin = |flags| {
        let (mut driver, mut out) = round_in(
            flags,
            vec![
                (4, state(3, &[2], vec![animate(None, 1, 97)])),
                (2, state(3, &[4], vec![animate(None, 1, 98)])),
            ],
        );
        let Some(TrackChange::Play { ticket, .. }) = out.changes.pop() else {
            panic!("no clip");
        };
        assert_eq!(driver.request(22, 2, NORMAL, &mut out), 0);
        (driver, out, ticket)
    };
    let goes = |driver: &mut SavedDriver, out: &mut Frame| {
        step(driver, out);
        driver.actors[&22].current == 2
    };

    let (mut driver, mut out, clip) = begin(0);
    assert!(!goes(&mut driver, &mut out));
    clip.end.draws_near(0.54);
    assert!(!goes(&mut driver, &mut out));
    clip.end.draws_near(0.53);
    assert!(goes(&mut driver, &mut out));
    // The clip that still plays holds nobody, and the save names both.
    assert_eq!(driver.actors[&22].older.len(), 1);

    // One that carries its owner plays out, unless the graph says otherwise.
    for (flags, early) in [(0, false), (MOVERS_OVERLAP, true)] {
        let (mut driver, mut out, clip) = begin(flags);
        clip.moves_owner.get_or_init(|| ());
        clip.end.draws_near(0.01);
        assert_eq!(goes(&mut driver, &mut out), early);
        // Its end, however it comes, always lets the actor go.
        drop(clip);
        step(&mut driver, &mut out);
        assert_eq!(driver.actors[&22].current, 2);
    }

    // Another clip of the actor still has events to send.
    let (mut driver, mut out, clip) = begin(0);
    let other = Arc::new(ActiveClip::default());
    let record = ((801, 7), Arc::downgrade(&other));
    driver.actors.get_mut(&22).unwrap().older.push(record);
    clip.end.draws_near(0.1);
    assert!(!goes(&mut driver, &mut out));
    other.end.draws_near(1.);
    assert!(goes(&mut driver, &mut out));
}

/// A stage on which a priority has so many seconds left to play.
struct Busy(f32);

impl props::Scene for Busy {
    fn live(&self, _: u64) -> bool {
        true
    }
    fn random(&mut self) -> f64 {
        0.
    }
    fn create_prop(&mut self, _: u64, _: Tgi, _: Option<&str>) -> props::PropOutcome {
        props::PropOutcome::Absent
    }
    fn retire_prop(&mut self, _: u64) {}
    fn rest(&self, _: u64, _: u32) -> f32 {
        self.0
    }
}

#[test]
fn a_loop_goes_on_early_but_not_ahead_of_a_long_queue() {
    let (mut driver, mut out) = round(vec![
        (3, state(1, &[4], vec![animate(None, 1, 97)])),
        (4, state(9, &[4, 3], vec![animate(None, 1, 11)])),
    ]);
    let Some(TrackChange::Play { ticket, .. }) = out.changes.pop() else {
        panic!("no clip");
    };
    let mut plays = |rest| {
        assert!(driver.advance_in(&mut out, &mut Busy(rest)).is_ok());
        match out.changes.pop() {
            Some(TrackChange::Play { ticket, .. }) => Some(ticket),
            _ => None,
        }
    };
    // The first round still belongs to the request that led here.
    ticket.end.draws_near(1.16);
    assert!(plays(0.).is_none());
    ticket.end.draws_near(0.53);
    let ticket = plays(0.).expect("the second round");
    ticket.end.draws_near(1.17);
    assert!(plays(0.).is_none());
    ticket.end.draws_near(1.16);
    assert!(plays(2.1).is_none());
    assert!(plays(2.).is_some());
}
