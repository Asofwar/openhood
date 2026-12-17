//! Convert a transformed window, in root UI units, to an egui paint surface.

use anyhow::{ensure, Result};
use eframe::egui::{self, epaint::Vertex, Color32, Mesh, Pos2, Rect, Vec2};

/// UI colours are straight ARGB. Premultiply once, after applying the shade.
pub(super) fn tint(color: u32, shade: u32) -> Color32 {
    let [a, r, g, b] = std::array::from_fn(|i| {
        let left = u16::from(color.to_be_bytes()[i]);
        let right = u16::from(shade.to_be_bytes()[i]);
        (left * right / 255) as u8
    });
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

pub(super) struct Plane {
    corners: [Pos2; 4],
    pub(super) size: Vec2,
    pub(super) clip: Rect,
    pub(super) local_clip: Rect,
}

/// Keep an edge's constant coordinate exact. Even two equal endpoints can
/// drift by one ULP when weighted separately, crossing a clipping boundary.
pub(super) fn edge_point(a: Pos2, b: Pos2, t: f32) -> Pos2 {
    let coordinate = |start: f32, end: f32| {
        if start == end {
            start
        } else {
            egui::lerp(start..=end, t)
        }
    };
    egui::pos2(coordinate(a.x, b.x), coordinate(a.y, b.y))
}

impl Plane {
    pub(super) fn new(
        viewport: Rect,
        root: [f32; 2],
        corners: [[f32; 2]; 4],
        size: [f32; 2],
        clip: [f32; 4],
        local_clip: [f32; 4],
    ) -> Result<Option<Self>> {
        ensure!(
            root.iter().all(|v| v.is_finite() && *v > 0.)
                && corners
                    .iter()
                    .flatten()
                    .chain(&clip)
                    .chain(&local_clip)
                    .chain(&size)
                    .all(|v| v.is_finite()),
            "invalid HUD coordinate system"
        );
        let scale = viewport.size() / Vec2::from(root);
        let screen = |p| viewport.min + Vec2::from(p) * scale;
        let clip = Rect::from_min_max(screen([clip[0], clip[1]]), screen([clip[2], clip[3]]))
            .intersect(viewport);
        let local_clip = rect(local_clip);
        if !clip.is_positive() || !local_clip.is_positive() || size[0] <= 0. || size[1] <= 0. {
            return Ok(None);
        }
        let corners = corners.map(screen);
        ensure!(
            corners.iter().all(|p| p.is_finite()),
            "HUD transform overflow"
        );
        Ok(Some(Self {
            corners,
            size: size.into(),
            clip,
            local_clip,
        }))
    }

    pub(super) fn bounds(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, self.size)
    }

    /// Interpolate in local window space, retaining rotation and reflection.
    pub(super) fn point(&self, local: Pos2) -> Pos2 {
        let [tl, tr, br, bl] = self.corners;
        let uv = local.to_vec2() / self.size;
        edge_point(edge_point(tl, tr, uv.x), edge_point(bl, br, uv.x), uv.y)
    }

    pub(super) fn quad(&self, mesh: &mut Mesh, area: Rect, uv: Rect, color: Color32) {
        if !area.is_positive() || color.a() == 0 {
            return;
        }
        let Some((area, uv)) = clipped(area, uv, self.local_clip) else {
            return;
        };
        let index = mesh.vertices.len() as u32;
        for (pos, uv) in [
            (area.left_top(), uv.left_top()),
            (area.right_top(), uv.right_top()),
            (area.right_bottom(), uv.right_bottom()),
            (area.left_bottom(), uv.left_bottom()),
        ] {
            mesh.vertices.push(Vertex {
                pos: self.point(pos),
                uv,
                color,
            });
        }
        mesh.indices
            .extend([index, index + 1, index + 2, index, index + 2, index + 3]);
    }

    pub(super) fn fill(&self, painter: &egui::Painter, color: Color32) {
        self.fill_area(painter, self.bounds(), color);
    }

    pub(super) fn fill_area(&self, painter: &egui::Painter, area: Rect, color: Color32) {
        if color.a() != 0 {
            let mut mesh = Mesh::default();
            let white = Rect::from_min_max(egui::epaint::WHITE_UV, egui::epaint::WHITE_UV);
            self.quad(&mut mesh, area, white, color);
            painter.add(mesh);
        }
    }
}

