//! Commands registered by scripts. Only the simulator thread invokes
//! delegates, after releasing the command registry lock.
pub(crate) mod cheats;

use std::{
    collections::{BTreeMap, VecDeque},
    ffi::c_void,
    ptr::null_mut,
    sync::{Mutex, OnceLock, PoisonError},
};

type Dispatch = extern "system" fn(i32, u32, *mut c_void, usize) -> i32;
static DISPATCH: OnceLock<Dispatch> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_command_set_dispatch(callback: Option<Dispatch>) -> i32 {
    match callback {
        Some(f) if DISPATCH.set(f).is_ok() => 1,
        _ => -1,
    }
}

#[derive(Default)]
struct Registry {
    definitions: BTreeMap<u32, Definition>,
    native: BTreeMap<u32, (Definition, cheats::Kind)>,
    pending: VecDeque<(u32, Option<cheats::Kind>, Vec<u8>)>,
}

struct Definition {
    name: Vec<u16>,
    help: Vec<u16>,
    hidden: bool,
}

static COMMANDS: std::sync::LazyLock<Mutex<Registry>> =
    std::sync::LazyLock::new(|| Mutex::new(Registry::default()));
fn registry() -> std::sync::MutexGuard<'static, Registry> {
    COMMANDS.lock().unwrap_or_else(PoisonError::into_inner)
}

#[link(name = "msvcrt")]
extern "C" {
    fn towlower(c: u16) -> u16;
    fn wcstol(s: *const u16, end: *mut *mut u16, base: i32) -> i32;
    fn wcstod(s: *const u16, end: *mut *mut u16) -> f64;
    fn _wcstoui64(s: *const u16, end: *mut *mut u16, base: i32) -> u64;
    fn _wcstoi64(s: *const u16, end: *mut *mut u16, base: i32) -> i64;
}

fn fold(c: u16) -> u16 {
    // SAFETY: the Windows CRT accepts one wint_t.
    unsafe { towlower(c) }
}

fn id(name: &[u16]) -> u32 {
    name.iter().fold(0x811c9dc5u32, |h, &unit| {
        h.wrapping_mul(0x01000193) ^ u32::from(fold(unit))
    })
}

impl Registry {
    fn find(&self, name: &[u16]) -> Option<&Definition> {
        let key = id(name);
        self.definitions
            .get(&key)
            .or_else(|| self.native.get(&key).map(|(definition, _)| definition))
            .filter(|d| {
                d.name
                    .iter()
                    .copied()
                    .map(fold)
                    .eq(name.iter().copied().map(fold))
            })
    }
    fn list(&self) -> Vec<u16> {
        let mut rows: Vec<_> = self
            .definitions
            .values()
            .chain(self.native.iter().filter_map(|(key, (definition, _))| {
                (!self.definitions.contains_key(key)).then_some(definition)
            }))
            .filter(|d| !d.hidden)
            .map(|d| {
                let mut row = d.name.clone();
                row.extend(" - ".encode_utf16());
                row.extend_from_slice(&d.help);
                row.push(10);
                row
            })
            .collect();
        rows.sort_by_cached_key(|row| {
            row.iter()
                .map(|&c| if c <= 255 { fold(c) } else { c })
                .collect::<Vec<_>>()
        });
        rows.into_iter().flatten().collect()
    }
}

/// # Safety
/// The caller borrows an Interface-marshaled managed delegate through registration.
pub(crate) unsafe fn register_interface(
    name: Option<Vec<u16>>,
    help: Option<Vec<u16>>,
    handler: *mut c_void,
    hidden: i32,
) -> i8 {
    // SAFETY: The original import lends a COM interface for this call only.
    let Some(token) = (unsafe { crate::native::delegate::Token::borrow(handler) }) else {
        return 0;
    };
    register(name, help, token.get() as *mut c_void, hidden)
}

pub(crate) fn register(
    name: Option<Vec<u16>>,
    help: Option<Vec<u16>>,
    handler: *mut c_void,
    hidden: i32,
) -> i8 {
    let (Some(name), Some(help), Some(dispatch)) = (name, help, DISPATCH.get()) else {
        return 0;
    };
    let key = id(&name);
    let mut table = registry();
    // The input handle is borrowed. The bridge retains the actual delegate.
    if dispatch(1, key, handler, 0) != 1 {
        return 0;
    }
    table.definitions.insert(
        key,
        Definition {
            name,
            help,
            hidden: hidden as u8 != 0,
        },
    );
    1
}

pub(crate) fn unregister(name: Option<Vec<u16>>) {
    let Some(name) = name else { return };
    let mut table = registry();
    let key = id(&name);
    if table.definitions.remove(&key).is_some() {
        if let Some(dispatch) = DISPATCH.get() {
            dispatch(2, key, null_mut(), 0);
        }
    }
}

fn string(text: &[u16]) -> *mut c_void {
    crate::resources::task_string(text, 0).map_or(null_mut(), |p| p.cast())
}
pub(crate) fn list() -> *mut c_void {
    string(&registry().list())
}
pub(crate) fn help(name: Option<Vec<u16>>) -> *mut c_void {
    let Some(name) = name else { return null_mut() };
    let table = registry();
    string(table.find(&name).map_or(&[][..], |d| d.help.as_slice()))
}

