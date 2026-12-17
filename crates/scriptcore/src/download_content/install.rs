//! Launcher installs are scoped to the writable profile. Cache additions
//! keep the member DBPF intact and expose its keys through a live directory.
//! Neither a member name nor a manifest title becomes a filesystem path.
use super::{
    archive::{self, Manifest},
    disk, export_bin, launcher,
    packages::{self, Cached, Id, Registry, MANIFEST, REGISTRY},
    sim_storage, source,
};
use oh_dbpf::{Package, Tgi};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

const OK: u32 = 0x1000;
const ALREADY: u32 = 0x1002;
const CONTENT: &str = "InstalledContent";
const WORLDS: &str = "InstalledWorlds";
const SIM: u32 = 0x04f8_8964;
const WORLD: u32 = 0x06bc_1f92;
static SERIAL: Mutex<()> = Mutex::new(());
mod design;

fn target(kind: u32, id: Id) -> (&'static str, OsString) {
    let (folder, ext) = match kind {
        SIM => ("SavedSims", "sim"),
        0x0b3a_415e | 0x436f_ee4c => ("Library", "package"),
        WORLD => (WORLDS, "world"),
        _ => (CONTENT, "package"),
    };
    (
        folder,
        format!("0x{:016x}{:016x}.{ext}", id[1], id[0]).into(),
    )
}

fn metadata(pkg: &Package) -> Option<Manifest> {
    let row = pkg.entries().iter().find(|r| r.tgi == MANIFEST)?;
    archive::describe(&pkg.read(row).ok()?)
}
fn remember(data: &mut Registry, path: PathBuf, pkg: &Package, m: Manifest) {
    let id = m.id;
    let mut keys = Vec::new();
    for k in pkg
        .entries()
        .iter()
        .filter(|e| e.has_stream() && e.tgi != MANIFEST)
        .map(|e| e.tgi)
    {
        keys.push((k, k));
        data.overlay.entry(k).or_default().push(id);
    }
    data.paths.insert(id, (path, m.version));
    data.active.insert(
        id,
        Cached {
            name: m.title,
            enabled: true,
            kind: m.kind,
            keys,
            dependencies: m.dependencies,
        },
    );
}

pub(super) fn mount(data: &mut Registry) {
    let Some(root) = source::overlay() else {
        return;
    };
    for folder in [CONTENT, WORLDS] {
        let Ok(files) = std::fs::read_dir(root.join(folder)) else {
            continue;
        };
        for item in files
            .flatten()
            .filter(|f| f.file_type().is_ok_and(|ty| ty.is_file()))
        {
            let path = item.path();
            let Ok(pkg) = Package::open(&path) else {
                continue;
            };
            let Some(m) = metadata(&pkg) else {
                continue;
            };
            if !m.paid
                && target(m.kind, m.id) == (folder, item.file_name())
                && !disk::removed(folder, &item.file_name())
            {
                remember(data, path, &pkg, m);
            }
        }
    }
    if let Ok(files) = std::fs::read_dir(root.join("removed").join(CONTENT)) {
        for item in files
            .flatten()
            .filter(|f| f.file_type().is_ok_and(|ty| ty.is_file()))
        {
            let Some(id) = item.path().file_stem().and_then(|s| {
                packages::parse_id(&s.to_string_lossy().encode_utf16().collect::<Vec<_>>())
            }) else {
                continue;
            };
            if !data.paths.contains_key(&id) {
                data.active.remove(&id);
                data.pending.remove(&id);
            }
        }
    }
}

fn path(key: &Tgi) -> Option<PathBuf> {
    let r = REGISTRY.read().ok()?;
    let id = r
        .overlay
        .get(key)?
        .iter()
        .rev()
        .find(|id| r.active.get(*id).is_some_and(|m| m.enabled))?;
    Some(r.paths.get(id)?.0.clone())
}

pub(crate) fn resource(key: Tgi) -> Option<Vec<u8>> {
    packages::from_package(&path(&key)?, key, |v| Some(v.to_vec()))
}
pub(crate) fn contains(key: &Tgi) -> bool {
    path(key).is_some()
}

