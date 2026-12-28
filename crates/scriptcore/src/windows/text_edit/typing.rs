//! Typing in a `TextEdit`: characters, editing keys and the caret.
use super::*;
use crate::ui_frame::{UiEditPlaceV1, UiEditV1};

#[cfg(test)]
mod tests;

const STATE: u32 = 0x0ff1_1730;
pub(super) const WRAP: u32 = 0x0ff1_1734;
const BLINK: u32 = 0x0ff1_1733;
pub(super) const READ_ONLY: u32 = 1;
const ACCEPTS_RETURN: u32 = 2;
const ACCEPTS_INSERT: u32 = 4;
const OVERWRITE: u32 = 8;
const HIDE_INACTIVE_SELECTION: u32 = 0x10;
const HIDE_CARET: u32 = 0x20;
pub(super) const CLIPBOARD: u32 = 0x40;
/// Nobody may read the text, as with a password.
pub(super) const HIDDEN: u32 = 0x80;
const HIDDEN_SIGN: &str = "\u{25cf}";
/// Read-only off, the insert key, a hidden inactive selection, the clipboard.
const INITIAL_STATE: u32 = 0x154;

const TEXT_ACCEPT: u32 = 22;
const TEXT_ERROR: u32 = 0x9b15_52db;
const TEXT_TAB: u32 = 0x9b15_52dc;

pub(super) const CAPACITY_REACHED: i32 = 3;
const CURSOR_LIMIT: i32 = 4;
const UNDO_LIMIT_REACHED: i32 = 5;

const SHIFT: i32 = 1;
const CONTROL: i32 = 2;
const ALT: i32 = 4;

pub(super) fn state(window: &Window) -> u32 {
    window.word_or(STATE, INITIAL_STATE)
}

/// Any wrap mode allows line breaks. Only 2 also breaks a line that is full.
pub(super) fn several_lines(window: &Window) -> bool {
    window.word_or(WRAP, 0) != 0
}

pub(super) fn report_error(
    windows: &Mutex<WindowRegistry>,
    events: Events,
    handle: u32,
    error: i32,
) {
    let Some([id, command]) = names(windows, handle) else {
        return;
    };
    let event = UiEvent {
        second: error,
        ..window_event(handle, TEXT_ERROR, if command == 0 { id } else { command })
    };
    ask(windows, events, event, &[]);
}

/// Enter in a field of one line and the loss of the keyboard accept the text.
pub(in crate::windows) fn accepted(registry: &WindowRegistry, handle: u32) -> Option<UiEvent> {
    let window = registry.windows.get(&handle)?;
    (family(window) == Family::TextEdit).then(|| UiEvent {
        third: Content::read(window).text.len() as i32,
        ..window_event(handle, TEXT_ACCEPT, window.id as i32)
    })
}

pub(super) fn is_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(char::is_whitespace)
}

/// A mark that stays with the character before it, or the second half of a
/// surrogate pair. The caret never stops in front of one.
fn joins(unit: u16) -> bool {
    matches!(unit, 0xdc00..=0xdfff | 0x0300..=0x036f | 0x20d0..=0x20ff | 0xfe00..=0xfe0f | 0x200d)
}

fn next(text: &[u16], place: usize) -> usize {
    (place + 1..text.len())
        .find(|&at| !joins(text[at]))
        .unwrap_or(text.len())
}

fn previous(text: &[u16], place: usize) -> usize {
    (0..place)
        .rev()
        .find(|&at| !joins(text[at]))
        .unwrap_or_default()
}

/// The start of the word after `place`.
fn next_word(text: &[u16], place: usize) -> usize {
    (place + 1..text.len())
        .find(|&at| !is_space(text[at]) && is_space(text[at - 1]))
        .unwrap_or(text.len())
}

/// The start of the word before `place`, or of its own word inside one.
fn previous_word(text: &[u16], place: usize) -> usize {
    (1..place)
        .rev()
        .find(|&at| !is_space(text[at]) && is_space(text[at - 1]))
        .unwrap_or_default()
}

