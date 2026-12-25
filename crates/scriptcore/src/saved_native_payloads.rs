//! Resolves references in saved route and animation data before managed load.

use std::collections::{hash_map::Entry, HashMap};
use std::io::{self, Write};
use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::save_native::{
    self,
    route::{self, ROUTE_GOAL_TYPE, ROUTE_TYPE},
    sacs::{self, Driver, GraphDefinitions, DRIVER_TYPE},
};
use oh_world::native_objects::NativeObjects;

use crate::{
    resources,
    saved_native_reader::SavedPayload,
    saved_routes::SavedRoute,
    saved_sacs::{repair, SavedDriver},
};

/// The definitions of a graph, or `None` when no package has it. A graph that
/// is there but cannot be read is an error: it tells nothing about the driver.
type Graph = Option<Arc<GraphDefinitions>>;

fn define(bytes: Option<&[u8]>) -> Result<Graph> {
    let graph = bytes.map(sacs::parse_graph_definitions).transpose()?;
    Ok(graph.map(Arc::new))
}

/// `owners` names the object of each driver for the log.
pub(super) fn stage(
    bytes: &[u8],
    world: &NativeObjects,
    owners: &HashMap<usize, u64>,
) -> Result<Vec<Option<SavedPayload>>> {
    stage_with(bytes, world, owners, |key| {
        define(resources::find_installed_resource(key)?.as_deref())
    })
}

/// Stages the table of one container of an installed world. The tables of the
/// containers become one list, in which this one starts at `first`; `owners`
/// counts in that list.
pub(super) fn stage_container(
    payloads: &save_native::NativePayloads<'_>,
    first: usize,
    world: &NativeObjects,
    owners: &HashMap<usize, u64>,
) -> Result<Vec<Option<SavedPayload>>> {
    stage_table(payloads, first, world, owners, |key| {
        define(resources::find_installed_resource(key)?.as_deref())
    })
}

/// Restores one driver and lists what the game itself would drop from it.
///
/// The next save writes what is left, so everything else that cannot be
/// restored is an error: the file must not lose what only OpenHood cannot read.
fn restore_driver(
    mut saved: Driver,
    graph: Graph,
    is_driver: impl Fn(usize) -> bool,
) -> Result<(SavedDriver, Vec<String>)> {
    let operations = saved.actors.iter().flat_map(|actor| &actor.operations);
    for target in operations.filter_map(|operation| usize::try_from(operation.driver).ok()) {
        ensure!(
            is_driver(target),
            "reference to a missing or different driver {target}"
        );
    }
    let Some(graph) = graph else {
        return Ok((SavedDriver::without_graph(saved)?, Vec::new()));
    };
    let damage = repair::fit(&mut saved, &graph);
    Ok((SavedDriver::new(saved, graph)?, damage))
}

fn stage_with(
    bytes: &[u8],
    world: &NativeObjects,
    owners: &HashMap<usize, u64>,
    load_graph: impl FnMut(Tgi) -> Result<Graph>,
) -> Result<Vec<Option<SavedPayload>>> {
    let payloads = save_native::parse(bytes).context("index saved native payload table")?;
    stage_table(&payloads, 0, world, owners, load_graph)
}

