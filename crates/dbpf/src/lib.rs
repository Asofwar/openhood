//! Reader for DBPF 2.0 .package containers: header, index, RefPack (QFS) decompression.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

use std::{borrow::Cow, collections::BTreeMap, fmt, io, path::Path, str::FromStr, sync::Arc};

use thiserror::Error;

/// RefPack (QFS) codec for compressed package entries.
pub mod refpack;

mod writer;
pub use writer::{PackageWriteError, PackageWriter};

#[cfg(windows)]
#[allow(unsafe_code)]
mod mmap;

const HEADER_SIZE: usize = 96;
const FILE_SIZE_MASK: u32 = 0x7fff_ffff;
const SHARED_KEY_FIELDS: u32 = 0b111;

type Result<T> = std::result::Result<T, DbpfError>;

/// Resource key consisting of type, group, and instance identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Tgi {
    /// Resource type identifier.
    pub type_id: u32,
    /// Resource group identifier, including its flag bits.
    pub group: u32,
    /// Full 64-bit instance identifier.
    pub instance: u64,
}

impl fmt::Display for Tgi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:08X}:{:08X}:{:016X}",
            self.type_id, self.group, self.instance
        )
    }
}

/// A resource key that is outside the canonical hexadecimal notation.
#[derive(Debug, Error)]
#[error("expected TGI in TTTTTTTT:GGGGGGGG:IIIIIIIIIIIIIIII format")]
pub struct TgiParseError;

impl FromStr for Tgi {
    type Err = TgiParseError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        let (type_id, rest) = value.split_once(':').ok_or(TgiParseError)?;
        let (group, instance) = rest.split_once(':').ok_or(TgiParseError)?;
        if [type_id, group, instance]
            .iter()
            .map(|part| part.len())
            .ne([8, 8, 16])
            || [type_id, group, instance]
                .iter()
                .any(|part| !part.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err(TgiParseError);
        }
        Ok(Self {
            type_id: u32::from_str_radix(type_id, 16).map_err(|_| TgiParseError)?,
            group: u32::from_str_radix(group, 16).map_err(|_| TgiParseError)?,
            instance: u64::from_str_radix(instance, 16).map_err(|_| TgiParseError)?,
        })
    }
}

/// Location and storage metadata of a resource in a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// Resource key.
    pub tgi: Tgi,
    /// Absolute byte offset of the stored resource.
    pub offset: u32,
    /// Stored length in bytes.
    pub file_size: u32,
    /// Uncompressed length in bytes.
    pub mem_size: u32,
    /// Whether the stored resource is compressed.
    pub compressed: bool,
}

impl IndexEntry {
    /// Whether the indexed resource offers a stream to the game resource manager.
    pub fn has_stream(&self) -> bool {
        !(self.file_size == 1 && self.mem_size == u32::MAX)
    }
}

/// Failure to open or interpret a DBPF package.
#[derive(Debug, Error)]
pub enum DbpfError {
    /// A higher-priority package can suppress an older resource with this marker.
    #[error("resource {0} has no stream")]
    NoResourceStream(Tgi),
    /// Opening or reading the package failed.
    #[error("cannot read package: {0}")]
    Io(#[from] io::Error),
    /// The header does not start with the DBPF signature.
    #[error("invalid DBPF signature")]
    InvalidMagic,
    /// The container version is not DBPF 2.0.
    #[error("unsupported DBPF version {major}.{minor}")]
    UnsupportedVersion {
        /// Major version from the header.
        major: u32,
        /// Minor version from the header.
        minor: u32,
    },
    /// The specified section extends past the end of the package.
    #[error("{0} is outside the package bounds")]
    OutOfBounds(&'static str),
    /// The index fields are inconsistent or unsupported.
    #[error("invalid DBPF index: {0}")]
    InvalidIndex(&'static str),
    /// The compressed resource could not be decoded.
    #[error("cannot decode resource: {0}")]
    RefPack(#[from] refpack::RefPackError),
    /// The decoded resource size disagrees with the DBPF index.
    #[error("DBPF index declares {expected} bytes but RefPack decoded {actual}")]
    ResourceSizeMismatch {
        /// Uncompressed size declared by the index.
        expected: u32,
        /// Number of bytes decoded.
        actual: usize,
    },
}

#[derive(Debug)]
enum Backing {
    Owned(Vec<u8>),
    #[cfg(windows)]
    Mapped(mmap::MappedFile),
}

impl Backing {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes,
            #[cfg(windows)]
            Self::Mapped(file) => file.as_slice(),
        }
    }
}

/// A read-only DBPF 2.0 container with a parsed resource index. A clone
/// shares the contents.
#[derive(Clone, Debug)]
pub struct Package {
    backing: Arc<Backing>,
    entries: Arc<[IndexEntry]>,
    replacements: BTreeMap<(u32, Tgi), Arc<[u8]>>,
    overlay: BTreeMap<Tgi, Arc<[u8]>>,
}

impl Package {
    /// Opens a package and parses its index.
    ///
    /// On Windows the file is memory mapped and held open with read sharing only.
    /// Other platforms read the file into owned memory to avoid concurrent changes
    /// to a file-backed mapping.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        #[cfg(windows)]
        {
            Self::new(Backing::Mapped(mmap::MappedFile::open(path.as_ref())?))
        }
        #[cfg(not(windows))]
        {
            Self::from_bytes(std::fs::read(path)?)
        }
    }

    /// Parses a package from owned bytes without copying the buffer.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        Self::new(Backing::Owned(bytes))
    }

