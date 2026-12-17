//! Script cache package. Only the isolated profile can be modified. Named
//! database checksums refer to the resource database, not this writable file.
use crate::{
    game_locale::string_key, native::safearray, resources, save_stream::memory,
    save_stream_bridge::buffers,
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, PackageWriter, Tgi};
use std::{
    collections::BTreeMap,
    ffi::c_void,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::Mutex,
    time::UNIX_EPOCH,
};

const DATA: u32 = 0x4e97_bad8;
const DATABASE: u32 = 0x82b4_3584;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn database(name: &[u16]) -> Tgi {
    Tgi {
        type_id: DATABASE,
        group: 0,
        instance: string_key(name),
    }
}
fn tag(name: &[u16]) -> Tgi {
    let hash = name.iter().fold(0x811c_9dc5_u32, |value, &unit| {
        let lower = u8::try_from(unit).map_or(unit, |v| u16::from(v.to_ascii_lowercase()));
        value.wrapping_mul(0x0100_0193) ^ u32::from(lower)
    });
    Tgi {
        type_id: DATA,
        group: 0,
        instance: u64::from(hash),
    }
}

fn version_key() -> Tgi {
    Tgi {
        type_id: 0,
        group: 0,
        instance: string_key(&"ZombieInstance".encode_utf16().collect::<Vec<_>>()),
    }
}

fn modified(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|stamp| stamp.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

fn version() -> Result<Vec<u8>> {
    let host = std::env::current_exe()?;
    let content = std::env::var_os("OPENHOOD_GAME_DIR")
        .map(PathBuf::from)
        .map_or(0, |p| modified(&p.join("GameData/content_version.txt")));
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend(resources::installed_product_flags().to_le_bytes());
    bytes.extend((fs::metadata(&host)?.len() as u32).to_le_bytes());
    bytes.extend(modified(&host).to_le_bytes());
    bytes.extend(content.to_le_bytes());
    Ok(bytes)
}

struct Cache {
    path: PathBuf,
    records: BTreeMap<Tgi, Vec<u8>>,
}

impl Cache {
    fn open(path: PathBuf, version: Vec<u8>) -> Result<Self> {
        let mut records = BTreeMap::new();
        let key = version_key();
        // Do not hold a package mapping while replacing its file.
        if path.try_exists()? {
            let old = Package::open(&path)?;
            let current = old
                .entries()
                .iter()
                .find(|e| e.tgi == key)
                .and_then(|e| old.read(e).ok())
                .is_some_and(|v| v.as_ref() == version.as_slice());
            for entry in old.entries() {
                if current || entry.tgi.type_id == 0 {
                    records.insert(entry.tgi, old.read(entry)?.into_owned());
                }
            }
        }
        records.insert(key, version);
        Ok(Self { path, records })
    }

    fn flush(&self) -> Result<()> {
        let mut db = PackageWriter::new();
        for (&key, bytes) in &self.records {
            db.add(key, bytes, false)?;
        }
        let bytes = db.finish()?;
        let tmp = self
            .path
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut output = File::create_new(&tmp)?;
        let publish = (|| -> Result<()> {
            output.write_all(&bytes)?;
            output.sync_all()?;
            drop(output);
            fs::rename(&tmp, &self.path)?;
            Ok(())
        })();
        if publish.is_err() {
            let _ = fs::remove_file(tmp);
        }
        publish
    }

    fn set(&mut self, key: Tgi, bytes: Vec<u8>) -> Result<()> {
        let old = self.records.insert(key, bytes);
        if let Err(e) = self.flush() {
            if let Some(data) = old {
                self.records.insert(key, data);
            } else {
                self.records.remove(&key);
            }
            return Err(e);
        }
        Ok(())
    }

    fn clear(&mut self) -> Result<()> {
        let old = std::mem::take(&mut self.records);
        self.records.extend(
            old.iter()
                .filter(|(k, _)| k.type_id == 0)
                .map(|(&k, v)| (k, v.clone())),
        );
        if let Err(error) = self.flush() {
            self.records = old;
            return Err(error);
        }
        Ok(())
    }
}

fn access<R>(op: impl FnOnce(&mut Cache) -> Result<R>) -> Result<R> {
    let mut state = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if state.is_none() {
        let folder = std::env::var_os("OPENHOOD_BOOT_SCRATCH")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .context("script cache profile")?;
        fs::create_dir_all(&folder)?;
        let path = folder.join("scriptCache.package");
        if path.try_exists()? {
            ensure!(
                fs::symlink_metadata(&path)?.file_type().is_file(),
                "invalid script cache path"
            );
        }
        *state = Some(Cache::open(path, version()?)?);
    }
    op(state.as_mut().expect("initialized"))
}

pub(crate) fn allowed(name: Option<Vec<u16>>) -> i8 {
    let Some(name) = name else { return 0 };
    let disabled = std::env::args_os().skip(1).any(|v| {
        let text = v.to_string_lossy();
        text.trim_start_matches(['-', '/'])
            .split_once([':', '='])
            .is_some_and(|(k, v)| k.eq_ignore_ascii_case("gameplay") && !v.is_empty())
    });
    if disabled {
        return 0;
    }
    let Ok(vfs) = resources::player_vfs() else {
        return 0;
    };
    i8::from(vfs.package_wins_all(&database(&name)).unwrap_or(false))
}

fn checksum_words(bytes: &[u8]) -> Option<(u64, u64, i32)> {
    Some((
        u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?),
        u64::from_le_bytes(bytes.get(8..16)?.try_into().ok()?),
        i32::from_le_bytes(bytes.get(16..20)?.try_into().ok()?),
    ))
}

