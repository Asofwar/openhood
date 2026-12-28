//! A `TextEdit` whose text is larger than its window. The text moves so that
//! the caret stays in sight, with the wheel, and with the field's own bar.
use super::typing::state;
use super::*;
use crate::ui_frame::UiEditPlaceV1;

#[cfg(test)]
mod tests;

/// When the bar along the right edge shows: never, for a text that is higher
/// than the field, or always.
const VERTICAL_BAR: u32 = 0x0ff1_173a;
const VERTICAL_DRAWABLE: u32 = 0x0ff1_173c;
const AS_NEEDED: u32 = 1;
const ALWAYS: u32 = 2;
/// The text leaves room for the bar.
const BAR_ROOM: u32 = 0x100;
/// The breadth of a bar without artwork.
const BAR_BREADTH: f32 = 20.;
const BAR_STEP: i32 = 16;
const VISIBLE: u32 = 1;
/// The wheel may show this much below the text.
const WHEEL_MARGIN: f32 = 3.;

#[derive(Default)]
pub(super) struct View {
    /// How far the text is moved to the left and up.
    pub(super) offset: [f32; 2],
    pub(super) caret_width: f32,
    /// The caret that was last brought into sight, in the lines of now.
    followed: Option<u32>,
    bar: Option<Bar>,
}

struct Bar {
    handle: u32,
    breadth: f32,
}

impl View {
    pub(super) fn lines_changed(&mut self) {
        self.followed = None;
    }
}

/// The smallest move that shows `start..end` and leaves no empty space behind
/// the content.
fn reveal(offset: f32, [start, end]: [f32; 2], content: f32, view: f32) -> f32 {
    offset
        .min(content - view)
        .max(end - view)
        .min(start)
        .max(0.)
}

/// The size of the whole text.
fn content(places: &[UiEditPlaceV1]) -> Option<[f32; 2]> {
    let (first, last) = (places.first()?, places.last()?);
    let edges = places.iter().map(|place| place.left);
    let right = edges.clone().fold(first.left, f32::max);
    Some([
        right - edges.fold(first.left, f32::min),
        last.bottom - first.top,
    ])
}

impl WindowRegistry {
    fn text_bar(&self, field: u32) -> Option<&Bar> {
        self.input.pointers.get(&field)?.view.bar.as_ref()
    }

    /// What the bar of a field takes from the room of its text.
    pub(in crate::windows) fn text_bar_room(&self, field: u32) -> f32 {
        let room = || {
            let bar = self.text_bar(field)?;
            let shown = self.windows.get(&bar.handle)?.flags & VISIBLE != 0;
            let leaves = state(self.windows.get(&field)?) & BAR_ROOM != 0;
            (shown && leaves).then_some(bar.breadth)
        };
        room().unwrap_or(0.)
    }

    /// The bar borrows its artwork from the field.
    pub(in crate::windows) fn text_bar_drawable(&self, bar: u32) -> Option<&DrawableObject> {
        let field = self.windows.get(&bar)?.parent?;
        self.text_bar(field).filter(|own| own.handle == bar)?;
        match self
            .windows
            .get(&field)?
            .properties
            .get(&VERTICAL_DRAWABLE)?
        {
            PropertyValue::Drawable(object) => Some(object),
            _ => None,
        }
    }

    /// The room for the text between the borders and the bar.
    fn text_view(&self, field: u32) -> Option<[f32; 2]> {
        let window = self.windows.get(&field)?;
        let [left, top, right, bottom] = window.actual?;
        let border = match window.properties.get(&float_fields::EDIT_BORDER) {
            Some(PropertyValue::Rect(border)) => *border,
            _ => [4.; 4],
        };
        let width = right - left - border[0] - border[2] - self.text_bar_room(field);
        let height = bottom - top - border[1] - border[3];
        Some([width.max(0.), height.max(0.)])
    }

    /// Brings a caret into sight that moved, or whose lines changed.
    fn follow_caret(&mut self, field: u32) -> Option<()> {
        let window = self.windows.get(&field)?;
        let caret = window.word_or(CURSOR, 0);
        let pointer = self.input.pointers.get(&field)?;
        if pointer.view.followed == Some(caret) {
            return None;
        }
        let text = Content::read(window).text;
        // A changed text waits for its lines.
        let places = pointer.places_of(&text)?;
        let place = places.get(characters(&text, caret as usize))?;
        let size = content(places)?;
        let left = places.iter().map(|place| place.left);
        let start = place.left - left.fold(place.left, f32::min);
        let top = place.top - places[0].top;
        let caret_area = [
            [start, start + pointer.view.caret_width],
            [top, top + place.bottom - place.top],
        ];
        let view = self.text_view(field)?;
        let view_state = &mut self.input.pointers.get_mut(&field)?.view;
        view_state.followed = Some(caret);
        let before = view_state.offset;
        for axis in 0..2 {
            let offset = &mut view_state.offset[axis];
            *offset = reveal(*offset, caret_area[axis], size[axis], view[axis]);
        }
        if view_state.offset != before {
            self.invalidate(field);
        }
        Some(())
    }

