//! Two roles of an installed graph that move as a group while the script asks
//! only one of them for the next state.
use super::death::Stage;
use super::*;
use crate::saved_sacs::Frame;
use anyhow::Context as _;
use oh_formats::audio_layers::name_hash;

const REACHED: u32 = 3;
const RESTS: u32 = 11;

/// The roles `x` and `y`, entered in this order, as the scripts do it.
struct Pair {
    driver: SavedDriver,
}

impl Pair {
    fn new(graph: &str, entry: &str) -> Result<Self> {
        let key = Tgi {
            type_id: GRAPH_TYPE,
            group: 0,
            instance: crate::clip_ids::name_hash(graph.as_bytes()),
        };
        let vfs = crate::resources::player_vfs()?;
        let found = vfs.get(&key).context("the graph is not installed")?;
        let definitions = Arc::new(parse_graph_definitions(&vfs.read(&found)?)?);
        let mut driver = SavedDriver::new_runtime(key, definitions, 20_000);
        let queue = crate::saved_event_queues::create(std::ptr::null_mut());
        driver.attach_queue(crate::saved_event_queues::retain(queue));
        crate::saved_event_queues::release(queue);
        for kind in [REACHED, RESTS] {
            driver.update_event_filter(0, kind, 0, 1);
        }
        for (role, object) in [("x", HOST), ("y", HOST + 1)] {
            driver.set_actor(name_hash(role), object);
        }
        let mut frame = Frame::default();
        for role in ["x", "y"] {
            assert!(driver
                .enter(name_hash(role), name_hash(entry), &mut frame)
                .is_ok());
        }
        Ok(Self { driver })
    }

    /// Asks each role for its state and waits for the last one, like a script
    /// that yields only there. Every clip ends in the frame it began in.
    fn ask(&mut self, requests: &[(&str, &str)]) {
        let mut frame = Frame::default();
        for (role, state) in requests {
            let code = self
                .driver
                .request(name_hash(role), name_hash(state), 0x40, &mut frame);
            assert_eq!(code, 0, "{role} asks for {state}");
        }
        let target = name_hash(requests.last().unwrap().1);
        let mut arrived = false;
        for _ in 0..64 {
            assert!(self.driver.advance_in(&mut frame, &mut Stage).is_ok());
            frame.changes.clear();
            let events: Vec<_> = frame.events.drain(..).map(|event| event.key).collect();
            for pair in events.windows(2) {
                // The first event names the role, the second one the state.
                if pair[0][1] == RESTS && pair[1][1] == RESTS {
                    assert!(
                        arrived || pair[1][2] == target,
                        "rests in {:08X} on the way: {requests:?}",
                        pair[1][2]
                    );
                }
                arrived |= pair[0][1..] == [REACHED, target];
            }
            arrived |= events
                .last()
                .is_some_and(|key| key[1..] == [REACHED, target]);
            if arrived {
                return;
            }
        }
        panic!("the script waits for ever: {requests:?}");
    }
}

#[test]
#[ignore = "requires the installed JAZZ and animation packages"]
fn installed_groups_follow_a_request_of_one_role() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let carried: [(&str, &[&str]); 2] = [
        (
            "CarryToddler",
            &[
                "Tickle",
                "ClawAttack",
                "ChangeDiaper",
                "Chat",
                "GiveBottle",
                "PlayWith",
                "Snuggle",
                "TossInAir",
            ],
        ),
        ("PickUpPet", &["Pet", "Hug", "Smooch"]),
    ];
    for (graph, animations) in carried {
        let mut pair = Pair::new(graph, "Enter")?;
        pair.ask(&[("x", "PickUp"), ("y", "PickUp")]);
        for animation in animations {
            pair.ask(&[("x", "Carry"), ("y", "Carry")]);
            pair.ask(&[("x", animation)]);
            // Between two interactions each of them idles on its own.
            pair.ask(&[("x", "Carry"), ("y", "Carry")]);
            pair.ask(&[("x", "IdleX"), ("y", "IdleY")]);
        }
    }
    let mut lesson = Pair::new("TeachToWalk", "EnterStanding")?;
    lesson.ask(&[("x", "Start"), ("y", "Start")]);
    for _ in 0..2 {
        lesson.ask(&[("x", "StepTogether")]);
        lesson.ask(&[("x", "AdultStepBack")]);
        lesson.ask(&[("x", "Catch"), ("y", "Catch")]);
        lesson.ask(&[("x", "Start")]);
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}
