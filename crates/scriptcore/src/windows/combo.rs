//! ComboBox operations on the same string vector populated by the layout.
//! Tags and the effects of a selection belong to the managed window.
use super::*;

pub(super) const ALIGNMENT: u32 = 0xaf58_f7d3;
pub(super) const COLORS: u32 = 0xaf58_f7d4;
pub(super) const VISIBLE_COUNT: u32 = 0xaf58_f7d5;
pub(super) const FLAGS: u32 = 0xaf58_f7d6;
pub(super) const LIST_DRAWABLE: u32 = 0xaf58_f7d9;
pub(super) const GUTTERS: u32 = 0xaf58_f7da;
pub(super) const OFFSET: u32 = 0xaf58_f7db;
const CAPTION_INSETS: u32 = 0xaf58_f7dc;
const DISABLED_COLOR: u32 = 0xaf58_f7dd;
pub(super) const SCROLL_OFFSETS: u32 = 0xaf58_f7de;
pub(super) const CHANGE: u32 = 0x4f55_27e8;
pub(super) const OPENED: u32 = 0x4f55_27e9;
pub(super) const TOOLTIP: u32 = 0x4f55_27ea;
const COMMAND: u32 = 0xeec1_b002;
pub(super) const FONT: u32 = 0xeec1_b00e;

#[derive(Default)]
pub(super) struct State {
    pub selection: u32,
    pub hot: Option<usize>,
    pub pressed: Option<usize>,
}

impl Window {
    pub(super) fn combo_values(&self) -> &[String] {
        match self.properties.get(&COMBO_VALUE_LIST_PROPERTY) {
            Some(PropertyValue::TextList(values)) => values,
            _ => &[],
        }
    }

    pub(super) fn combo_current(&self) -> Option<&str> {
        self.combo_values()
            .get(self.combo.as_ref()?.selection as usize)
            .map(String::as_str)
    }

    pub(super) fn combo_colors(&self) -> [u32; 6] {
        match self.properties.get(&COLORS) {
            Some(PropertyValue::ControlColors([a, b, c, d, e, f, ..])) => [*a, *b, *c, *d, *e, *f],
            _ => [
                0xff00_0000,
                0xffec_e9d8,
                0xffec_e9d8,
                0xff73_7163,
                u32::MAX,
                0xff00_0000,
            ],
        }
    }

    pub(super) fn combo_text_color(&self) -> u32 {
        if self.flags & 2 == 0 {
            self.word_or(DISABLED_COLOR, 0xff71_8aad)
        } else {
            self.combo_colors()[0]
        }
    }

    pub(super) fn combo_border(&self, width: f32) -> [f32; 4] {
        let [left, _, right, _] = image_frame::combo_regions(self)[1];
        let [l, t, r, b] = match self.properties.get(&CAPTION_INSETS) {
            Some(PropertyValue::Rect(rect)) => *rect,
            _ => [2.; 4],
        };
        let border = (self.word_or(FLAGS, 1) & 1) as f32;
        [
            left + l + 2. + border,
            t + 1. + border,
            width - right + r + 2. + border,
            b + 1. + border,
        ]
    }
}

fn width(values: &[String], measure: impl Fn(&str) -> Option<[f32; 2]>) -> i32 {
    let mut w = 40f32;
    let mut h = 10f32;
    for label in values {
        if let Some([advance, height]) = measure(label) {
            w = w.max(advance + 8.);
            h = h.max(height);
        }
    }
    let extent = if w * (1. / 3.) > h { h + w } else { 2. * w };
    truncate((extent + 4.).max(30.))
}

pub(super) fn notify(
    windows: &Mutex<WindowRegistry>,
    callback: &dyn Fn(UiEvent) -> i32,
    handle: u32,
    kind: u32,
    value: u32,
) {
    let event = {
        let r = lock(windows);
        let Some(w) = r.windows.get(&handle).filter(|w| w.attached) else {
            return;
        };
        let id = match w.word_or(COMMAND, 0) {
            0 => w.id,
            command => command,
        };
        UiEvent {
            destination: w.parent.unwrap_or(0),
            second: value as i32,
            ..window_event(handle, kind, id as i32)
        }
    };
    input::command(windows, callback, event);
}

