//! The window manager keeps tracking its base cursor during an override.
//! The hardware provider is consulted before registered cursor windows.

use super::{
    attribute, decimal, lock, number, uint32_field, WindowRegistry, CURSOR_PROPERTY, WINDOWS,
};
use crate::{resources, ui_frame::UiCursorV1, ui_image_frame::UiImageKeyV1};
use oh_dbpf::Tgi;
use quick_xml::{events::Event, Reader};
use std::collections::BTreeMap;

const ARROW: u32 = 0x1002;
const TABLE: Tgi = Tgi {
    type_id: 0x0333_406c,
    group: 0,
    instance: 0xec02_d49d_2f96_d14c,
};

fn hardware_cursors(
    text: &str,
    available: impl Fn(Tgi) -> bool,
) -> anyhow::Result<BTreeMap<u32, UiCursorV1>> {
    let mut result = BTreeMap::new();
    let mut reader = Reader::from_str(text);
    let mut depth = 0usize;
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                if depth == 0 && tag.name().as_ref() != b"CursorSet" {
                    break;
                }
                let cursor = depth == 1 && tag.name().as_ref() == b"Cursor";
                depth += usize::from(matches!(event, Event::Start(_)));
                if !cursor {
                    continue;
                }
                let Some(id) = attribute(tag, b"id")?.and_then(|mut bytes| {
                    bytes.make_ascii_lowercase();
                    number(&bytes)
                }) else {
                    continue;
                };
                let Some(image) = attribute(tag, b"image")? else {
                    continue;
                };
                let key = Tgi {
                    type_id: 0x2f7d_0004,
                    group: 0,
                    instance: crate::clip_ids::name_hash(&image),
                };
                if !available(key) {
                    continue;
                }
                let coord =
                    |value: Option<Vec<u8>>| value.as_deref().and_then(decimal).unwrap_or(0);
                result.insert(
                    id,
                    UiCursorV1 {
                        id,
                        image: UiImageKeyV1 {
                            type_id: key.type_id,
                            group: key.group,
                            instance: key.instance,
                        },
                        hotspot: [
                            coord(attribute(tag, b"hotx")?),
                            coord(attribute(tag, b"hoty")?),
                        ],
                        window: 0,
                    },
                );
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(result)
}

