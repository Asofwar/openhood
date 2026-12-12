//! Deferred layout properties of script-defined controls.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

use super::{lock, PropertyValue, Window, WindowRegistry};

type Retain = extern "system" fn(*mut c_void, *mut c_void) -> usize;
type Apply = extern "system" fn(usize, u32, u32, u16, *const c_void, i32) -> i32;
type Release = extern "system" fn(usize);
type Setter = Arc<dyn Fn(u32, u32, &PropertyValue) -> bool + Send + Sync>;

struct Bridge {
    retain: Retain,
    apply: Apply,
    release: Release,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

/// Install the rooted callbacks for the two managed property delegates.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_ui_enable_properties(
    retain: Option<Retain>,
    apply: Option<Apply>,
    release: Option<Release>,
) -> i32 {
    let (Some(retain), Some(apply), Some(release)) = (retain, apply, release) else {
        return 0;
    };
    i32::from(
        BRIDGE
            .set(Bridge {
                retain,
                apply,
                release,
            })
            .is_ok(),
    )
}

/// The caller owns the IUnknown arguments only during registration. Mono
/// keeps a strong reference to each delegate until the last write completes.
struct Delegates {
    bridge: &'static Bridge,
    token: usize,
}

impl Drop for Delegates {
    fn drop(&mut self) {
        (self.bridge.release)(self.token);
    }
}

impl Delegates {
    fn apply(&self, window: u32, property: u32, kind: u16, value: &PropertyValue) -> bool {
        let write = |address, bytes| {
            (self.bridge.apply)(self.token, window, property, kind, address, bytes) == 1
        };
        match value {
            PropertyValue::Bool(value) => write(std::ptr::from_ref(&i32::from(*value)).cast(), 4),
            PropertyValue::I8(value) => write(std::ptr::from_ref(value).cast(), 1),
            PropertyValue::I16(value) => write(std::ptr::from_ref(value).cast(), 2),
            PropertyValue::I64(value) => write(std::ptr::from_ref(value).cast(), 8),
            PropertyValue::U8(value) => write(std::ptr::from_ref(value).cast(), 1),
            PropertyValue::U16(value) => write(std::ptr::from_ref(value).cast(), 2),
            PropertyValue::U64(value) => write(std::ptr::from_ref(value).cast(), 8),
            PropertyValue::Unsigned(value) => write(std::ptr::from_ref(value).cast(), 4),
            PropertyValue::Signed(value) => write(std::ptr::from_ref(value).cast(), 4),
            PropertyValue::Float(value) => write(std::ptr::from_ref(value).cast(), 4),
            PropertyValue::Rect(value) => write(value.as_ptr().cast(), 16),
            PropertyValue::Point(value) => write(value.as_ptr().cast(), 8),
            PropertyValue::Text(value) => {
                let units: Vec<_> = value.encode_utf16().collect();
                i32::try_from(std::mem::size_of_val(units.as_slice()))
                    .is_ok_and(|bytes| write(units.as_ptr().cast(), bytes))
            }
            _ => false,
        }
    }
}

pub(super) struct CustomProperty {
    pub(super) kind: u16,
    pub(super) setter: Option<Setter>,
}

impl CustomProperty {
    pub(super) fn bind(kind: u16, get: *mut c_void, set: *mut c_void) -> Self {
        let setter = if set.is_null() {
            None
        } else {
            BRIDGE.get().and_then(|bridge| {
                let token = (bridge.retain)(get, set);
                if token == 0 {
                    return None;
                }
                let pair = Delegates { bridge, token };
                Some(Arc::new(move |window, property, value: &PropertyValue| {
                    pair.apply(window, property, kind, value)
                }) as Setter)
            })
        };
        if !set.is_null() && setter.is_none() {
            crate::saved_native_reader::record_initialization_stub(
                "UIManager_RegisterCustomControlDelegatesImpl",
            );
        }
        Self { kind, setter }
    }
}

pub(super) struct Pending {
    property: u32,
    setter: Setter,
    value: PropertyValue,
}

