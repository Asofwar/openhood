//! Virtual file system: merges base game, expansion and user packages into one TGI key space with override priority.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::SystemTime,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{IndexEntry, Package, Tgi};
use rayon::prelude::*;
use walkdir::WalkDir;

mod cache;
mod install;

pub use install::{find_world, GameInstall};

/// One package or a directory of packages with a common override priority.
#[derive(Clone, Debug, Hash)]
pub struct Source {
    path: PathBuf,
    priority: i32,
    label: String,
    /// Whether a package that cannot be opened is left out, not an error.
    optional: bool,
}

/// The label of the store content. The game mounts it as one database.
const STORE: &str = "DCCache";

/// The label of the packages in the mod folder.
const MODS: &str = "Mods";

impl Source {
    /// Creates a source. Higher priorities override lower priorities; among
    /// equal ones the source given first wins, as the package the game
    /// mounted first does.
    pub fn new(path: impl Into<PathBuf>, priority: i32) -> Self {
        let path = path.into();
        let label = path.display().to_string();
        Self {
            path,
            priority,
            label,
            optional: false,
        }
    }

    /// Returns the package or directory path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the priority used for overrides.
    pub fn priority(&self) -> i32 {
        self.priority
    }
}

/// Bit 27 separates a group, and for a few types an instance, from its pair.
const PAIR_BIT: u32 = 0x0800_0000;

/// Types whose paired key flips the bit in a small instance as well: VPXY,
/// MODL, MLOD and two types without a name here.
const PAIRED_INSTANCE_TYPES: [u32; 5] = [
    0x7368_84f1,
    0x0166_1233,
    0x01d1_0f34,
    0x94c5_d14a,
    0x00ae_6c67,
];

/// The only other key that can stand in for `key` in a lookup: the same key
/// with bit 27 of the group flipped, and for the model types bit 27 of an
/// instance below it as well. A group with a top nibble has no pair.
pub fn paired_key(key: Tgi) -> Option<Tgi> {
    if key.group & 0xf000_0000 != 0 {
        return None;
    }
    let small = key.instance < u64::from(PAIR_BIT);
    let instance = if small && PAIRED_INSTANCE_TYPES.contains(&key.type_id) {
        key.instance ^ u64::from(PAIR_BIT)
    } else {
        key.instance
    };
    Some(Tgi {
        group: key.group ^ PAIR_BIT,
        instance,
        ..key
    })
}

/// The error for a resource that no package of a [`Vfs`] has, not even under
/// its paired key. The packages of an open VFS stay the same, so another
/// attempt cannot find it either.
#[derive(Debug)]
pub struct Absent(pub Tgi);

impl std::fmt::Display for Absent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no package has {}", self.0)
    }
}

impl std::error::Error for Absent {}

/// A resource selected by the VFS index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceRef {
    tgi: Tgi,
    package: u32,
    entry: u32,
}

impl ResourceRef {
    /// Returns the key of the indexed resource.
    pub fn tgi(&self) -> Tgi {
        self.tgi
    }
}

#[derive(PartialEq, Eq, Debug)]
struct Stamp {
    size: u64,
    modified: SystemTime,
}

impl Stamp {
    fn read(path: &Path) -> Result<Self> {
        let metadata =
            fs::metadata(path).with_context(|| format!("cannot stat {}", path.display()))?;
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified()?,
        })
    }
}

/// An XML document of the scripts.
const DOCUMENT: u32 = 0x0333_406C;
/// A settings file, such as `Sea.ini`.
const SETTINGS: u32 = 0x1F88_6EAD;
/// Type and group of the pictures with the colors of the sky by the hour.
const SKY_COLORS: (u32, u32) = (0x00B2_D882, 0x0076_A684);

struct File {
    path: PathBuf,
    label: String,
    stamp: Stamp,
    priority: i32,
    optional: bool,
    package: OnceLock<Package>,
}