pub(crate) unsafe fn checksum(
    name: Option<Vec<u16>>,
    sum: *mut c_void,
    size: *mut c_void,
    count: *mut c_void,
) -> i8 {
    if sum.is_null() || size.is_null() || count.is_null() {
        return 0;
    }
    let data = name.and_then(|name| {
        let vfs = resources::player_vfs().ok()?;
        let entry = vfs.get(&database(&name))?;
        checksum_words(&vfs.read(&entry).ok()?)
    });
    let (a, b, c) = data.unwrap_or_default();
    // SAFETY: the managed outputs are two UInt64s and one Int32.
    unsafe {
        sum.cast::<u64>().write_unaligned(a);
        size.cast::<u64>().write_unaligned(b);
        count.cast::<i32>().write_unaligned(c);
    }
    i8::from(data.is_some())
}

fn read(name: Option<Vec<u16>>) -> Option<Vec<u8>> {
    let key = tag(&name?);
    access(|cache| Ok(cache.records.get(&key).cloned()))
        .ok()
        .flatten()
}

pub(crate) unsafe fn read_array(name: Option<Vec<u16>>, out: *mut c_void) -> i8 {
    if out.is_null() {
        return 0;
    }
    let data = read(name).map_or(null_mut(), |v| buffers::byte_block(&v));
    // SAFETY: the redirected managed call supplies a local IntPtr slot.
    unsafe { out.cast::<*mut c_void>().write_unaligned(data) };
    i8::from(!data.is_null())
}

/// The original Byte[]& is out-only. Never inspect or free the old slot.
pub(crate) unsafe fn read_original(name: Option<Vec<u16>>, out: *mut c_void) -> i8 {
    if out.is_null() {
        return 0;
    }
    let slot = out.cast::<*mut c_void>();
    // SAFETY: the caller supplies one writable SAFEARRAY*.
    unsafe { slot.write_unaligned(null_mut()) };
    let Some(bytes) = read(name) else {
        return 0;
    };
    match safearray::allocate_allow_empty(&bytes) {
        Ok(array) => {
            // SAFETY: a hit transfers the descriptor, including empty records.
            unsafe { slot.write_unaligned(array) };
            1
        }
        Err(error) => {
            eprintln!("Cannot return script cache data: {error:#}");
            0
        }
    }
}

pub(crate) fn read_stream(name: Option<Vec<u16>>) -> u32 {
    read(name)
        .filter(|v| !v.is_empty())
        .map_or(0, |data| memory::create(Some(&data)))
}

fn save(key: Tgi, data: Vec<u8>) {
    if let Err(error) = access(|cache| cache.set(key, data)) {
        eprintln!("Cannot publish script cache: {error:#}");
    }
}

fn prefix(bytes: &[u8], length: u32) -> Vec<u8> {
    bytes[..bytes.len().min(length as usize)].to_vec()
}

pub(crate) fn write_array(name: Option<Vec<u16>>, bytes: &[u8], length: u32) {
    if let Some(name) = name {
        save(tag(&name), prefix(bytes, length));
    }
}

/// Store at most the requested byte count from a borrowed Automation array.
pub(crate) unsafe fn write_original(name: Option<Vec<u16>>, array: *mut c_void, length: u32) {
    let Some(name) = name else { return };
    // SAFETY: borrow the input only for the copy, never across file I/O.
    let data = unsafe { safearray::with_ref::<u8, _>(array, |bytes| prefix(bytes, length)) };
    if let Some(bytes) = data {
        save(tag(&name), bytes);
    } else if !array.is_null() {
        eprintln!("Cannot borrow script cache byte array");
    }
}
pub(crate) fn write_stream(name: Option<Vec<u16>>, id: u32) {
    if let Some(name) = name {
        if let Ok(bytes) = memory::to_array(id) {
            save(tag(&name), bytes);
        }
    }
}
pub(crate) fn clear() {
    if let Err(error) = access(Cache::clear) {
        eprintln!("Cannot reset script cache: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_miss_clears_the_out_slot_and_writes_clamp_to_the_input() {
        let mut slot = std::ptr::NonNull::<u8>::dangling()
            .as_ptr()
            .cast::<c_void>();
        // SAFETY: only the slot is supplied. Its previous value is not an input.
        let status = unsafe { read_original(None, std::ptr::from_mut(&mut slot).cast()) };
        assert_eq!(status, 0);
        assert!(slot.is_null());
        assert_eq!(prefix(&[3, 7, 11], 2), [3, 7]);
        assert_eq!(prefix(&[3, 7, 11], u32::MAX), [3, 7, 11]);
        assert!(prefix(&[1], 0).is_empty());
    }

    #[test]
    fn metadata_survives_clear_but_content_does_not_survive_version_changes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("scriptCache.package");
        let key = tag(&[65]);
        assert_eq!(key, tag(&[97]));
        let mut first = Cache::open(path.clone(), vec![1])?;
        first.set(key, vec![2, 4, 6])?;
        let mut second = Cache::open(path.clone(), vec![1])?;
        assert_eq!(second.records[&key], [2, 4, 6]);
        assert!(!Cache::open(path.clone(), vec![2])?
            .records
            .contains_key(&key));
        second.clear()?;
        let reopened = Cache::open(path, vec![1])?;
        assert_eq!(reopened.records.len(), 1);
        assert_eq!(reopened.records[&version_key()], [1]);
        Ok(())
    }
    #[test]
    fn checksum_needs_all_three_fields() {
        let mut bytes = u64::MAX.to_le_bytes().to_vec();
        bytes.extend(16u64.to_le_bytes());
        bytes.extend((-7i32).to_le_bytes());
        assert_eq!(checksum_words(&bytes), Some((u64::MAX, 16, -7)));
        assert_eq!(checksum_words(&bytes[..19]), None);
    }
}
