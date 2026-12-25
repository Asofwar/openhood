//! `TextEdit` replaces its whole text when a caption is set. The script can
//! reject the new text and hears about the accepted one.
use super::*;

#[cfg(test)]
mod tests;

const COMMAND: u32 = 0xeec1_b002;
const MAX_LENGTH: u32 = 0x0ff1_1735;
const CURSOR: u32 = 0x0ff1_1736;
const ANCHOR: u32 = 0x0ff1_1737;
const TEXT_CHANGE: u32 = 0x9b15_52d8;
const TEXT_VALIDATE: u32 = 0x9b15_52da;
const VALUE_CHANGE: u32 = 0x17;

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
fn send(event: UiEvent, text: &[u16]) -> bool {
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
fn set_caption_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent, &[u16]) -> bool,
    handle: u32,
    text: &str,
) {
    let mut registry = lock(windows);
    let Some(window) = registry.windows.get_mut(&handle) else {
        return;
    };
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.truncate(window.word_or(MAX_LENGTH, u32::MAX) as usize);
    let old = window.string_field(CAPTION_PROPERTY).unwrap_or_default();
    if units.is_empty() && old.is_empty() {
        return;
    }
    let length = units.len() as u32;
    let stored = [
        (
            CAPTION_PROPERTY,
            PropertyValue::Text(String::from_utf16_lossy(&units)),
        ),
        (CURSOR, PropertyValue::Unsigned(length)),
        (ANCHOR, PropertyValue::Unsigned(length)),
    ]
    .map(|(property, value)| (property, window.properties.insert(property, value)));
    let id = window.word_or(ID_PROPERTY, 0) as i32;
    let command = window.word_or(COMMAND, 0) as i32;
    drop(registry);
    let validate = window_event(handle, TEXT_VALIDATE, length as i32);
    if !ask(windows, events, validate, &units) {
        if let Some(window) = lock(windows).windows.get_mut(&handle) {
            for (property, value) in stored {
                match value {
                    Some(value) => window.properties.insert(property, value),
                    None => window.properties.remove(&property),
                };
            }
        }
        return;
    }
    let change = UiEvent {
        second: length as i32,
        ..window_event(handle, TEXT_CHANGE, if command == 0 { id } else { command })
    };
    ask(windows, events, change, &units);
    let value = UiEvent {
        second: id,
        third: length as i32,
        ..window_event(handle, VALUE_CHANGE, command)
    };
    ask(windows, events, value, &units);
    lock(windows).invalidate(handle);
}

/// Sends one event without the lock when the attached window's script
/// registered it. The default answer is true.
fn ask(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent, &[u16]) -> bool,
    event: UiEvent,
    text: &[u16],
) -> bool {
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
