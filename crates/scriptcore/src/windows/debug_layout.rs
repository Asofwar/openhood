//! Optional, clickable labels for the roots of loaded layouts.
use super::*;

const LABEL: u32 = 0x0812_d330;
const FONT: u32 = 0x062e_ae02;
const FONT_PROPERTY: u32 = 0xeec1_b00e;
const INK: u32 = 0x6f43_fccd;

#[derive(Clone, Debug, Default)]
pub(super) struct Source {
    pub(super) name: Option<String>,
    pub(super) key: Option<Tgi>,
}

#[derive(Default)]
pub(super) struct Names {
    pub(super) sources: BTreeMap<u32, Source>,
    labels: BTreeMap<u32, u32>,
    enabled: bool,
}

impl Names {
    pub(super) fn forget(&mut self, handle: u32) {
        self.sources.remove(&handle);
        self.labels.remove(&handle);
    }

    pub(super) fn is_label(&self, handle: u32) -> bool {
        self.labels.contains_key(&handle)
    }
}

/// A version-one NMAP contains full 64-bit resource keys. Decode only the
/// entries needed for this toggle, keeping higher-priority package names.
fn names_in(bytes: &[u8], wanted: &BTreeSet<u64>) -> Option<Vec<(u64, String)>> {
    let version = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?);
    let count = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
    let mut bytes = bytes.get(8..)?;
    if version != 1 || count > bytes.len() / 12 {
        return None;
    }
    let mut found = Vec::new();
    for _ in 0..count {
        let instance = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
        let size = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as usize;
        bytes = bytes.get(12..)?;
        let name = bytes.get(..size)?;
        bytes = bytes.get(size..)?;
        if wanted.contains(&instance) {
            let text = String::from_utf8_lossy(name.split(|&c| c == 0).next()?);
            if !text.is_empty() {
                found.push((instance, text.into_owned()));
            }
        }
    }
    Some(found)
}

fn resolve(sources: &BTreeMap<u32, Source>) -> BTreeMap<u64, (i32, String)> {
    let wanted: BTreeSet<_> = sources
        .values()
        .filter(|s| s.name.is_none())
        .filter_map(|s| s.key.map(|k| k.instance))
        .collect();
    let mut result = BTreeMap::new();
    if wanted.is_empty() {
        return result;
    }
    if let Some(vfs) = crate::resources::catalog_index() {
        let _ = vfs.visit_physical_type(oh_formats::types::NMAP, |priority, _, bytes| {
            let Some(entries) = bytes.ok().and_then(|data| names_in(&data, &wanted)) else {
                return;
            };
            // The winner comes last among equals; a table names a key once.
            for (instance, text) in entries.into_iter().rev() {
                if result
                    .get(&instance)
                    .map_or(true, |(old, _)| *old <= priority)
                {
                    result.insert(instance, (priority, text));
                }
            }
        });
    }
    result
}

pub(crate) fn toggle() {
    toggle_with(&WINDOWS, &send_to_script, |caption| {
        let metrics = text::style_metrics(FONT)?;
        Some([
            metrics.measure(caption, None)?,
            metrics.measure(caption, Some(f32::INFINITY))?,
        ])
    });
}

fn toggle_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    measure: impl Fn(&str) -> Option<[f32; 2]>,
) {
    let sources = {
        let mut r = lock(windows);
        let debug = &mut r.debug_names;
        debug.enabled = !debug.enabled;
        if !debug.enabled {
            let labels = std::mem::take(&mut debug.labels);
            drop(r);
            for (label, parent) in labels {
                management::remove_child_with(windows, events, parent, label);
            }
            return;
        }
        debug.sources.clone()
    };
    let names = resolve(&sources);
    for (parent, source) in sources {
        let Some(name) = source.name.or_else(|| {
            source.key.map(|k| {
                names
                    .get(&k.instance)
                    .map(|(_, s)| s.clone())
                    .unwrap_or_else(|| {
                        format!("{:08X}:{:08X}:{:016X}", k.type_id, k.group, k.instance)
                    })
            })
        }) else {
            continue;
        };
        let Some([width, height]) = measure(&name) else {
            continue;
        };
        let handle = {
            let mut r = lock(windows);
            if !r.debug_names.enabled || !r.windows.contains_key(&parent) {
                continue;
            }
            let Some(handle) = r.allocate() else { break };
            let mut w = Window::new(TEXT_CLASS);
            w.id = LABEL;
            w.flags = (w.flags | LEADING_CHILD) & !0x10;
            w.set_requested_area([0., 0., width, height]);
            w.properties.extend([
                (FONT_PROPERTY, PropertyValue::Unsigned(FONT)),
                (hud::FILL_COLOR, PropertyValue::Unsigned(0xff00_0000)),
                (INK, PropertyValue::Unsigned(u32::MAX)),
                (CAPTION_PROPERTY, PropertyValue::Text(name.clone())),
                (TOOLTIP_PROPERTY, PropertyValue::Text(name)),
            ]);
            r.windows.insert(handle, w);
            r.debug_names.labels.insert(handle, parent);
            handle
        };
        add_child(windows, events, parent, handle);
        lock(windows).move_draw_order(handle, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn toggling_a_named_graph_adds_and_removes_only_the_overlay() {
        let graph = parse_layout(
            br#"<graph class="Layout" type="Layout" name="panel">
            <object clsid="0x4ec1b8d8" id="1"/>
        </graph>"#,
        )
        .unwrap();
        let windows = Mutex::new(WindowRegistry::new());
        let layout = build_layout(&windows, &|_| {}, &graph, Some(MAIN_WINDOW)).unwrap();
        let parent = lock(&windows).exported_window(layout, 1).unwrap();
        let toggle = || toggle_with(&windows, &|_| {}, |_| Some([24., 12.]));
        toggle();
        let label = lock(&windows).child(parent, LABEL, false).unwrap();
        assert_eq!(
            lock(&windows).windows[&label].string_field(CAPTION_PROPERTY),
            Some("panel")
        );
        assert!(lock(&windows).debug_names.is_label(label));
        toggle();
        assert!(!lock(&windows).windows.contains_key(&label));
        assert_eq!(lock(&windows).child_at(MAIN_WINDOW, 0), Some(parent));
    }

    #[test]
    fn layout_lookup_keeps_all_key_bits() {
        let layout_id = 0xaabb_ccdd_eeff_0011_u64;
        let mut bytes = Vec::from(1u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(layout_id.to_le_bytes());
        bytes.extend(4u32.to_le_bytes());
        bytes.extend(b"name");
        let wanted = BTreeSet::from([layout_id]);
        assert_eq!(
            names_in(&bytes, &wanted),
            Some(vec![(layout_id, "name".into())])
        );
        bytes.pop();
        assert_eq!(names_in(&bytes, &wanted), None);
    }

    proptest! {
        #[test]
        fn invalid_maps_do_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..1024)) {
            let _ = names_in(&bytes, &BTreeSet::new());
        }
    }
}
