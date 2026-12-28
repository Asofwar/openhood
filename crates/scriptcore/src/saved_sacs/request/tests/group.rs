//! Roles that gather in a join state and go on as a group.

use super::*;

const LAST: u32 = 5;

/// Roles 22 and 23 stand in state 1. Both ways on lead through the join state
/// 2 with the nodes `nodes`: to the shared state 3 and from there to 4 and 5.
fn gathering(nodes: Vec<Action>) -> (SavedDriver, Frame) {
    let mut graph = fixture().graph;
    Arc::get_mut(&mut graph).unwrap().transitions = [
        (1, state(3, &[2], vec![])),
        (2, state(JOIN, &[3], nodes)),
        (3, state(3 | SYNC, &[4], vec![])),
        (4, state(0, &[LAST], vec![])),
        (LAST, state(3, &[1], vec![])),
    ]
    .into();
    let mut driver = SavedDriver::new_runtime(super::super::super::FACIAL_IDLE, graph, -2);
    subscribe(&mut driver);
    driver.set_actor(22, 801);
    driver.set_actor(23, 802);
    let mut out = Frame::default();
    for role in [22, 23] {
        assert!(driver.enter(role, 1, &mut out).is_ok());
    }
    step(&mut driver, &mut out);
    assert_eq!(standing(&driver), [1, 1]);
    (driver, out)
}

fn standing(driver: &SavedDriver) -> [u32; 2] {
    [22, 23].map(|role| driver.actors[&role].current)
}

fn ask(driver: &mut SavedDriver, role: u32, target: u32, out: &mut Frame) {
    assert_eq!(driver.request(role, target, NORMAL, out), 0);
    out.events.clear();
}

/// Runs the driver until it rests and returns everything it said.
fn settle(driver: &mut SavedDriver, out: &mut Frame) -> Vec<(u32, u32)> {
    let mut seen = Vec::new();
    for _ in 0..20 {
        if !driver.needs_update() {
            return seen;
        }
        seen.extend(step(driver, out));
    }
    panic!("the driver never rests: {:?} {seen:?}", standing(driver));
}

#[test]
fn the_first_role_in_a_join_state_waits_and_the_last_one_leads_the_group_out() {
    let (mut driver, mut out) = gathering(vec![]);
    ask(&mut driver, 22, LAST, &mut out);
    assert_eq!(settle(&mut driver, &mut out), []);
    assert_eq!(standing(&driver), [2, 1]);
    assert!(!driver.ready());
    assert_eq!(driver.selected_actor, 0);

    ask(&mut driver, 23, LAST, &mut out);
    assert_eq!(step(&mut driver, &mut out), []);
    assert_eq!(standing(&driver), [2, 2]);
    assert_eq!(driver.selected_actor, 23);
    // One role moves the group. The other stands where it stands.
    assert_eq!(step(&mut driver, &mut out), [(3, 3), (7, 2), (5, 0)]);
    assert_eq!(standing(&driver), [3, 3]);
    // The first state that is not shared ends the group.
    assert_eq!(step(&mut driver, &mut out), []);
    assert_eq!(standing(&driver), [4, 4]);
    assert_eq!(driver.selected_actor, 0);
    let arrival = |role| [(3, LAST), (7, 2), (5, role), (11, role), (11, LAST)];
    assert_eq!(
        step(&mut driver, &mut out),
        [arrival(22), arrival(23)].concat()
    );
    assert_eq!(standing(&driver), [LAST, LAST]);
    assert!(!driver.needs_update());
}

#[test]
fn only_a_role_that_waits_plays_the_nodes_of_a_join_state() {
    let (mut driver, mut out) = gathering(vec![animate(None, 0, 99)]);
    let plays = |driver: &mut SavedDriver, out: &mut Frame| {
        step(driver, out);
        out.changes
            .iter()
            .filter(|change| matches!(change, TrackChange::Play { .. }))
            .count()
    };
    ask(&mut driver, 22, LAST, &mut out);
    assert_eq!(plays(&mut driver, &mut out), 1);
    ask(&mut driver, 23, LAST, &mut out);
    assert_eq!(plays(&mut driver, &mut out), 1);
    // The clip of the waiting role still runs, and holds nobody.
    step(&mut driver, &mut out);
    assert_eq!(standing(&driver), [3, 3]);
}