fn installed_hardware() -> Option<BTreeMap<u32, UiCursorV1>> {
    let bytes = resources::installed_bytes(TABLE).ok()??;
    let text = resources::decode_xml_text(&bytes).ok()?;
    hardware_cursors(&text, |key| {
        resources::installed_bytes(key)
            .ok()
            .flatten()
            .is_some_and(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
    })
    .ok()
}

#[derive(Default)]
pub(super) struct Manager {
    hover: Option<u32>,
    pub(super) pointer: Option<crate::ui_frame::LivePointerV1>,
    pub(super) pending_position: Option<[i32; 2]>,
    pub(super) rotation_origin: Option<[f32; 2]>,
    pub(super) rotation_last: Option<[f32; 2]>,
    freeze_origin: Option<[f32; 2]>,
    base: u32,
    override_id: u32,
    active: Option<UiCursorV1>,
    hardware: Option<BTreeMap<u32, UiCursorV1>>,
}

impl Manager {
    pub(super) fn freeze(&mut self, on: bool) {
        if on {
            let Some(pointer) = self.pointer else { return };
            self.freeze_origin.get_or_insert(pointer.position);
            self.recenter();
        } else if let Some(origin) = self.freeze_origin.take() {
            self.request_position(origin);
        }
    }

    pub(super) fn recenter(&mut self) {
        if self.freeze_origin.is_some() {
            if let Some(pointer) = self.pointer {
                let center = pointer.root_size.map(|size| (size * 0.5).round_ties_even());
                if center != pointer.position {
                    self.request_position(center);
                }
            }
        }
    }

    /// A platform request changes the observed position only when the host
    /// supplies its next pointer event. Keep the last target for this frame.
    pub(super) fn request_position(&mut self, point: [f32; 2]) {
        if self.pointer.is_some() && point.iter().all(|v| v.is_finite()) {
            self.pending_position = Some(point.map(|v| v.round_ties_even() as i32));
        }
    }

    pub(super) fn clear_pointer(&mut self) {
        self.pointer = None;
        self.freeze_origin = None;
        self.rotation_origin = None;
        self.rotation_last = None;
        self.pending_position = None;
    }

    pub(super) fn active_window(&self) -> Option<u32> {
        self.active
            .map(|cursor| cursor.window)
            .filter(|&id| id != 0 && id != super::MAIN_WINDOW)
    }

    pub(super) fn forget_window(&mut self, window: u32) {
        if self.hover == Some(window) {
            self.hover = None;
        }
        if self.pointer.is_some_and(|pointer| pointer.handle == window) {
            self.clear_pointer();
        }
    }
}

impl WindowRegistry {
    fn resolve_cursor(&mut self) {
        let cursor = &mut self.cursor;
        let id = match (cursor.override_id, cursor.base) {
            (0, 0) => ARROW,
            (0, base) => base,
            (id, _) => id,
        };
        if cursor.hardware.is_none() {
            cursor.hardware = installed_hardware();
        }
        cursor.active = Some(
            if let Some(bitmap) = cursor.hardware.as_ref().and_then(|map| map.get(&id)) {
                *bitmap
            } else if (0x1001..=0x100d).contains(&id) {
                UiCursorV1 {
                    id,
                    ..Default::default()
                }
            } else if let Some(&(window, hotspot)) = self.cursors.get(&id) {
                UiCursorV1 {
                    id,
                    window,
                    hotspot,
                    ..Default::default()
                }
            } else {
                UiCursorV1::default()
            },
        );
    }

    fn set_override_cursor(&mut self, id: u32) {
        self.cursor.override_id = id;
        self.resolve_cursor();
    }

    fn refresh_cursor(&mut self, invalidated: Option<u32>) {
        let mut current = self.cursor.hover;
        let mut base = 0;
        let mut relevant = invalidated.is_none();
        while let Some(handle) = current {
            let Some(window) = self.windows.get(&handle) else {
                break;
            };
            relevant |= invalidated == current;
            if base == 0 {
                base = uint32_field(self, handle, CURSOR_PROPERTY).unwrap_or(0);
            }
            if relevant && base != 0 {
                break;
            }
            current = window.parent;
        }
        if relevant && self.cursor.hover.is_some() && base != self.cursor.base {
            self.cursor.base = base;
            self.resolve_cursor();
        }
    }

    pub(super) fn pointer_window(&mut self, handle: u32) -> UiCursorV1 {
        if self.cursor.rotation_origin.is_some() || self.cursor.freeze_origin.is_some() {
            return UiCursorV1::default();
        }
        let hover = self.windows.contains_key(&handle).then_some(handle);
        if self.cursor.hover != hover {
            self.cursor.hover = hover;
            self.refresh_cursor(None);
        }
        if self.cursor.active.is_none() {
            self.resolve_cursor();
        }
        self.cursor.active.unwrap_or_default()
    }

    fn register_cursor(&mut self, id: u32, handle: u32, point: [f32; 2], register: bool) {
        let previous = if !register {
            self.cursors.remove(&id)
        } else if self.windows.contains_key(&handle) {
            // Truncation toward zero, with the signed integer sentinel on overflow.
            let hotspot = point.map(|value| {
                if (-2_147_483_648.0..2_147_483_648.0).contains(&value) {
                    value as i32
                } else {
                    i32::MIN
                }
            });
            self.cursors.insert(id, (handle, hotspot))
        } else {
            return;
        };
        if let Some((owner, _)) = previous {
            if self
                .cursor
                .active
                .is_some_and(|c| c.window == owner && c.id == id)
            {
                self.resolve_cursor();
            }
            self.release_windows(vec![owner]);
        }
    }

    fn window_cursor(&mut self, id: u32) -> u32 {
        let result = self.cursors.get(&id).map(|&(handle, _)| handle);
        self.retain_result(result)
    }
}

pub(crate) fn invalidate_cursor(handle: u32) {
    lock(&WINDOWS).refresh_cursor(Some(handle));
}

pub(crate) fn set_override_cursor(id: u32) {
    lock(&WINDOWS).set_override_cursor(id);
}

pub(crate) fn register_window_cursor(id: u32, handle: u32, point: [f32; 2], register: bool) {
    lock(&WINDOWS).register_cursor(id, handle, point, register);
}

pub(crate) fn window_cursor(id: u32) -> u32 {
    lock(&WINDOWS).window_cursor(id)
}

/// # Safety
///
/// A non-null output must be writable for one cursor descriptor.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn oh_update_ui_cursor_v1(window: u32, out: *mut UiCursorV1) -> i32 {
    if out.is_null() {
        return 0;
    }
    let mut registry = lock(&WINDOWS);
    registry.cursor.clear_pointer();
    let cursor = registry.pointer_window(window);
    // SAFETY: the caller provides the output storage for this synchronous call.
    unsafe { out.write_unaligned(cursor) };
    1
}

