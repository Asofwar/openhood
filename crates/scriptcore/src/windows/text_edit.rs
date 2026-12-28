//! The text of a `TextEdit`: captions set by a script, typing, the caret and
//! the selection. A script can reject a new text and hears about an accepted
//! one.
use super::*;

pub(super) mod mouse;
pub(super) mod scroll;
pub(super) mod typing;

#[cfg(test)]
mod tests;

const COMMAND: u32 = 0xeec1_b002;
const MAX_LENGTH: u32 = 0x0ff1_1735;
const CURSOR: u32 = 0x0ff1_1736;
const ANCHOR: u32 = 0x0ff1_1737;
const TEXT_CHANGE: u32 = 0x9b15_52d8;
const TEXT_VALIDATE: u32 = 0x9b15_52da;
const VALUE_CHANGE: u32 = 0x17;
const UNDO_LIMIT: u32 = 0x0ff1_1738;

/// The text sink of the script, or a test's.
pub(super) type Events<'a> = &'a dyn Fn(UiEvent, &[u16]) -> bool;

/// The state before and after one replacement.
struct Edit {
    before: Content,
    after: Content,
}

/// The replacements of one field that can be taken back or made again.
#[derive(Default)]
pub(super) struct History {
    undo: std::collections::VecDeque<Edit>,
    redo: Vec<Edit>,
}

/// Positions count UTF-16 units, as the script reads them.
#[derive(Clone, PartialEq)]
struct Content {
    text: Vec<u16>,
    caret: usize,
    anchor: usize,
}

impl Content {
    fn read(window: &Window) -> Self {
        let text = window.string_field(CAPTION_PROPERTY).unwrap_or_default();
        let text: Vec<u16> = text.encode_utf16().collect();
        let place = |property| (window.word_or(property, 0) as usize).min(text.len());
        let (caret, anchor) = (place(CURSOR), place(ANCHOR));
        Self {
            text,
            caret,
            anchor,
        }
    }

    fn write(&self, window: &mut Window) {
        for (property, value) in [
            (
                CAPTION_PROPERTY,
                PropertyValue::Text(String::from_utf16_lossy(&self.text)),
            ),
            (CURSOR, PropertyValue::Unsigned(self.caret as u32)),
            (ANCHOR, PropertyValue::Unsigned(self.anchor as u32)),
        ] {
            window.properties.insert(property, value);
        }
    }

    fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
}

/// How many characters the first `units` of a text hold. Positions count UTF-16
/// units, and the host counts characters.
fn characters(text: &[u16], units: usize) -> usize {
    let units = &text[..units.min(text.len())];
    char::decode_utf16(units.iter().copied()).count()
}

/// How many UTF-16 units the first `characters` of a text hold.
fn units(text: &[u16], characters: usize) -> usize {
    char::decode_utf16(text.iter().copied())
        .take(characters)
        .map(|unit| unit.map_or(1, char::len_utf16))
        .sum()
}

/// The bridge gets the seven integers of a window event and its UTF-16 text.
/// It returns the handled state in bit zero and the result in bit one.
type ScriptTextSink = extern "system" fn(u32, u32, u32, u32, i32, i32, i32, *const u16, i32) -> i32;

static SCRIPT_TEXT_EVENTS: OnceLock<ScriptTextSink> = OnceLock::new();

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_ui_enable_text_events_v1(sink: Option<ScriptTextSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SCRIPT_TEXT_EVENTS.set(sink).is_ok()))
}

/// Returns the event result. A missing script keeps the native default, true.
pub(super) fn send(event: UiEvent, text: &[u16]) -> bool {
    SCRIPT_TEXT_EVENTS.get().map_or(true, |sink| {
        sink(
            event.window,
            event.kind,
            event.source,
            event.destination,
            event.argument,
            event.second,
            event.third,
            text.as_ptr(),
            text.len() as i32,
        ) & 2
            != 0
    })
}

pub(super) fn set_caption(handle: u32, text: &str) {
    set_caption_with(&WINDOWS, &send, handle, text);
}

