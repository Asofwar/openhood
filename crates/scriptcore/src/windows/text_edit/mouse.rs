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

/// Where the characters of a field stood when it was last drawn, how far its
/// text is moved, and its last press.
#[derive(Default)]
pub(in crate::windows) struct Pointer {
    pub(super) places: Vec<UiEditPlaceV1>,
    pub(super) view: scroll::View,
    /// Where the steps from row to row began, until the caret moves otherwise.
    pub(super) column: Option<f32>,
    pressed: Option<Instant>,
}

impl Pointer {
    /// The places of the characters of `text`, unless it changed since it was
    /// drawn.
    pub(super) fn places_of(&self, text: &[u16]) -> Option<&[UiEditPlaceV1]> {
        let drawn = self.places.len() == characters(text, text.len()) + 1;
        drawn.then_some(&self.places)
    }
}

#[cfg(test)]
impl Pointer {
    pub(in crate::windows) fn drawn(places: Vec<UiEditPlaceV1>) -> Self {
        Self {
            places,
            ..Self::default()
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
        let pointer = self.input.pointers.get(&handle)?;
        let several_lines = typing::several_lines(window);
        let [x, y] = pointer.view.offset;
        let point = [point[0] + x, point[1] + y];
        let characters = nearest(&pointer.places, point, several_lines)?;
        Some(units(&Content::read(window).text, characters))
    }

    pub(super) fn select(&mut self, handle: u32, caret: usize, anchor: usize) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        for (property, place) in [(CURSOR, caret), (ANCHOR, anchor)] {
            let place = PropertyValue::Unsigned(place as u32);
            window.properties.insert(property, place);
        }
        if let Some(pointer) = self.input.pointers.get_mut(&handle) {
            pointer.column = None;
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
    caret_width: f32,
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
        pointer.view.caret_width = caret_width;
        pointer.view.lines_changed();
    }
}
