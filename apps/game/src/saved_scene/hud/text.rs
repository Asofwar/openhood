//! Shape the text and metrics published for a visible UI control.

use std::{
    collections::{hash_map::Entry, HashMap},
    sync::Arc,
};

use anyhow::{ensure, Result};
use eframe::egui::{
    self,
    text::{CCursor, LayoutJob},
    Align, Color32, FontFamily, FontId, Galley, Painter, Pos2, Rect, Vec2,
};
use oh_scriptcore::ui_frame::{UiEditPlaceV1, UiEditV1, UiWindowV1, VisitUiFontV1};

use super::geometry::{tint, Plane};

mod packaged;
#[cfg(windows)]
mod system;

#[derive(Default)]
pub(super) struct Fonts {
    families: HashMap<(String, bool, bool), Option<FontFamily>>,
    packaged: packaged::Faces,
    /// Where the characters of the field drawn last begin.
    places: Vec<UiEditPlaceV1>,
    sent: SentPlaces,
}

/// The places that each field drawn in this frame or the last one has.
#[derive(Default)]
struct SentPlaces(HashMap<u32, (Vec<UiEditPlaceV1>, bool)>);

impl SentPlaces {
    /// Whether the places of a drawn field differ from the ones it has.
    fn change(&mut self, handle: u32, places: &[UiEditPlaceV1]) -> bool {
        let (sent, used) = self.0.entry(handle).or_default();
        *used = true;
        let changed = sent != places;
        if changed {
            sent.clear();
            sent.extend_from_slice(places);
        }
        changed
    }

    /// A field that was not drawn is told its places again.
    fn finish_frame(&mut self) {
        self.0.retain(|_, (_, used)| std::mem::take(used));
    }
}

/// The caret grows with the font.
pub(super) fn caret_width(font_pixels: f32) -> f32 {
    if font_pixels < 20. {
        1.
    } else if font_pixels < 40. {
        2.
    } else {
        font_pixels * 0.05
    }
}

fn fallback(
    painter: &Painter,
    (name, bold, italic): &(String, bool, bool),
    font_id: u32,
) -> Option<FontFamily> {
    #[cfg(windows)]
    if let Some(bytes) = system::face(name, *bold, *italic) {
        use egui::{FontData, FontInsert, FontPriority, InsertFontFamily};
        let id = format!("HUD {name} {bold} {italic}");
        let family = FontFamily::Name(id.clone().into());
        painter.ctx().add_font(FontInsert::new(
            &id,
            FontData::from_owned(bytes),
            vec![InsertFontFamily {
                family: family.clone(),
                priority: FontPriority::Highest,
            }],
        ));
        return Some(family);
    }
    #[cfg(not(windows))]
    let _ = (painter, name, bold, italic);
    eprintln!(
        "HUD font {} unavailable on this system, using epaint proportional glyphs",
        font_id
    );
    None
}

