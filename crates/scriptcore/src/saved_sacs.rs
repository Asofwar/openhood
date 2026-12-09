//! Native state for persisted and newly acquired SACS drivers.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::save_native::sacs::{Driver, GraphDefinitions};

use crate::saved_event_queues::SavedEventQueue;

pub(crate) const DRIVER_TAG: u8 = 0x20;

const DEFAULT_PRIORITY: i32 = -2;

#[derive(Debug, Eq, PartialEq)]
struct EventFilter {
    key: [u32; 3],
    persistent: bool,
}

enum DriverSource {
    Saved(Driver),
    // Retained for execution of runtime graph transitions.
    Runtime { _key: Tgi, _priority: i32 },
}

/// Owned driver with independent live bindings and shared graph declarations.
pub(crate) struct SavedDriver {
    source: DriverSource,
    graph: Arc<GraphDefinitions>,
    bindings: BTreeMap<u32, u64>,
    parameters: BTreeMap<u32, u32>,
    event_queue: Option<Arc<SavedEventQueue>>,
    filters: Vec<EventFilter>,
}

impl SavedDriver {
    /// Prepares the saved state without running a graph transition.
    pub(crate) fn new(saved: Driver, graph: Arc<GraphDefinitions>) -> Result<Self> {
        let bindings = saved
            .actors
            .iter()
            .map(|actor| (actor.name, actor.object))
            .collect::<BTreeMap<_, _>>();
        ensure!(
            bindings.len() == saved.actors.len()
                && bindings.keys().all(|name| graph.actors.contains(name)),
            "SACS driver has duplicate or unknown saved actors"
        );

        let mut parameters = BTreeMap::new();
        for &(name, value) in &saved.parameters {
            if graph.parameters.contains_key(&name) {
                parameters.insert(name, value);
            }
        }
        for (name, units) in &saved.text_parameters {
            if graph.parameters.contains_key(name) {
                parameters.insert(*name, text_number(units)?);
            }
        }
        Ok(Self {
            source: DriverSource::Saved(saved),
            graph,
            bindings,
            parameters,
            event_queue: None,
            filters: Vec::new(),
        })
    }

    /// Creates a driver with empty live state for a resolved JAZZ graph.
    pub(crate) fn new_runtime(key: Tgi, graph: Arc<GraphDefinitions>, priority: i32) -> Self {
        Self {
            source: DriverSource::Runtime {
                _key: key,
                _priority: if priority < 0 {
                    DEFAULT_PRIORITY
                } else {
                    priority
                },
            },
            graph,
            bindings: BTreeMap::new(),
            parameters: BTreeMap::new(),
            event_queue: None,
            filters: Vec::new(),
        }
    }

    /// Changes the queue reference independently of the public queue handle.
    pub(crate) fn attach_queue(&mut self, queue: Option<Arc<SavedEventQueue>>) {
        self.event_queue = queue;
    }

    /// Reports whether the driver itself still retains an event queue.
    pub(crate) fn queue_valid(&self) -> bool {
        self.event_queue.is_some()
    }

    /// Checks the declaration, including an actor that has no object.
    pub(crate) fn has_actor(&self, name: u32) -> bool {
        self.graph.actors.contains(&name)
    }

    /// Records the resolved object associated with a declared actor.
    pub(crate) fn set_actor(&mut self, name: u32, object: u64) {
        if self.has_actor(name) {
            self.bindings.insert(name, object);
            if let DriverSource::Saved(saved) = &mut self.source {
                if let Some(actor) = saved.actors.iter_mut().find(|actor| actor.name == name) {
                    actor.object = object;
                }
            }
        }
    }

    /// Reads a numeric parameter and materializes its declared slot as needed.
    pub(crate) fn param(&mut self, name: u32) -> u32 {
        let Some(&default) = self.graph.parameters.get(&name) else {
            return 0;
        };
        let value = self.parameters.entry(name).or_insert(0);
        match *value {
            0 => default,
            value => value,
        }
    }

    /// Updates a declared parameter, replacing its textual state.
    pub(crate) fn set_param(&mut self, name: u32, value: u32) {
        if self.graph.parameters.contains_key(&name) {
            self.parameters.insert(name, value);
            if let DriverSource::Saved(saved) = &mut self.source {
                saved
                    .text_parameters
                    .retain(|(saved_name, _)| *saved_name != name);
            }
        }
    }

