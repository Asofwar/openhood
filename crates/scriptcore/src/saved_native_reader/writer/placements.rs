//! Build OBJN from the live manager roster. The managed graph assigns the
//! object and task indices after the native and CLR rows have been paired.
use super::{Id, Reader, Session, Writer, READERS, WRITERS};
use crate::{save_stream::GraphOutput, saved_world_objects};
use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::lot;
use oh_world::native_objects::NativeObjectState;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, OnceLock},
};

mod components;
#[cfg(test)]
pub(crate) mod replay;

#[cfg(test)]
pub(in crate::saved_native_reader) use components::written_location;

const OBJN: u32 = 0x4d1a_5589;
const KEYS: u32 = 0x05ed_1226;
const GROUP: u32 = 0x00f0_b54d;
const SCRIPT: u32 = 0x2317_7498;

#[repr(C)]
struct Link {
    guid: u64,
    record: i32,
    task: i32,
}

type WriteGraph = extern "system" fn(u32, u32, u32, *mut Link, i32) -> i32;
static WRITE_GRAPH: OnceLock<WriteGraph> = OnceLock::new();

/// Register the host's synchronous graph exporter. Its rows are borrowed
/// only while the delegate is on the stack.
#[allow(unsafe_code)]
#[no_mangle]
extern "system" fn oh_save_enable_object_writer(write: Option<WriteGraph>) -> i32 {
    i32::from(write.is_some_and(|f| WRITE_GRAPH.set(f).is_ok()))
}

type Ordinals = BTreeMap<u16, Tgi>;

struct Keys {
    input: Arc<Ordinals>,
    by_key: BTreeMap<Tgi, u16>,
    original: Vec<u8>,
    extra: Vec<Tgi>,
    next: u32,
}

impl Keys {
    fn new(data: &[u8], table: lot::KeyTable<'_>) -> Self {
        let next = table
            .keys
            .last_key_value()
            .map_or(0, |(&last, _)| u32::from(last) + 1);
        let by_key = table.keys.iter().map(|(&id, &key)| (key, id)).collect();
        Self {
            input: Arc::new(table.keys),
            by_key,
            original: data.to_vec(),
            extra: Vec::new(),
            next,
        }
    }

    fn index(&mut self, key: Option<Tgi>) -> Result<u16> {
        let key = key.unwrap_or(Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        });
        if let Some(&id) = self.by_key.get(&key) {
            return Ok(id);
        }
        let id = u16::try_from(self.next).context("lot key space exhausted")?;
        self.next += 1;
        self.by_key.insert(key, id);
        self.extra.push(key);
        Ok(id)
    }

    fn encode(mut self) -> Result<Vec<u8>> {
        if self.extra.is_empty() {
            return Ok(self.original);
        }
        let tail = self.original.split_off(7 + self.input.len() * 18);
        let count = u32::try_from(self.input.len() + self.extra.len())?;
        self.original[3..7].copy_from_slice(&count.to_le_bytes());
        for key in self.extra {
            self.original.extend(key.type_id.to_le_bytes());
            self.original.extend(key.group.to_le_bytes());
            self.original.extend(key.instance.to_le_bytes());
            self.original.extend(self.by_key[&key].to_le_bytes());
        }
        self.original.extend(tail);
        Ok(self.original)
    }
}

struct SourceRow {
    keys: Arc<Ordinals>,
    parts: Vec<(u32, Vec<u8>)>,
    script: Option<(String, bool)>,
    sequence: usize,
}

struct Group {
    id: u64,
    keys: Keys,
    versions: BTreeMap<u32, u16>,
    head: Vec<u8>,
    tail: Vec<u8>,
    start: usize,
    count: u32,
    script_offsets: Vec<usize>,
    group_index: usize,
}

fn resource(package: &Package, key: Tgi) -> Result<std::borrow::Cow<'_, [u8]>> {
    let entry = package
        .entries()
        .iter()
        .find(|e| e.tgi == key)
        .context("missing placement resource")?;
    Ok(package.read(entry)?)
}

