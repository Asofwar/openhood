//! The installed graphs, urns and Reaper outfit a death goes through.
use super::*;
use crate::saved_sacs::{Frame, PropOutcome, Scene, TrackChange};
use anyhow::Context as _;
use oh_formats::{audio_layers::name_hash, types};

/// Every object is alive and every prop the graph asks for can be built.
pub(super) struct Stage;

impl Scene for Stage {
    fn live(&self, _: u64) -> bool {
        true
    }
    fn has_clip(&self, key: Tgi) -> bool {
        crate::object_factory::clip_exists(key).unwrap_or(true)
    }
    fn random(&mut self) -> f64 {
        0.5
    }
    fn create_prop(&mut self, _: u64, key: Tgi, _: Option<&str>) -> PropOutcome {
        let vfs = crate::resources::player_vfs().unwrap();
        let key = Tgi {
            type_id: types::OBJK,
            ..key
        };
        assert!(vfs.get(&key).is_some(), "no definition of the prop {key}");
        PropOutcome::Created(HOST + key.instance)
    }
    fn retire_prop(&mut self, _: u64) {}
}

struct Player {
    driver: SavedDriver,
    /// What the calls since the last frame have left to do.
    frame: Frame,
    /// Clips of the current state, by role object.
    clips: Vec<(u64, Tgi)>,
}

impl Player {
    fn new(graph: &str, roles: &[&str]) -> Result<Self> {
        let key = Tgi {
            type_id: GRAPH_TYPE,
            group: 0,
            instance: crate::clip_ids::name_hash(graph.as_bytes()),
        };
        let vfs = crate::resources::player_vfs()?;
        let entry = vfs.get(&key).context("the graph is not installed")?;
        let definitions = Arc::new(parse_graph_definitions(&vfs.read(&entry)?)?);
        let mut driver = SavedDriver::new_runtime(key, definitions, 20_000);
        for (index, role) in roles.iter().enumerate() {
            assert!(driver.has_actor(name_hash(role)), "{graph} has no {role}");
            driver.set_actor(name_hash(role), HOST + index as u64);
        }
        let queue = crate::saved_event_queues::create(std::ptr::null_mut());
        driver.attach_queue(crate::saved_event_queues::retain(queue));
        driver.update_event_filter(0, 3, 0, 1);
        crate::saved_event_queues::release(queue);
        Ok(Self {
            driver,
            frame: Frame::default(),
            clips: Vec::new(),
        })
    }

    /// The script goes on in the same frame, before any update.
    fn enter(&mut self, role: &str, state: &str) {
        self.driver
            .enter(name_hash(role), name_hash(state), &mut self.frame)
            .unwrap_or_else(|refusal| panic!("{role} cannot enter {state}: {refusal}"));
    }

    fn request(&mut self, role: &str, state: &str) {
        self.request_all(&[role], state);
    }

    /// The scripts ask for every role first and wait for the last one only.
    fn request_all(&mut self, roles: &[&str], state: &str) {
        let mut frame = std::mem::take(&mut self.frame);
        for role in roles {
            let code = self
                .driver
                .request(name_hash(role), name_hash(state), 0x40, &mut frame);
            assert_eq!(code, 0, "{role} asks for {state}");
        }
        self.settle(frame, state);
    }

    /// Ends every clip at once until `state` is reached and its clips are over.
    fn settle(&mut self, mut frame: Frame, state: &str) {
        let missing = crate::clip_ids::clip_instance_from_name("a_missingAnimation_demo");
        let arrival = [0x50, 3, name_hash(state)];
        self.clips.clear();
        let mut arrived = false;
        for _ in 0..64 {
            self.driver
                .advance_in(&mut frame, &mut Stage)
                .unwrap_or_else(|refusals| panic!("{state}: {}", refusals[0]));
            for change in std::mem::take(&mut frame.changes) {
                if let TrackChange::Play { object, clip, .. } = change {
                    assert_ne!(Some(clip.instance), missing, "{state} has no clip");
                    let vfs = crate::resources::player_vfs().unwrap();
                    assert!(vfs.get(&clip).is_some(), "{state} plays absent {clip}");
                    self.clips.push((object, clip));
                }
            }
            if arrived {
                return;
            }
            arrived = std::mem::take(&mut frame.events)
                .iter()
                .any(|event| event.key == arrival);
        }
        panic!("the script waits for {state} forever");
    }
}