    /// Validates a package slice and copies the bytes into owned storage on success.
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        let entries = parse_index(bytes)?;
        let backing = Backing::Owned(bytes.to_vec());
        Ok(Self::from_parts(backing, entries))
    }

    fn new(backing: Backing) -> Result<Self> {
        let entries = parse_index(backing.as_slice())?;
        Ok(Self::from_parts(backing, entries))
    }

    fn from_parts(backing: Backing, entries: Vec<IndexEntry>) -> Self {
        Self {
            backing: Arc::new(backing),
            entries: entries.into(),
            replacements: BTreeMap::new(),
            overlay: BTreeMap::new(),
        }
    }

    /// Whether both packages originate from a single open or in-memory load.
    /// Snapshots share their source. Reopening the same file creates a new one.
    pub fn shares_backing(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.backing, &other.backing)
    }

    /// Makes a snapshot with new decoded contents for existing entries by index.
    /// The backing store, original index and unchanged resources are shared.
    /// Replacements have the same decoded size. Only [`Self::read`] sees them,
    /// while [`Self::raw`] always addresses the original stored stream.
    pub fn with_replacements(
        &self,
        edits: impl IntoIterator<Item = (usize, Vec<u8>)>,
    ) -> Result<Self> {
        let mut replacements = self.replacements.clone();
        for (index, bytes) in edits {
            let entry = self
                .entries
                .get(index)
                .ok_or(DbpfError::OutOfBounds("entry"))?;
            if !entry.has_stream() {
                return Err(DbpfError::NoResourceStream(entry.tgi));
            }
            if bytes.len() != entry.mem_size as usize {
                return Err(DbpfError::InvalidIndex(
                    "replacement size differs from entry",
                ));
            }
            replacements.insert((entry.offset, entry.tgi), bytes.into());
        }
        Ok(Self {
            backing: self.backing.clone(),
            entries: self.entries.clone(),
            replacements,
            overlay: self.overlay.clone(),
        })
    }

    /// Produces an independent package snapshot with decoded additions,
    /// replacements of arbitrary length and explicit stream removals.
    /// Existing ordinals remain stable. Removed keys keep a no-stream entry.
    /// The original file is never rewritten. Duplicate keys in the base index
    /// are ambiguous for a keyed edit and are rejected.
    pub fn with_overlay(
        &self,
        edits: impl IntoIterator<Item = (Tgi, Option<Vec<u8>>)>,
    ) -> Result<Self> {
        let mut entries = self.entries.to_vec();
        let mut by_key = BTreeMap::new();
        for (ordinal, entry) in entries.iter().enumerate() {
            if by_key.insert(entry.tgi, ordinal).is_some() {
                return Err(DbpfError::InvalidIndex("duplicate overlay base key"));
            }
        }
        let mut overlay = self.overlay.clone();
        let mut replacements = self.replacements.clone();
        for (key, value) in edits {
            let (file_size, mem_size) = match value {
                Some(bytes) => {
                    let n = u32::try_from(bytes.len())
                        .map_err(|_| DbpfError::OutOfBounds("overlay stream"))?;
                    overlay.insert(key, bytes.into());
                    (n, n)
                }
                None => {
                    overlay.remove(&key);
                    (1, u32::MAX)
                }
            };
            let stream = IndexEntry {
                tgi: key,
                offset: u32::MAX,
                file_size,
                mem_size,
                compressed: false,
            };
            if let Some(&ordinal) = by_key.get(&key) {
                replacements.remove(&(entries[ordinal].offset, key));
                entries[ordinal] = stream;
            } else {
                by_key.insert(key, entries.len());
                entries.push(stream);
            }
        }
        Ok(Self {
            backing: self.backing.clone(),
            entries: entries.into(),
            overlay,
            replacements,
        })
    }

    /// Returns original index ordinals followed by added in-memory entries.
    pub fn entries(&self) -> &[IndexEntry] {
        &self.entries
    }

    /// True for an entry in this snapshot whose decoded stream or presence
    /// has been edited in memory. Includes keyed removals and additions.
    pub fn is_edited(&self, entry: &IndexEntry) -> bool {
        (entry.offset == u32::MAX && (!entry.has_stream() || self.overlay.contains_key(&entry.tgi)))
            || self.replacements.contains_key(&(entry.offset, entry.tgi))
    }

    /// Returns the byte range identified by an entry without decompressing it.
    ///
    /// Pass an entry from this package to read its resource.
    pub fn raw(&self, entry: &IndexEntry) -> Result<&[u8]> {
        if entry.offset == u32::MAX {
            if let Some(bytes) = self.overlay.get(&entry.tgi) {
                return Ok(bytes);
            }
            if !entry.has_stream() {
                return Err(DbpfError::NoResourceStream(entry.tgi));
            }
        }
        byte_range(self.backing.as_slice(), entry.offset, entry.file_size)
            .ok_or(DbpfError::OutOfBounds("resource"))
    }

    /// The first stream under `key`. A key that is not in the index has none,
    /// nor has one that an overlay removed.
    pub fn stream(&self, key: Tgi) -> Result<Option<Cow<'_, [u8]>>> {
        self.entries
            .iter()
            .find(|entry| entry.tgi == key && entry.has_stream())
            .map(|entry| self.read(entry))
            .transpose()
    }

    /// Borrows a stored resource or decodes a compressed one into an owned buffer.
    ///
    /// Pass an entry from this package to read its resource.
    pub fn read(&self, entry: &IndexEntry) -> Result<Cow<'_, [u8]>> {
        if !entry.has_stream() {
            return Err(DbpfError::NoResourceStream(entry.tgi));
        }
        if let Some(bytes) = self.replacements.get(&(entry.offset, entry.tgi)) {
            return Ok(Cow::Borrowed(bytes));
        }
        let raw = self.raw(entry)?;
        if !entry.compressed {
            return Ok(Cow::Borrowed(raw));
        }
        let decoded = refpack::decompress(raw)?;
        if decoded.len() != entry.mem_size as usize {
            return Err(DbpfError::ResourceSizeMismatch {
                expected: entry.mem_size,
                actual: decoded.len(),
            });
        }
        Ok(Cow::Owned(decoded))
    }
}