#[test]
fn the_end_of_a_clip_does_not_end_the_wait_for_the_others() {
    let (mut driver, mut out) = gathering(vec![animate(None, 0, 99)]);
    ask(&mut driver, 22, LAST, &mut out);
    step(&mut driver, &mut out);
    finish(&mut out);
    settle(&mut driver, &mut out);
    // Neither do the answer to a bridge, a new target or a pause.
    driver.resume_bridge(22);
    assert_eq!(
        driver.request(22, 3, NORMAL | INTERRUPT | CLEAR, &mut out),
        0
    );
    assert!(!driver.set_paused(22, true));
    assert!(driver.set_paused(22, false));
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [2, 1]);
}

#[test]
fn a_role_alone_gathers_with_nobody() {
    let (mut driver, mut out) = gathering(vec![animate(None, 0, 99)]);
    driver.set_actor(23, 0);
    ask(&mut driver, 22, LAST, &mut out);
    settle(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, LAST);
    assert!(out.changes.is_empty());
}

#[test]
fn the_group_leaves_for_a_state_of_its_own_only_when_every_role_has_a_target() {
    let (mut driver, mut out) = gathering(vec![]);
    ask(&mut driver, 22, 2, &mut out);
    settle(&mut driver, &mut out);
    ask(&mut driver, 23, LAST, &mut out);
    settle(&mut driver, &mut out);
    // 22 is where it wants to be and has no target yet.
    assert_eq!(standing(&driver), [2, 2]);
    assert!(driver.actors[&22].destination.is_none());
    assert!(!driver.needs_update());
    assert!(!driver.ready());
    ask(&mut driver, 22, LAST, &mut out);
    assert!(driver.needs_update());
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [LAST, LAST]);
}

#[test]
fn a_shared_target_is_reached_once_for_the_whole_group() {
    let (mut driver, mut out) = gathering(vec![]);
    for role in [22, 23] {
        out.bridge = Some((100 + role, role));
        ask(&mut driver, role, 3, &mut out);
    }
    out.bridge = None;
    let seen = settle(&mut driver, &mut out);
    let arrivals = seen.iter().filter(|&&event| event == (3, 3)).count();
    assert_eq!(arrivals, 1, "{seen:?}");
    let group = [(11, GROUP_ACTOR), (11, 3)];
    assert_eq!(seen[seen.len() - 2..], group);
    assert_eq!(standing(&driver), [3, 3]);
    assert!(driver
        .actors
        .values()
        .all(|role| role.destination.is_none()));
    out.release.sort_by_key(|bridge| format!("{bridge:?}"));
    assert_eq!(out.release, [Bridge::Live(122, 22), Bridge::Live(123, 23)]);
}

/// The group of `gathering` in the join state 2, led by 23. `ways` replaces
/// the flags and successors of the states from 2 on.
fn gathered(ways: &[(u32, &[u32])]) -> (SavedDriver, Frame) {
    let (mut driver, mut out) = gathering(vec![]);
    for role in [22, 23] {
        ask(&mut driver, role, 2, &mut out);
        settle(&mut driver, &mut out);
    }
    assert_eq!(driver.selected_actor, 23);
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    for (name, &(flags, successors)) in (2..).zip(ways) {
        let clip = vec![animate(None, 0, name.into())];
        graph
            .transitions
            .insert(name, state(flags, successors, clip));
    }
    (driver, out)
}

/// From the join state 2 over the shared states 3 and 4 to the shared state 5.
const SHARED_WAY: [(u32, &[u32]); 4] = [
    (JOIN, &[3]),
    (PUBLIC | SYNC, &[4]),
    (SYNC, &[LAST]),
    (PUBLIC | SYNC, &[]),
];

fn targets(driver: &SavedDriver) -> [Option<u32>; 2] {
    [22, 23].map(|role| driver.actors[&role].destination.map(|r| r.state))
}

