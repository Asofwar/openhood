//! Mutations of the save namespace are published as one index update.
//! Original game files are read-only. A slot copy has its own directory
//! in scratch. Rename and deletion only change the visible name map.
use crate::{save_handles, save_slot::SAVE_OBJECTS_KEY, saved_world_objects};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{
    save_metadata::ActiveHousehold,
    save_objects::{self, household::read_active_household},
};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, Instant},
};

static SERIAL: Mutex<()> = Mutex::new(());

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Entry {
    name: String,
    revision: Option<u64>,
}

/// What a new save starts from.
#[derive(Clone, Copy)]
pub(crate) enum Origin<'a> {
    /// A copy of this one.
    Slot(&'a Path),
    /// Nothing. A killed process leaves no other files than these.
    New(&'a [&'a str]),
}

struct Slots {
    installed: Option<PathBuf>,
    root: PathBuf,
    entries: BTreeMap<String, Entry>,
}

pub(crate) fn component(name: &str) -> bool {
    crate::game_strings::valid(&name.encode_utf16().collect::<Vec<_>>())
        && !name.contains(['\0', '\n', '\r'])
        && !name.ends_with(['.', ' '])
}

fn kind(path: &Path) -> Result<Option<bool>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.file_attributes() & 0x400 == 0 && (meta.is_file() || meta.is_dir()),
                "unsafe save entry"
            );
            Ok(Some(meta.is_dir()))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn duplicate(source: &Path, target: &Path, depth: usize) -> Result<()> {
    ensure!(depth < 128, "excessive slot nesting");
    match kind(source)?.context("missing source")? {
        false => {
            let mut from = fs::File::open(source)?;
            let mut to = fs::File::create_new(target)?;
            io::copy(&mut from, &mut to)?;
            to.sync_all()?;
        }
        true => {
            fs::create_dir(target)?;
            for result in fs::read_dir(source)? {
                let item = result?;
                duplicate(&item.path(), &target.join(item.file_name()), depth + 1)?;
            }
        }
    }
    Ok(())
}

/// The size and the time of the last change of every file, by relative path.
/// A folder ends in a slash. Fails for a link.
type Listing = BTreeMap<String, (u64, u64)>;

fn list(path: &Path, name: &str, depth: usize, listing: &mut Listing) -> Result<()> {
    ensure!(depth < 128, "excessive slot nesting");
    if !kind(path)?.context("missing save entry")? {
        let meta = fs::symlink_metadata(path)?;
        listing.insert(name.to_owned(), (meta.file_size(), meta.last_write_time()));
        return Ok(());
    }
    listing.insert(format!("{name}/"), (0, 0));
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let leaf = entry.file_name();
        let leaf = leaf.to_str().context("save entry is not Unicode")?;
        list(&entry.path(), &format!("{name}/{leaf}"), depth + 1, listing)?;
    }
    Ok(())
}

/// What this program wrote, kept beside it. Only a save that still matches
/// its record may be deleted: a copy has another creation time, a renamed
/// folder another place, and a changed one other files.
#[derive(serde::Serialize, serde::Deserialize)]
struct Written {
    place: String,
    created: u64,
    files: Listing,
    /// Still being written. `created` is then that of the directory above,
    /// and `files` lists the save that is copied.
    #[serde(default)]
    unfinished: bool,
}

impl Written {
    fn path(save: &Path) -> PathBuf {
        save.with_extension("written.json")
    }

    fn of(save: &Path, place: String) -> Result<Self> {
        let mut files = Listing::new();
        list(save, "", 0, &mut files)?;
        let created = fs::symlink_metadata(save)?.creation_time();
        Ok(Self {
            place,
            created,
            files,
            unfinished: false,
        })
    }

    /// Whether what is left of the save has only files of the record.
    fn covers(&self, save: &Path) -> Result<bool> {
        let now = Self::of(save, String::new())?;
        if self.unfinished {
            let dir = save.parent().context("save without a directory")?;
            let created = fs::symlink_metadata(dir)?.creation_time();
            return Ok(created == self.created
                && now.files.keys().all(|name| self.files.contains_key(name)));
        }
        Ok(now.created == self.created
            && now
                .files
                .iter()
                .all(|(name, file)| self.files.get(name) == Some(file)))
    }

    fn read(save: &Path) -> Result<Option<Self>> {
        let path = Self::path(save);
        Ok(match kind(&path)? {
            Some(false) => Some(serde_json::from_slice(&fs::read(path)?)?),
            _ => None,
        })
    }
}

fn remove(dir: &Path) {
    if let Err(error) = fs::remove_dir_all(dir) {
        eprintln!("Cannot delete the old save {}: {error}", dir.display());
    }
}

/// Repeats what another program hinders, until it lets go or time is up.
fn patiently<T>(
    patience: Duration,
    hindrances: &[i32],
    mut attempt: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let start = Instant::now();
    loop {
        match attempt() {
            Err(error)
                if error
                    .raw_os_error()
                    .is_some_and(|code| hindrances.contains(&code))
                    && start.elapsed() < patience =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            result => return result,
        }
    }
}

const ACCESS_DENIED: i32 = 5;
const SHARING_VIOLATION: i32 = 32;
/// How long another program may read or replace the index.
const INDEX_PATIENCE: Duration = Duration::from_secs(1);

/// The programs that use a store share one file in it for as long as they
/// run. The system closes it when a program ends in any way.
mod usage {
    use super::*;

    const FILE: &str = "in-use.lock";
    /// Held by the program that changes the store, for one change.
    const CHANGE: &str = "change.lock";

    fn open(root: &Path, file: &str, share: u32) -> io::Result<fs::File> {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(share)
            .open(root.join(file))
    }

    /// Joins the users of the store, after a deletion that is under way.
    pub(super) fn join(root: &Path) -> io::Result<fs::File> {
        const READ_WRITE_AND_DELETE: u32 = 7;
        /// A deletion of another program takes less.
        const PATIENCE: Duration = Duration::from_secs(30);
        patiently(PATIENCE, &[SHARING_VIOLATION], || {
            open(root, FILE, READ_WRITE_AND_DELETE)
        })
    }

    /// Keeps every other program from changing the store, after a change that
    /// is under way. A whole save takes some seconds.
    pub(super) fn change(root: &Path) -> io::Result<fs::File> {
        const PATIENCE: Duration = Duration::from_secs(60);
        patiently(PATIENCE, &[SHARING_VIOLATION], || open(root, CHANGE, 0))
    }

    /// Runs `delete` unless another program uses the store, and keeps
    /// others out meanwhile.
    pub(super) fn alone(
        root: &Path,
        held: &mut Option<fs::File>,
        delete: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        *held = None;
        let result = match open(root, FILE, 0) {
            Ok(lock) => {
                let result = delete();
                drop(lock);
                result
            }
            Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => {
                eprintln!("Old saves stay, another program uses {}", root.display());
                Ok(())
            }
            Err(error) => Err(error.into()),
        };
        *held = Some(join(root)?);
        result
    }
}

/// The store of this process, once it has been asked for.
static USED: Mutex<Option<(PathBuf, fs::File)>> = Mutex::new(None);

/// The folder with the saves of the original game. A program that starts in the
/// main menu offers only its own saves, there and in the games opened from it.
pub(crate) fn player_saves(variable: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if variable("OPENHOOD_BOOT_CHAIN").is_some() {
        return None;
    }
    Some(variable("OPENHOOD_USER_DIR")?.join("Saves"))
}

fn configured_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn store_root() -> Result<PathBuf> {
    let scratch =
        configured_dir("OPENHOOD_BOOT_SCRATCH").context("missing scratch for save changes")?;
    Ok(scratch.join("saved-slots"))
}

/// The right to change the store. An index that is read under it stays true
/// until the change is published, whatever other programs do meanwhile.
struct Change {
    // Released before the next thread of this process may go on.
    _programs: fs::File,
    _threads: MutexGuard<'static, ()>,
}

impl Change {
    fn begin() -> Result<Self> {
        let threads = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let root = store_root()?;
        fs::create_dir_all(&root)?;
        let programs = usage::change(&root)
            .with_context(|| format!("another program keeps changing {}", root.display()))?;
        Ok(Self {
            _programs: programs,
            _threads: threads,
        })
    }
}

impl Slots {
    fn load() -> Result<Self> {
        let root = store_root()?;
        let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
        if !matches!(&*used, Some((joined, _)) if *joined == root) {
            fs::create_dir_all(&root)?;
            let file = usage::join(&root).context("join the users of the saves")?;
            *used = Some((root.clone(), file));
        }
        drop(used);
        Self::open(player_saves(configured_dir), root)
    }

    fn open(installed: Option<PathBuf>, root: PathBuf) -> Result<Self> {
        let entries = if kind(&root)?.is_some() {
            let index = root.join("slots.json");
            match kind(&index)? {
                Some(false) => {
                    let text =
                        patiently(INDEX_PATIENCE, &[ACCESS_DENIED, SHARING_VIOLATION], || {
                            fs::read(&index)
                        })?;
                    serde_json::from_slice(&text)?
                }
                None => BTreeMap::new(),
                Some(true) => anyhow::bail!("invalid slot index"),
            }
        } else {
            BTreeMap::new()
        };
        Ok(Self {
            installed,
            root,
            entries,
        })
    }

    fn lookup(&self, name: &str) -> Result<Option<PathBuf>> {
        ensure!(component(name), "invalid slot name");
        let path = if let Some(entry) = self.entries.get(&name.to_lowercase()) {
            let Some(rev) = entry.revision else {
                return Ok(None);
            };
            let dir = self.root.join(format!("version-{rev}"));
            ensure!(kind(&dir)? == Some(true), "missing saved revision");
            let data = dir.join("data.sims3");
            if kind(&data)?.is_some() {
                data
            } else {
                dir.join("data")
            }
        } else if let Some(installed) = &self.installed {
            installed.join(name)
        } else {
            return Ok(None);
        };
        Ok(kind(&path)?.map(|_| path))
    }

    /// The revision directories by number.
    fn versions(&self) -> Result<BTreeMap<u64, PathBuf>> {
        let mut versions = BTreeMap::new();
        for entry in fs::read_dir(&self.root)? {
            let path = entry?.path();
            let number = path
                .file_name()
                .and_then(OsStr::to_str)
                .and_then(|name| name.strip_prefix("version-"))
                .and_then(|number| number.parse().ok());
            if let Some(number) = number.filter(|_| matches!(kind(&path), Ok(Some(true)))) {
                versions.insert(number, path);
            }
        }
        Ok(versions)
    }

