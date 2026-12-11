//! Window identity for the headless managed bootstrap.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex};

use anyhow::{ensure, Result};
use oh_dbpf::Tgi;
use quick_xml::{events::Event, Reader};

const MAIN_WINDOW: u32 = 1;
const WINDOW_CLASS: u32 = 0x4ec1_b8d8;
const LAYOUT_TYPE: u32 = 0x025c_95b6;

static WINDOWS: LazyLock<Mutex<WindowRegistry>> = LazyLock::new(|| {
    Mutex::new(WindowRegistry {
        next: MAIN_WINDOW + 1,
        layouts: BTreeMap::new(),
    })
});

struct WindowRegistry {
    next: u32,
    layouts: BTreeMap<u32, BTreeMap<i32, u32>>,
}

impl WindowRegistry {
    fn add_layout(&mut self, ids: BTreeSet<i32>) -> Option<u32> {
        let layout = self.next;
        let end = layout
            .checked_add(1)?
            .checked_add(ids.len().try_into().ok()?)?;
        self.layouts
            .insert(layout, ids.into_iter().zip(layout + 1..end).collect());
        self.next = end;
        Some(layout)
    }

    fn exported_window(&self, layout: u32, export_id: i32) -> Option<u32> {
        self.layouts.get(&layout)?.get(&export_id).copied()
    }

    fn is_window(&self, handle: u32) -> bool {
        self.layouts
            .values()
            .any(|exports| exports.values().any(|&window| window == handle))
    }
}

pub(crate) fn main_window() -> u32 {
    MAIN_WINDOW
}

pub(crate) fn class_id(handle: u32) -> u32 {
    if handle == MAIN_WINDOW
        || WINDOWS
            .lock()
            .is_ok_and(|windows| windows.is_window(handle))
    {
        WINDOW_CLASS
    } else {
        0
    }
}

/// `UIManager_GetCustomControlIDImpl` (`0x77A660`) returns the id of a
/// custom control and 0 for an invalid handle or a standard window. Every
/// headless window is a standard `Window`.
pub(crate) fn custom_control_id(_handle: u32) -> u32 {
    0
}

/// `UIManager_DestroyWindowImpl` (`0x779430`) releases the reference that a
/// handle lookup (`GetMainWindowImpl` `0x779540`, `GetChildByIDImpl`
/// `0x77A7D0`) added before returning the handle. The window itself stays
/// held by its parent, so nothing a script can observe changes.
pub(crate) fn destroy_window(_handle: u32) {}

/// TS3W's native UI host gives the main window child windows that no layout
/// describes, among them the scene window (`0x034B248B`) and the top UI
/// window (`0x0372D500`). The headless host creates none of them: this is an
/// OpenHood decision, so a direct child of the main window is never found.
/// `UIManager_GetChildByIDImpl` (`0x77A7D0`) returns 0 for a handle without a
/// live window. Children of layout windows and recursive searches are not
/// modelled.
pub(crate) fn child_by_id(handle: u32, _id: u32, recursive: bool) -> u32 {
    if class_id(handle) != 0 && (handle != MAIN_WINDOW || recursive) {
        crate::saved_native_reader::record_unimplemented("UIManager_GetChildByIDImpl");
    }
    0
}

/// The headless host has no pointer device. Its cursor rests at the screen
/// origin, which no displayed window covers, so `UIManager_GetWindowFromPointImpl`
/// finds no window there. TS3W reads both from its input and window manager
/// (`0x77ADB0`, `0x779650`).
pub(crate) const HEADLESS_CURSOR: [f32; 2] = [0.0, 0.0];

/// # Safety
///
/// A non-null `out` must be writable for two `f32` values.
#[allow(unsafe_code)]
pub(crate) unsafe fn cursor_position(out: *mut core::ffi::c_void) {
    if !out.is_null() {
        unsafe { out.cast::<[f32; 2]>().write_unaligned(HEADLESS_CURSOR) };
    }
}

pub(crate) fn window_from_point(_point: *mut core::ffi::c_void) -> u32 {
    0
}

pub(crate) fn load_layout(instance: u64, group: u32, type_id: u32) -> u32 {
    if type_id != LAYOUT_TYPE {
        return 0;
    }
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    let Ok(Some(bytes)) = crate::resources::installed_bytes(key) else {
        return 0;
    };
    let Ok(exports) = window_exports(&bytes) else {
        return 0;
    };
    WINDOWS
        .lock()
        .ok()
        .and_then(|mut windows| windows.add_layout(exports))
        .unwrap_or(0)
}