#[test]
fn a_request_goes_to_the_leader_when_every_path_is_shared() {
    let (mut driver, mut out) = gathered(&SHARED_WAY);
    ask(&mut driver, 23, 3, &mut out);
    step(&mut driver, &mut out);
    assert_eq!(standing(&driver), [3, 3]);
    // The leader has nowhere to go, but its clip still runs.
    assert_eq!(targets(&driver), [None, None]);
    ask(&mut driver, 22, LAST, &mut out);
    assert_eq!(targets(&driver), [None, Some(LAST)]);
    let mut seen = Vec::new();
    for _ in 0..8 {
        finish(&mut out);
        seen.extend(step(&mut driver, &mut out));
    }
    assert_eq!(standing(&driver), [LAST, LAST]);
    // Rest reported from another state would be an error in the script that
    // waits for its own one.
    let rests: Vec<_> = seen.iter().filter(|&&(kind, _)| kind == 11).collect();
    assert_eq!(rests, [&(11, GROUP_ACTOR), &(11, LAST)], "{seen:?}");
    let arrival = seen.iter().position(|&event| event == (3, LAST)).unwrap();
    assert!(seen[arrival..].contains(&(5, GROUP_ACTOR)), "{seen:?}");
}

#[test]
fn a_leader_with_a_target_of_its_own_takes_the_request_after_it() {
    for (flags, clears) in [(NORMAL, false), (NORMAL | CLEAR, true)] {
        let (mut driver, mut out) = gathered(&SHARED_WAY);
        ask(&mut driver, 23, 3, &mut out);
        assert_eq!(driver.request(22, LAST, flags, &mut out), 0);
        let queue: Vec<_> = driver.actors[&23].queue.iter().map(|r| r.state).collect();
        assert_eq!(queue, if clears { vec![] } else { vec![LAST] });
        assert_eq!(
            targets(&driver),
            [None, Some(if clears { LAST } else { 3 })]
        );
        for _ in 0..8 {
            finish(&mut out);
            step(&mut driver, &mut out);
        }
        assert_eq!(standing(&driver), [LAST, LAST]);
    }
}

