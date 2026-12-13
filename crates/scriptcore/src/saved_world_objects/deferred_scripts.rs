//! Detect catalog class replacements that can enqueue a startup ScriptProxy.

use std::borrow::Cow;
use std::collections::{hash_map::Entry, HashMap};

use anyhow::Result;
use oh_dbpf::{Package, Tgi};
use oh_formats::{objd, save_objects::SavedObjects, types};
use oh_vfs::Vfs;

use super::{
    resource_substitutions::{installed_catalog_key, InstalledSignatures, VisualBinding},
    SavedWorldObject,
};

const SCRIPT_COMPONENT: u32 = 0x2317_7498;

enum InstalledScript {
    Absent,
    Named(String),
    Unknown,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DeferredScriptChanges {
    pub(crate) unchanged: usize,
    pub(crate) without_script: usize,
    pub(crate) deferred: Vec<u64>,
    pub(crate) unresolved: usize,
}

impl DeferredScriptChanges {
    pub(crate) fn confirmed_deferred(&self) -> Option<i32> {
        if self.unresolved != 0 {
            return None;
        }
        i32::try_from(self.deferred.len()).ok()
    }
}

/// Identifies Script v6 catalog refreshes that defer creation of a replacement proxy.
pub(crate) fn inspect(
    objects: &[SavedWorldObject],
    graph: &SavedObjects<'_>,
    world: &Package,
    vfs: &Vfs,
    signatures: &InstalledSignatures,
) -> DeferredScriptChanges {
    let classes = graph.classes().collect::<Vec<_>>();
    let saved_resources: HashMap<_, _> = world
        .entries()
        .iter()
        .filter(|entry| matches!(entry.tgi.type_id, types::OBJD | types::OBJK))
        .map(|entry| (entry.tgi, entry))
        .collect();
    let read = |key| {
        for key in installed_catalog_key(key) {
            if let Some(entry) = saved_resources.get(&key) {
                return Ok(Some(world.read(entry)?));
            }
            if let Some(resource) = vfs.get(&key) {
                return Ok(Some(vfs.read(&resource)?));
            }
        }
        Ok(None)
    };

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
                refreshed_class(primary, object.preset, read).unwrap_or(InstalledScript::Unknown),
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

impl DeferredScriptChanges {
    fn record(&mut self, guid: u64, saved: Option<&str>, installed: Option<&str>) {
        match (saved, installed) {
            (Some(saved), Some(installed)) if saved == installed => self.unchanged += 1,
            (Some(_), Some(_)) => self.deferred.push(guid),
            _ => self.unresolved += 1,
        }
    }
}

fn refreshed_class<'a>(
    primary: Tgi,
    alternate: Option<Tgi>,
    read: impl Fn(Tgi) -> Result<Option<Cow<'a, [u8]>>>,
) -> Result<InstalledScript> {
    for key in std::iter::once(primary).chain(alternate) {
        if !matches!(key.type_id, types::OBJD | types::OBJK) {
            return Ok(InstalledScript::Unknown);
        }
        let Some(bytes) = read(key)? else {
            continue;
        };
        let object_key = if key.type_id == types::OBJD {
            let Some(key) = objd::model_link(&bytes)?.filter(|key| key.type_id == types::OBJK)
            else {
                return Ok(InstalledScript::Unknown);
            };
            let Some(bytes) = read(key)? else {
                return Ok(InstalledScript::Unknown);
            };
            bytes
        } else {
            bytes
        };
        let class = objd::parse_objk_script_class(&object_key)?.filter(|name| !name.is_empty());
        return Ok(match class {
            Some(name) => InstalledScript::Named(name.to_owned()),
            None if !objd::objk_has_component(&object_key, SCRIPT_COMPONENT)? => {
                InstalledScript::Absent
            }
            None => InstalledScript::Unknown,
        });
    }
    Ok(InstalledScript::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_class_needs_a_deferred_creation_and_missing_class_keeps_source_unknown() {
        let mut report = DeferredScriptChanges::default();
        report.record(1, Some("Fixture.Saved"), Some("Fixture.Saved"));
        report.record(2, Some("Fixture.Saved"), Some("Fixture.Replacement"));
        assert_eq!(report.unchanged, 1);
        assert_eq!(report.deferred, [2]);
        assert_eq!(report.confirmed_deferred(), Some(1));
        report.record(3, Some("Fixture.Saved"), None);
        assert_eq!(report.unresolved, 1);
        assert_eq!(report.confirmed_deferred(), None);
    }
}