impl File {
    /// Whether the resource is one that only the world of this file has. The
    /// game mounts a world while it is played and no other world beside it,
    /// so that a document or the sky of one town must not answer in the next one.
    fn keeps_to_itself(&self, key: &Tgi) -> bool {
        let kept =
            matches!(key.type_id, DOCUMENT | SETTINGS) || (key.type_id, key.group) == SKY_COLORS;
        kept && self
            .path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("world"))
    }

    fn open(&self) -> Result<Package> {
        ensure!(
            Stamp::read(&self.path)? == self.stamp,
            "package changed: {}",
            self.path.display()
        );
        name_download(&self.path);
        let package = Package::open(&self.path)
            .with_context(|| format!("cannot read {}", self.path.display()))?;
        ensure!(
            Stamp::read(&self.path)? == self.stamp,
            "package changed: {}",
            self.path.display()
        );
        Ok(package)
    }
}

/// A resource found by a [`Vfs`], read when its bytes are needed.
#[derive(Clone, Debug)]
pub struct StoredResource {
    package: Package,
    entry: IndexEntry,
}

impl StoredResource {
    /// The bytes, borrowed from the package when it stores them plain.
    pub fn read(&self) -> Result<Cow<'_, [u8]>> {
        self.package
            .read(&self.entry)
            .with_context(|| format!("cannot read {}", self.entry.tgi))
    }
}

/// An ordered index over package data. Packages are loaded lazily for resource reads.
pub struct Vfs {
    files: Vec<File>,
    rows: Vec<ResourceRef>,
    shadowed: OnceLock<Vec<ResourceRef>>,
    overrides: usize,
    package_counts: BTreeMap<String, usize>,
    cache_hit: bool,
}

impl Vfs {
    /// Builds an index or loads a valid cache from the user's cache directory.
    pub fn new(sources: Vec<Source>) -> Result<Self> {
        Self::open_default(&sources, false)
    }

    /// Forces an index rebuild and refreshes the cache in the user's cache directory.
    pub fn rebuild(sources: Vec<Source>) -> Result<Self> {
        Self::open_default(&sources, true)
    }

    /// Uses a caller-specified cache file.
    pub fn with_cache(sources: Vec<Source>, path: &Path) -> Result<Self> {
        Self::open(&sources, Some(path), false)
    }

    /// Forces a rebuild and refreshes a caller-specified cache file.
    pub fn rebuild_with_cache(sources: Vec<Source>, path: &Path) -> Result<Self> {
        Self::open(&sources, Some(path), true)
    }

    fn open_default(sources: &[Source], refresh: bool) -> Result<Self> {
        let mut hasher = DefaultHasher::new();
        sources.hash(&mut hasher);
        let path = dirs::cache_dir().map(|root| {
            root.join("openhood")
                .join(format!("vfs-{:016x}.idx", hasher.finish()))
        });
        Self::open(sources, path.as_deref(), refresh)
    }

    fn open(sources: &[Source], path: Option<&Path>, refresh: bool) -> Result<Self> {
        // The index is that of the packages that open now, so that a mod held
        // by another program costs neither its keys nor the stored index.
        let files = open_optional(collect_files(sources)?)?;
        let manifest = cache::manifest(&files);
        if let Some(path) = path.filter(|_| !refresh) {
            if let Ok((rows, overrides)) = cache::load(path, &manifest, files.len()) {
                return Ok(Self {
                    package_counts: package_counts(&files),
                    files,
                    rows,
                    overrides,
                    cache_hit: true,
                    shadowed: OnceLock::new(),
                });
            }
        }
        let (rows, overrides) = build_index(&files)?;
        if let Some(path) = path {
            cache::save(path, &manifest, &rows, overrides)
                .with_context(|| format!("cannot save VFS cache {}", path.display()))?;
        }
        Ok(Self {
            package_counts: package_counts(&files),
            files,
            rows,
            overrides,
            cache_hit: false,
            shadowed: OnceLock::new(),
        })
    }

    /// Finds the winning resource for a key.
    pub fn get(&self, tgi: &Tgi) -> Option<ResourceRef> {
        self.rows
            .binary_search_by_key(tgi, |row| row.tgi)
            .ok()
            .map(|index| self.rows[index])
    }

    /// Finds the resource a lookup of the key opens, by the rule of the
    /// original's resource manager: the exact key if any package has it,
    /// otherwise its [`paired_key`]. A load and an existence check both
    /// follow this rule; see `docs/formats/resource-lookup.md`.
    pub fn find(&self, tgi: &Tgi) -> Option<ResourceRef> {
        self.get(tgi)
            .or_else(|| paired_key(*tgi).and_then(|pair| self.get(&pair)))
    }

