//! Layout in the window's own coordinates, before ancestor animations or clipping.

use anyhow::{ensure, Result};
use eframe::egui::{self, Color32, Mesh, Rect, Vec2};
use oh_scriptcore::ui_image_frame::UiImageV1;

use super::geometry::{clipped, rect, Plane};

const IMAGE: u32 = 0xcf3c_4eae;
const ICON: u32 = 0xbf7b_fe30;
const STANDARD: u32 = 0xb03c_196f;
const SLIDER: u32 = 0xef03_4604;
const COMBO: u32 = 0x2f55_2cce;
pub(super) const DIALOG: u32 = 0x6f0c_7aea;

pub(super) fn area(plane: &Plane, layer: &UiImageV1) -> Rect {
    if layer.region == [0.; 4] {
        plane.bounds()
    } else {
        rect(layer.region)
    }
}

pub(super) struct Paint<'a> {
    pub(super) plane: &'a Plane,
    pub(super) mesh: Mesh,
    pub(super) color: Color32,
    pub(super) texture_size: Vec2,
}

impl Paint<'_> {
    pub(super) fn draw(&mut self, layer: &UiImageV1, glow: bool) -> Result<()> {
        let uv = rect(layer.uv);
        let scale = Vec2::from(layer.scale);
        ensure!(
            uv.is_finite() && scale.is_finite(),
            "invalid image texture coordinates"
        );
        let mut area = area(self.plane, layer);
        ensure!(area.is_finite(), "invalid drawable rectangle");
        if glow {
            let size = area.size() * Vec2::from(layer.glow_scale);
            ensure!(size.is_finite(), "invalid glow scale");
            area = Rect::from_center_size(area.center(), size);
        }
        if layer.class_id == DIALOG && layer.index == 1 {
            let width = (self.texture_size.x * 0.25).floor().min(area.width() * 0.5);
            let parts = [
                area.left(),
                area.left() + width,
                area.right() - width,
                area.right(),
            ];
            let us = [
                uv.left(),
                uv.left() + 0.25 * uv.width(),
                uv.left() + 0.75 * uv.width(),
                uv.right(),
            ];
            for i in 0..3 {
                self.plane.quad(
                    &mut self.mesh,
                    rect([parts[i], area.top(), parts[i + 1], area.bottom()]),
                    rect([us[i], uv.top(), us[i + 1], uv.bottom()]),
                    self.color,
                );
            }
            return Ok(());
        }
        let mode = if matches!(layer.class_id, STANDARD | DIALOG | SLIDER) {
            layer.scale_type
        } else {
            if matches!(layer.class_id, IMAGE | ICON | COMBO) {
                let intrinsic = self.texture_size * uv.size().abs() * scale;
                for axis in 0..2 {
                    if layer.flags & (1 << axis) != 0 {
                        let remaining = area.size()[axis] - intrinsic[axis];
                        area.min[axis] += match layer.alignment[axis] {
                            2 => remaining,
                            3 => 0.5 * remaining,
                            _ => 0.,
                        };
                        area.max[axis] = area.min[axis] + intrinsic[axis];
                    }
                }
            }
            match layer.tiling {
                0 => 1,
                1 => 3,
                2 => 4,
                other => anyhow::bail!("unsupported image tiling {other}"),
            }
        };
        match mode {
            1 => {
                let clip = if glow {
                    self.plane.local_clip
                } else {
                    self.plane.bounds()
                };
                if let Some((visible, source)) = clipped(area, uv, clip) {
                    self.plane.quad(&mut self.mesh, visible, source, self.color);
                }
            }
            2 | 4 => {
                let [left, top, right, bottom] = layer.scale_area;
                ensure!(
                    layer.scale_area.iter().all(|v| v.is_finite()),
                    "invalid nine-slice insets"
                );
                let cuts = |axis: usize, near: f32, far: f32| {
                    let span = uv.size()[axis];
                    let step = self.texture_size[axis] * scale[axis] * span.abs();
                    let mut start = area.min[axis] + near * step;
                    let mut end = area.max[axis] - far * step;
                    if start > end {
                        start = (start + end) * 0.5;
                        end = start;
                    }
                    (
                        [area.min[axis], start, end, area.max[axis]],
                        [
                            uv.min[axis],
                            uv.min[axis] + near * span,
                            uv.max[axis] - far * span,
                            uv.max[axis],
                        ],
                    )
                };
                let (xs, us) = cuts(0, left, right);
                let (ys, vs) = cuts(1, top, bottom);
                for y in 0..3 {
                    for x in 0..3 {
                        let cell = rect([xs[x], ys[y], xs[x + 1], ys[y + 1]]);
                        let sample = rect([us[x], vs[y], us[x + 1], vs[y + 1]]);
                        if mode == 4 && (x == 1 || y == 1) {
                            self.repeat(cell, sample, scale)?;
                        } else {
                            self.plane.quad(&mut self.mesh, cell, sample, self.color);
                        }
                    }
                }
            }
            3 => self.repeat(area, uv, scale)?,
            other => anyhow::bail!("unsupported standard drawable scale mode {other}"),
        }
        Ok(())
    }

    fn repeat(&mut self, area: Rect, uv: Rect, scale: Vec2) -> Result<()> {
        let step = self.texture_size * uv.size().abs() * scale;
        let visible = area
            .intersect(self.plane.local_clip)
            .intersect(self.plane.bounds());
        if !visible.is_positive() || step.x < 1. || step.y < 1. {
            return Ok(());
        }
        let first = ((visible.min - area.min) / step).floor();
        let last = ((visible.max - area.min) / step).ceil();
        let count = last - first;
        ensure!(
            count.x * count.y <= ((u32::MAX as usize - self.mesh.vertices.len()) / 4) as f32,
            "too many repeated UI tiles"
        );
        for y in 0..count.y as u32 {
            for x in 0..count.x as u32 {
                let origin = area.min + (first + egui::vec2(x as f32, y as f32)) * step;
                if let Some((tile, sample)) =
                    clipped(Rect::from_min_size(origin, step), uv, visible)
                {
                    self.plane.quad(&mut self.mesh, tile, sample, self.color);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(mut layer: UiImageV1, width: f32, height: f32) -> Result<Mesh> {
        let bounds = [0., 0., width, height];
        let size = [width, height];
        let plane = Plane::new(
            rect(bounds),
            size,
            [[0., 0.], [width, 0.], [width, height], [0., height]],
            size,
            bounds,
            bounds,
        )?
        .unwrap();
        layer.uv = [0., 0., 1., 1.];
        layer.scale = [1., 1.];
        let mut paint = Paint {
            plane: &plane,
            mesh: Mesh::default(),
            color: Color32::WHITE,
            texture_size: egui::vec2(20., 10.),
        };
        paint.draw(&layer, false)?;
        Ok(paint.mesh)
    }

    #[test]
    fn intrinsic_image_aligns_and_crops_the_uv_instead_of_squashing() -> Result<()> {
        let layer = UiImageV1 {
            class_id: IMAGE,
            flags: 3,
            alignment: [3, 2],
            ..Default::default()
        };
        let mesh = draw(layer, 10., 20.)?;
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.vertices[0].pos, egui::pos2(0., 10.));
        assert_eq!(mesh.vertices[0].uv, egui::pos2(0.25, 0.));
        assert_eq!(mesh.vertices[2].uv, egui::pos2(0.75, 1.));
        Ok(())
    }

    #[test]
    fn nine_slice_keeps_corners_and_joins_crossed_edges() -> Result<()> {
        let layer = UiImageV1 {
            class_id: STANDARD,
            scale_type: 2,
            scale_area: [0.25, 0.2, 0.25, 0.2],
            ..Default::default()
        };
        let mesh = draw(layer, 100., 40.)?;
        assert_eq!(mesh.vertices.len(), 9 * 4);
        assert_eq!(mesh.vertices[2].pos, egui::pos2(5., 2.));
        assert_eq!(mesh.vertices[2].uv, egui::pos2(0.25, 0.2));
        let narrow = draw(layer, 8., 40.)?;
        assert_eq!(narrow.vertices.len(), 6 * 4);
        assert_eq!(narrow.vertices[2].pos.x, 4.);
        assert_eq!(narrow.vertices[4].pos.x, 4.);
        Ok(())
    }

    #[test]
    fn component_regions_keep_fixed_caps_and_intrinsic_sizes() -> Result<()> {
        let track = UiImageV1 {
            class_id: SLIDER,
            index: 2,
            scale_type: 2,
            scale_area: [0.25, 0., 0.25, 0.],
            region: [10., 8., 90., 18.],
            ..Default::default()
        };
        let mesh = draw(track, 100., 40.)?;
        assert_eq!(mesh.vertices.len(), 3 * 4);
        assert_eq!(mesh.vertices[0].pos, egui::pos2(10., 8.));
        assert!(mesh.vertices[2].pos.distance(egui::pos2(15., 18.)) < 0.001);
        assert!(mesh.vertices[6].pos.distance(egui::pos2(85., 18.)) < 0.001);
        let icon = UiImageV1 {
            class_id: COMBO,
            index: 1,
            flags: 3,
            alignment: [1, 1],
            region: [10., 8., 90., 38.],
            ..Default::default()
        };
        let mesh = draw(icon, 100., 40.)?;
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.vertices[0].pos, egui::pos2(10., 8.));
        assert!(mesh.vertices[2].pos.distance(egui::pos2(30., 18.)) < 0.001);
        Ok(())
    }

    #[test]
    fn final_partial_tile_samples_only_its_visible_fraction() -> Result<()> {
        let layer = UiImageV1 {
            class_id: STANDARD,
            scale_type: 3,
            ..Default::default()
        };
        let mesh = draw(layer, 45., 15.)?;
        assert_eq!(mesh.vertices.len(), 6 * 4);
        let end = mesh.vertices[22];
        assert_eq!(end.pos, egui::pos2(45., 15.));
        assert_eq!(end.uv, egui::pos2(0.25, 0.5));
        Ok(())
    }
}