/// Text is cut to the maximum length in UTF-16 units. The caret and the
/// selection anchor move to its end. Replacing no text by no text is silent;
/// an equal text is still a replacement.
fn set_caption_with(windows: &Mutex<WindowRegistry>, events: Events, handle: u32, text: &str) {
    let limit = {
        let registry = lock(windows);
        let Some(window) = registry.windows.get(&handle) else {
            return;
        };
        window.word_or(MAX_LENGTH, u32::MAX) as usize
    };
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.truncate(limit);
    replace(windows, events, handle, 0..usize::MAX, &units, true);
}

/// Every change of the text. The script validates the result, which is taken
/// back when it refuses. `report` sends the two change events.
fn replace(
    windows: &Mutex<WindowRegistry>,
    events: Events,
    handle: u32,
    range: std::ops::Range<usize>,
    units: &[u16],
    report: bool,
) {
    let mut registry = lock(windows);
    let Some(window) = registry.windows.get_mut(&handle) else {
        return;
    };
    let before = Content::read(window);
    let start = range.start.min(before.text.len());
    let end = range.end.clamp(start, before.text.len());
    if start == end && units.is_empty() {
        return;
    }
    let length = before.text.len() - (end - start) + units.len();
    if length > before.text.len() && length > window.word_or(MAX_LENGTH, u32::MAX) as usize {
        drop(registry);
        return typing::report_error(windows, events, handle, typing::CAPACITY_REACHED);
    }
    let moved = |place: usize| {
        if place >= end {
            place - (end - start) + units.len()
        } else if place >= start {
            start + units.len()
        } else {
            place
        }
    };
    let mut after = Content {
        text: before.text.clone(),
        caret: moved(before.caret),
        anchor: moved(before.anchor),
    };
    after.text.splice(start..end, units.iter().copied());
    after.write(window);
    let limit = window.word_or(UNDO_LIMIT, 10) as usize;
    drop(registry);
    let validate = window_event(handle, TEXT_VALIDATE, length as i32);
    let accepted = ask(windows, events, validate, &after.text);
    {
        let mut registry = lock(windows);
        let Some(window) = registry.windows.get_mut(&handle) else {
            return;
        };
        if !accepted {
            before.write(window);
            return;
        }
        if let Some(pointer) = registry.input.pointers.get_mut(&handle) {
            pointer.column = None;
        }
        let history = registry.input.edits.entry(handle).or_default();
        history.redo.clear();
        let text = after.text.clone();
        history.undo.push_back(Edit { before, after });
        while history.undo.len() > limit {
            history.undo.pop_front();
        }
        drop(registry);
        if report {
            report_change(windows, events, handle, &text);
        }
    }
    lock(windows).invalidate(handle);
}

/// `TextChange` names the command, or the window without one.
fn report_change(windows: &Mutex<WindowRegistry>, events: Events, handle: u32, text: &[u16]) {
    let Some([id, command]) = names(windows, handle) else {
        return;
    };
    let length = text.len() as i32;
    let change = UiEvent {
        second: length,
        ..window_event(handle, TEXT_CHANGE, if command == 0 { id } else { command })
    };
    ask(windows, events, change, text);
    let value = UiEvent {
        second: id,
        third: length,
        ..window_event(handle, VALUE_CHANGE, command)
    };
    ask(windows, events, value, text);
}

/// The window's id and command.
fn names(windows: &Mutex<WindowRegistry>, handle: u32) -> Option<[i32; 2]> {
    let registry = lock(windows);
    let window = registry.windows.get(&handle)?;
    Some([ID_PROPERTY, COMMAND].map(|property| window.word_or(property, 0) as i32))
}

/// Sends one event without the lock when the attached window's script
/// registered it. The default answer is true.
fn ask(windows: &Mutex<WindowRegistry>, events: Events, event: UiEvent, text: &[u16]) -> bool {
    let mut registry = lock(windows);
    let listens = registry
        .windows
        .get(&event.window)
        .is_some_and(|window| window.attached && window.events.contains(&event.kind));
    if !listens {
        return true;
    }
    registry.retain_event(event);
    drop(registry);
    events(event, text)
}