pub(super) fn select(
    windows: &Mutex<WindowRegistry>,
    callback: &dyn Fn(UiEvent) -> i32,
    handle: u32,
    requested: u32,
) {
    let next = {
        let mut r = lock(windows);
        let Some(w) = r.windows.get_mut(&handle) else {
            return;
        };
        let count = w.combo_values().len() as u32;
        let Some(state) = w.combo.as_mut() else {
            return;
        };
        // The comparison precedes unsigned range correction. An empty
        // vector's last index is UINT_MAX, even after clearing a selection.
        if requested == state.selection {
            return;
        }
        state.selection = if requested < count {
            requested
        } else {
            count.wrapping_sub(1)
        };
        state.selection
    };
    notify(windows, callback, handle, CHANGE, next);
    // A selection callback may re-enter, change the index or close the layout.
    let current = lock(windows)
        .windows
        .get(&handle)
        .and_then(|w| w.combo.as_ref())
        .map(|state| state.selection);
    if let Some(current) = current {
        notify(windows, callback, handle, TOOLTIP, current);
        lock(windows).invalidate(handle);
    }
}

pub(super) fn invoke(
    windows: &Mutex<WindowRegistry>,
    callback: &dyn Fn(UiEvent) -> i32,
    handle: u32,
    operation: u32,
    index: i32,
    text: Option<String>,
) -> i32 {
    let mut r = lock(windows);
    let Some(w) = r.windows.get_mut(&handle) else {
        return 0;
    };
    let Some(state) = w.combo.as_ref() else {
        return 0;
    };
    match operation {
        5 => text
            .and_then(|s| w.combo_values().iter().position(|value| *value == s))
            .map_or(-1, |i| i as i32),
        COMBO_COUNT => w.combo_values().len() as i32,
        7 => state.selection as i32,
        8 => {
            drop(r);
            select(windows, callback, handle, index as u32);
            1
        }
        9 => {
            let font = w.word_or(FONT, 1);
            let values = w.combo_values().to_vec();
            drop(r);
            let metrics = (font != 0 && !values.is_empty())
                .then(|| text::style_metrics(font))
                .flatten();
            width(&values, |line| {
                let style = metrics.as_ref()?;
                Some([
                    style.measure(line, None)?,
                    style.measure(line, Some(f32::INFINITY))?,
                ])
            })
        }
        10 => i32::from(r.input.open_combo() == Some(handle)),
        COMBO_ADD | 1..=4 => {
            let PropertyValue::TextList(values) = w
                .properties
                .entry(COMBO_VALUE_LIST_PROPERTY)
                .or_insert_with(|| PropertyValue::TextList(Vec::new()))
            else {
                return 0;
            };
            let i = index as usize;
            // The wrapper returns success for edits even when the native
            // vector rejects an index. None of these edits moves the selection.
            match operation {
                COMBO_ADD => {
                    values.push(text.unwrap_or_default());
                    return values.len() as i32 - 1;
                }
                1 if i <= values.len() => values.insert(i, text.unwrap_or_default()),
                2 if i < values.len() => {
                    values.remove(i);
                }
                3 => values.clear(),
                4 if i < values.len() => values[i] = text.unwrap_or_default(),
                _ => {}
            }
            1
        }
        _ => 0,
    }
}

pub(crate) fn generic(handle: u32, operation: u32, index: i32, text: Option<String>) -> i32 {
    invoke(&WINDOWS, &script_reply, handle, operation, index, text)
}

fn value(r: &WindowRegistry, handle: u32, index: i32) -> Option<&str> {
    let w = r.windows.get(&handle)?;
    w.combo.as_ref()?;
    w.combo_values().get(index as usize).map(String::as_str)
}

pub(crate) fn get_value(handle: u32, index: i32) -> *mut core::ffi::c_void {
    let Some(units) =
        value(&lock(&WINDOWS), handle, index).map(|s| s.encode_utf16().collect::<Vec<_>>())
    else {
        return std::ptr::null_mut();
    };
    crate::resources::task_string(&units, 0u16).map_or(std::ptr::null_mut(), |p| p.cast())
}

#[cfg(test)]
mod tests;