impl Fonts {
    fn resolve(
        &mut self,
        painter: &Painter,
        name: String,
        window: &UiWindowV1,
        visit: Option<VisitUiFontV1>,
    ) -> Result<FontFamily> {
        let key = (name, window.bold != 0, window.italic != 0);
        let family = match self.families.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let bundled = match visit {
                    Some(visit) => self
                        .packaged
                        .resolve(painter.ctx(), visit, window.font_id)?,
                    None => None,
                };
                let chosen = bundled.or_else(|| fallback(painter, entry.key(), window.font_id));
                entry.insert(chosen)
            }
        };
        if let Some(family) = family {
            // Fonts first requested after layout began are installed next pass.
            if painter.fonts(|fonts| fonts.definitions().families.contains_key(family)) {
                return Ok(family.clone());
            }
        }
        Ok(FontFamily::Proportional)
    }

    /// The places of the field drawn last, when its window has others.
    pub(super) fn changed_places(&mut self, handle: u32) -> Option<&[UiEditPlaceV1]> {
        let changed = self.sent.change(handle, &self.places);
        changed.then_some(&self.places)
    }

    pub(super) fn finish_frame(&mut self) {
        self.sent.finish_frame();
    }

    pub(super) fn draw(
        &mut self,
        painter: &Painter,
        plane: &Plane,
        window: &UiWindowV1,
        edit: Option<UiEditV1>,
        visit: Option<VisitUiFontV1>,
    ) -> Result<bool> {
        let color = tint(window.text_color, window.color);
        if color.a() == 0 {
            return Ok(false);
        }
        ensure!(
            window.font_pixels.is_finite()
                && window.line_spacing.is_finite()
                && window.text_border.iter().all(|x| x.is_finite()),
            "invalid HUD text metrics"
        );
        if window.font_pixels <= 0. {
            return Ok(false);
        }
        let [l, t, r, b] = window.text_border;
        let area = Rect::from_min_max(
            egui::pos2(l, t),
            egui::pos2(plane.size.x - r, plane.size.y - b),
        );
        let wrap = window.word_wrap == 4;
        // One line that may leave its window needs no room there: the border of
        // a radio button puts the caption past its right edge.
        let bounded = wrap || matches!(window.overflow, 1 | 2);
        if bounded && !area.is_positive() {
            return Ok(false);
        }
        // SAFETY: this method runs synchronously inside the DLL's UiFrameSinkV1.
        // Both byte ranges are borrowed only until that callback returns.
        let read = |pointer: *const u8, len: usize| -> Result<String> {
            if len == 0 {
                return Ok(String::new());
            }
            ensure!(
                !pointer.is_null() && len <= isize::MAX as usize,
                "invalid HUD string"
            );
            let bytes = unsafe { std::slice::from_raw_parts(pointer, len) };
            Ok(std::str::from_utf8(bytes)?.to_owned())
        };
        let family = read(window.font_family, window.font_family_len)?;
        let face = self.resolve(painter, family, window, visit)?;
        let mut text = read(window.text, window.text_len)?;
        let font = FontId::new(window.font_pixels, face);
        if edit.is_some_and(|edit| edit.hidden != 0)
            && !painter.fonts_mut(|fonts| fonts.has_glyphs(&font, &text))
        {
            text = "*".repeat(text.chars().count());
        }
        let ellipsis = window.overflow == 2;
        let caret_width = caret_width(window.font_pixels);
        let width = if wrap || ellipsis {
            // The caret behind a full row still fits.
            area.width() - if edit.is_some() { caret_width } else { 0. }
        } else {
            f32::INFINITY
        };
        let mut job = LayoutJob::simple(text, font, color, width);
        let line_height = window.line_spacing;
        if line_height > 0. {
            job.sections[0].format.line_height = Some(line_height);
        }
        if let Some(edit) = edit {
            let selected = tint(edit.selected_text_color, window.color);
            color_selection(&mut job, edit.selection, selected);
        }
        if ellipsis {
            job.wrap.max_rows = if wrap {
                (area.height() / line_height.max(1.)).floor().max(1.) as usize
            } else {
                1
            };
            job.wrap.break_anywhere = job.wrap.max_rows == 1;
        }
        let (align, x) = match window.horizontal_align {
            2 => (Align::RIGHT, area.right()),
            1 => (Align::Center, area.center().x),
            _ => (Align::LEFT, area.left()),
        };
        job.halign = align;
        job.justify = window.horizontal_align == 3;
        let mut galley = painter.layout_job(job);
        let y = match window.vertical_align {
            2 => area.bottom() - galley.size().y,
            1 => area.center().y - galley.size().y * 0.5,
            _ => area.top(),
        };
        // Keep row UVs in atlas texels until epaint tessellates the frame.
        // The atlas can grow after another label is laid out.
        let mut local_origin = egui::vec2(x, y);
        let marks = edit.map(|edit| {
            local_origin = field_origin(area, galley.rect, local_origin);
            places(&galley, local_origin, &mut self.places);
            local_origin -= Vec2::from(edit.scroll);
            marks(&galley, local_origin, edit, caret_width)
        });
        let g = Arc::make_mut(&mut galley);
        g.mesh_bounds = Rect::NOTHING;
        for row in &mut g.rows {
            let origin = local_origin + row.pos.to_vec2();
            let visuals = &mut Arc::make_mut(&mut row.row).visuals;
            for vertex in &mut visuals.mesh.vertices {
                vertex.pos = plane.point(vertex.pos + origin);
            }
            row.pos = Pos2::ZERO;
            visuals.mesh_bounds = visuals.mesh.calc_bounds();
            g.mesh_bounds = g.mesh_bounds.union(visuals.mesh_bounds);
        }
        let clip = if matches!(window.overflow, 1 | 2) {
            let mut bounds = Rect::NOTHING;
            for corner in [
                area.left_top(),
                area.right_top(),
                area.right_bottom(),
                area.left_bottom(),
            ] {
                bounds.extend_with(plane.point(corner));
            }
            bounds
        } else {
            plane.clip
        };
        let painter = painter.with_clip_rect(clip);
        if let Some((edit, (selection, _))) = edit.zip(marks.as_ref()) {
            for &area in selection {
                plane.fill_area(&painter, area, tint(edit.selection_color, window.color));
            }
        }
        painter.galley(Pos2::ZERO, galley, color);
        if let Some((edit, (_, Some(caret)))) = edit.zip(marks) {
            plane.fill_area(&painter, caret, tint(edit.caret_color, window.color));
        }
        Ok(true)
    }
}

