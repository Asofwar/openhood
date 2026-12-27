//! Synchronous filename snapshots for SimIFace.WorldFileSearch.

use std::{
    env,
    ffi::{c_void, OsStr, OsString},
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};

use anyhow::{Context, Result};

use crate::{
    download_content::packages::has_manifest,
    resources::{task_string, PRODUCT_PACKS},
};

const WORLD_DIR: &str = "GameData/Shared/NonPackaged/Worlds";
const ENTRY_LIMIT: usize = 0x10_0000;

static SEARCHES: LazyLock<Mutex<Searches>> = LazyLock::new(|| Mutex::new(Searches::default()));

#[derive(Default)]
struct Searches {
    active: crate::host_handles::Table<Search>,
}

struct Search {
    names: Vec<OsString>,
    saves: bool,
    cursor: usize,
}

impl Searches {
    fn insert(&mut self, search: Search) -> u32 {
        self.active.insert(search)
    }

    fn move_next(&mut self, handle: u32) -> bool {
        let Some(search) = self.active.get_mut(&handle) else {
            return false;
        };
        search.cursor = (search.cursor + 1).min(search.names.len() + 1);
        search.cursor <= search.names.len()
    }

    fn current(&self, handle: u32) -> Option<&OsStr> {
        let Some(search) = self.active.get(&handle) else {
            return Some(OsStr::new(""));
        };
        // The save enumerator returns a null pointer before its first step.
        if search.saves && search.cursor == 0 {
            return None;
        }
        Some(
            search
                .names
                .get(search.cursor.wrapping_sub(1))
                .map_or(OsStr::new(""), OsString::as_os_str),
        )
    }
}

fn append_names(
    names: &mut Vec<OsString>,
    directory: &Path,
    extension: &str,
    folders: bool,
) -> Result<()> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("enumerate {}", directory.display()))
        }
    };
    let start = names.len();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if Path::new(&name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
            && entry.file_type()?.is_dir() == folders
        {
            names.push(name);
            if names.len() - start == ENTRY_LIMIT {
                break;
            }
        }
    }
    Ok(())
}

/// `user` is the player's folder, or the folder of the player's saves when
/// `mode` asks for those.
fn scan(mode: u32, root: Option<&Path>, user: Option<&Path>) -> Result<Search> {
    let mut names = Vec::new();
    let saves = mode != 0;
    if saves {
        if let Some(directory) = user {
            append_names(&mut names, directory, "sims3", false)?;
            append_names(&mut names, directory, "sims3", true)?;
        }
    } else {
        let root = root.context("set OPENHOOD_GAME_DIR")?;
        append_names(&mut names, &root.join(WORLD_DIR), "world", false)?;
        for pack in PRODUCT_PACKS {
            append_names(&mut names, &root.join(pack).join(WORLD_DIR), "world", false)?;
        }
        if let Some(user) = user {
            let folder = user.join("InstalledWorlds");
            let installed = names.len();
            append_names(&mut names, &folder, "world", false)?;
            // The original knows a town of this folder by its manifest. One
            // without it is the copy of a town that is listed already.
            let mut index = 0;
            names.retain(|name| {
                index += 1;
                index <= installed || has_manifest(&folder.join(name))
            });
        }
    }
    Ok(Search {
        names,
        saves,
        cursor: 0,
    })
}

