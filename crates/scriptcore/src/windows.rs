//! Window identity for the headless managed bootstrap.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex};

use anyhow::{ensure, Result};
use oh_dbpf::Tgi;
use quick_xml::{events::Event, Reader};

const MAIN_WINDOW: u32 = 1;
const WINDOW_CLASS: u32 = 0x4ec1_b8d8;
const LAYOUT_TYPE: u32 = 0x025c_95b6;

/// The window flags property, `0xEEC1B000`, at `+0x70` in the window
/// property table (`0x114E580`).
const FLAGS_PROPERTY: u32 = 0xeec1_b000;
/// The window id property, `0xEEC1B001`, at `+0x38` (`0x114E558`).
const ID_PROPERTY: u32 = 0xeec1_b001;
/// Flags the window constructor (`0x515C80`) stores at `+0x70`.
const NEW_WINDOW_FLAGS: u32 = 0x2003;
/// A child with this flag stays ahead of children added after it.
const LEADING_CHILD: u32 = 0x40;

/// `UIManager_InitUIHierarchyImpl` (`0x77A130`): parent id (0 for the main
/// window), child id and whether the child gets flag `0x40`, in call order.
const UI_HIERARCHY: [(u32, u32, bool); 19] = [
    (0, 0x0372_D500, false),
    (0x0372_D500, 0x0372_D50C, false),
    (0x0372_D500, 0x0372_D511, false),
    (0x0372_D500, 0x0372_D502, false),
    (0x0372_D502, 0x0372_D503, false),
    (0x0372_D500, 0x0372_D50D, false),
    (0x0372_D502, 0x0372_D50B, true),
    (0x0372_D500, 0x0372_D50E, false),
    (0x0372_D500, 0x0372_D504, false),
    (0x0372_D500, 0x0372_D505, false),
    (0x0372_D500, 0x0372_D506, false),
    (0x0372_D500, 0x0372_D50A, false),
    (0x0372_D500, 0x0372_D50F, false),
    (0x0372_D500, 0x0372_D510, false),
    (0x0372_D500, 0x0372_D512, false),
    (0x0372_D500, 0x0372_D507, false),
    (0x0372_D500, 0x0372_D508, false),
    (0x0372_D500, 0x0372_D501, false),
    (0x0372_D501, 0x0372_D509, true),
];

static WINDOWS: LazyLock<Mutex<WindowRegistry>> =
    LazyLock::new(|| Mutex::new(WindowRegistry::new()));

/// A window that TS3W's native code creates without a layout.
struct NativeWindow {
    id: u32,
    flags: u32,
    children: Vec<u32>,
}

struct WindowRegistry {
    next: u32,
    layouts: BTreeMap<u32, BTreeMap<i32, u32>>,
    native: BTreeMap<u32, NativeWindow>,
}

impl WindowRegistry {
    fn new() -> Self {
        Self {
            next: MAIN_WINDOW + 1,
            layouts: BTreeMap::new(),
            native: BTreeMap::from([(
                MAIN_WINDOW,
                NativeWindow {
                    id: 0,
                    flags: 0,
                    children: Vec::new(),
                },
            )]),
        }
    }

    /// `0x779FD0`: finds the parent (the main window for id 0, otherwise a
    /// recursive search from it), creates a window with the parent's area,
    /// gives it the id and flags `0x10`, `0x40` when asked, and `0x4000`.
    fn add_native(&mut self, parent_id: u32, id: u32, leading: bool) -> Option<u32> {
        let parent = if parent_id == 0 {
            MAIN_WINDOW
        } else {
            self.native_child(MAIN_WINDOW, parent_id, true)?
        };
        let handle = self.next;
        self.next = handle.checked_add(1)?;
        // `0x514FA0` inserts ahead of the first child without flag 0x40.
        let siblings = &self.native.get(&parent)?.children;
        let position = siblings
            .iter()
            .position(|child| {
                self.native
                    .get(child)
                    .map_or(true, |window| window.flags & LEADING_CHILD == 0)
            })
            .unwrap_or(siblings.len());
        self.native
            .get_mut(&parent)?
            .children
            .insert(position, handle);
        let flags = NEW_WINDOW_FLAGS | 0x10 | 0x4000 | if leading { LEADING_CHILD } else { 0 };
        self.native.insert(
            handle,
            NativeWindow {
                id,
                flags,
                children: Vec::new(),
            },
        );
        Some(handle)
    }

    /// `0x514100`: children in list order; a recursive search descends into
    /// each child before trying the next one.
    fn native_child(&self, handle: u32, id: u32, recursive: bool) -> Option<u32> {
        for &child in &self.native.get(&handle)?.children {
            if self
                .native
                .get(&child)
                .is_some_and(|window| window.id == id)
            {
                return Some(child);
            }
            if recursive {
                if let Some(found) = self.native_child(child, id, true) {
                    return Some(found);
                }
            }
        }
        None
    }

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
        self.native.contains_key(&handle)
            || self
                .layouts
                .values()
                .any(|exports| exports.values().any(|&window| window == handle))
    }
}

pub(crate) fn main_window() -> u32 {
    MAIN_WINDOW
}

