//! Build OBJN from the live manager roster. The managed graph assigns the
//! object and task indices after the native and CLR rows have been paired.
use super::{Id, Reader, Session, Writer, READERS, WRITERS};
use crate::{
    save_stream::GraphOutput,
    saved_world_objects::{
        self,
        resource_substitutions::{without_stale_rows, InstalledSignatures, DESIGN_PRESET},
    },
};
use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, save_metadata::ActiveHousehold, save_objects::SavedObjects, types};
use oh_world::native_objects::NativeObjectState;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Write as _,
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

/// The last argument takes the ID of the played household and that of its lot.
type WriteGraph = extern "system" fn(u32, u32, u32, *mut Link, i32, *mut [u64; 2]) -> i32;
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
    product: Option<Tgi>,
    /// The catalog key that loads the object when the first one is missing.
    alternate: Option<Tgi>,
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
    /// Where each script names its record and task, and its class.
    scripts: Vec<(usize, String)>,
    group_index: usize,
}

/// The second catalog key of a placement. The live object holds the key of its
/// design in the same field; that one is written with the model.
fn alternate_catalog(live: Option<Tgi>, saved: Option<Tgi>) -> Option<Tgi> {
    let is_catalog = |key: &Tgi| key.type_id != DESIGN_PRESET;
    live.filter(is_catalog).or_else(|| saved.filter(is_catalog))
}

/// The first catalog key of a placement. An object that was loaded through its
/// alternate key keeps the missing product of its row, so a package that brings
/// the product back finds it again.
fn primary_catalog(
    live: Option<Tgi>,
    row: Option<&SourceRow>,
    exists: impl FnOnce(Tgi) -> Result<bool>,
) -> Result<Option<Tgi>> {
    let missing = row
        .filter(|row| live.is_some() && row.alternate == live && row.product != live)
        .and_then(|row| row.product);
    Ok(match missing {
        Some(product) if !exists(product)? => Some(product),
        _ => live,
    })
}

