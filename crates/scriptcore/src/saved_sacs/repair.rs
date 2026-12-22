//! Fits a saved driver to the graph that is installed now.
//!
//! A graph can change or vanish between two sessions. The game then loses
//! only the parts of that driver the graph does not know, never the world.

use std::collections::BTreeSet;

use oh_dbpf::Tgi;
use oh_formats::save_native::sacs::{Driver, GraphDefinitions, GRAPH_TYPE};

/// A driver without actors, as the game leaves one whose graph is missing.
/// Its handle stays valid and it can be saved again.
pub(crate) fn empty_driver(graph: Option<Tgi>) -> Driver {
    Driver {
        graph: graph.unwrap_or(Tgi {
            type_id: GRAPH_TYPE,
            group: 0,
            instance: 0,
        }),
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
pub(crate) fn fit(saved: &mut Driver, graph: &GraphDefinitions) -> Vec<String> {
    let mut found = Vec::new();
    let mut names = BTreeSet::new();
    let known = |name: u32| graph.actors.contains(&name);
    // A name that comes twice would give one actor two states. The game never
    // writes that; it ends the driver as well.
    let end = saved
        .actors
        .iter()
        .position(|actor| !known(actor.name) || !names.insert(actor.name));
    if let Some(end) = end {
        let name = saved.actors[end].name;
        let what = if known(name) { "repeated" } else { "unknown" };
        found.push(format!("{what} actor {name:08X}"));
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
