//! Local cache of the rewritten script assemblies.
//!
//! Rewriting takes most of the time before the managed boot, and its result
//! depends only on its inputs. An entry holds those inputs in full, and a hit
//! needs every byte of them to be the same: the game and mod images in load
//! order, oh-compat, Mono.Cecil, the native aliases, the framework files Cecil
//! reads and the program that drives the rewrite. Entries stay on the user's
//! computer, like the other caches.

use std::{
    ffi::OsString,
    fs,
    hash::Hasher,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Selects the directory; `off` disables the cache.
/// The default is `%LOCALAPPDATA%\openhood\rewritten`.
pub(crate) const DIRECTORY_ENV: &str = "OPENHOOD_REWRITE_CACHE";

/// Names the layout of an entry. Raise it with every change of the layout.
const MAGIC: &[u8; 8] = b"OHREWR01";
const HEADER: usize = MAGIC.len() + 8;
const EXTENSION: &str = "rewritten";
/// An entry is about 70 MB. Two let a player switch a mod on and off.
const KEPT_ENTRIES: usize = 2;
/// A temporary file of this age belongs to a program that crashed.
const ABANDONED: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) struct RewriteCache {
    directory: PathBuf,
}

impl RewriteCache {
    pub(crate) fn from_env() -> Option<Self> {
        directory(
            std::env::var_os(DIRECTORY_ENV),
            std::env::var_os("LOCALAPPDATA"),
        )
        .map(Self::new)
    }

    pub(crate) fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// The output that [`Self::store`] kept for exactly these inputs.
    /// An entry that is missing, damaged or of other inputs gives nothing.
    pub(crate) fn load(&self, inputs: &[&[u8]]) -> Option<Vec<Vec<u8>>> {
        let mut entry = Vec::new();
        fs::File::open(self.path(inputs))
            .and_then(|mut file| file.read_to_end(&mut entry))
            .ok()?;
        let (header, body) = entry.split_at_checked(HEADER)?;
        let (magic, sum) = header.split_at(MAGIC.len());
        if magic != MAGIC || sum != checksum(body).to_le_bytes() {
            return None;
        }
        let mut body = body;
        // Without the number, fewer inputs would fit the start of a longer list.
        if take(&mut body)? != count(inputs) {
            return None;
        }
        for input in inputs {
            if take(&mut body)? != *input {
                return None;
            }
        }
        let mut output = Vec::new();
        while !body.is_empty() {
            output.push(take(&mut body)?.to_vec());
        }
        Some(output)
    }

    /// Replaces the entry of these inputs. A crash leaves the old entry or none.
    pub(crate) fn store(&self, inputs: &[&[u8]], output: &[&[u8]]) -> io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        let mut body = Vec::new();
        let count = count(inputs);
        for block in [&count[..]].iter().chain(inputs).chain(output) {
            body.extend_from_slice(&(block.len() as u64).to_le_bytes());
            body.extend_from_slice(block);
        }
        let path = self.path(inputs);
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let written = fs::File::create(&temporary).and_then(|mut file| {
            file.write_all(MAGIC)?;
            file.write_all(&checksum(&body).to_le_bytes())?;
            file.write_all(&body)?;
            // The name must not reach the disk before the content.
            file.sync_all()
        });
        if let Err(error) = written.and_then(|()| fs::rename(&temporary, &path)) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        self.prune(&path);
        Ok(())
    }

    /// The name only finds an entry. Its content decides whether it fits.
    fn path(&self, inputs: &[&[u8]]) -> PathBuf {
        let mut hasher = hasher();
        for input in inputs {
            hasher.write_usize(input.len());
            hasher.write(input);
        }
        self.directory
            .join(format!("{:016x}.{EXTENSION}", hasher.finish()))
    }

    fn prune(&self, stored: &Path) {
        let Ok(files) = fs::read_dir(&self.directory) else {
            return;
        };
        let mut entries = Vec::new();
        for file in files.flatten() {
            let path = file.path();
            let Ok(modified) = file.metadata().and_then(|data| data.modified()) else {
                continue;
            };
            match path.extension().and_then(|extension| extension.to_str()) {
                Some(EXTENSION) if path != stored => entries.push((modified, path)),
                Some("tmp")
                    if SystemTime::now()
                        .duration_since(modified)
                        .is_ok_and(|age| age > ABANDONED) =>
                {
                    let _ = fs::remove_file(path);
                }
                _ => {}
            }
        }
        entries.sort();
        let surplus = (entries.len() + 1).saturating_sub(KEPT_ENTRIES);
        for (_, path) in entries.into_iter().take(surplus) {
            let _ = fs::remove_file(path);
        }
    }
}

fn directory(configured: Option<OsString>, local: Option<OsString>) -> Option<PathBuf> {
    match configured.filter(|value| !value.is_empty()) {
        Some(value) if value == "off" => None,
        Some(value) => Some(value.into()),
        None => local
            .filter(|value| !value.is_empty())
            .map(|local| Path::new(&local).join("openhood").join("rewritten")),
    }
}

fn count(inputs: &[&[u8]]) -> [u8; 8] {
    (inputs.len() as u64).to_le_bytes()
}

/// Takes one block with its length off the front.
fn take<'a>(body: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (length, rest) = body.split_at_checked(8)?;
    let length = u64::from_le_bytes(length.try_into().ok()?);
    let (block, rest) = rest.split_at_checked(usize::try_from(length).ok()?)?;
    *body = rest;
    Some(block)
}