    /// The working directory of a trip. A process that ended while
    /// `publish_slot` replaced it left the old copy beside the new one.
    /// The caller holds a [`Change`].
    fn current(&self) -> Result<Option<PathBuf>> {
        let current = self.root.join(CURRENT);
        if let Some(is_dir) = kind(&current)? {
            return Ok(is_dir.then_some(current));
        }
        if kind(&self.root)?.is_none() {
            return Ok(None);
        }
        for dir in self.versions()?.into_values().rev() {
            let old = dir.join(PREVIOUS);
            if kind(&old)? == Some(true) && kind(&dir.join("data.sims3"))? == Some(true) {
                self.relocate(&old, &current)?;
                return Ok(Some(current));
            }
        }
        Ok(None)
    }

    fn place(&self, save: &Path) -> Result<String> {
        let place = save.strip_prefix(&self.root)?;
        let place = place.to_str().context("save path is not Unicode")?;
        Ok(place.replace('\\', "/"))
    }

    /// Records a finished save as our own. Without the record it is only
    /// never deleted, so a failure does not fail the save.
    fn claim(&self, save: &Path) {
        let result = self.place(save).and_then(|place| {
            let written = Written::of(save, place)?;
            Ok(fs::write(
                Written::path(save),
                serde_json::to_vec(&written)?,
            )?)
        });
        if let Err(error) = result {
            eprintln!("Cannot record the save {}: {error:#}", save.display());
        }
    }

    /// Whether this program wrote the save, here, and nobody changed it.
    fn is_own(&self, save: &Path) -> bool {
        (|| -> Result<bool> {
            let Some(written) = Written::read(save)? else {
                return Ok(false);
            };
            let now = Written::of(save, self.place(save)?)?;
            Ok(!written.unfinished
                && now.place == written.place
                && now.created == written.created
                && now.files == written.files)
        })()
        .unwrap_or(false)
    }

    /// Moves a save, and the record of one of ours with it.
    fn relocate(&self, from: &Path, to: &Path) -> io::Result<()> {
        let own = self.is_own(from);
        fs::rename(from, to)?;
        if own {
            let _ = fs::remove_file(Written::path(from));
            self.claim(to);
        }
        Ok(())
    }

    /// Gives the folder of an older build its extension. Fails without a change
    /// while a program has a file in it open.
    fn modernize(&self, old: &Path) -> Result<PathBuf> {
        let new = old.with_extension("sims3");
        // Another program may have been faster.
        if kind(&new)?.is_none() {
            self.relocate(old, &new)
                .with_context(|| format!("rename {} of an older build", old.display()))?;
        }
        Ok(new)
    }

    /// Whether a killed process left this copy, which nobody added to.
    fn is_unfinished(&self, save: &Path) -> bool {
        (|| -> Result<bool> {
            Ok(match Written::read(save)? {
                Some(written) if written.unfinished => {
                    written.place == self.place(save)? && written.covers(save)?
                }
                _ => false,
            })
        })()
        .unwrap_or(false)
    }

    /// Whether a revision directory holds our own saves and nothing else.
    fn is_own_revision(&self, dir: &Path) -> bool {
        let saves = ["data.sims3", PREVIOUS].map(|name| dir.join(name));
        let present: Vec<_> = saves.iter().filter(|save| save.exists()).collect();
        let known = |path: PathBuf| {
            present
                .iter()
                .any(|save| path == **save || path == Written::path(save))
        };
        !present.is_empty()
            && fs::read_dir(dir).is_ok_and(|mut entries| {
                entries.all(|entry| entry.is_ok_and(|entry| known(entry.path())))
            })
            && (present.iter().all(|save| self.is_own(save))
                // Beside a replaced working directory it is not reclaimed.
                || matches!(present[..], [save] if self.is_unfinished(save)))
    }

    /// Whether a directory is what an interrupted `discard` left.
    fn is_discarded(&self, dir: &Path) -> bool {
        (|| -> Result<bool> {
            let name = dir.file_name().and_then(OsStr::to_str);
            let origin = name.and_then(|name| name.strip_prefix(DISCARDED));
            let mut records = Vec::new();
            let mut left = Vec::new();
            for entry in fs::read_dir(dir)? {
                let path = entry?.path();
                if path.extension() == Some(OsStr::new("json")) {
                    records.push(path);
                } else {
                    left.push(path);
                }
            }
            for record in records {
                let written: Written = serde_json::from_slice(&fs::read(&record)?)?;
                if written.place.split(['/', '.']).next() != origin {
                    return Ok(false);
                }
                let Some(at) = left.iter().position(|save| Written::path(save) == record) else {
                    continue;
                };
                if !written.covers(&left.swap_remove(at))? {
                    return Ok(false);
                }
            }
            Ok(left.is_empty())
        })()
        .unwrap_or(false)
    }

