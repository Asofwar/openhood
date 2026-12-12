//! Shape the text and metrics published for a visible UI control.

use std::{collections::HashMap, sync::Arc};

use anyhow::{ensure, Result};
use eframe::egui::{self, text::LayoutJob, Align, FontFamily, FontId, Painter, Pos2, Rect};
use oh_scriptcore::ui_frame::UiWindowV1;

use super::geometry::{tint, Plane};

#[cfg(windows)]
mod system;

#[derive(Default)]
pub(super) struct Fonts {
    families: HashMap<(String, bool, bool), Option<FontFamily>>,
}

impl Fonts {
    fn resolve(&mut self, painter: &Painter, name: String, window: &UiWindowV1) -> FontFamily {
        let key = (name, window.bold != 0, window.italic != 0);
        let family = self
            .families
            .entry(key)
            .or_insert_with_key(|(name, bold, italic)| {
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
                let _ = (name, bold, italic);
                eprintln!(
                    "HUD font {} unavailable on this system, using epaint proportional glyphs",
                    window.font_id
                );
                None
            });
        if let Some(family) = family {
            // Fonts first requested after layout began are installed next pass.
            if painter.fonts(|fonts| fonts.definitions().families.contains_key(family)) {
                return family.clone();
            }
        }
        FontFamily::Proportional
    }

    pub(super) fn draw(
        &mut self,
        painter: &Painter,
        plane: &Plane,
        window: &UiWindowV1,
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
        if !area.is_positive() {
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
        let face = self.resolve(painter, family, window);
        let text = read(window.text, window.text_len)?;
        let wrap = window.word_wrap == 4;
        let ellipsis = window.overflow == 2;
        let width = if wrap || ellipsis {
            area.width()
        } else {
            f32::INFINITY
        };
        let mut job = LayoutJob::simple(text, FontId::new(window.font_pixels, face), color, width);
        let line_height = window.line_spacing;
        if line_height > 0. {
            job.sections[0].format.line_height = Some(line_height);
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
        let local_origin = egui::vec2(x, y);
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
        painter
            .with_clip_rect(clip)
            .galley(Pos2::ZERO, galley, color);
        Ok(true)
    }
}
