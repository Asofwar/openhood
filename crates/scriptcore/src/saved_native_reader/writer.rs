//! A writer owns one NOBJ namespace. Keep loaded ordinals stable for the
//! references held by native components, even when managed code visits the
//! same objects in a different order.
use super::component_queries::playback::save::Lost;
use super::{Reader, SavedPayload, READERS, READER_TAG};
use crate::{
    host_handles::Table,
    save_resource_scope,
    saved_sacs::{Bridge, SavedDriver},
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::save_native::{
    self,
    route::{RouteGoal, ROUTE_GOAL_TYPE, ROUTE_TYPE},
    sacs::DRIVER_TYPE,
    write, NativePayload, NATIVE_PAYLOAD_KEY,
};
use std::{
    collections::HashMap,
    io::{self, Write},
    sync::{Arc, Mutex, PoisonError},
};

static WRITERS: Mutex<Table<Writer>> = Mutex::new(Table::new());

pub(crate) mod placements;

#[derive(Eq, Hash, PartialEq, Copy, Clone)]
enum Id {
    Saved(usize),
    Runtime(u32),
    Yield(u32),
}

struct Body {
    kind: u32,
    data: Vec<u8>,
}

#[derive(Default)]
struct Writer {
    reader: Option<u32>,
    groups: Vec<u8>,
    keys: Vec<Tgi>,
    slots: Vec<Option<Body>>,
    ids: HashMap<Id, i32>,
    goals: Vec<(Arc<RouteGoal>, i32)>,
    failed: bool,
    /// Motion that the records of this save cannot hold.
    lost_motion: Lost,
}

impl Writer {
    fn from_world(reader: u32, original: Option<&[u8]>) -> Result<Self> {
        let mut writer = Self {
            reader: Some(reader),
            ..Self::default()
        };
        if let Some(original) = original {
            let table = save_native::parse(original)?;
            writer.groups.extend(table.groups());
            writer.keys.extend(table.resource_keys());
            for i in 0..table.len() {
                writer.ids.insert(Id::Saved(i), i32::try_from(i)?);
                writer.slots.push(table.get(i).map(|obj| Body {
                    kind: obj.type_id,
                    data: obj.bytes.to_vec(),
                }));
            }
        }
        Ok(writer)
    }

    fn reserve(&mut self, id: Id) -> Option<i32> {
        if let Some(&n) = self.ids.get(&id) {
            return Some(n);
        }
        let index = i32::try_from(self.slots.len()).ok()?;
        self.slots.push(None);
        self.ids.insert(id, index);
        Some(index)
    }

    fn goal(&mut self, value: &Arc<RouteGoal>, previous: Option<usize>) -> Option<i32> {
        if let Some((_, n)) = self.goals.iter().find(|(g, _)| Arc::ptr_eq(g, value)) {
            return Some(*n);
        }
        let body = Body {
            kind: ROUTE_GOAL_TYPE,
            data: write::goal(value).ok()?,
        };
        let n = if let Some(index) = previous
            .and_then(|n| self.ids.get(&Id::Saved(n)).copied())
            // Two routes that now own different copies may still remember
            // the same source ordinal. Only one can reuse its directory slot.
            .filter(|n| !self.goals.iter().any(|(_, used)| used == n))
            .filter(|&n| {
                self.slots[n as usize]
                    .as_ref()
                    .is_some_and(|b| b.kind == ROUTE_GOAL_TYPE)
            }) {
            self.slots[index as usize] = Some(body);
            index
        } else {
            let index = i32::try_from(self.slots.len()).ok()?;
            self.slots.push(Some(body));
            index
        };
        self.goals.push((Arc::clone(value), n));
        Some(n)
    }

    fn driver(
        &mut self,
        driver: &SavedDriver,
        reader: &Reader,
        pending: &mut Vec<Id>,
    ) -> Option<Body> {
        let state = driver.persisted(|reference| {
            let id = match reference {
                Bridge::Saved(index, _) => Id::Saved(index),
                // Nobody is left to answer. The stream has a null for that.
                Bridge::Live(handle, _) => match object(reader, handle) {
                    Some(id) => id,
                    None => return Some(-1),
                },
            };
            if !self.ids.contains_key(&id) {
                pending.push(id);
            }
            self.reserve(id)
        })?;
        Some(Body {
            kind: DRIVER_TYPE,
            data: write::driver(&state).ok()?,
        })
    }

    fn snapshot(&mut self, reader: &Reader, id: Id) -> Option<i32> {
        if *self.reader.get_or_insert(reader.handle) != reader.handle {
            return None;
        }
        let root = self.reserve(id)?;
        // Reserve each dependency before encoding it. This also handles cycles.
        let mut pending = vec![id];
        while let Some(item) = pending.pop() {
            let slot = self.ids[&item] as usize;
            let body = match item {
                Id::Runtime(handle) if reader.runtime_drivers.contains_key(&handle) => {
                    self.driver(reader.runtime_drivers.get(&handle)?, reader, &mut pending)?
                }
                other => {
                    let index = match other {
                        Id::Runtime(handle) => *reader.object_handles.get(&handle)?,
                        Id::Saved(index) => index,
                        Id::Yield(_) => return None,
                    };
                    match reader.payloads.get(index)?.as_ref()? {
                        SavedPayload::Route(route) => {
                            let route = route.try_borrow().ok()?;
                            let (value, goal) = route.persisted();
                            let target = match goal {
                                Some(goal) => Some(self.goal(goal, value.goal_ordinal)?),
                                None => None,
                            };
                            Body {
                                kind: ROUTE_TYPE,
                                data: write::route(value, target).ok()?,
                            }
                        }
                        SavedPayload::Driver(driver) => {
                            self.driver(driver, reader, &mut pending)?
                        }
                        SavedPayload::Unsupported(_) => return None,
                    }
                }
            };
            self.slots[slot] = Some(body);
        }
        Some(root)
    }

    fn encode(&self) -> Result<Vec<u8>> {
        ensure!(
            !self.failed,
            "native save contains unresolved object references"
        );
        let slots = self
            .slots
            .iter()
            .map(|body| {
                body.as_ref().map(|obj| NativePayload {
                    type_id: obj.kind,
                    bytes: &obj.data,
                })
            })
            .collect::<Vec<_>>();
        Ok(write::table(&self.groups, &self.keys, &slots)?)
    }
}

fn object(reader: &Reader, handle: u32) -> Option<Id> {
    if reader.runtime_drivers.contains_key(&handle) {
        return Some(Id::Runtime(handle));
    }
    let &slot = reader.object_handles.get(&handle)?;
    let payload = reader.payloads.get(slot)?.as_ref()?;
    if payload.handle_tag()? != handle >> 24 {
        return None;
    }
    Some(if slot < reader.saved_payload_count {
        Id::Saved(slot)
    } else {
        Id::Runtime(handle)
    })
}

pub(crate) fn create() -> u32 {
    WRITERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert_tagged(0x44, Writer::default())
}

pub(crate) fn destroy(handle: u32) {
    WRITERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&handle);
}