    /// Iterates over every winning resource in key order.
    pub fn iter(&self) -> impl Iterator<Item = ResourceRef> + '_ {
        self.rows.iter().copied()
    }

    /// Returns the winning package path and source label for an indexed resource.
    pub fn source(&self, resource: &ResourceRef) -> Option<(&Path, &str)> {
        if self.get(&resource.tgi) != Some(*resource) {
            return None;
        }
        let file = self.files.get(resource.package as usize)?;
        Some((&file.path, &file.label))
    }

    /// Reads the winning resource, borrowing uncompressed data when possible.
    ///
    /// References are valid for the VFS that issued them.
    pub fn read(&self, resource: &ResourceRef) -> Result<Cow<'_, [u8]>> {
        ensure!(
            self.get(&resource.tgi) == Some(*resource),
            "resource is not in this VFS"
        );
        self.read_indexed(resource)
    }

    /// Whether the winning package only marks the resource as removed, as the
    /// patches do. The key stays in the index and hides the older copies, but
    /// [`Self::read`] fails.
    pub fn is_removed(&self, resource: &ResourceRef) -> Result<bool> {
        Ok(!self.locate(resource)?.2.has_stream())
    }

    /// The resource to read later, apart from this VFS. It shares the open
    /// package. A removed copy is an error here already.
    pub fn stored(&self, resource: &ResourceRef) -> Result<StoredResource> {
        ensure!(
            self.get(&resource.tgi) == Some(*resource),
            "resource is not in this VFS"
        );
        let (_, package, entry) = self.locate(resource)?;
        if !entry.has_stream() {
            return Err(oh_dbpf::DbpfError::NoResourceStream(entry.tgi).into());
        }
        Ok(StoredResource {
            package: package.clone(),
            entry: entry.clone(),
        })
    }

    fn read_indexed(&self, resource: &ResourceRef) -> Result<Cow<'_, [u8]>> {
        let (file, package, entry) = self.locate(resource)?;
        package
            .read(entry)
            .with_context(|| format!("cannot read {} from {}", entry.tgi, file.path.display()))
    }

    fn locate(&self, resource: &ResourceRef) -> Result<(&File, &Package, &IndexEntry)> {
        let file = &self.files[resource.package as usize];
        let package = match file.package.get() {
            Some(package) => package,
            None => {
                let opened = file.open()?;
                file.package.get_or_init(|| opened)
            }
        };
        let entry = package
            .entries()
            .get(resource.entry as usize)
            .filter(|entry| entry.tgi == resource.tgi)
            .context("cached resource does not match its package index")?;
        Ok((file, package, entry))
    }

    // The normal cache stores only winners. Defer the second index until
    // a caller explicitly asks for package copies. Open one index at a time
    // and do not decompress anything while enumerating the shadowed rows.
    fn other_sources(&self, key: &Tgi) -> Result<&[ResourceRef]> {
        let Some(winner) = self.get(key) else {
            return Ok(&[]);
        };
        if self.overrides == 0 || winner.package == 0 {
            return Ok(&[]);
        }
        if self.shadowed.get().is_none() {
            let mut others = Vec::new();
            for (package, file) in self.files.iter().enumerate().rev() {
                let opened;
                let archive = if let Some(known) = file.package.get() {
                    known
                } else {
                    let Some(package) = kept(file.optional, &file.path, file.open())? else {
                        continue;
                    };
                    opened = package;
                    &opened
                };
                for (entry, node) in archive.entries().iter().enumerate() {
                    let tgi = node.tgi;
                    if file.keeps_to_itself(&tgi) {
                        continue;
                    }
                    if self
                        .get(&tgi)
                        .is_some_and(|first| first.package > package as u32)
                    {
                        others.push(ResourceRef {
                            tgi,
                            package: package as u32,
                            entry: entry as u32,
                        });
                    }
                }
            }
            others.sort_unstable_by_key(|row| (row.tgi, Reverse(row.package), row.entry));
            // A resource database can occur at most once in the result,
            // even if its physical package has duplicate index entries. The
            // files of the store are one database.
            let store = |row: &ResourceRef| self.files[row.package as usize].label == STORE;
            others.retain(|row| {
                !store(row) || !self.get(&row.tgi).is_some_and(|winner| store(&winner))
            });
            others.dedup_by(|row, kept| {
                row.tgi == kept.tgi && (row.package == kept.package || store(row) && store(kept))
            });
            let _ = self.shadowed.set(others);
        }
        let rows = self.shadowed.get().context("missing resource copy index")?;
        let first = rows.partition_point(|r| r.tgi < *key);
        let end = rows.partition_point(|r| r.tgi <= *key);
        Ok(&rows[first..end])
    }

    /// A database checksum can cover all its resources only if its
    /// own source still supplies every complete key in that package.
    pub fn package_wins_all(&self, key: &Tgi) -> Result<bool> {
        let Some(owner) = self.get(key) else {
            return Ok(false);
        };
        let file = &self.files[owner.package as usize];
        let opened;
        let archive = if let Some(value) = file.package.get() {
            value
        } else {
            opened = file.open()?;
            &opened
        };
        Ok(archive
            .entries()
            .iter()
            .all(|e| self.get(&e.tgi).is_some_and(|r| r.package == owner.package)))
    }

    /// Tests the source labels of the winning and shadowed entries for one key.
    /// The common hit avoids constructing the secondary index.
    pub fn has_source(&self, key: &Tgi, matches: impl Fn(&str) -> bool) -> Result<bool> {
        let Some(winner) = self.get(key) else {
            return Ok(false);
        };
        if matches(&self.files[winner.package as usize].label) {
            return Ok(true);
        }
        Ok(self
            .other_sources(key)?
            .iter()
            .any(|row| matches(&self.files[row.package as usize].label)))
    }

    /// Number of mounted databases containing this complete key: every package
    /// is one, and the whole store is one. A deletion
    /// marker has an index entry even though there is no readable stream.
    pub fn copy_count(&self, key: &Tgi) -> Result<usize> {
        Ok(usize::from(self.get(key).is_some()) + self.other_sources(key)?.len())
    }

    /// Read one package in descending precedence, with the winner at zero.
    /// A missing stream never falls through to another package.
    pub fn read_copy(&self, key: &Tgi, index: usize) -> Result<Option<Cow<'_, [u8]>>> {
        let item = if index == 0 {
            self.get(key)
        } else {
            self.other_sources(key)?.get(index - 1).copied()
        };
        item.as_ref()
            .map(|entry| self.read_indexed(entry))
            .transpose()
    }

    /// Iterates over winning resources of the requested type in key order.
    pub fn iter_type(&self, type_id: u32) -> impl Iterator<Item = ResourceRef> + '_ {
        let start = self.rows.partition_point(|row| row.tgi.type_id < type_id);
        self.rows[start..]
            .iter()
            .copied()
            .take_while(move |row| row.tgi.type_id == type_id)
    }

    /// Winning resources of a type and instance in any group, ordered as a
    /// search through the mounted packages would meet them: from the
    /// highest-priority package down, and in index order within a package.
    pub fn instance_matches(&self, type_id: u32, instance: u64) -> Vec<ResourceRef> {
        let mut matches: Vec<_> = self
            .iter_type(type_id)
            .filter(|row| row.tgi.instance == instance)
            .collect();
        matches.sort_unstable_by_key(|row| (Reverse(row.package), row.entry));
        matches
    }

    /// Winning resources of a type in the order a search through the
    /// mounted packages meets their keys: from the highest-priority package
    /// down, and in index order within a package.
    pub fn type_by_precedence(&self, type_id: u32) -> Vec<ResourceRef> {
        let mut matches: Vec<_> = self.iter_type(type_id).collect();
        matches.sort_unstable_by_key(|row| (Reverse(row.package), row.entry));
        matches
    }

    /// Visits every mounted copy of a resource type, including shadowed keys.
    ///
    /// The visitor receives the source priority, the exact key and bytes or a
    /// resource read error. An unopened package is held only during its visit,
    /// and one of the player that no longer opens is left out.
    pub fn visit_physical_type(
        &self,
        type_id: u32,
        mut visit: impl FnMut(i32, Tgi, Result<Cow<'_, [u8]>>),
    ) -> Result<()> {
        for file in &self.files {
            let opened;
            let package = if let Some(package) = file.package.get() {
                package
            } else {
                let Some(package) = kept(file.optional, &file.path, file.open())? else {
                    continue;
                };
                opened = package;
                &opened
            };
            for entry in package
                .entries()
                .iter()
                .filter(|entry| entry.tgi.type_id == type_id)
            {
                visit(
                    file.priority,
                    entry.tgi,
                    package.read(entry).map_err(Into::into),
                );
            }
        }
        Ok(())
    }

    /// Returns the number of unique keys.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Reports whether there are no indexed keys.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Returns the number of entries hidden by another entry with the same key.
    pub fn overrides(&self) -> usize {
        self.overrides
    }

    /// Returns the number of distinct packages selected per source label.
    pub fn package_counts(&self) -> &BTreeMap<String, usize> {
        &self.package_counts
    }

    /// Reports whether this instance loaded a valid disk cache.
    pub fn cache_hit(&self) -> bool {
        self.cache_hit
    }
}