struct Item<'a> {
    bytes: &'a [u8],
    pkg: Package,
    meta: Manifest,
}
impl<'a> Item<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self, u32> {
        let pkg = Package::from_slice(bytes).map_err(|_| 7u32)?;
        let meta = metadata(&pkg).ok_or(10u32)?;
        if meta.paid {
            return Err(7);
        }
        if meta.id == [0, 0] {
            return Err(10);
        }
        if pkg
            .entries()
            .iter()
            .filter(|e| e.has_stream())
            .any(|entry| pkg.read(entry).is_err())
        {
            return Err(8);
        }
        Ok(Self { bytes, pkg, meta })
    }
}

fn add(
    item: Item<'_>,
    sims: &mut Vec<source::SimIndex>,
    designs: &mut Vec<design::Pending>,
) -> Result<(Id, u32), u32> {
    let Item { bytes, pkg, meta } = item;
    let id = meta.id;
    let (folder, name) = target(meta.kind, id);
    let mut registry = REGISTRY.write().map_err(|_| 1u32)?;
    if registry.active.contains_key(&id)
        || registry.imports.contains_key(&id)
        || sims.iter().any(|r| r.package == id)
    {
        return Ok((id, ALREADY));
    }
    if disk::file(folder, &name).is_some() {
        return Err(8);
    }
    if let Some(design) = design::Pending::read(&pkg, &meta)? {
        designs.push(design);
    }
    let sim = if meta.kind == SIM {
        Some(
            pkg.entries()
                .iter()
                .find(|e| e.tgi.type_id == oh_formats::types::SIME && e.has_stream())
                .ok_or(8u32)?
                .tgi,
        )
    } else {
        None
    };
    let path = source::overlay().ok_or(1u32)?.join(folder).join(&name);
    disk::write(folder, &name, bytes).map_err(|_| 8u32)?;
    if let Some(key) = sim {
        sims.push(source::SimIndex {
            local: key,
            package: id,
            category: 1,
            original: Some(key),
            name: meta.title,
            flags: 0,
        });
        source::invalidate_sims();
    } else if folder == "Library" {
        registry.imports.insert(id, (path, meta.title));
    } else {
        remember(&mut registry, path, &pkg, meta);
    }
    Ok((id, OK))
}

fn forget(registry: &mut Registry, id: Id) {
    registry.paths.remove(&id);
    registry.active.remove(&id);
    registry.pending.remove(&id);
    registry.imports.remove(&id);
    registry.overlay.retain(|_, owners| {
        owners.retain(|v| *v != id);
        !owners.is_empty()
    });
}

fn rollback(ids: &[(Id, u32)]) {
    let mut registry = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    for &(id, kind) in ids.iter().rev() {
        let (folder, name) = target(kind, id);
        if disk::remove(folder, &name) {
            forget(&mut registry, id);
        }
    }
    source::invalidate_sims();
}

fn open(path: &Path) -> Result<u32, u32> {
    if !path.is_file() {
        return Err(5);
    }
    let raw = std::fs::read(path).map_err(|_| 6u32)?;
    let parts = if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("Sims3Pack"))
    {
        archive::archived(&raw).ok_or(0u32)?
    } else {
        vec![raw.as_slice()]
    };
    let items = parts
        .into_iter()
        .map(Item::read)
        .collect::<Result<Vec<_>, _>>()?;
    let _guard = SERIAL.lock().map_err(|_| 1u32)?;
    let _sim_guard = sim_storage::EDIT.lock().map_err(|_| 1u32)?;
    let mut sims = source::sim_index().unwrap_or_default();
    let count = sims.len();
    let mut committed = Vec::new();
    let mut designs = Vec::new();
    let mut status = OK;
    let mut collections = false;
    for item in items {
        let kind = item.meta.kind;
        let contains_collection = item
            .pkg
            .entries()
            .iter()
            .any(|e| e.has_stream() && e.tgi.type_id == super::collections::COLLECTION);
        match add(item, &mut sims, &mut designs) {
            Ok((id, result)) => {
                if result == OK {
                    collections |= contains_collection;
                    committed.push((id, kind));
                }
                status = result;
            }
            Err(error) => {
                rollback(&committed);
                return Err(error);
            }
        }
    }
    let inserted = match design::Insertions::apply(designs) {
        Ok(inserted) => inserted,
        Err(error) => {
            rollback(&committed);
            return Err(error);
        }
    };
    if sims.len() != count && sim_storage::write_index(&sims).is_none() {
        rollback(&committed);
        return Err(8);
    }
    inserted.commit();
    if committed
        .iter()
        .any(|(_, kind)| matches!(*kind, 0x0b3a_415e | 0x436f_ee4c))
    {
        export_bin::refresh();
    }
    if collections {
        super::collections::packages_changed();
    }
    Ok(status)
}
pub(crate) fn install(file: Option<OsString>) -> u32 {
    let Some(file) = file else {
        return 1;
    };
    open(Path::new(&file)).unwrap_or_else(|code| code)
}

