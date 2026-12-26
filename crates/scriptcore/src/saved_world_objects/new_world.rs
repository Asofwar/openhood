//! The objects of an installed world, which no save holds yet.
//!
//! Only the global layer has a managed group and records. The scripts of all
//! other containers name a class: the game creates them on the first load.

use std::collections::{HashMap, HashSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::lot::{self, Placement};
use oh_formats::save_native::{self, NativePayloads};
use oh_formats::save_objects::{SavedClass, SavedObjects};

use super::{
    group_identity, join_placement, manager_order, read_resource, resource_substitutions,
    saved_script, SavedScriptBinding, SavedScriptLink, SavedWorldObject, GROUP_CLASS, LOT_KEYS,
    LOT_KEYS_GROUP, OBJN, SCRIPT,
};

/// Record number of a script that the graph does not hold.
const NO_RECORD: u32 = u32::MAX;

pub(crate) struct NewWorldObjects {
    pub(crate) lot_added: Vec<u64>,
    /// The global layer, the only container with a managed group.
    pub(crate) global_group: u64,
    /// The other layers, in load order.
    pub(crate) layers: Vec<u64>,
    /// Origin and heading of each container.
    pub(crate) frames: HashMap<u64, ([f32; 3], f32)>,
    /// The driver numbers count in the joined list of [`Self::natives`].
    pub(crate) objects: Vec<SavedWorldObject>,
    pub(crate) scripts: Vec<NewScript>,
    /// Containers that no manager list names. They stay in the file from
    /// removed lots, and the game loads only what the lists name.
    pub(crate) unlisted: HashSet<u64>,
    pub(crate) substitution_requests: Vec<resource_substitutions::SubstitutionRequest>,
    /// Dependency signature tables of the containers.
    pub(crate) group_signatures: HashMap<u64, resource_substitutions::GroupSignatures>,
    natives: Vec<ContainerNatives>,
}

/// A script without a managed record. The game creates an object of the class;
/// without a class the object stays without a script.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NewScript {
    /// Position of its object in [`NewWorldObjects::objects`].
    pub(crate) object: usize,
    pub(crate) class: Option<Box<str>>,
    /// Whether the class follows the installed catalog.
    pub(crate) follows_catalog: bool,
}

/// The native table of one container and its place in the joined list. The
/// global layer comes first, so the numbers in the graph stay as they are.
struct ContainerNatives {
    table: Vec<u8>,
    slots: usize,
    first: usize,
    objects: std::ops::Range<usize>,
}

impl NewWorldObjects {
    pub(crate) fn script_bindings(&self) -> impl Iterator<Item = SavedScriptBinding> + '_ {
        self.objects.iter().filter_map(|object| {
            let script = object.script?;
            Some(SavedScriptBinding {
                guid: object.guid,
                managed_record: script.managed_record,
                task_stack_index: script.task_stack_index,
            })
        })
    }

    /// The native tables in the order of the joined list, each with the number
    /// of its first slot.
    pub(crate) fn natives(&self) -> impl Iterator<Item = Result<(usize, NativePayloads<'_>)>> {
        self.natives
            .iter()
            .map(|natives| Ok((natives.first, save_native::parse_table(&natives.table)?)))
    }

    /// The joined list as the one table of a save.
    pub(crate) fn joined_natives(&self) -> Result<Vec<u8>> {
        let mut slots = Vec::new();
        for natives in self.natives() {
            let (first, table) = natives?;
            ensure!(
                table.resource_keys().next().is_none(),
                "the native table at slot {first} has keys and cannot be joined"
            );
            slots.extend((0..table.len()).map(|slot| table.get(slot)));
        }
        Ok(save_native::write::table(&[], &[], &slots)?)
    }
}