pub(crate) fn save_object(writer: u32, handle: u32) -> i32 {
    let Ok(readers) = READERS.lock() else {
        return -1;
    };
    let Some(reader) = readers.active.as_ref() else {
        return -1;
    };
    if reader.closed_drivers.contains(&handle) {
        return -1;
    }
    let Some(id) = object(reader, handle) else {
        return -1;
    };
    let mut writers = WRITERS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(target) = writers.get_mut(&writer) else {
        return -1;
    };
    if target.reader.is_some_and(|owner| owner != reader.handle) {
        return -1;
    }
    if let Some(&index) = target.ids.get(&id) {
        return if target.failed { -1 } else { index };
    }
    target.snapshot(reader, id).unwrap_or_else(|| {
        target.failed = true;
        -1
    })
}

pub(crate) fn save_yield(writer: u32, handle: u32, type_id: u32, bytes: Vec<u8>) -> i32 {
    if handle >> 24 != 0x43 {
        return -1;
    }
    let mut writers = WRITERS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(target) = writers.get_mut(&writer) else {
        return -1;
    };
    let Some(index) = target.reserve(Id::Yield(handle)) else {
        return -1;
    };
    target.slots[index as usize].get_or_insert(Body {
        kind: type_id,
        data: bytes,
    });
    index
}

pub(crate) fn load_yield(reader: u32, ordinal: i32) -> Option<(u32, Vec<u8>)> {
    let index = usize::try_from(ordinal).ok()?;
    if reader & 0xff00_0000 != READER_TAG {
        return None;
    }
    let bytes = save_resource_scope::with_resource(&NATIVE_PAYLOAD_KEY, |bytes| {
        Ok(save_native::parse(bytes)?
            .get(index)
            .map(|p| (p.type_id, p.bytes.to_vec())))
    })
    .ok()??;
    let readers = READERS.lock().ok()?;
    readers
        .active
        .as_ref()
        .filter(|r| r.handle == reader && index < r.saved_payload_count)?;
    bytes
}