fn objn(id: u64) -> Tgi {
    Tgi {
        type_id: OBJN,
        group: 0,
        instance: id,
    }
}
fn table(id: u64) -> Tgi {
    Tgi {
        type_id: KEYS,
        group: GROUP,
        instance: id,
    }
}

impl Group {
    fn read(package: &Package, id: u64, rows: &mut HashMap<u64, SourceRow>) -> Result<Self> {
        let key_bytes = resource(package, table(id))?;
        let table = lot::parse_editable_key_table(&key_bytes)?;
        let bytes = resource(package, objn(id))?;
        let parsed = lot::parse_placements(&bytes)?;
        saved_world_objects::require_world_natives(&parsed)?;
        // 'records' is the validated contiguous region inside this OBJN.
        let start = (parsed.records.as_ptr() as usize)
            .checked_sub(bytes.as_ptr() as usize)
            .filter(|n| *n >= 24)
            .context("invalid placement offset")?;
        let end = start + parsed.records.len() - 4;
        let mut local = Vec::with_capacity(parsed.record_count as usize);
        parsed.read_record_parts(&table, |row, parts| {
            let parts = row
                .prefix
                .components
                .into_iter()
                .zip(parts.iter().map(|p| p.to_vec()))
                .collect();
            let script = row.script.map(|s| (s.class_name.to_owned(), s.flag != 0));
            local.push((row.prefix.id, parts, script));
        })?;
        let keys = Keys::new(&key_bytes, table);
        for (guid, parts, script) in local {
            let row = SourceRow {
                keys: Arc::clone(&keys.input),
                parts,
                script,
                sequence: rows.len(),
            };
            ensure!(
                rows.insert(guid, row).is_none(),
                "duplicate placement in saved world"
            );
        }
        Ok(Self {
            id,
            keys,
            start,
            versions: parsed.component_versions,
            head: bytes[..start].to_vec(),
            tail: bytes[end..].to_vec(),
            count: 0,
            script_offsets: Vec::new(),
            group_index: 0,
        })
    }

    fn append(
        &mut self,
        reader: &Reader,
        writer: &mut Writer,
        object: &NativeObjectState,
        original: Option<SourceRow>,
        links: &mut Vec<Link>,
    ) -> Result<()> {
        let parts = components::encode(
            reader,
            writer,
            object,
            original,
            &mut self.keys,
            &self.versions,
        )?;
        self.head.extend(object.guid.to_le_bytes());
        self.head.extend(10u32.to_le_bytes());
        self.head.extend(u32::try_from(parts.len())?.to_le_bytes());
        for (kind, _) in &parts {
            ensure!(
                self.versions.contains_key(kind),
                "missing component version in destination"
            );
            self.head.extend(kind.to_le_bytes());
        }
        for key in [object.catalog, object.preset, object.visual] {
            self.head.extend(self.keys.index(key)?.to_le_bytes());
        }
        for (kind, data) in parts {
            self.head.extend(data);
            if kind == SCRIPT {
                links.push(Link {
                    guid: object.guid,
                    record: -1,
                    task: -1,
                });
                self.script_offsets.push(self.head.len() - 8);
            }
        }
        self.count = self.count.checked_add(1).context("too many placements")?;
        Ok(())
    }

    // An unused service can be registered with a zero version in an empty
    // manager. Materialize its version when the first such object moves in.
    fn activate_component(&mut self, kind: u32, version: u16) -> Result<()> {
        if self.versions.get(&kind) != Some(&0) {
            return Ok(());
        }
        let mut data = &mut self.tail[4..];
        while let Some(header) = data.first_chunk::<8>() {
            let hash = u32::from_le_bytes(header[..4].try_into()?);
            let size = u32::from_le_bytes(header[4..].try_into()?) as usize;
            let (fields, rest) = data[8..]
                .split_at_mut_checked(size)
                .context("truncated component table")?;
            if hash == kind {
                fields
                    .get_mut(2..4)
                    .context("missing component version")?
                    .copy_from_slice(&version.to_le_bytes());
                self.versions.insert(kind, version);
                return Ok(());
            }
            data = rest;
        }
        anyhow::bail!("component directory changed")
    }