fn remove(id: Id) -> Option<u32> {
    let _guard = SERIAL.lock().ok()?;
    if let Some(sim) = source::sim_index()
        .into_iter()
        .flatten()
        .find(|s| s.package == id)
    {
        return Some(
            if sim_storage::delete(crate::resources::managed_key_bytes(Some(sim.local))) != 0 {
                OK
            } else {
                0
            },
        );
    }
    let mut registry = REGISTRY.write().ok()?;
    if let Some((file, _)) = registry.imports.get(&id) {
        if !disk::remove("Library", file.file_name()?) {
            return Some(0);
        }
        forget(&mut registry, id);
        drop(registry);
        export_bin::refresh();
        return Some(OK);
    }
    let Some(meta) = registry
        .active
        .get(&id)
        .or_else(|| registry.pending.get(&id))
    else {
        return Some(9);
    };
    if registry
        .active
        .iter()
        .any(|(owner, c)| *owner != id && c.dependencies.contains(&id))
    {
        return Some(11);
    }
    let (folder, name) = target(meta.kind, id);
    let removal = if meta.kind == super::publish::design::PRESET {
        match design::Removal::prepare(&registry, id) {
            Ok(removal) => removal,
            Err(()) => return Some(0),
        }
    } else {
        None
    };
    let collections = meta
        .keys
        .iter()
        .any(|(key, _)| key.type_id == super::collections::COLLECTION);
    if registry.paths.contains_key(&id) {
        if !disk::remove(folder, &name) {
            return Some(0);
        }
    } else if disk::hide(CONTENT, &name).is_err() {
        return Some(0);
    }
    if let Some(row) = &removal {
        if !row.apply() {
            let _ = disk::write(folder, &name, &row.archive);
            return Some(0);
        }
    }
    forget(&mut registry, id);
    drop(registry);
    if removal.is_some() {
        crate::design_presets::reset_thumbnails();
    }
    if collections {
        super::collections::packages_changed();
    }
    Some(OK)
}

pub(crate) fn uninstall(raw: Option<Vec<u16>>) -> u32 {
    let Some(units) = raw else {
        return 1;
    };
    let result = packages::parse_id(&units).and_then(remove).unwrap_or(9);
    crate::online::dispatch(
        "launcher.uninstall",
        serde_json::json!([String::from_utf16_lossy(&units), result >= OK]),
    );
    result
}

pub(crate) fn load_challenges() {
    let mut files = BTreeMap::new();
    let folder = launcher::option("CustomContent", "ImportsFolderName")
        .unwrap_or_else(|| "Downloads".to_owned());
    if !disk::valid(OsStr::new(&folder)) {
        return;
    }
    for root in source::directories(&folder) {
        let Ok(items) = std::fs::read_dir(root) else {
            continue;
        };
        for item in items
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        {
            let name = item.file_name().to_ascii_lowercase();
            let text = name.to_string_lossy();
            if text.starts_with("dynamicchallenge_") && text.ends_with(".sims3pack") {
                files.entry(name).or_insert_with(|| item.path());
            }
        }
    }
    let mut installed = false;
    for path in files.values() {
        installed |= open(path) == Ok(OK);
    }
    if installed {
        crate::online::dispatch("challenges.installed", serde_json::json!([]));
    }
}
