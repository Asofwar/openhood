//! Resolves references in saved route and animation data before managed load.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Arc;

use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::save_native::{
    self,
    route::{self, ROUTE_GOAL_TYPE, ROUTE_TYPE},
    sacs::{self, GraphDefinitions, DRIVER_TYPE},
    NativePayload,
};
use oh_world::native_objects::NativeObjects;

use crate::{
    resources,
    saved_native_reader::SavedPayload,
    saved_routes::SavedRoute,
    saved_sacs::{repair, SavedDriver},
};

/// The definitions of an installed graph, or why the installation has none.
type Graph = Result<Arc<GraphDefinitions>, String>;

fn define(bytes: Option<&[u8]>) -> Graph {
    let bytes = bytes.ok_or("the graph is not installed")?;
    sacs::parse_graph_definitions(bytes)
        .map(Arc::new)
        .map_err(|error| format!("unreadable graph: {error}"))
}

/// `owners` names the object of each driver for the log.
pub(super) fn stage(
    bytes: &[u8],
    world: &NativeObjects,
    owners: &HashMap<usize, u64>,
) -> Result<Vec<Option<SavedPayload>>> {
    stage_with(bytes, world, owners, |key| {
        // Resources that cannot be searched say nothing about a graph. Taking
        // it for lost would empty every driver in the next save.
        let bytes = resources::find_installed_resource(key)?;
        Ok(define(bytes.as_deref()))
    })
}

/// Restores one driver. Whatever is wrong with it costs only this driver:
/// the second value lists what was lost.
fn restore_driver(
    payload: NativePayload<'_>,
    graph: impl FnOnce(Tgi) -> Result<Graph>,
    is_driver: impl Fn(usize) -> bool,
) -> Result<(SavedDriver, Vec<String>)> {
    let without_graph = |key, reason| Ok((SavedDriver::without_graph(key)?, vec![reason]));
    let mut saved = match sacs::parse_driver(payload) {
        Ok(saved) => saved,
        // Not even the graph key of such a body can be trusted.
        Err(error) => return without_graph(None, format!("unreadable body: {error}")),
    };
    let key = saved.graph;
    let graph = match graph(key)? {
        Ok(graph) => graph,
        Err(reason) => return without_graph(Some(key), reason),
    };
    let mut damage = repair::fit(&mut saved, &graph);
    for operation in saved
        .actors
        .iter_mut()
        .flat_map(|actor| &mut actor.operations)
    {
        let target = usize::try_from(operation.driver).ok();
        if target.is_some_and(|target| !is_driver(target)) {
            damage.push(format!("no driver {} to answer", operation.driver));
            operation.driver = -1;
        }
    }
    match SavedDriver::new(saved, Arc::clone(&graph)) {
        Ok(driver) => Ok((driver, damage)),
        Err(error) => {
            damage.push(format!("{error:#}"));
            let driver = SavedDriver::new(repair::empty_driver(Some(key)), graph)?;
            Ok((driver, damage))
        }
    }
}