#[cfg(test)]
mod tests {
    use super::super::{PropertyValue, Window, MAIN_WINDOW, WINDOW_CLASS};
    use super::*;

    fn cursor_id(windows: &mut WindowRegistry, window: u32, id: u32) {
        windows
            .windows
            .get_mut(&window)
            .unwrap()
            .properties
            .insert(CURSOR_PROPERTY, PropertyValue::Unsigned(id));
    }

    #[test]
    fn freeze_keeps_the_first_origin_until_release_or_focus_loss() {
        let mut cursor = Manager::default();
        cursor.freeze(true);
        assert_eq!(cursor.pending_position, None);
        cursor.pointer = Some(crate::ui_frame::LivePointerV1 {
            position: [26., 14.],
            root_size: [1280., 720.],
            ..Default::default()
        });
        cursor.freeze(true);
        assert_eq!(cursor.pending_position.take(), Some([640, 360]));
        cursor.pointer.as_mut().unwrap().position = [629., 352.];
        cursor.freeze(true);
        cursor.freeze(false);
        assert_eq!(cursor.pending_position.take(), Some([26, 14]));
        cursor.freeze(true);
        cursor.clear_pointer();
        cursor.freeze(false);
        assert_eq!(cursor.pending_position, None);
    }

    #[test]
    fn cursor_request_waits_for_input_and_preserves_the_last_hit() {
        let mut cursor = Manager::default();
        cursor.request_position([10.0, 15.0]);
        assert_eq!(cursor.pending_position, None);

        let hit = crate::ui_frame::LivePointerV1 {
            handle: 7,
            position: [25.25, 50.75],
            root_size: [1024., 768.],
            scene: 1,
        };
        cursor.pointer = Some(hit);
        cursor.request_position([8.5, 11.5]);
        assert_eq!(cursor.pending_position, Some([8, 12]));
        cursor.request_position([10.75, 3.25]);
        cursor.request_position([f32::NAN, 1.]);
        cursor.request_position([1., f32::INFINITY]);
        assert_eq!(cursor.pending_position.take(), Some([11, 3]));
        assert_eq!(cursor.pointer, Some(hit));
        cursor.request_position([-1.5, 12.5]);
        assert_eq!(cursor.pending_position, Some([-2, 12]));
        cursor.forget_window(hit.handle);
        assert!(cursor.pending_position.is_none());
    }

