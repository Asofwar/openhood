use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use oh_assets::preset_audit::{self, Issue};
use oh_dbpf::{Package, Tgi};
use oh_formats::{casp, character_materials, types};
use oh_vfs::{GameInstall, Vfs};

#[derive(Default)]
struct References {
    missing: BTreeMap<Tgi, BTreeSet<Tgi>>,
    base_presets: BTreeSet<Tgi>,
    roots: usize,
    full: usize,
    parse_errors: BTreeMap<u32, usize>,
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn installed_dependency_sources_explain_missing_preset_keys() -> Result<()> {
    let root = path_from_env("OPENHOOD_GAME_DIR")?;
    let profile = path_from_env("OPENHOOD_USER_DIR")?;
    let base = GameInstall::discover(&root)?;
    let configured = GameInstall::discover_with_user_content(&root, Some(&profile))?;
    println!("configured {} sources", configured.sources().len());
    let stock_files = inventory(&root)?;
    let profile_files = inventory(&profile)?;
    let selected: BTreeSet<_> = configured
        .sources()
        .iter()
        .map(|s| s.path().to_owned())
        .collect();
    let mut unavailable = BTreeMap::new();
    let readable: Vec<_> = configured
        .sources()
        .iter()
        .filter(|source| {
            let path = source.path();
            !path.starts_with(&profile) || {
                open_with_count(
                    path,
                    &profile,
                    profile_files.get(path).copied().unwrap_or_default(),
                    &mut unavailable,
                )
                .is_some()
            }
        })
        .cloned()
        .collect();
    println!("selected base/expansion packages: {}; selected profile packages: {}; readable profile packages: {}; unreadable indexed candidates: {unavailable:?}",
        base.sources().len(), configured.sources().len() - base.sources().len(), readable.len() - base.sources().len());
    let stock = Vfs::new(base.sources().to_vec())?;
    let profile_vfs = Vfs::new(readable)?;
    let stock_presets = presets(&stock);
    let mounted_presets = presets(&profile_vfs);
    let stock_textures = cas_textures(&stock)?;
    let mounted_textures = cas_textures(&profile_vfs)?;
    show(
        "SIME",
        &stock_presets,
        &mounted_presets,
        &profile_vfs,
        &BTreeMap::new(),
    );
    show(
        "CASP/TXTC",
        &stock_textures,
        &mounted_textures,
        &profile_vfs,
        &BTreeMap::new(),
    );
    let missing: BTreeSet<_> = mounted_presets
        .missing
        .keys()
        .chain(mounted_textures.missing.keys())
        .copied()
        .collect();
    let candidates = omitted_providers(
        &[(&root, &stock_files), (&profile, &profile_files)],
        &selected,
        &missing,
    );
    if !candidates.is_empty() {
        show(
            "SIME",
            &stock_presets,
            &mounted_presets,
            &profile_vfs,
            &candidates,
        );
        show(
            "CASP/TXTC",
            &stock_textures,
            &mounted_textures,
            &profile_vfs,
            &candidates,
        );
    }
    assert!(stock_presets.roots > 0 && stock_textures.roots > 0);
    Ok(())
}

fn presets(vfs: &Vfs) -> References {
    let mut result = References::default();
    for report in preset_audit::presets(vfs).take_while(|report| report.key.type_id == types::SIME)
    {
        result.roots += 1;
        result.full += usize::from(report.is_complete());
        let base = vfs
            .get(&report.key)
            .and_then(|entry| vfs.source(&entry))
            .is_some_and(|(_, label)| label == "Base game");
        for problem in report.problems {
            if problem.issue == Issue::Missing {
                result
                    .missing
                    .entry(problem.key)
                    .or_default()
                    .extend(problem.referrers);
                if base {
                    result.base_presets.insert(problem.key);
                }
            } else {
                *result.parse_errors.entry(problem.key.type_id).or_default() += 1;
            }
        }
    }
    result
}

fn cas_textures(vfs: &Vfs) -> Result<References> {
    let mut result = References::default();
    let mut pending = BTreeSet::new();
    for entry in vfs.iter_type(types::CASP) {
        if vfs.is_removed(&entry)? {
            continue;
        }
        result.roots += 1;
        let bytes = vfs.read(&entry)?;
        let Ok(part) = casp::parse(&bytes) else {
            *result.parse_errors.entry(types::CASP).or_default() += 1;
            continue;
        };
        let links = part
            .links
            .into_iter()
            .filter(|link| {
                matches!(
                    link.role,
                    casp::Role::Diffuse
                        | casp::Role::Specular
                        | casp::Role::SecondaryDiffuse
                        | casp::Role::SecondarySpecular
                )
            })
            .filter_map(|link| link.target);
        register(vfs, links, entry.tgi(), &mut result.missing, &mut pending);
    }
    let mut seen = BTreeSet::new();
    while let Some(key) = pending.pop_first() {
        if !seen.insert(key) {
            continue;
        }
        let entry = vfs.get(&key).context("queued TXTC missing")?;
        let bytes = vfs.read(&entry)?;
        match character_materials::parse_recipe(&bytes) {
            Ok(recipe) => {
                let mut links = BTreeSet::new();
                inputs(&recipe, &BTreeSet::new(), &mut links);
                register(vfs, links, key, &mut result.missing, &mut pending);
            }
            Err(character_materials::Error::Placeholder) => {}
            Err(_) => *result.parse_errors.entry(types::TXTC).or_default() += 1,
        }
    }
    Ok(result)
}

fn register(
    vfs: &Vfs,
    keys: impl IntoIterator<Item = Tgi>,
    owner: Tgi,
    missing: &mut BTreeMap<Tgi, BTreeSet<Tgi>>,
    pending: &mut BTreeSet<Tgi>,
) {
    for key in keys {
        if vfs.get(&key).is_none() {
            missing.entry(key).or_default().insert(owner);
        } else if key.type_id == types::TXTC {
            pending.insert(key);
        }
    }
}

fn inputs(recipe: &character_materials::Recipe, parent: &BTreeSet<Tgi>, out: &mut BTreeSet<Tgi>) {
    let mut embedded = parent.clone();
    embedded.extend(recipe.embedded.iter().filter_map(|entry| entry.key));
    out.extend(
        recipe
            .steps
            .iter()
            .flat_map(|step| step.references.iter().filter_map(|r| r.key))
            .filter(|key| !embedded.contains(key)),
    );
    for entry in &recipe.embedded {
        inputs(&entry.recipe, &embedded, out);
    }
}

fn omitted_providers(
    roots: &[(&Path, &BTreeMap<PathBuf, bool>)],
    selected: &BTreeSet<PathBuf>,
    missing: &BTreeSet<Tgi>,
) -> BTreeMap<Tgi, BTreeSet<String>> {
    let mut exact = BTreeMap::<_, BTreeSet<_>>::new();
    let mut inventory = BTreeMap::new();
    let mut unreadable = BTreeMap::new();
    let mut opened = BTreeMap::new();
    for &(root, files) in roots {
        let mut omitted = 0usize;
        let mut selected_count = 0usize;
        for (path, &offline) in files {
            if selected.contains(path) {
                selected_count += 1;
                continue;
            }
            omitted += 1;
            let package_group = group(path, root);
            *inventory.entry(package_group.clone()).or_insert(0usize) += 1;
            if let Some(package) = open_with_count(path, root, offline, &mut unreadable) {
                *opened.entry(package_group.clone()).or_insert(0usize) += 1;
                for entry in package.entries() {
                    if missing.contains(&entry.tgi) {
                        exact
                            .entry(entry.tgi)
                            .or_default()
                            .insert(package_group.clone());
                    }
                }
            }
        }
        println!("filesystem matching VFS extensions: {root:?}: selected {selected_count}, omitted {omitted}");
    }
    println!(
        "omitted by directory: {inventory:?}; readable: {opened:?}; unreadable: {unreadable:?}"
    );
    exact
}

fn show(
    name: &str,
    before: &References,
    after: &References,
    vfs: &Vfs,
    omitted: &BTreeMap<Tgi, BTreeSet<String>>,
) {
    let restored: BTreeSet<_> = before
        .missing
        .keys()
        .copied()
        .filter(|key| vfs.get(key).is_some())
        .collect();
    let groups: BTreeSet<_> = after.missing.keys().map(|key| key.type_id).collect();
    let mut alternatives = BTreeSet::new();
    for kind in groups {
        let instances: BTreeSet<_> = after
            .missing
            .keys()
            .filter(|key| key.type_id == kind)
            .map(|key| key.instance)
            .collect();
        alternatives.extend(
            vfs.iter_type(kind)
                .filter(|entry| instances.contains(&entry.tgi().instance))
                .map(|entry| (kind, entry.tgi().instance)),
        );
    }
    let wrong_group: BTreeSet<_> = after
        .missing
        .keys()
        .copied()
        .filter(|key| alternatives.contains(&(key.type_id, key.instance)))
        .collect();
    let mut providers = BTreeMap::<_, BTreeSet<_>>::new();
    let mut origins = BTreeMap::<_, BTreeSet<_>>::new();
    let mut reasons = BTreeMap::<_, BTreeSet<_>>::new();
    for (&key, owners) in &after.missing {
        if let Some(found) = omitted.get(&key) {
            for provider in found {
                providers.entry(provider).or_default().insert(key);
            }
        }
        let evidence = match (omitted.contains_key(&key), wrong_group.contains(&key)) {
            (true, _) => "exact omitted package",
            (false, true) => "same type/instance, different group",
            _ => "no readable provider",
        };
        reasons.entry(evidence).or_default().insert(key);
        for owner in owners {
            if let Some((path, label)) = vfs.get(owner).and_then(|entry| vfs.source(&entry)) {
                origins
                    .entry((label, path.file_name().unwrap_or_default(), owner.type_id))
                    .or_default()
                    .insert(key);
            }
        }
    }
    println!("{name} roots/full: {}/{} -> {}/{}; unresolved: {} -> {}; base SIME affected keys: {} -> {}; decode/read errors: {:?} -> {:?}",
        before.roots, before.full, after.roots, after.full,
        before.missing.len(), after.missing.len(), before.base_presets.len(), after.base_presets.len(),
        before.parse_errors, after.parse_errors);
    println!(
        "{name} restored by mounting readable user content: {:08X?}",
        by_type(restored.iter())
    );
    for (reason, keys) in reasons {
        println!("{name} {reason}: {:08X?}", by_type(keys.iter()));
    }
    for (provider, keys) in providers {
        println!(
            "{name} omitted provider {provider}: {:08X?}",
            by_type(keys.iter())
        );
    }
    for ((label, package, owner), keys) in origins {
        println!(
            "{name} references from {label} {package:?} {owner:08X}: {:08X?}",
            by_type(keys.iter())
        );
    }
}

fn by_type<'a>(keys: impl IntoIterator<Item = &'a Tgi>) -> BTreeMap<u32, usize> {
    let mut result = BTreeMap::new();
    for key in keys {
        *result.entry(key.type_id).or_default() += 1;
    }
    result
}

