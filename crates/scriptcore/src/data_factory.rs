//! Resolve a version-one prototype and its separately retained data class.
//! The ABI carries opaque native integers. Never dereference caller values.
use crate::{game_locale::string_key, host_handles::Table, resources};
use oh_dbpf::Tgi;
use std::{ffi::c_void, ptr::null_mut, sync::Mutex};

const PROTOTYPE: u32 = 0x02d6_e559;
const DATA_CLASS: u32 = 0x02d6_e819;
static PROTOTYPES: Mutex<Table<Prototype>> = Mutex::new(Table::new());
static CLASSES: Mutex<Table<DataClass>> = Mutex::new(Table::new());

struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(length)?;
        self.0 = tail;
        Some(head)
    }
    fn word(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn text(&mut self) -> Option<&'a str> {
        let length = self.word()? as usize;
        let raw = self.take(length)?;
        std::str::from_utf8(raw.split(|&byte| byte == 0).next()?).ok()
    }
    fn header(&mut self) -> Option<()> {
        if self.word()? != 1 {
            return None;
        }
        self.text()?; // resource name
        Some(())
    }
}

struct Prototype {
    class: String,
    group: u32,
    xml: String,
}
struct DataClass {
    assembly: String,
    name: String,
}

fn parse_prototype(data: &[u8]) -> Option<Prototype> {
    let mut f = Fields(data);
    f.header()?;
    let class = f.text()?.to_owned();
    let group = f.word()?;
    f.word()?;
    Some(Prototype {
        class,
        group,
        xml: f.text()?.to_owned(),
    })
}
fn parse_class(data: &[u8]) -> Option<DataClass> {
    let mut f = Fields(data);
    f.header()?;
    let assembly = f.text()?.to_owned();
    let name = f.text()?.to_owned();
    f.word()?;
    Some(DataClass { assembly, name })
}

fn explicit_number(text: &str, wide: bool) -> Option<u64> {
    let suffix = text.rsplit('_').next()?;
    let hex = if let Some(v) = suffix
        .strip_prefix("0x")
        .or_else(|| suffix.strip_prefix("0X"))
    {
        v
    } else {
        if !suffix.as_bytes().first()?.is_ascii_digit() {
            return None;
        }
        suffix
    };
    if !(hex.len() == 8 || wide && hex.len() == 16) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

fn class_key(class: &str, default_group: u32) -> Option<Tgi> {
    if class.is_empty() {
        return None;
    }
    let stem = class.split('.').next()?;
    let (group, name) = match stem.split_once('!') {
        None => (default_group, stem),
        Some(("", name)) => (u32::MAX, name),
        Some((prefix, name)) => {
            let hash = explicit_number(prefix, false).map_or_else(
                || {
                    let value = prefix.encode_utf16().fold(0x811c_9dc5_u32, |h, u| {
                        let lower =
                            u8::try_from(u).map_or(u, |c| u16::from(c.to_ascii_lowercase()));
                        h.wrapping_mul(0x0100_0193) ^ u32::from(lower)
                    });
                    (value & 0x00ff_ffff) ^ (value >> 24)
                },
                |v| v as u32,
            );
            (hash, name)
        }
    };
    let instance = if name.is_empty() {
        u64::MAX
    } else {
        explicit_number(name, true)
            .unwrap_or_else(|| string_key(&name.encode_utf16().collect::<Vec<_>>()))
    };
    Some(Tgi {
        type_id: DATA_CLASS,
        group,
        instance,
    })
}

fn load<T>(key: Tgi, read: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    let vfs = resources::player_vfs().ok()?;
    let entry = vfs.get(&key)?;
    read(&vfs.read(&entry).ok()?)
}

fn insert<T>(table: &Mutex<Table<T>>, value: Option<T>) -> *mut c_void {
    let Some(value) = value else {
        return null_mut();
    };
    let handle = table
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(value);
    handle as usize as *mut c_void
}

fn id(raw: *mut c_void) -> u32 {
    u32::try_from(raw as usize).unwrap_or_default()
}

pub(crate) fn prototype(instance: u64, group: u32, type_id: u32) -> *mut c_void {
    if type_id != PROTOTYPE {
        return null_mut();
    }
    insert(
        &PROTOTYPES,
        load(
            Tgi {
                type_id,
                group,
                instance,
            },
            parse_prototype,
        ),
    )
}

pub(crate) fn data_class(raw: *mut c_void) -> *mut c_void {
    let key = PROTOTYPES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id(raw))
        .and_then(|p| class_key(&p.class, p.group));
    insert(&CLASSES, key.and_then(|k| load(k, parse_class)))
}

pub(crate) fn release(raw: *mut c_void, is_prototype: bool) {
    if is_prototype {
        PROTOTYPES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id(raw));
    } else {
        CLASSES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id(raw));
    }
}

fn result(text: &str) -> *mut c_void {
    resources::task_string(&text.encode_utf16().collect::<Vec<_>>(), 0u16)
        .map_or(null_mut(), |p| p.cast())
}
pub(crate) fn xml(raw: *mut c_void) -> *mut c_void {
    PROTOTYPES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id(raw))
        .map_or(null_mut(), |p| result(&p.xml))
}
pub(crate) fn name(raw: *mut c_void, assembly: bool) -> *mut c_void {
    CLASSES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id(raw))
        .map_or(null_mut(), |c| {
            result(if assembly { &c.assembly } else { &c.name })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn push(data: &mut Vec<u8>, s: &str) {
        data.extend((s.len() as u32).to_le_bytes());
        data.extend(s.as_bytes());
    }
    #[test]
    fn linked_records_keep_group_and_text_boundaries() {
        let mut header = 1u32.to_le_bytes().to_vec();
        push(&mut header, "row");
        let mut record = header.clone();
        push(&mut record, "custom_0x00000000000000EF.class");
        record.extend(34u32.to_le_bytes());
        record.extend(1u32.to_le_bytes());
        push(&mut record, "<x>я</x>\0");
        let p = parse_prototype(&record).unwrap();
        assert_eq!(p.xml, "<x>я</x>");
        assert_eq!(
            class_key(&p.class, p.group),
            Some(Tgi {
                type_id: DATA_CLASS,
                instance: 239,
                group: 34
            })
        );
        assert!(parse_prototype(&record[..record.len() - 1]).is_none());
        push(&mut header, "Registry");
        push(&mut header, "Town.Row");
        header.extend(0u32.to_le_bytes());
        let class = parse_class(&header).unwrap();
        assert_eq!(class.name, "Town.Row");
        assert_eq!(class.assembly, "Registry");
        assert_eq!(class_key("00000003!Town", 4).unwrap().group, 3);
        header[0] = 2;
        assert!(parse_class(&header).is_none());
    }
}