    /// Deletes our own saves that no slot names and that do not hold a path
    /// of `in_use`. The caller holds `SERIAL`.
    fn discard_unused(&self, in_use: &[&Path]) -> Result<()> {
        // Without the index every revision would seem unused.
        if kind(&self.root.join("slots.json"))? != Some(false) {
            return Ok(());
        }
        let mut unused = self.versions()?;
        for entry in self.entries.values() {
            let Some(revision) = entry.revision else {
                continue;
            };
            // A named save that is gone was moved by hand, perhaps to a
            // name that looks unused.
            ensure!(
                self.lookup(&entry.name)?.is_some(),
                "a slot names a missing revision"
            );
            unused.remove(&revision);
        }
        self.current()?;
        let mut kept = Vec::new();
        for path in in_use {
            match path.canonicalize() {
                Ok(path) => kept.push(path),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let is_kept = |save: &Path| -> Result<bool> {
            let save = save.canonicalize()?;
            Ok(kept.iter().any(|path| path.starts_with(&save)))
        };
        for dir in unused.into_values() {
            // Only an empty one goes. The process ended before the copy.
            if fs::remove_dir(&dir).is_ok() {
                continue;
            }
            if self.is_own_revision(&dir) && !is_kept(&dir)? {
                self.discard(&dir, None);
            }
        }
        for entry in fs::read_dir(&self.root)? {
            let path = entry?.path();
            let name = path.file_name().and_then(OsStr::to_str);
            let Some(name) = name.filter(|_| matches!(kind(&path), Ok(Some(true)))) else {
                continue;
            };
            if name.starts_with(DISCARDED) {
                if self.is_discarded(&path) {
                    remove(&path);
                }
            } else if name.starts_with("old-") && self.is_own(&path) && !is_kept(&path)? {
                self.discard(&path, Some(&Written::path(&path)));
            }
        }
        Ok(())
    }

    /// Deletes a save completely or not at all: Windows refuses to rename a
    /// directory while a file in it is open. The next save tries again.
    fn discard(&self, save: &Path, record: Option<&Path>) {
        let Some(origin) = save.file_stem().and_then(OsStr::to_str) else {
            return;
        };
        let target = self.root.join(format!("{DISCARDED}{origin}"));
        let result = match record {
            None => fs::rename(save, &target),
            Some(record) => fs::create_dir(&target).and_then(|()| {
                let moved = [save, record].into_iter().try_for_each(|path| {
                    fs::rename(path, target.join(path.file_name().unwrap_or_default()))
                });
                if moved.is_err() {
                    // Only an empty directory goes.
                    let _ = fs::remove_dir(&target);
                }
                moved
            }),
        };
        match result {
            Ok(()) => remove(&target),
            Err(error) => eprintln!("Cannot delete the old save {}: {error}", save.display()),
        }
    }

    fn publish(&self) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        let pending = self.root.join(format!("slots-{}.tmp", std::process::id()));
        // A killed process may have left one, and its ID may come back.
        let mut out = fs::File::create(&pending)?;
        let result = (|| -> Result<()> {
            serde_json::to_writer(&mut out, &self.entries)?;
            out.flush()?;
            out.sync_all()?;
            drop(out);
            // Another program may be reading the index right now.
            let index = self.root.join("slots.json");
            patiently(INDEX_PATIENCE, &[ACCESS_DENIED, SHARING_VIOLATION], || {
                fs::rename(&pending, &index)
            })?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(pending);
        }
        result
    }

    fn snapshot(&self, name: &str) -> Result<u64> {
        let source = self.lookup(name)?.context("slot not found")?;
        self.snapshot_from(&source)
    }

    /// A finished copy.
    fn snapshot_from(&self, source: &Path) -> Result<u64> {
        let revision = self.stage(Origin::Slot(source))?;
        self.claim(&self.root.join(format!("version-{revision}/data.sims3")));
        Ok(revision)
    }

    /// Records a copy before it is made, so that a later process can tell
    /// what this one left.
    fn begin(&self, source: Origin<'_>, save: &Path) -> Result<()> {
        let place = self.place(save)?;
        let mut written = match source {
            Origin::Slot(source) => Written::of(source, place)?,
            Origin::New(files) => Written {
                place,
                created: 0,
                files: std::iter::once("/".to_owned())
                    .chain(files.iter().map(|name| format!("/{name}")))
                    .map(|name| (name, (0, 0)))
                    .collect(),
                unfinished: true,
            },
        };
        let dir = save.parent().context("save without a directory")?;
        written.created = fs::symlink_metadata(dir)?.creation_time();
        written.unfinished = true;
        fs::write(Written::path(save), serde_json::to_vec(&written)?)?;
        Ok(())
    }

    /// A copy that the caller still changes.
    fn stage(&self, source: Origin<'_>) -> Result<u64> {
        fs::create_dir_all(&self.root)?;
        if let Origin::Slot(source) = source {
            ensure!(
                !self
                    .root
                    .canonicalize()?
                    .starts_with(source.canonicalize()?),
                "scratch inside source"
            );
        }
        let mut revision = self
            .entries
            .values()
            .filter_map(|e| e.revision)
            .max()
            .unwrap_or_default();
        loop {
            revision = revision.checked_add(1).context("slot revision exhausted")?;
            let dir = self.root.join(format!("version-{revision}"));
            match fs::create_dir(&dir) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                result => result?,
            }
            let data = dir.join("data.sims3");
            let copied = self.begin(source, &data).and_then(|()| match source {
                Origin::Slot(source) => duplicate(source, &data, 0),
                Origin::New(_) => Ok(fs::create_dir(&data)?),
            });
            if let Err(e) = copied {
                let _ = fs::remove_dir_all(dir);
                return Err(e);
            }
            return Ok(revision);
        }
    }

    fn publish_slot(
        &mut self,
        source: &Path,
        name: &str,
        backup: bool,
        change: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        self.publish_from(Origin::Slot(source), name, backup, change)
    }

    fn publish_from(
        &mut self,
        source: Origin<'_>,
        name: &str,
        backup: bool,
        change: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        ensure!(component(name) && is_slot(name), "invalid save destination");
        let copied = match source {
            Origin::Slot(source) => {
                ensure!(kind(source)? == Some(true), "missing input world directory");
                Some(source)
            }
            Origin::New(_) => None,
        };
        let revision = self.stage(source)?;
        let dir = self.root.join(format!("version-{revision}"));
        let staged = dir.join("data.sims3");
        let result = (|| -> Result<PathBuf> {
            change(&staged)?;
            if name.eq_ignore_ascii_case(CURRENT) {
                let current = self.root.join(CURRENT);
                let old = dir.join(PREVIOUS);
                if let Some(is_dir) = kind(&current)? {
                    ensure!(is_dir, "unexpected current-game file");
                    self.relocate(&current, &old)?;
                }
                if let Err(error) = fs::rename(&staged, &current) {
                    if kind(&old)?.is_some() {
                        self.relocate(&old, &current)
                            .context("restore previous current game")?;
                    }
                    return Err(error.into());
                }
                self.claim(&current);
                let _ = fs::remove_file(Written::path(&staged));
                // It is empty unless it keeps the replaced directory.
                let _ = fs::remove_dir(&dir);
                return Ok(current);
            }
            self.claim(&staged);
            let previous_entries = self.entries.clone();
            if backup {
                // The explicitly opened slot can live outside UserDir/Saves.
                let opened = copied.filter(|source| {
                    !self.entries.contains_key(&name.to_lowercase())
                        && source
                            .file_name()
                            .is_some_and(|leaf| leaf.eq_ignore_ascii_case(name))
                });
                let previous = if let Some(source) = opened {
                    Some(self.snapshot_from(source)?)
                } else if self.lookup(name)?.is_some() {
                    Some(self.revision(name)?)
                } else {
                    None
                };
                if let Some(previous) = previous {
                    self.map(&format!("{name}.backup"), Some(previous));
                }
            }
            self.map(name, Some(revision));
            if let Err(error) = self.publish() {
                self.entries = previous_entries;
                return Err(error);
            }
            Ok(staged.clone())
        })();
        // The staging directory may also contain the sole recovery copy.
        if result.is_err() && matches!(kind(&dir.join(PREVIOUS)), Ok(None)) {
            let _ = fs::remove_dir_all(dir);
        }
        result
    }

    /// Keeps the save that a session with a refused call is about to replace.
    /// Every copy gets a name of its own, which the game does not list.
    /// `deleted` is the slot that the game has just removed for this save.
    /// `settled` are the saves that need no copy: written by the same session
    /// after the refusal, or kept already.
    fn keep_replaced(
        &mut self,
        source: Origin<'_>,
        name: &str,
        deleted: Option<&(String, Option<Entry>)>,
        settled: &mut HashSet<PathBuf>,
    ) -> Result<()> {
        let key = name.to_lowercase();
        let deleted = deleted.filter(|(slot, _)| *slot == key);
        let opened = match source {
            Origin::Slot(source) if !self.entries.contains_key(&key) => Some(source),
            _ => None,
        };
        let opened = opened.filter(|source| {
            let leaf = source.file_name();
            leaf.is_some_and(|leaf| leaf.eq_ignore_ascii_case(name))
        });
        // The files of a deleted slot stay until the next save has succeeded.
        let removed = deleted.and_then(|(_, entry)| match entry {
            Some(entry) => {
                let folder = self.root.join(format!("version-{}", entry.revision?));
                let data = folder.join("data.sims3");
                Some(if data.is_dir() {
                    data
                } else {
                    folder.join("data")
                })
            }
            None => Some(self.installed.as_ref()?.join(name)),
        });
        let replaced = match (opened, self.lookup(name)?) {
            (Some(source), _) => Some(source.to_owned()),
            (None, Some(slot)) => Some(slot),
            (None, None) => removed,
        };
        let Some(replaced) = replaced.filter(|path| !settled.contains(path)) else {
            return Ok(());
        };
        if kind(&replaced)? != Some(true) {
            return Ok(());
        }
        // A revision is never changed, so a second name is enough.
        let own = replaced
            .parent()
            .filter(|dir| dir.parent() == Some(self.root.as_path()))
            .and_then(|dir| dir.file_name()?.to_str()?.strip_prefix("version-"))
            .and_then(|number| number.parse().ok());
        let revision = match own {
            Some(revision) => revision,
            None => self.snapshot_from(&replaced)?,
        };
        let copy = (1u32..)
            .map(|number| format!("{name}{BEFORE_REFUSAL}{number}"))
            .find(|copy| !self.entries.contains_key(&copy.to_lowercase()))
            .context("too many kept saves")?;
        self.map(&copy, Some(revision));
        self.publish()?;
        eprintln!("Kept the replaced {name} as {copy} in version-{revision}: this session goes on after an unsupported call");
        settled.insert(replaced);
        Ok(())
    }

    fn map(&mut self, name: &str, revision: Option<u64>) {
        self.entries.insert(
            name.to_lowercase(),
            Entry {
                name: name.to_owned(),
                revision,
            },
        );
    }

    fn change(&mut self, from: &str, to: Option<&str>, copy: bool) -> Result<()> {
        ensure!(self.lookup(from)?.is_some(), "missing save");
        if let Some(name) = to {
            ensure!(component(name), "invalid new name");
            let same = from.to_lowercase() == name.to_lowercase();
            ensure!(!copy || !same, "self copy");
            ensure!(same || self.lookup(name)?.is_none(), "destination exists");
            let rev = if copy {
                self.snapshot(from)?
            } else {
                self.revision(from)?
            };
            if !copy {
                self.map(from, None);
            }
            self.map(name, Some(rev));
        } else {
            self.map(from, None);
        }
        self.publish()
    }

    /// Undoes [`Self::change`] of a deleted slot. No save has succeeded since,
    /// so its files are still there.
    fn undelete(&mut self, key: String, entry: Option<Entry>) -> Result<()> {
        let taken = self.entries.get(&key).is_some_and(|e| e.revision.is_some());
        ensure!(!taken, "the slot exists again");
        match entry {
            Some(entry) => self.entries.insert(key, entry),
            None => self.entries.remove(&key),
        };
        self.publish()
    }

    /// The slot whose current revision is this folder.
    fn name_of(&self, save: &Path) -> Option<&str> {
        let folder = save.parent()?;
        let number = folder.file_name()?.to_str()?.strip_prefix("version-")?;
        let revision = number.parse().ok()?;
        (fs::canonicalize(folder.parent()?).ok()? == fs::canonicalize(&self.root).ok()?)
            .then(|| {
                self.entries
                    .values()
                    .find(|entry| entry.revision == Some(revision) && is_slot(&entry.name))
            })?
            .map(|entry| entry.name.as_str())
    }

    fn revision(&self, name: &str) -> Result<u64> {
        match self
            .entries
            .get(&name.to_lowercase())
            .and_then(|e| e.revision)
        {
            Some(rev) => Ok(rev),
            None => self.snapshot(name),
        }
    }

    fn broken(&self, name: &str) -> Result<bool> {
        let Some(slot) = self.lookup(name)? else {
            return Ok(false);
        };
        if !slot.is_dir()
            || kind(&slot.join("meta.data"))? == Some(false)
            || kind(&slot.join("1a5tf1l3.dat"))? == Some(false)
        {
            return Ok(false);
        }
        Ok(self
            .lookup(&format!("{name}.legacy"))?
            .is_some_and(|p| p.is_file()))
    }

    fn restore(&mut self, name: &str) -> Result<()> {
        ensure!(self.broken(name)?, "not a recoverable EP1 conversion");
        let mut i = 1u32;
        let backup = loop {
            let candidate = format!("{name}.bad{i}");
            if self.lookup(&candidate)?.is_none() {
                break candidate;
            }
            i = i.checked_add(1).context("backup serial overflow")?;
        };
        let legacy = format!("{name}.legacy");
        let bad = self.revision(name)?;
        let good = self.revision(&legacy)?;
        self.map(&backup, Some(bad));
        self.map(name, Some(good));
        self.map(&legacy, None);
        self.publish()
    }

    fn merge(&self, names: &mut Vec<OsString>) {
        names.retain(|n| {
            !self
                .entries
                .contains_key(&n.to_string_lossy().to_lowercase())
        });
        for entry in self.entries.values() {
            if entry.revision.is_some()
                && component(&entry.name)
                && Path::new(&entry.name)
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("sims3"))
            {
                names.push(entry.name.clone().into());
            }
        }
    }
}

fn run(operation: impl FnOnce(&mut Slots) -> Result<bool>) -> i8 {
    let changed = Change::begin().and_then(|_change| {
        // From here on the player may give a slot another content.
        let mut saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
        saved.values_mut().for_each(|place| *place = None);
        drop(saved);
        operation(&mut Slots::load()?)
    });
    i8::from(changed.unwrap_or(false))
}

pub(crate) fn change(from: Option<OsString>, to: Option<OsString>, copy: bool) -> i8 {
    let (Some(from), Some(to)) = (
        from.as_deref().and_then(OsStr::to_str),
        to.as_deref().and_then(OsStr::to_str),
    ) else {
        return 0;
    };
    run(|s| s.change(from, Some(to), copy).map(|()| true))
}

/// The last deleted slot and what the index had for it.
static DELETED: Mutex<Option<(String, Option<Entry>)>> = Mutex::new(None);

pub(crate) fn delete(name: Option<OsString>) -> i8 {
    let Some(name) = name.as_deref().and_then(OsStr::to_str) else {
        return 0;
    };
    run(|slots| {
        let key = name.to_lowercase();
        let entry = slots.entries.get(&key).cloned();
        slots.change(name, None, false)?;
        *DELETED.lock().unwrap_or_else(PoisonError::into_inner) = Some((key, entry));
        Ok(true)
    })
}

/// Ends a named save. The game deletes the slot that the player lets it
/// replace before it writes the new one, so a failed save brings it back.
pub(crate) fn finish_replacement(name: &OsStr, saved: bool) {
    let deleted = DELETED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let (Some((key, entry)), Some(name)) = (deleted, slot_name(name)) else {
        return;
    };
    if saved || key != name.to_lowercase() {
        return;
    }
    if let Err(error) = Change::begin().and_then(|_change| Slots::load()?.undelete(key, entry)) {
        eprintln!("Cannot bring back the slot that the save should replace: {error:#}");
    }
}

pub(crate) fn ep1(name: Option<OsString>, repair: bool) -> i8 {
    let Some(name) = name.as_deref().and_then(OsStr::to_str) else {
        return 0;
    };
    run(|s| {
        if repair {
            s.restore(name).map(|()| true)
        } else {
            s.broken(name)
        }
    })
}

/// Only the private current-game directory is replaced. Keep a previous
/// nonempty folder as a recovery copy, and restore it if creation fails.
pub(crate) fn reset_current(guid: u64) -> Result<Option<(PathBuf, PathBuf)>> {
    let _change = Change::begin()?;
    reset_working_directory(&Slots::load()?, guid)
}

