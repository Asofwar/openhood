//! The launcher sends three independent sequences. These are selections for
//! a command, distinct from the list of packages installed in the profile.
use crate::installed_image::{installed_file, section, word, Section};
use serde::Deserialize;
use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError},
};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Selection {
    packages: Vec<[u64; 2]>,
    changes: Vec<([u64; 2], bool)>,
    files: Vec<String>,
    #[serde(skip)]
    index: [Option<usize>; 3],
}
fn next<'a, T>(rows: &'a [T], index: &mut Option<usize>, first: bool) -> Option<&'a T> {
    *index = if first {
        Some(0)
    } else {
        (*index)?.checked_add(1)
    };
    let row = rows.get((*index)?);
    if row.is_none() {
        *index = None;
    }
    row
}
impl Selection {
    fn package(&mut self, first: bool) -> Option<[u64; 2]> {
        next(&self.packages, &mut self.index[0], first).copied()
    }
    fn change(&mut self, first: bool) -> Option<([u64; 2], bool)> {
        next(&self.changes, &mut self.index[1], first).copied()
    }
    fn file(&mut self, first: bool) -> Option<&str> {
        next(&self.files, &mut self.index[2], first)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }
}

#[derive(Default)]
struct State {
    incoming: Selection,
    folder: Option<PathBuf>,
    export_mode: u16,
    sim_mode: u16,
}
static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn export_mode() -> u16 {
    lock().export_mode
}

/// # Safety
/// Lend an immutable UTF-8 JSON selection for this call only. A package ID
/// is a pair of unsigned 64-bit words, in the same order as the managed ID.
/// A null pointer with zero length clears all cursors.
#[no_mangle]
pub unsafe extern "system" fn oh_launcher_selection_v1(bytes: *const u8, len: usize) -> i32 {
    let incoming = if bytes.is_null() && len == 0 {
        Selection::default()
    } else {
        // SAFETY: the caller owns the buffer during decoding.
        let Some(v) = (unsafe { crate::online::read_report::<Selection>(bytes, len) }) else {
            return 0;
        };
        if v.files
            .iter()
            .any(|s| s.contains('\0') || s.encode_utf16().count() > 259)
        {
            return 0;
        }
        v
    };
    lock().incoming = incoming;
    1
}

fn string(units: &[u16]) -> *mut c_void {
    crate::resources::task_string(units, 0).map_or(null_mut(), |p| p.cast())
}
pub(crate) fn file(first: bool) -> *mut c_void {
    lock().incoming.file(first).map_or(null_mut(), |s| {
        string(&s.encode_utf16().collect::<Vec<_>>())
    })
}
/// # Safety
/// Non-null outputs address a writable package ID and, for enable data,
/// a one-byte flag. Exhaustion leaves both caller buffers unchanged.
pub(crate) unsafe fn package(first: bool, id: *mut c_void, flag: Option<*mut c_void>) -> i8 {
    if id.is_null() || flag.is_some_and(|f| f.is_null()) {
        return 0;
    }
    let mut state = lock();
    let words = if let Some(out) = flag {
        let Some((words, enabled)) = state.incoming.change(first) else {
            return 0;
        };
        // SAFETY: the flag is a validated output slot.
        unsafe { out.cast::<u8>().write(u8::from(enabled)) };
        words
    } else {
        let Some(words) = state.incoming.package(first) else {
            return 0;
        };
        words
    };
    // SAFETY: the caller supplies both contiguous u64 fields.
    unsafe { id.cast::<[u64; 2]>().write_unaligned(words) };
    1
}