fn hasher() -> std::collections::hash_map::DefaultHasher {
    std::collections::hash_map::DefaultHasher::new()
}

/// Finds torn and damaged files. Another Rust release may compute another
/// value, which only costs one rewrite.
fn checksum(body: &[u8]) -> u64 {
    let mut hasher = hasher();
    hasher.write(body);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUTS: [&[u8]; 3] = [b"image", b"", b"compat"];
    const OUTPUT: [&[u8]; 2] = [b"state", b"rewritten image"];

    fn cache() -> (tempfile::TempDir, RewriteCache) {
        let directory = tempfile::tempdir().unwrap();
        let cache = RewriteCache::new(directory.path().join("rewritten"));
        (directory, cache)
    }

    fn files(cache: &RewriteCache) -> Vec<PathBuf> {
        fs::read_dir(&cache.directory)
            .unwrap()
            .map(|file| file.unwrap().path())
            .collect()
    }

    #[test]
    fn an_entry_returns_what_was_stored_for_its_inputs() {
        let (_directory, cache) = cache();
        assert_eq!(cache.load(&INPUTS), None);
        cache.store(&INPUTS, &OUTPUT).unwrap();
        assert_eq!(cache.load(&INPUTS).unwrap(), OUTPUT);
        assert_eq!(files(&cache).len(), 1, "no temporary file stays");
    }

    #[test]
    fn every_input_decides_whether_an_entry_fits() {
        let (_directory, cache) = cache();
        cache.store(&INPUTS, &OUTPUT).unwrap();
        let changed: [&[&[u8]]; 6] = [
            &[b"imagE", b"", b"compat"],
            &[b"image", b"x", b"compat"],
            &[b"image", b"", b"compat2"],
            &[b"compat", b"", b"image"],
            &[b"image", b"compat"],
            &[b"image", b""],
        ];
        for inputs in changed {
            assert_eq!(cache.load(inputs), None, "{inputs:?}");
            // Not even an entry under the right name counts.
            fs::copy(cache.path(&INPUTS), cache.path(inputs)).unwrap();
            assert_eq!(cache.load(inputs), None, "{inputs:?} under its name");
        }
    }

    #[test]
    fn a_damaged_entry_is_not_used_and_is_replaced() {
        let (_directory, cache) = cache();
        cache.store(&INPUTS, &OUTPUT).unwrap();
        let path = cache.path(&INPUTS);
        let whole = fs::read(&path).unwrap();
        for length in 0..whole.len() {
            fs::write(&path, &whole[..length]).unwrap();
            assert_eq!(cache.load(&INPUTS), None, "cut to {length} bytes");
        }
        for index in 0..whole.len() {
            let mut damaged = whole.clone();
            damaged[index] ^= 1;
            fs::write(&path, damaged).unwrap();
            assert_eq!(cache.load(&INPUTS), None, "byte {index}");
        }
        // A computer that crashes can leave the full length without the content.
        fs::write(&path, vec![0; whole.len()]).unwrap();
        assert_eq!(cache.load(&INPUTS), None);
        cache.store(&INPUTS, &OUTPUT).unwrap();
        assert_eq!(cache.load(&INPUTS).unwrap(), OUTPUT);
    }

    #[test]
    fn a_failed_write_leaves_no_entry() {
        let (_directory, cache) = cache();
        fs::write(&cache.directory, b"a file where the folder belongs").unwrap();
        assert!(cache.store(&INPUTS, &OUTPUT).is_err());
        assert_eq!(cache.load(&INPUTS), None);
    }

    #[test]
    fn old_entries_and_abandoned_files_make_room() {
        let (_directory, cache) = cache();
        let age = |path: &Path, hours: u64| {
            let file = fs::File::options().write(true).open(path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(hours * 60 * 60))
                .unwrap();
        };
        let inputs: [&[&[u8]]; 3] = [&[b"1"], &[b"2"], &[b"3"]];
        cache.store(inputs[0], &OUTPUT).unwrap();
        age(&cache.path(inputs[0]), 2);
        cache.store(inputs[1], &OUTPUT).unwrap();
        age(&cache.path(inputs[1]), 1);
        let [crashed, running, other] = ["1.7.tmp", "2.8.tmp", "notes.txt"].map(|name| {
            let path = cache.directory.join(name);
            fs::write(&path, b"").unwrap();
            path
        });
        age(&crashed, 48);
        cache.store(inputs[2], &OUTPUT).unwrap();
        assert_eq!(cache.load(inputs[0]), None);
        assert!(cache.load(inputs[1]).is_some());
        assert!(cache.load(inputs[2]).is_some());
        assert!(!crashed.exists() && running.exists() && other.exists());
    }

    #[test]
    fn the_folder_is_beside_the_other_caches_unless_configured() {
        let local = || Some(OsString::from("local"));
        let default = Path::new("local").join("openhood").join("rewritten");
        assert_eq!(directory(None, local()), Some(default.clone()));
        assert_eq!(directory(Some("".into()), local()), Some(default));
        assert_eq!(directory(Some("own".into()), local()), Some("own".into()));
        assert_eq!(directory(Some("off".into()), local()), None);
        assert_eq!(directory(None, None), None);
    }
}
