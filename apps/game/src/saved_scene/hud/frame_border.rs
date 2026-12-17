//! Frame drawables are untextured meshes in the control's local coordinates.
use super::{
    drawable,
    geometry::{edge_point, rect, tint, Plane},
};
use eframe::egui::{
    epaint::{Vertex, WHITE_UV},
    Color32, Mesh, Pos2, Rect,
};
use oh_scriptcore::ui_image_frame::UiImageV1;

pub(super) const CLASS: u32 = 0x030d_54b9;

fn inset(area: Rect, mut widths: [f32; 4]) -> Rect {
    for axis in 0..2 {
        let extent = area.size()[axis];
        if widths[axis] + widths[axis + 2] > extent {
            widths[axis] = (extent * 0.5).floor();
            widths[axis + 2] = extent - widths[axis];
        }
    }
    rect([
        area.left() + widths[0],
        area.top() + widths[1],
        area.right() - widths[2],
        area.bottom() - widths[3],
    ])
}

fn tone(color: u32, light: bool, amount: u32) -> u32 {
    let [a, r, g, b] = color.to_be_bytes();
    let adjust = |channel: u8| {
        let target = if light { 255 } else { 0 };
        ((u32::from(channel) * (5 - amount) + target * amount) / 5) as u8
    };
    u32::from_be_bytes([a, adjust(r), adjust(g), adjust(b)])
}

struct Border<'a> {
    plane: &'a Plane,
    mesh: Mesh,
    shade: u32,
}

impl Border<'_> {
    fn pattern(&mut self, outer: Rect, inner: Rect, color: u32, length: f32) {
        let white = Rect::from_min_max(WHITE_UV, WHITE_UV);
        let color = tint(color, self.shade);
        for (area, axis) in [
            (
                rect([outer.left(), outer.top(), outer.right(), inner.top()]),
                0,
            ),
            (
                rect([outer.left(), inner.bottom(), outer.right(), outer.bottom()]),
                0,
            ),
            (
                rect([outer.left(), inner.top(), inner.left(), inner.bottom()]),
                1,
            ),
            (
                rect([inner.right(), inner.top(), outer.right(), inner.bottom()]),
                1,
            ),
        ] {
            let visible = area.intersect(self.plane.local_clip);
            let width = area.size()[1 - axis] * length;
            if width <= 0. || !visible.is_positive() {
                continue;
            }
            // Bound tessellation for pathological sub-pixel widths and start
            // directly at the first dash that can touch the visible area.
            let width = width.max(visible.size()[axis] / 8192.);
            let step = 2. * width;
            let first = ((visible.min[axis] - area.min[axis]) / step).floor();
            let start = area.min[axis] + first * step;
            let count = ((visible.max[axis] - start) / step).ceil() as usize;
            for n in 0..count.min(4097) {
                let mut dash = area;
                dash.min[axis] = start + n as f32 * step;
                dash.max[axis] = (dash.min[axis] + width).min(area.max[axis]);
                self.plane.quad(&mut self.mesh, dash, white, color);
            }
        }
    }

    /// Join neighbouring sides at the diagonal. Clip in local coordinates
    /// before projecting, retaining the interpolation across the bevel.
    fn side(&mut self, corners: [Pos2; 4], colors: [u32; 2]) {
        let mut polygon: Vec<_> = corners.into_iter().zip([0., 0., 1., 1.]).collect();
        let clip = self.plane.local_clip;
        for (axis, limit, sign) in [
            (0, clip.left(), 1.),
            (1, clip.top(), 1.),
            (0, clip.right(), -1.),
            (1, clip.bottom(), -1.),
        ] {
            let Some(&(mut prev, mut t)) = polygon.last() else {
                return;
            };
            let mut distance = (prev[axis] - limit) * sign;
            let mut next = Vec::with_capacity(8);
            for (p, blend) in polygon {
                let d = (p[axis] - limit) * sign;
                if (d < 0.) != (distance < 0.) {
                    let ratio = distance / (distance - d);
                    // The clipping edge gives this coordinate exactly. Only
                    // the other coordinate and bevel shade need interpolation.
                    let mut intersection = edge_point(prev, p, ratio);
                    intersection[axis] = limit;
                    next.push((intersection, t + (blend - t) * ratio));
                }
                if d >= 0. {
                    next.push((p, blend));
                }
                prev = p;
                distance = d;
                t = blend;
            }
            polygon = next;
        }
        if polygon.len() < 3 {
            return;
        }
        let [a, b] = colors.map(|c| tint(c, self.shade).to_array());
        let base = self.mesh.vertices.len() as u32;
        for (i, (pos, blend)) in polygon.into_iter().enumerate() {
            let [r, g, b, a] = std::array::from_fn(|i| {
                (f32::from(a[i]) * (1. - blend) + f32::from(b[i]) * blend).round() as u8
            });
            let color = Color32::from_rgba_premultiplied(r, g, b, a);
            self.mesh.vertices.push(Vertex {
                pos: self.plane.point(pos),
                uv: WHITE_UV,
                color,
            });
            if i >= 2 {
                self.mesh
                    .add_triangle(base, base + i as u32 - 1, base + i as u32);
            }
        }
    }

    fn band(&mut self, outer: Rect, inner: Rect, color: u32, raised: Option<bool>) {
        let points = |r: Rect| {
            [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ]
        };
        let a = points(outer);
        let b = points(inner);
        for i in 0..4 {
            let j = (i + 1) % 4;
            if a[i][1 - i % 2] == b[i][1 - i % 2] {
                continue;
            }
            let colors = raised.map_or([color; 2], |raised| {
                let light = raised == matches!(i, 0 | 3);
                [tone(color, light, 3), tone(color, light, 1)]
            });
            self.side([a[i], a[j], b[j], b[i]], colors);
        }
    }
}