    #[test]
    fn clear_restores_current_ancestor_including_changes_during_override() {
        let mut windows = WindowRegistry::new();
        let parent = windows.add_native(0, 4, false).unwrap();
        let child = windows.add_native(4, 5, false).unwrap();
        let other = windows.add_native(0, 6, false).unwrap();
        assert_eq!(windows.pointer_window(child).id, ARROW);
        cursor_id(&mut windows, parent, 0x1004);
        windows.refresh_cursor(Some(other));
        assert_eq!(windows.pointer_window(child).id, ARROW);
        windows.refresh_cursor(Some(parent));
        assert_eq!(windows.pointer_window(child).id, 0x1004);
        windows.set_override_cursor(0x1003);
        cursor_id(&mut windows, child, 0x1005);
        windows.refresh_cursor(Some(parent));
        assert_eq!(windows.pointer_window(child).id, 0x1003);
        windows.set_override_cursor(0);
        assert_eq!(windows.pointer_window(child).id, 0x1005);
        windows.set_override_cursor(0x1001);
        assert_eq!(windows.pointer_window(other).id, 0x1001);
        windows.set_override_cursor(0);
        assert_eq!(windows.pointer_window(other).id, ARROW);
    }

    #[test]
    fn registration_and_getter_retain_independent_window_references() {
        let mut windows = WindowRegistry::new();
        let handle = windows.allocate().unwrap();
        windows.windows.insert(handle, Window::new(WINDOW_CLASS));
        let id = u32::MAX;
        windows.set_override_cursor(id);
        assert_eq!(windows.pointer_window(0), UiCursorV1::default());
        windows.register_cursor(id, handle, [3.8, -4.2], true);
        windows.release_windows(vec![handle]);
        windows.set_override_cursor(id);
        let active = windows.pointer_window(0);
        assert_eq!((active.window, active.hotspot), (handle, [3, -4]));
        assert_eq!(windows.window_cursor(id), handle);
        windows.register_cursor(id, MAIN_WINDOW, [f32::NAN, 2.1], true);
        assert_eq!(windows.pointer_window(0).hotspot, [i32::MIN, 2]);
        assert_eq!(windows.window_cursor(id), MAIN_WINDOW);
        assert!(windows.windows.contains_key(&handle));
        windows.release_result(handle);
        assert!(!windows.windows.contains_key(&handle));
        windows.register_cursor(id, handle, [0.; 2], false);
        assert_eq!(windows.window_cursor(id), 0);
        assert_eq!(windows.pointer_window(0), UiCursorV1::default());
    }

    #[test]
    fn hardware_claims_bitmaps_then_standard_ids_before_window_provider() -> anyhow::Result<()> {
        let mut windows = WindowRegistry::new();
        let xml = r#"<CursorSet><Cursor id="0X1002" image="Test" hotx="3" hoty="-4"/>
            <Cursor id="12345" image="missing"/><Cursor id="9000" image="Test"/></CursorSet>"#;
        windows.cursor.hardware = Some(hardware_cursors(xml, |key| {
            key.instance == crate::clip_ids::name_hash(b"test")
        })?);
        for id in [ARROW, 0x100d, 12345, 9000] {
            windows.register_cursor(id, MAIN_WINDOW, [0.; 2], true);
        }
        assert_eq!(windows.pointer_window(0).hotspot, [3, -4]);
        windows.set_override_cursor(0x100d);
        assert_eq!(windows.pointer_window(0).window, 0);
        windows.set_override_cursor(12345);
        assert_eq!(windows.pointer_window(0).window, MAIN_WINDOW);
        windows.set_override_cursor(9000);
        assert_eq!(windows.pointer_window(0).image.type_id, 0x2f7d_0004);
        assert_eq!(windows.window_cursor(9000), MAIN_WINDOW);
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed UI package"]
    fn installed_cursor_table_resolves_the_default_arrow() -> anyhow::Result<()> {
        let game = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
        let install = oh_vfs::GameInstall::discover(&game)?;
        let vfs = oh_vfs::Vfs::new(install.sources().to_vec())?;
        let read = |key| vfs.get(&key).and_then(|entry| vfs.read(&entry).ok());
        let data = read(TABLE).unwrap();
        let cursors = hardware_cursors(&resources::decode_xml_text(&data)?, |key| {
            read(key).is_some_and(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
        })?;
        assert!(cursors.contains_key(&ARROW));
        eprintln!("{} installed cursor images", cursors.len());
        Ok(())
    }
}
