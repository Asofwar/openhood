//! Mutations of the save namespace are published as one index update.
//! Original game files are read-only. A slot copy has its own directory
//! in scratch. Rename and deletion only change the visible name map.
use anyhow::{ensure, Context, Result};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

static SERIAL: Mutex<()> = Mutex::new(());

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Entry {
    name: String,
    revision: Option<u64>,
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

impl Slots {
    fn load() -> Result<Self> {
        let dir = |key| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let scratch = dir("OPENHOOD_BOOT_SCRATCH").context("missing scratch for save changes")?;
        Self::open(
            dir("OPENHOOD_USER_DIR").map(|d| d.join("Saves")),
            scratch.join("saved-slots"),
        )
    }

    fn open(installed: Option<PathBuf>, root: PathBuf) -> Result<Self> {
        let entries = if kind(&root)?.is_some() {
            let index = root.join("slots.json");
            match kind(&index)? {
                Some(false) => serde_json::from_slice(&fs::read(index)?)?,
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
    /// The caller holds `SERIAL`.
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
                fs::rename(old, &current)?;
                return Ok(Some(current));
            }
        }
        Ok(None)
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
            fs::rename(&pending, self.root.join("slots.json"))?;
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

    fn snapshot_from(&self, source: &Path) -> Result<u64> {
        fs::create_dir_all(&self.root)?;
        ensure!(
            !self
                .root
                .canonicalize()?
                .starts_with(source.canonicalize()?),
            "scratch inside source"
        );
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
            if let Err(e) = duplicate(source, &data, 0) {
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
        ensure!(component(name) && is_slot(name), "invalid save destination");
        ensure!(kind(source)? == Some(true), "missing input world directory");
        let revision = self.snapshot_from(source)?;
        let dir = self.root.join(format!("version-{revision}"));
        let staged = dir.join("data.sims3");
        let result = (|| -> Result<PathBuf> {
            change(&staged)?;
            if name.eq_ignore_ascii_case(CURRENT) {
                let current = self.root.join(CURRENT);
                let old = dir.join(PREVIOUS);
                if let Some(is_dir) = kind(&current)? {
                    ensure!(is_dir, "unexpected current-game file");
                    fs::rename(&current, &old)?;
                }
                if let Err(error) = fs::rename(&staged, &current) {
                    if kind(&old)?.is_some() {
                        fs::rename(&old, &current).context("restore previous current game")?;
                    }
                    return Err(error.into());
                }
                return Ok(current);
            }
            let previous_entries = self.entries.clone();
            if backup {
                // The explicitly opened slot can live outside UserDir/Saves.
                let previous = if !self.entries.contains_key(&name.to_lowercase())
                    && source
                        .file_name()
                        .is_some_and(|leaf| leaf.eq_ignore_ascii_case(name))
                {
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
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    i8::from(
        Slots::load()
            .and_then(|mut s| operation(&mut s))
            .unwrap_or(false),
    )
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

pub(crate) fn delete(name: Option<OsString>) -> i8 {
    let Some(name) = name.as_deref().and_then(OsStr::to_str) else {
        return 0;
    };
    run(|s| s.change(name, None, false).map(|()| true))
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
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let root = Slots::load()?.root;
    reset_working_directory(&root, guid)
}

fn reset_working_directory(root: &Path, guid: u64) -> Result<Option<(PathBuf, PathBuf)>> {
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
        fs::rename(&current, &previous)?;
        moved = true;
    }
    if let Err(error) = fs::create_dir(current.as_path()) {
        if moved {
            fs::rename(&previous, &current)?;
        }
        return Err(error.into());
    }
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

fn is_slot(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("sims3"))
}

pub(crate) fn slot_name(name: &OsStr) -> Option<std::borrow::Cow<'_, str>> {
    let value = if crate::save_handles::configured_slot_matches(name) {
        Path::new(name).file_name()?.to_str()?
    } else {
        name.to_str()?
    };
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
        if kind(&path)?.is_some() {
            return slots.current();
        }
        // A save of this process may be replacing it right now.
        let _guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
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
    if configured && !slots.entries.contains_key(&leaf.to_lowercase()) {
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
    source: &Path,
    name: &OsStr,
    write: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let _guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let name = slot_name(name).context("invalid destination slot")?;
    Slots::load()?.publish_slot(source, &name, true, write)
}

/// Metadata arrives after the world save. Preserve the world backup and
/// publish a second private revision with the updated menu information.
pub(crate) fn metadata(name: &OsStr, change: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let _guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let source = find(name, Slots::current).context("save metadata has no destination")?;
    let name = slot_name(name).context("invalid metadata slot")?;
    Slots::load()?.publish_slot(&source, &name, false, change)?;
    Ok(())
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
        let (active, previous) = reset_working_directory(&slots.root, 9)?.unwrap();
        assert_eq!(active, travel);
        assert_eq!(fs::read(previous.join("away.nhd"))?, b"travel");
        assert!(fs::read_dir(&active)?.next().is_none());
        assert_eq!(reset_working_directory(&slots.root, 10)?, None);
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
