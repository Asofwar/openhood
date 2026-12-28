//! The mouse in a `TextEdit`: a press puts the caret between two characters,
//! a drag selects, a second press on the same place takes the word. The host
//! lays the text out, so it tells where each character begins.
use super::typing::{is_space, state, CLIPBOARD, HIDDEN, READ_ONLY};
use super::*;
use crate::ui_frame::UiEditPlaceV1;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

/// The setting of the system for a double click.
#[cfg(windows)]
#[allow(unsafe_code)]
fn double_press() -> Duration {
    // SAFETY: the call takes nothing and only reads a setting.
    let time = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
    Duration::from_millis(time.into())
}

#[cfg(not(windows))]
fn double_press() -> Duration {
    Duration::from_millis(500)
}

/// Where the characters of a field stood when it was last drawn, and its last
/// press.
#[derive(Default)]
pub(in crate::windows) struct Pointer {
    places: Vec<UiEditPlaceV1>,
    pressed: Option<Instant>,
}

#[cfg(test)]
impl Pointer {
    pub(in crate::windows) fn drawn(places: Vec<UiEditPlaceV1>) -> Self {
        Self {
            places,
            pressed: None,
        }
    }
}

/// The character boundary nearest to a point, counted in characters. A field
/// of one line hears any height.
fn nearest(places: &[UiEditPlaceV1], [x, y]: [f32; 2], several_lines: bool) -> Option<usize> {
    let last = places.last()?;
    let row = if !several_lines {
        last.top
    } else if y < places[0].top {
        return Some(0);
    } else {
        let row = places.iter().find(|place| y < place.bottom);
        match row {
            Some(place) => place.top,
            None => return Some(places.len() - 1),
        }
    };
    let row = places.iter().enumerate().filter(|(_, p)| p.top == row);
    let distance = |place: &UiEditPlaceV1| (place.left - x).abs();
    row.min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
        .map(|(index, _)| index)
}

/// The word around a place and the space behind it, or a run of spaces.
fn word(text: &[u16], place: usize) -> std::ops::Range<usize> {
    let Some(last) = text.len().checked_sub(1) else {
        return 0..0;
    };
    let place = place.min(last);
    let space = |at: usize| is_space(text[at]);
    if place > 1 && space(place) && space(place - 1) {
        let start = (0..place).rev().find(|&at| !space(at));
        let end = (place..text.len()).find(|&at| !space(at));
        return start.map_or(0, |at| at + 1)..end.unwrap_or(text.len());
    }
    let begins = |at: &usize| !space(*at) && (*at == 0 || space(at - 1));
    let start = (0..=place).rev().find(begins).unwrap_or(0);
    let end = (place..text.len()).find(|&at| space(at));
    start..end.map_or(text.len(), |at| at + 1)
}

impl WindowRegistry {
    fn place_at(&self, handle: u32, point: [f32; 2]) -> Option<usize> {
        let window = self.windows.get(&handle)?;
        let places = &self.input.pointers.get(&handle)?.places;
        let several_lines = typing::word_wrap(window) != 0;
        let characters = nearest(places, point, several_lines)?;
        // Positions count UTF-16 units.
        let text = Content::read(window).text;
        let units = char::decode_utf16(text.iter().copied())
            .take(characters)
            .map(|unit| unit.map_or(1, char::len_utf16));
        Some(units.sum())
    }

    fn select(&mut self, handle: u32, caret: usize, anchor: usize) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        for (property, place) in [(CURSOR, caret), (ANCHOR, anchor)] {
            let place = PropertyValue::Unsigned(place as u32);
            window.properties.insert(property, place);
        }
        self.invalidate(handle);
    }

    /// The selected text of a field that lets it out.
    pub(in crate::windows) fn selected_text(&self, handle: u32) -> Option<String> {
        let window = self.windows.get(&handle)?;
        if state(window) & (CLIPBOARD | HIDDEN) != CLIPBOARD {
            return None;
        }
        let content = Content::read(window);
        let selected = &content.text[content.selection()];
        (!selected.is_empty()).then(|| String::from_utf16_lossy(selected))
    }
}

/// A press. True starts a drag, which captures the mouse.
pub(in crate::windows) fn press(
    registry: &mut WindowRegistry,
    handle: u32,
    point: [f32; 2],
    extend: bool,
    now: Instant,
) -> bool {
    let Some(window) = registry.windows.get(&handle) else {
        return false;
    };
    if state(window) & (READ_ONLY | CLIPBOARD) == READ_ONLY {
        return false;
    }
    let content = Content::read(window);
    let place = registry.place_at(handle, point);
    let pointer = registry.input.pointers.entry(handle).or_default();
    let before = pointer.pressed.replace(now);
    let again = before.is_some_and(|before| now.duration_since(before) < double_press());
    let Some(place) = place else { return false };
    if again && place == content.caret {
        // The caret goes to the start of the word.
        let word = word(&content.text, place);
        registry.select(handle, word.start, word.end);
        return false;
    }
    registry.select(handle, place, if extend { content.anchor } else { place });
    true
}

/// The pointer moves with the mouse captured.
pub(in crate::windows) fn drag(registry: &mut WindowRegistry, handle: u32, point: [f32; 2]) {
    let Some(window) = registry.windows.get(&handle) else {
        return;
    };
    let anchor = Content::read(window).anchor;
    if let Some(place) = registry.place_at(handle, point) {
        registry.select(handle, place, anchor);
    }
}

/// The host tells where the characters of a drawn field begin, and where the
/// last one ends.
///
/// # Safety
///
/// `places` must be valid for reads of `len` places until the call returns.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn oh_ui_edit_places_v1(
    handle: u32,
    places: *const UiEditPlaceV1,
    len: usize,
) {
    if places.is_null() {
        return;
    }
    // SAFETY: the pointer is not null, and the caller keeps the places
    // borrowed for this call.
    let places = unsafe { std::slice::from_raw_parts(places, len) };
    let mut registry = lock(&WINDOWS);
    if registry.windows.contains_key(&handle) {
        let pointer = registry.input.pointers.entry(handle).or_default();
        pointer.places.clear();
        pointer.places.extend_from_slice(places);
    }
}