fn package_counts(files: &[File]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for file in files {
        *counts.entry(file.label.clone()).or_default() += 1;
    }
    counts
}

fn collect_files(sources: &[Source]) -> Result<Vec<File>> {
    let mut owners = HashMap::new();
    for (source_id, source) in sources.iter().enumerate() {
        let path = source
            .path
            .canonicalize()
            .with_context(|| format!("cannot resolve {}", source.path.display()));
        let Some(path) = kept(source.optional, &source.path, path)? else {
            continue;
        };
        if path.is_dir() {
            for path in find_packages(&path)? {
                assign(&mut owners, path, source.priority, source_id);
            }
        } else {
            ensure!(
                path.is_file(),
                "not a package or directory: {}",
                path.display()
            );
            assign(&mut owners, path, source.priority, source_id);
        }
    }
    // The last file wins.
    let mut ordered: Vec<_> = owners.into_iter().collect();
    ordered.sort_by_cached_key(|(path, rule)| (*rule, Reverse(mount_order(path))));

    let mut files = Vec::with_capacity(ordered.len());
    for (path, (priority, Reverse(source_id))) in ordered {
        let source = &sources[source_id];
        let Some(stamp) = kept(source.optional, &path, Stamp::read(&path))? else {
            continue;
        };
        files.push(File {
            stamp,
            path,
            label: source.label.clone(),
            priority,
            optional: source.optional,
            package: OnceLock::new(),
        });
    }
    Ok(files)
}