pub(crate) fn exported_window(layout: u32, export_id: i32) -> u32 {
    WINDOWS
        .lock()
        .ok()
        .and_then(|windows| windows.exported_window(layout, export_id))
        .unwrap_or(0)
}

fn window_exports(bytes: &[u8]) -> Result<BTreeSet<i32>> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut reader = Reader::from_reader(bytes);
    let mut depth = 0usize;
    let mut found_graph = false;
    let mut exports = BTreeSet::new();
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                if depth == 0 {
                    ensure!(
                        !found_graph && tag.name().as_ref() == b"graph",
                        "expected one layout graph"
                    );
                    let mut class = false;
                    let mut kind = false;
                    for attribute in tag.attributes() {
                        let attribute = attribute?;
                        class |= attribute.key.as_ref() == b"class"
                            && attribute.value.as_ref() == b"Layout";
                        kind |= attribute.key.as_ref() == b"type"
                            && attribute.value.as_ref() == b"Layout";
                    }
                    ensure!(class && kind, "expected a layout graph");
                    found_graph = true;
                } else if depth == 1 && tag.name().as_ref() == b"object" {
                    let mut window = false;
                    let mut class = None;
                    let mut id = None;
                    for attribute in tag.attributes() {
                        let attribute = attribute?;
                        match attribute.key.as_ref() {
                            b"cls" => window = attribute.value.as_ref() == b"Window",
                            b"clsid" => class = hex(&attribute.value),
                            b"id" => id = hex(&attribute.value),
                            _ => {}
                        }
                    }
                    if window && class == Some(WINDOW_CLASS) {
                        if let Some(id) = id {
                            ensure!(exports.insert(id as i32), "duplicate layout export");
                        }
                    }
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
            }
            Event::End(_) => {
                ensure!(depth > 0, "unexpected layout closing tag");
                depth -= 1;
            }
            Event::DocType(_) => anyhow::bail!("unexpected layout document type"),
            Event::Eof => {
                ensure!(found_graph && depth == 0, "incomplete layout graph");
                return Ok(exports);
            }
            _ => {}
        }
    }
}

fn hex(value: &[u8]) -> Option<u32> {
    let digits = value.strip_prefix(b"0x")?;
    u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_main_handle_has_a_window_class_before_loading() {
        assert_eq!(class_id(main_window()), WINDOW_CLASS);
        assert_eq!(class_id(0), 0);
        assert_eq!(class_id(u32::MAX), 0);
    }

    #[test]
    #[allow(unsafe_code)]
    fn the_headless_pointer_rests_outside_every_window() {
        let mut cursor = [1.0_f32, 2.0];
        unsafe { cursor_position(cursor.as_mut_ptr().cast()) };
        assert_eq!(cursor, HEADLESS_CURSOR);
        assert_eq!(window_from_point(cursor.as_mut_ptr().cast()), 0);
        assert_eq!(custom_control_id(0), 0);
        assert_eq!(custom_control_id(main_window()), 0);
        destroy_window(0);
        destroy_window(main_window());
    }

    #[test]
    fn the_headless_main_window_has_no_native_children() {
        for id in [0x034B_248B, 0x0372_D500] {
            assert_eq!(child_by_id(main_window(), id, false), 0);
            assert_eq!(child_by_id(0, id, false), 0);
            assert_eq!(child_by_id(u32::MAX, id, true), 0);
        }
    }

    #[test]
    fn layout_registry_exposes_verified_standard_windows() -> Result<()> {
        let fixture = b"\xef\xbb\xbf<graph class=\"Layout\" type=\"Layout\">\
            <object cls=\"Window\" clsid=\"0x4ec1b8d8\" id=\"0x8\"/>\
            <object cls=\"Other\" clsid=\"0x4ec1b8d8\" id=\"0x9\"/>\
            <object cls=\"Window\" clsid=\"0x12345678\" id=\"0xa\"/>\
            </graph>";
        let mut windows = WindowRegistry {
            next: MAIN_WINDOW + 1,
            layouts: BTreeMap::new(),
        };
        let layout = windows.add_layout(window_exports(fixture)?).unwrap();
        let window = windows.exported_window(layout, 8).unwrap();
        assert_ne!(window, layout);
        assert_ne!(window, MAIN_WINDOW);
        assert!(windows.is_window(window));
        assert!(!windows.is_window(layout));
        assert_eq!(windows.exported_window(layout, 9), None);
        assert_eq!(windows.exported_window(layout, 10), None);
        assert!(window_exports(b"<graph class=\"Layout\" type=\"Layout\">").is_err());
        Ok(())
    }
}