/// A text larger than its field begins at the field's edge, however it is
/// aligned, and scrolls from there.
fn field_origin(area: Rect, text: Rect, mut origin: Vec2) -> Vec2 {
    if text.width() > area.width() {
        origin.x = area.left() - text.left();
    }
    if text.height() > area.height() {
        origin.y = area.top() - text.top();
    }
    origin
}

/// Splits the only section of a text around its selection.
fn color_selection(job: &mut LayoutJob, [start, end]: [u32; 2], color: Color32) {
    let byte = |character: u32| {
        let mut places = job.text.char_indices().map(|(at, _)| at);
        places.nth(character as usize).unwrap_or(job.text.len())
    };
    let (start, end) = (byte(start), byte(end));
    if start >= end {
        return;
    }
    let format = job.sections[0].format.clone();
    let mut selected = format.clone();
    selected.color = color;
    let text = std::mem::take(&mut job.text);
    job.sections.clear();
    for (part, format) in [
        (&text[..start], format.clone()),
        (&text[start..end], selected),
        (&text[end..], format),
    ] {
        if !part.is_empty() {
            job.append(part, 0., format);
        }
    }
}

/// Where each character begins and the last one ends. A character that a wrap
/// brought to a new row begins there and not at the end of the row before.
fn places(galley: &Galley, origin: Vec2, places: &mut Vec<UiEditPlaceV1>) {
    places.clear();
    let last = galley.rows.len().saturating_sub(1);
    for (index, row) in galley.rows.iter().enumerate() {
        let area = row.rect().translate(origin);
        let begins = row.glyphs.iter().map(|glyph| glyph.pos.x);
        // The line break and the end of the text have no glyph.
        let end = (row.ends_with_newline || index == last).then_some(row.size.x);
        places.extend(begins.chain(end).map(|x| UiEditPlaceV1 {
            left: x + row.pos.x + origin.x,
            top: area.min.y,
            bottom: area.max.y,
        }));
    }
}

/// The areas behind selected characters, one a row, and the caret's.
fn marks(
    galley: &Galley,
    origin: Vec2,
    edit: UiEditV1,
    caret_width: f32,
) -> (Vec<Rect>, Option<Rect>) {
    let place = |character: u32, prefer_next_row| {
        let cursor = CCursor {
            index: (character as usize).into(),
            prefer_next_row,
        };
        galley.pos_from_cursor(cursor).translate(origin)
    };
    // At a wrap a selection begins on the new row and ends on the old one.
    let [first, last] = edit.selection;
    let (first, last) = (place(first, true), place(last, false));
    let selection = if edit.selection[0] >= edit.selection[1] {
        Vec::new()
    } else {
        galley
            .rows
            .iter()
            .map(|row| row.rect().translate(origin))
            .filter(|row| row.center().y >= first.min.y && row.center().y <= last.max.y)
            .map(|mut row| {
                if row.y_range().contains(first.center().y) {
                    row.min.x = first.min.x;
                }
                if row.y_range().contains(last.center().y) {
                    row.max.x = last.min.x;
                }
                row
            })
            .collect()
    };
    let caret = (edit.caret != u32::MAX).then(|| {
        let mut caret = place(edit.caret, true);
        // It covers the end of the character before it.
        caret.min.x -= f32::from(u8::from(edit.caret > 0));
        caret.max.x = caret.min.x + caret_width;
        caret
    });
    (selection, caret)
}

#[cfg(test)]
mod tests;