fn searches() -> MutexGuard<'static, Searches> {
    SEARCHES.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn create(mode: u32) -> u32 {
    let path = |key: &str| {
        env::var_os(key)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    let root = path("OPENHOOD_GAME_DIR");
    let user = if mode == 0 {
        path("OPENHOOD_USER_DIR")
    } else {
        crate::save_changes::player_saves(path)
    };
    match scan(mode, root.as_deref(), user.as_deref()) {
        Ok(mut search) => {
            if search.saves {
                crate::save_changes::merge(&mut search.names);
            }
            searches().insert(search)
        }
        Err(error) => {
            crate::saved_native_reader::record_unimplemented("GameUtils_CreateWorldFileSearchImpl");
            eprintln!("Cannot enumerate world files: {error:#}");
            0
        }
    }
}

/// The constructor finishes the search synchronously, including empty searches.
/// The native readiness check also returns true for unknown and released handles.
pub(crate) fn complete(_handle: u32) -> i8 {
    1
}

pub(crate) fn move_next(handle: u32) -> i8 {
    i8::from(searches().move_next(handle))
}

pub(crate) fn current(handle: u32) -> *mut c_void {
    let Some(units) = searches()
        .current(handle)
        .map(|name| name.encode_wide().collect::<Vec<_>>())
    else {
        return null_mut();
    };
    task_string(&units, 0).map_or(null_mut(), |buffer| buffer.cast())
}

pub(crate) fn free(handle: u32) {
    searches().active.remove(&handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path, name: &str) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        fs::write(dir.join(name), [])
    }

    #[test]
    fn worlds_keep_their_names_and_product_order_across_layers() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let user = root.join("user");
        let base = root.join(WORLD_DIR);
        file(&base, "Base.world")?;
        file(&base, "Base.world.bak")?;
        file(&base.join("Nested.world"), "Hidden.world")?;
        file(&root.join("EP10").join(WORLD_DIR), "Late.WORLD")?;
        file(&root.join("EP2").join(WORLD_DIR), "Base.world")?;
        file(&root.join("SP1").join(WORLD_DIR), "Pack.world")?;
        let store = user.join("InstalledWorlds");
        let town = |name: &str, type_id| -> Result<()> {
            let mut package = oh_dbpf::PackageWriter::new();
            let key = oh_dbpf::Tgi {
                type_id,
                group: 0,
                instance: 0,
            };
            package.add(key, b"<manifest/>", false)?;
            Ok(fs::write(store.join(name), package.finish()?)?)
        };
        file(&store, "Broken.world")?;
        town("Base.world", 0x0333_406c)?;
        town("Город 🌍.world", 0x73e9_3eeb)?;
        let worlds = scan(0, Some(root), Some(&user))?;
        assert_eq!(
            worlds.names,
            [
                "Base.world",
                "Pack.world",
                "Base.world",
                "Late.WORLD",
                "Город 🌍.world"
            ]
        );
        assert_eq!(scan(0, Some(root), None)?.names, worlds.names[..4]);
        Ok(())
    }

    #[test]
    fn searches_are_independent_snapshots_even_after_release() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let folder = root.join(WORLD_DIR);
        file(&folder, "Old.world")?;
        let mut searches = Searches::default();
        let first = searches.insert(scan(0, Some(root), None)?);
        assert_eq!(first >> 24, 0x40);
        fs::rename(folder.join("Old.world"), folder.join("New.world"))?;
        let next = searches.insert(scan(0, Some(root), None)?);
        assert_ne!(first, next);
        assert!(searches.move_next(first));
        assert_eq!(searches.current(first), Some(OsStr::new("Old.world")));
        assert_eq!(searches.current(next), Some(OsStr::new("")));
        assert!(searches.move_next(next));
        assert_eq!(searches.current(first), Some(OsStr::new("Old.world")));
        searches.active.remove(&first);
        for invalid in [0, first, next ^ 0x4000_0000] {
            assert_eq!(complete(invalid), 1);
            assert!(!searches.move_next(invalid));
            assert_eq!(searches.current(invalid), Some(OsStr::new("")));
        }
        assert_eq!(searches.current(next), Some(OsStr::new("New.world")));
        assert!(!searches.move_next(next));
        assert!(!searches.move_next(next));
        assert_eq!(searches.current(next), Some(OsStr::new("")));
        Ok(())
    }

    #[test]
    fn all_positive_selectors_yield_save_files_then_save_directories() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let saves = tmp.path().join("Saves");
        file(&saves, "Zeta.sims3")?;
        file(&saves.join("Alpha.SIMS3"), "Nested.sims3")?;
        fs::create_dir(saves.join("Alpha.SIMS3.backup"))?;
        let mut searches = Searches::default();
        for mode in [1, u32::MAX] {
            let handle = searches.insert(scan(mode, None, Some(&saves))?);
            assert_eq!(searches.current(handle), None);
            for name in ["Zeta.sims3", "Alpha.SIMS3"] {
                assert!(searches.move_next(handle));
                assert_eq!(searches.current(handle), Some(OsStr::new(name)));
            }
            assert!(!searches.move_next(handle));
            assert_eq!(searches.current(handle), Some(OsStr::new("")));
        }
        Ok(())
    }

    #[test]
    fn missing_folders_produce_valid_empty_cursors() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut searches = Searches::default();
        for mode in [0, 1] {
            let handle = searches.insert(scan(mode, Some(tmp.path()), None)?);
            assert_ne!(handle, 0);
            assert_eq!(complete(handle), 1);
            assert!(!searches.move_next(handle));
            assert_eq!(searches.current(handle), Some(OsStr::new("")));
        }
        assert!(scan(0, None, None).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed game in OPENHOOD_GAME_DIR"]
    fn finds_the_installed_worlds_without_opening_a_save() -> Result<()> {
        let root =
            PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?);
        let install = oh_vfs::GameInstall::discover(&root)?;
        let mut expected: Vec<_> = install
            .sources()
            .iter()
            .map(|source| source.path())
            .filter(|path| path.parent().is_some_and(|dir| dir.ends_with(WORLD_DIR)))
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("world"))
            })
            .map(|path| path.file_name().unwrap().to_owned())
            .collect();
        assert!(!expected.is_empty());
        let mut actual = scan(0, Some(&root), None)?.names;
        expected.sort();
        actual.sort();
        assert_eq!(actual, expected);
        Ok(())
    }
}