fn byte_range(bytes: &[u8], offset: u32, size: u32) -> Option<&[u8]> {
    let start = usize::try_from(offset).ok()?;
    let end = start.checked_add(usize::try_from(size).ok()?)?;
    bytes.get(start..end)
}

fn parse_index(bytes: &[u8]) -> Result<Vec<IndexEntry>> {
    let header = bytes
        .get(..HEADER_SIZE)
        .ok_or(DbpfError::OutOfBounds("header"))?;
    if !header.starts_with(b"DBPF") {
        return Err(DbpfError::InvalidMagic);
    }
    let header_word = |offset: usize| {
        header
            .get(offset..)
            .and_then(|tail| tail.first_chunk::<4>())
            .map(|word| u32::from_le_bytes(*word))
            .ok_or(DbpfError::OutOfBounds("header"))
    };
    let major = header_word(4)?;
    let minor = header_word(8)?;
    if (major, minor) != (2, 0) {
        return Err(DbpfError::UnsupportedVersion { major, minor });
    }
    let count = header_word(36)?;
    let size = header_word(44)?;
    let offset = header_word(64)?;
    if (count, size, offset) == (0, 0, 0) {
        return Ok(Vec::new());
    }
    if offset < HEADER_SIZE as u32 {
        return Err(DbpfError::InvalidIndex("index starts inside the header"));
    }

    let mut index = byte_range(bytes, offset, size).ok_or(DbpfError::OutOfBounds("index"))?;
    let mut next_word = || -> Result<u32> {
        let (word, remaining) = index
            .split_first_chunk()
            .ok_or(DbpfError::InvalidIndex("truncated field"))?;
        index = remaining;
        Ok(u32::from_le_bytes(*word))
    };
    let flags = next_word()?;
    if flags & !SHARED_KEY_FIELDS != 0 {
        return Err(DbpfError::InvalidIndex("unsupported shared field mask"));
    }

    let shared_count = flags.count_ones();
    let expected_size = (8 - shared_count)
        .checked_mul(count)
        .and_then(|words| words.checked_add(1 + shared_count))
        .and_then(|words| words.checked_mul(4));
    if expected_size != Some(size) {
        return Err(DbpfError::InvalidIndex(
            "size does not match the entry count and mask",
        ));
    }

    let mut shared = [None; 3];
    for (bit, field) in shared.iter_mut().enumerate() {
        if flags & (1 << bit) != 0 {
            *field = Some(next_word()?);
        }
    }

    let mut entries = Vec::new();
    entries
        .try_reserve_exact(count as usize)
        .map_err(|_| DbpfError::InvalidIndex("entry table cannot be allocated"))?;
    for _ in 0..count {
        let mut key_word = |bit: usize| shared[bit].map_or_else(&mut next_word, Ok);
        let type_id = key_word(0)?;
        let group = key_word(1)?;
        let high = key_word(2)?;
        let low = next_word()?;
        let offset = next_word()?;
        let file_size = next_word()? & FILE_SIZE_MASK;
        let mem_size = next_word()?;
        let compressed = match next_word()? as u16 {
            0 => false,
            0xffff => true,
            _ => return Err(DbpfError::InvalidIndex("unknown compression marker")),
        };
        byte_range(bytes, offset, file_size).ok_or(DbpfError::OutOfBounds("resource"))?;
        entries.push(IndexEntry {
            tgi: Tgi {
                type_id,
                group,
                instance: (u64::from(high) << 32) | u64::from(low),
            },
            offset,
            file_size,
            mem_size,
            compressed,
        });
    }

    Ok(entries)
}