fn reset_working_directory(slots: &Slots, guid: u64) -> Result<Option<(PathBuf, PathBuf)>> {
    let root = &slots.root;
    fs::create_dir_all(root)?;
    let current = root.join(CURRENT);
    let previous = root.join(format!("old-{guid:016x}.sims3"));
    let mut moved = false;
    if let Some(is_dir) = kind(&current)? {
        ensure!(is_dir, "unexpected current game file");
        if fs::read_dir(&current)?.next().is_none() {
            return Ok(None);
        }
        ensure!(kind(&previous)?.is_none(), "backup already exists");
        slots.relocate(&current, &previous)?;
        moved = true;
    }
    if let Err(error) = fs::create_dir(current.as_path()) {
        if moved {
            slots.relocate(&previous, &current)?;
        }
        return Err(error.into());
    }
    slots.claim(&current);
    Ok(moved.then_some((current, previous)))
}

pub(crate) fn merge(names: &mut Vec<OsString>) {
    if let Ok(slots) = Slots::load() {
        slots.merge(names);
    }
}

pub(crate) const CURRENT: &str = "CurrentGame.sims3";
/// The replaced working directory, inside the revision that replaced it.
const PREVIOUS: &str = "previous.sims3";
/// Between the name of a slot and the number of its kept copy.
const BEFORE_REFUSAL: &str = ".before-refusal-";
/// The first part of the name of a save that is being deleted.
const DISCARDED: &str = "discarded-";

/// World Builder publishes an entire base package in scratch. Keep the
/// installation read-only, including when the source is an installed world
/// from the user's content directory.
fn world_path(name: &str) -> Result<PathBuf> {
    ensure!(
        component(name)
            && Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("world")),
        "invalid world name"
    );
    let root = std::env::var_os("OPENHOOD_BOOT_SCRATCH")
        .filter(|s| !s.is_empty())
        .context("missing scratch for World Builder")?;
    let dir = PathBuf::from(root).join("Worlds");
    ensure!(
        kind(&dir)? != Some(false),
        "invalid World Builder directory"
    );
    let file = dir.join(name);
    ensure!(kind(&file)? != Some(true), "invalid World Builder file");
    Ok(file)
}

pub(crate) fn edited_world(original: &Path) -> Result<PathBuf> {
    if std::env::var_os("OPENHOOD_BOOT_SCRATCH").is_some_and(|s| !s.is_empty()) {
        let path = world_path(
            original
                .file_name()
                .and_then(OsStr::to_str)
                .context("invalid world file name")?,
        )?;
        if kind(&path)? == Some(false) {
            return Ok(path);
        }
    }
    Ok(original.to_path_buf())
}

pub(crate) fn publish_world(name: &str, bytes: &[u8]) -> Result<()> {
    let _guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let dest = world_path(name)?;
    let dir = dest.parent().context("missing world directory")?;
    fs::create_dir_all(dir)?;
    let temporary = dir.join(format!("world-{}.tmp", std::process::id()));
    let mut stream = fs::File::create(&temporary)?;
    let result = (|| -> Result<()> {
        stream.write_all(bytes)?;
        stream.sync_all()?;
        drop(stream);
        fs::rename(&temporary, dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Writes the world of a slot that is not published yet, and reads it the way
/// the loader does. A world that cannot be loaded must not take the place of
/// the save that the slot has. The scripts write a null for an object that
/// they fail to save, so the played `household` and the lots are looked up too.
pub(crate) fn write_world(
    path: &Path,
    bytes: &[u8],
    household: Option<ActiveHousehold>,
) -> Result<()> {
    let mut output = fs::File::create(path)?;
    output.write_all(bytes)?;
    output.sync_all()?;
    drop(output);
    let world = Package::open(path)?;
    let entry = world
        .entries()
        .iter()
        .find(|entry| entry.tgi == SAVE_OBJECTS_KEY)
        .context("the written world has no script objects")?;
    let objects = world.read(entry)?;
    let graph = save_objects::parse(&objects)?;
    let saved =
        saved_world_objects::parse(&world, &graph).context("the written world cannot be loaded")?;
    save_handles::read_saved_lots(&saved, &world, &graph)
        .context("the written lots cannot be loaded")?;
    if let Some(household) = household {
        read_active_household(&graph, household)
            .context("the written household cannot be loaded")?;
    }
    Ok(())
}

fn is_slot(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("sims3"))
}

pub(crate) fn slot_name(name: &OsStr) -> Option<std::borrow::Cow<'_, str>> {
    if !crate::save_handles::configured_slot_matches(name) {
        return slot_file(name.to_str()?);
    }
    // The main menu opens a revision of the store, whose folder does not carry
    // the name of the save.
    let opened = std::env::var("OPENHOOD_BOOT_SLOT").unwrap_or_default();
    if !opened.is_empty() {
        return slot_file(&opened).map(|name| name.into_owned().into());
    }
    // A revision that was opened without its name keeps the one of its slot.
    // It is asked for once: the first save gives the slot another revision.
    static LISTED: OnceLock<Option<String>> = OnceLock::new();
    let listed =
        LISTED.get_or_init(|| Slots::load().ok()?.name_of(Path::new(name)).map(Into::into));
    match listed {
        Some(listed) => slot_file(listed),
        None => slot_file(Path::new(name).file_name()?.to_str()?),
    }
}

fn slot_file(value: &str) -> Option<std::borrow::Cow<'_, str>> {
    if !component(value) {
        return None;
    }
    if is_slot(value) {
        return Some(value.into());
    }
    let file = format!("{value}.sims3");
    component(&file).then_some(file.into())
}

pub(crate) fn resolve(name: &OsStr) -> Option<PathBuf> {
    find(name, |slots| {
        let path = slots.root.join(CURRENT);
        if kind(&path)? == Some(true) {
            return Ok(Some(path));
        }
        // A save may be replacing it right now, and `current` would undo the
        // first half of that.
        let _change = Change::begin()?;
        slots.current()
    })
}

fn find(name: &OsStr, current: impl FnOnce(&Slots) -> Result<Option<PathBuf>>) -> Option<PathBuf> {
    let configured = crate::save_handles::configured_slot_matches(name);
    let leaf = slot_name(name)?;
    let slots = match Slots::load() {
        Ok(slots) => slots,
        Err(_) if configured => return Some(name.into()),
        Err(_) => return None,
    };
    // The session goes on with its own saves. Until the first one it plays the
    // folder that it was told to open, whatever slot has the same name.
    if configured && !has_saved(&leaf) {
        return Some(name.into());
    }
    if leaf.eq_ignore_ascii_case(CURRENT) {
        return current(&slots).ok()?;
    }
    slots.lookup(&leaf).ok()?
}

/// A pre-extension revision is accepted only inside the private slot index.
pub(crate) fn old_revision(path: &Path) -> bool {
    path.file_name() == Some(OsStr::new("data"))
        && path
            .parent()
            .and_then(Path::file_name)
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_prefix("version-"))
            .is_some_and(|n| n.parse::<u64>().is_ok())
        && Slots::load()
            .is_ok_and(|slots| path.parent().and_then(Path::parent) == Some(slots.root.as_path()))
}

pub(crate) fn save_game(
    source: Origin<'_>,
    name: &OsStr,
    refused: bool,
    write: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let _change = Change::begin()?;
    let name = slot_name(name).context("invalid destination slot")?;
    let mut slots = Slots::load()?;
    // The working directory of a trip is no save of the player.
    let keep = refused && !name.eq_ignore_ascii_case(CURRENT);
    if keep {
        let deleted = DELETED.lock().unwrap_or_else(PoisonError::into_inner);
        let mut settled = SETTLED.lock().unwrap_or_else(PoisonError::into_inner);
        slots
            .keep_replaced(
                source,
                &name,
                deleted.as_ref(),
                settled.get_or_insert_with(HashSet::new),
            )
            .context("keep the replaced save")?;
    }
    let saved = slots.publish_from(source, &name, true, write)?;
    if keep {
        settle(&saved);
    }
    remember_saved(&name, &saved);
    Ok(saved)
}

/// The saves that [`Slots::keep_replaced`] of this process leaves alone.
static SETTLED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

fn settle(save: &Path) {
    let mut settled = SETTLED.lock().unwrap_or_else(PoisonError::into_inner);
    settled
        .get_or_insert_with(HashSet::new)
        .insert(save.to_owned());
}

fn is_settled(save: &Path) -> bool {
    let settled = SETTLED.lock().unwrap_or_else(PoisonError::into_inner);
    settled.as_ref().is_some_and(|saves| saves.contains(save))
}

/// The slots that this process saved, and where their files are. A slot that
/// the player may have changed since has no place.
static SAVED: Mutex<BTreeMap<String, Option<PathBuf>>> = Mutex::new(BTreeMap::new());

fn remember_saved(name: &str, slot: &Path) {
    let mut saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
    saved.insert(name.to_lowercase(), Some(slot.to_owned()));
}

fn has_saved(name: &str) -> bool {
    let saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
    saved.contains_key(&name.to_lowercase())
}

/// The path under which another process can open a save. An index of an older
/// build names folders without the extension that everything else expects.
pub(crate) fn modernize(path: PathBuf) -> Result<PathBuf> {
    if !old_revision(&path) {
        return Ok(path);
    }
    let _change = Change::begin()?;
    Slots::load()?.modernize(&path)
}

/// The saves that this process opened. The lots of the scene are read from
/// there for the whole session.
static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub(crate) fn keep_opened(path: &Path) {
    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    if !opened.iter().any(|kept| kept == path) {
        opened.push(path.to_owned());
    }
}

/// Makes room after a save. The original keeps one `.backup` of each slot,
/// which the index names. `source` is the save that the world goes on from.
pub(crate) fn discard_old_versions(source: &Path) {
    let _guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    let configured = std::env::var_os("OPENHOOD_BOOT_SAVE").map(PathBuf::from);
    let mut in_use: Vec<_> = opened.iter().map(PathBuf::as_path).collect();
    in_use.push(source);
    in_use.extend(configured.as_deref().filter(|p| !p.as_os_str().is_empty()));
    let deleted = store_root().and_then(|root| {
        let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
        let mut held = used.take().map(|(_, file)| file);
        let result = usage::alone(&root, &mut held, || {
            // Read only now: a program that has just ended may have saved.
            Slots::open(None, root.clone())?.discard_unused(&in_use)
        });
        *used = held.map(|file| (root, file));
        result
    });
    if let Err(error) = deleted {
        eprintln!("Cannot delete old saves: {error:#}");
    }
}

