//! Finds the saved objects whose catalog now names another script class.

use std::borrow::Cow;
use std::collections::{hash_map::Entry, HashMap};
use std::fmt;

use anyhow::Result;
use oh_dbpf::{Package, Tgi};
use oh_formats::{objd, save_objects::SavedObjects, types};
use oh_vfs::Vfs;

use super::{
    resource_substitutions::{InstalledSignatures, VisualBinding},
    SavedWorldObject,
};

const SCRIPT_COMPONENT: u32 = 0x2317_7498;

enum InstalledScript {
    Absent,
    Named(String),
    Unknown,
}

/// An object that keeps the class of its save although the catalog names another.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct KeptClass {
    guid: u64,
    saved: Box<str>,
    catalog: Box<str>,
}

impl fmt::Display for KeptClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            guid,
            saved,
            catalog,
        } = self;
        write!(f, "object={guid:016X} saved={saved} catalog={catalog}")
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DeferredScriptChanges {
    pub(crate) unchanged: usize,
    pub(crate) without_script: usize,
    pub(crate) kept: Vec<KeptClass>,
    pub(crate) unresolved: usize,
}

impl DeferredScriptChanges {
    /// Script creations that the world has to wait for. The original puts a
    /// new script of the catalog class in place of the saved one; here the
    /// saved class stays, so there is none.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(crate) fn outstanding(&self) -> i32 {
        0
    }
}

/// Compares the class of every refreshed Script v6 with that of its catalog.
pub(crate) fn inspect(
    objects: &[SavedWorldObject],
    graph: &SavedObjects<'_>,
    world: &Package,
    vfs: &Vfs,
    signatures: &InstalledSignatures,
) -> DeferredScriptChanges {
    let classes = graph.classes().collect::<Vec<_>>();
    let read = catalog_reader(world, vfs);

    let mut report = DeferredScriptChanges::default();
    let mut installed_classes = HashMap::new();
    for object in objects {
        if object
            .script
            .is_some_and(|script| !script.allow_catalog_class_update)
        {
            continue;
        }
        match signatures.visual_binding(object.catalog, object.visual, object.signatures) {
            VisualBinding::Stored => continue,
            VisualBinding::Unresolved => {
                report.unresolved += 1;
                continue;
            }
            VisualBinding::RefreshPrimary => {}
        }
        let Some(primary) = object.catalog else {
            report.unresolved += 1;
            continue;
        };
        let saved = object.script.and_then(|script| {
            graph
                .typed_record(script.managed_record as usize)
                .and_then(|(class, _)| classes[class].plain_name())
        });
        let installed = match installed_classes.entry((primary, object.preset)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(
                refreshed_class(primary, object.preset, &read).unwrap_or(InstalledScript::Unknown),
            ),
        };
        match installed {
            InstalledScript::Named(installed) => report.record(object.guid, saved, Some(installed)),
            InstalledScript::Absent if object.script.is_none() => report.without_script += 1,
            _ => report.unresolved += 1,
        }
    }
    report
}

/// What the installed catalog changed in the scripts of a new game.
#[cfg(native_stubs)]
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FollowedCatalog {
    pub(crate) unchanged: usize,
    /// Another class, or a class where the world names none.
    pub(crate) renamed: usize,
    /// The catalog object has no script any more.
    pub(crate) dropped: usize,
    /// The catalog cannot be read: the class of the world stays.
    pub(crate) unresolved: usize,
}