pub(crate) fn read(package: &Package, graph: &SavedObjects<'_>) -> Result<NewWorldObjects> {
    let mut resources = HashMap::new();
    for entry in package.entries().iter().filter(|entry| {
        matches!(
            (entry.tgi.type_id, entry.tgi.group),
            (OBJN, 0) | (LOT_KEYS, LOT_KEYS_GROUP)
        )
    }) {
        ensure!(
            resources.insert(entry.tgi, entry).is_none(),
            "duplicate placement resource"
        );
    }
    let classes: Vec<_> = graph.classes().collect();
    let order = manager_order::read(package)?;
    let mut world = NewWorldObjects {
        lot_added: order.lot_added,
        global_group: 0,
        layers: Vec::new(),
        frames: HashMap::new(),
        objects: Vec::new(),
        scripts: Vec::new(),
        unlisted: HashSet::new(),
        substitution_requests: Vec::new(),
        group_signatures: HashMap::new(),
        natives: Vec::new(),
    };
    let mut global = None;
    for group_id in order.placements {
        let resource = |type_id, group| {
            let key = Tgi {
                type_id,
                group,
                instance: group_id,
            };
            read_resource(package, &resources, key).with_context(|| format!("read {key}"))
        };
        let container = resource(OBJN, 0)?;
        let placements = lot::parse_placements(&container)
            .with_context(|| format!("parse container {group_id:016X}"))?;
        let signatures = resource_substitutions::GroupSignatures::read(&container)
            .with_context(|| format!("read the signatures of container {group_id:016X}"))?;
        let key_bytes = resource(LOT_KEYS, LOT_KEYS_GROUP)?;
        let keys = lot::parse_key_table(&key_bytes)
            .with_context(|| format!("parse the keys of container {group_id:016X}"))?;
        if let Some(record) = placements.group_record {
            let data = managed_group(graph, &classes, record, group_id)?;
            ensure!(
                global.replace((group_id, data)).is_none(),
                "several containers have a managed group"
            );
        } else if !world.lot_added.contains(&group_id) {
            world.layers.push(group_id);
        }

        let start = world.objects.len();
        let mut join = Ok(());
        placements
            .read_records(&keys, |placement| {
                if join.is_err() {
                    return;
                }
                let guid = placement.prefix.id;
                join = (|| {
                    let (link, new) = script(
                        graph,
                        &classes,
                        &placement,
                        placements.group_record.is_some(),
                    )?;
                    let object = join_placement(&keys, &signatures, group_id, placement, link)?;
                    if let Some((class, follows_catalog)) = new {
                        world.scripts.push(NewScript {
                            object: world.objects.len(),
                            class,
                            follows_catalog,
                        });
                    }
                    world.substitution_requests.extend(
                        resource_substitutions::SubstitutionRequest::from_object(&object),
                    );
                    world.objects.push(object);
                    anyhow::Ok(())
                })()
                .with_context(|| format!("place object {guid:016X} of container {group_id:016X}"));
            })
            .with_context(|| format!("parse the objects of container {group_id:016X}"))?;
        join?;
        world.group_signatures.insert(group_id, signatures);
        world
            .frames
            .insert(group_id, (placements.origin, placements.heading));
        let slots = placements
            .native_payloads()
            .with_context(|| format!("read the native table of container {group_id:016X}"))?
            .map_or(0, |table| table.len());
        if slots != 0 {
            let natives = ContainerNatives {
                table: placements.native_table.to_vec(),
                slots,
                first: 0,
                objects: start..world.objects.len(),
            };
            // The records of the graph count in the table of the global layer.
            let at = match placements.group_record {
                Some(_) => 0,
                None => world.natives.len(),
            };
            world.natives.insert(at, natives);
        }
    }
    let global = global.context("no container has the managed group of the world")?;
    world.global_group =
        crate::saved_lot_groups::global_group(graph, [global], &Default::default())?;
    world.unlisted = resources
        .keys()
        .filter(|key| key.type_id == OBJN && !world.frames.contains_key(&key.instance))
        .map(|key| key.instance)
        .collect();
    world.join_natives()?;
    world.check_links()?;
    Ok(world)
}