    /// Returns how many parameter entries have been applied or accessed.
    pub(crate) fn num_params(&self) -> u32 {
        u32::try_from(self.parameters.len()).unwrap_or(u32::MAX)
    }

    /// Records the three-field filter key and its persistence for the event dispatcher.
    pub(crate) fn update_event_filter(
        &mut self,
        actor: u32,
        event: u32,
        filter: u32,
        operation: u32,
    ) {
        let key = [actor, event, filter];
        match operation {
            0 | 1 => self.filters.push(EventFilter {
                key,
                persistent: operation == 0,
            }),
            2 | 3 => {
                if let Some(index) = self.filters.iter().position(|entry| entry.key == key) {
                    self.filters.remove(index);
                }
            }
            _ => {}
        }
    }
}

fn text_number(units: &[u16]) -> Result<u32> {
    let units = units.split(|unit| *unit == 0).next().unwrap_or_default();
    if let Some(prefix) = units
        .windows(2)
        .take(255)
        .position(|pair| pair == [0x30, 0x78])
    {
        let mut digits = units[prefix + 2..]
            .iter()
            .take(8)
            .map(|unit| char::from_u32(u32::from(*unit)).and_then(|digit| digit.to_digit(16)));
        if let Some(Some(first)) = digits.next() {
            return Ok(digits
                .map_while(|digit| digit)
                .fold(first, |value, digit| (value << 4) | digit));
        }
    }
    units.iter().try_fold(0x811c_9dc5u32, |hash, &unit| {
        let ascii = u8::try_from(unit)
            .ok()
            .filter(u8::is_ascii)
            .context("unsupported locale-dependent SACS text parameter")?;
        Ok(hash.wrapping_mul(0x0100_0193) ^ u32::from(ascii.to_ascii_lowercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::save_native::sacs::{Actor, Track, GRAPH_TYPE};

    fn fixture() -> Result<SavedDriver> {
        let graph = Arc::new(GraphDefinitions {
            name: 4,
            actors: [22, 23].into(),
            parameters: [(10, 17), (11, 12), (13, 14)].into(),
            empty_states: Default::default(),
            states: [1].into(),
        });
        let saved = Driver {
            graph: Tgi {
                type_id: GRAPH_TYPE,
                group: 0,
                instance: 1,
            },
            header_reserved: 0,
            priority: Some(10000),
            extra_options: vec![],
            actors: vec![Actor {
                name: 22,
                version: 0,
                object: 801,
                extra_options: vec![],
                extension: None,
                states: [1, 0, 0, 0, 0, 0],
                flags: 0,
                control: 0,
                queued_states: vec![],
                operations: vec![],
                track: Track {
                    flags: [0; 2],
                    options: vec![],
                    layers: vec![],
                    counter: 0,
                },
            }],
            selected_actor: 0,
            parameter_flags: [0; 2],
            parameters: vec![(10, 0), (15, 79)],
            text_parameters: vec![(11, "Name (0x2b4)".encode_utf16().collect())],
        };
        SavedDriver::new(saved, graph)
    }

    #[test]
    fn saved_driver_restores_actor_bindings_and_known_parameters() -> Result<()> {
        let mut driver = fixture()?;
        assert!(driver.has_actor(23));
        assert!(!driver.has_actor(24));
        assert_eq!(driver.bindings[&22], 801);
        let DriverSource::Saved(saved) = &driver.source else {
            panic!("expected saved driver");
        };
        assert_eq!(saved.actors[0].states, [1, 0, 0, 0, 0, 0]);
        driver.set_actor(22, 0);
        assert_eq!(driver.bindings[&22], 0);
        driver.set_actor(23, 802);
        driver.set_actor(24, 803);
        assert!(!driver.bindings.contains_key(&24));
        assert_eq!(driver.bindings[&23], 802);

        assert_eq!(driver.num_params(), 2);
        assert_eq!(driver.param(10), 17);
        assert_eq!(driver.param(11), 0x2b4);
        assert_eq!(driver.param(15), 0);
        assert_eq!(driver.num_params(), 2);
        assert_eq!(driver.param(13), 14);
        assert_eq!(driver.num_params(), 3);
        driver.set_param(11, 99);
        driver.set_param(15, 99);
        assert_eq!(driver.param(11), 99);
        assert_eq!(driver.param(15), 0);
        let DriverSource::Saved(saved) = &driver.source else {
            panic!("expected saved driver");
        };
        assert!(saved.text_parameters.is_empty());
        Ok(())
    }

    #[test]
    fn runtime_drivers_share_declarations_and_start_with_independent_state() -> Result<()> {
        let saved = fixture()?;
        let key = Tgi {
            type_id: GRAPH_TYPE,
            group: 0,
            instance: 1,
        };
        let mut first = SavedDriver::new_runtime(key, Arc::clone(&saved.graph), -1);
        let mut second = SavedDriver::new_runtime(key, Arc::clone(&saved.graph), 0);
        for (driver, priority) in [(&first, -2), (&second, 0)] {
            assert!(Arc::ptr_eq(&saved.graph, &driver.graph));
            assert!(matches!(
                driver.source,
                DriverSource::Runtime { _key, _priority }
                    if _key == key && _priority == priority
            ));
            assert!(driver.has_actor(22));
            assert!(driver.bindings.is_empty());
            assert_eq!(driver.num_params(), 0);
            assert!(!driver.queue_valid());
            assert!(driver.filters.is_empty());
        }

        first.set_actor(22, 802);
        first.set_param(10, 98);
        first.update_event_filter(22, 2, 0, 0);
        assert_eq!(saved.bindings[&22], 801);
        assert_eq!(first.bindings[&22], 802);
        assert_eq!(first.param(10), 98);
        assert!(second.bindings.is_empty());
        assert_eq!(second.param(10), 17);
        assert!(second.filters.is_empty());
        Ok(())
    }

    #[test]
    fn event_filters_preserve_order_and_remove_only_the_first_matching_entry() -> Result<()> {
        let mut driver = fixture()?;
        assert!(!driver.queue_valid());
        driver.attach_queue(None);
        assert!(!driver.queue_valid());

        driver.update_event_filter(0, 2, 0, 0);
        driver.update_event_filter(0, 2, 0, 1);
        driver.update_event_filter(9, 2, 0, 0);
        driver.update_event_filter(0, 2, 0, 4);
        driver.update_event_filter(0, 2, 0, 2);

        assert_eq!(
            driver.filters,
            [
                EventFilter {
                    key: [0, 2, 0],
                    persistent: false
                },
                EventFilter {
                    key: [9, 2, 0],
                    persistent: true
                },
            ]
        );
        Ok(())
    }

    #[test]
    #[allow(unsafe_code)]
    fn queue_reference_survives_public_handle_release_and_is_replaced() -> Result<()> {
        use crate::saved_event_queues::{create, release, retain};

        let mut driver = fixture()?;
        // Null is the supported callback-free form and has no COM pointer to dereference.
        let first = unsafe { create(std::ptr::null_mut()) };
        let second = unsafe { create(std::ptr::null_mut()) };
        let queue = retain(first).context("first test queue")?;
        let old = Arc::downgrade(&queue);
        driver.attach_queue(Some(queue));
        release(first);
        assert!(retain(first).is_none());
        assert!(driver.queue_valid());
        assert!(old.upgrade().is_some());

        driver.attach_queue(retain(second));
        release(second);
        assert!(driver.queue_valid());
        assert!(old.upgrade().is_none());
        driver.attach_queue(None);
        assert!(!driver.queue_valid());
        Ok(())
    }

    #[test]
    fn text_parameter_uses_case_insensitive_fnv1_and_hex_literals() -> Result<()> {
        let units = |value: &str| value.encode_utf16().collect::<Vec<_>>();
        assert_eq!(text_number(&units("ABC"))?, 0x439c_2f4b);
        assert_eq!(
            text_number(&units("ABC\0ignored"))?,
            text_number(&units("abc"))?
        );
        assert_eq!(text_number(&units("ID: 0x1aF123456 end"))?, 0x1af1_2345);
        assert!(text_number(&units("☃")).is_err());
        Ok(())
    }
}