fn stage_with(
    bytes: &[u8],
    world: &NativeObjects,
    owners: &HashMap<usize, u64>,
    mut load_graph: impl FnMut(Tgi) -> Result<Graph>,
) -> Result<Vec<Option<SavedPayload>>> {
    let payloads = save_native::parse(bytes).context("index saved native payload table")?;
    let mut objects: Vec<_> = (0..payloads.len()).map(|_| None).collect();
    let goals = payloads
        .iter()
        .filter(|(_, payload)| payload.type_id == ROUTE_GOAL_TYPE)
        .map(|(ordinal, payload)| {
            route::parse_goal(payload.bytes)
                .map(|goal| (ordinal, Arc::new(goal)))
                .with_context(|| format!("read route goal payload {ordinal}"))
        })
        .collect::<Result<HashMap<_, _>>>()?;
    let mut graphs: HashMap<Tgi, Graph> = HashMap::new();
    let mut damaged = 0;
    let mut drivers = 0;
    let mut routes = 0;
    let mut bound_actors = 0;
    let mut external_actors = 0;
    for (ordinal, payload) in payloads.iter() {
        let object = match payload.type_id {
            ROUTE_TYPE => {
                let saved = route::parse_route(payload.bytes)
                    .with_context(|| format!("read route payload {ordinal}"))?;
                let goal = saved.goal_ordinal.map(|goal| goals.get(&goal).cloned()
                    .with_context(|| format!("route payload {ordinal} references a missing or different goal type")))
                    .transpose()?;
                routes += 1;
                SavedPayload::Route(Box::new(SavedRoute::from_payloads(saved, goal)).into())
            }
            DRIVER_TYPE => {
                let (driver, damage) = restore_driver(
                    payload,
                    |key| {
                        if let Some(graph) = graphs.get(&key) {
                            return Ok(graph.clone());
                        }
                        let graph = load_graph(key)?;
                        graphs.insert(key, graph.clone());
                        Ok(graph)
                    },
                    |target| {
                        payloads
                            .get(target)
                            .is_some_and(|target| target.type_id == DRIVER_TYPE)
                    },
                )
                .with_context(|| format!("restore SACS driver payload {ordinal}"))?;
                if !damage.is_empty() {
                    damaged += 1;
                    let owner = owners.get(&ordinal).copied().unwrap_or_default();
                    let _ = writeln!(
                        io::stdout().lock(),
                        "BOOT_STAGE\tDamaged SACS driver {ordinal} of object {owner:016X}, graph {}: {}",
                        driver.graph_key(),
                        damage.join(", "),
                    );
                }
                for object in driver.bound_objects() {
                    if world.handle_for_guid(object).is_some() {
                        bound_actors += 1;
                    } else {
                        external_actors += 1;
                    }
                }
                drivers += 1;
                SavedPayload::Driver(Box::new(driver))
            }
            _ => SavedPayload::Unsupported(payload.type_id),
        };
        objects[ordinal] = Some(object);
    }
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tIndexed saved native payload table ({} slots, {} payloads)",
        objects.len(),
        objects.iter().flatten().count(),
    );
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tValidated saved native bodies ({routes} routes, {} goals, {drivers} SACS drivers, {} installed JAZZ graphs, {bound_actors} actor bindings matched to placements, {external_actors} external actor bindings, {damaged} damaged drivers)",
        goals.len(),
        graphs.values().filter(|graph| graph.is_ok()).count(),
    );
    Ok(objects)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_sacs::tests::fixture;
    use oh_formats::save_native::sacs::{Driver, DriverOperation, GRAPH_TYPE};
    use oh_formats::save_native::write;

    fn graph() -> Result<Arc<GraphDefinitions>> {
        Ok(fixture()?.definition().1)
    }

    fn saved() -> Result<Driver> {
        fixture()?.persisted(|_| None).context("driver state")
    }

    /// Restores the body and reads back what the next save would hold.
    fn round(bytes: &[u8], known: Result<(), String>) -> Result<(Driver, Vec<String>)> {
        let graph = graph()?;
        let payload = NativePayload {
            type_id: DRIVER_TYPE,
            bytes,
        };
        let (driver, damage) = restore_driver(payload, |_| Ok(known.map(|()| graph)), |n| n == 4)?;
        let state = driver.persisted(|_| Some(4)).context("driver state")?;
        let bytes = write::driver(&state)?;
        let again = sacs::parse_driver(NativePayload {
            type_id: DRIVER_TYPE,
            bytes: &bytes,
        })?;
        assert_eq!(again, state);
        Ok((state, damage))
    }

    #[test]
    fn a_whole_driver_is_not_changed() -> Result<()> {
        let saved = saved()?;
        let (state, damage) = round(&write::driver(&saved)?, Ok(()))?;
        assert_eq!(state, saved);
        assert!(damage.is_empty());
        Ok(())
    }

    #[test]
    fn a_missing_graph_leaves_an_empty_driver_with_its_key() -> Result<()> {
        let saved = saved()?;
        let (state, damage) = round(&write::driver(&saved)?, Err("no graph".into()))?;
        assert_eq!(state, repair::empty_driver(Some(saved.graph)));
        assert_eq!(damage, ["no graph"]);
        Ok(())
    }

    #[test]
    fn an_unreadable_body_is_never_written_back() -> Result<()> {
        let mut bytes = write::driver(&saved()?)?;
        bytes.pop();
        let (state, damage) = round(&bytes, Ok(()))?;
        assert_eq!(state, repair::empty_driver(None));
        assert_eq!(state.graph.type_id, GRAPH_TYPE);
        assert_eq!(damage.len(), 1);
        assert!(damage[0].starts_with("unreadable body: "));
        Ok(())
    }

    #[test]
    fn an_unknown_actor_ends_the_driver_there() -> Result<()> {
        let mut saved = saved()?;
        let first = saved.actors[0].clone();
        for name in [99, 23] {
            let mut actor = first.clone();
            actor.name = name;
            saved.actors.push(actor);
        }
        saved.selected_actor = 23;
        let (state, damage) = round(&write::driver(&saved)?, Ok(()))?;
        assert_eq!(state.actors, [first.clone()]);
        assert_eq!(state.selected_actor, 0);
        assert!(state.parameters.is_empty() && state.text_parameters.is_empty());
        assert_eq!(damage, ["unknown actor 00000063"]);

        saved.actors[1].name = first.name;
        let (state, damage) = round(&write::driver(&saved)?, Ok(()))?;
        assert_eq!(state.actors, [first]);
        assert_eq!(damage, ["repeated actor 00000016"]);
        Ok(())
    }

    #[test]
    fn an_unknown_state_counts_as_none_and_the_rest_is_read() -> Result<()> {
        let mut saved = saved()?;
        saved.actors[0].states = [1, 7, 0, 0, 0, 0];
        saved.actors[0].queued_states = vec![(8, 2), (1, 3)];
        let (state, damage) = round(&write::driver(&saved)?, Ok(()))?;
        assert_eq!(state.actors[0].states, [1, 0, 0, 0, 0, 0]);
        assert_eq!(state.actors[0].queued_states, [(1, 3)]);
        assert_eq!(state.parameters, saved.parameters);
        assert_eq!(
            damage,
            ["unknown state 00000007", "unknown queued state 00000008"]
        );

        // Neither its place nor its goal is known: it goes to the state it
        // would have returned to.
        saved.actors[0].states = [7, 0, 0, 9, 1, 0];
        saved.actors[0].queued_states.clear();
        let (state, _) = round(&write::driver(&saved)?, Ok(()))?;
        assert_eq!(state.actors[0].states, [0, 0, 0, 1, 1, 0]);
        Ok(())
    }

    #[test]
    fn an_answer_for_a_slot_without_a_driver_is_dropped() -> Result<()> {
        let mut saved = saved()?;
        let to = |driver| DriverOperation {
            state: 1,
            value: 2,
            driver,
        };
        saved.actors[0].operations = vec![to(4), to(3), to(-1)];
        saved.actors[0].extension = Some([0; 3]);
        let (state, damage) = round(&write::driver(&saved)?, Ok(()))?;
        assert_eq!(state.actors[0].operations, [to(4), to(-1), to(-1)]);
        assert_eq!(damage, ["no driver 3 to answer"]);
        Ok(())
    }

    #[test]
    fn one_bad_driver_does_not_stop_the_others() -> Result<()> {
        let good = write::driver(&saved()?)?;
        let slots = [&good[..], &good[..9], &good[..]].map(|bytes| {
            Some(NativePayload {
                type_id: DRIVER_TYPE,
                bytes,
            })
        });
        let bytes = write::table(&[], &[], &slots)?;
        let world = NativeObjects::from_saved([])?;
        let mut loads = 0;
        let payloads = stage_with(&bytes, &world, &HashMap::new(), |_| {
            loads += 1;
            Ok(define(None))
        })?;
        assert_eq!(payloads.len(), 3);
        assert!(payloads
            .iter()
            .all(|payload| matches!(payload, Some(SavedPayload::Driver(d)) if d.lacks_graph())));
        assert_eq!(loads, 1, "one graph is looked up once");

        // No answer about the graph is not the same as no graph.
        let offline = |_| anyhow::bail!("no installed resources");
        assert!(stage_with(&bytes, &world, &HashMap::new(), offline).is_err());
        Ok(())
    }

    /// Counts what the installed graphs do not know. The log lines name it.
    /// The saves are from this installation, so it has every graph of theirs.
    #[test]
    #[ignore = "requires the installed game and .nhd files in OPENHOOD_TEST_NHD, separated like PATH"]
    fn restores_every_native_body_of_the_given_saves() -> Result<()> {
        let paths = std::env::var_os("OPENHOOD_TEST_NHD").context("set OPENHOOD_TEST_NHD")?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let game = oh_vfs::GameInstall::discover(std::path::Path::new(&game))?;
        let vfs = oh_vfs::Vfs::new(game.sources().to_vec())?;
        let world = NativeObjects::from_saved([])?;
        let mut drivers = 0;
        for path in std::env::split_paths(&paths) {
            println!("{}", path.display());
            let package = oh_dbpf::Package::open(&path)?;
            let table = package
                .entries()
                .iter()
                .find(|entry| entry.tgi == save_native::NATIVE_PAYLOAD_KEY);
            let Some(table) = table else { continue };
            let bytes = package.read(table)?;
            let payloads = stage_with(&bytes, &world, &HashMap::new(), |key| {
                let bytes = vfs.find(&key).map(|found| vfs.read(&found)).transpose()?;
                Ok(define(bytes.as_deref()))
            })?;
            for payload in payloads.iter().flatten() {
                if let SavedPayload::Driver(driver) = payload {
                    assert!(!driver.lacks_graph(), "{}", driver.graph_key());
                    drivers += 1;
                }
            }
        }
        assert_ne!(drivers, 0);
        Ok(())
    }
}