#[test]
fn a_role_keeps_a_request_when_a_path_leaves_the_shared_states() {
    const HERE: u32 = PUBLIC | SYNC;
    type Ways<'a> = &'a [(u32, &'a [u32])];
    let cases: [(Ways, bool); 7] = [
        // The only path.
        (&[(JOIN, &[4]), (HERE, &[]), (0, &[3])], true),
        // A longer path beside a shared one, and one behind a shared state.
        (&[(JOIN, &[3, 4]), (HERE, &[]), (0, &[3])], true),
        (
            &[(JOIN, &[3, 4]), (HERE, &[]), (SYNC, &[5]), (0, &[3])],
            true,
        ),
        // A path no request may take, one to another place and one back.
        (
            &[(JOIN, &[3, 4]), (HERE, &[]), (PUBLIC | EXPLICIT, &[3])],
            false,
        ),
        (&[(JOIN, &[3, 4]), (HERE, &[]), (0, &[5]), (0, &[])], false),
        (&[(JOIN, &[3, 4]), (HERE, &[]), (0, &[2])], false),
        // No path at all.
        (&[(JOIN, &[]), (HERE, &[])], false),
    ];
    for (ways, keeps) in cases {
        let (driver, _) = gathered(ways);
        assert_eq!(driver.recipient(22, 3) == 22, keeps, "{ways:x?}");
        assert_eq!(driver.recipient(23, 3), 23);
    }
}

#[test]
fn a_clip_of_a_shared_state_ends_for_the_group() {
    let (mut driver, mut out) = gathering(vec![]);
    let clip = vec![animate(None, 0, 99)];
    let graph = Arc::get_mut(&mut driver.graph).unwrap();
    graph.transitions.insert(3, state(3 | SYNC, &[4], clip));
    for role in [22, 23] {
        ask(&mut driver, role, 3, &mut out);
    }
    while standing(&driver) != [3, 3] {
        assert!(driver.needs_update());
        step(&mut driver, &mut out);
    }
    events(&mut out);
    finish(&mut out);
    let ended = step(&mut driver, &mut out);
    assert_eq!(ended[..2], [(7, 2), (5, GROUP_ACTOR)]);
}

#[cfg(native_stubs)]
#[test]
fn a_save_keeps_the_wait_for_the_others() {
    let (mut driver, mut out) = gathering(vec![]);
    ask(&mut driver, 22, LAST, &mut out);
    settle(&mut driver, &mut out);
    let saved = driver.persisted(|_| None).unwrap();
    assert_eq!(saved.actors[0].control, CONTROL_GROUP);
    let mut restored = SavedDriver::new(saved, Arc::clone(&driver.graph)).unwrap();
    restored.resume_restored(&mut |_| None);
    settle(&mut restored, &mut out);
    assert_eq!(standing(&restored), [2, 1]);
    ask(&mut restored, 23, LAST, &mut out);
    settle(&mut restored, &mut out);
    assert_eq!(standing(&restored), [LAST, LAST]);
}

/// A role that is led has a target but takes no step of its own.
#[cfg(native_stubs)]
#[test]
fn a_save_keeps_the_requests_of_a_role_that_is_led() {
    let (mut driver, mut out) = gathering(vec![]);
    ask(&mut driver, 22, 3, &mut out);
    ask(&mut driver, 22, LAST, &mut out);
    ask(&mut driver, 23, 3, &mut out);
    while standing(&driver) != [2, 2] {
        assert!(driver.needs_update());
        step(&mut driver, &mut out);
    }
    let saved = driver.persisted(|_| None).unwrap();
    let led = &saved.actors[0];
    assert_eq!((led.states, led.flags), ([2, 0, 0, 0, 3, 3], NORMAL));
    assert_eq!(led.queued_states, [(LAST, NORMAL)]);
    let mut older = saved.clone();
    for actor in &mut older.actors {
        actor.states.swap(3, 5);
    }
    let mut unflagged = saved.clone();
    unflagged.actors[0].flags = 0;
    for saved in [saved, older, unflagged] {
        let mut restored = SavedDriver::new(saved, Arc::clone(&driver.graph)).unwrap();
        subscribe(&mut restored);
        restored.resume_restored(&mut |_| None);
        settle(&mut restored, &mut out);
        assert_eq!(standing(&restored), [3, 3]);
        ask(&mut restored, 23, LAST, &mut out);
        settle(&mut restored, &mut out);
        assert_eq!(standing(&restored), [LAST, LAST]);
    }
}

/// Both roles stand in the shared state 3 and go on to 4, which is not shared.
/// The leader goes only while the other one has a target too.
#[cfg(native_stubs)]
#[test]
fn a_load_of_an_older_build_keeps_the_target_of_a_role_that_is_led() {
    let (mut driver, mut out) = gathering(vec![]);
    for role in [22, 23] {
        ask(&mut driver, role, 3, &mut out);
    }
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [3, 3]);
    for role in [22, 23] {
        ask(&mut driver, role, 4, &mut out);
    }
    let saved = driver.persisted(|_| None).unwrap();
    assert_eq!(saved.selected_actor, 23);
    let led = &saved.actors[0];
    assert_eq!((led.states, led.flags), ([3, 0, 0, 0, 4, 4], NORMAL));
    let mut older = saved.clone();
    for actor in &mut older.actors {
        actor.states.swap(3, 5);
    }
    for saved in [saved, older] {
        let mut restored = SavedDriver::new(saved, Arc::clone(&driver.graph)).unwrap();
        subscribe(&mut restored);
        restored.resume_restored(&mut |_| None);
        settle(&mut restored, &mut out);
        assert_eq!(standing(&restored), [4, 4]);
    }
}

#[test]
fn the_group_shares_the_return_state_from_the_moment_it_forms() {
    let (mut driver, mut out) = gathering(vec![]);
    ask(&mut driver, 22, 2, &mut out);
    settle(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].returning, 2);
    ask(&mut driver, 23, LAST, &mut out);
    step(&mut driver, &mut out);
    assert_eq!(standing(&driver), [2, 2]);
    assert_eq!(driver.selected_actor, 23);
    // A return asked for before the leader takes its next step.
    ask(&mut driver, 22, 0, &mut out);
    assert!(driver.actors[&22]
        .destination
        .is_some_and(|request| request.state == LAST));
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [LAST, LAST]);
}