    /// The top, the visible part and the value of the bar, and whether it shows.
    fn text_bar_range(&self, field: u32, mode: u32) -> Option<([i32; 3], bool)> {
        let pointer = self.input.pointers.get(&field)?;
        let height = content(&pointer.places)?[1];
        let view = self.text_view(field)?[1];
        let value = pointer.view.offset[1];
        let shows = mode == ALWAYS || mode == AS_NEEDED && height > view;
        Some(([height, view, value].map(truncate), shows))
    }

    fn create_text_bar(&mut self, field: u32) -> Option<u32> {
        let handle = self.allocate()?;
        let mut bar = Window::new(SCROLLBAR_CLASS);
        // Hidden until the text needs it, and not a child for the scripts.
        bar.flags = (bar.flags | 0x200) & !VISIBLE;
        bar.properties
            .insert(SCROLLBAR_ORIENTATION, PropertyValue::Unsigned(2));
        bar.properties
            .insert(SCROLLBAR_ARROW, PropertyValue::Signed(BAR_STEP));
        self.windows.insert(handle, bar);
        self.input.pointers.get_mut(&field)?.view.bar = Some(Bar {
            handle,
            breadth: BAR_BREADTH,
        });
        Some(handle)
    }
}

/// The frame of every drawn field.
pub(in crate::windows) fn advance(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent)) {
    let fields: Vec<u32> = lock(windows).input.pointers.keys().copied().collect();
    for field in fields {
        lock(windows).follow_caret(field);
        update_bar(windows, events, field);
    }
}

fn update_bar(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), field: u32) -> Option<()> {
    let (mode, existing) = {
        let registry = lock(windows);
        let window = registry.windows.get(&field).filter(|w| w.attached)?;
        let bar = registry.text_bar(field).map(|bar| bar.handle);
        (window.word_or(VERTICAL_BAR, 0), bar)
    };
    let bar = match existing {
        Some(bar) => bar,
        None if mode == 0 => return None,
        None => {
            let bar = lock(windows).create_text_bar(field)?;
            add_child(windows, events, field, bar);
            if let Some(breadth) = image_frame::bar_breadth(windows, bar) {
                let mut registry = lock(windows);
                let view = &mut registry.input.pointers.get_mut(&field)?.view;
                view.bar.as_mut()?.breadth = breadth;
            }
            bar
        }
    };
    let ([top, visible, value], shows) = lock(windows).text_bar_range(field, mode)?;
    grid::change_flag(windows, events, bar, VISIBLE, shows);
    if !shows {
        return Some(());
    }
    let area = {
        let registry = lock(windows);
        let [left, top, right, bottom] = registry.windows.get(&field)?.actual?;
        let width = right - left;
        let breadth = registry.text_bar(field)?.breadth;
        [width - breadth, 0., width, bottom - top]
    };
    store_area(windows, events, bar, area);
    let mut registry = lock(windows);
    let held = registry.scroll_held(bar);
    let window = registry.windows.get_mut(&bar)?;
    let mut sent = Vec::new();
    for (property, value) in [(SCROLLBAR_TOP, top), (SCROLLBAR_VISIBLE, visible)] {
        bar_set_field(window, bar, property, value, false, &mut sent)?;
    }
    if !held {
        bar_set_value(window, bar, value, false, &mut sent)?;
    }
    deliver(windows, registry, events, bar, sent);
    Some(())
}

/// The bar of a field moved.
pub(in crate::windows) fn command(registry: &mut WindowRegistry, event: UiEvent) -> bool {
    let own = registry
        .text_bar(event.window)
        .is_some_and(|bar| bar.handle == event.source);
    if !own || event.kind != scroll_window::CHANGED {
        return false;
    }
    if let Some(pointer) = registry.input.pointers.get_mut(&event.window) {
        pointer.view.offset[1] = event.third as f32;
    }
    registry.invalidate(event.window);
    true
}

/// One notch of 120 moves the text by 30 units. The caret stays.
pub(in crate::windows) fn wheel(registry: &mut WindowRegistry, field: u32, delta: i32) {
    let moved = |registry: &WindowRegistry| {
        let pointer = registry.input.pointers.get(&field)?;
        let height = content(&pointer.places)?[1];
        let view = registry.text_view(field)?[1];
        let offset = pointer.view.offset[1] - (delta / 4) as f32;
        Some(offset.min(height - view + WHEEL_MARGIN).max(0.))
    };
    let Some(offset) = moved(registry) else {
        return;
    };
    if let Some(pointer) = registry.input.pointers.get_mut(&field) {
        pointer.view.offset[1] = offset;
    }
    registry.invalidate(field);
}