fn assign(
    owners: &mut HashMap<PathBuf, (i32, Reverse<usize>)>,
    path: PathBuf,
    priority: i32,
    source_id: usize,
) {
    let rule = (priority, Reverse(source_id));
    let owner = owners.entry(path).or_insert(rule);
    *owner = (*owner).max(rule);
}

/// The order in which a wildcard of the game's configuration meets the
/// packages: that of an NTFS directory, by name without regard to case. The
/// path itself decides where a file system tells the cases apart.
fn mount_order(path: &Path) -> (Vec<String>, PathBuf) {
    let names = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_uppercase())
        .collect();
    (names, path.to_owned())
}

fn find_packages(path: &Path) -> Result<Vec<PathBuf>> {
    Ok(by_name(walk_packages(path).collect::<Result<_, _>>()?))
}

/// The order decides which of two equal files wins, and not every file
/// system lists a directory by name.
fn by_name(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort_by_cached_key(|path| mount_order(path));
    paths
}

/// The packages under a folder of the player, without the folders that
/// cannot be read.
fn find_user_packages(path: &Path) -> Vec<PathBuf> {
    let readable = walk_packages(path).filter_map(|item| {
        item.map_err(|error| log_once(format!("VFS_FOLDER_SKIPPED error={error}")))
            .ok()
    });
    by_name(readable.collect())
}

fn walk_packages(path: &Path) -> impl Iterator<Item = walkdir::Result<PathBuf>> {
    WalkDir::new(path)
        .follow_root_links(false)
        .into_iter()
        .filter(|item| item.as_ref().map_or(true, is_package))
        .map(|item| item.map(walkdir::DirEntry::into_path))
}