fn stage_table(
    payloads: &save_native::NativePayloads<'_>,
    first: usize,
    world: &NativeObjects,
    owners: &HashMap<usize, u64>,
    mut load_graph: impl FnMut(Tgi) -> Result<Graph>,
) -> Result<Vec<Option<SavedPayload>>> {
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
    let mut missing = 0;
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
                let owner = owners.get(&(first + ordinal)).copied().unwrap_or_default();
                let name = || format!("SACS driver {ordinal} of object {owner:016X}");
                let mut saved =
                    sacs::parse_driver(payload).with_context(|| format!("read {}", name()))?;
                // The answers of its actors name drivers of the same table.
                let operations = saved.actors.iter_mut().flat_map(|a| &mut a.operations);
                for driver in operations.map(|operation| &mut operation.driver) {
                    if *driver >= 0 {
                        *driver = driver
                            .checked_add(i32::try_from(first)?)
                            .context("too many native objects")?;
                    }
                }
                let key = saved.graph;
                let graph = match graphs.entry(key) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(
                        load_graph(key)
                            .with_context(|| format!("read graph {key} for {}", name()))?,
                    ),
                };
                let (driver, damage) = restore_driver(saved, graph.clone(), |target| {
                    target
                        .checked_sub(first)
                        .and_then(|target| payloads.get(target))
                        .is_some_and(|target| target.type_id == DRIVER_TYPE)
                })
                .with_context(|| format!("restore {}, graph {key}", name()))?;
                let note = if driver.lacks_graph() {
                    missing += 1;
                    Some("no package has the graph, the saved state is kept".to_owned())
                } else if !damage.is_empty() {
                    damaged += 1;
                    Some(format!("lost {}", damage.join(", ")))
                } else {
                    None
                };
                if let Some(note) = note {
                    let _ = writeln!(
                        io::stdout().lock(),
                        "BOOT_STAGE\tIncomplete {}, graph {key}: {note}",
                        name(),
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
        "BOOT_STAGE\tValidated saved native bodies ({routes} routes, {} goals, {drivers} SACS drivers, {} installed JAZZ graphs, {bound_actors} actor bindings matched to placements, {external_actors} external actor bindings, {damaged} damaged drivers, {missing} without a graph)",
        goals.len(),
        graphs.values().flatten().count(),
    );
    Ok(objects)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_sacs::{tests::fixture, Bridge};
    use oh_formats::save_native::{sacs::DriverOperation, write, NativePayload};

    fn graph() -> Result<Arc<GraphDefinitions>> {
        Ok(fixture()?.definition().1)
    }

    fn saved() -> Result<Driver> {
        fixture()?.persisted(|_| None).context("driver state")
    }

    fn payload(bytes: &[u8]) -> NativePayload<'_> {
        NativePayload {
            type_id: DRIVER_TYPE,
            bytes,
        }
    }

    /// Restores the driver and reads back what the next save would hold.
    fn round(saved: &Driver, graph: Graph) -> Result<(Driver, Vec<String>)> {
        let (driver, damage) = restore_driver(saved.clone(), graph, |n| n == 4)?;
        let state = driver.persisted(|_| Some(6)).context("driver state")?;
        let again = sacs::parse_driver(payload(&write::driver(&state)?))?;
        assert_eq!(again, state);
        Ok((state, damage))
    }

    /// The reason why a table with this one driver is not loaded.
    fn refusal(body: &[u8], graph: Result<Graph>) -> Result<String> {
        let bytes = write::table(&[], &[], &[Some(payload(body))])?;
        let world = NativeObjects::from_saved([])?;
        let mut graph = Some(graph);
        let owners = [(0, 0x2a)].into();
        let staged = stage_with(&bytes, &world, &owners, |_| graph.take().unwrap());
        Ok(format!(
            "{:#}",
            staged.err().context("the table was loaded")?
        ))
    }

    fn answer(driver: i32) -> DriverOperation {
        DriverOperation {
            state: 1,
            value: 2,
            driver,
        }
    }

    #[test]
    fn a_whole_driver_is_not_changed() -> Result<()> {
        let saved = saved()?;
        let (state, damage) = round(&saved, Some(graph()?))?;
        assert_eq!(state, saved);
        assert!(damage.is_empty());
        Ok(())
    }

    #[test]
    fn a_driver_without_its_graph_is_saved_as_it_was() -> Result<()> {
        let mut saved = saved()?;
        saved.header_reserved = 5;
        saved.parameter_flags = [1, 2];
        saved.text_parameters = vec![(15, vec![0xe9, 0])];
        saved.actors[0].operations = vec![answer(4), answer(-1)];
        saved.actors[0].extension = Some([0; 3]);
        let (mut driver, damage) = restore_driver(saved.clone(), None, |n| n == 4)?;
        assert!(damage.is_empty());
        assert!(!driver.has_actor(saved.actors[0].name));
        assert_eq!(driver.graph_key(), saved.graph);
        // Nothing a script asks of it reaches the state.
        driver.set_param(15, 3);
        let same = driver.persisted(|_| Some(4)).context("driver state")?;
        assert_eq!(write::driver(&same)?, write::driver(&saved)?);
        // Its answer follows the other driver to a new slot.
        let (moved, _) = round(&saved, None)?;
        saved.actors[0].operations[0].driver = 6;
        assert_eq!(moved, saved);
        Ok(())
    }

    /// What only OpenHood cannot read must stay in the file, so the load stops.
    #[test]
    fn what_openhood_cannot_read_is_refused_by_name() -> Result<()> {
        let good = saved()?;
        let body = write::driver(&good)?;
        let known = || Ok(Some(graph()?));

        let unreadable = refusal(&body, define(Some(b"no graph")))?;
        assert!(unreadable.starts_with(&format!(
            "read graph {} for SACS driver 0 of object 000000000000002A: ",
            good.graph
        )));
        assert!(refusal(&body, Err(anyhow::anyhow!("no packages")))?.ends_with("no packages"));

        let mut header = body.clone();
        header[16] = 1;
        assert_eq!(
            refusal(&header, known())?,
            "read SACS driver 0 of object 000000000000002A: unsupported saved SACS driver header"
        );
        assert!(refusal(&body[..body.len() - 1], known())?.starts_with("read SACS driver 0 "));

        let mut text = good.clone();
        text.text_parameters = vec![(11, vec![0xe9])];
        let text = refusal(&write::driver(&text)?, known())?;
        assert!(text.ends_with("unsupported locale-dependent SACS text parameter"));

        let mut twice = good.clone();
        twice.actors.push(good.actors[0].clone());
        let twice = refusal(&write::driver(&twice)?, known())?;
        assert!(twice.ends_with("duplicate or unknown saved actors"));

        let mut reference = good;
        reference.actors[0].operations = vec![answer(3)];
        let reference = refusal(&write::driver(&reference)?, known())?;
        assert!(reference.ends_with("reference to a missing or different driver 3"));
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
        let (state, damage) = round(&saved, Some(graph()?))?;
        assert_eq!(state.actors, [first]);
        assert_eq!(state.selected_actor, 0);
        assert!(state.parameters.is_empty() && state.text_parameters.is_empty());
        assert_eq!(damage, ["unknown actor 00000063"]);
        Ok(())
    }

    #[test]
    fn an_unknown_state_counts_as_none_and_the_rest_is_read() -> Result<()> {
        let mut saved = saved()?;
        saved.actors[0].states = [1, 7, 0, 0, 0, 0];
        saved.actors[0].queued_states = vec![(8, 2), (1, 3)];
        let (state, damage) = round(&saved, Some(graph()?))?;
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
        let (state, _) = round(&saved, Some(graph()?))?;
        assert_eq!(state.actors[0].states, [0, 0, 0, 1, 1, 0]);
        Ok(())
    }

    #[test]
    fn a_missing_graph_does_not_stop_the_other_drivers() -> Result<()> {
        let good = saved()?;
        let mut lost = good.clone();
        lost.graph.instance += 1;
        let bodies = [write::driver(&lost)?, write::driver(&good)?];
        let slots = [0, 1, 0].map(|n: usize| Some(payload(&bodies[n])));
        let bytes = write::table(&[], &[], &slots)?;
        let world = NativeObjects::from_saved([])?;
        let mut loads = 0;
        let payloads = stage_with(&bytes, &world, &HashMap::new(), |key| {
            loads += 1;
            Ok((key == good.graph).then_some(graph()?))
        })?;
        let lacks: Vec<_> = payloads
            .iter()
            .flatten()
            .map(|payload| matches!(payload, SavedPayload::Driver(d) if d.lacks_graph()))
            .collect();
        assert_eq!(lacks, [true, false, true]);
        assert_eq!(loads, 2, "each graph is looked up once");
        Ok(())
    }

    /// An installed world numbers the drivers of each container from 0. In the
    /// joined list this table starts at 3.
    #[test]
    fn the_answers_of_a_later_table_name_the_joined_list() -> Result<()> {
        let mut saved = saved()?;
        saved.actors[0].operations = vec![answer(-1), answer(1)];
        let body = write::driver(&saved)?;
        let bytes = write::table(&[], &[], &[Some(payload(&body)), Some(payload(&body))])?;
        let table = save_native::parse(&bytes)?;
        let world = NativeObjects::from_saved([])?;
        let staged = stage_table(&table, 3, &world, &HashMap::new(), |_| Ok(Some(graph()?)))?;
        assert_eq!(staged.len(), 2);
        for payload in staged {
            let Some(SavedPayload::Driver(driver)) = payload else {
                anyhow::bail!("not a driver");
            };
            let mut asked = Vec::new();
            driver.persisted(|n| {
                asked.push(n);
                Some(0)
            });
            assert!(matches!(asked[..], [Bridge::Saved(4, _)]), "{asked:?}");
        }
        Ok(())
    }

    /// The table the next save would hold if nothing happened after loading.
    #[cfg(native_stubs)]
    fn save_again(bytes: &[u8], payloads: Vec<Option<SavedPayload>>) -> Result<Vec<u8>> {
        use crate::saved_native_reader::{writer::Session, SavedNativeReader, TEST_WORLD};
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            payloads,
            1,
            vec![],
            Default::default(),
            None,
        )?;
        Session::begin(reader.handle(), Some(bytes))?.finish()
    }

    #[test]
    #[cfg(native_stubs)]
    fn a_save_holds_the_same_bytes_of_a_driver_without_its_graph() -> Result<()> {
        let mut lost = saved()?;
        lost.actors[0].operations = vec![answer(1)];
        lost.actors[0].extension = Some([0; 3]);
        let bodies = [write::driver(&lost)?, write::driver(&saved()?)?];
        let slots = [0, 1].map(|n: usize| Some(payload(&bodies[n])));
        let bytes = write::table(&[], &[], &slots)?;
        let world = NativeObjects::from_saved([])?;
        let payloads = stage_with(&bytes, &world, &HashMap::new(), |_| Ok(None))?;
        assert_eq!(save_again(&bytes, payloads)?, bytes);
        Ok(())
    }

    /// Counts what the installed graphs do not know. The log lines name it.
    /// The saves are from this installation, so it has every graph of theirs.
    /// Saving again at once must keep every driver.
    #[test]
    #[cfg(native_stubs)]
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
                define(bytes.as_deref())
            })?;
            for payload in payloads.iter().flatten() {
                if let SavedPayload::Driver(driver) = payload {
                    assert!(!driver.lacks_graph(), "{}", driver.graph_key());
                    drivers += 1;
                }
            }
            let again = save_again(&bytes, payloads)?;
            let [before, after] = [&bytes[..], &again].map(|table| -> Result<Vec<_>> {
                let table = save_native::parse(table)?;
                let drivers = table
                    .iter()
                    .filter(|(_, body)| body.type_id == DRIVER_TYPE)
                    .map(|(ordinal, body)| {
                        let mut driver = sacs::parse_driver(body)?;
                        // Names the graph does not declare are written first.
                        driver.parameters.sort_unstable();
                        driver.text_parameters.sort_unstable();
                        Ok((ordinal, driver))
                    });
                drivers.collect()
            });
            assert_eq!(before?, after?);
        }
        assert_ne!(drivers, 0);
        Ok(())
    }
}
