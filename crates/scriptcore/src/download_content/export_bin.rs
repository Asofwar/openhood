//! The export bin contains package metadata, keyed by the original filename
//! including its extension. The managed bin splits the native list on SUB.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::{LazyLock, PoisonError, RwLock};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use oh_dbpf::Package;

use super::package_info::{self, PackageInfo};
use crate::resources::{task_string, PRODUCT_PACKS};

const SEPARATOR: u16 = 0x1a;
const INSTALLED_LIBRARY: &str = "GameData/Shared/NonPackaged/Library";

struct Source {
    path: PathBuf,
    product: Option<u32>,
}

struct Entry {
    product: u32,
    info: PackageInfo,
}

fn configured(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

fn libraries(game: Option<&Path>, profile: Option<&Path>) -> Vec<Source> {
    let mut sources = Vec::new();
    if let Some(user) = profile {
        sources.push(Source {
            path: user.join("Library"),
            product: None,
        });
    }
    if let Some(game) = game {
        for (index, pack) in PRODUCT_PACKS.iter().enumerate().rev() {
            sources.push(Source {
                path: game.join(pack).join(INSTALLED_LIBRARY),
                product: Some(index as u32 + 2),
            });
        }
        sources.push(Source {
            path: game.join(INSTALLED_LIBRARY),
            product: Some(1),
        });
    }
    sources
}

fn open(path: &Path, name: Vec<u16>, product: Option<u32>) -> Result<Entry> {
    let package = Package::open(path)?;
    let modified = path.metadata()?.modified()?;
    let seconds = match modified.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs(),
        Err(before) => 0u64.wrapping_sub(before.duration().as_secs()),
    };
    Ok(Entry {
        product: product.unwrap_or(0),
        info: package_info::read(&package, name, seconds, product)?,
    })
}

fn enumerate(sources: &[Source]) -> Vec<Entry> {
    // Discovery inserts by the exact filename. Opening the bytes, however,
    // always searches the profile and then the installed roots in priority order.
    let mut paths: BTreeMap<Vec<u16>, (PathBuf, Option<u32>)> = BTreeMap::new();
    for source in sources {
        let Ok(files) = std::fs::read_dir(&source.path) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("package"))
                || !file.file_type().is_ok_and(|ty| ty.is_file())
            {
                continue;
            }
            let name: Vec<_> = file.file_name().encode_wide().collect();
            paths
                .entry(name)
                .and_modify(|entry| entry.1 = source.product)
                .or_insert((path, source.product));
        }
    }
    let mut entries = Vec::with_capacity(paths.len());
    for (name, (path, product)) in paths {
        match open(&path, name, product) {
            Ok(entry) => entries.push(entry),
            Err(error) => eprintln!(
                "Cannot load export bin package {}: {error:#}",
                path.display()
            ),
        }
    }
    sort_entries(&mut entries);
    entries
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_unstable_by(|left, right| {
        right
            .product
            .cmp(&left.product)
            .then_with(|| right.info.name.cmp(&left.info.name))
    });
}

fn hidden_names(bytes: &[u8]) -> BTreeSet<Vec<u16>> {
    let text = if let Some(data) = bytes.strip_prefix(&[0xff, 0xfe]) {
        String::from_utf16_lossy(
            &data
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
    } else if let Some(data) = bytes.strip_prefix(&[0xfe, 0xff]) {
        String::from_utf16_lossy(
            &data
                .chunks_exact(2)
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
    } else {
        String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .into_owned()
    };
    let mut names = BTreeSet::new();
    let mut active = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line.eq_ignore_ascii_case("[HiddenPackages]");
        } else if active && !line.starts_with([';', '#']) {
            if let Some((name, _)) = line.split_once('=') {
                let name = name.trim();
                if !name.is_empty() {
                    names.insert(name.encode_utf16().collect());
                }
            }
        }
    }
    names
}

static HIDDEN: LazyLock<BTreeSet<Vec<u16>>> = LazyLock::new(|| {
    configured("OPENHOOD_USER_DIR")
        .and_then(|p| std::fs::read(p.join("HiddenPackages.ini")).ok())
        .map_or_else(BTreeSet::new, |bytes| hidden_names(&bytes))
});

fn installed() -> Vec<Entry> {
    enumerate(&libraries(
        configured("OPENHOOD_GAME_DIR").as_deref(),
        configured("OPENHOOD_USER_DIR").as_deref(),
    ))
}

static ENTRIES: LazyLock<RwLock<Vec<Entry>>> = LazyLock::new(|| RwLock::new(installed()));

pub(crate) fn has_hidden() -> bool {
    !HIDDEN.is_empty()
}

pub(crate) fn refresh() {
    let replacement = installed();
    *ENTRIES.write().unwrap_or_else(PoisonError::into_inner) = replacement;
}

fn descriptions(entries: &[Entry], hidden: &BTreeSet<Vec<u16>>) -> Vec<u16> {
    let mut text = Vec::new();
    for item in entries {
        if hidden.contains(&item.info.name) {
            continue;
        }
        if !text.is_empty() {
            text.push(SEPARATOR);
        }
        item.info.append_to(&mut text);
    }
    text
}

