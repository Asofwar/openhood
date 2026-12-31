//! What scripts see of the installed state machines, and when.
use super::release::active;
use super::*;
use crate::saved_native_reader::{
    component_queries::{playback, SavedComponents},
    enter_sacs_state, sacs, set_driver_actor,
};
use anyhow::Context as _;
use oh_formats::audio_layers::name_hash;

/// Graph, parameters, entry, the requests of its script and the script events.
type Script = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
    &'static [&'static str],
    &'static [u32],
);

const SCRIPTS: [Script; 7] = [
    (
        "sit_template",
        &[],
        "Enter_N",
        &["Sit", "sitting_living", "Exit_N"],
        &[100],
    ),
    (
        "ChairDining",
        &[],
        "In_NoTable_N",
        &["Sitting - No Table", "Out_NoTable_N"],
        &[100, 120],
    ),
    (
        "eat",
        &[("eatPosture", "standing"), ("UtensilType", "fork")],
        "Enter",
        &["Loop Eat", "Exit"],
        &[],
    ),
    (
        "BedSleep",
        &[],
        "Enter_BedSleep_Route0",
        &["Sleep", "Sleep", "ExitStanding"],
        &[550, 551, 550, 551],
    ),
    (
        "Socialize",
        &[],
        "Enter",
        &["Socialize", "Socialize", "Exit"],
        &[],
    ),
    ("toilet", &[], "Enter", &["putDown", "flush", "Exit"], &[]),
    ("sink", &[], "Enter", &["Check", "Exit Working"], &[]),
];

/// A script that asks for one state after the other never waits for ever, and
/// hears every event of the clips on its way.
#[test]
#[ignore = "requires the installed JAZZ and animation packages"]
fn installed_requests_end_in_time() -> Result<()> {
    let vfs = crate::resources::player_vfs()?;
    for (name, parameters, enter, states, events) in SCRIPTS {
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let graph = Tgi {
            type_id: GRAPH_TYPE,
            group: 0,
            instance: crate::clip_ids::name_hash(name.as_bytes()),
        };
        let entry = vfs.get(&graph).context(name)?;
        let _world = mount()?;
        active(|reader| {
            reader.sacs_random = crate::route_search::scoring::NativeRandom::new(7);
            let host = reader.world.handle_for_guid(HOST).unwrap();
            let mut host = reader.world.get(host).unwrap().clone();
            host.destination_frame = Some(Default::default());
            host.transform = Some(oh_world::native_objects::NativeTransform {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                parent: None,
            });
            let mut other = host.clone();
            other.guid = HOST + 1;
            reader.world = NativeObjects::from_saved([host, other]).unwrap();
            for id in [HOST, HOST + 1] {
                let sim = SavedComponents::catalog_sim(None, true);
                reader.components.insert(id, sim);
            }
        });
        let definitions = Arc::new(parse_graph_definitions(&vfs.read(&entry)?)?);
        let handle = acquire_driver_with(HOST, graph, -2, |_| Ok(Some(definitions)));
        let role = name_hash("x");
        set_driver_actor(handle, role, HOST);
        set_driver_actor(handle, name_hash("y"), HOST + 1);
        let queue = crate::saved_event_queues::tests::connect(|_| ());
        with_driver(handle, |driver| {
            for age in ["x:Age", "y:Age", "Age"] {
                driver.set_param(name_hash(age), name_hash("adult"));
            }
            for (name, value) in parameters {
                driver.set_param(name_hash(name), name_hash(value));
            }
            driver.attach_queue(crate::saved_event_queues::retain(queue));
            for kind in [3, 5, 6] {
                driver.update_event_filter(0x50, kind, 0, 1);
            }
        });
        enter_sacs_state(handle, role, name_hash(enter));
        let (mut frame, mut before) = (0, "");
        let mut heard = Vec::new();
        for state in states {
            let target = name_hash(state);
            let code = sacs::request_state(handle, role, target, 0x40, 0, 0, 0);
            let begun = frame;
            let mut reached = (before == *state).then_some(0);
            let mut done = None;
            before = state;
            while code == 0 && done.is_none() && frame < begun + 3000 {
                sacs::update_sacs();
                playback::advance(1. / 30., 1. / 30.);
                frame += 1;
                for (kind, id) in crate::saved_event_queues::tests::drain(queue) {
                    let now = frame - begun;
                    match kind {
                        3 if id == target => reached = reached.or(Some(now)),
                        5 if reached.is_some() => done = done.or(Some(now)),
                        6 => heard.push(id),
                        _ => {}
                    }
                }
            }
            assert_eq!(code, 0, "{name} {state}");
            assert!(done.is_some(), "{name} waits for {state} for ever");
        }
        assert_eq!(heard, *events, "{name}");
    }
    Ok(())
}
