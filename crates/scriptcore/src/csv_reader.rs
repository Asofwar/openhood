//! GameUtils CSV enumerators. Entries have host handle tag 0x40. The
//! associative view keeps the first row per key. Lists preserve duplicates.
use std::{
    collections::{BTreeMap, HashMap},
    ffi::{c_void, OsString},
    path::PathBuf,
    sync::{Mutex, OnceLock},
};
const TAG: u32 = 0x4000_0000;
const MASK: u32 = 0x00ff_ffff;
type Row = Vec<String>;

fn fields(line: &str) -> Row {
    let clean = |s: &str| {
        let s = s.trim_matches([' ', '\t']);
        s.strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(s)
            .to_owned()
    };
    let mut quoted = false;
    let mut at = 0;
    let mut row = Vec::new();
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                row.push(clean(&line[at..i]));
                at = i + 1;
            }
            _ => {}
        }
    }
    row.push(clean(&line[at..]));
    row
}

fn packed<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<u16> {
    values
        .into_iter()
        .flat_map(|v| v.encode_utf16().chain([0xe000]))
        .collect()
}

fn hash(key: &str) -> u32 {
    key.encode_utf16()
        .map(|v| v as u8)
        .take_while(|&v| v != 0)
        .fold(0x811c_9dc5, |acc, b| {
            acc.wrapping_mul(0x0100_0193) ^ u32::from(b.to_ascii_lowercase())
        })
}

// Bucket counts on successive rehashes, maximum load one. Chains are
// prepended, including those moved from a previous table.
fn keyed(rows: impl Iterator<Item = Row>) -> Vec<Row> {
    let mut keys = std::collections::HashSet::new();
    let mut buckets: Vec<Vec<(u32, Row)>> = Vec::new();
    let mut growth = [
        2, 5, 11, 23, 47, 97, 199, 409, 823, 1741, 3739, 7517, 15173, 30727, 62233, 126271,
    ]
    .into_iter();
    for row in rows {
        let Some(k) = row.first() else {
            continue;
        };
        if !keys.insert(k.to_ascii_lowercase()) {
            continue;
        }
        if keys.len() > buckets.len() {
            let n = growth.next().unwrap_or_else(|| buckets.len() * 2 + 1);
            let mut next: Vec<Vec<(u32, Row)>> = vec![vec![]; n];
            for (h, row) in buckets.into_iter().flat_map(|v| v.into_iter().rev()) {
                next[h as usize % n].push((h, row));
            }
            buckets = next;
        }
        let h = hash(k);
        let n = buckets.len();
        buckets[h as usize % n].push((h, row));
    }
    buckets
        .into_iter()
        .flat_map(|v| v.into_iter().rev().map(|(_, row)| row))
        .collect()
}

#[derive(Default)]
struct File {
    labels: Vec<u16>,
    rows: Vec<Row>,
    cursor: usize,
}
impl File {
    fn parse(contents: &str, list: bool) -> Self {
        let mut lines = contents
            .trim_start_matches('\u{feff}')
            .split(['\r', '\n'])
            .take_while(|l| !l.contains('\0'))
            .filter(|l| !l.trim_matches([' ', '\t']).is_empty())
            .map(fields);
        let labels = lines.next().unwrap_or_default();
        let mut indices = BTreeMap::new();
        for (i, label) in labels.iter().enumerate() {
            indices.insert(label.to_ascii_lowercase(), i);
        }
        let n = indices.len();
        let labels = packed(labels.iter().enumerate().take(n).filter_map(|(i, v)| {
            (indices.get(&v.to_ascii_lowercase()) == Some(&i)).then_some(v.as_str())
        }));
        let rows = if list { lines.collect() } else { keyed(lines) };
        Self {
            labels,
            rows,
            cursor: 0,
        }
    }
    fn step(&mut self, rewind: bool) -> bool {
        if rewind {
            self.cursor = 0;
            return true;
        }
        if self.cursor <= self.rows.len() {
            self.cursor += 1;
        }
        self.cursor <= self.rows.len()
    }
    fn current(&self) -> Vec<u16> {
        self.cursor
            .checked_sub(1)
            .and_then(|n| self.rows.get(n))
            .map(|row| packed(row.iter().map(String::as_str)))
            .unwrap_or_default()
    }
}