/// Layout field order matters: a setter may inspect fields written earlier.
pub(super) fn read_field(window: &mut Window, property: u32, value: &PropertyValue) {
    let Some(entry) = window.custom_properties.get(&property) else {
        window.properties.insert(property, value.clone());
        return;
    };
    let kind = match value {
        PropertyValue::Bool(_) => 2,
        PropertyValue::I8(_) => 3,
        PropertyValue::I16(_) => 4,
        PropertyValue::Signed(_) => 5,
        PropertyValue::I64(_) => 6,
        PropertyValue::U8(_) => 7,
        PropertyValue::U16(_) => 8,
        PropertyValue::Unsigned(_) => 9,
        PropertyValue::U64(_) => 10,
        PropertyValue::Float(_) => 11,
        PropertyValue::Rect(_) => 16,
        PropertyValue::Point(_) => 17,
        PropertyValue::Text(_) => 18,
        _ => return,
    };
    if entry.kind == kind {
        if let Some(setter) = &entry.setter {
            window.pending_properties.push(Pending {
                property,
                setter: setter.clone(),
                value: value.clone(),
            });
        }
    }
}

pub(super) fn finish_load(windows: &Mutex<WindowRegistry>, handle: u32) {
    let pending = {
        let mut registry = lock(windows);
        let Some(window) = registry.windows.get_mut(&handle) else {
            return;
        };
        window.loaded = true;
        std::mem::take(&mut window.pending_properties)
    };
    for Pending {
        property,
        setter,
        value,
    } in pending
    {
        if !setter(handle, property, &value) {
            crate::saved_native_reader::record_initialization_stub(
                "UIManager_RegisterCustomControlDelegatesImpl",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use std::sync::Arc;

    #[test]
    #[ignore = "requires UI.package under OPENHOOD_GAME_DIR"]
    fn installed_grid_properties_and_cell_descendants_are_available_at_load() {
        use std::cell::Cell;
        use std::path::PathBuf;

        const ITEM_GRID: u32 = 0x0582_0917;
        const FILL_BAR: u32 = 0x06b2_b946;
        let dir = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
        let package = oh_dbpf::Package::open(dir.join("Game/Bin/UI/UI.package")).unwrap();
        let read = |instance| {
            let entry = package
                .entries()
                .iter()
                .find(|entry| {
                    entry.tgi.type_id == LAYOUT_TYPE
                        && entry.tgi.group == 0
                        && entry.tgi.instance == instance
                })
                .unwrap();
            parse_layout(&package.read(entry).unwrap()).unwrap()
        };
        let mut registry = WindowRegistry::new();
        registry.factories.extend([ITEM_GRID, FILL_BAR]);
        let windows = Mutex::new(registry);
        let container = Cell::new(None);
        let dimensions = Arc::new(Mutex::new([0; 2]));
        let loaded_bars = Cell::new(0);
        let events = |event: UiEvent| {
            let mut registry = lock(&windows);
            let Some(window) = registry.windows.get(&event.source) else {
                return;
            };
            match (event.kind, window.class) {
                (PRELOAD_EVENT, ITEM_GRID) => {
                    container.set(Some(event.source));
                    for (axis, property) in [0x0582_0900, 0x0582_0901].into_iter().enumerate() {
                        let dimensions = dimensions.clone();
                        let setter = move |_, _, value: &PropertyValue| {
                            dimensions.lock().unwrap()[axis] = value.word().unwrap();
                            true
                        };
                        registry.register_delegates(
                            event.source,
                            property,
                            CustomProperty {
                                kind: 9,
                                setter: Some(Arc::new(setter)),
                            },
                        );
                    }
                }
                (LOAD_EVENT, FILL_BAR) => {
                    let clip = registry.child(event.source, 0x000f_bc02, false).unwrap();
                    let fill = registry.child(clip, 0x000f_bc01, false).unwrap();
                    for child in [clip, fill] {
                        assert!(registry.windows[&child].attached);
                        assert!(registry.windows[&child].actual.is_some());
                    }
                    loaded_bars.set(loaded_bars.get() + 1);
                }
                _ => {}
            }
        };
        let panel = read(0xc9b9_08cd_e8da_a609);
        build_layout(&windows, &events, &panel, Some(MAIN_WINDOW)).unwrap();
        assert!(dimensions.lock().unwrap().iter().all(|&n| n > 0));
        let container = container.get().unwrap();
        let grid_layout = read(0x3f6b_ca39_3649_b728);
        build_layout(&windows, &events, &grid_layout, Some(container)).unwrap();
        let grid = lock(&windows).child(container, 0x0582_0671, true).unwrap();
        let entry = read(0x00e8_3c1f_f3c5_c157);
        let layout = build_layout(&windows, &events, &entry, None).unwrap();
        let mut cell = lock(&windows).exported_window(layout, 1).unwrap();
        assert_eq!(loaded_bars.get(), 0);
        assert_eq!(
            grid_generic_events(
                &windows,
                &events,
                grid,
                grid::GRID_SET_CELL_WINDOW,
                &mut 0,
                &mut 0,
                &mut cell,
                &mut 0.0
            ),
            Some(true)
        );
        assert_eq!(loaded_bars.get(), 1);
    }

    #[test]
    fn integer_setters_keep_the_sign_and_full_width() {
        let graph = parse_layout(
            br#"<graph class="Layout" type="Layout"><object clsid="0x00bb0011" id="1">
            <prop propid="3" type="int8" value="-123"/>
            <prop propid="4" type="int16" value="-14445"/>
            <prop propid="6" type="int64" value="-89999999999"/>
            <prop propid="7" type="uint8" value="242"/>
            <prop propid="8" type="uint16" value="0xfedc"/>
            <prop propid="10" type="uint64" value="0xfedcba9876543210"/>
        </object></graph>"#,
        )
        .unwrap();
        let mut registry = WindowRegistry::new();
        registry.factories.insert(0xbb0011);
        let windows = Mutex::new(registry);
        let received = Arc::new(Mutex::new(Vec::new()));
        let events = |event: UiEvent| {
            if event.kind == PRELOAD_EVENT {
                for kind in [3, 4, 6, 7, 8, 10] {
                    let received = received.clone();
                    lock(&windows).register_delegates(
                        event.source,
                        u32::from(kind),
                        CustomProperty {
                            kind,
                            setter: Some(Arc::new(move |_, _, value| {
                                received.lock().unwrap().push(value.clone());
                                true
                            })),
                        },
                    );
                }
            }
        };
        build_layout(&windows, &events, &graph, Some(MAIN_WINDOW)).unwrap();
        assert_eq!(
            *received.lock().unwrap(),
            [
                PropertyValue::I8(-123),
                PropertyValue::I16(-14445),
                PropertyValue::I64(-89999999999),
                PropertyValue::U8(242),
                PropertyValue::U16(0xfedc),
                PropertyValue::U64(0xfedcba9876543210),
            ]
        );
    }

    #[test]
    fn custom_fields_do_not_overwrite_native_fields_before_attachment() {
        let graph = parse_layout(
            br#"<graph class="Layout" type="Layout"><object clsid="0x00bb0011" id="1">
            <prop propid="88" type="uint32" value="6"/>
            <prop propid="89" type="bool" value="True"/>
            <prop propid="90" type="bool" value="False"/>
        </object></graph>"#,
        )
        .unwrap();
        let mut registry = WindowRegistry::new();
        registry.factories.insert(0xbb0011);
        let windows = Mutex::new(registry);
        let events = |event: UiEvent| {
            if event.kind == PRELOAD_EVENT {
                lock(&windows).register_delegates(
                    event.source,
                    88,
                    CustomProperty {
                        kind: 9,
                        setter: Some(Arc::new(|_, _, _| panic!("detached setter"))),
                    },
                );
            }
        };
        let layout = build_layout(&windows, &events, &graph, None).unwrap();
        let registry = lock(&windows);
        let handle = registry.exported_window(layout, 1).unwrap();
        let window = &registry.windows[&handle];
        assert!(!window.properties.contains_key(&88));
        assert_eq!(window.properties[&89], PropertyValue::Bool(true));
        assert_eq!(window.properties[&90], PropertyValue::Bool(false));
    }

    #[test]
    fn reattaching_a_control_discards_the_old_script_delegates_before_preload() {
        let mut registry = WindowRegistry::new();
        registry.factories.insert(0xbb0011);
        let (handle, _) = registry.create(0xbb0011).unwrap();
        registry.register_delegates(
            handle,
            88,
            CustomProperty {
                kind: 9,
                setter: None,
            },
        );
        let windows = Mutex::new(registry);
        attach(&windows, &|_| {}, handle);
        grid::detach(&windows, &|_| {}, handle);
        attach(
            &windows,
            &|event| {
                if event.kind == PRELOAD_EVENT {
                    assert!(lock(&windows).windows[&handle].custom_properties.is_empty());
                }
            },
            handle,
        );
    }

    #[test]
    fn a_parent_sees_child_layout_values_after_load_in_document_order_only_once() {
        let graph = parse_layout(
            br#"<graph class="Layout" type="Layout">
          <object clsid="0x4ec1b8d8" id="1">
           <prop propid="0xeec1b00b">
            <object clsid="0x00bb0011" id="2">
              <prop propid="87" type="uint32" value="4"/>
              <prop propid="86" type="uint32" value="3"/>
              <prop propid="87" type="uint32" value="6"/>
              <prop propid="86" type="int32" value="1"/>
              <prop propid="88" type="bool" value="True"/>
            </object>
           </prop>
          </object>
        </graph>"#,
        )
        .unwrap();
        let mut registry = WindowRegistry::new();
        registry.factories.insert(0xbb0011);
        let windows = Arc::new(Mutex::new(registry));
        let log = Arc::new(Mutex::new(Vec::new()));
        let events = |event: UiEvent| {
            if event.kind == PRELOAD_EVENT {
                for (id, kind) in [(86, 9), (87, 9), (88, 2)] {
                    let windows_ref = Arc::downgrade(&windows);
                    let log = log.clone();
                    let setter = move |handle, key, value: &PropertyValue| {
                        let windows = windows_ref.upgrade().unwrap();
                        let registry = windows.try_lock().expect("script must be free to reenter");
                        assert!(registry.windows[&handle].loaded);
                        log.lock().unwrap().push((key, value.clone()));
                        true
                    };
                    let mut registry = lock(&windows);
                    registry.register_delegates(
                        event.source,
                        id,
                        CustomProperty {
                            kind,
                            setter: Some(Arc::new(setter)),
                        },
                    );
                    registry.register_delegates(
                        event.source,
                        id,
                        CustomProperty { kind, setter: None },
                    );
                }
            } else if event.kind == LOAD_EVENT {
                let reloaded = lock(&windows).windows[&event.source].loaded;
                assert_eq!(log.lock().unwrap().len(), if reloaded { 4 } else { 0 });
                lock(&windows)
                    .windows
                    .get_mut(&event.source)
                    .unwrap()
                    .events
                    .insert(ATTACH_MESSAGE);
            } else if event.kind == ATTACH_MESSAGE {
                assert_eq!(log.lock().unwrap().len(), 4);
            }
        };
        let layout = build_layout(&windows, &events, &graph, None).unwrap();
        let parent = lock(&windows).exported_window(layout, 1).unwrap();
        lock(&windows)
            .windows
            .get_mut(&parent)
            .unwrap()
            .events
            .insert(ATTACH_MESSAGE);
        assert!(log.lock().unwrap().is_empty());
        add_child(&windows, &events, MAIN_WINDOW, parent);
        grid::detach(&windows, &events, parent);
        attach(&windows, &events, parent);
        assert_eq!(
            *log.lock().unwrap(),
            [
                (87, PropertyValue::Unsigned(4)),
                (86, PropertyValue::Unsigned(3)),
                (87, PropertyValue::Unsigned(6)),
                (88, PropertyValue::Bool(true)),
            ]
        );
    }
}