/// The data record of the managed group that a container names.
fn managed_group(
    graph: &SavedObjects<'_>,
    classes: &[SavedClass<'_>],
    record: u32,
    group_id: u64,
) -> Result<usize> {
    let (class, body) = graph
        .typed_record(record as usize)
        .context("invalid managed group record")?;
    ensure!(
        classes[class].plain_name() == Some(GROUP_CLASS),
        "the group record of container {group_id:016X} is no object group"
    );
    let (id, data) = group_identity(graph, classes, body)?;
    ensure!(
        id == group_id,
        "container {group_id:016X} names the managed group {id:016X}"
    );
    Ok(data)
}

type ClassToCreate = (Option<Box<str>>, bool);

/// The record a script binds to, or the class of the script to create.
fn script(
    graph: &SavedObjects<'_>,
    classes: &[SavedClass<'_>],
    placement: &Placement<'_>,
    has_group: bool,
) -> Result<(Option<SavedScriptLink>, Option<ClassToCreate>)> {
    let Some(new) = placement
        .script
        .filter(|script| script.managed_record == NO_RECORD)
    else {
        let link = saved_script(graph, classes, placement)?;
        ensure!(
            link.is_none() || has_group,
            "a script outside the global layer names a managed record"
        );
        return Ok((link, None));
    };
    ensure!(
        placement.prefix.components.contains(&SCRIPT) && new.task_stack_index == -1,
        "a script to create has a saved task stack"
    );
    let class = (!new.class_name.is_empty()).then(|| new.class_name.into());
    Ok((None, Some((class, new.flag != 0))))
}

impl NewWorldObjects {
    /// Numbers all drivers in one list. Each container counts from zero.
    fn join_natives(&mut self) -> Result<()> {
        let mut first = 0;
        for natives in &mut self.natives {
            natives.first = first;
            for object in &mut self.objects[natives.objects.clone()] {
                for driver in object
                    .sacs_drivers
                    .iter_mut()
                    .filter(|driver| **driver >= 0)
                {
                    *driver = driver
                        .checked_add(i32::try_from(first)?)
                        .context("too many native objects")?;
                }
            }
            first += natives.slots;
        }
        Ok(())
    }

    fn check_links(&self) -> Result<()> {
        let mut guids = HashSet::with_capacity(self.objects.len());
        let mut records = HashSet::new();
        let mut stacks = HashSet::new();
        for object in &self.objects {
            ensure!(
                guids.insert(object.guid),
                "two placements of object {:016X}",
                object.guid
            );
            if let Some(script) = object.script {
                ensure!(
                    records.insert(script.managed_record)
                        && (script.task_stack_index < 0 || stacks.insert(script.task_stack_index)),
                    "object {:016X} shares its managed record or task stack",
                    object.guid
                );
            }
        }
        for object in &self.objects {
            let parent = object
                .transform
                .as_ref()
                .and_then(|pose| pose.parent.as_ref());
            if let Some(parent) = parent {
                ensure!(
                    parent.object_id != object.guid && guids.contains(&parent.object_id),
                    "object {:016X} hangs on the absent object {:016X}",
                    object.guid,
                    parent.object_id
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{key_bytes, placement_bytes, put_word, CLASS, GROUP, OBJECT};
    use super::super::GROUP_DATA_CLASS;
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_formats::save_native::{sacs::DRIVER_TYPE, write, NativePayload};
    use oh_formats::save_objects;

    const LOT: u64 = 70;
    const REMOVED_LOT: u64 = 71;
    const LIST: &[u8] = b"\x20\x00\x21System.Collections.Generic.List`1\x00\x0dSystem.Object";
    const LOT_DATA: &str = "Sims3.Gameplay.Core.Lot+SavedData";

    /// A graph with the managed group of the global layer, its lot data and
    /// one object of [`CLASS`] in record 5.
    fn graph() -> Vec<u8> {
        let mut bytes = vec![0; 28];
        bytes[..8].copy_from_slice(b"\0\x05\0\0OBJS");
        let mut group = vec![0x10, 0, 0, 0, 0];
        group.extend(GROUP.to_le_bytes());
        group.extend([2, 0, 0, 0]);
        let records: [&[u8]; 6] = [
            &group,
            &[0x10, 1, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            &[0x10, 2, 0, 0, 0, 4, 0, 0, 0],
            &[0x11, 1, 0, 0, 0, 0x10, 3, 0, 0, 0, 5, 0, 0, 0],
            &[0x10, 4, 0, 0, 0],
            &[0x10, 5, 0, 0, 0],
        ];
        let mut offsets = Vec::new();
        for record in records {
            offsets.push(bytes.len() as u32);
            bytes.extend(record);
        }
        let index = bytes.len() as u32;
        offsets.iter().for_each(|&at| put_word(&mut bytes, at));
        let first_class = bytes.len() as u32;
        let named = |bytes: &mut Vec<u8>, name: &str| {
            bytes.extend([0, name.len() as u8]);
            bytes.extend(name.as_bytes());
        };
        named(&mut bytes, GROUP_CLASS);
        bytes.push(0x7f);
        named(&mut bytes, GROUP_DATA_CLASS);
        bytes.push(3);
        for field in ["mObjects", "mObjectGuids", "mTaskIndices"] {
            bytes.push(field.len() as u8);
            bytes.extend(field.as_bytes());
            bytes.push(1);
        }
        bytes.extend(LIST);
        bytes.push(0x7f);
        for name in ["System.Object", LOT_DATA, CLASS] {
            named(&mut bytes, name);
            bytes.push(0x7f);
        }
        let keys = bytes.len() as u32;
        put_word(&mut bytes, 0);
        for (at, word) in [6, 6, first_class, index, keys].into_iter().enumerate() {
            bytes[8 + at * 4..][..4].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    /// One object with a Script and a SACS component that lists driver 0.
    fn container(guid: u64, class: &str, record: u32, group: u32, slots: usize) -> Result<Vec<u8>> {
        let sacs = (0x3ae9_a8e7, 0x101, &[0, 0, 0, 1, 0, 0, 0, 0][..]);
        let mut bytes = placement_bytes(class, &[guid], &[sacs]);
        // Header, prefix with three components, layout and length of the class.
        let class_end = 64 + 8 + 8 + 12 + 6 + 8 + class.len();
        let stack = if record == NO_RECORD { u32::MAX } else { 0 };
        bytes[class_end + 1..][..4].copy_from_slice(&record.to_le_bytes());
        bytes[class_end + 5..][..4].copy_from_slice(&stack.to_le_bytes());
        let payload = NativePayload {
            type_id: DRIVER_TYPE,
            bytes: &[0; 4],
        };
        let envelope = write::table(&[], &[], &vec![Some(payload); slots])?;
        let table = &envelope[8..];
        let trailer = [bytes.len() as u32, table.len() as u32, group];
        for (at, word) in trailer.into_iter().enumerate() {
            bytes[44 + at * 4..][..4].copy_from_slice(&word.to_le_bytes());
        }
        bytes.extend(table);
        Ok(bytes)
    }

    /// The lot stands before the global layer, as in every installed world. A
    /// container of a removed lot is in the file, but in no list.
    fn world(lot: Vec<u8>, global: Vec<u8>) -> Result<Package> {
        let mut writer = PackageWriter::new();
        let mut roots = Vec::new();
        for word in [2, 1, LOT as u32, 0, 1] {
            put_word(&mut roots, word);
        }
        let key = |type_id, group, instance| Tgi {
            type_id,
            group,
            instance,
        };
        writer.add(key(0x9062_0000, 1, 1), &roots, false)?;
        writer.add(key(0x0498_da7e, 1, 1), &GROUP.to_le_bytes(), false)?;
        let layer = [4, 0, 1, 0, 0, 0, 65, 0, 0, 0, 0, 0];
        writer.add(key(0x03d8_6ea4, 0, GROUP), &layer, false)?;
        let removed = placement_bytes(CLASS, &[], &[]);
        for (id, bytes) in [(LOT, lot), (GROUP, global), (REMOVED_LOT, removed)] {
            writer.add(key(OBJN, 0, id), &bytes, false)?;
            writer.add(key(LOT_KEYS, LOT_KEYS_GROUP, id), &key_bytes(), false)?;
        }
        Ok(Package::from_bytes(writer.finish()?)?)
    }

    fn read_world(lot: Vec<u8>, global: Vec<u8>) -> Result<NewWorldObjects> {
        let bytes = graph();
        read(&world(lot, global)?, &save_objects::parse(&bytes)?)
    }

    #[test]
    fn lots_create_their_scripts_and_the_global_layer_restores_its_own() -> Result<()> {
        let placed = read_world(
            container(OBJECT, "Fixture.New", NO_RECORD, NO_RECORD, 1)?,
            container(OBJECT + 1, CLASS, 5, 0, 2)?,
        )?;
        assert_eq!(placed.global_group, GROUP);
        assert_eq!(placed.lot_added, [LOT]);
        assert_eq!(placed.unlisted, [REMOVED_LOT].into());
        assert_eq!(
            placed.scripts,
            [NewScript {
                object: 0,
                class: Some("Fixture.New".into()),
                follows_catalog: true,
            }]
        );
        assert_eq!(
            placed.script_bindings().collect::<Vec<_>>(),
            [SavedScriptBinding {
                guid: OBJECT + 1,
                managed_record: 5,
                task_stack_index: 0,
            }]
        );
        Ok(())
    }

    /// The game starts both kinds in one list, in the order of the file.
    #[test]
    fn a_script_to_create_counts_the_restored_scripts_before_it() -> Result<()> {
        use crate::save_handles::new_game::scripts_to_create;
        let mut placed = read_world(
            container(OBJECT, "Fixture.New", NO_RECORD, NO_RECORD, 0)?,
            container(OBJECT + 1, CLASS, 5, 0, 0)?,
        )?;
        let rows = |placed: &NewWorldObjects| -> Vec<_> {
            let rows = scripts_to_create(placed).into_iter();
            rows.map(|new| (new.guid, new.class, new.bindings_before))
                .collect()
        };
        assert_eq!(rows(&placed), [(OBJECT, "Fixture.New".into(), 0)]);
        placed.objects.swap(0, 1);
        placed.scripts[0].object = 1;
        assert_eq!(rows(&placed), [(OBJECT, "Fixture.New".into(), 1)]);
        placed.scripts[0].class = None;
        assert_eq!(rows(&placed), []);
        Ok(())
    }

    /// The writer of all saves gets a package in the form of a save.
    #[test]
    fn an_installed_world_takes_the_form_of_a_save() -> Result<()> {
        use super::super::first_save::as_save;
        use oh_formats::save_native::NATIVE_PAYLOAD_KEY;
        let world = world(
            container(OBJECT, "Fixture.New", NO_RECORD, NO_RECORD, 1)?,
            container(OBJECT + 1, CLASS, 5, 0, 2)?,
        )?;
        let of_lot = |type_id| Tgi {
            type_id,
            group: 0,
            instance: LOT,
        };
        let (picture, look, ground) = (0xd84e_7fc6, 0x00b2_d882, 0x7777);
        let mut writer = PackageWriter::new();
        for (index, entry) in world.entries().iter().enumerate() {
            writer.copy_entry(&world, index)?;
            assert_ne!(entry.tgi.type_id, ground);
        }
        for kind in [picture, look, ground] {
            writer.add(of_lot(kind), b"installed", false)?;
        }
        let elsewhere = Tgi {
            instance: 1234,
            ..of_lot(ground)
        };
        writer.add(elsewhere, b"terrain", false)?;
        let world = Package::from_bytes(writer.finish()?)?;
        let edited = world.entries().iter().position(|e| e.tgi == of_lot(look));
        let edited = edited.context("the look of the lot")?;
        let world = world.with_replacements([(edited, b"rewritten".to_vec())])?;

        let bytes = graph();
        let placed = read(&world, &save_objects::parse(&bytes)?)?;
        assert_eq!(placed.layers, [0; 0], "the only layer is the global one");
        let natives = placed.joined_natives()?;
        assert_eq!(save_native::parse(&natives)?.len(), 3);
        let save = as_save(&world, b"header", &natives)?;
        let get = |key: Tgi| {
            let entry = save.entries().iter().find(|entry| entry.tgi == key);
            entry.map(|entry| save.read(entry).map(|bytes| bytes.into_owned()))
        };
        assert_eq!(get(NATIVE_PAYLOAD_KEY).context("natives")??, natives);
        assert_eq!(get(of_lot(ground)).context("ground")??, b"installed");
        assert!(get(of_lot(picture)).is_none(), "a picture stays installed");
        assert_eq!(get(of_lot(look)).context("an edit")??, b"rewritten");
        assert!(get(elsewhere).is_none(), "the terrain stays installed");
        for id in [LOT, GROUP] {
            let container = get(Tgi {
                instance: id,
                ..of_lot(OBJN)
            })
            .context("container")??;
            let container = lot::parse_placements(&container)?;
            assert_eq!(container.record_count, 1);
            super::super::require_world_natives(&container)?;
        }
        let removed = Tgi {
            instance: REMOVED_LOT,
            ..of_lot(OBJN)
        };
        assert!(get(removed).is_none(), "a removed lot stays behind");

        let foreign = NativePayload {
            type_id: 0x1234,
            bytes: &[0; 4],
        };
        let natives = write::table(&[], &[], &[Some(foreign)])?;
        let error = as_save(&world, b"header", &natives)
            .err()
            .context("a refusal")?;
        assert!(error.to_string().contains("type 00001234"), "{error}");
        Ok(())
    }

    #[test]
    fn a_script_without_class_and_record_creates_nothing() -> Result<()> {
        let placed = read_world(
            container(OBJECT, "", NO_RECORD, NO_RECORD, 0)?,
            container(OBJECT + 1, CLASS, 5, 0, 0)?,
        )?;
        assert_eq!(placed.scripts[0].class, None);
        Ok(())
    }

    /// Many installed worlds have placements with such a reference.
    #[test]
    fn a_reference_outside_the_key_table_is_no_key() -> Result<()> {
        let mut lot = container(OBJECT, "Fixture.New", NO_RECORD, NO_RECORD, 0)?;
        let references = 64 + 8 + 8 + 12;
        assert_eq!(lot[references..][..6], [0, 0, 1, 0, 1, 0]);
        lot[references + 4] = 99;
        let placed = read_world(lot, container(OBJECT + 1, CLASS, 5, 0, 0)?)?;
        assert!(placed.objects[0].catalog.is_some());
        assert_eq!(placed.objects[0].visual, None);
        Ok(())
    }

    /// The catalog of the installed packs decides the class of a new script.
    #[test]
    fn a_new_script_has_the_class_of_the_installed_catalog() -> Result<()> {
        use super::super::deferred_scripts::{follow_catalog, FollowedCatalog};
        use super::super::SCRIPT;
        let report = |unchanged, renamed, dropped| FollowedCatalog {
            unchanged,
            renamed,
            dropped,
            unresolved: 0,
        };
        for (class, expected) in [
            (Some("Fixture.New"), report(1, 0, 0)),
            (Some("Fixture.Newer"), report(0, 1, 0)),
            (None, report(0, 0, 1)),
        ] {
            let bytes = graph();
            let world = world(
                container(OBJECT, "Fixture.New", NO_RECORD, NO_RECORD, 0)?,
                container(OBJECT + 1, CLASS, 5, 0, 0)?,
            )?;
            let mut placed = read(&world, &save_objects::parse(&bytes)?)?;
            let catalog = Tgi {
                type_id: oh_formats::types::OBJK,
                group: 0,
                instance: 17,
            };
            placed.objects[0].catalog = Some(catalog);
            let objk = match class {
                Some(class) => {
                    crate::object_factory::tests::objk(&[SCRIPT], &[("scriptClass", class)])
                }
                None => crate::object_factory::tests::objk(&[], &[]),
            };
            let mut writer = PackageWriter::new();
            writer.add(catalog, &objk, false)?;
            let root = tempfile::tempdir()?;
            let path = root.path().join("catalog.package");
            std::fs::write(&path, writer.finish()?)?;
            let vfs = oh_vfs::Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;
            let followed = follow_catalog(&mut placed, &world, &vfs, &Default::default());
            assert_eq!(followed, expected);
            assert_eq!(placed.scripts[0].class.as_deref(), class);
        }
        Ok(())
    }

    /// Both containers list their driver 0. The graph counts in the table of
    /// the global layer, which therefore comes first.
    #[test]
    fn each_container_keeps_its_own_drivers_in_the_joined_list() -> Result<()> {
        let placed = read_world(
            container(OBJECT, "Fixture.New", NO_RECORD, NO_RECORD, 1)?,
            container(OBJECT + 1, CLASS, 5, 0, 2)?,
        )?;
        let drivers: Vec<_> = placed.objects.iter().map(|o| &o.sacs_drivers[..]).collect();
        assert_eq!(drivers, [[2], [0]]);
        let tables = placed
            .natives()
            .map(|natives| natives.map(|(first, table)| (first, table.len())))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(tables, [(0, 2), (2, 1)]);
        Ok(())
    }

    #[test]
    fn names_what_does_not_belong_into_a_new_world() -> Result<()> {
        let lot = || container(OBJECT, "Fixture.New", NO_RECORD, NO_RECORD, 0);
        let global = || container(OBJECT + 1, CLASS, 5, 0, 0);
        for (lot, global, expected) in [
            (
                container(OBJECT, CLASS, 5, NO_RECORD, 0)?,
                global()?,
                "a script outside the global layer names a managed record",
            ),
            (
                lot()?,
                container(OBJECT + 1, CLASS, 5, NO_RECORD, 0)?,
                "names a managed record",
            ),
            (
                lot()?,
                container(OBJECT, CLASS, 5, 0, 0)?,
                "two placements of object",
            ),
            (
                container(OBJECT, "Fixture.New", NO_RECORD, 0, 0)?,
                global()?,
                "names the managed group",
            ),
        ] {
            let error = read_world(lot, global)
                .err()
                .context("expected a refusal")?;
            assert!(format!("{error:#}").contains(expected), "{error:#}");
        }
        Ok(())
    }
}