/// The reader whose world is being saved.
pub(super) fn saving() -> Option<u32> {
    WRITERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .find_map(|writer| writer.reader)
}

/// Ownership of this descriptor spans the entire re-entrant managed save pass.
pub(crate) struct Session(u32);

impl Session {
    pub(crate) fn begin(reader: u32, original: Option<&[u8]>) -> Result<Self> {
        let writer = Writer::from_world(reader, original)?;
        let id = WRITERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert_tagged(0x42, writer);
        ensure!(id != 0, "native writer handles exhausted");
        Ok(Self(id))
    }

    pub(crate) fn id(&self) -> u32 {
        self.0
    }

    pub(crate) fn finish(self) -> Result<Vec<u8>> {
        let mut writer = WRITERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0)
            .context("native writer already closed")?;
        {
            let readers = READERS
                .lock()
                .map_err(|_| anyhow::anyhow!("native reader lock poisoned"))?;
            let reader = readers
                .active
                .as_ref()
                .filter(|r| Some(r.handle) == writer.reader)
                .context("saved world changed during serialization")?;
            for (i, payload) in reader
                .payloads
                .iter()
                .take(reader.saved_payload_count)
                .enumerate()
            {
                if matches!(
                    payload,
                    Some(SavedPayload::Route(_) | SavedPayload::Driver(_))
                ) {
                    writer
                        .snapshot(reader, Id::Saved(i))
                        .context("serialize native payload")?;
                }
            }
        }
        if let Some(line) = lost_line(&writer.lost_motion) {
            let _ = writeln!(io::stdout().lock(), "BOOT_STAGE\t{line}");
        }
        writer.encode()
    }
}

/// Names what a save cannot hold of the animations. Their poses are in it.
fn lost_line(lost: &Lost) -> Option<String> {
    let kinds: Vec<_> = lost
        .iter()
        .map(|(kind, count)| format!("{count} {kind}"))
        .collect();
    (!kinds.is_empty()).then(|| {
        format!(
            "Saved without a part of the animations ({})",
            kinds.join(", ")
        )
    })
}

impl Drop for Session {
    fn drop(&mut self) {
        destroy(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_route_and_shared_goal_keep_live_filter_and_destination() {
        use crate::saved_routes::SavedRoute;
        use oh_formats::save_native::route::{
            parse_goal, parse_route, Destination, DestinationShape,
        };
        let mut route = SavedRoute::create(98, 1);
        route.add_ignored_object(73);
        let goal = Arc::make_mut(route.goal_for_edit(0));
        goal.destinations.push(Destination {
            tag: 8,
            weight: 0.5,
            score_function_weights: vec![1.0],
            shape: DestinationShape::Lot { lot_id: 120 },
        });
        let mut writer = Writer::default();
        let (live, goal) = route.persisted();
        let goal = goal.unwrap();
        let index = writer.goal(goal, None).unwrap();
        assert_eq!(writer.goal(goal, None), Some(index));
        writer.ids.insert(Id::Saved(0), index);
        let separate = Arc::new((**goal).clone());
        assert_eq!(writer.goal(&separate, Some(0)), Some(index + 1));
        assert_eq!(
            parse_goal(&writer.slots[0].as_ref().unwrap().data).unwrap(),
            **goal
        );
        let data = write::route(live, Some(index)).unwrap();
        let decoded = parse_route(&data).unwrap();
        assert_eq!(decoded.goal_ordinal, Some(index as usize));
        assert_eq!(decoded.filter.leading_lists[1], vec![73]);
    }

    #[test]
    fn yield_and_ordinary_handles_have_disjoint_ownership() {
        let a = create();
        let b = create();
        assert_eq!(a >> 24, 0x44);
        let obj = 0x4300_0001;
        assert_eq!(save_yield(a, obj, 12, vec![3]), 0);
        assert_eq!(save_yield(a, obj, 12, vec![4]), 0);
        assert_eq!(save_yield(a, 0x4200_0001, 12, vec![3]), -1);
        assert_eq!(save_yield(a, obj + 1, 12, vec![5]), 1);
        assert_eq!(save_yield(b, obj + 1, 12, vec![5]), 0);
        let bytes = WRITERS.lock().unwrap().get(&a).unwrap().encode().unwrap();
        let table = save_native::parse(&bytes).unwrap();
        assert_eq!(table.get(0).unwrap().bytes, &[3]);
        assert_eq!(table.get(1).unwrap().bytes, &[5]);
        destroy(a);
        assert_eq!(save_yield(a, obj, 12, Vec::new()), -1);
        destroy(b);
    }
}