// The walker separates spaces and tabs outside double quotes. Only a
// matched outer pair is removed. Backslashes have no escape semantics.
fn word(text: &[u16], cursor: &mut usize) -> Option<std::ops::Range<usize>> {
    while *cursor < text.len() && matches!(text[*cursor], 9 | 32) {
        *cursor += 1;
    }
    if *cursor >= text.len() {
        return None;
    }
    let start = *cursor;
    let mut quoted = false;
    while *cursor < text.len() {
        let c = text[*cursor];
        if !quoted && matches!(c, 9 | 32) {
            break;
        }
        if c == 34 {
            quoted = !quoted;
        }
        *cursor += 1;
    }
    let end = *cursor;
    if end > start + 1 && text[start] == 34 && text[end - 1] == 34 {
        Some(start + 1..end - 1)
    } else {
        Some(start..end)
    }
}

fn encode(input: &[u16], range: std::ops::Range<usize>, output: &mut Vec<u8>) {
    assert_eq!(input.last(), Some(&0));
    let token = &input[range.clone()];
    // Numeric and Boolean probes see the remaining NUL-terminated input.
    // Text uses only the bounded token. In particular a Boolean followed by
    // another argument does not compare equal to a standalone literal.
    let tail = &input[range.start..input.len() - 1];
    let data = tail.as_ptr();
    let digit = |c: u16| (48..=57).contains(&c);
    // SAFETY: execute appends a terminator before obtaining any ranges.
    unsafe {
        if tail.starts_with(&[48, 120]) {
            output.push(1);
            output.extend(_wcstoui64(data, null_mut(), 16).to_le_bytes());
            return;
        }
        if tail.starts_with(&[45, 48, 120]) {
            output.push(2);
            output.extend(_wcstoi64(data, null_mut(), 16).to_le_bytes());
            return;
        }
        if tail.first().is_some_and(|&v| digit(v))
            || (tail.first() == Some(&45) && tail.get(1).is_some_and(|&v| digit(v)))
        {
            if matches!(
                tail.iter().find(|&&c| matches!(c, 46 | 101 | 69 | 32)),
                Some(46 | 101 | 69)
            ) {
                output.push(3);
                output.extend((wcstod(data, null_mut()) as f32).to_le_bytes());
            } else {
                output.push(4);
                output.extend(wcstol(data, null_mut(), 10).to_le_bytes());
            }
            return;
        }
    }
    if tail.len() <= 5 {
        match String::from_utf16_lossy(tail).to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" | "t" | "y" => {
                output.push(5);
                return;
            }
            "false" | "off" | "no" | "f" | "n" => {
                output.push(6);
                return;
            }
            _ => {}
        }
    }
    output.push(7);
    output.extend((token.len() as u32).to_le_bytes());
    for &c in token {
        output.extend(c.to_le_bytes());
    }
}

pub(crate) fn execute(line: Option<Vec<u16>>) -> i8 {
    let Some(mut text) = line else { return 0 };
    let mut cursor = 0;
    let len = text.len();
    let Some(first) = word(&text, &mut cursor) else {
        return 0;
    };
    let key = id(&text[first.clone()]);
    let native = {
        let table = registry();
        if key == u32::MAX || table.find(&text[first]).is_none() {
            return 0;
        }
        table
            .native
            .get(&key)
            .filter(|_| !table.definitions.contains_key(&key))
            .map(|(_, kind)| *kind)
    };
    text.push(0);
    let mut args = Vec::new();
    while let Some(range) = word(&text[..len], &mut cursor) {
        encode(&text, range, &mut args);
    }
    registry().pending.push_back((key, native, args));
    1
}

pub(crate) fn advance() {
    let pending = std::mem::take(&mut registry().pending);
    for (id, native, mut args) in pending {
        if let Some(kind) = native {
            let active = registry().native.contains_key(&id);
            if active {
                kind.invoke(&args);
            }
        } else if DISPATCH.get().map_or(true, |dispatch| {
            let status = dispatch(3, id, args.as_mut_ptr().cast(), args.len());
            status < 0 && !crate::callback::ran(status)
        }) {
            crate::saved_native_reader::record_unimplemented("Command_ExecuteCommandStringImpl");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn a_hidden_definition_can_have_help_and_be_replaced() {
        let mut t = Registry::default();
        for (name, help, hidden) in [
            ("Zoo", "z", false),
            ("Another", "first", false),
            ("ZOO", "last", true),
        ] {
            t.definitions.insert(
                id(&units(name)),
                Definition {
                    name: units(name),
                    help: units(help),
                    hidden,
                },
            );
        }
        assert_eq!(t.list(), units("Another - first\n"));
        assert_eq!(t.find(&units("zOo")).unwrap().help, units("last"));
    }
    #[test]
    fn quotes_keep_spaces_and_preserve_an_empty_argument() {
        let line = units("  x\t\"a b\" \"\" -3.25e1 no");
        let mut cursor = 0;
        let mut values = Vec::new();
        while let Some(range) = word(&line, &mut cursor) {
            values.push(String::from_utf16(&line[range]).unwrap());
        }
        assert_eq!(values, ["x", "a b", "", "-3.25e1", "no"]);
    }
    #[test]
    fn message_preserves_the_native_numeric_widths() {
        let mut line = units("0xffffffffffffffff -0x44 3.25 -7 yes");
        let end = line.len();
        line.push(0);
        let mut args = Vec::new();
        let mut cursor = 0;
        while let Some(range) = word(&line[..end], &mut cursor) {
            encode(&line, range, &mut args);
        }
        assert_eq!(
            (args[0], args[9], args[18], args[23], args[28]),
            (1, 2, 3, 4, 5)
        );
        assert_eq!(args[1..9], u64::MAX.to_le_bytes());
        assert_eq!(args[10..18], (-68i64).to_le_bytes());
        assert_eq!(args[19..23], 3.25f32.to_le_bytes());
    }
}