#[cfg(test)]
mod overlay_tests {
    use super::*;

    #[test]
    fn resized_removed_and_new_streams_share_only_the_original_backing() {
        let key = |instance| Tgi {
            type_id: 11,
            group: 7,
            instance,
        };
        let mut writer = PackageWriter::new();
        writer.add(key(1), &[2, 5], false).unwrap();
        writer.add(key(2), &[7], false).unwrap();
        let base = Package::from_bytes(writer.finish().unwrap()).unwrap();
        assert!(!base.is_edited(&base.entries()[0]));
        let replaced = base.with_replacements([(0, vec![0; 2])]).unwrap();
        assert!(replaced.is_edited(&replaced.entries()[0]));
        assert!(!replaced.is_edited(&replaced.entries()[1]));
        let modified = base
            .with_overlay([
                (key(1), Some(vec![1, 2, 3])),
                (key(2), None),
                (key(3), Some(vec![4, 5])),
            ])
            .unwrap();
        assert!(modified.shares_backing(&base));
        let e = modified.entries();
        assert!(e.iter().all(|entry| modified.is_edited(entry)));
        assert_eq!(modified.raw(&e[0]).unwrap(), &[1, 2, 3]);
        assert!(!e[1].has_stream());
        assert!(matches!(
            modified.read(&e[1]),
            Err(DbpfError::NoResourceStream(_))
        ));
        assert_eq!(modified.read(&e[2]).unwrap().as_ref(), &[4, 5]);
        assert_eq!(
            modified.stream(key(1)).unwrap().as_deref(),
            Some(&[1, 2, 3][..])
        );
        assert_eq!(modified.stream(key(2)).unwrap(), None);
        assert_eq!(modified.stream(key(4)).unwrap(), None);
        let next = modified.with_replacements([(0, vec![8; 3])]).unwrap();
        assert_eq!(next.raw(&e[0]).unwrap(), &[1, 2, 3]);
        assert_eq!(next.read(&e[0]).unwrap().as_ref(), &[8; 3]);
        let revived = next.with_overlay([(key(2), Some(vec![9]))]).unwrap();
        assert_eq!(revived.entries().len(), 3);
        assert_eq!(revived.read(&revived.entries()[1]).unwrap().as_ref(), &[9]);
        assert_eq!(base.read(&base.entries()[0]).unwrap().as_ref(), &[2, 5]);
    }
}
