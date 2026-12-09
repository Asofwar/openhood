//! Resolves references in saved route and animation data before managed load.

use std::collections::{hash_map::Entry, HashMap};
use std::io::{self, Write};

use anyhow::{ensure, Context, Result};
use oh_formats::save_native::{
    self,
    route::{self, ROUTE_GOAL_TYPE, ROUTE_TYPE},
    sacs::{self, DRIVER_TYPE},
};
use oh_world::native_objects::NativeObjects;

use crate::resources;

pub(super) fn validate(bytes: &[u8], world: &NativeObjects) -> Result<Vec<Option<u32>>> {
    let payloads = save_native::parse(bytes).context("index saved native payload table")?;
    let mut types = vec![None; payloads.len()];
    let mut graphs = HashMap::new();
    let mut drivers = 0;
    let mut routes = 0;
    let mut goals = 0;
    let mut bound_actors = 0;
    let mut external_actors = 0;
    for (ordinal, payload) in payloads.iter() {
        types[ordinal] = Some(payload.type_id);
        match payload.type_id {
            ROUTE_TYPE => {
                let saved = route::parse_route(payload.bytes)
                    .with_context(|| format!("read route payload {ordinal}"))?;
                if let Some(goal) = saved.goal_ordinal {
                    ensure!(
                        payloads
                            .get(goal)
                            .is_some_and(|target| target.type_id == ROUTE_GOAL_TYPE),
                        "route payload {ordinal} references a missing or different goal type"
                    );
                }
                routes += 1;
            }
            ROUTE_GOAL_TYPE => {
                route::parse_goal(payload.bytes)
                    .with_context(|| format!("read route goal payload {ordinal}"))?;
                goals += 1;
            }
            DRIVER_TYPE => {
                let saved = sacs::parse_driver(payload)
                    .with_context(|| format!("read SACS driver payload {ordinal}"))?;
                let graph = match graphs.entry(saved.graph) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        let bytes = resources::read_installed_resource(saved.graph)?;
                        let graph = sacs::parse_graph_definitions(&bytes)
                            .with_context(|| format!("read JAZZ definitions {}", saved.graph))?;
                        entry.insert(graph)
                    }
                };
                for actor in &saved.actors {
                    let mut states = actor
                        .states
                        .iter()
                        .chain(actor.queued_states.iter().map(|(state, _)| state));
                    ensure!(
                        graph.actors.contains(&actor.name)
                            && states.all(|state| *state == 0 || graph.states.contains(state)),
                        "SACS driver payload {ordinal} references an unknown actor or state"
                    );
                    ensure!(
                        actor
                            .track
                            .layers
                            .iter()
                            .flat_map(|layer| &layer.bindings)
                            .all(|(name, _)| graph.actors.contains(name)),
                        "SACS driver payload {ordinal} references an unknown layer actor"
                    );
                    if actor.object != 0 {
                        if world.handle_for_guid(actor.object).is_some() {
                            bound_actors += 1;
                        } else {
                            external_actors += 1;
                        }
                    }
                    for dependency in actor
                        .operations
                        .iter()
                        .filter_map(|op| usize::try_from(op.driver).ok())
                    {
                        ensure!(
                            payloads.get(dependency).is_some_and(|target| target.type_id == DRIVER_TYPE),
                            "SACS driver payload {ordinal} references a missing or different driver type"
                        );
                    }
                }
                drivers += 1;
            }
            _ => {}
        }
    }
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tIndexed saved native payload table ({} slots, {} payloads)",
        types.len(),
        types.iter().flatten().count(),
    );
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tValidated saved native bodies ({routes} routes, {goals} goals, {drivers} SACS drivers, {} installed JAZZ graphs, {bound_actors} actor bindings matched to placements, {external_actors} external actor bindings)",
        graphs.len(),
    );
    Ok(types)
}
