//! Draw the cursor selected by the active UI manager in this viewport only.

mod animation;

use super::{egui, Key, Layer, Rect, TextureHandle, UiCursorV1};
use anyhow::{Context, Result};
use egui::{Color32, CursorIcon, Pos2, Vec2};
use std::{collections::BTreeMap, time::Instant};

#[derive(Default)]
pub(super) struct State {
    animations: BTreeMap<u32, Option<animation::Animation>>,
    active: Option<(u32, Instant)>,
}

fn standard(id: u32) -> CursorIcon {
    match id {
        0x1002 => CursorIcon::Default,
        0x1003 => CursorIcon::Wait,
        0x1004 => CursorIcon::Text,
        0x1005 => CursorIcon::Crosshair,
        0x1006 => CursorIcon::PointingHand,
        0x1007 => CursorIcon::Help,
        0x1008 => CursorIcon::ResizeVertical,
        0x1009 => CursorIcon::ResizeHorizontal,
        0x100a => CursorIcon::ResizeNwSe,
        0x100b => CursorIcon::ResizeNeSw,
        0x100c => CursorIcon::Move,
        // Unclaimed ids and the invisible cursor disable all providers.
        _ => CursorIcon::None,
    }
}

fn bitmap(
    ui: &egui::Ui,
    viewport: Rect,
    position: Pos2,
    texture: &TextureHandle,
    hotspot: [i32; 2],
) {
    let scale = ui.ctx().pixels_per_point();
    let origin = position - Vec2::from(hotspot.map(|v| v as f32)) / scale;
    let rect = Rect::from_min_size(origin, texture.resolution_vec2() / scale);
    ui.painter().with_clip_rect(viewport).image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
        Color32::WHITE,
    );
}

impl Layer {
    pub(super) fn paint_cursor(
        &mut self,
        ui: &egui::Ui,
        viewport: Rect,
        position: Pos2,
        cursor: UiCursorV1,
        limit: u32,
    ) -> Result<()> {
        let id = cursor.id;
        if self.cursor.active.map(|state| state.0) != Some(id) {
            self.cursor.active = Some((id, Instant::now()));
        }
        let icon = if cursor.window != 0 {
            // The window provider emitted its subtree last in the HUD pass.
            CursorIcon::None
        } else if cursor.image != Key::default() {
            let handle = self
                .texture(ui.painter(), cursor.image, Key::default(), limit)?
                .context("the selected cursor image is unavailable")?;
            bitmap(ui, viewport, position, handle, cursor.hotspot);
            CursorIcon::None
        } else if matches!(id, 0x1003 | 0x100d) {
            let animation = self.cursor.animations.entry(id).or_insert_with(|| {
                let resource = if id == 0x1003 { 103 } else { 105 };
                match animation::Animation::installed(ui.ctx(), resource) {
                    Ok(animation) => Some(animation),
                    Err(error) => {
                        eprintln!(
                            "Cannot load RT_ANICURSOR {resource} for cursor {id:#x}: {error:#}"
                        );
                        None
                    }
                }
            });
            if let Some(animation) = animation {
                let elapsed = self.cursor.active.unwrap().1.elapsed();
                let (texture, hotspot) = animation.frame(elapsed);
                bitmap(ui, viewport, position, texture, hotspot);
                CursorIcon::None
            } else {
                standard(id)
            }
        } else {
            standard(id)
        };
        ui.ctx().set_cursor_icon(icon);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_cursor_ids_distinguish_hidden_and_diagonal_resizes() {
        assert_eq!(standard(0), CursorIcon::None);
        assert_eq!(standard(0x1001), CursorIcon::None);
        assert_eq!(standard(0x1002), CursorIcon::Default);
        assert_eq!(standard(0x1003), CursorIcon::Wait);
        assert_eq!(standard(0x100a), CursorIcon::ResizeNwSe);
        assert_eq!(standard(0x100b), CursorIcon::ResizeNeSw);
        assert_eq!(standard(0x100c), CursorIcon::Move);
    }
}