fn is_package(item: &walkdir::DirEntry) -> bool {
    item.file_type().is_file()
        && item.path().extension().is_some_and(|ext| {
            ["package", "world", "dbc"]
                .iter()
                .any(|wanted| ext.eq_ignore_ascii_case(wanted))
        })
}

/// Writes the line on its first occurrence: every mount of a process meets
/// the same faults.
pub fn log_once(line: String) {
    static WRITTEN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if let Ok(mut written) = WRITTEN.lock() {
        if !written.contains(&line) {
            eprintln!("{line}");
            written.insert(line);
        }
    }
}

/// Whether reading a file with these Windows attributes first fetches it: it
/// is offline, or a cloud folder keeps only its name here.
fn is_remote(attributes: u32) -> bool {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x0004_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    attributes & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

/// Names a file that the next read has to download. The read waits for it, so
/// that a start may stand still here.
fn name_download(path: &Path) {
    #[cfg(windows)]
    if let Ok(metadata) = fs::metadata(path) {
        use std::os::windows::fs::MetadataExt;
        if is_remote(metadata.file_attributes()) {
            log_once(format!(
                "VFS_FILE_DOWNLOAD path={:?} bytes={}",
                path.display().to_string(),
                metadata.len()
            ));
        }
    }
    #[cfg(not(windows))]
    let _ = (path, is_remote);
}

/// The value, or nothing for a package of the player that is out of reach.
/// The game goes on without such a package.
fn kept<T>(optional: bool, path: &Path, value: Result<T>) -> Result<Option<T>> {
    match value {
        Err(error) if optional => {
            log_once(format!(
                "VFS_PACKAGE_SKIPPED path={:?} error={error:#}",
                path.display().to_string()
            ));
            Ok(None)
        }
        value => value.map(Some),
    }
}

/// Leaves out the packages of the player that do not open. The mods stay
/// open, so that a copy chosen here can be read to the end of the session. The
/// game opens a package on first use and closes a small one that is idle. The
/// engine writes to some of the other files, so that these are closed again.
fn open_optional(files: Vec<File>) -> Result<Vec<File>> {
    let opened: Vec<_> = files
        .par_iter()
        .map(|file| file.optional.then(|| file.open()))
        .collect();
    let mut present = Vec::with_capacity(files.len());
    for (file, package) in files.into_iter().zip(opened) {
        if let Some(package) = package {
            let Some(package) = kept(true, &file.path, package)? else {
                continue;
            };
            if file.label == MODS {
                let _ = file.package.set(package);
            }
        }
        present.push(file);
    }
    Ok(present)
}

fn build_index(files: &[File]) -> Result<(Vec<ResourceRef>, usize)> {
    ensure!(u32::try_from(files.len()).is_ok(), "too many packages");
    let indices: Vec<Result<Vec<(u32, Tgi)>>> = files
        .par_iter()
        .map(|file| {
            let opened;
            let package = match file.package.get() {
                Some(package) => package,
                None => {
                    opened = file.open()?;
                    &opened
                }
            };
            let entries = package.entries();
            ensure!(
                u32::try_from(entries.len()).is_ok(),
                "too many entries in {}",
                file.path.display()
            );
            Ok(entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| !file.keeps_to_itself(&entry.tgi))
                .map(|(row, entry)| (row as u32, entry.tgi))
                .collect())
        })
        .collect();
    let mut rows = Vec::new();
    for (package, index) in indices.into_iter().enumerate() {
        rows.extend(index?.into_iter().map(|(entry, tgi)| ResourceRef {
            tgi,
            package: package as u32,
            entry,
        }));
    }
    rows.par_sort_unstable_by_key(|row| (row.tgi, Reverse(row.package), row.entry));
    let total = rows.len();
    rows.dedup_by_key(|row| row.tgi);
    let overrides = total - rows.len();
    Ok((rows, overrides))
}

#[cfg(test)]
mod tests {
    use super::is_remote;

    #[test]
    fn only_a_file_without_its_data_here_is_a_download() {
        // A file of a cloud folder that is here, and one that is not.
        assert!(!is_remote(0x0000_0420));
        assert!(is_remote(0x0050_1620));
        for attribute in [0x1000, 0x0004_0000, 0x0040_0000] {
            assert!(is_remote(attribute | 0x20));
        }
    }
}