/// Inserts one typed character. The key of Enter types a line feed, which
/// only some fields take.
pub(in crate::windows) fn character(
    windows: &Mutex<WindowRegistry>,
    events: Events,
    handle: u32,
    typed: char,
) {
    let range = {
        let registry = lock(windows);
        let Some(window) = registry.windows.get(&handle) else {
            return;
        };
        let state = state(window);
        if state & READ_ONLY != 0 || typed < ' ' && (typed != '\n' || state & ACCEPTS_RETURN == 0) {
            return;
        }
        let content = Content::read(window);
        let mut range = content.selection();
        if range.is_empty() && state & OVERWRITE != 0 {
            range.end = next(&content.text, content.caret);
        }
        range
    };
    let mut units = [0; 2];
    replace(
        windows,
        events,
        handle,
        range,
        typed.encode_utf16(&mut units),
        true,
    );
}

/// The clipboard replaces the selection. A field of one line takes its first.
pub(in crate::windows) fn paste(
    windows: &Mutex<WindowRegistry>,
    events: Events,
    handle: u32,
    text: &str,
) {
    let (range, text) = {
        let registry = lock(windows);
        let Some(window) = registry.windows.get(&handle) else {
            return;
        };
        if state(window) & (READ_ONLY | CLIPBOARD) != CLIPBOARD {
            return;
        }
        let breaks = ['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'];
        let text = if !several_lines(window) {
            text.split(breaks).next().unwrap_or_default()
        } else {
            text
        };
        (Content::read(window).selection(), text)
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    replace(windows, events, handle, range, &units, true);
}

/// Where a key leaves the caret.
enum Step {
    To(usize),
    /// Up or Down, with the column that the next such step starts from.
    Row(usize, f32),
    /// There is nothing further in that direction.
    Limit,
    /// The key does nothing here.
    None,
}

fn step(
    window: &Window,
    pointer: Option<&mouse::Pointer>,
    content: &Content,
    code: i32,
    modifiers: i32,
) -> Step {
    let Content { text, caret, .. } = content;
    let caret = *caret;
    let state = state(window);
    // Only a field whose text cannot even be copied keeps its caret still.
    let moves = state & (READ_ONLY | CLIPBOARD) != READ_ONLY;
    let several_lines = several_lines(window);
    let end = text.len();
    match code {
        36 if modifiers & (CONTROL | ALT) != 0 => Step::To(0),
        35 if modifiers & (CONTROL | ALT) != 0 => Step::To(end),
        38 | 40 if !several_lines => Step::None,
        33 | 34 | 37 | 39 | 38 | 40 if !moves => Step::None,
        35 | 36 | 38 | 40 if several_lines => pointer
            .and_then(|pointer| row_step(pointer, content, code))
            .unwrap_or_else(|| skipped(code, "the changed text is not drawn yet")),
        36 => Step::To(0),
        35 => Step::To(end),
        33 | 34 => Step::Limit,
        37 | 39 if modifiers & ALT != 0 => skipped(code, "a step with Alt"),
        37 if modifiers & CONTROL != 0 => Step::To(previous_word(text, caret)),
        37 => Step::To(previous(text, caret)),
        39 if modifiers & CONTROL != 0 => Step::To(next_word(text, caret)),
        39 => Step::To(next(text, caret).min(end)),
        _ => Step::None,
    }
}

/// The places in the row of one of them.
fn row(places: &[UiEditPlaceV1], at: usize) -> std::ops::Range<usize> {
    let other = |place: &UiEditPlaceV1| place.top != places[at].top;
    let start = places[..at].iter().rposition(other).map_or(0, |at| at + 1);
    let end = places[at..].iter().position(other);
    start..end.map_or(places.len(), |count| at + count)
}

/// Home, End, Up and Down in a text of several rows. End stops in front of the
/// last character of a row that the text only wraps after. Up in the first row
/// and Down in the last one stay in it.
fn row_step(pointer: &mouse::Pointer, content: &Content, code: i32) -> Option<Step> {
    let places = pointer.places_of(&content.text)?;
    let at = characters(&content.text, content.caret);
    let current = row(places, at);
    let to = |character| units(&content.text, character);
    let next = match code {
        36 => return Some(Step::To(to(current.start))),
        35 => return Some(Step::To(to(current.end - 1))),
        38 if current.start > 0 => row(places, current.start - 1),
        40 if current.end < places.len() => row(places, current.end),
        _ => current,
    };
    let column = pointer.column.unwrap_or(places[at].left);
    let distance = |at: &usize| (places[*at].left - column).abs();
    let nearest = next.min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    Some(Step::Row(to(nearest), column))
}

fn skipped(code: i32, what: &str) -> Step {
    if crate::saved_native_reader::sacs::query_trace() {
        eprintln!("TEXT_EDIT_KEY code={code} skipped={what:?}");
    }
    Step::None
}

/// Whether the field keeps a key. Any other key goes on to the windows around
/// it and reaches the key maps of the scripts: Enter and Escape close a dialog
/// from its line of text.
pub(in crate::windows) fn keeps_key(
    windows: &Mutex<WindowRegistry>,
    handle: u32,
    code: i32,
) -> bool {
    let registry = lock(windows);
    let Some(window) = registry.windows.get(&handle) else {
        return false;
    };
    let state = state(window);
    match code {
        13 => state & ACCEPTS_RETURN != 0,
        45 => state & ACCEPTS_INSERT != 0,
        // Up and Down.
        38 | 40 => several_lines(window) && state & (READ_ONLY | CLIPBOARD) != READ_ONLY,
        8 | 32..=37 | 39 | 46 | 48..=57 | 65..=90 => true,
        // The signs of the digit block and of the main keys, except `]`.
        106 | 107 | 109..=111 | 186..=192 | 219 | 220 | 222 => true,
        _ => false,
    }
}

/// One pressed or repeated key by its virtual code.
pub(in crate::windows) fn key(
    windows: &Mutex<WindowRegistry>,
    events: Events,
    handle: u32,
    code: i32,
    modifiers: i32,
) {
    let error = |error| report_error(windows, events, handle, error);
    let mut guard = lock(windows);
    let registry = &mut *guard;
    let Some(window) = registry.windows.get_mut(&handle) else {
        return;
    };
    let state = state(window);
    let read_only = state & READ_ONLY != 0;
    let content = Content::read(window);
    let selection = content.selection();
    match code {
        // The character that follows breaks the line.
        13 if state & ACCEPTS_RETURN != 0 => {}
        13 => {
            let event = accepted(registry, handle);
            drop(guard);
            if let Some(event) = event {
                ask(windows, events, event, &content.text);
            }
        }
        9 => {
            drop(guard);
            ask(windows, events, window_event(handle, TEXT_TAB, 0), &[]);
        }
        // Escape empties the field. The script is not told of the change.
        27 => {
            drop(guard);
            replace(windows, events, handle, 0..usize::MAX, &[], false);
        }
        45 if state & ACCEPTS_INSERT != 0 => {
            let state = PropertyValue::Unsigned(state ^ OVERWRITE);
            window.properties.insert(STATE, state);
            registry.invalidate(handle);
        }
        8 | 46 if !read_only => {
            let range = if !selection.is_empty() {
                selection
            } else if code == 8 {
                // Backspace takes a combining mark alone.
                let mut start = content.caret.saturating_sub(1);
                if start > 0
                    && matches!(content.text.get(start), Some(0xdc00..=0xdfff))
                    && matches!(content.text[start - 1], 0xd800..=0xdbff)
                {
                    start -= 1;
                }
                start..content.caret
            } else {
                content.caret..next(&content.text, content.caret)
            };
            drop(guard);
            if range.is_empty() {
                return error(CURSOR_LIMIT);
            }
            replace(windows, events, handle, range, &[], true);
        }
        // The host has taken the copy of a cut text.
        88 if modifiers & (SHIFT | CONTROL | ALT) == CONTROL
            && state & (READ_ONLY | CLIPBOARD | HIDDEN) == CLIPBOARD =>
        {
            drop(guard);
            replace(windows, events, handle, selection, &[], true);
        }
        90 | 89 if modifiers & (CONTROL | ALT) == CONTROL => {
            drop(guard);
            if !travel(windows, events, handle, code == 90) {
                error(UNDO_LIMIT_REACHED);
            }
        }
        33..=40 => match step(
            window,
            registry.input.pointers.get(&handle),
            &content,
            code,
            modifiers,
        ) {
            step @ (Step::To(caret) | Step::Row(caret, _)) => {
                let anchor = if modifiers & SHIFT != 0 {
                    content.anchor
                } else {
                    caret
                };
                registry.select(handle, caret, anchor);
                if let Step::Row(_, column) = step {
                    if let Some(pointer) = registry.input.pointers.get_mut(&handle) {
                        pointer.column = Some(column);
                    }
                }
            }
            Step::Limit => {
                drop(guard);
                error(CURSOR_LIMIT);
            }
            Step::None => {}
        },
        _ => {}
    }
}

/// Takes the last replacement back or makes it again. The script does not
/// validate a text that it accepted before.
fn travel(windows: &Mutex<WindowRegistry>, events: Events, handle: u32, back: bool) -> bool {
    let text = {
        let mut registry = lock(windows);
        let Some(history) = registry.input.edits.get_mut(&handle) else {
            return false;
        };
        let edit = if back {
            history.undo.pop_back()
        } else {
            history.redo.pop()
        };
        let Some(edit) = edit else { return false };
        let content = if back { &edit.before } else { &edit.after }.clone();
        if back {
            history.redo.push(edit);
        } else {
            history.undo.push_back(edit);
        }
        let Some(window) = registry.windows.get_mut(&handle) else {
            return false;
        };
        content.write(window);
        registry.invalidate(handle);
        content.text
    };
    report_change(windows, events, handle, &text);
    true
}

/// What the host draws besides the text. `None` for another window.
pub(in crate::windows) fn drawn(
    registry: &WindowRegistry,
    handle: u32,
    now: std::time::Instant,
) -> Option<UiEditV1> {
    let window = registry.windows.get(&handle)?;
    if family(window) != Family::TextEdit {
        return None;
    }
    let state = state(window);
    let content = Content::read(window);
    let focused = registry.input.focused(0) == Some(handle);
    let interval = match window.properties.get(&BLINK) {
        Some(PropertyValue::Float(seconds)) => *seconds,
        _ => 0.25,
    };
    let lit = registry.input.caret_since.map_or(0., |since| {
        now.saturating_duration_since(since).as_secs_f32()
    }) / interval;
    let visible = focused && state & (READ_ONLY | HIDE_CARET) == 0 && (lit as u64) % 2 == 0;
    let mut selection = content.selection();
    let mut caret = visible && selection.is_empty();
    if caret && state & OVERWRITE != 0 {
        caret = false;
        selection.end = next(&content.text, content.caret);
    } else if !focused && state & HIDE_INACTIVE_SELECTION != 0 {
        selection.end = selection.start;
    }
    let place = |units: usize| characters(&content.text, units) as u32;
    let pointer = registry.input.pointers.get(&handle);
    let colors = colors(window);
    Some(UiEditV1 {
        selection: [place(selection.start), place(selection.end)],
        caret: if caret {
            place(content.caret)
        } else {
            u32::MAX
        },
        caret_color: colors[7],
        selected_text_color: colors[4],
        selection_color: colors[5],
        hidden: state & HIDDEN,
        scroll: pointer.map_or([0.; 2], |pointer| pointer.view.offset),
    })
}

/// What the host draws for the text: a sign for every hidden character.
pub(in crate::windows) fn shown(window: &Window, text: &str) -> Option<String> {
    (state(window) & HIDDEN != 0).then(|| HIDDEN_SIGN.repeat(text.chars().count()))
}

/// The host breaks lines between words with 4 and keeps them with 0.
pub(in crate::windows) fn word_wrap(window: &Window) -> u32 {
    if window.word_or(WRAP, 0) == 2 {
        4
    } else {
        0
    }
}

/// Text and background when enabled, the same when disabled, text and
/// background of the selection, one unused here, and the caret.
pub(in crate::windows) fn colors(window: &Window) -> [u32; 8] {
    match window.properties.get(&uint32::EDIT_COLORS) {
        Some(PropertyValue::ControlColors(colors)) => *colors,
        _ => uint32::DEFAULT_EDIT_COLORS,
    }
}

/// # Safety
///
/// `out` must be null or valid for one write of a [`UiEditV1`].
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn oh_ui_edit_v1(handle: u32, out: *mut UiEditV1) -> i32 {
    let edit = drawn(&lock(&WINDOWS), handle, std::time::Instant::now());
    let Some(edit) = edit.filter(|_| !out.is_null()) else {
        return 0;
    };
    // SAFETY: `out` is not null, and the caller keeps it valid for one write.
    unsafe { out.write_unaligned(edit) };
    1
}