#[derive(Default)]
struct Handles {
    serial: u32,
    open: HashMap<u32, File>,
}
impl Handles {
    fn insert(&mut self, file: File) -> u32 {
        for _ in 0..=MASK {
            self.serial = self.serial.wrapping_add(1) & MASK;
            let id = TAG | self.serial;
            if let std::collections::hash_map::Entry::Vacant(entry) = self.open.entry(id) {
                entry.insert(file);
                return id;
            }
        }
        0
    }
}

fn handles() -> std::sync::MutexGuard<'static, Handles> {
    static TABLE: OnceLock<Mutex<Handles>> = OnceLock::new();
    TABLE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn decode(bytes: &[u8]) -> Option<String> {
    for (bom, be) in [([255, 254], false), ([254, 255], true)] {
        if let Some(raw) = bytes.strip_prefix(&bom) {
            if raw.len() % 2 != 0 {
                return None;
            }
            let units = raw
                .chunks_exact(2)
                .map(|c| {
                    if be {
                        u16::from_be_bytes([c[0], c[1]])
                    } else {
                        u16::from_le_bytes([c[0], c[1]])
                    }
                })
                .collect::<Vec<_>>();
            return String::from_utf16(&units).ok();
        }
    }
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

/// Only explicitly provided, decoded exports may be read. Service manifests
/// require a signed-in provider. Never resolve a service URI as an OS path.
fn source(path: OsString) -> Option<String> {
    let file = PathBuf::from(path);
    if file
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
        || file.as_os_str().to_string_lossy().contains(':')
    {
        return None;
    }
    if !file.extension()?.eq_ignore_ascii_case("csv") {
        return None;
    }
    let scratch = std::env::var_os("OPENHOOD_BOOT_SCRATCH").filter(|p| !p.is_empty())?;
    let root = PathBuf::from(scratch).join("csv").canonicalize().ok()?;
    let file = root.join(file).canonicalize().ok()?;
    if !file.starts_with(root) || !file.is_file() {
        return None;
    }
    decode(&std::fs::read(file).ok()?)
}

pub(crate) fn create(path: Option<OsString>, list: bool) -> u32 {
    let data = path.and_then(source);
    let file = match data {
        Some(text) => File::parse(&text, list),
        None => {
            crate::saved_native_reader::record_unimplemented(if list {
                "GameUtils_CreateCSVFile_ListImpl"
            } else {
                "GameUtils_CreateCSVFileImpl"
            });
            if list {
                return 0;
            }
            File::default()
        }
    };
    handles().insert(file)
}

pub(crate) fn step(id: u32, rewind: bool) -> i8 {
    i8::from(
        handles()
            .open
            .get_mut(&id)
            .is_some_and(|file| file.step(rewind)),
    )
}

pub(crate) fn get(id: u32, labels: bool) -> *mut c_void {
    let value = handles()
        .open
        .get(&id)
        .map(|f| {
            if labels {
                f.labels.clone()
            } else {
                f.current()
            }
        })
        .unwrap_or_default();
    crate::resources::task_string(&value, 0u16).map_or(std::ptr::null_mut(), |s| s.cast())
}

pub(crate) fn delete(id: u32) {
    handles().open.remove(&id);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lists_advance_before_read_and_include_the_last_separator() {
        let mut file = File::parse("id,name\r\n1, \"x,y\"\r\n1,\r\n", true);
        assert_eq!(file.labels, packed(["id", "name"]));
        assert!(file.current().is_empty());
        assert!(file.step(false));
        assert_eq!(file.current(), packed(["1", "x,y"]));
        assert!(file.step(false));
        assert_eq!(file.current(), vec![49, 0xe000, 0xe000]);
        assert!(!file.step(false));
        assert!(file.current().is_empty());
        assert!(file.step(true));
        assert!(file.step(false));
        assert_eq!(file.current(), packed(["1", "x,y"]));
    }
    #[test]
    fn first_value_wins_and_ids_never_overlap_live_readers() {
        let f = File::parse("key,name\nA,first\na,second", false);
        assert_eq!(f.rows, vec![vec!["A", "first"]]);
        let mut table = Handles::default();
        let a = table.insert(f);
        table.serial = 0;
        let b = table.insert(File::default());
        assert_ne!(a, b);
        assert_eq!(a & !MASK, TAG);
        assert_eq!(decode(&[254, 255, 0, 65]).as_deref(), Some("A"));
    }
}