/// Gives the scripts of a new game the class of a refreshed catalog. Nothing
/// refers to them yet, so the class of the world never comes to life.
#[cfg(native_stubs)]
pub(crate) fn follow_catalog(
    placed: &mut super::new_world::NewWorldObjects,
    world: &Package,
    vfs: &Vfs,
    signatures: &InstalledSignatures,
) -> FollowedCatalog {
    let read = catalog_reader(world, vfs);
    let mut report = FollowedCatalog::default();
    let mut installed = HashMap::new();
    for script in placed.scripts.iter_mut().filter(|s| s.follows_catalog) {
        let object = &placed.objects[script.object];
        match signatures.visual_binding(object.catalog, object.visual, object.signatures) {
            VisualBinding::Stored => continue,
            VisualBinding::Unresolved => {
                report.unresolved += 1;
                continue;
            }
            VisualBinding::RefreshPrimary => {}
        }
        let Some(primary) = object.catalog else {
            report.unresolved += 1;
            continue;
        };
        let class = installed
            .entry((primary, object.preset))
            .or_insert_with(|| {
                refreshed_class(primary, object.preset, &read).unwrap_or(InstalledScript::Unknown)
            });
        let class = match class {
            InstalledScript::Named(class) => Some(class.as_str()),
            InstalledScript::Absent => None,
            InstalledScript::Unknown => {
                report.unresolved += 1;
                continue;
            }
        };
        if script.class.as_deref() == class {
            report.unchanged += 1;
        } else {
            script.class = class.map(Into::into);
            match class {
                Some(_) => report.renamed += 1,
                None => report.dropped += 1,
            }
        }
    }
    report
}

impl DeferredScriptChanges {
    fn record(&mut self, guid: u64, saved: Option<&str>, installed: Option<&str>) {
        match (saved, installed) {
            (Some(saved), Some(installed)) if saved == installed => self.unchanged += 1,
            (Some(saved), Some(installed)) => self.kept.push(KeptClass {
                guid,
                saved: saved.into(),
                catalog: installed.into(),
            }),
            _ => self.unresolved += 1,
        }
    }
}

/// Reads the catalog resources of the save or world, else those of the
/// installation.
pub(crate) fn catalog_reader<'a>(
    world: &'a Package,
    vfs: &'a Vfs,
) -> impl Fn(Tgi) -> Result<Option<Cow<'a, [u8]>>> {
    let saved: HashMap<_, _> = world
        .entries()
        .iter()
        .filter(|entry| matches!(entry.tgi.type_id, types::OBJD | types::OBJK | types::VPXY))
        .map(|entry| (entry.tgi, entry))
        .collect();
    move |key| {
        for key in crate::manager_key::candidates(key) {
            if let Some(entry) = saved.get(&key) {
                return Ok(Some(world.read(entry)?));
            }
            if let Some(resource) = vfs.get(&key) {
                return Ok(Some(vfs.read(&resource)?));
            }
        }
        Ok(None)
    }
}

fn refreshed_class<'a>(
    primary: Tgi,
    alternate: Option<Tgi>,
    read: impl Fn(Tgi) -> Result<Option<Cow<'a, [u8]>>>,
) -> Result<InstalledScript> {
    let Some(object_key) = refreshed_object_key(primary, alternate, read)? else {
        return Ok(InstalledScript::Unknown);
    };
    let class = objd::parse_objk_script_class(&object_key)?.filter(|name| !name.is_empty());
    Ok(match class {
        Some(name) => InstalledScript::Named(name.to_owned()),
        None if !objd::objk_has_component(&object_key, SCRIPT_COMPONENT)? => {
            InstalledScript::Absent
        }
        None => InstalledScript::Unknown,
    })
}

/// The OBJK a refreshed object takes its catalog properties from: that of the
/// primary key, or of the alternate one when the primary does not open.
pub(super) fn refreshed_object_key<'a>(
    primary: Tgi,
    alternate: Option<Tgi>,
    read: impl Fn(Tgi) -> Result<Option<Cow<'a, [u8]>>>,
) -> Result<Option<Cow<'a, [u8]>>> {
    for key in std::iter::once(primary).chain(alternate) {
        if !matches!(key.type_id, types::OBJD | types::OBJK) {
            return Ok(None);
        }
        let Some(bytes) = read(key)? else {
            continue;
        };
        if key.type_id == types::OBJK {
            return Ok(Some(bytes));
        }
        return match objd::model_link(&bytes)?.filter(|key| key.type_id == types::OBJK) {
            Some(key) => read(key),
            None => Ok(None),
        };
    }
    Ok(None)
}