pub(super) fn rect([left, top, right, bottom]: [f32; 4]) -> Rect {
    Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom))
}

pub(super) fn clipped(area: Rect, uv: Rect, bounds: Rect) -> Option<(Rect, Rect)> {
    let visible = area.intersect(bounds);
    if !visible.is_positive() {
        return None;
    }
    let sample = |point| uv.min + uv.size() * ((point - area.min) / area.size());
    Some((
        visible,
        Rect::from_min_max(sample(visible.min), sample(visible.max)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shade_multiplies_straight_channels_before_premultiplication() {
        assert_eq!(
            tint(0xffff_8040, 0xff80_4080),
            Color32::from_rgb(128, 32, 32)
        );
        assert_eq!(
            tint(0xfffe_ffff, 0xff80_ffff),
            Color32::from_rgb(127, 255, 255)
        );
        assert_eq!(
            tint(0x80ff_0000, 0x80ff_ffff),
            Color32::from_rgba_unmultiplied(255, 0, 0, 64)
        );
        assert_eq!(tint(0x00ff_ffff, u32::MAX), Color32::TRANSPARENT);
    }

    #[test]
    fn projected_edges_retain_their_constant_coordinate_after_reflection_or_rotation() {
        for (corners, local, expected) in [
            (
                [[32., 0.], [0., 0.], [0., 24.], [32., 24.]],
                egui::pos2(4., 2.),
                egui::pos2(28., 2.),
            ),
            (
                [[24., 0.], [24., 32.], [0., 32.], [0., 0.]],
                egui::pos2(28., 2.),
                egui::pos2(22., 28.),
            ),
        ] {
            let plane = Plane::new(
                rect([0., 0., 32., 32.]),
                [32., 32.],
                corners,
                [32., 24.],
                [0., 0., 32., 32.],
                [4., 0., 28., 24.],
            )
            .unwrap()
            .unwrap();
            assert_eq!(plane.point(local), expected);
        }
    }

    #[test]
    fn root_scaling_and_ancestor_clipping_keep_rotated_uvs() -> Result<()> {
        let viewport = Rect::from_min_size(egui::pos2(5., 7.), egui::vec2(200., 90.));
        let root = [100., 60.];
        let corners = [[40., 10.], [40., 30.], [30., 30.], [30., 10.]];
        let size = [20., 10.];
        let local = [0., 0., 20., 10.];
        let plane =
            Plane::new(viewport, root, corners, size, [32., -2., 42., 26.], local)?.unwrap();
        assert_eq!(
            plane.clip,
            Rect::from_min_max(egui::pos2(69., 7.), egui::pos2(89., 46.))
        );
        assert_eq!(plane.point(egui::pos2(10., 5.)), egui::pos2(75., 37.));
        let uv = Rect::from_min_max(egui::pos2(0.2, 0.1), egui::pos2(0.7, 0.9));
        let mut mesh = Mesh::default();
        plane.quad(&mut mesh, plane.bounds(), uv, Color32::WHITE);
        assert_eq!(mesh.indices, [0, 1, 2, 0, 2, 3]);
        assert_eq!(mesh.vertices[1].uv, uv.right_top());
        assert_eq!(mesh.vertices[1].pos, egui::pos2(85., 52.));
        assert!(Plane::new(viewport, root, corners, size, [2., 3., 2., 5.], local)?.is_none());
        assert!(Plane::new(viewport, [0., 0.], corners, size, [0.; 4], local).is_err());
        Ok(())
    }
}