#[test]
#[ignore = "requires the installed JAZZ and animation packages"]
fn installed_death_animation_reaches_every_style() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    for style in ["Meteor", "Fire", "Electrocution", "Starvation"] {
        let mut player = Player::new("DeathTypes", &["x"])?;
        player.enter("x", "Enter");
        player.request("x", style);
        // The meteor hides the body: that style has no clip of its own.
        assert_eq!(player.clips.is_empty(), style == "Meteor", "{style}");
        player.request("x", "Exit");
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires the installed JAZZ and animation packages"]
fn installed_reaper_sequence_plays_to_every_ending() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    // The Reaper and the ghost go through these states together.
    let both: &[&str] = &["x", "y"];
    let endings: [&[(&[&str], &str)]; 6] = [
        &[(both, "Accept")],
        &[(both, "Reject"), (both, "GhostJumpInGrave")],
        &[(both, "GhostKickedDive"), (both, "Kicked")],
        &[(both, "Unlucky")],
        &[(both, "DeathFlower")],
        &[(&["x"], "ExitNoSocial")],
    ];
    for ending in endings {
        let mut player = Player::new("DeathSequence", &["x", "y", "grave"])?;
        player.enter("x", "Enter");
        player.request("x", "ReaperBrushingHimself");
        player.enter("y", "Enter");
        player.enter("x", "Enter");
        for state in ["CreateTombstone", "ReaperPointAtGrave", "ReaperFloating"] {
            player.request("x", state);
        }
        for state in ["PoseElectrocution", "ElectrocutionToFloat", "GhostFloating"] {
            player.request("y", state);
            assert!(!player.clips.is_empty(), "{state} plays nothing");
        }
        for (roles, state) in ending {
            player.request_all(roles, state);
        }
        // The game leaves this one state machine where it is.
        if ending[0].1 != "ExitNoSocial" {
            player.request("y", "Exit");
            player.request("x", "Exit");
        }
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires the installed catalog"]
fn installed_urns_and_reaper_outfit_are_found_by_name() -> Result<()> {
    let vfs = crate::resources::player_vfs()?;
    let names = crate::name_guid_lookup::NameGuidLookup::read(vfs)?;
    for urn in ["UrnstoneHumanWealthy", "UrnstoneHumanPoor", "UrnstoneHuman"] {
        let key = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: names.by_name(Some(urn)),
        };
        assert!(vfs.get(&key).is_some(), "{urn} is {key}");
    }
    let outfit = Tgi {
        type_id: types::SIMO,
        group: 0,
        instance: crate::clip_ids::name_hash(b"YmDeath"),
    };
    assert!(vfs.get(&outfit).is_some());
    Ok(())
}

/// The same wait as the game's, with the real clips and the real scythe.
#[test]
#[ignore = "requires the installed JAZZ and animation packages"]
fn installed_reaper_appears_in_the_time_of_its_clips() -> Result<()> {
    use crate::saved_native_reader::{
        component_queries::{playback, SavedComponents},
        enter_sacs_state, sacs, set_driver_actor,
    };
    const REAPER: u64 = HOST;
    const GROUP: u32 = 0x4220_7261;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let outfit = Tgi {
        type_id: types::SIMO,
        group: 0,
        instance: crate::clip_ids::name_hash(b"YmDeath"),
    };
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .context("no reader")?
        .components
        .insert(REAPER, SavedComponents::catalog_sim(outfit, true));
    let graph = Tgi {
        type_id: GRAPH_TYPE,
        group: 0,
        instance: crate::clip_ids::name_hash(b"DeathSequence"),
    };
    let vfs = crate::resources::player_vfs()?;
    let entry = vfs.get(&graph).context("the graph is not installed")?;
    let definitions = Arc::new(parse_graph_definitions(&vfs.read(&entry)?)?);
    let handle = acquire_driver_with(REAPER, graph, -2, |_| Ok(Some(definitions)));
    assert_ne!(handle, 0);
    let (role, target) = (name_hash("x"), name_hash("ReaperBrushingHimself"));
    set_driver_actor(handle, role, REAPER);
    enter_sacs_state(handle, role, name_hash("Enter"));
    with_driver(handle, |driver| driver.update_event_filter(0, 5, GROUP, 1));
    assert_eq!(sacs::request_state(handle, role, target, 0x40, 0, 0, 0), 0);
    // Two clips play, one of them before the requested state.
    let arrived = (0..600).find(|_| {
        sacs::update_sacs();
        playback::advance(1. / 30., 1. / 30.);
        with_driver(handle, |driver| driver.waiting_script())
            .flatten()
            .is_some_and(|place| {
                let actor = &place.actors[0];
                actor.current == target && actor.clips == 0
            })
    });
    assert!(arrived.is_some(), "the scythe or the Reaper never ends");
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}