    fn populate(
        &mut self,
        reader: &Reader,
        writer: &mut Writer,
        objects: Vec<&NativeObjectState>,
        source: &mut HashMap<u64, SourceRow>,
        links: &mut Vec<Link>,
    ) -> Result<()> {
        ensure!(
            self.group_index == links.len(),
            "script membership changed during save"
        );
        links.push(Link {
            guid: self.id,
            record: -2,
            task: -1,
        });
        let start = self.start;
        if objects.iter().any(|o| o.sacs) {
            self.activate_component(lot::SACS_COMPONENT, 0x101)?;
        }
        if objects.iter().any(|o| o.spatial.footprint) {
            self.activate_component(components::FOOTPRINT, 3)?;
        }
        for object in objects {
            self.append(reader, writer, object, source.remove(&object.guid), links)?;
        }
        let bytes = u32::try_from(self.head.len() - start + 4)?;
        self.head[start - 8..start - 4].copy_from_slice(&bytes.to_le_bytes());
        self.head[start - 4..start].copy_from_slice(&self.count.to_le_bytes());
        if self.head[start - 20..start - 16] != [0; 4] {
            let trailer = u32::try_from(self.head.len() + self.tail.len() - 28)?;
            self.head[start - 20..start - 16].copy_from_slice(&trailer.to_le_bytes());
        }
        self.head.extend_from_slice(&self.tail);
        Ok(())
    }
}

// SaveObjectGroup calls managed PreSave handlers. Collect the GUIDs on the
// first pass, then serialize their current fields after those handlers run.
fn visit_groups(
    groups: &mut [Group],
    rows: &mut HashMap<u64, SourceRow>,
    links: &mut Vec<Link>,
    reader_id: u32,
    session: Option<&Session>,
) -> Result<()> {
    let state = READERS
        .lock()
        .map_err(|_| anyhow!("reader lock poisoned"))?;
    let reader = state
        .active
        .as_ref()
        .filter(|r| r.handle == reader_id)
        .context("active world changed")?;
    let mut writers = session
        .map(|_| WRITERS.lock())
        .transpose()
        .map_err(|_| anyhow!("writer lock poisoned"))?;
    let mut by_group = HashMap::<u64, Vec<_>>::new();
    for obj in reader.world.iter() {
        let id = obj.guid;
        let (manager, order) = if let Some(created) = reader.dynamic.get(&id) {
            if !created.published {
                continue;
            }
            (created.manager.unwrap_or(0), Some(created.manager_order))
        } else if let Some(&(target, sequence)) = reader.joined_managers.get(&id) {
            (target, Some(sequence))
        } else {
            (obj.group, None)
        };
        if manager == 0 || reader.unmanaged.contains_key(&id) {
            continue;
        }
        let sequence = rows.get(&id).map_or(usize::MAX, |row| row.sequence);
        by_group
            .entry(manager)
            .or_default()
            .push(((order, sequence, id), obj));
    }
    for group in groups {
        let mut objects = by_group.remove(&group.id).unwrap_or_default();
        objects.sort_unstable_by_key(|(key, _)| *key);
        if let Some(session) = session {
            let writer = writers
                .as_mut()
                .and_then(|table| table.get_mut(&session.id()))
                .context("native writer closed")?;
            group.populate(
                reader,
                writer,
                objects.into_iter().map(|(_, obj)| obj).collect(),
                rows,
                links,
            )?;
        } else {
            group.group_index = links.len();
            links.push(Link {
                guid: group.id,
                record: -2,
                task: -1,
            });
            for (_, object) in objects {
                let guid = object.guid;
                let script = reader
                    .dynamic
                    .get(&guid)
                    .is_some_and(|d| d.script.is_some())
                    || rows.get(&guid).is_some_and(|r| r.script.is_some());
                if script && !reader.disabled_scripts.contains(&guid) {
                    links.push(Link {
                        guid,
                        record: -1,
                        task: -1,
                    });
                }
            }
        }
    }
    ensure!(
        by_group.is_empty(),
        "object manager is absent from world order"
    );
    Ok(())
}