fn group(path: &Path, root: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    if relative.components().count() == 1 {
        return relative.display().to_string();
    }
    relative.components().next().map_or_else(String::new, |c| {
        c.as_os_str().to_string_lossy().into_owned()
    })
}

fn inventory(root: &Path) -> Result<BTreeMap<PathBuf, bool>> {
    let mut files = BTreeMap::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let ty = entry.file_type()?;
            if ty.is_dir() {
                dirs.push(entry.path());
            } else if ty.is_file() {
                let path = entry.path();
                if path.extension().is_some_and(|ext| {
                    ["package", "dbc", "world"]
                        .iter()
                        .any(|wanted| ext.eq_ignore_ascii_case(wanted))
                }) {
                    files.insert(path, offline(&entry)?);
                }
            }
        }
    }
    Ok(files)
}

fn offline(entry: &fs::DirEntry) -> std::io::Result<bool> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        Ok(entry.metadata()?.file_attributes()
            & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        Ok(false)
    }
}

fn open_with_count(
    path: &Path,
    root: &Path,
    offline: bool,
    errors: &mut BTreeMap<(String, String), usize>,
) -> Option<Package> {
    if offline {
        *errors
            .entry((group(path, root), "offline file".into()))
            .or_default() += 1;
        return None;
    }
    match Package::open(path) {
        Ok(package) => Some(package),
        Err(error) => {
            let io =
                std::error::Error::source(&error).and_then(|e| e.downcast_ref::<std::io::Error>());
            let reason = io
                .and_then(std::io::Error::raw_os_error)
                .map_or_else(|| error.to_string(), |code| format!("OS error {code}"));
            *errors.entry((group(path, root), reason)).or_default() += 1;
            None
        }
    }
}

fn path_from_env(name: &str) -> Result<PathBuf> {
    let path = std::env::var_os(name).with_context(|| format!("set {name}"))?;
    Ok(PathBuf::from(path).canonicalize()?)
}