pub(crate) fn class_id(handle: u32) -> u32 {
    if WINDOWS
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

/// `UIManager_InitUIHierarchyImpl` (`0x77A130`) runs only while the UI
/// main window exists, which the headless host always has. It builds the
/// top UI window `0x0372D500` and its layers in TS3W's order.
pub(crate) fn init_ui_hierarchy() {
    let Ok(mut windows) = WINDOWS.lock() else {
        return;
    };
    for (parent, id, leading) in UI_HIERARCHY {
        windows.add_native(parent, id, leading);
    }
}

/// TS3W's native UI host also gives the main window children that no
/// script call creates, among them the scene window (`0x034B248B`). The
/// headless host creates none of them: this is an OpenHood decision.
/// `UIManager_GetChildByIDImpl` (`0x77A7D0`) searches the children with
/// `0x514100` and returns 0 for a handle without a live window. Layout
/// windows have no modelled children, so a search that misses below a
/// layout window or after a layout was loaded is recorded as unsupported.
pub(crate) fn child_by_id(handle: u32, id: u32, recursive: bool) -> u32 {
    let Ok(windows) = WINDOWS.lock() else {
        return 0;
    };
    if let Some(found) = windows.native_child(handle, id, recursive) {
        return found;
    }
    let layout_window = !windows.native.contains_key(&handle) && windows.is_window(handle);
    let reaches_layouts = recursive && !windows.layouts.is_empty();
    drop(windows);
    if layout_window || reaches_layouts {
        crate::saved_native_reader::record_unimplemented("UIManager_GetChildByIDImpl");
    }
    0
}

/// `UIManager_GetUInt32PropertyImpl` (`0x77B3C0`) for the flags and id of
/// a window built by `0x77A130`. Other windows and properties are not
/// modelled and give `None`.
pub(crate) fn uint32_property(handle: u32, property: u32) -> Option<u32> {
    if handle == MAIN_WINDOW {
        return None;
    }
    let windows = WINDOWS.lock().ok()?;
    let window = windows.native.get(&handle)?;
    match property {
        FLAGS_PROPERTY => Some(window.flags),
        ID_PROPERTY => Some(window.id),
        _ => None,
    }
}

/// `UIManager_SetUInt32PropertyImpl` (`0x77D570`) sets the flags of a
/// window built by `0x77A130` bit by bit through `0x5147D0`. Its side
/// effects reach the renderer and layout only, which the headless host does
/// not have. Returns false when the window or property is not modelled.
pub(crate) fn set_uint32_property(handle: u32, property: u32, value: u32) -> bool {
    if property != FLAGS_PROPERTY || handle == MAIN_WINDOW {
        return false;
    }
    let Ok(mut windows) = WINDOWS.lock() else {
        return false;
    };
    let Some(window) = windows.native.get_mut(&handle) else {
        return false;
    };
    window.flags = value;
    true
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
    fn the_headless_main_window_has_no_scene_window() {
        assert_eq!(child_by_id(main_window(), 0x034B_248B, false), 0);
        for id in [0x034B_248B, 0x0372_D500] {
            assert_eq!(child_by_id(0, id, false), 0);
            assert_eq!(child_by_id(u32::MAX, id, true), 0);
        }
    }

    fn hierarchy() -> WindowRegistry {
        let mut windows = WindowRegistry::new();
        for (parent, id, leading) in UI_HIERARCHY {
            assert!(windows.add_native(parent, id, leading).is_some(), "{id:#x}");
        }
        windows
    }

    #[test]
    fn the_ui_hierarchy_hangs_its_layers_under_the_top_window() {
        let windows = hierarchy();
        let top = windows
            .native_child(MAIN_WINDOW, 0x0372_D500, false)
            .unwrap();
        assert_eq!(windows.native[&MAIN_WINDOW].children, [top]);
        let map_tags = windows.native_child(top, 0x0372_D50C, false).unwrap();
        assert_eq!(windows.native_child(MAIN_WINDOW, 0x0372_D50C, false), None);
        assert_eq!(
            windows.native_child(MAIN_WINDOW, 0x0372_D50C, true),
            Some(map_tags)
        );
        let pair = windows.native_child(top, 0x0372_D502, false).unwrap();
        assert_eq!(windows.native_child(top, 0x0372_D50B, false), None);
        let ids = |handle: u32| -> Vec<u32> {
            windows.native[&handle]
                .children
                .iter()
                .map(|child| windows.native[child].id)
                .collect()
        };
        // Each new child goes ahead of the first child without flag 0x40.
        assert_eq!(ids(pair), [0x0372_D50B, 0x0372_D503]);
        assert_eq!(
            ids(top),
            [
                0x0372_D501,
                0x0372_D508,
                0x0372_D507,
                0x0372_D512,
                0x0372_D510,
                0x0372_D50F,
                0x0372_D50A,
                0x0372_D506,
                0x0372_D505,
                0x0372_D504,
                0x0372_D50E,
                0x0372_D50D,
                0x0372_D502,
                0x0372_D511,
                0x0372_D50C,
            ]
        );
        assert_eq!(windows.native[&map_tags].flags, 0x6013);
        let leading = windows.native_child(top, 0x0372_D509, true).unwrap();
        assert_eq!(windows.native[&leading].flags, 0x6053);
        assert!(windows.is_window(leading));
    }

    #[test]
    fn a_layer_under_a_missing_parent_is_not_created() {
        let mut windows = WindowRegistry::new();
        assert_eq!(windows.add_native(0x0372_D500, 0x0372_D50C, false), None);
        assert!(windows.native[&MAIN_WINDOW].children.is_empty());
    }

    #[test]
    fn layout_registry_exposes_verified_standard_windows() -> Result<()> {
        let fixture = b"\xef\xbb\xbf<graph class=\"Layout\" type=\"Layout\">\
            <object cls=\"Window\" clsid=\"0x4ec1b8d8\" id=\"0x8\"/>\
            <object cls=\"Other\" clsid=\"0x4ec1b8d8\" id=\"0x9\"/>\
            <object cls=\"Window\" clsid=\"0x12345678\" id=\"0xa\"/>\
            </graph>";
        let mut windows = WindowRegistry::new();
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