pub(crate) fn graph(
    package: &Package,
    reader: u32,
    session: &Session,
    changes: &mut BTreeMap<Tgi, Vec<u8>>,
) -> Result<Vec<u8>> {
    let write = *WRITE_GRAPH
        .get()
        .context("managed save callback not registered")?;
    let mut rows = HashMap::new();
    let mut groups = saved_world_objects::placement_order(package)?
        .into_iter()
        .map(|id| Group::read(package, id, &mut rows))
        .collect::<Result<Vec<_>>>()?;
    let mut links = Vec::new();
    visit_groups(&mut groups, &mut rows, &mut links, reader, None)?;
    let stream = GraphOutput::create().context("cannot open object graph stream")?;
    // No registry, native reader or resource lock may span a CLR callback.
    ensure!(
        write(
            reader,
            session.id(),
            stream.id(),
            links.as_mut_ptr(),
            i32::try_from(links.len())?
        ) == 1,
        "managed object save failed"
    );
    let graph = stream
        .finish()
        .context("managed writer did not close the graph")?;
    let parsed = oh_formats::save_objects::parse(&graph)?;
    ensure!(
        links.iter().all(|link| link.task >= -1
            && usize::try_from(link.record).is_ok_and(|n| n < parsed.record_count())),
        "managed writer returned an invalid graph index"
    );
    let mut current = Vec::with_capacity(links.len());
    visit_groups(&mut groups, &mut rows, &mut current, reader, Some(session))?;
    ensure!(
        current
            .iter()
            .map(|link| link.guid)
            .eq(links.iter().map(|link| link.guid)),
        "script object order changed during save"
    );
    for mut group in groups {
        let start = group.start;
        let link = &links[group.group_index];
        if group.head[start - 20..start - 16] == [0; 4] {
            group.head[start - 12..start - 8].copy_from_slice(&link.record.to_le_bytes());
        }
        for (at, new) in group
            .script_offsets
            .into_iter()
            .zip(&links[group.group_index + 1..])
        {
            group.head[at..at + 4].copy_from_slice(&new.record.to_le_bytes());
            group.head[at + 4..at + 8].copy_from_slice(&new.task.to_le_bytes());
        }
        changes.insert(objn(group.id), group.head);
        changes.insert(table(group.id), group.keys.encode()?);
    }
    Ok(graph)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_formats::types;

    #[test]
    fn a_container_with_its_own_native_objects_is_not_rewritten() -> Result<()> {
        let empty = [0x101, 0, 28, 0, 28, 28];
        let one = [0x101, 1, 28, 0, 36, 36, 0x2860_b6d5, 0];
        for (table_words, refused) in [(&empty[..], false), (&one[..], true)] {
            let mut natives = b"NOBJ".to_vec();
            natives.extend(table_words.iter().flat_map(|word: &u32| word.to_le_bytes()));
            let mut bytes = Vec::new();
            for word in [20, 1, types::OBJK, 0, 1, types::VPXY, 0, 0, 0, 0, 0] {
                bytes.extend(word.to_le_bytes());
            }
            for word in [68, natives.len() as u32, u32::MAX, 4, 0, 0] {
                bytes.extend(word.to_le_bytes());
            }
            bytes.extend(natives);
            let mut package = PackageWriter::new();
            package.add(objn(7), &bytes, false)?;
            package.add(table(7), &[3, 0, 0, 0, 0, 0, 0], false)?;
            let package = Package::from_bytes(package.finish()?)?;
            let error = Group::read(&package, 7, &mut HashMap::new()).err();
            assert_eq!(
                error.map(|error| error.to_string()).as_deref(),
                refused.then_some("saved placements have their own native objects")
            );
        }
        Ok(())
    }
}