#[test]
fn a_partner_that_is_cleared_leaves_the_waiting_role_until_a_reset() {
    let (mut driver, mut out) = gathering(vec![]);
    ask(&mut driver, 22, LAST, &mut out);
    settle(&mut driver, &mut out);
    driver.set_actor(23, 0);
    // Only an arrival ends the wait. The waiting role takes no steps itself.
    settle(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, 2);
    assert_eq!(driver.actors[&22].control, CONTROL_GROUP);

    assert_eq!(driver.request(22, RESET, NORMAL, &mut out), 0);
    assert_eq!(driver.actors[&22].control, 0);
    // Alone it passes the join state.
    assert!(driver.enter(22, 1, &mut out).is_ok());
    ask(&mut driver, 22, LAST, &mut out);
    settle(&mut driver, &mut out);
    assert_eq!(driver.actors[&22].current, LAST);
}

#[test]
fn a_partner_that_enters_again_still_completes_the_group() {
    let (mut driver, mut out) = gathering(vec![]);
    ask(&mut driver, 22, LAST, &mut out);
    settle(&mut driver, &mut out);
    assert!(driver.enter(23, 1, &mut out).is_ok());
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [2, 1]);
    ask(&mut driver, 23, LAST, &mut out);
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [LAST, LAST]);
}

#[test]
fn a_waiting_role_that_enters_again_waits_no_longer_and_gathers_anew() {
    let (mut driver, mut out) = gathering(vec![]);
    ask(&mut driver, 22, LAST, &mut out);
    settle(&mut driver, &mut out);
    assert!(driver.enter(22, 1, &mut out).is_ok());
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [1, 1]);
    assert_eq!(driver.actors[&22].control, 0);
    // The other role is the first in the join state now.
    ask(&mut driver, 23, LAST, &mut out);
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [1, 2]);
    ask(&mut driver, 22, LAST, &mut out);
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [LAST, LAST]);
}

#[test]
fn a_paused_follower_holds_the_group_where_it_stands() {
    let (mut driver, mut out) = gathering(vec![]);
    for role in [22, 23] {
        ask(&mut driver, role, LAST, &mut out);
        step(&mut driver, &mut out);
    }
    assert_eq!(driver.selected_actor, 23);
    assert!(driver.set_paused(22, true));
    settle(&mut driver, &mut out);
    // The target is no shared state, so nobody sets out for it alone.
    assert_eq!(standing(&driver), [2, 2]);
    assert!(driver.set_paused(22, false));
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [LAST, LAST]);
}

#[test]
fn the_step_that_forms_the_group_reaches_no_target_for_the_others() {
    let (mut driver, mut out) = gathering(vec![]);
    ask(&mut driver, 22, 2, &mut out);
    settle(&mut driver, &mut out);
    // The waiting role wants to come here once more.
    assert_eq!(driver.request(22, 2, NORMAL | REENTER, &mut out), 0);
    ask(&mut driver, 23, 2, &mut out);
    step(&mut driver, &mut out);
    assert_eq!(standing(&driver), [2, 2]);
    assert_eq!(driver.selected_actor, 23);
    assert!(driver.actors[&23].destination.is_none());
    assert!(driver.actors[&22].destination.is_some_and(|r| r.state == 2));
}

#[test]
fn a_role_that_joins_late_goes_on_with_the_group() {
    let (mut driver, mut out) = gathering(vec![]);
    Arc::get_mut(&mut driver.graph).unwrap().actors.insert(24);
    for role in [22, 23] {
        ask(&mut driver, role, 3, &mut out);
    }
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [3, 3]);
    driver.set_actor(24, 803);
    assert!(driver.enter(24, 3, &mut out).is_ok());
    // An entry into a shared state leaves the leader in place.
    assert_eq!(driver.selected_actor, 23);
    for role in [22, 24, 23] {
        ask(&mut driver, role, LAST, &mut out);
    }
    settle(&mut driver, &mut out);
    assert_eq!(standing(&driver), [LAST, LAST]);
    assert_eq!(driver.actors[&24].current, LAST);
}