pub(crate) fn option(section: &str, key: &str) -> Option<String> {
    let file = crate::resources::game_file("Game/Bin/Default.ini")?;
    let contents = String::from_utf8_lossy(&file);
    let mut active = false;
    for line in contents
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
    {
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            active = name.eq_ignore_ascii_case(section);
        } else if active {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    return Some(v.trim().to_owned());
                }
            }
        }
    }
    None
}
pub(super) fn profile() -> Option<PathBuf> {
    std::env::var_os("OPENHOOD_USER_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}
pub(crate) fn init() {
    let name = option("CustomContent", "ImportsFolderName").unwrap_or_else(|| "Downloads".into());
    let Some(root) = profile() else {
        return;
    };
    if name.is_empty()
        || !Path::new(&name)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return;
    }
    let path = root.join(name);
    if let Err(e) = std::fs::create_dir_all(&path) {
        eprintln!("Cannot initialize downloads directory: {e}");
    }
    lock().folder = Some(path);
}
pub(crate) fn folder() -> *mut c_void {
    let s = lock();
    let Some(path) = &s.folder else {
        return null_mut();
    };
    let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
    units.push(u16::from(b'\\'));
    string(&units)
}
pub(super) fn sim_mode() -> u16 {
    lock().sim_mode
}

pub(crate) fn mode(sim: bool, value: u16) {
    let mut state = lock();
    if sim {
        state.sim_mode = value;
    } else {
        state.export_mode = value;
    }
}
fn dev(version: &str) -> bool {
    let mut parts = version.split('.');
    let mut components = [0_u32; 4];
    for (i, out) in components.iter_mut().enumerate() {
        let Some(field) = parts.next() else {
            return true;
        };
        if i == 3 && field.len() < 5 {
            return true;
        }
        *out = field
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap_or(0);
        if i == 3 && field.len() == 5 {
            let v = *out;
            *out = v + v / 10000 * 100 - v / 10 * 10 + v / 100 * 10;
        }
    }
    parts.next().is_some() || components == [0; 4]
}
pub(crate) fn development() -> i8 {
    static RESULT: OnceLock<bool> = OnceLock::new();
    i8::from(*RESULT.get_or_init(|| dev(&option("Version", "GameVersion").unwrap_or_default())))
}

// The base product and eleven expansions have consecutive 16-byte slots.
// In the PE file they start zeroed. Their initializer supplies two nonzero
// high words per ID and calls the same constructor once per slot. Match
// that relationship, independent of image base and the actual product IDs.
fn product_ids<const N: usize>(bytes: &[u8], flag: u8) -> Option<[[u64; 2]; N]> {
    const STEP: usize = 24;
    if N < 2 {
        return None;
    }
    let mut found = None;
    for block in bytes.windows(STEP.checked_mul(N)?) {
        if block[6] != flag
            || block[13] != flag
            || block[0] != block[STEP]
            || block[7] != block[0]
            || block[19] != block[19 + STEP]
        {
            continue;
        }
        let base = word(block, 15);
        if base == 0 || word(block, STEP + 15) != base.wrapping_add(16) {
            continue;
        }
        let mut ids = [[0u64; 2]; N];
        let mut valid = true;
        for (index, row) in block.chunks_exact(STEP).enumerate() {
            let low = word(row, 8);
            let high = word(row, 1);
            if low == 0
                || high == 0
                || row[6] != flag
                || row[13] != flag
                || row[0] != block[0]
                || row[7] != block[0]
                || row[14] != block[14]
                || row[19] != block[19]
                || base.checked_add(index as u32 * 16) != Some(word(row, 15))
                || word(row, 20).wrapping_add((index * STEP) as u32) != word(block, 20)
            {
                valid = false;
                break;
            }
            ids[index] = [
                u64::from(low) << 32 | u64::from(row[13]),
                u64::from(high) << 32 | u64::from(row[6]),
            ];
        }
        if valid {
            if found.is_some() {
                return None;
            }
            found = Some(ids);
        }
    }
    found
}
fn product_table(bytes: &[u8]) -> Option<[[u64; 2]; 12]> {
    product_ids(bytes, 0)
}

/// The stuff-pack constructor has its own table without a base-game slot.
pub(super) fn package_for(label: &str) -> Option<[u64; 2]> {
    if label == "Base game" {
        return Some(products()?[0]);
    }
    if let Some(value) = label.strip_prefix("EP") {
        return products()?.get(value.parse::<usize>().ok()?).copied();
    }
    let index = label
        .strip_prefix("SP")?
        .parse::<usize>()
        .ok()?
        .checked_sub(1)?;
    static STUFF: OnceLock<Option<[[u64; 2]; 10]>> = OnceLock::new();
    STUFF
        .get_or_init(|| {
            let code = section(&mut installed_file().ok()?, Section::Text).ok()?;
            product_ids(&code.bytes, 1)
        })
        .as_ref()?
        .get(index)
        .copied()
}
pub(super) fn products() -> Option<&'static [[u64; 2]; 12]> {
    static IDS: OnceLock<Option<[[u64; 2]; 12]>> = OnceLock::new();
    IDS.get_or_init(|| {
        let code = section(&mut installed_file().ok()?, Section::Text).ok()?;
        product_table(&code.bytes)
    })
    .as_ref()
}
/// # Safety
/// Both pointers, when supplied, are writable 64-bit output slots.
pub(crate) unsafe fn base(first: *mut c_void, second: *mut c_void) {
    let Some(ids) = products() else {
        crate::saved_native_reader::record_unimplemented("DownloadContent_GetBaseGameId");
        return;
    };
    if first.is_null() || second.is_null() {
        return;
    }
    // SAFETY: both caller-owned words have been checked for null.
    unsafe {
        first.cast::<u64>().write_unaligned(ids[0][0]);
        second.cast::<u64>().write_unaligned(ids[0][1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launcher_cursors_are_independent_and_exhaustion_does_not_restart() {
        let mut s = Selection {
            packages: vec![[2, 1], [3, 4]],
            files: vec!["abc".into()],
            changes: vec![([9, 7], false)],
            ..Default::default()
        };
        assert_eq!(s.package(false), None);
        assert_eq!(s.package(true), Some([2, 1]));
        assert_eq!(s.file(true), Some("abc"));
        assert_eq!(s.change(true), Some(([9, 7], false)));
        assert_eq!(s.package(false), Some([3, 4]));
        assert_eq!(s.package(false), None);
        assert_eq!(s.package(false), None);
        assert_eq!(s.package(true), Some([2, 1]));
    }
    #[test]
    fn a_short_build_component_is_not_a_release() {
        assert!(dev("1.2.3.4"));
        assert!(dev("0.0.0.00000"));
        assert!(!dev("1.2.3.00004"));
    }
    #[test]
    fn product_identifiers_must_form_one_complete_table() {
        let mut data = vec![0u8; 12 * 24];
        for (n, row) in data.chunks_mut(24).enumerate() {
            let n = n as u32;
            for (offset, word) in [
                (1, 5 + n),
                (8, 9 + n),
                (15, 16 + 16 * n),
                (20, 400 - 24 * n),
            ] {
                row[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
        assert_eq!(product_table(&data).unwrap()[1], [10u64 << 32, 6u64 << 32]);
        let mut stuff = data[..10 * 24].to_vec();
        for row in stuff.chunks_mut(24) {
            row[6] = 1;
            row[13] = 1;
        }
        assert_eq!(
            product_ids::<10>(&stuff, 1).unwrap()[1],
            [(10u64 << 32) | 1, (6u64 << 32) | 1]
        );
        assert!(product_ids::<10>(&stuff, 0).is_none());
        let mut copy = data.clone();
        copy.extend(&data);
        assert!(product_table(&copy).is_none());
        data[15] = 0;
        assert!(product_table(&data).is_none());
    }
}