/// Metadata arrives after the world save. Preserve the world backup and
/// publish a second private revision with the updated menu information.
pub(crate) fn metadata(name: &OsStr, change: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let _change = Change::begin()?;
    let source = find(name, Slots::current).context("save metadata has no destination")?;
    let name = slot_name(name).context("invalid metadata slot")?;
    if replaced_by_another(&name, &source) {
        eprintln!("Another program has saved {name} since, its menu information stays");
        return Ok(());
    }
    let changed = Slots::load()?.publish_slot(&source, &name, false, change)?;
    if is_settled(&source) {
        settle(&changed);
    }
    remember_saved(&name, &changed);
    Ok(())
}

/// Whether a slot no longer holds what this process saved last. The menu data
/// of one game do not belong to the world of another.
fn replaced_by_another(name: &str, slot: &Path) -> bool {
    SAVED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&name.to_lowercase())
        .is_some_and(|place| place.as_deref().is_some_and(|path| path != slot))
}

/// The file work of one game save and its menu data, below `root`.
#[cfg(test)]
pub(crate) fn publish_copy(source: &Path, root: &Path, world: &[u8]) -> Result<()> {
    let mut slots = Slots::open(None, root.join("saved-slots"))?;
    let name = source
        .file_name()
        .and_then(OsStr::to_str)
        .context("slot name")?;
    let saved = slots.publish_slot(source, name, true, |dir| {
        Ok(fs::write(dir.join("world.nhd"), world)?)
    })?;
    slots.publish_slot(&saved, name, false, |_| Ok(()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_with_a_main_menu_offers_only_its_own_saves() {
        let user = |name: &str| (name == "OPENHOOD_USER_DIR").then(|| PathBuf::from("user"));
        assert_eq!(player_saves(user), Some(Path::new("user").join("Saves")));
        let menu = |name: &str| {
            ["OPENHOOD_USER_DIR", "OPENHOOD_BOOT_CHAIN"]
                .contains(&name)
                .then(|| PathBuf::from("user"))
        };
        assert_eq!(player_saves(menu), None);
    }

    #[test]
    fn a_save_that_cannot_be_loaded_leaves_the_previous_one() -> Result<()> {
        use saved_world_objects::tests::{self, world_bytes};
        let world = |objects: &[(u64, u32)]| world_bytes(objects, &[]);
        let played = Some(tests::PLAYED);
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("Live.sims3");
        fs::create_dir(&source)?;
        let file = "World_0x00000001.nhd";
        fs::write(source.join(file), b"original")?;
        let root = tmp.path().join("private");
        let mut slots = Slots::open(None, root.clone())?;
        // An object without a script does not make a save unusable.
        let good = world(&[(7, 2), (8, u32::MAX)])?;
        let saved = slots.publish_slot(&source, "Live.sims3", true, |dir| {
            write_world(&dir.join(file), &good, played)
        })?;
        let index = fs::read(root.join("slots.json"))?;
        let without = |record| world_bytes(&[(7, 2)], &[record]);
        for (broken, cause) in [
            (world(&[(7, 1)])?, "written world"),
            (world(&[(7, 99)])?, "written world"),
            (b"half".to_vec(), ""),
            (without(tests::LOT_RECORD)?, "written lots"),
            (without(tests::HOUSEHOLD_RECORD)?, "written household"),
            (without(tests::MEMBER_RECORD)?, "written household"),
        ] {
            let error = slots.publish_slot(&saved, "Live.sims3", true, |dir| {
                write_world(&dir.join(file), &broken, played)
            });
            let error = error.unwrap_err().to_string();
            assert!(error.contains(cause), "{error}");
            assert_eq!(fs::read(root.join("slots.json"))?, index);
        }
        let slots = Slots::open(None, root.clone())?;
        assert_eq!(slots.lookup("Live.sims3")?.as_ref(), Some(&saved));
        assert_eq!(fs::read(saved.join(file))?, good);
        let versions = fs::read_dir(&root)?
            .filter(|entry| entry.as_ref().is_ok_and(|entry| entry.path().is_dir()))
            .count();
        assert_eq!(
            versions, 2,
            "the save and its backup, and no half of another"
        );
        Ok(())
    }

    /// A household can be played before it has a lot, and none at all in the
    /// menu that picks one.
    #[test]
    fn a_world_is_saved_without_a_household_that_has_a_lot() -> Result<()> {
        use saved_world_objects::tests::{world_bytes, HOUSEHOLD_RECORD, PLAYED};
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("World.nhd");
        let homeless = ActiveHousehold {
            lot_id: 0,
            ..PLAYED
        };
        write_world(&path, &world_bytes(&[(7, 2)], &[])?, Some(homeless))?;
        // The household itself must be there, or the save would not open.
        let world = world_bytes(&[(7, 2)], &[HOUSEHOLD_RECORD])?;
        write_world(&path, &world, None)?;
        assert!(write_world(&path, &world, Some(homeless)).is_err());
        assert!(write_world(&path, &world, Some(PLAYED)).is_err());
        Ok(())
    }

    #[test]
    fn named_and_travel_revisions_commit_only_after_complete_writes() -> Result<()> {
        assert_eq!(slot_name(OsStr::new("Live")).as_deref(), Some("Live.sims3"));
        assert_eq!(
            slot_name(OsStr::new("Live.SIMS3")).as_deref(),
            Some("Live.SIMS3")
        );
        assert!(slot_name(OsStr::new("../outside")).is_none());
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("Live.sims3");
        fs::create_dir(&source)?;
        fs::write(source.join("local.nhd"), b"original")?;
        let root = tmp.path().join("private");
        let mut slots = Slots::open(None, root.clone())?;
        let revision = slots.publish_slot(&source, "Live.sims3", true, |dir| {
            fs::write(dir.join("local.nhd"), b"current")?;
            Ok(())
        })?;
        assert_eq!(revision.extension(), Some(OsStr::new("sims3")));
        let updated = slots.publish_slot(&revision, "Live.sims3", false, |dir| {
            fs::write(dir.join("Meta.data"), b"menu")?;
            Ok(())
        })?;
        let travel = slots.publish_slot(&updated, CURRENT, true, |dir| {
            fs::write(dir.join("away.nhd"), b"travel")?;
            Ok(())
        })?;
        assert_eq!(fs::read(travel.join("Meta.data"))?, b"menu");
        for name in ["Live.sims3", CURRENT] {
            assert!(slots
                .publish_slot(&travel, name, true, |dir| {
                    fs::write(dir.join("local.nhd"), b"incomplete")?;
                    anyhow::bail!("interrupted export")
                })
                .is_err());
        }
        let slots = Slots::open(Some(tmp.path().to_owned()), root)?;
        assert_eq!(slots.lookup("live.sims3")?, Some(updated));
        let backup = slots.lookup("Live.sims3.backup")?.unwrap();
        assert_eq!(fs::read(backup.join("local.nhd"))?, b"original");
        assert_eq!(fs::read(source.join("local.nhd"))?, b"original");
        assert_eq!(fs::read(travel.join("local.nhd"))?, b"current");
        assert_eq!(fs::read(travel.join("away.nhd"))?, b"travel");
        let (active, previous) = reset_working_directory(&slots, 9)?.unwrap();
        assert_eq!(active, travel);
        assert_eq!(fs::read(previous.join("away.nhd"))?, b"travel");
        assert!(fs::read_dir(&active)?.next().is_none());
        assert_eq!(reset_working_directory(&slots, 10)?, None);
        Ok(())
    }

    /// The process ended while it wrote a revision and then the index.
    #[test]
    fn what_a_killed_save_leaves_neither_replaces_a_save_nor_stops_the_next() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("Live.sims3");
        fs::create_dir(&source)?;
        fs::write(source.join("world.nhd"), b"first")?;
        let root = tmp.path().join("private");
        let write =
            |text: &'static [u8]| move |dir: &Path| Ok(fs::write(dir.join("world.nhd"), text)?);
        let good = Slots::open(None, root.clone())?.publish_slot(
            &source,
            "Live.sims3",
            true,
            write(b"good"),
        )?;
        let half = root.join("version-3/data.sims3");
        fs::create_dir_all(&half)?;
        fs::write(half.join("world.nhd"), b"ha")?;
        let pending = root.join(format!("slots-{}.tmp", std::process::id()));
        fs::write(&pending, b"{\"live.sims3\":{\"na")?;
        let mut slots = Slots::open(None, root.clone())?;
        assert_eq!(slots.lookup("Live.sims3")?, Some(good.clone()));
        let next = slots.publish_slot(&good, "Live.sims3", true, write(b"next"))?;
        assert_ne!(next, half);
        let slots = Slots::open(None, root)?;
        assert_eq!(slots.lookup("Live.sims3")?, Some(next.clone()));
        assert_eq!(fs::read(next.join("world.nhd"))?, b"next");
        let backup = slots.lookup("Live.sims3.backup")?.context("a backup")?;
        assert_eq!(fs::read(backup.join("world.nhd"))?, b"good");
        assert!(!pending.exists());
        Ok(())
    }

    /// The process ended between the two renames that replace the working
    /// directory of a trip.
    #[test]
    fn a_working_directory_lost_by_a_killed_save_comes_back() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("Live.sims3");
        fs::create_dir(&source)?;
        let root = tmp.path().join("private");
        let write =
            |text: &'static [u8]| move |dir: &Path| Ok(fs::write(dir.join("world.nhd"), text)?);
        let mut slots = Slots::open(None, root.clone())?;
        assert_eq!(slots.current()?, None);
        let current = slots.publish_slot(&source, CURRENT, true, write(b"home"))?;
        slots.publish_slot(&current, CURRENT, true, write(b"abroad"))?;
        assert_eq!(slots.current()?, Some(current.clone()));
        fs::remove_dir_all(&current)?;
        assert_eq!(slots.current()?, None, "an old copy of a finished save");

        let killed = root.join("version-7");
        for (name, text) in [("data.sims3", "new"), ("previous.sims3", "abroad")] {
            fs::create_dir_all(killed.join(name))?;
            fs::write(killed.join(name).join("world.nhd"), text)?;
        }
        let slots = Slots::open(None, root)?;
        assert_eq!(slots.current()?, Some(current.clone()));
        assert_eq!(fs::read(current.join("world.nhd"))?, b"abroad");
        assert!(!killed.join("previous.sims3").exists());
        assert_eq!(slots.current()?, Some(current));
        Ok(())
    }

    #[test]
    fn only_own_revisions_that_nothing_names_are_deleted() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("Live.sims3");
        fs::create_dir(&source)?;
        fs::write(source.join("world.nhd"), b"original")?;
        let root = tmp.path().join("private");
        let mut slots = Slots::open(None, root.clone())?;
        let first = slots.publish_slot(&source, "Live.sims3", true, |_| Ok(()))?;
        // The menu data makes another revision, and so does every save.
        let mut latest = slots.publish_slot(&first, "Live.sims3", false, |_| Ok(()))?;
        let mut saved = Vec::new();
        for _ in 0..2 {
            let world = slots.publish_slot(&latest, "Live.sims3", true, |_| Ok(()))?;
            latest = slots.publish_slot(&world, "Live.sims3", false, |_| Ok(()))?;
            saved.push(world);
        }
        let loaded = saved[1].clone();
        slots.publish_slot(&latest, CURRENT, true, |_| Ok(()))?;
        slots.publish_slot(&latest, CURRENT, true, |_| Ok(()))?;
        reset_working_directory(&slots, 5)?;
        slots.publish_slot(&latest, CURRENT, true, |_| Ok(()))?;
        let foreign = ["version-900", "version-mine", "old-mine.sims3", "notes"];
        for name in foreign {
            fs::create_dir(root.join(name))?;
            fs::write(root.join(name).join("mine.txt"), b"keep")?;
        }
        let index = fs::read(root.join("slots.json"))?;
        fs::remove_file(root.join("slots.json"))?;
        let before = fs::read_dir(&root)?.count();
        slots.discard_unused(&[&loaded])?;
        assert_eq!(fs::read_dir(&root)?.count(), before, "no index to go by");
        fs::write(root.join("slots.json"), index)?;

        slots.discard_unused(&[&loaded, &source])?;
        let backup = slots.lookup("Live.sims3.backup")?.context("a backup")?;
        let revision = |data: &Path| Some(data.parent()?.file_name()?.to_owned());
        let mut expected: Vec<_> = foreign.map(OsString::from).into();
        expected.extend([CURRENT, "CurrentGame.written.json", "slots.json"].map(OsString::from));
        expected.extend(
            [&loaded, &latest, &backup]
                .into_iter()
                .filter_map(|p| revision(p)),
        );
        let mut left = fs::read_dir(&root)?
            .map(|entry| Ok(entry?.file_name()))
            .collect::<Result<Vec<_>>>()?;
        left.sort();
        expected.sort();
        assert_eq!(left, expected);
        assert_eq!(fs::read(latest.join("world.nhd"))?, b"original");
        assert_eq!(fs::read(source.join("world.nhd"))?, b"original");
        Ok(())
    }

    const WRITER: &str = "save_changes::tests::a_program_that_saves";
    /// The name of the writer that `a_program_that_saves` plays.
    const WRITER_NAME: &str = "OPENHOOD_TEST_SAVE_WRITER";
    const SAVES: usize = 12;

    /// Plays the part of one of two programs for the test below.
    #[test]
    fn a_program_that_saves() -> Result<()> {
        let Some(writer) = std::env::var_os(WRITER_NAME) else {
            return Ok(());
        };
        let writer = writer.to_string_lossy();
        let root = store_root()?;
        fs::write(root.with_file_name(format!("{writer}.ready")), [])?;
        let start = Instant::now();
        while !root.with_file_name("go").exists() {
            ensure!(
                start.elapsed() < Duration::from_secs(60),
                "no second writer"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        for number in 0..SAVES {
            let own = format!("{writer} {number}.sims3");
            for name in [&*own, "Shared.sims3"] {
                let saved = save_game(
                    Origin::New(&["world.nhd"]),
                    OsStr::new(name),
                    false,
                    |dir| {
                        fs::write(dir.join("world.nhd"), &own)?;
                        // The world of a game takes longer than the index.
                        std::thread::sleep(Duration::from_millis(5));
                        Ok(())
                    },
                )?;
                metadata(OsStr::new(name), |dir| {
                    Ok(fs::write(dir.join("menu"), &*writer)?)
                })?;
                discard_old_versions(&saved);
            }
            ensure!(resolve(OsStr::new(&own)).is_some(), "{own} is gone");
        }
        Ok(())
    }

    #[test]
    fn two_programs_that_save_at_once_lose_no_slot() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("saved-slots");
        fs::create_dir(&root)?;
        let writers = ["First", "Second"];
        let mut programs = Vec::new();
        for writer in writers {
            let program = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", WRITER, "--nocapture"])
                .env(WRITER_NAME, writer)
                .env("OPENHOOD_BOOT_SCRATCH", tmp.path())
                .env_remove("OPENHOOD_BOOT_SAVE")
                .env_remove("OPENHOOD_USER_DIR")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()?;
            programs.push(program);
        }
        let start = Instant::now();
        while !writers
            .iter()
            .all(|writer| tmp.path().join(format!("{writer}.ready")).exists())
            && start.elapsed() < Duration::from_secs(60)
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        fs::write(tmp.path().join("go"), [])?;
        for program in programs {
            let output = program.wait_with_output()?;
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let slots = Slots::open(None, root)?;
        for writer in writers {
            for number in 0..SAVES {
                let name = format!("{writer} {number}.sims3");
                assert_eq!(world_of(&slots, &name)?, name.as_bytes());
                let menu = slots.lookup(&name)?.context("missing slot")?.join("menu");
                assert_eq!(fs::read(menu)?, writer.as_bytes());
            }
        }
        // The last save and the one before it are both whole.
        for name in ["Shared.sims3", "Shared.sims3.backup"] {
            let slot = slots.lookup(name)?.with_context(|| format!("no {name}"))?;
            let world = fs::read_to_string(slot.join("world.nhd"))?;
            let menu = fs::read_to_string(slot.join("menu")).unwrap_or_default();
            assert!(
                world.starts_with(&menu),
                "{world} has the menu data of {menu}"
            );
        }
        Ok(())
    }

    /// A session that was told to open one folder of a store with other slots.
    #[test]
    fn a_program_that_opens_a_revision() -> Result<()> {
        if std::env::var_os("OPENHOOD_TEST_OPENS_REVISION").is_none() {
            return Ok(());
        }
        let opened = std::env::var_os("OPENHOOD_BOOT_SAVE").context("the opened save")?;
        let world = |name: &OsStr| -> Result<Vec<u8>> {
            Ok(fs::read(
                resolve(name).context("no save")?.join("world.nhd"),
            )?)
        };
        assert_eq!(slot_name(&opened).as_deref(), Some("Family.sims3"));
        assert_eq!(resolve(&opened).as_deref(), Some(Path::new(&opened)));
        assert_eq!(world(&opened)?, b"family");
        for text in ["first", "second"] {
            save_game(Origin::New(&["world.nhd"]), &opened, false, |dir| {
                Ok(fs::write(dir.join("world.nhd"), text)?)
            })?;
            assert_eq!(world(&opened)?, text.as_bytes());
            assert_eq!(world(OsStr::new("Family"))?, text.as_bytes());
        }
        assert_eq!(world(OsStr::new("data"))?, b"another");
        Ok(())
    }

    #[test]
    fn a_folder_opened_by_its_path_is_not_taken_for_a_slot_of_that_name() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut slots = Slots::open(None, tmp.path().join("saved-slots"))?;
        for (name, text) in [("Family.sims3", "family"), ("data.sims3", "another")] {
            slots.publish_from(Origin::New(&["world.nhd"]), name, true, |dir| {
                Ok(fs::write(dir.join("world.nhd"), text)?)
            })?;
        }
        let family = slots.lookup("Family.sims3")?.context("no family")?;
        let output = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "save_changes::tests::a_program_that_opens_a_revision",
                "--nocapture",
            ])
            .env("OPENHOOD_TEST_OPENS_REVISION", "1")
            .env("OPENHOOD_BOOT_SCRATCH", tmp.path())
            .env("OPENHOOD_BOOT_SAVE", family)
            .env_remove("OPENHOOD_BOOT_SLOT")
            .env_remove("OPENHOOD_USER_DIR")
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    /// An index of a build that did not name its folders like the original.
    #[test]
    fn a_slot_of_an_older_build_gets_the_folder_name_of_today() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (slots, _) = store_with_an_old_version(tmp.path())?;
        let new = slots.lookup("Live.sims3")?.context("a save")?;
        let old = new.with_extension("");
        fs::rename(&new, &old)?;
        assert_eq!(slots.lookup("Live.sims3")?.as_deref(), Some(&*old));
        // Nothing changes while a program still reads it.
        let reader = fs::File::open(old.join("world.nhd"))?;
        assert!(slots.modernize(&old).is_err());
        assert_slots_whole(&slots)?;
        drop(reader);
        assert_eq!(slots.modernize(&old)?, new);
        assert_eq!(slots.modernize(&old)?, new, "another program was faster");
        assert_eq!(slots.lookup("Live.sims3")?, Some(new));
        assert_slots_whole(&slots)
    }

    /// A store in which `Live` has a backup, with the first version that
    /// this program wrote. Nothing names it any more.
    fn store_with_an_old_version(root: &Path) -> Result<(Slots, PathBuf)> {
        let source = root.join("Live.sims3");
        fs::create_dir(&source)?;
        fs::write(source.join("world.nhd"), b"original")?;
        let mut slots = Slots::open(None, root.join("private"))?;
        let old = slots.publish_slot(&source, "Live.sims3", true, |dir| {
            Ok(fs::write(dir.join("world.nhd"), b"old")?)
        })?;
        slots.publish_slot(&source, "Other.sims3", false, |_| Ok(()))?;
        for text in [b"backup", b"latest"] {
            let latest = slots.lookup("Live.sims3")?.context("a save")?;
            slots.publish_slot(&latest, "Live.sims3", true, |dir| {
                Ok(fs::write(dir.join("world.nhd"), text)?)
            })?;
        }
        Ok((slots, old))
    }

    fn world_of(slots: &Slots, name: &str) -> Result<Vec<u8>> {
        let save = slots.lookup(name)?.context("missing slot")?;
        Ok(fs::read(save.join("world.nhd"))?)
    }

    fn assert_slots_whole(slots: &Slots) -> Result<()> {
        assert_eq!(world_of(slots, "Live.sims3")?, b"latest");
        assert_eq!(world_of(slots, "Live.sims3.backup")?, b"backup");
        assert_eq!(world_of(slots, "Other.sims3")?, b"original");
        Ok(())
    }

    #[test]
    fn the_unnamed_version_of_the_store_is_deleted_whole() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (slots, old) = store_with_an_old_version(tmp.path())?;
        assert!(old.exists());
        slots.discard_unused(&[])?;
        assert!(!old.parent().context("a revision")?.exists());
        assert_slots_whole(&slots)?;
        assert_eq!(slots.versions()?.len(), 3);
        Ok(())
    }

    #[test]
    fn a_new_slot_appears_whole_or_not_at_all() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("private");
        let files = ["marker.dat", "world.nhd"];
        let new = Origin::New(&files);
        let mut slots = Slots::open(None, root.clone())?;
        let failed = slots.publish_from(new, "Town.sims3", true, |dir| {
            fs::write(dir.join("world.nhd"), b"half")?;
            anyhow::bail!("no space")
        });
        assert!(failed.is_err());
        assert_eq!(slots.versions()?.len(), 0);
        assert_eq!(slots.lookup("Town.sims3")?, None);

        let write = |world: &'static [u8]| {
            move |dir: &Path| -> Result<()> {
                assert_eq!(fs::read_dir(dir)?.count(), 0, "a new slot starts empty");
                fs::write(dir.join("marker.dat"), b"world")?;
                Ok(fs::write(dir.join("world.nhd"), world)?)
            }
        };
        slots.publish_from(new, "Town.sims3", true, write(b"first"))?;
        slots.publish_from(new, "Town.sims3", true, write(b"other game"))?;
        assert_eq!(world_of(&slots, "Town.sims3")?, b"other game");
        assert_eq!(world_of(&slots, "Town.sims3.backup")?, b"first");

        // A killed process cleans nothing up, the next save does.
        let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            slots.publish_from(new, "Town.sims3", true, |dir| {
                fs::write(dir.join("world.nhd"), b"ha")?;
                panic!("killed")
            })
        }));
        assert!(killed.is_err());
        let slots = Slots::open(None, root)?;
        assert_eq!(slots.versions()?.len(), 3);
        slots.discard_unused(&[])?;
        assert_eq!(slots.versions()?.len(), 2);
        assert_eq!(world_of(&slots, "Town.sims3")?, b"other game");
        Ok(())
    }

    #[test]
    fn a_full_disk_or_a_locked_slot_leaves_the_old_save_whole() -> Result<()> {
        const DISK_FULL: i32 = 112;
        const READ_ONLY_SHARE: u32 = 1;
        let tmp = tempfile::tempdir()?;
        let (mut slots, _) = store_with_an_old_version(tmp.path())?;
        let source = slots.lookup("Live.sims3")?.context("a save")?;
        let before = slots.versions()?.len();
        let root = slots.root.clone();
        let assert_kept = |slots: &Slots| -> Result<()> {
            assert_eq!(slots.versions()?.len(), before, "a half save stays");
            assert_slots_whole(slots)?;
            // What the next start of the game finds.
            assert_slots_whole(&Slots::open(None, root.clone())?)
        };

        let full = slots.publish_slot(&source, "Live.sims3", true, |dir| {
            fs::write(dir.join("world.nhd"), b"ha")?;
            Err(io::Error::from_raw_os_error(DISK_FULL).into())
        });
        assert!(full.is_err());
        assert_kept(&slots)?;

        let next = |dir: &Path| Ok(fs::write(dir.join("world.nhd"), b"next")?);
        let index = slots.root.join("slots.json");
        for held in [index, source.join("world.nhd")] {
            // Another program reads the file and lets nobody else open it, or
            // for the index nobody replace it.
            let share = if held.ends_with("slots.json") {
                READ_ONLY_SHARE
            } else {
                0
            };
            let lock = fs::OpenOptions::new()
                .read(true)
                .share_mode(share)
                .open(&held)?;
            let locked = slots.publish_slot(&source, "Live.sims3", true, next);
            assert!(locked.is_err(), "{}", held.display());
            drop(lock);
            assert_kept(&slots)?;
        }

        slots.publish_slot(&source, "Live.sims3", true, next)?;
        assert_eq!(world_of(&slots, "Live.sims3")?, b"next");
        assert_eq!(world_of(&slots, "Live.sims3.backup")?, b"latest");
        Ok(())
    }

    #[test]
    fn a_slot_deleted_for_a_failed_save_comes_back() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let real = tmp.path().join("Saves");
        let source = real.join("Town.sims3");
        fs::create_dir_all(&source)?;
        fs::write(source.join("world.nhd"), b"original")?;
        let mut slots = Slots::open(Some(real), tmp.path().join("private"))?;
        let files = ["world.nhd"];
        slots.publish_from(Origin::New(&files), "Mine.sims3", true, |dir| {
            Ok(fs::write(dir.join("world.nhd"), b"mine")?)
        })?;
        for (name, world) in [("Town.sims3", &b"original"[..]), ("Mine.sims3", b"mine")] {
            let key = name.to_lowercase();
            let entry = slots.entries.get(&key).cloned();
            slots.change(name, None, false)?;
            assert_eq!(slots.lookup(name)?, None);
            slots.undelete(key.clone(), entry.clone())?;
            assert_eq!(world_of(&slots, name)?, world);
            // A slot that was written since stays.
            if entry.is_some() {
                assert!(slots.undelete(key, None).is_err());
            }
        }
        Ok(())
    }

    fn kept(slots: &Slots) -> Result<Vec<Vec<u8>>> {
        (1..)
            .map(|number| format!("Town.sims3{BEFORE_REFUSAL}{number}"))
            .take_while(|copy| slots.entries.contains_key(&copy.to_lowercase()))
            .map(|copy| world_of(slots, &copy))
            .collect()
    }

    fn save_after_refusal(
        slots: &mut Slots,
        source: Origin<'_>,
        deleted: Option<&(String, Option<Entry>)>,
        settled: &mut HashSet<PathBuf>,
        world: &[u8],
    ) -> Result<PathBuf> {
        slots.keep_replaced(source, "Town.sims3", deleted, settled)?;
        let saved = slots.publish_from(source, "Town.sims3", true, |dir| {
            Ok(fs::write(dir.join("world.nhd"), world)?)
        })?;
        settled.insert(saved.clone());
        Ok(saved)
    }

    #[test]
    fn each_session_with_a_refusal_keeps_the_save_it_replaces_once() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut slots = Slots::open(None, tmp.path().join("private"))?;
        let new = Origin::New(&["world.nhd"]);
        slots.publish_from(new, "Town.sims3", true, |dir| {
            Ok(fs::write(dir.join("world.nhd"), b"whole")?)
        })?;
        let mut last = PathBuf::new();
        for session in [[b"a1", b"a2", b"a3"], [b"b1", b"b2", b"b3"]] {
            let mut settled = HashSet::new();
            for world in session {
                last = save_after_refusal(&mut slots, new, None, &mut settled, world)?;
            }
        }
        assert_eq!(kept(&slots)?, [&b"whole"[..], b"a3"]);
        slots.discard_unused(&[&last])?;
        let slots = Slots::open(None, tmp.path().join("private"))?;
        assert_eq!(kept(&slots)?, [&b"whole"[..], b"a3"]);
        assert_eq!(world_of(&slots, "Town.sims3")?, b"b3");
        let mut listed = Vec::new();
        slots.merge(&mut listed);
        assert_eq!(listed, ["Town.sims3"], "the game lists one family");
        Ok(())
    }

    #[test]
    fn a_slot_deleted_or_opened_for_the_save_is_kept_too() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let real = tmp.path().join("Saves");
        let source = real.join("Town.sims3");
        fs::create_dir_all(&source)?;
        fs::write(source.join("world.nhd"), b"original")?;
        let new = Origin::New(&["world.nhd"]);
        let mut slots = Slots::open(Some(real), tmp.path().join("private"))?;
        // The game deletes the slot, first one of the installation, before it writes.
        for world in [&b"first"[..], b"second"] {
            let entry = slots.entries.get("town.sims3").cloned();
            slots.change("Town.sims3", None, false)?;
            let deleted = Some(("town.sims3".to_owned(), entry));
            save_after_refusal(
                &mut slots,
                new,
                deleted.as_ref(),
                &mut HashSet::new(),
                world,
            )?;
        }
        assert_eq!(kept(&slots)?, [&b"original"[..], b"first"]);

        // A folder outside of the store, opened by its path.
        let mut slots = Slots::open(None, tmp.path().join("other"))?;
        let opened = Origin::Slot(&source);
        save_after_refusal(&mut slots, opened, None, &mut HashSet::new(), b"played")?;
        assert_eq!(kept(&slots)?, [b"original"]);
        assert_eq!(fs::read(source.join("world.nhd"))?, b"original");
        Ok(())
    }

    #[test]
    fn a_save_of_the_original_survives_its_own_slot_in_the_store() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let real = tmp.path().join("Saves");
        let source = real.join("Town.sims3");
        fs::create_dir_all(&source)?;
        fs::write(source.join("world.nhd"), b"original")?;
        let untouched = Written::of(&source, String::new())?;
        let mut slots = Slots::open(Some(real.clone()), real.join("../private"))?;
        for _ in 0..4 {
            let latest = slots.lookup("Town.sims3")?.context("a save")?;
            slots.publish_slot(&latest, "Town.sims3", true, |dir| {
                Ok(fs::write(dir.join("world.nhd"), b"ours")?)
            })?;
            slots.discard_unused(&[])?;
        }
        assert_eq!(slots.versions()?.len(), 2, "the save and its backup");
        slots.change("Town.sims3", None, false)?;
        slots.discard_unused(&[])?;
        assert_eq!(slots.versions()?.len(), 1, "the backup");
        let now = Written::of(&source, String::new())?;
        assert_eq!(
            (now.created, now.files),
            (untouched.created, untouched.files)
        );
        assert_eq!(fs::read_dir(&real)?.count(), 1);

        // The same save copied into the store by hand has no record.
        let by_hand = slots.root.join("version-70/data.sims3");
        fs::create_dir(slots.root.join("version-70"))?;
        duplicate(&source, &by_hand, 0)?;
        slots.discard_unused(&[])?;
        assert_eq!(fs::read(by_hand.join("world.nhd"))?, b"original");
        Ok(())
    }

    #[test]
    fn nothing_is_deleted_without_a_readable_index_and_all_its_saves() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (slots, old) = store_with_an_old_version(tmp.path())?;
        let index = slots.root.join("slots.json");
        let good = fs::read(&index)?;
        for bad in [&b""[..], b"{", b"[]", &good[..good.len() / 2], &[0; 64]] {
            fs::write(&index, bad)?;
            assert!(Slots::open(None, slots.root.clone())
                .and_then(|slots| slots.discard_unused(&[]))
                .is_err());
        }
        fs::remove_file(&index)?;
        fs::create_dir(&index)?;
        assert!(Slots::open(None, slots.root.clone()).is_err());
        fs::remove_dir(&index)?;
        Slots::open(None, slots.root.clone())?.discard_unused(&[])?;
        fs::write(&index, good)?;
        assert_eq!(slots.versions()?.len(), 5);

        // The version that the slot names now looks like one without a slot.
        let named = slots.lookup("Live.sims3")?.context("a save")?;
        let named = named.parent().context("a revision")?;
        let moved = slots.root.join("version-80");
        fs::rename(named, &moved)?;
        assert!(slots.discard_unused(&[]).is_err());
        assert!(old.exists() && moved.exists());
        fs::rename(moved, named)?;
        slots.discard_unused(&[])?;
        assert!(!old.exists());
        assert_slots_whole(&slots)
    }

    #[test]
    fn a_version_that_two_slots_name_stays_until_both_are_gone() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (mut slots, _) = store_with_an_old_version(tmp.path())?;
        let shared = slots.revision("Other.sims3")?;
        slots.map("Twin.sims3", Some(shared));
        slots.publish()?;
        slots.change("Other.sims3", None, false)?;
        slots.discard_unused(&[])?;
        assert_eq!(world_of(&slots, "Twin.sims3")?, b"original");
        slots.change("Twin.sims3", None, false)?;
        slots.discard_unused(&[])?;
        assert!(!slots.versions()?.contains_key(&shared));
        assert_eq!(world_of(&slots, "Live.sims3")?, b"latest");
        Ok(())
    }

    /// A panic leaves the files as a killed process does: nothing cleans up.
    #[test]
    fn a_save_killed_at_any_step_loses_no_named_save() -> Result<()> {
        for step in 0..6 {
            let tmp = tempfile::tempdir()?;
            let (mut slots, _) = store_with_an_old_version(tmp.path())?;
            let latest = slots.lookup("Live.sims3")?.context("a save")?;
            match step {
                0 => fs::create_dir(slots.root.join("version-90"))?,
                1..=3 => {
                    let left = slots.versions()?.len();
                    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        slots.publish_slot(&latest, "Live.sims3", true, |dir| {
                            let world = dir.join("world.nhd");
                            match step {
                                1 => fs::remove_file(world)?,
                                2 => fs::write(world, b"ha")?,
                                _ => fs::write(world, b"whole")?,
                            }
                            panic!("killed at step {step}")
                        })
                    }));
                    assert!(killed.is_err());
                    assert_eq!(slots.versions()?.len(), left + 1);
                }
                // The new version is whole, and then the next index too.
                _ => {
                    let revision = slots.snapshot("Live.sims3")?;
                    if step == 5 {
                        let pending = slots.root.join("slots-1.tmp");
                        fs::write(pending, format!("{{\"live.sims3\":{revision}"))?;
                    }
                }
            }
            let mut slots = Slots::open(None, slots.root.clone())?;
            slots.discard_unused(&[])?;
            assert_slots_whole(&slots).with_context(|| format!("step {step}"))?;
            assert_eq!(slots.versions()?.len(), 3, "step {step} leaves nothing");
            slots.publish_slot(&latest, "Live.sims3", true, |dir| {
                Ok(fs::write(dir.join("world.nhd"), b"next")?)
            })?;
            slots.discard_unused(&[])?;
            assert_eq!(world_of(&slots, "Live.sims3")?, b"next");
            assert_eq!(world_of(&slots, "Live.sims3.backup")?, b"latest");
        }
        Ok(())
    }

    #[test]
    fn an_unfinished_version_stays_when_it_has_a_file_of_another_origin() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (slots, _) = store_with_an_old_version(tmp.path())?;
        let latest = slots.lookup("Live.sims3")?.context("a save")?;
        let revision = slots.stage(Origin::Slot(&latest))?;
        let dir = slots.root.join(format!("version-{revision}"));
        let mine = dir.join("data.sims3/mine.txt");
        fs::write(&mine, b"mine")?;
        slots.discard_unused(&[])?;
        assert!(mine.exists());
        fs::remove_file(&mine)?;
        // It may be the only copy of the trip.
        fs::create_dir(dir.join(PREVIOUS))?;
        fs::create_dir(slots.root.join(CURRENT))?;
        slots.discard_unused(&[])?;
        assert!(dir.join(PREVIOUS).exists());
        fs::remove_dir(dir.join(PREVIOUS))?;
        slots.discard_unused(&[])?;
        assert!(!dir.exists());
        assert_slots_whole(&slots)
    }

    #[test]
    fn nothing_is_deleted_while_another_program_uses_the_store() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (slots, old) = store_with_an_old_version(tmp.path())?;
        let root = &slots.root;
        let mut held = Some(usage::join(root)?);
        let other = usage::join(root)?;
        usage::alone(root, &mut held, || slots.discard_unused(&[]))?;
        assert!(old.exists() && held.is_some());
        drop(other);
        usage::alone(root, &mut held, || {
            slots.discard_unused(&[])?;
            // A program that starts now waits for the end of the deletion.
            let root = root.clone();
            let starting = std::thread::spawn(move || usage::join(&root).map(drop));
            std::thread::sleep(Duration::from_millis(60));
            assert!(!starting.is_finished());
            Ok(())
        })?;
        assert!(!old.exists() && held.is_some());
        assert_slots_whole(&slots)
    }

    #[test]
    fn copies_renamed_and_changed_versions_are_not_ours_to_delete() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (slots, old) = store_with_an_old_version(tmp.path())?;
        let old = old.parent().context("a revision")?;
        let copy = slots.root.join("version-70");
        duplicate(old, &copy, 0)?;
        let renamed = slots.root.join("version-71");
        fs::rename(old, &renamed)?;
        // A copy put where the version was, as from a backup of the store.
        std::thread::sleep(std::time::Duration::from_millis(20));
        duplicate(&copy, old, 0)?;
        slots.discard_unused(&[])?;
        for dir in [&copy, &renamed] {
            assert_eq!(fs::read(dir.join("data.sims3/world.nhd"))?, b"old");
        }

        fs::remove_dir_all(old)?;
        fs::rename(&renamed, old)?;
        for extra in ["data.sims3/mine.txt", "mine.txt"] {
            fs::write(old.join(extra), b"mine")?;
            slots.discard_unused(&[])?;
            assert!(old.join(extra).exists());
            fs::remove_file(old.join(extra))?;
        }
        let world = old.join("data.sims3/world.nhd");
        fs::write(&world, b"longer")?;
        slots.discard_unused(&[])?;
        assert_eq!(fs::read(world)?, b"longer");
        assert_slots_whole(&slots)
    }

    #[test]
    fn a_link_in_the_store_is_neither_followed_nor_deleted() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (slots, old) = store_with_an_old_version(tmp.path())?;
        let outside = tmp.path().join("outside");
        fs::create_dir_all(outside.join("data.sims3"))?;
        fs::write(outside.join("data.sims3/world.nhd"), b"mine")?;
        let link = |at: &Path| -> Result<()> {
            let made = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .args([at, &outside])
                .output()?;
            ensure!(made.status.success(), "no junction made");
            Ok(())
        };
        link(&slots.root.join("version-70"))?;
        link(&slots.root.join("old-0000000000000007.sims3"))?;
        link(&slots.root.join("discarded-version-7"))?;
        let inside = old.join("link");
        link(&inside)?;
        slots.discard_unused(&[])?;
        assert!(old.join("world.nhd").exists(), "it holds a link");
        fs::remove_dir(&inside)?;
        slots.discard_unused(&[])?;
        assert!(!old.exists());
        assert_eq!(fs::read(outside.join("data.sims3/world.nhd"))?, b"mine");
        assert!(slots.root.join("version-70").exists());
        assert_slots_whole(&slots)
    }

    #[test]
    fn an_open_file_keeps_the_whole_version_until_a_later_save() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir()?;
        let (slots, old) = store_with_an_old_version(tmp.path())?;
        fs::write(old.join("a.package"), b"first")?;
        slots.claim(&old);
        // Read by others, read and deleted by others, and by nobody.
        for share in [1, 1 | 4, 0] {
            let open = fs::OpenOptions::new()
                .read(true)
                .share_mode(share)
                .open(old.join("world.nhd"))?;
            slots.discard_unused(&[])?;
            assert!(old.join("a.package").exists() && old.join("world.nhd").exists());
            assert_slots_whole(&slots)?;
            drop(open);
        }
        slots.discard_unused(&[])?;
        assert!(!old.exists());
        assert_slots_whole(&slots)
    }

    #[test]
    fn a_deletion_that_was_killed_is_finished_but_no_other_folder() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (slots, old) = store_with_an_old_version(tmp.path())?;
        fs::write(old.join("a.package"), b"first")?;
        slots.claim(&old);
        let old = old.parent().context("a revision")?;
        let name = old.file_name().and_then(OsStr::to_str).context("a name")?;
        let half = slots.root.join(format!("{DISCARDED}{name}"));
        fs::rename(old, &half)?;
        fs::remove_file(half.join("data.sims3/a.package"))?;
        let copy = slots.root.join("discarded-version-70");
        duplicate(&half, &copy, 0)?;
        fs::write(half.join("data.sims3/mine.txt"), b"mine")?;
        slots.discard_unused(&[])?;
        assert!(half.exists());
        fs::remove_file(half.join("data.sims3/mine.txt"))?;
        slots.discard_unused(&[])?;
        assert!(!half.exists());
        assert!(copy.join("data.sims3/world.nhd").exists());
        assert_slots_whole(&slots)
    }

    #[test]
    fn copying_and_renaming_preserve_the_real_slot_and_hide_deleted_names() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let real = tmp.path().join("Saves");
        let source = real.join("One.sims3");
        fs::create_dir_all(&source)?;
        fs::write(source.join("world.nhd"), b"old")?;
        let root = tmp.path().join("scratch");
        let mut slots = Slots::open(Some(real.clone()), root.clone())?;
        slots.change("One.sims3", Some("Two.sims3"), true)?;
        fs::write(source.join("world.nhd"), b"new")?;
        slots.change("Two.sims3", Some("Three.sims3"), false)?;
        slots.change("One.sims3", None, false)?;
        assert!(slots
            .change("Three.sims3", Some("../escape"), true)
            .is_err());
        let slots = Slots::open(Some(real), root)?;
        let mut names = vec!["One.sims3".into()];
        slots.merge(&mut names);
        assert_eq!(names, vec![OsString::from("Three.sims3")]);
        assert_eq!(
            fs::read(slots.lookup("three.sims3")?.unwrap().join("world.nhd"))?,
            b"old"
        );
        assert_eq!(fs::read(source.join("world.nhd"))?, b"new");
        Ok(())
    }

    #[test]
    fn legacy_repair_uses_the_first_free_bad_suffix() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("A.sims3");
        fs::create_dir(&source)?;
        fs::write(tmp.path().join("A.sims3.legacy"), b"legacy")?;
        fs::write(tmp.path().join("A.sims3.bad1"), b"existing")?;
        let mut slots = Slots::open(Some(tmp.path().into()), tmp.path().join("scratch"))?;
        assert!(slots.broken("A.sims3")?);
        slots.restore("A.sims3")?;
        assert!(!slots.broken("A.sims3")?);
        assert!(slots.lookup("A.sims3.bad2")?.unwrap().is_dir());
        assert_eq!(fs::read(slots.lookup("A.sims3")?.unwrap())?, b"legacy");
        assert!(source.is_dir());
        Ok(())
    }
}