/// The third key of a placement always names a visual proxy. A model key stands
/// for the proxy with its group and instance. An object whose model has none,
/// such as a tree, has the null proxy.
fn proxy_key(visual: Option<Tgi>, exists: impl FnOnce(Tgi) -> Result<bool>) -> Result<Tgi> {
    let null = Tgi {
        type_id: types::VPXY,
        group: 0,
        instance: 0,
    };
    let Some(visual) = visual.filter(|key| key.instance != 0) else {
        return Ok(null);
    };
    if visual.type_id == types::VPXY {
        return Ok(visual);
    }
    let proxy = Tgi {
        type_id: types::VPXY,
        ..visual
    };
    Ok(if exists(proxy)? { proxy } else { null })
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
    fn read(
        package: &Package,
        installed: &InstalledSignatures,
        id: u64,
        rows: &mut HashMap<u64, SourceRow>,
    ) -> Result<Self> {
        let key_bytes = resource(package, table(id))?;
        let table = lot::parse_editable_key_table(&key_bytes)?;
        let bytes = without_stale_rows(installed, &resource(package, objn(id))?)?;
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
            let products = (row.prefix.catalog_ref, row.prefix.preset_ref);
            local.push((row.prefix.id, products, parts, script));
        })?;
        let keys = Keys::new(&key_bytes, table);
        for (guid, (product, alternate), parts, script) in local {
            let alternate = keys.input.get(&alternate).copied();
            let row = SourceRow {
                keys: Arc::clone(&keys.input),
                product: keys.input.get(&product).copied(),
                alternate: alternate.filter(|key| key.type_id != 0),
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
            scripts: Vec::new(),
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
        let saved = original.as_ref().and_then(|row| row.alternate);
        let alternate = alternate_catalog(object.preset, saved);
        let exists = |key| Ok(crate::object_factory::find_saved_or_catalog(key)?.is_some());
        let product = primary_catalog(object.catalog, original.as_ref(), exists)?;
        let parts = components::encode(
            reader,
            writer,
            object,
            original,
            &mut self.keys,
            &self.versions,
        )
        .with_context(|| format!("object {:016X}", object.guid))?;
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
        let proxy = proxy_key(object.visual, exists)?;
        for key in [product, alternate, Some(proxy)] {
            self.head.extend(self.keys.index(key)?.to_le_bytes());
        }
        for (kind, data) in parts {
            self.head.extend(&data);
            if kind == SCRIPT {
                let class = components::script_class(&data).context("script has no class")?;
                links.push(Link {
                    guid: object.guid,
                    record: -1,
                    task: -1,
                });
                self.scripts.push((self.head.len() - 8, class.to_owned()));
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
        self.group_index = links.len();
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
        if objects.iter().any(|o| o.lighting_dimmer.is_some()) {
            self.activate_component(components::LIGHT, 2)?;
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

/// The manager that writes `object`, and its place in the list of that manager
/// if it joined it after the load.
///
/// An effect that a script made hangs on a slot and so is in a manager, but the
/// script makes it anew after a load, and the original drops the saved one.
pub(in crate::saved_native_reader) fn writing_manager(
    reader: &Reader,
    object: &NativeObjectState,
) -> Option<(u64, Option<u64>)> {
    let id = object.guid;
    if reader.unmanaged.contains_key(&id) || reader.world.effect(id).is_some() {
        return None;
    }
    let (manager, order) = if let Some(created) = reader.dynamic.get(&id) {
        if !created.published {
            return None;
        }
        (created.manager?, Some(created.manager_order))
    } else if let Some(&(target, sequence)) = reader.joined_managers.get(&id) {
        (target, Some(sequence))
    } else {
        (object.group, None)
    };
    (manager != 0).then_some((manager, order))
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
        let Some((manager, order)) = writing_manager(reader, obj) else {
            continue;
        };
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
                    || (object.managed_record.is_some()
                        && rows.get(&guid).is_some_and(|r| r.script.is_some()));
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

/// The household that the save goes on with, by the answer of the graph
/// exporter. Its ID is zero while none is played.
fn played_household(
    status: i32,
    [household_id, lot_id]: [u64; 2],
) -> Result<Option<ActiveHousehold>> {
    ensure!(status == 1, "managed object save failed");
    Ok((household_id != 0).then_some(ActiveHousehold {
        household_id,
        lot_id,
    }))
}

/// The record or task number of a script that a save does not have.
const NOT_SAVED: i32 = -1;

fn trace(line: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stdout().lock(), "BOOT_STAGE\t{line}");
}

/// Decides which records of the managed graph the placements can name.
///
/// The original writes a placement whose script it could not save with its
/// class and no record, and makes a new script when it loads the save. The
/// loader refuses a whole save for one wrong record, so a wrong one is left
/// out here too.
struct WrittenScripts<'a> {
    graph: SavedObjects<'a>,
    classes: Vec<Option<&'a str>>,
    records: HashSet<i32>,
    tasks: HashSet<i32>,
}

impl<'a> WrittenScripts<'a> {
    fn new(graph: SavedObjects<'a>) -> Self {
        Self {
            classes: graph.classes().map(|class| class.plain_name()).collect(),
            graph,
            records: HashSet::new(),
            tasks: HashSet::new(),
        }
    }

    /// No object of a group can be loaded without the record of the group.
    fn group(&self, link: &Link) -> Result<i32> {
        let known = usize::try_from(link.record).is_ok_and(|n| n < self.graph.record_count());
        ensure!(
            known,
            "object group {:016X} has no record in the managed graph",
            link.guid
        );
        Ok(link.record)
    }

    /// Gives the placements of `group`, whose objects are `current` now, what the
    /// scripts answered for the `asked` ones. A handler that ran in between can
    /// have made or destroyed objects, so only the GUID says which is which.
    fn link(&mut self, group: &mut Group, current: &[Link], asked: &HashMap<u64, (i32, i32)>) {
        for ((at, class), link) in group.scripts.iter().zip(current) {
            let answer = asked.get(&link.guid).copied();
            let (record, task) = self.keep(link.guid, class, answer);
            group.head[*at..at + 4].copy_from_slice(&record.to_le_bytes());
            group.head[at + 4..at + 8].copy_from_slice(&task.to_le_bytes());
        }
    }

    /// The record and the task that the placement of a script of `class` gets
    /// for the answer of the scripts, which is `None` for a new object.
    fn keep(&mut self, guid: u64, class: &str, answer: Option<(i32, i32)>) -> (i32, i32) {
        let refused = match answer {
            None => "it was made during the save".to_owned(),
            // The scripts have named the reason themselves.
            Some((NOT_SAVED, _)) => return (NOT_SAVED, NOT_SAVED),
            Some((record, task)) => match self.refuses(record, class) {
                Some(reason) => format!("record {record} {reason}"),
                None => {
                    self.records.insert(record);
                    if task < 0 || self.tasks.insert(task) {
                        return (record, task.max(NOT_SAVED));
                    }
                    trace(format_args!(
                        "SAVED_STACK_FAILED object {guid:016X}: stack {task} belongs to another object"
                    ));
                    return (record, NOT_SAVED);
                }
            },
        };
        trace(format_args!(
            "SAVED_OBJECT_NOT_KEPT object {guid:016X} {class}: {refused}"
        ));
        (NOT_SAVED, NOT_SAVED)
    }

    fn refuses(&self, record: i32, class: &str) -> Option<String> {
        let written = usize::try_from(record)
            .ok()
            .and_then(|record| self.graph.typed_record(record));
        let Some((found, _)) = written else {
            return Some("holds no object".into());
        };
        if self.classes[found] != Some(class) {
            let found = self.classes[found].unwrap_or("a generic class");
            return Some(format!("is of {found}"));
        }
        let taken = self.records.contains(&record);
        taken.then(|| "belongs to another object".into())
    }
}

/// What the scripts answered for each object, by GUID. The rows at `headers`
/// stand for the groups.
fn answers(links: &[Link], headers: &HashSet<usize>) -> HashMap<u64, (i32, i32)> {
    links
        .iter()
        .enumerate()
        .filter(|(index, _)| !headers.contains(index))
        .map(|(_, link)| (link.guid, (link.record, link.task)))
        .collect()
}

/// The managed graph and the household that is played in it, if any is.
pub(crate) fn graph(
    package: &Package,
    installed: &InstalledSignatures,
    reader: u32,
    session: &Session,
    changes: &mut BTreeMap<Tgi, Vec<u8>>,
) -> Result<(Vec<u8>, Option<ActiveHousehold>)> {
    let write = *WRITE_GRAPH
        .get()
        .context("managed save callback not registered")?;
    let mut rows = HashMap::new();
    let mut groups = saved_world_objects::placement_order(package)?
        .into_iter()
        .map(|id| Group::read(package, installed, id, &mut rows))
        .collect::<Result<Vec<_>>>()?;
    let mut links = Vec::new();
    visit_groups(&mut groups, &mut rows, &mut links, reader, None)?;
    let stream = GraphOutput::create().context("cannot open object graph stream")?;
    let mut household = [0; 2];
    // No registry, native reader or resource lock may span a CLR callback.
    let status = write(
        reader,
        session.id(),
        stream.id(),
        links.as_mut_ptr(),
        i32::try_from(links.len())?,
        &mut household,
    );
    let household = played_household(status, household)?;
    let graph = stream
        .finish()
        .context("managed writer did not close the graph")?;
    let mut written = WrittenScripts::new(oh_formats::save_objects::parse(&graph)?);
    let group_records = groups
        .iter()
        .map(|group| written.group(&links[group.group_index]))
        .collect::<Result<Vec<_>>>()?;
    let headers: HashSet<_> = groups.iter().map(|group| group.group_index).collect();
    let asked = answers(&links, &headers);
    let mut current = Vec::with_capacity(links.len());
    visit_groups(&mut groups, &mut rows, &mut current, reader, Some(session))?;
    for (mut group, record) in groups.into_iter().zip(group_records) {
        let start = group.start;
        if group.head[start - 20..start - 16] == [0; 4] {
            group.head[start - 12..start - 8].copy_from_slice(&record.to_le_bytes());
        }
        let objects = &current[group.group_index + 1..];
        written.link(&mut group, objects, &asked);
        changes.insert(objn(group.id), group.head);
        changes.insert(table(group.id), group.keys.encode()?);
    }
    Ok((graph, household))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;

    #[test]
    fn a_replaced_product_stays_in_its_row() -> Result<()> {
        let key = |instance| {
            Some(Tgi {
                type_id: types::OBJD,
                group: 0,
                instance,
            })
        };
        let row = SourceRow {
            keys: Default::default(),
            product: key(1),
            alternate: key(2),
            parts: Vec::new(),
            script: None,
            sequence: 0,
        };
        let written = |live, row, exists| primary_catalog(live, row, |_| Ok(exists));
        assert_eq!(written(key(2), Some(&row), false)?, key(1));
        // The script chose the alternate product although the first one exists.
        assert_eq!(written(key(2), Some(&row), true)?, key(2));
        assert_eq!(written(key(1), Some(&row), false)?, key(1));
        assert_eq!(written(key(3), Some(&row), false)?, key(3));
        assert_eq!(written(key(2), None, false)?, key(2));
        Ok(())
    }

    #[test]
    fn a_design_does_not_take_the_place_of_the_alternate_catalog() {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let design = Some(key(DESIGN_PRESET, 1));
        let catalog = Some(key(types::OBJD, 2));
        assert_eq!(alternate_catalog(design, None), None);
        assert_eq!(alternate_catalog(design, catalog), catalog);
        assert_eq!(alternate_catalog(None, catalog), catalog);
        assert_eq!(alternate_catalog(catalog, None), catalog);
        assert_eq!(alternate_catalog(None, design), None);
    }

    #[test]
    fn a_placement_names_the_visual_proxy_of_its_model() -> Result<()> {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 1,
            instance,
        };
        let null = Tgi {
            group: 0,
            ..key(types::VPXY, 0)
        };
        let proxy = |visual| proxy_key(visual, |key| Ok(key.instance == 5));
        assert_eq!(proxy(Some(key(types::MODL, 5)))?, key(types::VPXY, 5));
        assert_eq!(proxy(Some(key(types::SPT2, 6)))?, null);
        assert_eq!(proxy(None)?, null);
        // The proxy itself is not looked up.
        assert_eq!(proxy(Some(key(types::VPXY, 7)))?, key(types::VPXY, 7));
        Ok(())
    }

    /// The town editor of a new game can save before a household is chosen.
    #[test]
    fn a_new_game_is_saved_before_a_household_is_played() {
        let played = ActiveHousehold {
            household_id: 31,
            lot_id: 44,
        };
        assert_eq!(played_household(1, [31, 44]).unwrap(), Some(played));
        assert_eq!(played_household(1, [0, 0]).unwrap(), None);
        assert!(played_household(0, [31, 44]).is_err());
    }

    fn put(out: &mut Vec<u8>, value: u32) {
        out.extend(value.to_le_bytes());
    }

    /// A graph with the class `Sample` and three records: two objects and a null.
    fn sample_graph() -> Vec<u8> {
        let mut graph = b"\0\x05\0\0OBJS".to_vec();
        put(&mut graph, 1);
        put(&mut graph, 3);
        graph.resize(28, 0);
        for _ in 0..2 {
            graph.extend([0x10, 0, 0, 0, 0]);
        }
        graph.push(0);
        let index = graph.len() as u32;
        for offset in [28, 33, 38] {
            put(&mut graph, offset);
        }
        let classes = graph.len() as u32;
        graph.extend(b"\0\x06Sample\x7f");
        let keys = graph.len() as u32;
        put(&mut graph, 0);
        for (at, value) in [(16, classes), (20, index), (24, keys)] {
            graph[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        graph
    }

    /// One such object must not make the whole save fail, nor unloadable.
    #[test]
    fn an_object_without_a_script_is_saved_with_its_class_alone() -> Result<()> {
        let graph = sample_graph();
        let mut written = WrittenScripts::new(oh_formats::save_objects::parse(&graph)?);
        assert_eq!(written.keep(1, "Sample", Some((0, 4))), (0, 4));
        assert_eq!(written.keep(2, "Sample", Some((-1, -1))), (-1, -1));
        assert_eq!(written.keep(3, "Sample", None), (-1, -1), "a new object");
        assert_eq!(written.keep(4, "Other", Some((1, -1))), (-1, -1));
        assert_eq!(written.keep(5, "Sample", Some((0, 5))), (-1, -1), "taken");
        assert_eq!(written.keep(6, "Sample", Some((2, 5))), (-1, -1), "null");
        assert_eq!(written.keep(7, "Sample", Some((3, 5))), (-1, -1), "beyond");
        assert_eq!(
            written.keep(8, "Sample", Some((1, 4))),
            (1, -1),
            "its stack"
        );
        let group = |record| Link {
            guid: 9,
            record,
            task: -1,
        };
        assert_eq!(written.group(&group(2))?, 2);
        for record in [-1, 3] {
            let error = written.group(&group(record)).unwrap_err().to_string();
            assert!(error.contains("0000000000000009"), "{error}");
        }
        Ok(())
    }

    /// The handler of the first object destroyed itself and made another one in
    /// front of the last. Matched by order, each would get the script of its
    /// neighbour.
    #[test]
    fn answers_stay_with_their_objects_when_a_handler_changes_the_world() -> Result<()> {
        let link = |guid, record, task| Link { guid, record, task };
        let links = [
            link(7, 2, -1),
            link(11, 0, 3),
            link(12, 1, 4),
            link(8, 2, -1),
            link(13, -1, -1),
        ];
        // A group and an object can have the same number.
        let asked = answers(&links, &HashSet::from([0, 3]));
        assert_eq!(asked.len(), 3);

        let table = lot::KeyTable {
            keys: Default::default(),
            tail: &[],
        };
        let mut group = Group {
            id: 7,
            keys: Keys::new(&[], table),
            versions: BTreeMap::new(),
            head: vec![0xaa; 26],
            tail: Vec::new(),
            start: 0,
            count: 0,
            scripts: [1, 9, 17].map(|at| (at, "Sample".to_owned())).to_vec(),
            group_index: 0,
        };
        let current = [12, 14, 13].map(|guid| link(guid, -1, -1));
        let graph = sample_graph();
        let mut written = WrittenScripts::new(oh_formats::save_objects::parse(&graph)?);
        written.link(&mut group, &current, &asked);
        let words: Vec<_> = group.head[1..25]
            .chunks_exact(4)
            .map(|word| i32::from_le_bytes(word.try_into().unwrap()))
            .collect();
        assert_eq!(words, [1, 4, -1, -1, -1, -1]);
        assert_eq!((group.head[0], group.head[25]), (0xaa, 0xaa));
        Ok(())
    }

    /// A lot without a lamp lists Lighting in version zero, and a record in
    /// that version could not be read back.
    #[test]
    fn the_first_lamp_of_a_lot_sets_the_version_of_its_component() -> Result<()> {
        let table = lot::KeyTable {
            keys: Default::default(),
            tail: &[],
        };
        let mut tail = vec![0; 4];
        for word in [components::LIGHT, 4, 0] {
            tail.extend(word.to_le_bytes());
        }
        let mut group = Group {
            id: 7,
            keys: Keys::new(&[], table),
            versions: [(components::LIGHT, 0)].into(),
            head: vec![0; 28],
            tail,
            start: 28,
            count: 0,
            scripts: Vec::new(),
            group_index: 0,
        };
        let _guard = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lamp = NativeObjectState {
            guid: 1,
            group: 7,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: Default::default(),
            lighting_dimmer: Some(1.),
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: None,
            location: None,
        };
        let _mounted = crate::saved_native_reader::SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([lamp])?,
            [],
            vec![],
            7,
            vec![],
            Default::default(),
            None,
        )?;
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let lamps = reader.world.iter().collect();
        let writer = &mut Writer::default();
        group.populate(reader, writer, lamps, &mut HashMap::new(), &mut Vec::new())?;
        assert_eq!(group.versions[&components::LIGHT], 2);
        assert!(group.head.ends_with(&[4, 0, 0, 0, 0, 0, 2, 0]));
        Ok(())
    }

    /// Every lamp the original saved comes back out byte for byte. It holds
    /// the light resource its model names, unless a script replaced the model.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE, OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn the_lamps_of_the_original_save_are_written_as_they_were() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let graph = slot.active_world_objects()?;
        let graph = oh_formats::save_objects::parse(&graph)?;
        let world = slot.active_world();
        let saved = saved_world_objects::parse(world, &graph)?.objects;
        let _guard = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = |o: &saved_world_objects::SavedWorldObject| NativeObjectState {
            guid: o.guid,
            group: o.group_id,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: Default::default(),
            lighting_dimmer: o.lighting_dimmer,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: None,
            location: None,
        };
        let lamps: HashMap<_, _> = (saved.iter())
            .filter(|o| o.lighting_dimmer.is_some())
            .map(|o| (o.guid, o))
            .collect();
        let states = lamps.values().map(|o| state(o));
        let mut objects = oh_world::native_objects::NativeObjects::from_saved(states)?;
        for lamp in lamps.values() {
            objects.set_light_color(lamp.guid, lamp.lighting_color.context("no colour")?);
        }
        let _mounted = crate::saved_native_reader::SavedNativeReader::mount(
            objects,
            [],
            vec![],
            7,
            vec![],
            Default::default(),
            None,
        )?;
        let _resources =
            crate::save_resource_scope::mount_saved_world(slot.active_world_package(), None, None)?;
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let installed = InstalledSignatures::default();
        let mut versions = BTreeMap::<u16, usize>::new();
        let mut seen = BTreeMap::<&str, usize>::new();
        let groups: std::collections::BTreeSet<_> = saved.iter().map(|o| o.group_id).collect();
        for id in groups {
            let mut rows = HashMap::new();
            let mut group = Group::read(world, &installed, id, &mut rows)?;
            let version = group.versions.get(&components::LIGHT);
            *versions
                .entry(version.copied().unwrap_or(u16::MAX))
                .or_default() += 1;
            for (guid, mut row) in rows {
                row.parts.retain(|(kind, _)| *kind == components::LIGHT);
                let Some((_, stored)) = row.parts.first().cloned() else {
                    continue;
                };
                let lamp = lamps[&guid];
                let object = reader.world.handle_for_guid(guid);
                let object = object.and_then(|h| reader.world.get(h)).context("lamp")?;
                let writer = &mut Writer::default();
                let (keys, versions) = (&mut group.keys, &group.versions);
                let parts = components::encode(reader, writer, object, Some(row), keys, versions)?;
                ensure!(parts == [(components::LIGHT, stored)], "lamp {guid:016X}");
                let colored = lamp.lighting_color.is_some_and(|c| c != [-1.; 3]);
                let dimmed = lamp.lighting_dimmer != Some(1.);
                let proxy = lamp.model_source.map(|key| Tgi {
                    type_id: types::VPXY,
                    ..key
                });
                let named = match proxy {
                    Some(key) => crate::object_factory::find_saved_or_catalog(key)?,
                    None => None,
                };
                let references =
                    named.map(|(_, vpxy)| oh_formats::objd::parse_vpxy_references(&vpxy));
                let references = references.transpose()?;
                let named = references.map(|all| {
                    let mut keys = all.into_iter().map(|reference| reference.key);
                    keys.find(|key| key.type_id == 0x03b4_c61d)
                });
                let resource = match named {
                    None => "model not installed",
                    Some(key) if key == lamp.lite => "resource of the model",
                    Some(_) => "another resource",
                };
                for (name, count) in [
                    ("lamps", true),
                    ("coloured", colored),
                    ("dimmed", dimmed),
                    ("without a resource", lamp.lite.is_none()),
                    (resource, true),
                ] {
                    *seen.entry(name).or_default() += usize::from(count);
                }
            }
        }
        println!("lots by version of Lighting: {versions:?}, {seen:?}");
        assert!(seen["resource of the model"] > 13_000 && seen["another resource"] < 300);
        Ok(())
    }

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
            let installed = InstalledSignatures::default();
            let error = Group::read(&package, &installed, 7, &mut HashMap::new()).err();
            assert_eq!(
                error.map(|error| error.to_string()).as_deref(),
                refused.then_some("saved placements have their own native objects")
            );
        }
        Ok(())
    }
}