pub(super) fn draw(plane: &Plane, layer: &UiImageV1, shade: u32) -> Option<Mesh> {
    let outer = drawable::area(plane, layer);
    if !outer.is_finite() || !outer.is_positive() || !layer.scale_area.iter().all(|v| v.is_finite())
    {
        return None;
    }
    let inner = inset(outer, layer.scale_area.map(|width| width.max(0.)));
    let mut border = Border {
        plane,
        mesh: Mesh::default(),
        shade,
    };
    let color = layer.color;
    match layer.index {
        0 | 2 => border.band(outer, inner, color, None),
        3 | 4 => border.pattern(outer, inner, color, if layer.index == 3 { 1. } else { 3. }),
        5 | 6 => border.band(outer, inner, color, Some(layer.index == 6)),
        7 | 8 => {
            let middle = Rect::from_min_max(
                outer.min.lerp(inner.min, 0.5),
                outer.max.lerp(inner.max, 0.5),
            );
            border.band(outer, middle, color, Some(layer.index == 8));
            border.band(middle, inner, color, Some(layer.index == 7));
        }
        9 | 10 => {
            let raised = layer.index == 9;
            border.band(outer, inner, color, Some(raised));
            let outline = if raised { outer } else { inner };
            border.band(
                outline,
                inset(outline, [1.; 4]),
                layer.background_color,
                None,
            );
        }
        _ => return None,
    }
    (!border.mesh.indices.is_empty()).then_some(border.mesh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, pos2};

    #[test]
    fn local_border_clipping_precedes_the_viewport_and_painter_scissors() {
        let plane = Plane::new(
            rect([30., 10., 94., 58.]),
            [32., 24.],
            [[0., 0.], [32., 0.], [32., 24.], [0., 24.]],
            [32., 24.],
            [-2., 1., 30., 30.],
            [4., 0., 28., 24.],
        )
        .unwrap()
        .unwrap();
        assert_eq!(plane.clip, rect([30., 12., 90., 58.]));
        let layer = UiImageV1 {
            index: 6,
            color: u32::MAX,
            scale_area: [2.; 4],
            ..Default::default()
        };
        let mut output = egui::Context::default().run_ui(Default::default(), |ui| {
            let painter = ui.painter().with_clip_rect(rect([44., 0., 120., 56.]));
            let mesh = draw(&plane, &layer, u32::MAX).unwrap();
            assert_eq!(mesh.calc_bounds(), rect([38., 10., 86., 58.]));
            painter.with_clip_rect(plane.clip).add(mesh);
        });
        output.textures_delta.clear();
        let shape = output
            .shapes
            .iter()
            .find(|item| matches!(&item.shape, egui::Shape::Mesh(_)))
            .unwrap();
        assert_eq!(shape.clip_rect, rect([44., 12., 90., 56.]));
    }

    #[test]
    fn hidden_skips_paint_and_every_visible_style_respects_local_clipping() {
        let plane = Plane::new(
            Rect::from_min_max(Pos2::ZERO, pos2(32., 24.)),
            [32., 24.],
            [[0., 0.], [32., 0.], [32., 24.], [0., 24.]],
            [32., 24.],
            [0., 0., 32., 24.],
            [4., 0., 28., 24.],
        )
        .unwrap()
        .unwrap();
        for style in 0..=10 {
            let layer = UiImageV1 {
                index: style,
                color: 0xff11_2233,
                background_color: u32::MAX,
                scale_area: [2.; 4],
                ..Default::default()
            };
            let mesh = draw(&plane, &layer, u32::MAX);
            if style == 1 {
                assert!(mesh.is_none());
            } else {
                let mesh = mesh.unwrap();
                assert!(mesh.vertices.iter().all(|v| (4. ..=28.).contains(&v.pos.x)));
            }
        }
    }
}
