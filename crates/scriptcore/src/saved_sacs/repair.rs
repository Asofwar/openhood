//! Fits a saved driver to the graph that is installed now.
//!
//! A graph can change or vanish between two sessions. The game then loses
//! only the parts of that driver the graph does not know, never the world.

use oh_dbpf::Tgi;
use oh_formats::save_native::sacs::{Driver, GraphDefinitions};

/// A driver without actors, as the game leaves one whose graph is missing.
/// Its handle stays valid.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn empty_driver(graph: Tgi) -> Driver {
    Driver {
        graph,
        header_reserved: 0,
        priority: None,
        extra_options: Vec::new(),
        actors: Vec::new(),
        selected_actor: 0,
        parameter_flags: [0; 2],
        parameters: Vec::new(),
        text_parameters: Vec::new(),
    }
}

/// Drops what `graph` does not declare and says what that was.
///
/// An unknown actor ends the driver there: the actors before it stay, and
/// neither the selected actor nor the parameters are used. An unknown state
/// counts as no state.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn fit(saved: &mut Driver, graph: &GraphDefinitions) -> Vec<String> {
    let mut found = Vec::new();
    let end = saved
        .actors
        .iter()
        .position(|actor| !graph.actors.contains(&actor.name));
    if let Some(end) = end {
        found.push(format!("unknown actor {:08X}", saved.actors[end].name));
        saved.actors.truncate(end);
        saved.selected_actor = 0;
        saved.parameters.clear();
        saved.text_parameters.clear();
    }
    for actor in &mut saved.actors {
        let unknown = |state: u32| state != 0 && !graph.states.contains(&state);
        let lost_place = unknown(actor.states[0]) && unknown(actor.states[3]);
        for state in &mut actor.states {
            if unknown(*state) {
                found.push(format!("unknown state {state:08X}"));
                *state = 0;
            }
        }
        // Without a place and a goal the actor goes to a state it still knows.
        if lost_place {
            let [_, _, looped, _, returning, pending] = actor.states;
            actor.states[3] = [looped, pending, returning]
                .into_iter()
                .find(|state| *state != 0)
                .unwrap_or_default();
        }
        actor.queued_states.retain(|&(state, _)| {
            let keep = !unknown(state);
            if !keep {
                found.push(format!("unknown queued state {state:08X}"));
            }
            keep
        });
    }
    found
}