fn lookup(entries: &[Entry], name: &OsStr) -> Vec<u16> {
    let mut text = Vec::new();
    if let Some(found) = entries
        .iter()
        .find(|e| name.encode_wide().eq(e.info.name.iter().copied()))
    {
        found.info.append_to(&mut text);
    }
    text
}

fn result(units: &[u16]) -> *mut c_void {
    if units.is_empty() {
        return null_mut();
    }
    task_string(units, 0u16).map_or(null_mut(), |p| p.cast())
}

pub(crate) fn list() -> *mut c_void {
    let entries = ENTRIES.read().unwrap_or_else(PoisonError::into_inner);
    result(&descriptions(&entries, &HIDDEN))
}

pub(crate) fn info(name: Option<OsString>) -> *mut c_void {
    let Some(name) = name else { return null_mut() };
    let entries = ENTRIES.read().unwrap_or_else(PoisonError::into_inner);
    result(&lookup(&entries, &name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }
    fn row(name: &str, product: u32) -> Entry {
        Entry {
            product,
            info: PackageInfo {
                name: units(name),
                modified_date: 0x1234,
                download_type: 0,
                lot: units("lot"),
                household: units("family"),
            },
        }
    }

    #[test]
    fn bin_keeps_raw_names_and_orders_products_then_utf16_descending() {
        let mut entries = [
            row("z.package", 1),
            row("A.package", 4),
            row("я.package", 1),
            row("a.package", 4),
            row("😀.package", 0),
        ];
        sort_entries(&mut entries);
        let data = descriptions(&entries, &BTreeSet::new());
        let names: Vec<_> = data
            .split(|&ch| ch == SEPARATOR)
            .map(|record| {
                String::from_utf16(record.split(|&ch| ch == 0x1d).next().unwrap()).unwrap()
            })
            .collect();
        assert_eq!(
            names,
            [
                "a.package",
                "A.package",
                "я.package",
                "z.package",
                "😀.package"
            ]
        );
        assert_eq!(data.iter().filter(|&&ch| ch == SEPARATOR).count(), 4);
    }

    #[test]
    fn hidden_names_are_exact_and_do_not_prevent_direct_lookup() {
        let ini = "[Else]\nb.package=1\n[HiddenPackages]\n;comment=1\n a.package = 0\nд.package=1\n[Other]\nx=1";
        let utf16: Vec<_> = std::iter::once(0xfeff)
            .chain(ini.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        let hidden = hidden_names(&utf16);
        assert_eq!(hidden, hidden_names(ini.as_bytes()));
        assert_eq!(
            hidden,
            BTreeSet::from([units("a.package"), units("д.package")])
        );
        let entries = [
            row("a.package", 2),
            row("A.package", 1),
            row("д.package", 0),
        ];
        let all_visible = descriptions(&entries, &hidden);
        assert_eq!(all_visible, lookup(&entries, OsStr::new("A.package")));
        assert!(!lookup(&entries, OsStr::new("a.package")).is_empty());
        assert!(lookup(&entries, OsStr::new("Д.package")).is_empty());
        assert!(descriptions(&entries[..1], &hidden).is_empty());
        assert!(result(&[]).is_null());
    }

    #[test]
    fn product_ordinals_do_not_collapse_when_a_pack_is_absent() {
        let sources = libraries(Some(Path::new("install")), Some(Path::new("profile")));
        assert_eq!(sources[0].path, Path::new("profile/Library"));
        assert_eq!(sources[0].product, None);
        assert_eq!(sources[1].product, Some(21));
        assert_eq!(sources.last().unwrap().product, Some(1));
        let ep2 = sources
            .iter()
            .find(|s| s.path.starts_with("install/EP2"))
            .unwrap();
        assert_eq!(ep2.product, Some(4));
    }

    #[test]
    #[ignore = "requires an installed game and Library files"]
    fn every_library_entry_round_trips_through_the_index() {
        let sources = libraries(
            configured("OPENHOOD_GAME_DIR").as_deref(),
            configured("OPENHOOD_USER_DIR").as_deref(),
        );
        let files: BTreeSet<_> = sources
            .iter()
            .filter_map(|s| std::fs::read_dir(&s.path).ok())
            .flatten()
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("package"))
                    && entry.path().is_file()
            })
            .map(|entry| entry.file_name())
            .collect();
        let entries = enumerate(&sources);
        assert!(!entries.is_empty());
        assert_eq!(entries.len(), files.len());
        let text = descriptions(&entries, &HIDDEN);
        let mut visible = 0;
        for record in text.split(|&c| c == SEPARATOR).filter(|r| !r.is_empty()) {
            use std::os::windows::ffi::OsStringExt;
            let name = OsString::from_wide(record.split(|&c| c == 0x1d).next().unwrap());
            assert!(files.contains(&name));
            assert_eq!(lookup(&entries, &name), record);
            visible += 1;
        }
        assert_eq!(
            entries
                .iter()
                .filter(|e| !HIDDEN.contains(&e.info.name))
                .count(),
            visible
        );
        eprintln!(
            "Export bin {} packages, {} lots, {} households, {} visible",
            entries.len(),
            entries.iter().filter(|e| !e.info.lot.is_empty()).count(),
            entries
                .iter()
                .filter(|e| !e.info.household.is_empty())
                .count(),
            visible
        );
    }
}
